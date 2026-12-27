//! Explicit nested entry point. Never chooses a DRM or login-session backend.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--nested") {
        return bd_compositor::nested::run_with(bd_compositor::launch::LaunchConfig::parse(
            &args[1..],
        )?);
    }
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!(
            "bd-compositor --nested\nExplicitly open an isolated Smithay Wayland compositor in a normal host window. No clients are autostarted by default. Explicit --shell-program PATH [--shell-arg ARG] starts a cooperating shell and private control channel. Optional --launcher-program PATH [--launcher-arg ARG] and --terminal-program PATH [--terminal-arg ARG] enable deliberate nested Super+Space and Super+Enter launches."
        );
        return Ok(());
    }
    Err("Unknown option; use --help".into())
}
