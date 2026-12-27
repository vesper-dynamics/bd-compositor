//! Explicit nested entry point. Never chooses a DRM or login-session backend.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--nested"] {
        return bd_compositor::nested::run();
    }
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!(
            "bd-compositor --nested\nExplicitly open an isolated Smithay Wayland compositor in a normal host window. No clients are autostarted."
        );
        return Ok(());
    }
    Err("Unknown option; use --help".into())
}
