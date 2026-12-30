//! Launch and supervise the trusted PAM locker, separately from scanout.
use crate::server::Server;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Supervisor {
    child: Option<std::process::Child>,
    started: Option<Instant>,
    was_active: bool,
}
impl Supervisor {
    pub(super) fn tick(&mut self, server: &mut Server) {
        if server.lock.active() {
            self.was_active = true;
        }
        if let Some(child) = self.child.as_mut()
            && !server.lock.active()
            && !self.was_active
            && self
                .started
                .is_some_and(|at| at.elapsed() > Duration::from_secs(5))
        {
            let _ = child.kill();
            let _ = child.wait();
            self.child = None;
            server.lock_starting = false;
            server.lock_notice = Some("Lock did not start; session remains unlocked.");
        }
        if let Some(child) = self.child.as_mut()
            && !matches!(child.try_wait(), Ok(None))
        {
            self.child = None;
            server.lock_starting = false;
            if !server.lock.active() && !self.was_active {
                server.lock_notice = Some("Lock provider exited; session remains unlocked.");
            }
        }
        if std::mem::take(&mut server.lock_requested)
            && self.child.is_none()
            && !server.lock.active()
        {
            match launch_locker(server) {
                Ok(child) => {
                    self.child = Some(child);
                    self.started = Some(Instant::now());
                    self.was_active = false;
                    server.lock_starting = true;
                }
                Err(e) => {
                    server.lock_notice = Some("Could not start secure locker.");
                    eprintln!("Could not start secure locker: {e}");
                }
            }
        }
    }
    pub(super) fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Start a trusted packaged PAM locker over one private Wayland connection.
/// There is no environment override of its executable or authentication.
fn launch_locker(server: &Server) -> std::io::Result<std::process::Child> {
    use std::{
        os::{fd::OwnedFd, unix::net::UnixStream},
        process::{Command, Stdio},
    };
    let (server_end, client_end) = UnixStream::pair()?;
    server.insert_locker(server_end)?;
    let fd: OwnedFd = client_end.into();
    Command::new("/usr/bin/swaylock")
        .args([
            "--config",
            "/dev/null",
            "--color",
            "101217",
            "--ignore-empty-password",
        ])
        .env("WAYLAND_SOCKET", "0")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env_remove("BD_CONTROL_SOCKET")
        .env_remove("BD_CONTROL_TOKEN")
        .env_remove("BD_PRIVATE_BUS")
        .stdin(Stdio::from(fd))
        .spawn()
}
