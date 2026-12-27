use oxos::docker::api::{parse_bytes, parse_duration_ns, patch_swarm_spec};

const SECOND: u64 = 1_000_000_000;

#[test]
fn parses_compound_and_simple_durations() {
    for (input, expected) in [
        ("1m30s", 90 * SECOND),
        ("1h2m3s", 3_723 * SECOND),
        ("1.5s", 1_500_000_000),
        ("500ms", 500_000_000),
        ("250ns", 250),
        ("0s", 0),
        ("0", 0),
    ] {
        assert_eq!(parse_duration_ns(input).unwrap(), expected, "{input}");
    }
}

#[test]
fn rejects_unreadable_durations() {
    for input in ["", "soon", "10", "1m30", "s", "-1s", "1d", "99999999999h"] {
        assert!(parse_duration_ns(input).is_err(), "{input}");
    }
}

#[test]
fn parses_sizes_with_every_suffix_spelling() {
    for (input, expected) in [
        ("512", 512),
        ("512b", 512),
        ("512k", 512 << 10),
        ("512m", 512 << 20),
        ("512mb", 512 << 20),
        ("512MiB", 512 << 20),
        ("1.5g", 3 << 29),
        ("2GB", 2 << 30),
        ("0", 0),
    ] {
        assert_eq!(parse_bytes(input).unwrap(), expected, "{input}");
    }
}

#[test]
fn an_unreadable_size_never_becomes_unlimited() {
    for input in ["", "mb", "512xb", "-1m", "0.1", "1..5g", "99999999999g"] {
        assert!(parse_bytes(input).is_err(), "{input}");
    }
}

#[test]
fn swarm_update_accepts_a_compound_duration() {
    let mut spec = serde_json::json!({});
    let args: Vec<String> = ["swarm", "update", "--dispatcher-heartbeat", "1m30s"]
        .map(String::from)
        .to_vec();
    patch_swarm_spec(&mut spec, &args).unwrap();
    assert_eq!(spec["Dispatcher"]["HeartbeatPeriod"], 90 * SECOND);
}
