//! Owner-only marker for the explicitly invoked local development overlay.
//! A stale PID marker must not authorize signalling an unrelated process.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

pub(super) struct Marker(PathBuf);
impl Drop for Marker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn prepare(reload: &Arc<AtomicBool>) -> io::Result<Option<Marker>> {
    let Some(root) = std::env::var_os("BD_DEV_SESSION_ROOT") else {
        return Ok(None);
    };
    let root = fs::canonicalize(root)?;
    // Never install a handler for an ordinary packaged session.
    if std::env::current_exe()? != root.join("bin/bd-compositor") {
        return Ok(None);
    }
    let runtime = PathBuf::from(
        std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("Missing XDG_RUNTIME_DIR"))?,
    );
    let uid = smithay::reexports::rustix::process::geteuid().as_raw();
    if !runtime.is_absolute()
        || fs::canonicalize(&runtime)? != runtime
        || fs::metadata(&runtime)?.uid() != uid
        || fs::metadata(&runtime)?.mode() & 0o077 != 0
    {
        return Err(io::Error::other(
            "Development runtime directory not private",
        ));
    }
    let pid = std::process::id();
    let stat = fs::read_to_string("/proc/self/stat")?;
    let start = stat
        .rsplit_once(')')
        .and_then(|(_, tail)| tail.split_whitespace().nth(19))
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| io::Error::other("Cannot determine process start time"))?;
    signal_hook::flag::register(signal_hook::consts::SIGUSR1, reload.clone())?;
    let path = runtime.join(format!("bd-dev-shell-{pid}.pid"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let marker = Marker(path);
    writeln!(file, "{pid} {start}")?;
    Ok(Some(marker))
}
