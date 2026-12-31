//! The shell is a replaceable child, not the desktop session.
use crate::server::Server;
use std::{ffi::OsStr, process::Child};

/// Supervise the cooperating shell without touching ordinary app clients.
pub(crate) struct ShellRestart {
    retry: Option<std::time::Instant>,
    attempts: std::collections::VecDeque<std::time::Instant>,
    media_keys: bool,
    /// How often the shell came back in this session, including reloads.
    pub(crate) restarts: u32,
}
impl ShellRestart {
    pub(crate) fn new(media_keys: bool) -> Self {
        Self {
            retry: None,
            attempts: Default::default(),
            media_keys,
            restarts: 0,
        }
    }
    pub(crate) fn tick(
        &mut self,
        child: &mut Option<Child>,
        server: &mut Server,
        control: Option<&crate::control::Control>,
        socket: &OsStr,
        active: bool,
        reload: bool,
    ) {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        if reload && active && !server.lock.active() && !server.logout_pending && control.is_some()
        {
            if let Some(mut previous) = child.take() {
                let _ = previous.kill();
                let _ = previous.wait();
            }
            self.attempts.clear();
            self.retry = Some(now);
        }
        if child
            .as_mut()
            .is_some_and(|c| !matches!(c.try_wait(), Ok(None)))
        {
            *child = None;
            self.retry = Some(now + Duration::from_millis(400));
            eprintln!("Desktop shell exited; application windows retained");
        }
        if child.is_none() {
            server.launch_config.media_keys = false;
            server.media_keys.clear();
            server.overview_requested = false;
            server.launcher_requested = false;
        }
        if !active
            || server.lock.active()
            || server.logout_pending
            || child.is_some()
            || !self.retry.is_some_and(|at| at <= now)
        {
            return;
        }
        let Some(control) = control else {
            return;
        };
        self.attempts
            .retain(|at| now.saturating_duration_since(*at) < Duration::from_secs(30));
        if self.attempts.len() >= 3 {
            // Stop a crash loop, but retain the compositor and all app clients.
            self.retry = None;
            eprintln!("Desktop shell restart limit reached; apps remain running");
            return;
        }
        self.attempts.push_back(now);
        match server
            .launch_config
            .start_shell(socket, control, server.x11.display.as_deref())
        {
            Ok(Some(next)) => {
                *child = Some(next);
                self.retry = None;
                self.restarts += 1;
                server.launch_config.media_keys = self.media_keys;
                eprintln!("Desktop shell restarted");
            }
            _ => self.retry = Some(now + Duration::from_secs(1)),
        }
    }
    /// The shell's state in one word.
    pub(crate) fn describe(&self, child: &Option<Child>) -> &'static str {
        match (child, self.retry) {
            (Some(_), _) => "running",
            (None, Some(_)) => "restarting",
            (None, None) => "stopped",
        }
    }
}
