//! Invalid/unsupported scaling is rejected before opening any host backend.
fn invoke(args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_bd-compositor"))
        .env_clear()
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn invalid_scale_and_incompatible_backends_refuse_before_display() {
    for value in ["0.5", "3.1", "1.123456", "NaN"] {
        let result = invoke(&["--nested", "--scale", value]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("scale"));
    }
    let result = invoke(&["--nested", "--scale", "1.25", "--xwayland", "on"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("XWayland"));
    #[cfg(feature = "drm")]
    {
        let result = invoke(&["--drm", "--scale", "1.25"]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("nested-only"));
    }
}
