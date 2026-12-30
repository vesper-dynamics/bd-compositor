//! Explicit nested-session launch configuration and child lifecycle. Never
//! launch at startup, install a session, invoke a shell or alter global env.
use crate::server::Server;
use smithay::reexports::wayland_server::Resource;
use std::{
    ffi::OsStr,
    process::{Child, Command},
};

/// Literal executable and argument vector configured by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    executable: String,
    args: Vec<String>,
}

/// Optional shortcuts. Unconfigured actions never intercept a keystroke.
#[derive(Default, Debug, PartialEq)]
pub struct LaunchConfig {
    launcher: Option<Program>,
    terminal: Option<Program>,
    shell: Option<Program>,
    pub(crate) screencopy: bool,
    pub(crate) media_keys: bool,
    pub(crate) xwayland: bool,
    pub(crate) nested_scale: Option<crate::nested_scale::NestedScale>,
    pub(crate) input_profile: Option<crate::input_profile::InputProfile>,
    pub(crate) shortcuts: crate::shortcuts::Shortcuts,
}
impl LaunchConfig {
    /// Parse only the documented explicit flags; program arguments are literal.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        let mut shortcuts_set = false;
        let (pairs, remainder) = args.as_chunks::<2>();
        for pair in pairs {
            let value = pair[1].clone();
            if value.is_empty() {
                return Err("empty launch argument".into());
            }
            match pair[0].as_str() {
                "--scale" if config.nested_scale.is_none() => {
                    config.nested_scale = Some(crate::nested_scale::NestedScale::parse(&value)?);
                }
                "--input-profile" if config.input_profile.is_none() => {
                    config.input_profile = Some(crate::input_profile::InputProfile::read(
                        std::path::Path::new(&value),
                    )?);
                }
                "--shortcuts" if !shortcuts_set => {
                    config.shortcuts =
                        crate::shortcuts::Shortcuts::read(std::path::Path::new(&value))?;
                    shortcuts_set = true;
                }
                "--screencopy" if value == "on" && !config.screencopy => config.screencopy = true,
                "--xwayland" if value == "on" && !config.xwayland => config.xwayland = true,
                "--media-keys" if value == "on" && !config.media_keys => config.media_keys = true,
                "--launcher-program" if config.launcher.is_none() => {
                    config.launcher = Some(Program {
                        executable: value,
                        args: vec![],
                    })
                }
                "--terminal-program" if config.terminal.is_none() => {
                    config.terminal = Some(Program {
                        executable: value,
                        args: vec![],
                    })
                }
                "--shell-program" if config.shell.is_none() => {
                    config.shell = Some(Program {
                        executable: value,
                        args: vec![],
                    })
                }
                "--shell-arg" => config
                    .shell
                    .as_mut()
                    .ok_or("configure shell program first")?
                    .args
                    .push(value),
                "--launcher-arg" => config
                    .launcher
                    .as_mut()
                    .ok_or("configure launcher program first")?
                    .args
                    .push(value),
                "--terminal-arg" => config
                    .terminal
                    .as_mut()
                    .ok_or("configure terminal program first")?
                    .args
                    .push(value),
                _ => return Err("unknown or duplicate launch option".into()),
            }
        }
        if !remainder.is_empty() {
            return Err("missing launch option value".into());
        }
        if config.xwayland
            && config
                .nested_scale
                .is_some_and(|scale| scale != Default::default())
        {
            return Err("scaled nested output and XWayland are not yet supported together".into());
        }
        if config.media_keys && config.shell.is_none() {
            return Err("media keys require an explicitly configured shell".into());
        }
        Ok(config)
    }
    pub(crate) fn has_shell(&self) -> bool {
        self.shell.is_some()
    }
    pub(crate) fn start_shell(
        &self,
        display: &OsStr,
        control: &crate::control::Control,
        xdisplay: Option<&str>,
    ) -> std::io::Result<Option<Child>> {
        let Some(program) = &self.shell else {
            return Ok(None);
        };
        let mut command = Command::new(&program.executable);
        command
            .args(&program.args)
            .env("WAYLAND_DISPLAY", display)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env("XDG_SESSION_TYPE", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env("GDK_BACKEND", "wayland")
            .env("BD_CONTROL_SOCKET", control.path())
            .env("BD_CONTROL_TOKEN", control.token());
        x_environment(&mut command, xdisplay);
        command.spawn().map(Some)
    }
    pub(crate) fn enabled(&self, kind: LaunchKind) -> bool {
        self.program(kind).is_some()
    }
    fn program(&self, kind: LaunchKind) -> Option<&Program> {
        match kind {
            LaunchKind::Launcher => self.launcher.as_ref(),
            LaunchKind::Terminal => self.terminal.as_ref(),
        }
    }
}

