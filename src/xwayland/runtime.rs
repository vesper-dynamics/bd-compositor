//! Explicit X server lifecycle and collision-averse local display reservation.
use crate::server::Server;
use smithay::{
    reexports::{
        calloop::{EventLoop, RegistrationToken},
        wayland_server::Display,
    },
    wayland::xwayland_shell::XWaylandShellState,
    xwayland::{X11Wm, XWayland, XWaylandEvent},
};
use std::{
    os::unix::fs::PermissionsExt,
    process::Stdio,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct XRuntime {
    pub(super) shell: Option<XWaylandShellState>,
    pub(super) xwm: Option<X11Wm>,
    pub display: Option<String>,
    pub failed: bool,
}

// Smithay's automatic allocation may reclaim a lock if its PID is invisible
// in our PID namespace, and may miss a host's abstract X11 listening socket.
// Never try an occupied slot, not even a supposedly stale one. High display
// numbers avoid the conventional desktop range. Do not connect to probe.
fn available_display() -> std::io::Result<u32> {
    use std::io::Read;
    use std::io::{Error, ErrorKind};
    let unix = std::fs::read_to_string("/proc/net/unix")?;
    let mut random = [0];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let offset = u32::from(random[0]) % 64;
    for i in 0..64 {
        let number = 64 + (offset + i) % 64;
        let socket = format!("/tmp/.X11-unix/X{number}");
        let lock = format!("/tmp/.X{number}-lock");
        if [socket.as_str(),lock.as_str()].iter().any(|path|
            !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound))
        {
            continue;
        }
        if socket_in_use(&unix, &socket) {
            continue;
        }
        return Ok(number);
    }
    Err(Error::new(
        ErrorKind::AddrInUse,
        "No unused Baby Dragon X11 display in :64..:127",
    ))
}
fn socket_in_use(inventory: &str, socket: &str) -> bool {
    inventory
        .lines()
        .filter_map(|line| line.split_whitespace().nth(7))
        .any(|name| name == socket || name.strip_prefix('@') == Some(socket))
}

#[test]
fn reserves_neither_filesystem_nor_abstract_host_socket() {
    let inventory = "000: 2 0 10000 1 01 45594 /tmp/.X11-unix/X64
000: 2 0 10000 1 01 45595 @/tmp/.X11-unix/X65";
    assert!(socket_in_use(inventory, "/tmp/.X11-unix/X64"));
    assert!(socket_in_use(inventory, "/tmp/.X11-unix/X65"));
    assert!(!socket_in_use(inventory, "/tmp/.X11-unix/X6"));
    assert!(!socket_in_use(inventory, "/tmp/.X11-unix/X66"));
}

pub(crate) struct XEvents {
    events: EventLoop<'static, Server>,
    token: RegistrationToken,
}
impl Drop for XEvents {
    fn drop(&mut self) {
        // The Ready callback owns a loop handle; explicitly break that cycle
        // so Smithay drops XWayland and unlinks its own display socket/lock.
        self.events.handle().remove(self.token);
    }
}

// Separate event loop uses the same Server as Wayland dispatch. Native seat
// and DRM callbacks remain owned by their existing backend event loop.
pub(crate) fn start(
    display: &mut Display<Server>,
    server: &mut Server,
) -> Result<Option<XEvents>, Box<dyn std::error::Error>> {
    if !server.launch_config.xwayland {
        return Ok(None);
    }
    let events = EventLoop::try_new()?;
    server.x11.shell = Some(XWaylandShellState::new::<Server>(&server.dh));
    let (xwayland, client) = XWayland::spawn(
        &server.dh,
        Some(available_display()?),
        std::iter::empty::<(&str, &str)>(),
        false,
        Stdio::null(),
        Stdio::inherit(),
        |_| {},
    )?;
    let display_number = xwayland.display_number();
    // No abstract Unix socket. Restrict the newly reserved filesystem socket
    // before advertising it or launching any client. Do not chmod host sockets.
    std::fs::set_permissions(
        format!("/tmp/.X11-unix/X{display_number}"),
        std::fs::Permissions::from_mode(0o600),
    )?;
    let handle = events.handle();
    let wm_handle = handle.clone();
    let token =
        handle.insert_source(xwayland, move |event, _, server: &mut Server| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number,
            } => match X11Wm::start_wm(wm_handle.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    server.x11.xwm = Some(wm);
                    server.x11.display = Some(format!(":{display_number}"));
                }
                Err(error) => {
                    eprintln!("XWayland window manager startup failed: {error}");
                    server.x11.failed = true;
                }
            },
            XWaylandEvent::Error => server.x11.failed = true,
        })?;
    let mut events = XEvents { events, token };
    let start = Instant::now();
    while server.x11.display.is_none()
        && !server.x11.failed
        && start.elapsed() < Duration::from_secs(5)
    {
        display.dispatch_clients(server)?;
        display.flush_clients()?;
        events.events.dispatch(Duration::from_millis(5), server)?;
    }
    if server.x11.display.is_none() || server.x11.failed {
        return Err("XWayland failed to initialize; no shell or clients launched".into());
    }
    println!(
        "Session XWayland ready. DISPLAY={}",
        server.x11.display.as_deref().unwrap()
    );
    Ok(Some(events))
}

/// X11 support is optional in a real session: without it, only X11 apps fail.
#[cfg_attr(not(feature = "drm"), allow(dead_code))]
pub(crate) fn start_or_continue(
    display: &mut Display<Server>,
    server: &mut Server,
) -> Option<XEvents> {
    start(display, server).unwrap_or_else(|error| {
        eprintln!("X11 apps are unavailable in this session: {error}");
        server.abandon_x11();
        None
    })
}

pub(crate) fn dispatch(
    events: &mut Option<XEvents>,
    server: &mut Server,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(running) = events {
        running.events.dispatch(Duration::ZERO, server)?;
        if server.x11.failed {
            eprintln!("XWayland stopped; its apps have closed and the session continues");
            *events = None;
            server.abandon_x11();
        }
    }
    Ok(())
}
