use super::{Config, DEADLINE, Peer, ROUTE, Summary, windows};
use crate::Result;
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Builder,
    sync::oneshot,
    task::JoinSet,
    time::{sleep_until, timeout},
};

const PERIOD: Duration = Duration::from_secs(30);
const RESPONSE_CAP: usize = 4096;

pub struct PeerStatus {
    pub name: String,
    pub summary: Option<Summary>,
}

pub struct FleetSnapshot {
    pub peers: Vec<PeerStatus>,
    checked: Instant,
}

impl FleetSnapshot {
    pub fn fresh(&self) -> bool {
        self.checked.elapsed() <= PERIOD + DEADLINE
    }
}

impl Summary {
    fn valid(&self) -> bool {
        let bounded = |n: Option<f64>, low, high| n.is_none_or(|n| (low..=high).contains(&n));
        bounded(self.cpu_temp_c, -40.0, 150.0)
            && bounded(self.gpu_temp_c, -40.0, 150.0)
            && bounded(self.load_1m, 0.0, 100_000.0)
            && bounded(self.cpu_busy_pct, 0.0, 100.0)
            && bounded(self.free_ram_gb, 0.0, 1_000_000.0)
            && bounded(self.free_vram_gb, 0.0, 10_000.0)
            && bounded(self.disk_pct, 0.0, 100.0)
            && self.slot_count <= 100_000
            && self
                .slot_categories
                .gpu_model
                .checked_add(self.slot_categories.heavy_build)
                == Some(self.slot_count)
    }
}

pub(super) fn qa_endpoint(address: SocketAddr) -> bool {
    cfg!(all(debug_assertions, feature = "fleet-qa"))
        && address.ip().is_loopback()
        && address.port() != 0
}

async fn identity(ip: IpAddr) -> Option<String> {
    #[cfg(all(debug_assertions, feature = "fleet-qa"))]
    if ip.is_loopback() {
        return Some("fixture-node".into());
    }
    windows::whois(ip).await
}

fn parse(bytes: &[u8]) -> Option<Summary> {
    if bytes.len() > RESPONSE_CAP {
        return None;
    }
    let mut headers = [httparse::EMPTY_HEADER; 24];
    let mut response = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(start) = response.parse(bytes).ok()? else {
        return None;
    };
    if response.code != Some(200) {
        return None;
    }
    let mut length = None;
    for h in response.headers {
        if h.name.eq_ignore_ascii_case("Transfer-Encoding")
            || h.name.eq_ignore_ascii_case("Content-Encoding")
        {
            return None;
        }
        if h.name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() || h.value.is_empty() || !h.value.iter().all(u8::is_ascii_digit) {
                return None;
            }
            length = Some(std::str::from_utf8(h.value).ok()?.parse::<usize>().ok()?);
        }
    }
    let body = &bytes[start..];
    if length != Some(body.len()) {
        return None;
    }
    let summary: Summary = serde_json::from_slice(body).ok()?;
    summary.valid().then_some(summary)
}

async fn probe<F: Future<Output = Option<String>>>(
    peer: Peer,
    whois: impl FnOnce(IpAddr) -> F,
) -> Option<Summary> {
    let started = Instant::now();
    timeout(DEADLINE, async {
        let address = peer.address?;
        let expected = peer.node_id?;
        let token = peer.outbound_token?;
        if whois(address.ip()).await.as_deref() != Some(&expected) || started.elapsed() >= DEADLINE {
            return None;
        }
        let mut stream = windows::connect(address).await.ok()?;
        let request = format!("GET {ROUTE} HTTP/1.0\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut bytes = Vec::new();
        stream.take(RESPONSE_CAP as u64 + 1).read_to_end(&mut bytes).await.ok()?;
        parse(&bytes)
    }).await.ok().flatten().filter(|_| started.elapsed() < DEADLINE)
}

async fn poll<F: Future<Output = Option<String>> + Send>(
    config: Config,
    whois: impl Fn(IpAddr) -> F + Copy + Send + 'static,
) -> FleetSnapshot {
    let checked = Instant::now();
    let mut jobs = JoinSet::new();
    let mut peers = Vec::with_capacity(config.peers.len());
    for (i, peer) in config.peers.into_iter().enumerate() {
        peers.push(PeerStatus {
            name: peer.name.clone(),
            summary: None,
        });
        if peer.address.is_some() && peer.outbound_token.is_some() {
            jobs.spawn(async move { (i, probe(peer, whois).await) });
        }
    }
    while let Some(result) = jobs.join_next().await {
        if let Ok((i, summary)) = result {
            peers[i].summary = summary;
        }
    }
    FleetSnapshot { peers, checked }
}

async fn watch(data: &Path, send: mpsc::Sender<Result<FleetSnapshot>>, notify: impl Fn()) {
    loop {
        let next = tokio::time::Instant::now() + PERIOD;
        let result = match Config::load(data) {
            Ok(config) => Ok(poll(config, identity).await),
            Err(error) => Err(error),
        };
        if send.send(result).is_err() {
            return;
        }
        notify();
        sleep_until(next).await;
    }
}

/// Owned only by a visible Fleet panel. Dropping the sender cancels the sleep or in-flight probes.
pub struct FleetReader {
    _stop: oneshot::Sender<()>,
    pub updates: mpsc::Receiver<Result<FleetSnapshot>>,
}

impl FleetReader {
    pub fn start(data: PathBuf, notify: impl Fn() + Send + 'static) -> Result<Self> {
        let runtime = Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let (stop, stopped) = oneshot::channel();
        let (send, updates) = mpsc::channel();
        thread::Builder::new()
            .name("Fleet reader".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = stopped => {}
                        _ = watch(&data, send, notify) => {}
                    }
                });
            })?;
        Ok(Self {
            _stop: stop,
            updates,
        })
    }
}

#[cfg(test)]
mod tests;