fn x_environment(command: &mut Command, xdisplay: Option<&str>) {
    command.env_remove("XAUTHORITY");
    if let Some(display) = xdisplay {
        command
            .env("DISPLAY", display)
            .env("QT_QPA_PLATFORM", "wayland;xcb")
            .env("GDK_BACKEND", "wayland,x11");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchKind {
    Launcher,
    Terminal,
}

#[derive(Default)]
pub(crate) struct Children {
    launcher: Option<Child>,
    terminals: Vec<Child>,
}
impl Children {
    pub(crate) fn stop(&mut self) {
        for child in self.launcher.iter_mut().chain(self.terminals.iter_mut()) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    pub(crate) fn reap(&mut self) {
        if let Some(child) = self.launcher.as_mut()
            && !matches!(child.try_wait(), Ok(None))
        {
            self.launcher = None;
        }
        self.terminals
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }
    pub(crate) fn handle(&mut self, server: &mut Server, display: &OsStr, kind: LaunchKind) {
        self.reap();
        if kind == LaunchKind::Launcher
            && let Some(child) = self.launcher.as_ref()
        {
            // Only request close from a mapped surface owned by the child we
            // actually spawned, not an app with a matching untrusted title/ID.
            // This is a convenience within a private nested session, not a
            // privilege/authentication boundary.
            if let Some(window) = server.windows.iter().find(|entry| {
                entry.handle.is_some()
                    && entry
                        .window
                        .toplevel()
                        .and_then(|top| top.wl_surface().client())
                        .and_then(|client| client.get_credentials(&server.dh).ok())
                        .is_some_and(|credentials| {
                            u32::try_from(credentials.pid).ok() == Some(child.id())
                        })
            }) && let Some(top) = window.window.toplevel()
            {
                top.send_close();
            }
            return;
        }
        if self.terminals.len() >= 16 {
            return;
        }
        let Some(program) = server.launch_config.program(kind) else {
            return;
        };
        let mut command = Command::new(&program.executable);
        command
            .args(&program.args)
            .env("WAYLAND_DISPLAY", display)
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .env_remove("BD_CONTROL_TOKEN")
            .env_remove("BD_CONTROL_SOCKET")
            .env_remove("BD_PRIVATE_BUS")
            .env("XDG_SESSION_TYPE", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env("GDK_BACKEND", "wayland");
        x_environment(&mut command, server.x11.display.as_deref());
        match command.spawn() {
            Ok(child) => {
                server.grant_launch_focus(child.id(), server.workspace);
                match kind {
                    LaunchKind::Launcher => self.launcher = Some(child),
                    LaunchKind::Terminal => self.terminals.push(child),
                }
            }
            Err(error) => eprintln!("Nested shortcut launch failed: {error}"),
        }
    }
}

#[test]
fn literal_config_and_default_disabled() {
    assert!(!LaunchConfig::default().enabled(LaunchKind::Launcher));
    assert!(!LaunchConfig::default().screencopy);
    assert!(!LaunchConfig::default().media_keys);
    assert!(LaunchConfig::parse(&["--media-keys".into(), "on".into()]).is_err());
    assert!(
        LaunchConfig::parse(&[
            "--media-keys".into(),
            "on".into(),
            "--shell-program".into(),
            "bd-desktop".into()
        ])
        .unwrap()
        .media_keys
    );
    assert!(
        LaunchConfig::parse(&["--screencopy".into(), "on".into()])
            .unwrap()
            .screencopy
    );
    assert!(LaunchConfig::parse(&["--screencopy".into(), "off".into()]).is_err());
    let args = [
        "--launcher-program",
        "bd-desktop",
        "--launcher-arg",
        "--launcher",
        "--terminal-program",
        "foot",
        "--terminal-arg",
        "a b; literal",
    ]
    .map(String::from);
    let config = LaunchConfig::parse(&args).unwrap();
    assert_eq!(config.launcher.unwrap().args, ["--launcher"]);
    assert_eq!(config.terminal.unwrap().args, ["a b; literal"]);
    assert!(LaunchConfig::parse(&["--launcher-arg".into(), "x".into()]).is_err());
    assert!(LaunchConfig::parse(&["--terminal-program".into()]).is_err());
}
