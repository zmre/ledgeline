use std::sync::Arc;
use std::time::Duration;

use ledgeline_core::feeds::devices::{self, App, Claim, Dedup, Unit};

use super::*;
use crate::runner::shared::tests::{Books, NOW, device};

fn source() -> UnitId {
    UnitId::Source("amazon".to_string())
}

fn connection() -> UnitId {
    UnitId::Connection("conn-1".to_string())
}

#[tokio::test]
async fn a_free_unit_is_claimed_then_recorded_and_released() {
    let books = Books::new();
    let me = device(1);
    let store = Arc::new(books.store(&me, &books.cache()));
    let clock = Clock::starting(NOW);
    let Acquired::Claimed(claim) = acquire(
        Some(Arc::clone(&store)),
        connection(),
        App::Reporter,
        clock,
        Duration::ZERO,
    )
    .await
    else {
        panic!("free");
    };
    let held = store.read_all();
    let running = held.files[0].connections["conn-1"].progress.running;
    assert!(
        matches!(
            running,
            Some(Claim {
                app: App::Reporter,
                started: NOW,
                ..
            })
        ),
        "{running:?}"
    );
    claim
        .finish(clock, |file, at| {
            file.record_run(Unit::Connection("conn-1"), at, None, Dedup::default());
        })
        .await;
    let progress = store.read_all().files[0].connections["conn-1"]
        .progress
        .clone();
    assert_eq!(progress.running, None);
    assert_eq!(progress.last_success, Some(NOW));

    // A failed run only clears the claim.
    let Acquired::Claimed(claim) = acquire(
        Some(Arc::clone(&store)),
        source(),
        App::Ledgeline,
        clock,
        Duration::ZERO,
    )
    .await
    else {
        panic!("free");
    };
    claim.release(clock).await;
    let progress = store.read_all().files[0].sources["amazon"].progress.clone();
    assert_eq!(progress.running, None);
    assert_eq!(progress.last_success, None);
}

#[tokio::test]
async fn a_claim_held_by_another_device_skips_the_run() {
    let books = Books::new();
    let (me, other) = (device(1), device(2));
    let theirs = books.store(&other, &books.dir.path().join("cache-b"));
    theirs
        .update(NOW - 60, |file| {
            file.set_claim(Unit::Source("amazon"), App::Reporter, NOW - 60);
        })
        .expect("claimed");
    let mine = Arc::new(books.store(&me, &books.cache()));
    let answer = acquire(
        Some(Arc::clone(&mine)),
        source(),
        App::Ledgeline,
        Clock::starting(NOW),
        Duration::ZERO,
    )
    .await;
    match answer {
        Acquired::Elsewhere(held) => {
            assert_eq!(
                held,
                Elsewhere {
                    app: App::Reporter,
                    since: NOW - 60
                }
            );
        }
        Acquired::Claimed(_) | Acquired::Refused(_) => panic!("held elsewhere"),
    }
    assert!(
        !books.root().join(devices::file_name(&me)).exists(),
        "a skip writes nothing"
    );
}

#[tokio::test]
async fn an_unreadable_file_of_mine_refuses_the_run_and_stays() {
    let books = Books::new();
    let me = device(1);
    let path = books.root().join(devices::file_name(&me));
    let newer = format!("version = 2\ndevice = \"{me}\"\nupdated = {NOW}\n");
    std::fs::write(&path, &newer).expect("written");
    let store = Arc::new(books.store(&me, &books.cache()));
    match acquire(
        Some(store),
        source(),
        App::Ledgeline,
        Clock::starting(NOW),
        Duration::ZERO,
    )
    .await
    {
        Acquired::Refused(why) => assert!(why.contains("can't be read"), "{why}"),
        _ => panic!("refused"),
    }
    assert_eq!(std::fs::read_to_string(&path).expect("read"), newer);
}

