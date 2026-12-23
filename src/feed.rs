//! Follows one radar's real-time Level II chunks in NOAA's public bucket, and fetches its last hour.
//!
//! Keys look like `KTLX/585/20261223-192333-062-I`: site, a volume number that cycles through
//! 1..=999, the volume's start time, the chunk's number, and S, I or E for its first, middle and
//! last chunks. The bucket keeps about two days.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::geo::Site;
use crate::net::{Client, Result};
use crate::sweep::{Builder, Scan, same_tilt};

const BUCKET: &str = "https://unidata-nexrad-level2-chunks.s3.amazonaws.com";
const POLL: Duration = Duration::from_secs(2);
/// A volume takes at most about 10 minutes; past this, look for the newest one again.
const QUIET: Duration = Duration::from_secs(12 * 60);
const WORKERS: usize = 12;
/// How far back a loop reaches.
pub const HISTORY_SECONDS: i64 = 60 * 60;
/// Volumes to look back through. The quickest take over 4 minutes.
const HISTORY_VOLUMES: u16 = 15;

pub enum Update {
    Scans(Vec<Scan>),
    /// The tilts the radar is scanning, lowest first.
    Tilts(Vec<f32>),
    /// The site has no recent data, or the network failed.
    Offline,
    /// The past hour didn't load. It is tried again shortly.
    HistoryFailed,
    /// Every past scan of this tilt has arrived.
    HistoryDone(f32),
}

/// What to follow: a site, and the tilt to load first and keep an hour of.
#[derive(Clone, Copy)]
pub struct Ask {
    pub site: &'static Site,
    pub tilt: f32,
}

/// Sends what to follow to both feed threads.
pub struct Feed {
    live: Sender<Ask>,
    history: Sender<Ask>,
}

impl Feed {
    pub fn ask(&self, ask: Ask) {
        self.live.send(ask).ok();
        self.history.send(ask).ok();
    }
}

