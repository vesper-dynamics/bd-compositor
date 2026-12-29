//! Public headless profile path: no device discovery or graphics required.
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
fn topology_validates_strict_file_and_never_applies_it() {
    let tmp = Temp(std::env::temp_dir().join(format!(
            "bd-layout-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    fs::create_dir(&tmp.0).unwrap();
    let path = tmp.0.join("layout.json");
    let arg = path.to_str().unwrap();
    let mut layout = serde_json::json!({"version":1,"outputs":[{"id":"pci0000:00/0000:0a:00.0#DP-1","resolution":{"width":3440,"height":1440},"scale_120":150,"rotation":"normal","x":0,"y":0}]});
    fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
    let valid = run(&["--validate-output-layout", arg]);
    assert!(valid.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&valid.stdout).unwrap(),
        layout
    );
    layout["outputs"][0]["scale_120"] = serde_json::json!(0);
    fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
    assert!(!run(&["--validate-output-layout", arg]).status.success());
    #[cfg(feature = "drm")]
    {
        let invalid = run(&["--drm", "--output-id", "../fake#DP-1"]);
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid --output-id"));
        let conflict = run(&[
            "--drm",
            "--output-id",
            "pci0000:00/0000:0a:00.0#DP-1",
            "--connector",
            "DP-1",
        ]);
        assert!(String::from_utf8_lossy(&conflict.stderr).contains("cannot be combined"));
    }
}
