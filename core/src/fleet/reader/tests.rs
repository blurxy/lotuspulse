use super::*;
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn payload() -> Value {
    json!({"cpu_temp_c":-40,"gpu_temp_c":150,"load_1m":100000,"cpu_busy_pct":100,
        "free_ram_gb":1000000,"free_vram_gb":10000,"disk_pct":0,"slot_count":100000,
        "slot_categories":{"gpu_model":123,"heavy_build":99877}})
}

fn response(body: &Value) -> Vec<u8> {
    let body = body.to_string();
    format!(
        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[test]
fn summary_accepts_bounds_and_only_exposes_protocol_fields() {
    let mut data = payload();
    assert_eq!(parse(&response(&data)).unwrap().slot_count, 100000);
    data["unrelated"] = json!(true);
    assert!(parse(&response(&data)).is_none());
    let mut nested = payload();
    nested["slot_categories"]["extra"] = json!(0);
    assert!(parse(&response(&nested)).is_none());
}

#[test]
fn rejects_invalid_readings_categories_and_framing() {
    for (field, lower, upper) in [
        ("cpu_temp_c", -41, 151),
        ("gpu_temp_c", -41, 151),
        ("load_1m", -1, 100001),
        ("cpu_busy_pct", -1, 101),
        ("free_ram_gb", -1, 1000001),
        ("free_vram_gb", -1, 10001),
        ("disk_pct", -1, 101),
    ] {
        for n in [lower, upper] {
            let mut p = payload();
            p[field] = json!(n);
            assert!(parse(&response(&p)).is_none(), "{field}");
        }
    }
    for (n, gpu, build) in [(100001, 100001, 0), (3, 1, 1), (0, usize::MAX, 1)] {
        let mut p = payload();
        p["slot_count"] = json!(n);
        p["slot_categories"] = json!({"gpu_model":gpu,"heavy_build":build});
        assert!(parse(&response(&p)).is_none());
    }
    for header in [
        "Transfer-Encoding: chunked",
        "Content-Encoding: gzip",
        "Content-Length: 0",
    ] {
        let data = String::from_utf8(response(&payload())).unwrap().replacen(
            "200 OK\r\n",
            &format!("200 OK\r\n{header}\r\n"),
            1,
        );
        assert!(parse(data.as_bytes()).is_none());
    }
    for bytes in [
        b"HTTP/1.0".as_slice(),
        b"HTTP/1.0 503 Down\r\n\r\n",
        b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\n{",
    ] {
        assert!(parse(bytes).is_none());
    }
}

#[test]
fn response_cap_includes_headers_and_accepts_exactly_four_kib() {
    let base = String::from_utf8(response(&payload())).unwrap();
    let prefix = "X-Pad: \r\n";
    let padded = base.replacen(
        "200 OK\r\n",
        &format!(
            "200 OK\r\nX-Pad: {}\r\n",
            "x".repeat(RESPONSE_CAP - base.len() - prefix.len())
        ),
        1,
    );
    assert_eq!(padded.len(), RESPONSE_CAP);
    assert!(parse(padded.as_bytes()).is_some());
    assert!(parse(padded.replacen("X-Pad: ", "X-Pad: x", 1).as_bytes()).is_none());
}

fn peer(address: SocketAddr) -> Peer {
    Peer {
        name: "Fixture".into(),
        node_id: Some("fixture-node".into()),
        address: Some(address),
        outbound_token: Some("0".repeat(64)),
        inbound_token: None,
    }
}

#[tokio::test]
async fn mismatched_pin_never_opens_the_token_transport() {
    let server = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    assert!(
        probe(peer(server.local_addr().unwrap()), |_| async {
            Some("other-fixture".into())
        })
        .await
        .is_none()
    );
    assert!(
        timeout(Duration::from_millis(50), server.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn next_probe_times_out_and_replaces_previous_live_value() {
    let server = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = server.accept().await.unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.unwrap();
            request.push(byte[0]);
        }
        assert!(
            request
                .windows(b"Authorization: Bearer ".len())
                .any(|s| s == b"Authorization: Bearer ")
        );
        stream.write_all(&response(&payload())).await.unwrap();
        drop(stream);
        let (_stalled, _) = server.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    let pin = |_| async { Some("fixture-node".into()) };
    let mut status = PeerStatus {
        name: "Fixture".into(),
        summary: probe(peer(address), pin).await,
    };
    assert!(status.summary.is_some());
    let at = Instant::now();
    status.summary = probe(peer(address), pin).await;
    assert!(status.summary.is_none());
    assert!(at.elapsed() >= DEADLINE && at.elapsed() < DEADLINE + Duration::from_secs(1));
    task.abort();
}

#[tokio::test]
async fn peers_connect_concurrently_and_return_in_configuration_order() {
    let server = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = server.local_addr().unwrap();
    let first = Peer {
        name: "Zeta".into(),
        ..peer(address)
    };
    let second = Peer {
        name: "Alpha".into(),
        ..peer(address)
    };
    let task = tokio::spawn(async move {
        // Neither client gets a response until both have connected.
        let (mut a, _) = server.accept().await.unwrap();
        let (mut b, _) = server.accept().await.unwrap();
        for stream in [&mut b, &mut a] {
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
            }
            stream.write_all(&response(&payload())).await.unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    let result = poll(
        Config {
            bind: None,
            peers: vec![first, second],
        },
        |_| async { Some("fixture-node".into()) },
    )
    .await;
    assert_eq!(
        result
            .peers
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["Zeta", "Alpha"]
    );
    assert!(result.peers.iter().all(|p| p.summary.is_some()));
    task.await.unwrap();
}

#[test]
fn snapshot_expires_after_deadline_and_interval() {
    assert!(
        !FleetSnapshot {
            peers: vec![],
            checked: Instant::now() - PERIOD - DEADLINE - Duration::from_millis(1)
        }
        .fresh()
    );
}
