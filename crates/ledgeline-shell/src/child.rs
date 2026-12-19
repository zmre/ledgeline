//! Starting a helper program without waiting for it: [`spawn_reaped`], shared
//! by the desktop GUI (opening a link, a companion app) and the external
//! editor, which is not behind the `gui` feature.

/// Start `command` without waiting for it, and reap it when it exits (on a
/// thread of its own), so a helper such as `open` never lingers as a
/// zombie for the rest of the app's life. `xdg-open` may run as long as the
/// program it opened, which is why nothing here waits.
///
/// Answers the child's process id.
///
/// # Errors
/// When the program can't be started.
pub fn spawn_reaped(command: &mut std::process::Command) -> std::io::Result<u32> {
    let mut child = command.spawn()?;
    let id = child.id();
    // The program runs either way; only the reaping needs the thread.
    let _ = std::thread::Builder::new()
        .name("reap-child".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(id)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn spawn_reaped_leaves_no_zombie() {
        // Whether process `id` still exists (a zombie counts until it is
        // reaped), or `None` when this platform can't tell. No `PATH` lookup:
        // the Nix build sandbox has no `ps` on Linux, so Linux reads `/proc`.
        fn still_there(id: u32) -> Option<bool> {
            if cfg!(target_os = "linux") {
                return Some(std::path::Path::new(&format!("/proc/{id}")).exists());
            }
            let found = std::process::Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", &id.to_string()])
                .output()
                .ok()?;
            Some(!String::from_utf8_lossy(&found.stdout).trim().is_empty())
        }

        let id = super::spawn_reaped(&mut std::process::Command::new("true")).expect("spawns");
        if still_there(std::process::id()) != Some(true) {
            eprintln!("skipped: this platform can't list processes");
            return;
        }
        let gone = (0..200).any(|_| {
            if still_there(id) == Some(false) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        });
        assert!(gone, "process {id} was never reaped");
    }
}
