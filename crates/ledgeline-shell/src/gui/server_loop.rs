//! The event loop a server exports PDFs on, made when the first export asks for it.
//!
//! A server shows no window, so until then it isn't an app to the system, only a
//! process. That matters on macOS, where an app's own frameworks talk to the window
//! server as soon as the loop runs: macOS 15 ends the process there for a user who
//! isn't logged in, as on a build machine.

use std::sync::{Arc, Mutex, PoisonError, mpsc};

use tao::event::Event;
use tao::event_loop::{
    ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget,
};
use tao::platform::run_return::EventLoopExtRunReturn as _;

/// Sends events to an event loop: one that runs, or a [`ServerLoop`] that may not yet.
pub struct LoopProxy<E: 'static>(Arc<Mutex<Inbox<E>>>);

enum Inbox<E: 'static> {
    /// There is no loop yet.
    Waiting(mpsc::Sender<E>),
    Running(EventLoopProxy<E>),
}

impl<E> Inbox<E> {
    fn send(&self, event: E) {
        // Either fails only once the loop's thread is done with it, and then whoever
        // waits for an answer hears that there will be none.
        match self {
            Self::Waiting(inbox) => drop(inbox.send(event)),
            Self::Running(proxy) => drop(proxy.send_event(event)),
        }
    }
}

impl<E> LoopProxy<E> {
    pub fn send(&self, event: E) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(event);
    }
}

impl<E> Clone for LoopProxy<E> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<E> From<EventLoopProxy<E>> for LoopProxy<E> {
    fn from(proxy: EventLoopProxy<E>) -> Self {
        Self(Arc::new(Mutex::new(Inbox::Running(proxy))))
    }
}

/// What a server tells its main thread.
pub enum ServerEvent<T, R> {
    /// Something for the event loop.
    Work(T),
    /// The server has ended, and how.
    Stopped(R),
}

/// What a server's main thread does: wait for work, and from the first piece on run an
/// event loop for it.
pub struct ServerLoop<T: 'static, R: 'static> {
    proxy: LoopProxy<ServerEvent<T, R>>,
    inbox: mpsc::Receiver<ServerEvent<T, R>>,
}

impl<T, R> Default for ServerLoop<T, R> {
    fn default() -> Self {
        let (waiting, inbox) = mpsc::channel();
        Self {
            proxy: LoopProxy(Arc::new(Mutex::new(Inbox::Waiting(waiting)))),
            inbox,
        }
    }
}

impl<T, R> ServerLoop<T, R> {
    #[must_use]
    pub fn proxy(&self) -> LoopProxy<ServerEvent<T, R>> {
        self.proxy.clone()
    }

    /// Hand each piece of work to `work`, in the order it was sent, until the server
    /// has stopped. Answers with how.
    ///
    /// # Panics
    /// On any thread but the main one, once there is work.
    pub fn run(
        self,
        mut work: impl FnMut(&EventLoopWindowTarget<ServerEvent<T, R>>, T),
    ) -> Option<R> {
        let first = match self.inbox.recv() {
            Ok(ServerEvent::Stopped(how)) => return Some(how),
            Ok(first) => first,
            // Not while `proxy` is here.
            Err(mpsc::RecvError) => return None,
        };
        let mut event_loop = build();
        let running = Inbox::Running(event_loop.create_proxy());
        {
            // Whoever sends meanwhile waits, so nothing overtakes what came before.
            let mut inbox = self.proxy.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::iter::once(first)
                .chain(self.inbox.try_iter())
                .for_each(|event| running.send(event));
            *inbox = running;
        }
        let mut stopped = None;
        event_loop.run_return(|event, target, control_flow| {
            *control_flow = ControlFlow::Wait;
            match event {
                Event::UserEvent(ServerEvent::Work(piece)) => work(target, piece),
                Event::UserEvent(ServerEvent::Stopped(how)) => {
                    stopped = Some(how);
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
        stopped
    }
}

/// On macOS the server stays a program in the background. tao makes every app the
/// active one when it launches, also one without a Dock icon, and that takes the
/// keyboard from the app in use. tao's own switch for it isn't enough: macOS then still
/// makes the app active when no other is.
fn build<E: 'static>() -> EventLoop<E> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut event_loop = EventLoopBuilder::<E>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS as _};
        event_loop.set_activation_policy(ActivationPolicy::Prohibited);
        event_loop.set_activate_ignoring_other_apps(false);
    }
    event_loop
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop made here, off the main thread, would panic.
    #[test]
    fn a_server_that_stops_without_work_never_had_an_event_loop() {
        let server = ServerLoop::<(), &str>::default();
        let proxy = server.proxy();
        let sender = std::thread::spawn(move || proxy.send(ServerEvent::Stopped("ended")));
        let how = server.run(|_, ()| panic!("there is no work"));
        assert_eq!(how, Some("ended"));
        sender.join().expect("sent");
    }
}
