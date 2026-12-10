use super::*;

#[test]
fn load_wins_over_busy_and_unknown_stays_unknown() {
    let mut s = Summary {
        load_1m: Some(1.25),
        cpu_busy_pct: Some(19.0),
        ..Default::default()
    };
    assert!(metrics(&s).ends_with("1-min load 1.25"));
    s.load_1m = None;
    assert!(metrics(&s).ends_with("CPU busy 19%"));
    s.cpu_busy_pct = None;
    assert!(metrics(&s).ends_with("1-min load —"));
}

#[test]
fn cards_keep_config_order_and_unreachable_has_no_readings_or_bar() {
    let ram = Summary {
        free_ram_gb: Some(8.0),
        ..Default::default()
    };
    let gpu = Summary {
        free_ram_gb: Some(64.0),
        free_vram_gb: Some(2.0),
        ..Default::default()
    };
    let cards = lines(
        &[
            ("This machine", Some(&ram)),
            ("Zeta", None),
            ("Alpha", Some(&gpu)),
        ],
        None,
        85.0,
    );
    assert_eq!(
        cards.iter().map(|l| l.title.as_str()).collect::<Vec<_>>(),
        [
            "This machine",
            "Zeta",
            "Alpha",
            "Room for the next job",
            "This machine",
            "Alpha"
        ]
    );
    assert!(
        matches!(&cards[1].fleet,Some(Row::Machine{status,readings}) if status=="Not reachable" && readings.is_empty())
    );
    assert!(matches!(
        cards[4].fleet,
        Some(Row::Room {
            fraction: 1.0,
            vram: false
        })
    ));
    assert!(matches!(
        cards[5].fleet,
        Some(Row::Room {
            fraction: 0.25,
            vram: true
        })
    ));
}

#[test]
fn zero_vram_is_a_reading_and_sub_gib_max_fills_track() {
    let zero = Summary {
        free_vram_gb: Some(0.0),
        free_ram_gb: Some(32.0),
        ..Default::default()
    };
    let small = Summary {
        free_ram_gb: Some(0.25),
        ..Default::default()
    };
    let rows = lines(
        &[("Local", Some(&zero)), ("Peer", Some(&small))],
        None,
        85.0,
    );
    assert!(matches!(
        rows[3].fleet,
        Some(Row::Room {
            fraction: 0.0,
            vram: true
        })
    ));
    assert!(matches!(
        rows[4].fleet,
        Some(Row::Room {
            fraction: 1.0,
            vram: false
        })
    ));
}
