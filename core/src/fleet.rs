mod reader;
mod windows;
pub use reader::{FleetReader, FleetSnapshot, PeerStatus};

use crate::{
    Result,
    sensors::Reading,
    slots::{Hold, Kind},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    future::Future,
    io::{self, Read},
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Arc, RwLock},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    runtime::Builder,
    sync::{Semaphore, oneshot},
};

const ROUTE: &str = "/v1/fleet/summary";
const REQUEST_CAP: usize = 4096;
const CONFIG_CAP: u64 = 16384;
const DEADLINE: Duration = Duration::from_secs(2);
const MAX_SAMPLE_AGE: Duration = Duration::from_secs(12);

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    bind: Option<SocketAddr>,
    peers: Vec<Peer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    name: String,
    #[serde(alias = "node")]
    node_id: Option<String>,
    #[serde(alias = "token")]
    inbound_token: Option<String>,
    address: Option<SocketAddr>,
    outbound_token: Option<String>,
}

struct ServerConfig {
    bind: SocketAddr,
    peers: Vec<AuthorizedPeer>,
}

struct AuthorizedPeer {
    node_id: String,
    token: String,
}

impl Config {
    fn load(data: &Path) -> Result<Self> {
        let file = match windows::open_private_file(&data.join("fleet.json")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(CONFIG_CAP + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > CONFIG_CAP {
            return Err("fleet.json exceeds 16 KiB".into());
        }
        // A serde error can contain an input value or a user-defined key.
        let config: Self = serde_json::from_slice(&bytes).map_err(|_| "invalid fleet.json")?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        let valid_address = |address: SocketAddr| tailnet_ip(address.ip()) && address.port() != 0;
        if self.bind.is_some_and(|address| !valid_address(address)) || self.peers.len() > 8 {
            return Err("invalid Fleet address or peer count".into());
        }
        let mut names = HashSet::new();
        let mut nodes = HashSet::new();
        let mut tokens = HashSet::new();
        for peer in &self.peers {
            if peer.name.is_empty()
                || peer.name.chars().count() > 32
                || peer.name.chars().any(char::is_control)
                || !names.insert(&peer.name)
                || peer.node_id.as_ref().is_some_and(|node| {
                    !(1..=80).contains(&node.len())
                        || !node.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        || !nodes.insert(node)
                })
                || peer
                    .address
                    .is_some_and(|address| !valid_address(address) && !reader::qa_endpoint(address))
                || peer.address.is_some() != peer.outbound_token.is_some()
                || ((peer.address.is_some() || peer.inbound_token.is_some())
                    && peer.node_id.is_none())
            {
                return Err("invalid Fleet peer".into());
            }
            for token in [&peer.inbound_token, &peer.outbound_token]
                .into_iter()
                .flatten()
            {
                if token.len() != 64
                    || !token.bytes().all(|b| b.is_ascii_hexdigit())
                    || !tokens.insert(token)
                {
                    return Err("Fleet tokens must be unique 64-character hex values".into());
                }
            }
        }
        Ok(())
    }

    fn for_server(
        self,
        assigned: impl FnOnce(IpAddr) -> io::Result<bool>,
    ) -> Result<Option<ServerConfig>> {
        let Some(bind) = self.bind else {
            return Ok(None);
        };
        if !assigned(bind.ip())? {
            return Err("Fleet bind IP is not assigned to the Tailscale adapter".into());
        }
        let peers = self
            .peers
            .into_iter()
            .filter_map(|peer| {
                Some(AuthorizedPeer {
                    node_id: peer.node_id?,
                    token: peer.inbound_token?,
                })
            })
            .collect();
        Ok(Some(ServerConfig { bind, peers }))
    }
}

fn tailnet_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]),
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub cpu_temp_c: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub load_1m: Option<f64>,
    pub cpu_busy_pct: Option<f64>,
    pub free_ram_gb: Option<f64>,
    pub free_vram_gb: Option<f64>,
    pub disk_pct: Option<f64>,
    pub slot_count: usize,
    pub slot_categories: Categories,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Categories {
    pub gpu_model: usize,
    pub heavy_build: usize,
}

impl Summary {
    pub fn from_reading(reading: &Reading, kinds: impl IntoIterator<Item = Kind>) -> Self {
        let mut slot_categories = Categories::default();
        for kind in kinds {
            match kind {
                Kind::GpuModel => slot_categories.gpu_model += 1,
                Kind::HeavyBuild => slot_categories.heavy_build += 1,
            }
        }
        let disk_pct = if reading.disk_volume.eq_ignore_ascii_case("C:") {
            disk_used_pct(reading.disk_free_gb, reading.disk_total_gb)
        } else {
            windows::c_disk_used_pct()
        };
        Self {
            cpu_temp_c: reading
                .cpu_temp_c
                .filter(|_| reading.cpu_temp_helper_online == Some(true)),
            gpu_temp_c: reading.gpu.as_ref().and_then(|gpu| gpu.temp_c),
            load_1m: None,
            cpu_busy_pct: reading
                .cpu_pct
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(0.0, 100.0)),
            free_ram_gb: reading.available_gb,
            free_vram_gb: reading.gpu.as_ref().and_then(|gpu| {
                let (total, used) = (gpu.total_gb?, gpu.used_gb?);
                (total.is_finite() && used.is_finite() && total >= 0.0 && used >= 0.0)
                    .then(|| (total - used).max(0.0))
            }),
            disk_pct,
            slot_count: slot_categories.gpu_model + slot_categories.heavy_build,
            slot_categories,
        }
    }
}

