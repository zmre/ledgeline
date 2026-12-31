//! Waiting for what is being saved, before books are closed.

use std::time::{Duration, Instant};

use tokio::sync::{Mutex, MutexGuard};

/// How long an import or a bank sync may take to finish when the books are
/// locked.
const LAST_WRITE: Duration = Duration::from_secs(5);
const BETWEEN_TRIES: Duration = Duration::from_millis(50);

/// All of `writes`, once nothing is being written under any of them; hold them
/// while the books are closed. For a blocking thread.
///
/// # Errors
/// What to tell the user when something is still being saved.
pub fn wait_for_writes<'a>(
    writes: impl IntoIterator<Item = &'a Mutex<()>>,
) -> Result<Vec<MutexGuard<'a, ()>>, String> {
    let started = Instant::now();
    writes
        .into_iter()
        .map(|writes| wait_for(writes, started))
        .collect()
}

fn wait_for(writes: &Mutex<()>, started: Instant) -> Result<MutexGuard<'_, ()>, String> {
    loop {
        if let Ok(guard) = writes.try_lock() {
            return Ok(guard);
        }
        if started.elapsed() >= LAST_WRITE {
            return Err(
                "Something is still being saved in these books, an import perhaps. Try again \
                 when it has finished."
                    .into(),
            );
        }
        std::thread::sleep(BETWEEN_TRIES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_for_a_write_that_ends() {
        let (import, rules) = (Mutex::new(()), Mutex::new(()));
        std::thread::scope(|scope| {
            let writing = import.try_lock().expect("free");
            scope.spawn(move || {
                std::thread::sleep(BETWEEN_TRIES);
                drop(writing);
            });
            let held = wait_for_writes([&import, &rules]).expect("they ended");
            assert_eq!(held.len(), 2);
            assert!(rules.try_lock().is_err());
        });
        assert!(import.try_lock().is_ok());
    }
}
