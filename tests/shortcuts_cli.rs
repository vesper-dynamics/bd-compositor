//! Exercise the public headless CLI; an invalid startup config must be rejected
//! before either backend opens a display or physical device.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bd-compositor"))
        .env_clear()
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn describes_validates_and_refuses_invalid_startup_without_display() {
    let describe = invoke(&["--describe-shortcuts"]);
    assert!(describe.status.success(), "{:?}", describe.stderr);
    let description: Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(description["version"], 1);
    assert_eq!(description["activation"], "restart");
    assert_eq!(description["actions"].as_array().unwrap().len(), 9);
    assert_eq!(description["keys"].as_array().unwrap().len(), 33);
    assert!(
        description["reserved"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("Ctrl+Alt+Esc"))
    );
    let root = std::env::temp_dir().join(format!(
        "bd-shortcuts-cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    struct Cleanup<'a>(&'a Path);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0);
        }
    }
    let _cleanup = Cleanup(&root);
    let path = root.join("fixture.json");
    let path_arg = path.to_str().unwrap();
    let mut custom = description["defaults"].clone();
    custom["bindings"]["close"] = serde_json::json!("Alt+X");
    fs::write(&path, serde_json::to_vec(&custom).unwrap()).unwrap();
    let result = invoke(&["--validate-shortcuts", path_arg]);
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        custom
    );
    for invalid in ["Alt+Tab", "Super+1", "Ctrl+Alt+Esc", "bad"] {
        custom["bindings"]["close"] = serde_json::json!(invalid);
        fs::write(&path, serde_json::to_vec(&custom).unwrap()).unwrap();
        let result = invoke(&["--validate-shortcuts", path_arg]);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        // Validation stops before a backend can open even a fake display.
        let result = invoke(&["--nested", "--shortcuts", path_arg]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("close"));
        #[cfg(feature = "drm")]
        {
            let result = invoke(&["--drm", "--shortcuts", path_arg]);
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("close"));
        }
    }
}