fn disk_used_pct(free: Option<f64>, total: Option<f64>) -> Option<f64> {
    let (free, total) = (free?, total?);
    (total.is_finite() && total > 0.0 && (0.0..=total).contains(&free))
        .then(|| (1.0 - free / total) * 100.0)
}

type Latest = RwLock<Option<(Instant, Summary)>>;

pub(crate) struct Fleet {
    latest: Arc<Latest>,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Fleet {
    pub(crate) fn start_reported(data: &Path) -> Option<Self> {
        let diagnostic = data.join("fleet-error.json");
        match Self::start(data) {
            Ok(fleet) => {
                let _ = std::fs::remove_file(diagnostic);
                fleet
            }
            Err(error) => {
                let _ = crate::write_json(&diagnostic, &error.to_string());
                None
            }
        }
    }

    fn start(data: &Path) -> Result<Option<Self>> {
        let Some(config) = Config::load(data)?.for_server(windows::assigned_to_tailscale)? else {
            return Ok(None);
        };
        let runtime = Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let listener = {
            let _entered = runtime.enter();
            windows::listen(config.bind)?
        };
        let latest = Arc::new(Latest::default());
        let shared = Arc::clone(&latest);
        let (stop, stopped) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("LotusPulse Fleet".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        _ = stopped => {},
                        _ = serve(listener, Arc::new(config), shared, windows::whois) => {},
                    }
                });
            })?;
        Ok(Some(Self {
            latest,
            stop: Some(stop),
            worker: Some(worker),
        }))
    }

    pub(crate) fn publish(&self, reading: &Reading, holders: &[Hold]) {
        let summary = Summary::from_reading(reading, holders.iter().map(|hold| hold.kind));
        if let Ok(mut latest) = self.latest.write() {
            *latest = Some((Instant::now(), summary));
        }
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn serve<F, Fut>(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    latest: Arc<Latest>,
    whois: F,
) -> io::Result<()>
where
    F: Fn(IpAddr) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Option<String>> + Send + 'static,
{
    let slots = Arc::new(Semaphore::new(8));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(connection) => connection,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let config = Arc::clone(&config);
        let latest = Arc::clone(&latest);
        let whois = whois.clone();
        let deadline = tokio::time::Instant::now() + DEADLINE;
        tokio::spawn(async move {
            let _slot = slot;
            let _ =
                tokio::time::timeout_at(deadline, serve_one(stream, peer, &config, &latest, whois))
                    .await;
        });
    }
}

async fn read_request(stream: &mut TcpStream, data: &mut [u8; REQUEST_CAP]) -> io::Result<usize> {
    let mut end = 0;
    while end < data.len() {
        let count = stream.read(&mut data[end..]).await?;
        if count == 0 {
            break;
        }
        let start = end.saturating_sub(3);
        end += count;
        if data[start..end]
            .windows(4)
            .any(|chunk| chunk == b"\r\n\r\n")
        {
            return Ok(end);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "incomplete or oversized Fleet request",
    ))
}

enum Route<'a> {
    Summary(&'a [u8]),
    Reject(&'static str),
}

fn route(data: &[u8]) -> Route<'_> {
    let mut headers = [httparse::EMPTY_HEADER; REQUEST_CAP / 4];
    let mut request = httparse::Request::new(&mut headers);
    if !matches!(request.parse(data), Ok(httparse::Status::Complete(size)) if size == data.len())
        || request.headers.iter().any(|header| {
            header.name.eq_ignore_ascii_case("Transfer-Encoding")
                || (header.name.eq_ignore_ascii_case("Content-Length") && header.value != b"0")
        })
    {
        return Route::Reject("400 Bad Request");
    }
    if request.method != Some("GET") {
        return Route::Reject("405 Method Not Allowed");
    }
    if request.path != Some(ROUTE) {
        return Route::Reject("404 Not Found");
    }
    let mut auth = request
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("Authorization"));
    match (
        auth.next()
            .and_then(|header| header.value.strip_prefix(b"Bearer ")),
        auth.next(),
    ) {
        (Some(token), None) if token.len() == 64 => Route::Summary(token),
        _ => Route::Reject("401 Unauthorized"),
    }
}

impl ServerConfig {
    fn authorized_node(&self, token: &[u8]) -> Option<&str> {
        let mut node = None;
        // Compare every configured inbound token, even after a match.
        for peer in &self.peers {
            if peer.token.as_bytes().ct_eq(token).into() {
                node = Some(peer.node_id.as_str());
            }
        }
        node
    }
}

async fn serve_one<Fut: Future<Output = Option<String>> + Send>(
    mut stream: TcpStream,
    peer: SocketAddr,
    config: &ServerConfig,
    latest: &Latest,
    whois: impl FnOnce(IpAddr) -> Fut,
) -> Result<()> {
    let mut data = [0; REQUEST_CAP];
    let size = read_request(&mut stream, &mut data).await?;
    let (status, body) = match route(&data[..size]) {
        Route::Reject(status) => (status, Vec::new()),
        Route::Summary(token) => match config.authorized_node(token) {
            Some(node) if whois(peer.ip()).await.as_deref() == Some(node) => {
                let summary = latest.read().ok().and_then(|latest| {
                    latest
                        .as_ref()
                        .filter(|(at, _)| at.elapsed() <= MAX_SAMPLE_AGE)
                        .map(|(_, summary)| summary.clone())
                });
                match summary {
                    Some(summary) => ("200 OK", serde_json::to_vec(&summary)?),
                    None => ("503 Service Unavailable", Vec::new()),
                }
            }
            _ => ("401 Unauthorized", Vec::new()),
        },
    };
    let allow = if status.starts_with("405") {
        "Allow: GET\r\n"
    } else {
        ""
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{allow}Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
