//! Blocking HTTPS for the feed threads.

use std::time::Duration;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone)]
pub struct Client(ureq::Agent);

impl Client {
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("Doppler/", env!("CARGO_PKG_VERSION"), " (desktop radar viewer)"))
            .max_idle_connections_per_host(16)
            .build();
        Self(config.into())
    }

    pub fn bytes(&self, url: &str) -> Result<Vec<u8>> {
        Ok(self.0.get(url).call()?.body_mut().with_config().limit(32 << 20).read_to_vec()?)
    }

    pub fn text(&self, url: &str) -> Result<String> {
        Ok(String::from_utf8(self.bytes(url)?)?)
    }
}