/// Starts the live and history threads; `publish` hears updates for the site they name.
pub fn start(publish: impl Fn(&'static Site, Update) + Send + Sync + 'static) -> Feed {
    let publish = Arc::new(publish);
    let spawn = |name: &str, run: Run, failed: fn() -> Update| {
        let (tx, rx) = mpsc::channel();
        let publish = publish.clone();
        let work = move || drive(&rx, run, failed, &*publish);
        std::thread::Builder::new().name(name.into()).spawn(work).expect("spawn a feed thread");
        tx
    };
    Feed { live: spawn("radar-live", live, || Update::Offline), history: spawn("radar-history", history, || Update::HistoryFailed) }
}

type Publish = dyn Fn(&'static Site, Update) + Send + Sync;
type Run = fn(&Client, Ask, &Receiver<Ask>, &Publish) -> Result<Next>;

enum Next {
    Ask(Ask),
    Same,
    Quit,
}

/// Runs one feed for each ask, trying again after a failure.
fn drive(asks: &Receiver<Ask>, run: Run, failed: fn() -> Update, publish: &Publish) {
    let client = Client::new();
    let Ok(mut ask) = asks.recv() else { return };
    loop {
        let next = run(&client, ask, asks, publish).unwrap_or_else(|error| {
            eprintln!("{}: {error}", ask.site.id);
            publish(ask.site, failed());
            wait(asks, Duration::from_secs(5))
        });
        match next {
            Next::Ask(next) => ask = next,
            Next::Same => {}
            Next::Quit => return,
        }
    }
}

/// Waits, waking early for a new ask. Of several queued only the last matters.
fn wait(asks: &Receiver<Ask>, time: Duration) -> Next {
    match asks.recv_timeout(time) {
        Ok(ask) => Next::Ask(asks.try_iter().last().unwrap_or(ask)),
        Err(RecvTimeoutError::Timeout) => Next::Same,
        Err(RecvTimeoutError::Disconnected) => Next::Quit,
    }
}

/// A volume's number and its start time, as `YYYYMMDD-HHMMSS`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Volume {
    number: u16,
    start: String,
}

impl Volume {
    fn id(&self) -> u64 {
        self.start.replace('-', "").parse().unwrap_or(0)
    }

    fn age_seconds(&self) -> Option<i64> {
        let start = jiff::civil::DateTime::strptime("%Y%m%d-%H%M%S", &self.start).ok()?.to_zoned(jiff::tz::TimeZone::UTC).ok()?;
        Some(jiff::Timestamp::now().as_second() - start.timestamp().as_second())
    }
}

/// Follows the newest volume, chunk by chunk. A change of tilt needs nothing here: every tilt of
/// the current volume is kept.
fn live(client: &Client, ask: Ask, asks: &Receiver<Ask>, publish: &Publish) -> Result<Next> {
    let bucket = Bucket { client, site: ask.site };
    let wait = |time| match wait(asks, time) {
        Next::Ask(next) if std::ptr::eq(next.site, ask.site) => Next::Same,
        next => next,
    };
    let mut builder = Builder::default();
    let (mut volume, previous) = bucket.newest()?;
    // The new volume's first sweep replaces the last volume's radial by radial, so show that first.
    if let Some(previous) = previous {
        let keys = bucket.keys(&previous, None)?;
        let first = keys.first().ok_or("an empty volume")?;
        builder.start(previous.id(), bucket.chunk(first)?)?;
        publish(ask.site, Update::Tilts(builder.tilts()));
        if let Some(pass) = builder.passes.iter().rfind(|p| same_tilt(p.tilt, ask.tilt)).cloned() {
            let keys: Vec<String> = keys.into_iter().filter(|k| pass.chunks.contains(&number_of(k))).collect();
            bucket.load(&mut builder, &keys, publish);
        }
        match wait(Duration::ZERO) {
            Next::Same => {}
            next => return Ok(next),
        }
    }
    let mut last: Option<String> = None;
    let mut heard = Instant::now();
    loop {
        let mut keys = bucket.keys(&volume, last.as_deref())?;
        if let Some(newest) = keys.last().cloned() {
            heard = Instant::now();
            if last.is_none() {
                builder.start(volume.id(), bucket.chunk(&keys.remove(0))?)?;
                publish(ask.site, Update::Tilts(builder.tilts()));
                // Joining partway through: the tilt in view comes first.
                let asked = |k: &String| builder.passes.iter().any(|p| same_tilt(p.tilt, ask.tilt) && p.chunks.contains(&number_of(k)));
                keys.sort_by_key(|k| !asked(k));
            }
            last = Some(newest);
            for batch in keys.chunks(WORKERS) {
                bucket.load(&mut builder, batch, publish);
                match wait(Duration::ZERO) {
                    Next::Same => {}
                    next => return Ok(next),
                }
            }
        }
        match wait(POLL) {
            Next::Same => {}
            next => return Ok(next),
        }
        if heard.elapsed() > QUIET {
            return Err("no new data".into());
        }
        if last.as_ref().is_some_and(|k| k.ends_with("-E"))
            && let Some(next) = bucket.after(&volume)?
        {
            (volume, last) = (next, None);
        }
    }
}

/// Fetches the last hour at one tilt, newest first, then waits for another ask.
fn history(client: &Client, ask: Ask, asks: &Receiver<Ask>, publish: &Publish) -> Result<Next> {
    let bucket = Bucket { client, site: ask.site };
    let (newest, _) = bucket.newest()?;
    let numbers: Vec<u16> = (1..=HISTORY_VOLUMES).map(|back| (newest.number + 998 - back) % 999 + 1).collect();
    let found: Result<Vec<_>> = parallel(&numbers, |&n| bucket.start_time(n)).into_iter().collect();
    let recent = |v: &Volume| v.start < newest.start && v.age_seconds().is_some_and(|age| age < HISTORY_SECONDS);
    for volume in found?.into_iter().flatten().filter(recent) {
        let keys = bucket.keys(&volume, None)?;
        let Some(first) = keys.first().filter(|k| k.ends_with("-S")) else { continue };
        let mut builder = Builder::default();
        builder.start(volume.id(), bucket.chunk(first)?)?;
        let asked: Vec<_> = builder.passes.iter().filter(|p| same_tilt(p.tilt, ask.tilt)).map(|p| p.chunks.clone()).collect();
        let keys: Vec<String> = keys.into_iter().filter(|k| asked.iter().any(|chunks| chunks.contains(&number_of(k)))).collect();
        bucket.load(&mut builder, &keys, publish);
        match wait(asks, Duration::ZERO) {
            Next::Same => {}
            next => return Ok(next),
        }
    }
    publish(ask.site, Update::HistoryDone(ask.tilt));
    Ok(asks.recv().map_or(Next::Quit, |ask| Next::Ask(asks.try_iter().last().unwrap_or(ask))))
}

struct Bucket<'a> {
    client: &'a Client,
    site: &'static Site,
}

