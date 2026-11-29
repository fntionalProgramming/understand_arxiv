//! The one HTTP client for arXiv: shared connection pool, descriptive User-Agent, rate limit.

use std::time::Duration;

use tokio::sync::Mutex;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
// The browser has no Tokio timer and `std::time::Instant` panics there.
#[cfg(target_family = "wasm")]
use web_time::Instant;

#[cfg(target_family = "wasm")]
async fn sleep_until(deadline: Instant) {
    let wait = deadline.saturating_duration_since(Instant::now());
    let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    gloo_timers::future::TimeoutFuture::new(ms).await;
}

/// arXiv asks automated clients for at most about one request every 3 seconds.
/// One limiter covers every arXiv host (API, HTML pages, figures).
const MIN_INTERVAL: Duration = Duration::from_secs(3);

#[cfg(not(target_family = "wasm"))]
const USER_AGENT: &str = concat!(
    "aRxiv/",
    env!("CARGO_PKG_VERSION"),
    " (local macOS paper reader; one request per 3 s)"
);

#[derive(Debug, thiserror::Error)]
pub enum ArxivError {
    #[error("Couldn't start the network client: {0}")]
    Client(#[source] reqwest::Error),
    #[error("Couldn't reach arXiv ({url}). Check your internet connection.")]
    Network {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("arXiv answered with HTTP {status} for {url}.")]
    Status { url: String, status: u16 },
    #[error("arXiv has no paper with the ID {id}.")]
    NotFound { id: String },
    #[error("arXiv's metadata for {id} couldn't be read: {reason}")]
    BadMetadata { id: String, reason: String },
    #[error("arXiv has no HTML version of {id}, and this app can only show papers that have one.")]
    NoHtmlVersion { id: String },
    #[error("Refused to fetch {url}: this app only talks to arxiv.org.")]
    NotArxiv { url: String },
}

pub struct Client {
    http: reqwest::Client,
    last_request: Mutex<Option<Instant>>,
}

impl Client {
    pub fn new() -> Result<Self, ArxivError> {
        let builder = reqwest::Client::builder();
        // Browsers send their own User-Agent and refuse to let pages change it.
        #[cfg(not(target_family = "wasm"))]
        let builder = builder.user_agent(USER_AGENT);
        let http = builder.build().map_err(ArxivError::Client)?;
        Ok(Self {
            http,
            last_request: Mutex::new(None),
        })
    }

    /// GETs `url` after waiting for this client's turn; non-2xx statuses become errors.
    pub(crate) async fn get(&self, url: &str) -> Result<reqwest::Response, ArxivError> {
        self.wait_turn().await;
        let network = |source| ArxivError::Network {
            url: url.to_string(),
            source,
        };
        let response = self.http.get(url).send().await.map_err(network)?;
        let status = response.status();
        if !status.is_success() {
            return Err(ArxivError::Status {
                url: url.to_string(),
                status: status.as_u16(),
            });
        }
        Ok(response)
    }

    /// Holding the lock while sleeping queues concurrent callers one interval apart.
    async fn wait_turn(&self) {
        let mut last = self.last_request.lock().await;
        if let Some(previous) = *last {
            sleep_until(previous + MIN_INTERVAL).await;
        }
        *last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn requests_are_spaced_three_seconds_apart() {
        let client = Client::new().unwrap();
        let start = Instant::now();
        client.wait_turn().await;
        assert_eq!(
            start.elapsed(),
            Duration::ZERO,
            "first request waits for nothing"
        );
        client.wait_turn().await;
        client.wait_turn().await;
        assert!(start.elapsed() >= 2 * MIN_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_callers_queue() {
        let client = Client::new().unwrap();
        let start = Instant::now();
        tokio::join!(client.wait_turn(), client.wait_turn(), client.wait_turn());
        assert!(start.elapsed() >= 2 * MIN_INTERVAL);
    }

    #[test]
    fn user_agent_names_the_app() {
        assert!(USER_AGENT.starts_with("aRxiv/0."));
    }
}
