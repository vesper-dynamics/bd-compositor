//! Headless versioned profile contract; invalid or unsupported nested settings
//! are refused before a graphical backend can start.
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bd-compositor"))
        .env_clear()
        .args(args)
        .output()
        .unwrap()
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn explicit_profile_roundtrip_and_backend_refusal() {
    let root = Temp(std::env::temp_dir().join(format!(
            "bd-input-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    fs::create_dir(&root.0).unwrap();
    let path = root.0.join("profile.json");
    let path_arg = path.to_str().unwrap();
    let described = run(&["--describe-input-profile"]);
    assert!(described.status.success());
    let mut profile: Value = serde_json::from_slice(&described.stdout).unwrap();
    profile["keyboard"]["layouts"] = serde_json::json!(["us", "de"]);
    profile["keyboard"]["variants"] = serde_json::json!(["dvorak", ""]);
    profile["keyboard"]["options"] = serde_json::json!(["grp:alt_shift_toggle"]);
    profile["mouse"] = serde_json::json!({"acceleration":"flat","speed":0.4});
    fs::write(&path, serde_json::to_vec(&profile).unwrap()).unwrap();
    let validated = run(&["--validate-input-profile", path_arg]);
    assert!(validated.status.success(), "{:?}", validated.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&validated.stdout).unwrap(),
        profile
    );
    let refusal = run(&["--nested", "--input-profile", path_arg]);
    assert!(!refusal.status.success());
    assert!(String::from_utf8_lossy(&refusal.stderr).contains("native libinput-only"));
    profile["mouse"]["speed"] = serde_json::json!(2);
    fs::write(&path, serde_json::to_vec(&profile).unwrap()).unwrap();
    assert!(
        !run(&["--validate-input-profile", path_arg])
            .status
            .success()
    );
    #[cfg(feature = "drm")]
    {
        let refusal = run(&["--drm", "--input-profile", path_arg]);
        assert!(!refusal.status.success());
        assert!(String::from_utf8_lossy(&refusal.stderr).contains("mouse speed"));
    }
    fs::write(&path, vec![b' '; 8193]).unwrap();
    assert!(
        !run(&["--validate-input-profile", path_arg])
            .status
            .success()
    );
    let linked = root.0.join("link.json");
    std::os::unix::fs::symlink(&path, &linked).unwrap();
    assert!(
        !run(&["--validate-input-profile", linked.to_str().unwrap()])
            .status
            .success()
    );
}
