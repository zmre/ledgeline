//! Tests for [`super`]: every clock is fake and every file synthetic.

use super::*;

/// Epoch seconds of an RFC 3339 UTC time, e.g. `2026-12-14T15:00:00Z`.
fn at(text: &str) -> i64 {
    epoch_of(&text.parse::<Datetime>().expect("datetime")).expect("valid")
}

fn date(text: &str) -> SyncDate {
    SyncDate::from_iso(text).expect("date")
}

fn id(text: &str) -> DeviceId {
    DeviceId::parse(text).expect("device id")
}

/// The fake "now" most tests use.
fn now() -> i64 {
    at("2026-12-14T15:00:00Z")
}

fn parse_ok(text: &str) -> Parsed<DeviceFile> {
    parse(text).expect("parses")
}

const A: &str = "aaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbb";

const FULL: &str = r#"
version = 1
device = "7f3c9a41e2b8"
updated = 2026-12-14T15:02:11Z

[connection.simplefin-main]
last_success = 2026-12-14T15:02:11Z
fetched_through = 2026-12-14
requests = [2026-12-14T09:00:03Z, 2026-12-14T15:02:00Z]
running = { started = 2026-12-14T15:01:40Z, expires = 2026-12-14T15:11:40Z, app = "reporter" }

[source.amazon]
last_success = 2026-12-14T15:02:09Z
fetched_through = 2026-12-13
seen = ["2026-12-01 112-3345-2", "2026-12-01 112-3345-1"]
latest = { date = 2026-12-13, count = 2 }
files = [{ path = "2026/imports/amazon-dec.csv", size = 18231, modified = 2026-12-13T21:04:00Z }]
"#;

// ---------------------------------------------------------------------------
// Parse and serialize
// ---------------------------------------------------------------------------

#[test]
fn it_reads_every_field() {
    let parsed = parse_ok(FULL);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let file = parsed.value;
    assert_eq!(file.device, id("7f3c9a41e2b8"));
    assert_eq!(file.updated, at("2026-12-14T15:02:11Z"));
    let conn = &file.connections["simplefin-main"];
    assert_eq!(conn.progress.last_success, Some(at("2026-12-14T15:02:11Z")));
    assert_eq!(conn.progress.fetched_through, Some(date("2026-12-14")));
    assert_eq!(
        conn.requests,
        vec![at("2026-12-14T09:00:03Z"), at("2026-12-14T15:02:00Z")]
    );
    assert_eq!(
        conn.progress.running,
        Some(Claim {
            started: at("2026-12-14T15:01:40Z"),
            renewed: None,
            expires: at("2026-12-14T15:11:40Z"),
            app: App::Reporter,
        })
    );
    let source = &file.sources["amazon"];
    assert_eq!(source.dedup.seen.len(), 2);
    assert_eq!(
        source.dedup.latest,
        Some(Latest {
            date: date("2026-12-13"),
            count: 2
        })
    );
    assert_eq!(
        source.dedup.files,
        vec![FileStamp {
            path: "2026/imports/amazon-dec.csv".into(),
            size: 18231,
            modified: at("2026-12-13T21:04:00Z"),
        }]
    );
}

#[test]
fn it_round_trips_through_serialize() {
    let file = parse_ok(FULL).value;
    let text = serialize(&file);
    let again = parse_ok(&text);
    assert!(again.warnings.is_empty(), "{:?}", again.warnings);
    assert_eq!(again.value, file);
    // Serializing is stable: the same file gives the same bytes.
    assert_eq!(serialize(&again.value), text);
}

