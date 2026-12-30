//! Fail closed before opening a seat: an active text VT or a verified login-manager Wayland session.
use std::{env, fs, path::Path};

pub(super) fn validate(managed: bool) -> Result<(), Box<dyn std::error::Error>> {
    if env::var_os("DISPLAY").is_some()
        || env::var_os("WAYLAND_DISPLAY").is_some()
        || env::var_os("WAYLAND_SOCKET").is_some()
        || env::var("XDG_SESSION_TYPE")
            .is_ok_and(|kind| kind != if managed { "wayland" } else { "tty" })
    {
        return Err("native mode must start from a separate active login session, not an existing graphical display".into());
    }
    if smithay::reexports::rustix::process::geteuid().is_root() {
        return Err("native mode must run as the logged-in user, never root".into());
    }
    let active = fs::read_to_string("/sys/class/tty/tty0/active")?;
    if managed {
        // "self" resolves the actual caller's logind session, not an arbitrary
        // XDG_SESSION_ID or a user-supplied PID. Fail closed before libseat.
        let output = std::process::Command::new("/usr/bin/timeout")
            .args([
                "2s",
                "/usr/bin/loginctl",
                "show-session",
                "self",
                "-p",
                "Id",
                "-p",
                "User",
                "-p",
                "Active",
                "-p",
                "Remote",
                "-p",
                "Class",
                "-p",
                "Type",
                "-p",
                "VTNr",
                "-p",
                "Seat",
            ])
            .env("LC_ALL", "C")
            .output()?;
        let uid = smithay::reexports::rustix::process::geteuid().as_raw();
        if !output.status.success()
            || output.stdout.len() > 4096
            || !managed_session_matches(
                std::str::from_utf8(&output.stdout)?,
                uid,
                active.trim(),
                env::var("XDG_SESSION_ID").ok().as_deref(),
            )
        {
            return Err("Managed native mode requires the actual active local Wayland logind session on its own VT".into());
        }
        return Ok(());
    }
    let terminal = fs::read_link("/proc/self/fd/0")?;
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

fn managed_session_matches(data: &str, uid: u32, active: &str, expected_id: Option<&str>) -> bool {
    let mut fields = std::collections::BTreeMap::new();
    for line in data.lines() {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        if fields.insert(key, value).is_some() {
            return false;
        }
    }
    let get = |key| fields.get(key).copied();
    let Some(vt) = get("VTNr").and_then(|v| v.parse::<u8>().ok()) else {
        return false;
    };
    get("User").and_then(|v| v.parse::<u32>().ok()) == Some(uid)
        && get("Active") == Some("yes")
        && get("Remote") == Some("no")
        && matches!(get("Class"), Some("user" | "user-early"))
        && get("Type") == Some("wayland")
        && get("Seat") == Some("seat0")
        && (1..=63).contains(&vt)
        && active == format!("tty{vt}")
        && get("Id").is_some_and(|id| !id.is_empty() && expected_id.is_none_or(|e| e == id))
}

#[test]
fn login_manager_requires_actual_local_active_session() {
    let good =
        "Id=4\nUser=1000\nActive=yes\nRemote=no\nClass=user\nType=wayland\nVTNr=3\nSeat=seat0\n";
    assert!(managed_session_matches(good, 1000, "tty3", Some("4")));
    assert!(!managed_session_matches(good, 1001, "tty3", Some("4")));
    assert!(!managed_session_matches(good, 1000, "tty2", Some("4")));
    assert!(!managed_session_matches(good, 1000, "tty3", Some("9")));
    assert!(!managed_session_matches(
        &good.replace("Active=yes", "Active=no"),
        1000,
        "tty3",
        None
    ));
    assert!(!managed_session_matches(
        &good.replace("Remote=no", "Remote=yes"),
        1000,
        "tty3",
        None
    ));
    assert!(!managed_session_matches(
        &good.replace("Type=wayland", "Type=tty"),
        1000,
        "tty3",
        None
    ));
}