/// Ledgeline and Reporter on one computer: one device id, one device file,
/// one cache. The device file can't tell their claims apart; the local lock
/// does, for the whole run.
#[tokio::test]
async fn two_apps_on_one_device_never_run_one_unit_at_once() {
    let books = Books::new();
    let me = device(1);
    let ledgeline = Arc::new(books.store(&me, &books.cache()));
    let reporter = Arc::new(books.store(&me, &books.cache()));
    let clock = Clock::starting(NOW);
    let Acquired::Claimed(running) = acquire(
        Some(Arc::clone(&ledgeline)),
        connection(),
        App::Ledgeline,
        clock,
        Duration::ZERO,
    )
    .await
    else {
        panic!("free");
    };
    match acquire(
        Some(Arc::clone(&reporter)),
        connection(),
        App::Reporter,
        clock,
        Duration::ZERO,
    )
    .await
    {
        Acquired::Elsewhere(held) => assert_eq!(
            held,
            Elsewhere {
                app: App::Ledgeline,
                since: NOW
            }
        ),
        _ => panic!("Ledgeline is running it"),
    }
    // Another unit is free, and so is this one once Ledgeline is done.
    let Acquired::Claimed(other) = acquire(
        Some(Arc::clone(&reporter)),
        source(),
        App::Reporter,
        clock,
        Duration::ZERO,
    )
    .await
    else {
        panic!("another unit");
    };
    other.release(clock).await;
    running.release(clock).await;
    let Acquired::Claimed(after) = acquire(
        Some(reporter),
        connection(),
        App::Reporter,
        clock,
        Duration::ZERO,
    )
    .await
    else {
        panic!("free again");
    };
    after.release(clock).await;
}

#[tokio::test]
async fn an_expired_claim_is_taken_over() {
    let books = Books::new();
    let (me, other) = (device(1), device(2));
    let crashed = NOW - devices::CLAIM_TTL_SECS - 60;
    books
        .store(&other, &books.dir.path().join("cache-b"))
        .update(crashed, |file| {
            file.set_claim(Unit::Source("amazon"), App::Ledgeline, crashed);
        })
        .expect("claimed");
    let mine = Arc::new(books.store(&me, &books.cache()));
    let answer = acquire(
        Some(mine),
        source(),
        App::Ledgeline,
        Clock::starting(NOW),
        Duration::ZERO,
    )
    .await;
    assert!(matches!(answer, Acquired::Claimed(_)));
}

#[test]
fn two_claims_at_once_settle_on_the_earlier_then_the_lower_device() {
    let books = Books::new();
    let (low, high) = (device(1), device(2));
    let store_low = books.store(&low, &books.cache());
    let store_high = books.store(&high, &books.dir.path().join("cache-b"));
    // The same second on both: the lower id wins, and both agree.
    for store in [&store_low, &store_high] {
        store
            .update(NOW, |file| {
                file.set_claim(source().unit(), App::Ledgeline, NOW)
            })
            .expect("claimed");
    }
    let lost = settle_check(&store_high, &source(), NOW + 5).expect("settled");
    assert_eq!(
        lost,
        Some(Some(Elsewhere {
            app: App::Ledgeline,
            since: NOW
        }))
    );
    assert_eq!(
        store_high
            .read_all()
            .files
            .iter()
            .find(|f| f.device == high)
            .expect("mine")
            .sources["amazon"]
            .progress
            .running,
        None,
        "the loser clears its claim"
    );
    assert_eq!(
        settle_check(&store_low, &source(), NOW + 5).expect("settled"),
        None
    );

    // An earlier start beats a lower id.
    let books = Books::new();
    let store_low = books.store(&low, &books.cache());
    let store_high = books.store(&high, &books.dir.path().join("cache-b"));
    store_high
        .update(NOW, |file| {
            file.set_claim(source().unit(), App::Reporter, NOW)
        })
        .expect("claimed");
    store_low
        .update(NOW + 1, |file| {
            file.set_claim(source().unit(), App::Ledgeline, NOW + 1);
        })
        .expect("claimed");
    assert_eq!(
        settle_check(&store_high, &source(), NOW + 5).expect("settled"),
        None
    );
    assert!(
        settle_check(&store_low, &source(), NOW + 5)
            .expect("settled")
            .is_some()
    );
}

#[tokio::test]
async fn two_devices_racing_end_with_one_running() {
    let books = Books::new();
    let (a, b) = (device(1), device(2));
    // Each device has written a file before, so both settle.
    let store_a = Arc::new(books.store(&a, &books.cache()));
    let store_b = Arc::new(books.store(&b, &books.dir.path().join("cache-b")));
    for store in [&store_a, &store_b] {
        store
            .update(NOW, |file| file.record_request("conn-1", NOW))
            .expect("seen");
    }
    let clock = Clock::starting(NOW);
    let settle_for = Duration::from_millis(50);
    let (first, second) = tokio::join!(
        acquire(
            Some(Arc::clone(&store_a)),
            connection(),
            App::Ledgeline,
            clock,
            settle_for
        ),
        acquire(
            Some(Arc::clone(&store_b)),
            connection(),
            App::Reporter,
            clock,
            settle_for
        ),
    );
    let claimed = [&first, &second]
        .iter()
        .filter(|answer| matches!(answer, Acquired::Claimed(_)))
        .count();
    assert_eq!(claimed, 1);
}

