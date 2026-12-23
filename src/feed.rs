//! Follows one radar's real-time Level II chunks in NOAA's public bucket.
//!
//! Keys look like `KTLX/585/20261223-192333-062-I`: site, a volume number that cycles through
//! 1..=999, the volume's start time, the chunk's number, and S, I or E for its first, middle and
//! last chunks.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::geo::Site;
use crate::net::{Client, Result};
use crate::sweep::{Builder, Sweep};

const BUCKET: &str = "https://unidata-nexrad-level2-chunks.s3.amazonaws.com";
const POLL: Duration = Duration::from_secs(2);
/// A volume takes at most about 10 minutes; past this, look for the newest one again.
const QUIET: Duration = Duration::from_secs(12 * 60);
/// The first lowest-tilt pair is finished by this chunk in every coverage pattern.
const FIRST_TILT_CHUNKS: usize = 14;
const WORKERS: usize = 12;

pub enum Update {
    Sweeps([Option<Arc<Sweep>>; 2]),
    /// The site has no recent data, or the network failed.
    Offline,
}

/// Starts the feed thread. Send it a site to follow; `publish` hears that site's updates.
pub fn start(publish: impl Fn(&'static Site, Update) + Send + Sync + 'static) -> Sender<&'static Site> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("radar-feed".into()).spawn(move || run(&rx, publish)).expect("spawn the feed thread");
    tx
}

fn run(sites: &Receiver<&'static Site>, publish: impl Fn(&'static Site, Update) + Sync) {
    let client = Client::new();
    let Ok(mut site) = sites.recv() else { return };
    loop {
        let mut follow = Follow { client: &client, site, builder: Builder::default(), publish: &publish };
        let next = match follow.run(sites) {
            Ok(next) => next,
            Err(error) => {
                eprintln!("{}: {error}", site.id);
                publish(site, Update::Offline);
                wait(sites, Duration::from_secs(5))
            }
        };
        match next {
            Next::Site(next) => site = next,
            Next::Same => {}
            Next::Quit => return,
        }
    }
}

enum Next {
    Site(&'static Site),
    Same,
    Quit,
}

/// Waits, waking early for a new site. Of several queued sites only the last matters.
fn wait(sites: &Receiver<&'static Site>, time: Duration) -> Next {
    match sites.recv_timeout(time) {
        Ok(site) => Next::Site(sites.try_iter().last().unwrap_or(site)),
        Err(RecvTimeoutError::Timeout) => Next::Same,
        Err(RecvTimeoutError::Disconnected) => Next::Quit,
    }
}

struct Follow<'a, P> {
    client: &'a Client,
    site: &'static Site,
    builder: Builder,
    publish: &'a P,
}

/// A volume's number and its start time, as `YYYYMMDD-HHMMSS`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Volume {
    number: u16,
    start: String,
}

impl<P: Fn(&'static Site, Update) + Sync> Follow<'_, P> {
    fn run(&mut self, sites: &Receiver<&'static Site>) -> Result<Next> {
        let (mut volume, previous) = self.newest()?;
        let mut keys = self.keys(&volume, None)?;
        // A volume that just began has no finished sweep yet: show the last one's beneath it.
        if let Some(previous) = previous.filter(|_| keys.len() < FIRST_TILT_CHUNKS) {
            let mut before = self.keys(&previous, None)?;
            before.truncate(FIRST_TILT_CHUNKS);
            match self.load(&before, sites) {
                Next::Same => {}
                next => return Ok(next),
            }
        }
        let mut last = keys.last().cloned();
        let mut heard = Instant::now();
        loop {
            if !keys.is_empty() {
                heard = Instant::now();
                match self.load(&keys, sites) {
                    Next::Same => {}
                    next => return Ok(next),
                }
            }
            match wait(sites, POLL) {
                Next::Same => {}
                next => return Ok(next),
            }
            if heard.elapsed() > QUIET {
                return Err("no new data".into());
            }
            if last.as_ref().is_some_and(|k| k.ends_with("-E"))
                && let Some(next) = self.after(&volume)?
            {
                (volume, last) = (next, None);
            }
            keys = self.keys(&volume, last.as_deref())?;
            last = keys.last().cloned().or(last);
        }
    }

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

    /// Fetches chunks and publishes as they land, stopping early for another site. The first chunk
    /// goes first: it says which cuts are the lowest tilt.
    fn load(&mut self, keys: &[String], sites: &Receiver<&'static Site>) -> Next {
        let (first, rest) = keys.split_at(keys.first().is_some_and(|k| k.ends_with("-S")) as usize);
        for batch in first.chunks(1).chain(rest.chunks(WORKERS)) {
            let chunks = parallel(batch, |key: &String| self.client.bytes(&format!("{BUCKET}/{key}")));
            for (key, chunk) in batch.iter().zip(chunks) {
                let read = chunk.and_then(|c| if key.ends_with("-S") { self.builder.start(c) } else { self.builder.chunk(&c) });
                // One lost or damaged chunk leaves a wedge from the sweep before.
                if let Err(error) = read {
                    eprintln!("{key}: {error}");
                }
            }
            (self.publish)(self.site, Update::Sweeps(self.builder.sweeps().map(|s| s.map(Arc::new))));
            match wait(sites, Duration::ZERO) {
                Next::Same => {}
                next => return next,
            }
        }
        Next::Same
    }
}

/// Runs `f` over `items` on a thread each, keeping their order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Vec<Result<R>> {
    std::thread::scope(|scope| {
        let threads: Vec<_> = items.iter().map(|item| scope.spawn(|| f(item))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("a download thread panicked".into()))).collect()
    })
}

/// The text of each `<name>` element in an S3 listing, whose keys never need unescaping here.
fn tags<'a>(xml: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_give_keys_and_volume_starts() {
        let xml = "<Prefix>KTLX/</Prefix><Contents><Key>KTLX/9/20261223-192333-001-S</Key></Contents><Contents><Key>KTLX/9/20261223-192333-002-I</Key></Contents>";
        let keys: Vec<_> = tags(xml, "Key").collect();
        assert_eq!(keys, ["KTLX/9/20261223-192333-001-S", "KTLX/9/20261223-192333-002-I"]);
        assert_eq!(start_of(keys[1]), Some("20261223-192333"));
    }
}
