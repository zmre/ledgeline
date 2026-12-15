//! The lock on one connection or source across devices: a `running` claim in
//! this device's file ([`ledgeline_core::feeds::devices`] holds the rules).
//!
//! 1. **Read** every device file. Another device's unexpired claim: skip,
//!    "Syncing on another device".
//! 2. **Claim**: write mine.
//! 3. **Settle**: wait ([`SETTLE`], zero in tests), re-read, and run only if
//!    [`devices::settle_winner`] is me; otherwise clear mine and skip. Books
//!    no other device has ever written a file into skip the wait (one
//!    device, the common case, never pays it per unit).
//! 4. **Run**, renewing every [`RENEW_EVERY`].
//! 5. **Finish**: [`devices::DeviceFile::record_run`] (which clears the claim),
//!    or clear it after a failure.
//!
//! A crash leaves a claim that expires on its own. A device file that can't
//! be written (books on a read-only share) doesn't stop the run: it runs
//! unlocked, as it did before device files, and the failure is logged. My
//! file being there but unreadable (a newer version's) does stop it
//! ([`Acquired::Refused`]): the run's dedup state would have nowhere to go,
//! and the file is never overwritten.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ledgeline_core::feeds::devices::{self, App, ClaimStatus, DeviceFile, Unit};
use tokio::task::JoinHandle;

use super::shared::DeviceStore;

/// How long a device waits after claiming before it checks who won.
pub const SETTLE: Duration = Duration::from_secs(5);

/// How often a long run renews its claim (it lasts
/// [`devices::CLAIM_TTL_SECS`]).
pub const RENEW_EVERY: Duration = Duration::from_secs(2 * 60);

/// The run's clock: the `now` it started at plus the time since, so claims
/// made after a settle or a long fetch carry real times while a test's fake
/// `now` stays where the test put it.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    base: i64,
    started: Instant,
}

impl Clock {
    /// A clock reading `now` at this instant.
    #[must_use]
    pub fn starting(now: i64) -> Self {
        Self {
            base: now,
            started: Instant::now(),
        }
    }

    /// Epoch seconds now.
    #[must_use]
    pub fn now(&self) -> i64 {
        let elapsed = i64::try_from(self.started.elapsed().as_secs()).unwrap_or(i64::MAX);
        self.base.saturating_add(elapsed)
    }
}

/// A connection or source by id, owned (a claim outlives the borrow).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UnitId {
    /// A `[[sync.connection]]`.
    Connection(String),
    /// A `[[sync.source]]`.
    Source(String),
}

impl UnitId {
    /// As the device files' borrowed unit.
    #[must_use]
    pub fn unit(&self) -> Unit<'_> {
        match self {
            Self::Connection(id) => Unit::Connection(id),
            Self::Source(id) => Unit::Source(id),
        }
    }

    /// `connection` or `source`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Connection(_) => "connection",
            Self::Source(_) => "source",
        }
    }

    /// The id.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Connection(id) | Self::Source(id) => id,
        }
    }
}

impl fmt::Display for UnitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.kind(), self.id())
    }
}

/// Another device is running a unit: who, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elsewhere {
    /// The app holding the claim.
    pub app: App,
    /// When its claim started, epoch seconds.
    pub since: i64,
}

/// Whether this device may run a unit now.
pub enum Acquired {
    /// It may: finish or release the guard when done.
    Claimed(ClaimGuard),
    /// Another device holds it (or won the settle): skip it quietly.
    Elsewhere(Elsewhere),
    /// My device file is there but can't be read
    /// ([`super::shared::UnreadableMine`]): skip it, with this message as its
    /// problem.
    Refused(String),
}

/// Whether another device than mine holds `unit` in `merged` at `now`.
#[must_use]
pub fn held_elsewhere(
    merged: &devices::Merged,
    unit: Unit<'_>,
    me: &devices::DeviceId,
    now: i64,
) -> Option<Elsewhere> {
    match devices::claim_status(merged, unit, me, now) {
        ClaimStatus::Free => None,
        ClaimStatus::HeldElsewhere { app, since, .. } => Some(Elsewhere { app, since }),
    }
}

