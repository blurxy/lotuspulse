use super::*;
use crate::sensors::Gpu;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

fn fixture_token() -> String {
    "a".repeat(64)
}

async fn start_test(
    latest: Option<(Instant, Summary)>,
    node: Option<&'static str>,
) -> (
    SocketAddr,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<io::Result<()>>,
) {
    let listener = windows::listen(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let bind = listener.local_addr().unwrap();
    let config = Config {
        bind: Some(bind),
        peers: vec![Peer {
            name: "fixture".into(),
            node_id: Some("fixture-node".into()),
            inbound_token: Some(fixture_token()),
            address: None,
            outbound_token: None,
        }],
    }
    .for_server(|ip| Ok(ip.is_loopback()))
    .unwrap()
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = tokio::spawn(serve(
        listener,
        Arc::new(config),
        Arc::new(RwLock::new(latest)),
        move |ip| {
            assert_eq!(ip, IpAddr::V4(Ipv4Addr::LOCALHOST));
            count.fetch_add(1, Ordering::Relaxed);
            std::future::ready(node.map(str::to_owned))
        },
    ));
    (bind, calls, server)
}

async fn send(bind: SocketAddr, request: &str) -> io::Result<Vec<u8>> {
    let mut client = TcpStream::connect(bind).await?;
    client.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    client.read_to_end(&mut response).await?;
    Ok(response)
}

fn request(token: &str) -> String {
    format!(
        "GET {ROUTE} HTTP/1.0\r\nAuthorization: Bearer {token}\r\nX-Forwarded-For: 192.0.2.1\r\n\r\n"
    )
}

fn assert_status(response: &[u8], status: u16) {
    assert!(response.starts_with(format!("HTTP/1.1 {status} ").as_bytes()));
}

#[tokio::test]
async fn auth_failures_skip_whois_and_paths_and_methods_have_wire_statuses() {
    let (bind, calls, server) = start_test(None, None).await;
    for (request, status) in [
        (format!("GET {ROUTE} HTTP/1.1\r\n\r\n"), 401),
        (request(&"b".repeat(64)), 401),
        (
            request(&fixture_token()).replace(
                "X-Forwarded-For: 192.0.2.1",
                &format!("Authorization: Bearer {}", fixture_token()),
            ),
            401,
        ),
        ("POST /v1/fleet/summary HTTP/1.1\r\n\r\n".into(), 405),
        ("GET /v1/fleet/status HTTP/1.0\r\n\r\n".into(), 404),
        (
            format!("GET {ROUTE} HTTP/1.1\r\nContent-Length: 1\r\n\r\n"),
            400,
        ),
        (
            format!("GET {ROUTE} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            400,
        ),
    ] {
        assert_status(&send(bind, &request).await.unwrap(), status);
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    server.abort();
}

#[tokio::test]
async fn whois_mismatch_returns_401_and_first_sample_is_required() {
    for (node, status) in [
        (None, 401),
        (Some("other-fixture"), 401),
        (Some("fixture-node"), 503),
    ] {
        let (bind, calls, server) = start_test(None, node).await;
        assert_status(
            &send(bind, &request(&fixture_token())).await.unwrap(),
            status,
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        server.abort();
    }
}

#[tokio::test]
async fn response_is_content_length_json_and_contains_only_spec_fields() {
    let reading = Reading {
        cpu_temp_c: Some(59.0),
        cpu_temp_helper_online: Some(false),
        cpu_pct: Some(25.0),
        available_gb: Some(16.0),
        gpu: Some(Gpu {
            used_gb: Some(2.0),
            total_gb: Some(8.0),
            temp_c: Some(42.0),
            ..Gpu::default()
        }),
        disk_volume: "C:".into(),
        disk_free_gb: Some(20.0),
        disk_total_gb: Some(40.0),
        ..Reading::default()
    };
    let sample = Summary::from_reading(
        &reading,
        [Kind::GpuModel, Kind::HeavyBuild, Kind::HeavyBuild],
    );
    let (bind, _, server) = start_test(Some((Instant::now(), sample)), Some("fixture-node")).await;
    let response = send(bind, &request(&fixture_token())).await.unwrap();
    assert_status(&response, 200);
    let response = std::str::from_utf8(&response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.contains(&format!("\r\nContent-Length: {}\r\n", body.len())));
    assert!(headers.contains("\r\nContent-Type: application/json\r\n"));
    assert!(headers.contains("\r\nCache-Control: no-store\r\n"));
    assert!(headers.ends_with("\r\nConnection: close"));
    let headers = headers.to_ascii_lowercase();
    assert!(!headers.contains("transfer-encoding"));
    assert!(!headers.contains("access-control-"));
    assert!(response.len() <= REQUEST_CAP);
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({
            "cpu_temp_c": null,
            "gpu_temp_c": 42.0,
            "load_1m": null,
            "cpu_busy_pct": 25.0,
            "free_ram_gb": 16.0,
            "free_vram_gb": 6.0,
            "disk_pct": 50.0,
            "slot_count": 3,
            "slot_categories": {"gpu_model": 1, "heavy_build": 2}
        })
    );
    server.abort();
}

#[test]
fn summary_uses_available_helper_and_clamps_cpu_utility() {
    let reading = Reading {
        cpu_temp_c: Some(51.0),
        cpu_temp_helper_online: Some(true),
        cpu_pct: Some(120.0),
        disk_volume: "C:".into(),
        ..Reading::default()
    };
    let summary = Summary::from_reading(&reading, []);
    assert_eq!(summary.cpu_temp_c, Some(51.0));
    assert_eq!(summary.cpu_busy_pct, Some(100.0));
    assert_eq!(summary.disk_pct, None);
}

#[tokio::test]
async fn maximum_sized_request_is_processed_and_oversized_request_is_closed() {
    let (bind, calls, server) = start_test(None, None).await;
    let prefix = format!("GET {ROUTE} HTTP/1.1\r\nX-Pad: ");
    let suffix = "\r\n\r\n";
    let padding = "a".repeat(REQUEST_CAP - prefix.len() - suffix.len());
    let at_cap = format!("{prefix}{padding}{suffix}");
    assert_status(&send(bind, &at_cap).await.unwrap(), 401);
    let oversize = format!("{prefix}{padding}a{suffix}");
    match send(bind, &oversize).await {
        Ok(response) => assert!(response.is_empty()),
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    server.abort();
}

#[tokio::test]
async fn slow_client_is_closed_at_absolute_two_second_deadline() {
    let (bind, _, server) = start_test(None, None).await;
    let mut client = TcpStream::connect(bind).await.unwrap();
    let started = Instant::now();
    client.write_all(b"GET ").await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    client.write_all(b"/v1").await.unwrap();
    let mut byte = [0];
    let closed = tokio::time::timeout(Duration::from_millis(1500), client.read(&mut byte))
        .await
        .unwrap();
    match closed {
        Ok(count) => assert_eq!(count, 0),
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
    }
    assert!(started.elapsed() >= Duration::from_millis(1900));
    assert!(started.elapsed() < Duration::from_millis(2450));
    server.abort();
}

#[tokio::test]
async fn a_connection_never_serves_a_second_request() {
    let (bind, calls, server) = start_test(None, Some("fixture-node")).await;
    let request = request(&fixture_token());
    let response = send(bind, &request.repeat(2)).await.unwrap();
    // Depending on segmentation, the first read may contain both requests.
    let statuses = response
        .windows(b"HTTP/1.1 ".len())
        .filter(|w| *w == b"HTTP/1.1 ")
        .count();
    assert_eq!(statuses, 1);
    assert!(calls.load(Ordering::Relaxed) <= 1);
    server.abort();
}

#[test]
fn no_config_is_disabled_and_open_acl_refuses_start() {
    let data = tempfile::tempdir().unwrap();
    assert!(Fleet::start(data.path()).unwrap().is_none());
    let file = data.path().join("fleet.json");
    std::fs::write(&file, "{}").unwrap();
    let grant = Command::new("icacls.exe")
        .arg(&file)
        .args(["/grant", "*S-1-1-0:(R)"])
        .output()
        .unwrap();
    assert!(grant.status.success());
    let error = Fleet::start(data.path())
        .err()
        .expect("public ACL was accepted");
    assert_eq!(
        error.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn rejects_bind_outside_tailscale_adapter() {
    // Exercise the native adapter lookup even without any tailnet fixture.
    let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    assert!(!windows::assigned_to_tailscale(ip).unwrap());
    let config = Config {
        bind: Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9876).into()),
        ..Config::default()
    };
    assert!(config.for_server(windows::assigned_to_tailscale).is_err());
}

#[test]
fn config_accepts_omarchy_and_brief_key_spellings() {
    for (node, token) in [("node_id", "inbound_token"), ("node", "token")] {
        let config: Config = serde_json::from_value(json!({
            "bind": null,
            "peers": [{"name": "fixture", (node): "fixture-node", (token): fixture_token()}]
        }))
        .unwrap();
        assert!(config.validate().is_ok());
        assert!(
            config
                .for_server(|_| panic!("disabled Fleet queried an adapter"))
                .unwrap()
                .is_none()
        );
    }
}
