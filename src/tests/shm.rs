//! Unlinked shared-memory files for synthetic Wayland clients.
use std::{
    fs::File,
    sync::atomic::{AtomicU64, Ordering},
};

/// Create an anonymous file. Tests run on many threads, so names are counted.
pub(crate) fn file(length: u64) -> File {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "bd-shm-fixture-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    file.set_len(length).unwrap();
    file
}