#[tokio::test]
async fn without_device_files_every_unit_runs() {
    let answer = acquire(None, source(), App::Ledgeline, Clock::starting(NOW), SETTLE).await;
    let Acquired::Claimed(claim) = answer else {
        panic!("runs");
    };
    claim
        .finish(Clock::starting(NOW), |_, _| panic!("nothing to record in"))
        .await;
}

#[test]
fn the_clock_moves_from_its_start() {
    let clock = Clock::starting(NOW);
    assert!((NOW..NOW + 5).contains(&clock.now()));
    assert_eq!(connection().to_string(), "connection.conn-1");
    assert_eq!(source().kind(), "source");
}

/// A run queued behind another for 90 seconds starts its clock at the time
/// it got the run lock, not at the `now` read before it queued.
#[tokio::test(start_paused = true)]
async fn the_run_clock_counts_the_wait_for_the_run_lock() {
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let busy = Arc::clone(&lock).lock_owned().await;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        drop(busy);
    });
    let (_guard, clock) = crate::runner::engine::lock_run(&lock, NOW).await;
    assert_eq!(clock.now(), NOW + 90);
}

#[tokio::test]
async fn two_devices_take_turns_on_the_shared_schedule() {
    let books = Books::new();
    let (a, b) = (device(1), device(2));
    let store_a = Arc::new(books.store(&a, &books.cache()));
    let store_b = Arc::new(books.store(&b, &books.dir.path().join("cache-b")));
    let every = 6;
    let hour = 3_600;
    let run = |store: Arc<DeviceStore>, at: i64| async move {
        let clock = Clock::starting(at);
        let Acquired::Claimed(claim) =
            acquire(Some(store), source(), App::Ledgeline, clock, Duration::ZERO).await
        else {
            panic!("free at {at}");
        };
        claim
            .finish(clock, |file, now| {
                file.record_run(Unit::Source("amazon"), now, None, Dedup::default());
            })
            .await;
    };
    let due = |store: &DeviceStore, at: i64| {
        devices::is_due(&store.merged(at), Unit::Source("amazon"), every, at)
    };
    assert!(due(&store_a, NOW) && due(&store_b, NOW), "never run");
    run(Arc::clone(&store_a), NOW).await;
    assert!(!due(&store_b, NOW + hour), "a ran an hour ago");
    assert!(!due(&store_a, NOW + hour));
    assert!(due(&store_b, NOW + 6 * hour), "b's turn");
    run(Arc::clone(&store_b), NOW + 6 * hour).await;
    assert!(!due(&store_a, NOW + 7 * hour), "b ran an hour ago");
    let merged = store_a.merged(NOW + 7 * hour);
    let last = merged.sources["amazon"]
        .progress
        .last_success
        .clone()
        .expect("ran");
    assert_eq!((last.at, last.device), (NOW + 6 * hour, b));
}

#[test]
fn requests_from_every_device_add_up_to_the_auto_limit() {
    use crate::runner::auto::{self, ConnFacts, LinkFacts, Mode, SyncPlan, SyncPrefs};
    let books = Books::new();
    let (a, b) = (device(1), device(2));
    let store_a = books.store(&a, &books.cache());
    let store_b = books.store(&b, &books.dir.path().join("cache-b"));
    let half = i64::from(auto::AUTO_MAX / 2);
    for n in 0..half {
        store_a
            .update(NOW, |file| file.record_request("conn-1", NOW - 600 + n))
            .expect("a");
        store_b
            .update(NOW, |file| file.record_request("conn-1", NOW - 300 + n))
            .expect("b");
    }
    let merged = store_a.merged(NOW);
    let today = devices::requests_today(&merged, "conn-1", NOW);
    assert_eq!(today, auto::AUTO_MAX);
    let facts = ConnFacts {
        id: "conn-1".into(),
        links: vec![LinkFacts {
            key: "k1".into(),
            remote_id: "ACT-1".into(),
            start_date: "2026-11-01".into(),
            last_success: None,
        }],
        last_success: None,
        requests_today: today,
        quota_until: None,
        needs_user: None,
        fetched_through: None,
    };
    let prefs = SyncPrefs {
        auto_sync: true,
        every_hours: 6,
    };
    assert!(matches!(
        auto::plan_sync(NOW, 0, Mode::Auto, true, prefs, &facts, None),
        SyncPlan::OverQuota { count, .. } if count == auto::AUTO_MAX
    ));
    // Sync now still has room.
    assert!(matches!(
        auto::plan_sync(NOW, 0, Mode::Manual, true, prefs, &facts, None),
        SyncPlan::Fetch { .. }
    ));
}