/// Claim `unit` for `app`: steps 1–3 of the module docs. `None` for `store`
/// (no device files here) is always [`Acquired::Claimed`], with a guard that
/// records nothing.
pub async fn acquire(
    store: Option<Arc<DeviceStore>>,
    unit: UnitId,
    app: App,
    clock: Clock,
    settle: Duration,
) -> Acquired {
    let Some(store) = store else {
        return Acquired::Claimed(ClaimGuard::unlocked(None, unit));
    };
    let claimed = {
        let store = Arc::clone(&store);
        let unit = unit.clone();
        blocking(move || {
            let now = clock.now();
            let snapshot = store.read_all();
            let merged = snapshot.merged(now);
            if let Some(held) = held_elsewhere(&merged, unit.unit(), store.me(), now) {
                return Ok(Err(held));
            }
            let others = snapshot.files.iter().any(|file| file.device != *store.me());
            store
                .update(now, |file| file.set_claim(unit.unit(), app, now))
                .map(|()| Ok(others))
        })
        .await
    };
    let others = match claimed {
        Ok(Err(held)) => return Acquired::Elsewhere(held),
        Ok(Ok(others)) => others,
        Err(ref error) if let Some(unreadable) = super::shared::unreadable_mine(error) => {
            return Acquired::Refused(unreadable.to_string());
        }
        Err(error) => {
            log(&unit, "couldn't be claimed", &error);
            return Acquired::Claimed(ClaimGuard::unlocked(Some(store), unit));
        }
    };
    if others && !settle.is_zero() {
        tokio::time::sleep(settle).await;
    }
    let settled = {
        let store = Arc::clone(&store);
        let unit = unit.clone();
        blocking(move || settle_check(&store, &unit, clock.now())).await
    };
    match settled {
        Ok(None) => Acquired::Claimed(ClaimGuard::locked(store, unit, clock)),
        Ok(Some(held)) => Acquired::Elsewhere(held.unwrap_or(Elsewhere {
            app: App::Unknown,
            since: clock.now(),
        })),
        Err(error) => {
            log(&unit, "couldn't be checked after claiming", &error);
            Acquired::Claimed(ClaimGuard::locked(store, unit, clock))
        }
    }
}

/// Step 3 after the wait: re-read and settle who runs `unit` at `now`.
/// `None` when I won; otherwise my claim is cleared and the answer says who
/// holds it (`None` inside if nobody does any more).
///
/// # Errors
/// My file couldn't be read or written.
pub fn settle_check(
    store: &DeviceStore,
    unit: &UnitId,
    now: i64,
) -> std::io::Result<Option<Option<Elsewhere>>> {
    let merged = store.merged(now);
    if devices::settle_winner(&merged, unit.unit(), now).as_ref() == Some(store.me()) {
        return Ok(None);
    }
    // Lost: step aside, and say who won.
    let held = held_elsewhere(&merged, unit.unit(), store.me(), now);
    store.update(now, |file| file.clear_claim(unit.unit(), now))?;
    Ok(Some(held))
}

/// A claim this device holds: renewed in the background until
/// [`ClaimGuard::finish`] or [`ClaimGuard::release`]. Dropped without either
/// (a cancelled run), the claim simply expires.
pub struct ClaimGuard {
    store: Option<Arc<DeviceStore>>,
    unit: UnitId,
    /// Whether my file holds a claim to clear.
    claimed: bool,
    renewer: Option<JoinHandle<()>>,
}

impl ClaimGuard {
    fn unlocked(store: Option<Arc<DeviceStore>>, unit: UnitId) -> Self {
        Self {
            store,
            unit,
            claimed: false,
            renewer: None,
        }
    }

    fn locked(store: Arc<DeviceStore>, unit: UnitId, clock: Clock) -> Self {
        let renewer = {
            let store = Arc::clone(&store);
            let unit = unit.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(RENEW_EVERY).await;
                    let store = Arc::clone(&store);
                    let renewing = unit.clone();
                    let renewed = blocking(move || {
                        let now = clock.now();
                        store.update(now, |file| file.renew_claim(renewing.unit(), now))
                    })
                    .await;
                    if let Err(error) = renewed {
                        log(&unit, "couldn't be renewed", &error);
                    }
                }
            })
        };
        Self {
            store: Some(store),
            unit,
            claimed: true,
            renewer: Some(renewer),
        }
    }

    /// The unit held.
    #[must_use]
    pub fn unit(&self) -> &UnitId {
        &self.unit
    }

    /// The run succeeded: `record` notes it in my file (normally
    /// [`DeviceFile::record_run`], which also clears the claim), and the claim
    /// is cleared in the same write either way.
    pub async fn finish(
        mut self,
        clock: Clock,
        record: impl FnOnce(&mut DeviceFile, i64) + Send + 'static,
    ) {
        self.stop_renewing();
        let Some(store) = self.store.take() else {
            return;
        };
        let unit = self.unit.clone();
        let written = blocking(move || {
            let now = clock.now();
            store.update(now, |file| {
                record(file, now);
                file.clear_claim(unit.unit(), now);
            })
        })
        .await;
        if let Err(error) = written {
            log(&self.unit, "couldn't be recorded", &error);
        }
    }

    /// The run failed or found nothing to do: clear my claim and record
    /// nothing else.
    pub async fn release(mut self, clock: Clock) {
        self.stop_renewing();
        let Some(store) = self.store.take().filter(|_| self.claimed) else {
            return;
        };
        let unit = self.unit.clone();
        let cleared = blocking(move || {
            let now = clock.now();
            store.update(now, |file| file.clear_claim(unit.unit(), now))
        })
        .await;
        if let Err(error) = cleared {
            log(&self.unit, "couldn't be released", &error);
        }
    }

    fn stop_renewing(&mut self) {
        if let Some(renewer) = self.renewer.take() {
            renewer.abort();
        }
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        self.stop_renewing();
    }
}

/// `job` on tokio's blocking pool (device files are small, local reads).
async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(job)
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
}

fn log(unit: &UnitId, what: &str, error: &std::io::Error) {
    eprintln!(
        "ledgeline: the sync claim on {unit} {what} ({}); running without it",
        error.kind()
    );
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
