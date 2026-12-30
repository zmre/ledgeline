//! What an app does as it quits.
//!
//! Quitting ends in `process::exit` inside tao, so nothing an app owns is ever
//! dropped: closing the window, Cmd+Q and logging out all just stop the
//! process. The last thing tao does first, on every one of those paths, is send
//! `Event::LoopDestroyed`. Each app answers it with [`run_quit_steps`] and the
//! list of what it has to put away.
//!
//! The steps run on a thread of their own, for two reasons. On macOS the event
//! arrives inside an AppKit callback, which a panic must not unwind through. And
//! a step that hangs must not keep the app from closing, so the quit goes on
//! after [`LONGEST_WAIT`] whatever they are doing. A step is therefore something
//! the next start can finish, never the only copy of anything.

use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use crate::AppIdentity;

/// The most a quit waits for its steps, all together. They take milliseconds.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// One thing to do before the process ends.
pub struct QuitStep {
    /// What it does, for the log: "remove staged statements".
    name: &'static str,
    run: Box<dyn FnOnce() + Send>,
}

impl QuitStep {
    /// The step `run`, called `name` in the log if it fails.
    pub fn new(name: &'static str, run: impl FnOnce() + Send + 'static) -> Self {
        Self {
            name,
            run: Box::new(run),
        }
    }
}

/// Run `steps` in order, then return, so the app can close. One that fails is
/// logged and the rest still run. See the module docs for the time limit.
pub fn run_quit_steps(app: &AppIdentity, steps: Vec<QuitStep>) {
    run_within(LONGEST_WAIT, app.log_prefix, steps);
}

fn run_within(limit: Duration, log_prefix: &'static str, steps: Vec<QuitStep>) {
    let (done, finished) = mpsc::channel::<()>();
    let started = std::thread::Builder::new()
        .name("quit".into())
        .spawn(move || {
            for QuitStep { name, run } in steps {
                if catch_unwind(AssertUnwindSafe(run)).is_err() {
                    log(log_prefix, &format!("could not {name} while quitting"));
                }
            }
            let _ = done.send(());
        });
    if started.is_err() || finished.recv_timeout(limit).is_err() {
        log(log_prefix, "quitting before everything was put away");
    }
}

/// `eprintln!` panics when stderr is gone, which a quitting app's can be.
fn log(prefix: &str, message: &str) {
    let _ = writeln!(std::io::stderr(), "{prefix}: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    /// A step that notes `name` in `ran`.
    fn noting(ran: &Arc<Mutex<Vec<&'static str>>>, name: &'static str) -> QuitStep {
        let ran = Arc::clone(ran);
        QuitStep::new(name, move || ran.lock().expect("not poisoned").push(name))
    }

    #[test]
    fn steps_run_in_order_and_are_done_before_the_quit_goes_on() {
        let ran = Arc::default();
        run_within(
            Duration::from_secs(30),
            "test",
            vec![noting(&ran, "first"), noting(&ran, "second")],
        );
        assert_eq!(*ran.lock().expect("not poisoned"), ["first", "second"]);
    }

    #[test]
    fn a_step_that_panics_stops_neither_the_rest_nor_the_quit() {
        let ran = Arc::default();
        run_within(
            Duration::from_secs(30),
            "test",
            vec![
                QuitStep::new("fail", || panic!("on purpose")),
                noting(&ran, "after"),
            ],
        );
        assert_eq!(*ran.lock().expect("not poisoned"), ["after"]);
    }

    #[test]
    fn a_step_that_hangs_does_not_hold_up_the_quit() {
        let (release, hang) = mpsc::channel::<()>();
        let began = Instant::now();
        run_within(
            Duration::from_millis(50),
            "test",
            vec![QuitStep::new("hang", move || {
                let _ = hang.recv();
            })],
        );
        assert!(began.elapsed() < Duration::from_secs(20));
        drop(release);
    }
}