impl Bucket<'_> {
    /// The newest volume and the one before it.
    fn newest(&self) -> Result<(Volume, Option<Volume>)> {
        let listing = self.client.text(&format!("{BUCKET}/?list-type=2&prefix={}/&delimiter=/", self.site.id))?;
        let mut numbers: Vec<u16> = tags(&listing, "Prefix").filter_map(|p| p.trim_end_matches('/').rsplit('/').next()?.parse().ok()).collect();
        numbers.sort_unstable();
        // By number, start times rise, drop once where the numbers wrapped, and rise again. The
        // newest volume follows the newest of any evenly spaced sample, before the next sample.
        let (mut lo, mut hi) = (0, numbers.len());
        let mut found: Vec<Volume> = Vec::new();
        while lo < hi {
            let step = (hi - lo).div_ceil(WORKERS);
            let probes: Vec<usize> = (lo..hi).step_by(step).collect();
            let starts: Result<Vec<_>> = parallel(&probes, |&i| self.start_time(numbers[i])).into_iter().collect();
            found.extend(starts?.into_iter().flatten());
            let Some(best) = found.iter().max_by(|a, b| a.start.cmp(&b.start)) else { break };
            let at = numbers.binary_search(&best.number).expect("probed from this list");
            if step == 1 {
                break;
            }
            (lo, hi) = (at, (at + step).min(hi));
        }
        found.sort_by(|a, b| b.start.cmp(&a.start));
        let newest = found.first().cloned().ok_or("no data for this site")?;
        let previous = self.start_time(if newest.number == 1 { 999 } else { newest.number - 1 })?;
        Ok((newest.clone(), previous.filter(|p| p.start < newest.start)))
    }

    fn start_time(&self, number: u16) -> Result<Option<Volume>> {
        let listing = self.client.text(&format!("{BUCKET}/?list-type=2&max-keys=1&prefix={}/{number}/", self.site.id))?;
        Ok(tags(&listing, "Key").next().and_then(start_of).map(|start| Volume { number, start: start.into() }))
    }

    fn after(&self, volume: &Volume) -> Result<Option<Volume>> {
        Ok(self.start_time(volume.number % 999 + 1)?.filter(|next| next.start > volume.start))
    }

    /// The volume's chunk keys after `last`, in order.
    fn keys(&self, volume: &Volume, last: Option<&str>) -> Result<Vec<String>> {
        let mut url = format!("{BUCKET}/?list-type=2&prefix={}/{}/{}", self.site.id, volume.number, volume.start);
        if let Some(last) = last {
            url += &format!("&start-after={last}");
        }
        Ok(tags(&self.client.text(&url)?, "Key").map(String::from).collect())
    }

    fn chunk(&self, key: &str) -> Result<Vec<u8>> {
        self.client.bytes(&format!("{BUCKET}/{key}"))
    }

    /// Fetches chunks at once and publishes the scans they change.
    fn load(&self, builder: &mut Builder, keys: &[String], publish: &Publish) {
        for batch in keys.chunks(WORKERS) {
            for (key, chunk) in batch.iter().zip(parallel(batch, |key: &String| self.chunk(key))) {
                // One lost or damaged chunk leaves a wedge from the sweep before.
                if let Err(error) = chunk.and_then(|c| builder.chunk(&c)) {
                    eprintln!("{key}: {error}");
                }
            }
        }
        let scans = builder.take_changed();
        if !scans.is_empty() {
            publish(self.site, Update::Scans(scans));
        }
    }
}

/// Runs `f` over `items` on a thread each, keeping their order.
pub fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Vec<Result<R>> {
    std::thread::scope(|scope| {
        let threads: Vec<_> = items.iter().map(|item| scope.spawn(|| f(item))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("a download thread panicked".into()))).collect()
    })
}

/// The text of each `<name>` element in an S3 listing, whose keys never need unescaping here.
pub fn tags<'a>(xml: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut rest = xml;
    std::iter::from_fn(move || {
        let start = rest.find(&open)? + open.len();
        let end = start + rest[start..].find(&close)?;
        let text = &rest[start..end];
        rest = &rest[end + close.len()..];
        Some(text)
    })
}

/// `20261223-192333` from a chunk's key.
fn start_of(key: &str) -> Option<&str> {
    key.rsplit('/').next()?.get(..15)
}

/// 62 from `…-062-I`; 0 when there is none.
fn number_of(key: &str) -> usize {
    key.rsplit('-').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_give_keys_volume_starts_and_chunk_numbers() {
        let xml = "<Prefix>KTLX/</Prefix><Contents><Key>KTLX/9/20261223-192333-001-S</Key></Contents><Contents><Key>KTLX/9/20261223-192333-002-I</Key></Contents>";
        let keys: Vec<_> = tags(xml, "Key").collect();
        assert_eq!(keys, ["KTLX/9/20261223-192333-001-S", "KTLX/9/20261223-192333-002-I"]);
        assert_eq!(start_of(keys[1]), Some("20261223-192333"));
        assert_eq!(number_of(keys[1]), 2);
    }
}