#[test]
fn it_serializes_in_a_stable_diff_friendly_order() {
    let mut file = DeviceFile::new(id("7f3c9a41e2b8"), at("2026-12-14T15:02:11Z"));
    for source in ["zeta", "alpha"] {
        file.record_run(
            Unit::Source(source),
            at("2026-12-14T15:02:09Z"),
            Some(date("2026-12-13")),
            Dedup {
                seen: ["2026-12-01 b", "2026-12-01 a"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                latest: None,
                files: Vec::new(),
            },
        );
    }
    file.record_request("conn", at("2026-12-14T15:02:00Z"));
    file.record_request("conn", at("2026-12-14T09:00:03Z"));
    file.updated = at("2026-12-14T15:02:11Z");
    let text = serialize(&file);
    let expected = "\
# Ledgeline sync state for one device. Each device writes only its own file;
# Ledgeline reads them all. Safe to delete: the device starts afresh.
version = 1
device = \"7f3c9a41e2b8\"
updated = 2026-12-14T15:02:11Z

[connection.conn]
requests = [
  2026-12-14T09:00:03Z,
  2026-12-14T15:02:00Z,
]

[source.alpha]
last_success = 2026-12-14T15:02:09Z
fetched_through = 2026-12-13
seen = [
  \"2026-12-01 a\",
  \"2026-12-01 b\",
]

[source.zeta]
last_success = 2026-12-14T15:02:09Z
fetched_through = 2026-12-13
seen = [
  \"2026-12-01 a\",
  \"2026-12-01 b\",
]
";
    assert_eq!(text, expected);
}

#[test]
fn it_writes_claims_and_latest_inline() {
    let mut file = DeviceFile::new(id(A), now());
    file.set_claim(Unit::Connection("c1"), App::Ledgeline, now());
    file.sources.insert(
        "s1".into(),
        SourceState {
            dedup: Dedup {
                latest: Some(Latest {
                    date: date("2026-12-13"),
                    count: 3,
                }),
                ..Dedup::default()
            },
            ..SourceState::default()
        },
    );
    let text = serialize(&file);
    assert!(
        text.contains(
            "running = { started = 2026-12-14T15:00:00Z, expires = 2026-12-14T15:10:00Z, app = \"ledgeline\" }"
        ),
        "{text}"
    );
    assert!(
        text.contains("latest = { date = 2026-12-13, count = 3 }"),
        "{text}"
    );
    assert_eq!(parse_ok(&text).value, file);
}

#[test]
fn an_empty_file_round_trips() {
    let file = DeviceFile::new(id(A), now());
    assert_eq!(parse_ok(&serialize(&file)).value, file);
}

#[test]
fn it_reads_offsets_and_tables_of_files() {
    let text = r#"
version = 1
device = "aaaaaaaaaaaa"
updated = 2026-12-14T10:00:00-05:00
some_future_key = "ignored"

[source.s]
last_success = 2026-12-14T16:00:00+01:00
future_field = [1, 2]

[[source.s.files]]
path = "in/a.csv"
size = 1
modified = 2026-12-01T00:00:00Z
"#;
    let parsed = parse_ok(text);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(parsed.value.updated, now());
    let source = &parsed.value.sources["s"];
    assert_eq!(source.progress.last_success, Some(now()));
    assert_eq!(source.dedup.files.len(), 1);
}

// ---------------------------------------------------------------------------
// Hostile files
// ---------------------------------------------------------------------------

#[test]
fn a_huge_file_is_refused_before_parsing() {
    let text = format!(
        "version = 1\ndevice = \"{A}\"\n#{}",
        "x".repeat(MAX_FILE_BYTES)
    );
    assert!(matches!(
        parse(&text),
        Err(DeviceFileError::TooLarge { .. })
    ));
}

#[test]
fn garbage_is_an_error_not_a_panic() {
    for text in [
        "\u{0}\u{1}\u{2}",
        "[[[",
        "version = ",
        "\u{202E}version = 1 = 2",
    ] {
        assert!(
            matches!(parse(text), Err(DeviceFileError::InvalidToml(_))),
            "{text:?}"
        );
    }
    let error = parse("x = \"\u{202E}\n").expect_err("invalid");
    assert!(!error.to_string().contains('\u{202E}'));
}

#[test]
fn version_and_device_are_required() {
    assert_eq!(
        parse(&format!("device = \"{A}\"")),
        Err(DeviceFileError::Version)
    );
    assert_eq!(
        parse(&format!("version = 2\ndevice = \"{A}\"")),
        Err(DeviceFileError::Version)
    );
    assert_eq!(
        parse(&format!("version = \"1\"\ndevice = \"{A}\"")),
        Err(DeviceFileError::Version)
    );
    for device in [
        "",
        "AAAAAAAAAAAA",
        "aaaaaaaaaaa",
        "aaaaaaaaaaaaa",
        "gggggggggggg",
        "../../etc/pa",
    ] {
        assert_eq!(
            parse(&format!("version = 1\ndevice = \"{device}\"")),
            Err(DeviceFileError::Device),
            "{device}"
        );
    }
    assert_eq!(
        parse("version = 1\ndevice = 7"),
        Err(DeviceFileError::Device)
    );
}

#[test]
fn bad_ids_are_dropped_with_a_warning() {
    let text = format!(
        r#"
version = 1
device = "{A}"
[connection."has space"]
last_success = 2026-12-14T15:00:00Z
[connection."{long}"]
last_success = 2026-12-14T15:00:00Z
[connection.ok]
last_success = 2026-12-14T15:00:00Z
[source."a/b"]
last_success = 2026-12-14T15:00:00Z
[source.fine]
"#,
        long = "x".repeat(65)
    );
    let parsed = parse_ok(&text);
    assert_eq!(
        parsed.value.connections.keys().collect::<Vec<_>>(),
        vec!["ok"]
    );
    assert_eq!(
        parsed.value.sources.keys().collect::<Vec<_>>(),
        vec!["fine"]
    );
    assert_eq!(parsed.warnings.len(), 3, "{:?}", parsed.warnings);
}

#[test]
fn wrong_types_drop_only_the_field() {
    let text = format!(
        r#"
version = 1
device = "{A}"
updated = "yesterday"
connection = {{ c1 = {{ last_success = 5, fetched_through = 2026-12-14T00:00:00Z, requests = "many", running = {{ started = 2026-12-14T15:00:00Z }} }}, c2 = 3 }}

[source.s]
last_success = 2026-12-14T15:00:00Z
seen = ["2026-12-01 ok", 7, "no-date", "2026-13-01 bad month", "2026-12-01 ", "2026-12-01 a\nb"]
latest = {{ date = 2026-12-01, count = 0 }}
files = [
  {{ path = "ok.csv", size = 1, modified = 2026-12-01T00:00:00Z }},
  {{ path = "../escape.csv", size = 1, modified = 2026-12-01T00:00:00Z }},
  {{ path = "/abs.csv", size = 1, modified = 2026-12-01T00:00:00Z }},
  {{ path = ".hidden.csv", size = 1, modified = 2026-12-01T00:00:00Z }},
  {{ path = "neg.csv", size = -1, modified = 2026-12-01T00:00:00Z }},
  {{ path = "nodate.csv", size = 1 }},
  "not a table",
]
"#
    );
    let parsed = parse_ok(&text);
    let file = &parsed.value;
    assert_eq!(file.updated, 0);
    let c1 = &file.connections["c1"];
    assert_eq!(*c1, ConnectionState::default());
    assert!(!file.connections.contains_key("c2"));
    let s = &file.sources["s"];
    assert_eq!(s.progress.last_success, Some(now()));
    assert_eq!(
        s.dedup.seen.iter().collect::<Vec<_>>(),
        vec!["2026-12-01 ok"]
    );
    assert_eq!(s.dedup.latest, None);
    assert_eq!(
        s.dedup
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["ok.csv"]
    );
    // updated, last_success, fetched_through, requests, running, c2, seen,
    // latest, files.
    assert_eq!(parsed.warnings.len(), 9, "{:#?}", parsed.warnings);
}

#[test]
fn an_unknown_app_is_unknown_not_an_error() {
    let text = format!(
        r#"
version = 1
device = "{A}"
[connection.c]
running = {{ started = 2026-12-14T15:00:00Z, expires = 2026-12-14T15:05:00Z, app = "toaster" }}
[connection.d]
running = {{ started = 2026-12-14T15:00:00Z, expires = 2026-12-14T15:05:00Z }}
"#
    );
    let parsed = parse_ok(&text);
    assert!(parsed.warnings.is_empty());
    for c in ["c", "d"] {
        assert_eq!(
            parsed.value.connections[c].progress.running.map(|r| r.app),
            Some(App::Unknown)
        );
    }
}

#[test]
fn a_flood_of_requests_and_warnings_is_capped() {
    let requests = (0..1_500)
        .map(|i| datetime_of(now() - i).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let bad = (0..200)
        .map(|i| format!("[connection.\"bad {i}\"]\n"))
        .collect::<String>();
    let text =
        format!("version = 1\ndevice = \"{A}\"\n[connection.c]\nrequests = [{requests}]\n{bad}");
    let parsed = parse_ok(&text);
    let kept = &parsed.value.connections["c"].requests;
    assert_eq!(kept.len(), MAX_REQUESTS);
    assert_eq!(kept.last(), Some(&now()), "the newest are kept");
    assert_eq!(parsed.warnings.len(), MAX_WARNINGS + 1);
    assert!(parsed.warnings.last().is_some_and(|w| w.contains("more")));
}

#[test]
fn far_future_times_and_ten_year_claims_are_clamped() {
    let text = format!(
        r#"
version = 1
device = "{A}"
[connection.c]
last_success = 9999-12-31T23:59:59Z
fetched_through = 9999-12-31
requests = [9999-12-31T23:59:59Z]
running = {{ started = 2026-12-14T14:59:00Z, expires = 2036-12-14T15:00:00Z, app = "cli" }}
[connection.later]
running = {{ started = 2026-12-14T16:00:00Z, expires = 2026-12-14T16:05:00Z }}
"#
    );
    let file = parse_ok(&text).value;
    let merged = merge([&file], now());
    let progress = merged.progress(Unit::Connection("c")).expect("merged");
    assert_eq!(progress.last_success, None, "a future success is dropped");
    assert_eq!(merged.warnings.len(), 1, "{:?}", merged.warnings);
    assert_eq!(
        progress.fetched_through,
        Some(date("2026-12-15")),
        "at most tomorrow"
    );
    assert_eq!(requests_today(&merged, "c", now()), 1);
    assert_eq!(
        progress.claims[0].expires,
        at("2026-12-14T15:09:00Z"),
        "capped at started + TTL"
    );
    // The ten-year claim is gone ten minutes after it started.
    let later = merge([&file], at("2026-12-14T15:09:00Z"));
    assert_eq!(
        claim_status(
            &later,
            Unit::Connection("c"),
            &id(B),
            at("2026-12-14T15:09:00Z")
        ),
        ClaimStatus::Free
    );
    // A claim that starts an hour from now is ignored outright.
    assert!(
        merged
            .progress(Unit::Connection("later"))
            .is_some_and(|p| p.claims.is_empty())
    );
}

#[test]
fn a_claim_slightly_in_the_future_is_within_the_skew() {
    let mut other = DeviceFile::new(id(B), now());
    other.set_claim(Unit::Source("s"), App::Reporter, now() + CLOCK_SKEW_SECS);
    let merged = merge([&other], now());
    assert!(matches!(
        claim_status(&merged, Unit::Source("s"), &id(A), now()),
        ClaimStatus::HeldElsewhere { .. }
    ));
}

#[test]
fn times_at_the_edges_of_toml_serialize_without_panicking() {
    let mut file = DeviceFile::new(id(A), i64::MAX);
    file.record_request("c", i64::MIN);
    file.set_claim(Unit::Source("s"), App::Cli, i64::MAX);
    file.record_run(
        Unit::Source("t"),
        -5,
        Some(SyncDate::from_days(i64::MAX / 2)),
        Dedup::default(),
    );
    file.updated = i64::MAX;
    let text = serialize(&file);
    let back = parse_ok(&text);
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    assert_eq!(back.value.updated, MAX_EPOCH);
}

// ---------------------------------------------------------------------------
// File names
// ---------------------------------------------------------------------------

#[test]
fn file_names_and_conflict_copies() {
    assert_eq!(file_name(&id(A)), ".ledgeline-sync-aaaaaaaaaaaa.toml");
    assert_eq!(
        DeviceId::from_bytes([0x7f, 0x3c, 0x9a, 0x41, 0xe2, 0xb8]),
        id("7f3c9a41e2b8")
    );
    for good in [
        ".ledgeline-sync-7f3c9a41e2b8.toml",
        ".ledgeline-sync-7f3c9a41e2b8 (conflicted copy).toml",
        ".ledgeline-sync-7f3c9a41e2b8 (Pat's conflicted copy 2026-12-14).toml",
        ".ledgeline-sync-7f3c9a41e2b8 (1).toml",
        ".ledgeline-sync-7f3c9a41e2b8 2.toml",
        ".ledgeline-sync-7f3c9a41e2b8 12.toml",
    ] {
        assert!(is_device_file(good), "{good}");
    }
    for bad in [
        "ledgeline-sync-7f3c9a41e2b8.toml",
        ".ledgeline-sync-7f3c9a41e2b8.toml.tmp",
        ".ledgeline-sync-7f3c9a41e2b8.json",
        ".ledgeline-sync-7F3C9A41E2B8.toml",
        ".ledgeline-sync-7f3c9a41e2b.toml",
        ".ledgeline-sync-7f3c9a41e2b8x.toml",
        ".ledgeline-sync-7f3c9a41e2b8 .toml",
        ".ledgeline-sync-7f3c9a41e2b8 ().toml",
        ".ledgeline-sync-7f3c9a41e2b8 (a/b).toml",
        ".ledgeline-sync-7f3c9a41e2b8 2x.toml",
        ".ledgeline-sync-7f3c9a41e2b8 12345.toml",
        ".ledgeline-sync-.toml",
        ".ledgeline-sync-ééééééé.toml",
        "ledgeline.toml",
        "",
    ] {
        assert!(!is_device_file(bad), "{bad}");
    }
}

#[test]
fn the_device_comes_from_inside_the_file() {
    // Whatever a copy is called, its `device` is what counts.
    let copy = parse_ok(&format!("version = 1\ndevice = \"{B}\"\n")).value;
    assert_eq!(copy.device, id(B));
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

fn source_file(device: &str, last: &str, through: &str, seen: &[&str]) -> DeviceFile {
    let mut file = DeviceFile::new(id(device), at(last));
    file.record_run(
        Unit::Source("s"),
        at(last),
        Some(date(through)),
        Dedup {
            seen: seen.iter().map(|s| (*s).to_string()).collect(),
            latest: None,
            files: vec![FileStamp {
                path: format!("{device}.csv"),
                size: 1,
                modified: at(last),
            }],
        },
    );
    file
}

#[test]
fn it_unites_seen_and_takes_the_newest_times() {
    let a = source_file(
        A,
        "2026-12-14T10:00:00Z",
        "2026-12-13",
        &["2026-12-01 1", "2026-12-01 2"],
    );
    let b = source_file(
        B,
        "2026-12-14T12:00:00Z",
        "2026-12-12",
        &["2026-12-01 2", "2026-12-02 3"],
    );
    let merged = merge([&a, &b], now());
    let s = &merged.sources["s"];
    assert_eq!(s.dedup.seen.len(), 3);
    assert_eq!(
        s.progress.last_success,
        Some(Success {
            at: at("2026-12-14T12:00:00Z"),
            device: id(B)
        })
    );
    assert_eq!(
        fetch_start(&merged, Unit::Source("s")),
        Some(date("2026-12-13"))
    );
    // `files` comes from the entry with the newest success: B's.
    assert_eq!(s.dedup.files[0].path, "bbbbbbbbbbbb.csv");
    // Order of the inputs doesn't matter.
    assert_eq!(merge([&b, &a], now()), merged);
}

#[test]
fn files_tie_breaks_on_the_lower_device() {
    let a = source_file(A, "2026-12-14T10:00:00Z", "2026-12-13", &[]);
    let b = source_file(B, "2026-12-14T10:00:00Z", "2026-12-13", &[]);
    for order in [[&a, &b], [&b, &a]] {
        let merged = merge(order, now());
        assert_eq!(merged.sources["s"].dedup.files[0].path, "aaaaaaaaaaaa.csv");
        assert_eq!(
            merged.sources["s"]
                .progress
                .last_success
                .as_ref()
                .map(|s| s.device.clone()),
            Some(id(A))
        );
    }
}

#[test]
fn latest_takes_the_newest_date_then_the_larger_count() {
    let with_latest = |device: &str, day: &str, count: u32| {
        let mut file = DeviceFile::new(id(device), now());
        file.record_run(
            Unit::Source("s"),
            now(),
            None,
            Dedup {
                latest: Some(Latest {
                    date: date(day),
                    count,
                }),
                ..Dedup::default()
            },
        );
        file
    };
    let older = with_latest(A, "2026-12-10", 9);
    let newer = with_latest(B, "2026-12-12", 1);
    let newer_more = with_latest(A, "2026-12-12", 3);
    let merged = merge([&older, &newer, &newer_more], now());
    assert_eq!(
        merged.sources["s"].dedup.latest,
        Some(Latest {
            date: date("2026-12-12"),
            count: 3
        })
    );
}

#[test]
fn conflict_copies_of_one_device_are_not_double_counted() {
    // Device A wrote its file, then two copies diverged: each kept the shared
    // history and one added a request of its own.
    let mut base = DeviceFile::new(id(A), now());
    // A multi-window fetch sends several requests within one second.
    let burst = at("2026-12-14T09:00:00Z");
    for _ in 0..3 {
        base.record_request("c", burst);
    }
    base.record_run(
        Unit::Source("s"),
        at("2026-12-14T09:00:00Z"),
        Some(date("2026-12-13")),
        Dedup {
            seen: ["2026-12-01 1".to_string()].into(),
            ..Dedup::default()
        },
    );
    let mut copy = base.clone();
    copy.record_request("c", at("2026-12-14T11:00:00Z"));
    let mut original = base.clone();
    original.record_request("c", at("2026-12-14T12:00:00Z"));

    let merged = merge([&base, &copy, &original], now());
    assert_eq!(
        requests_today(&merged, "c", now()),
        5,
        "the burst of 3 once, plus one from each copy"
    );
    assert_eq!(merged.sources["s"].dedup.seen.len(), 1);
}

#[test]
fn requests_add_up_across_devices_by_utc_day() {
    let mut a = DeviceFile::new(id(A), now());
    let mut b = DeviceFile::new(id(B), now());
    a.record_request("c", at("2026-12-13T23:59:59Z")); // yesterday
    a.record_request("c", at("2026-12-14T00:00:00Z"));
    a.record_request("c", at("2026-12-14T08:00:00Z"));
    // Two devices sending in the same second are two requests.
    b.record_request("c", at("2026-12-14T08:00:00Z"));
    b.record_request("other", at("2026-12-14T08:00:00Z"));
    let merged = merge([&a, &b], now());
    assert_eq!(requests_today(&merged, "c", now()), 3);
    assert_eq!(requests_today(&merged, "other", now()), 1);
    assert_eq!(requests_today(&merged, "missing", now()), 0);
    assert_eq!(
        requests_today(&merged, "c", at("2026-12-13T12:00:00Z")),
        1,
        "yesterday's count"
    );
    assert_eq!(
        requests_today(&merged, "c", at("2026-12-15T00:00:00Z")),
        0,
        "midnight UTC resets it"
    );
}

#[test]
fn pruning_keeps_the_last_three_utc_days() {
    let mut file = DeviceFile::new(id(A), now());
    for when in [
        "2026-12-11T23:59:59Z",
        "2026-12-12T00:00:00Z",
        "2026-12-13T12:00:00Z",
        "2026-12-14T01:00:00Z",
    ] {
        file.connections
            .entry("c".into())
            .or_default()
            .requests
            .push(at(when));
    }
    file.prune_requests(now());
    assert_eq!(
        file.connections["c"].requests,
        vec![
            at("2026-12-12T00:00:00Z"),
            at("2026-12-13T12:00:00Z"),
            at("2026-12-14T01:00:00Z")
        ]
    );
}

// ---------------------------------------------------------------------------
// Lock
// ---------------------------------------------------------------------------

#[test]
fn claim_status_ignores_my_own_claims() {
    let mut mine = DeviceFile::new(id(A), now());
    mine.set_claim(Unit::Connection("c"), App::Ledgeline, now());
    let merged = merge([&mine], now());
    assert_eq!(
        claim_status(&merged, Unit::Connection("c"), &id(A), now()),
        ClaimStatus::Free
    );
    assert_eq!(
        claim_status(&merged, Unit::Connection("c"), &id(B), now()),
        ClaimStatus::HeldElsewhere {
            device: id(A),
            app: App::Ledgeline,
            since: now()
        }
    );
    assert_eq!(
        claim_status(&merged, Unit::Connection("nobody"), &id(B), now()),
        ClaimStatus::Free
    );
}

#[test]
fn claims_at_the_same_second_go_to_the_lower_device() {
    let mut a = DeviceFile::new(id(A), now());
    let mut b = DeviceFile::new(id(B), now());
    a.set_claim(Unit::Source("s"), App::Reporter, now());
    b.set_claim(Unit::Source("s"), App::Ledgeline, now());
    for order in [[&a, &b], [&b, &a]] {
        let merged = merge(order, now() + 5);
        assert_eq!(
            settle_winner(&merged, Unit::Source("s"), now() + 5),
            Some(id(A))
        );
        assert_eq!(merged.sources["s"].progress.claims.len(), 2);
    }
}

#[test]
fn the_earlier_claim_wins_whatever_the_device() {
    let mut a = DeviceFile::new(id(A), now());
    let mut b = DeviceFile::new(id(B), now());
    a.set_claim(Unit::Source("s"), App::Reporter, now() + 1);
    b.set_claim(Unit::Source("s"), App::Ledgeline, now());
    let merged = merge([&a, &b], now() + 5);
    assert_eq!(
        settle_winner(&merged, Unit::Source("s"), now() + 5),
        Some(id(B))
    );
    // A, having lost, sees B holding it.
    assert_eq!(
        claim_status(&merged, Unit::Source("s"), &id(A), now() + 5),
        ClaimStatus::HeldElsewhere {
            device: id(B),
            app: App::Ledgeline,
            since: now()
        }
    );
}

#[test]
fn expired_claims_are_ignored() {
    let mut b = DeviceFile::new(id(B), now());
    b.set_claim(Unit::Connection("c"), App::Cli, now());
    let after = now() + CLAIM_TTL_SECS;
    let merged = merge([&b], after);
    assert!(merged.connections["c"].progress.claims.is_empty());
    assert_eq!(settle_winner(&merged, Unit::Connection("c"), after), None);
    // A merge from earlier, asked later, also lets it lapse.
    let earlier = merge([&b], now());
    assert_eq!(
        claim_status(&earlier, Unit::Connection("c"), &id(A), after),
        ClaimStatus::Free
    );
}

#[test]
fn renewing_outlives_the_ttl_and_clearing_removes_the_claim() {
    let mut file = DeviceFile::new(id(A), now());
    assert!(!file.renew_claim(Unit::Source("s"), now()));
    file.set_claim(Unit::Source("s"), App::Reporter, now());
    assert!(file.renew_claim(Unit::Source("s"), now() + 120));
    let claim = file
        .progress(Unit::Source("s"))
        .and_then(|p| p.running)
        .expect("claim");
    assert_eq!(claim.started, now(), "started stays: it orders the settle");
    assert_eq!(claim.renewed, Some(now() + 120));
    assert_eq!(claim.expires, now() + 120 + CLAIM_TTL_SECS);
    assert_eq!(file.updated, now() + 120);
    // Renewed, it survives past the first expiry...
    let merged = merge([&file], now() + CLAIM_TTL_SECS + 60);
    assert_eq!(
        settle_winner(&merged, Unit::Source("s"), now() + CLAIM_TTL_SECS + 60),
        Some(id(A))
    );
    file.clear_claim(Unit::Source("s"), now() + 200);
    assert_eq!(
        file.progress(Unit::Source("s")).and_then(|p| p.running),
        None
    );
    assert!(!file.renew_claim(Unit::Source("s"), now() + 300));
}

// ---------------------------------------------------------------------------
// Schedule
// ---------------------------------------------------------------------------

#[test]
fn two_devices_take_turns() {
    let every = 6;
    let unit = Unit::Connection("c");
    let mut a = DeviceFile::new(id(A), now());
    let mut b = DeviceFile::new(id(B), now());
    let hour = |h: i64| now() + h * HOUR;

    // Nobody has synced: both see it due. A wins and runs.
    assert!(is_due(&merge([&a, &b], hour(0)), unit, every, hour(0)));
    a.record_run(unit, hour(0), Some(date("2026-12-14")), Dedup::default());

    // B checks an hour later: not due, because A synced.
    assert!(!is_due(&merge([&a, &b], hour(1)), unit, every, hour(1)));
    // At A's sync + 6 h it is due for whoever looks first: B this time.
    assert!(is_due(&merge([&a, &b], hour(6)), unit, every, hour(6)));
    b.record_run(unit, hour(6), Some(date("2026-12-14")), Dedup::default());
    // Now A must wait for B's interval.
    assert!(!is_due(&merge([&a, &b], hour(7)), unit, every, hour(7)));
    let merged = merge([&a, &b], hour(7));
    assert_eq!(
        merged.connections["c"].progress.last_success,
        Some(Success {
            at: hour(6),
            device: id(B)
        })
    );
    assert!(is_due(&merge([&a, &b], hour(12)), unit, every, hour(12)));
}

#[test]
fn a_recorded_run_clears_the_claim_and_moves_forward_only() {
    let mut file = DeviceFile::new(id(A), now());
    let unit = Unit::Source("s");
    file.set_claim(unit, App::Ledgeline, now());
    file.record_run(
        unit,
        now() + 60,
        Some(date("2026-12-14")),
        Dedup {
            seen: ["2026-12-01 1".to_string()].into(),
            latest: Some(Latest {
                date: date("2026-12-14"),
                count: 2,
            }),
            files: vec![FileStamp {
                path: "a.csv".into(),
                size: 3,
                modified: now(),
            }],
        },
    );
    file.record_run(
        unit,
        now() + 120,
        Some(date("2026-12-10")),
        Dedup {
            seen: ["2026-12-02 2".to_string()].into(),
            latest: Some(Latest {
                date: date("2026-12-13"),
                count: 5,
            }),
            files: Vec::new(),
        },
    );
    let progress = file.progress(unit).expect("progress");
    assert_eq!(progress.running, None);
    assert_eq!(progress.last_success, Some(now() + 120));
    assert_eq!(progress.fetched_through, Some(date("2026-12-14")));
    let dedup = &file.sources["s"].dedup;
    assert_eq!(dedup.seen.len(), 2);
    assert_eq!(dedup.latest.map(|l| l.count), Some(2));
    assert!(dedup.files.is_empty(), "files are replaced");
    assert_eq!(file.updated, now() + 120);
}

#[test]
fn a_connection_run_ignores_dedup() {
    let mut file = DeviceFile::new(id(A), now());
    file.record_run(
        Unit::Connection("c"),
        now(),
        None,
        Dedup {
            seen: ["2026-12-01 1".to_string()].into(),
            ..Dedup::default()
        },
    );
    assert!(file.sources.is_empty());
    assert_eq!(file.connections["c"].progress.last_success, Some(now()));
}

// ---------------------------------------------------------------------------
// hledger's dedup files
// ---------------------------------------------------------------------------

#[test]
fn seen_text_round_trips() {
    let seen: BTreeSet<String> = ["2026-01-01 u1", "2026-01-02 u 2"]
        .into_iter()
        .map(String::from)
        .collect();
    let text = seen_text(&seen);
    assert_eq!(text, "2026-01-01 u1\n2026-01-02 u 2\n");
    let parsed = parse_seen(&text);
    assert!(parsed.warnings.is_empty());
    assert_eq!(parsed.value, seen);
    assert_eq!(seen_text(&BTreeSet::new()), "");
}

#[test]
fn parse_seen_skips_blank_and_malformed_lines() {
    let parsed =
        parse_seen("\n2026-01-01 u1\r\n   \ngarbage\n2026-02-30 bad\n2026-01-01 u1\n2026-01-03\n");
    assert_eq!(
        parsed.value.into_iter().collect::<Vec<_>>(),
        vec!["2026-01-01 u1"]
    );
    assert_eq!(parsed.warnings.len(), 3, "{:?}", parsed.warnings);
    assert!(parsed.warnings[0].contains("line 4"));
}

/// Every id hledger keeps is kept here too: one that were dropped would have
/// its row imported again on the next sync. Only a line break can't be in one,
/// since it would start another `.seen` line.
#[test]
fn seen_keeps_every_id_hledger_does() {
    let long = format!("2026-01-01 {}", "x".repeat(5_000));
    let text = format!("2026-01-01 with\ta tab\n2026-01-02   a  b \n{long}\n");
    let parsed = parse_seen(&text);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let mut file = DeviceFile::new(DeviceId::parse(A).expect("id"), now());
    file.sources.entry("s".into()).or_default().dedup.seen = parsed.value;
    let back = parse(&serialize(&file)).expect("parses");
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    assert_eq!(
        back.value.sources["s"].dedup.seen,
        BTreeSet::from([
            "2026-01-01 with\ta tab".to_string(),
            "2026-01-02 a  b".to_string(),
            long,
        ])
    );

    let injected = serialize(&file).replace("a tab", "a\\n2026-01-09 b");
    let back = parse(&injected).expect("parses");
    assert_eq!(back.value.sources["s"].dedup.seen.len(), 2);
    assert_eq!(back.warnings.len(), 1, "{:?}", back.warnings);
}

#[test]
fn latest_text_round_trips() {
    let text = latest_text(date("2026-01-01"), 3);
    assert_eq!(text, "2026-01-01\n2026-01-01\n2026-01-01\n");
    let parsed = parse_latest(&text);
    assert!(parsed.warnings.is_empty());
    assert_eq!(
        parsed.value,
        Some(Latest {
            date: date("2026-01-01"),
            count: 3
        })
    );
    assert_eq!(latest_text(date("2026-01-01"), 0), "");
    assert_eq!(parse_latest("").value, None);
}

#[test]
fn parse_latest_takes_the_newest_date_and_skips_junk() {
    let parsed = parse_latest("2026-01-01\n\n2026-01-03\nnope\n2026-01-03\r\n2026-01-02\n");
    assert_eq!(
        parsed.value,
        Some(Latest {
            date: date("2026-01-03"),
            count: 2
        })
    );
    assert_eq!(parsed.warnings.len(), 1);
}

#[test]
fn merged_state_feeds_hledger_and_comes_back() {
    // Two devices' seen ids become one .seen file; hledger appends a row;
    // the result goes back into this device's file.
    let a = source_file(A, "2026-12-14T10:00:00Z", "2026-12-13", &["2026-12-01 1"]);
    let b = source_file(B, "2026-12-14T11:00:00Z", "2026-12-13", &["2026-12-02 2"]);
    let merged = merge([&a, &b], now());
    let staged = seen_text(&merged.sources["s"].dedup.seen);
    let after_hledger = format!("{staged}2026-12-03 3\n");
    let mut mine = a.clone();
    mine.record_run(
        Unit::Source("s"),
        now(),
        Some(date("2026-12-14")),
        Dedup {
            seen: parse_seen(&after_hledger).value,
            ..Dedup::default()
        },
    );
    assert_eq!(mine.sources["s"].dedup.seen.len(), 3);
}

#[test]
fn sync_date_parses_only_real_dates() {
    assert_eq!(date("2026-12-14").iso(), "2026-12-14");
    assert_eq!(SyncDate::of_epoch(now()), date("2026-12-14"));
    assert_eq!(SyncDate::of_epoch(-1), date("1969-12-31"));
    for bad in [
        "2026-02-29",
        "2026-13-01",
        "2026-1-01",
        "20261214",
        "+026-12-14",
        "2026-12-14 ",
    ] {
        assert_eq!(SyncDate::from_iso(bad), None, "{bad}");
    }
    assert!(SyncDate::from_iso("2024-02-29").is_some());
}

#[test]
fn app_names_round_trip() {
    for app in [App::Ledgeline, App::Reporter, App::Cli, App::Unknown] {
        assert_eq!(App::parse(app.as_str()), app);
    }
    assert_eq!(App::parse("Ledgeline"), App::Unknown);
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

mod properties {
    use super::*;
    use proptest::prelude::*;

    fn time() -> impl Strategy<Value = i64> {
        0..=MAX_EPOCH
    }

    fn progress() -> impl Strategy<Value = Progress> {
        (
            proptest::option::of(time()),
            proptest::option::of(0..=(MAX_EPOCH / DAY)),
            proptest::option::of((time(), proptest::option::of(time()), time(), 0..4_u8)),
        )
            .prop_map(|(last_success, through, running)| Progress {
                last_success,
                fetched_through: through.map(SyncDate::from_days),
                running: running.map(|(started, renewed, expires, app)| Claim {
                    started,
                    renewed,
                    expires,
                    app: [App::Ledgeline, App::Reporter, App::Cli, App::Unknown][usize::from(app)],
                }),
            })
    }

    fn unit_id() -> impl Strategy<Value = String> {
        "[A-Za-z0-9_-]{1,64}"
    }

    fn source() -> impl Strategy<Value = SourceState> {
        (
            progress(),
            proptest::collection::btree_set(
                (
                    0..=(MAX_EPOCH / DAY),
                    "[a-zA-Z0-9 \"\\\\#'=.é-]{0,20}[a-z0-9]",
                )
                    .prop_map(|(days, id)| format!("{} {}", SyncDate::from_days(days), id.trim())),
                0..6,
            ),
            proptest::option::of((0..=(MAX_EPOCH / DAY), 1..=u32::MAX)),
            proptest::collection::vec(
                (
                    "[a-z0-9]{1,8}(/[a-z0-9 _-]{1,8}){0,3}",
                    0..=i64::MAX as u64,
                    time(),
                ),
                0..4,
            ),
        )
            .prop_map(|(progress, seen, latest, files)| {
                let mut files: Vec<FileStamp> = files
                    .into_iter()
                    .map(|(path, size, modified)| FileStamp {
                        path,
                        size,
                        modified,
                    })
                    .collect();
                files.sort();
                files.dedup();
                SourceState {
                    progress,
                    dedup: Dedup {
                        seen,
                        latest: latest.map(|(days, count)| Latest {
                            date: SyncDate::from_days(days),
                            count,
                        }),
                        files,
                    },
                }
            })
    }

    fn device_file() -> impl Strategy<Value = DeviceFile> {
        (
            any::<[u8; 6]>(),
            time(),
            proptest::collection::btree_map(
                unit_id(),
                (progress(), proptest::collection::vec(time(), 0..5)),
                0..3,
            ),
            proptest::collection::btree_map(unit_id(), source(), 0..3),
        )
            .prop_map(|(bytes, updated, connections, sources)| DeviceFile {
                device: DeviceId::from_bytes(bytes),
                updated,
                connections: connections
                    .into_iter()
                    .map(|(id, (progress, mut requests))| {
                        requests.sort_unstable();
                        (id, ConnectionState { progress, requests })
                    })
                    .collect(),
                sources,
            })
    }

    proptest! {
        #[test]
        fn serialize_then_parse_is_identity(file in device_file()) {
            let text = serialize(&file);
            let parsed = parse(&text).expect("own output parses");
            prop_assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
            prop_assert_eq!(parsed.value, file);
        }

        #[test]
        fn parse_never_panics(text in "\\PC{0,400}") {
            let _ = parse(&text);
            let _ = parse_seen(&text);
            let _ = parse_latest(&text);
        }

        #[test]
        fn merge_is_order_independent(a in device_file(), b in device_file(), now in time()) {
            prop_assert_eq!(merge([&a, &b], now), merge([&b, &a], now));
        }
    }
}

// ---------------------------------------------------------------------------
// Lead's follow-ups: renewal, hostile last_success and latest
// ---------------------------------------------------------------------------

#[test]
fn a_renewed_claim_keeps_its_place_in_the_settle_and_shows_started() {
    let mut a = DeviceFile::new(id(A), now());
    let mut b = DeviceFile::new(id(B), now());
    b.set_claim(Unit::Source("s"), App::Ledgeline, now());
    a.set_claim(Unit::Source("s"), App::Reporter, now() + 1);
    // B renews long after starting; it still started first.
    let later = now() + CLAIM_TTL_SECS + 300;
    b.renew_claim(Unit::Source("s"), later - 60);
    a.renew_claim(Unit::Source("s"), later - 60);
    let merged = merge([&a, &b], later);
    assert_eq!(
        settle_winner(&merged, Unit::Source("s"), later),
        Some(id(B))
    );
    assert_eq!(
        claim_status(&merged, Unit::Source("s"), &id(A), later),
        ClaimStatus::HeldElsewhere {
            device: id(B),
            app: App::Ledgeline,
            since: now()
        }
    );
    // The renewal round-trips through the file.
    assert_eq!(parse_ok(&serialize(&b)).value, b);
    assert!(serialize(&b).contains("renewed = "));
}

#[test]
fn the_cap_runs_from_the_later_of_started_and_renewed() {
    let text = format!(
        r#"
version = 1
device = "{B}"
[connection.renewed]
running = {{ started = 2026-12-14T14:00:00Z, renewed = 2026-12-14T14:58:00Z, expires = 2036-01-01T00:00:00Z }}
[connection.stale]
running = {{ started = 2026-12-14T14:00:00Z, expires = 2036-01-01T00:00:00Z }}
[connection.future]
running = {{ started = 2026-12-14T14:00:00Z, renewed = 2026-12-14T16:00:00Z, expires = 2026-12-14T16:10:00Z }}
[connection.bad]
running = {{ started = 2026-12-14T14:00:00Z, renewed = "soon", expires = 2026-12-14T16:10:00Z }}
"#
    );
    let parsed = parse_ok(&text);
    assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
    assert_eq!(parsed.value.connections["bad"].progress.running, None);
    let merged = merge([&parsed.value], now());
    let claims = |c: &str| merged.connections[c].progress.claims.clone();
    assert_eq!(
        claims("renewed").first().map(|c| c.expires),
        Some(at("2026-12-14T15:08:00Z")),
        "renewed + TTL"
    );
    assert!(claims("stale").is_empty(), "started + TTL passed long ago");
    assert!(
        claims("future").is_empty(),
        "renewed in the future: ignored"
    );
}

#[test]
fn a_far_future_last_success_does_not_stop_auto_sync() {
    let text = format!(
        r#"
version = 1
device = "{B}"
[connection.c]
last_success = 9999-12-31T23:59:59Z
[source.s]
last_success = 9999-01-01T00:00:00Z
files = [{{ path = "hostile.csv", size = 1, modified = 2026-12-01T00:00:00Z }}]
"#
    );
    let hostile = parse_ok(&text).value;
    for later in [now(), now() + 400 * DAY] {
        let merged = merge([&hostile], later);
        assert!(is_due(&merged, Unit::Connection("c"), 24, later));
        assert!(is_due(&merged, Unit::Source("s"), 24, later));
        assert_eq!(merged.warnings.len(), 2, "{:?}", merged.warnings);
    }
    // An honest device's files beat the hostile file's.
    let honest = source_file(A, "2026-12-14T10:00:00Z", "2026-12-13", &[]);
    let merged = merge([&hostile, &honest], now());
    assert_eq!(merged.sources["s"].dedup.files[0].path, "aaaaaaaaaaaa.csv");
    // A fast clock within the skew still counts: not due right after.
    let mut fast = DeviceFile::new(id(A), now());
    fast.record_run(
        Unit::Connection("c"),
        now() + CLOCK_SKEW_SECS,
        None,
        Dedup::default(),
    );
    assert!(!is_due(
        &merge([&fast], now()),
        Unit::Connection("c"),
        24,
        now()
    ));
}

#[test]
fn a_latest_after_tomorrow_is_kept_apart() {
    let with_latest = |device: &str, day: &str| {
        let mut file = DeviceFile::new(id(device), now());
        file.sources.entry("s".into()).or_default().dedup.latest = Some(Latest {
            date: date(day),
            count: 1,
        });
        file
    };
    let hostile = with_latest(B, "9999-12-31");
    let honest = with_latest(A, "2026-12-13");
    let merged = merge([&hostile, &honest], now());
    assert_eq!(
        merged.sources["s"].dedup.latest.map(|l| l.date),
        Some(date("2026-12-13"))
    );
    assert_eq!(
        merged.sources["s"].latest_too_new,
        Some(date("9999-12-31")),
        "too new is not the same as none"
    );
    assert_eq!(merged.warnings.len(), 1, "{:?}", merged.warnings);
    assert!(merged.warnings[0].contains("bbbbbbbbbbbb"));
    // Tomorrow (UTC) is still allowed: a local date can be ahead.
    let tomorrow = with_latest(A, "2026-12-15");
    assert_eq!(merge([&tomorrow], now()).sources["s"].latest_too_new, None);
    assert_eq!(
        merge([&tomorrow], now()).sources["s"]
            .dedup
            .latest
            .map(|l| l.date),
        Some(date("2026-12-15"))
    );
}
