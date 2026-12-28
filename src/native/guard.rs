//! Fail closed before opening a seat: only an explicitly selected active text VT.
use std::{env, fs, path::Path};

pub(super) fn validate() -> Result<(), Box<dyn std::error::Error>> {
    if env::var_os("DISPLAY").is_some()
        || env::var_os("WAYLAND_DISPLAY").is_some()
        || env::var_os("WAYLAND_SOCKET").is_some()
        || env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind != "tty")
    {
        return Err("native mode must be started from a separate text virtual terminal, not a graphical session".into());
    }
    if smithay::reexports::rustix::process::geteuid().is_root() {
        return Err("native mode must run as the logged-in user, never root".into());
    }
    let terminal = fs::read_link("/proc/self/fd/0")?;
    let active = fs::read_to_string("/sys/class/tty/tty0/active")?;
    if !is_active_vt(&terminal, active.trim()) {
        return Err("native mode requires stdin on the active Linux text virtual terminal".into());
    }
    let stdin = std::io::stdin();
    use smithay::reexports::rustix::{
        process::{getpgrp, getsid},
        termios::{tcgetpgrp, tcgetsid},
    };
    if tcgetpgrp(&stdin)? != getpgrp() || tcgetsid(&stdin)? != getsid(None)? {
        return Err("native mode must be the foreground job of the active text VT".into());
    }
    Ok(())
}

fn is_active_vt(terminal: &Path, active: &str) -> bool {
    let Some(number) = active
        .strip_prefix("tty")
        .and_then(|n| n.parse::<u8>().ok())
    else {
        return false;
    };
    (1..=63).contains(&number) && terminal == Path::new("/dev").join(active)
}

#[test]
fn only_active_real_terminal() {
    assert!(is_active_vt(Path::new("/dev/tty3"), "tty3"));
    for path in ["/dev/pts/3", "/dev/tty2", "/dev/tty0", "/dev/null"] {
        assert!(!is_active_vt(Path::new(path), "tty3"));
    }
    assert!(!is_active_vt(Path::new("/dev/tty0"), "tty0"));
}
