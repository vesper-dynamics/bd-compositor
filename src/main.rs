//! Explicit backend selection. Never selects or installs a host login session.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--describe-input-profile"] {
        println!(
            "{}",
            bd_compositor::input_profile::InputProfile::default().canonical_json()?
        );
        return Ok(());
    }
    if let [flag, path] = args.as_slice()
        && flag == "--validate-input-profile"
    {
        println!(
            "{}",
            bd_compositor::input_profile::InputProfile::read(std::path::Path::new(path))?
                .canonical_json()?
        );
        return Ok(());
    }
    if args == ["--describe-shortcuts"] {
        println!("{}", bd_compositor::shortcuts::Shortcuts::describe()?);
        return Ok(());
    }
    if let [flag, path] = args.as_slice()
        && flag == "--validate-shortcuts"
    {
        let shortcuts = bd_compositor::shortcuts::Shortcuts::read(std::path::Path::new(path))?;
        println!("{}", shortcuts.canonical_json()?);
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "--nested") {
        return bd_compositor::nested::run_with(bd_compositor::launch::LaunchConfig::parse(
            &args[1..],
        )?);
    }
    if args.first().is_some_and(|arg| arg == "--drm") {
        if args.get(1).is_some_and(|arg| arg == "--help") {
            println!(
                "bd-compositor --drm [--device /dev/dri/cardN] [--connector DP-1] [--mode WIDTHxHEIGHT@HZ] [--vrr on] [--xwayland on] [--shortcuts PATH] [--input-profile PATH] [same explicit launch options as --nested] [--screencopy on]\nExperimental, single-output; run only from a separate active text VT."
            );
            return Ok(());
        }
        #[cfg(feature = "drm")]
        {
            return bd_compositor::native::run(bd_compositor::native::Config::parse(&args[1..])?);
        }
        #[cfg(not(feature = "drm"))]
        return Err("Native backend not built; build with --features drm".into());
    }
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!(
            "bd-compositor --nested | --drm (optional drm feature)\nExplicitly open an isolated Smithay Wayland compositor in a normal host window. No clients are autostarted by default. Optional --xwayland on starts a separate rootless X11 display for this session. Optional --screencopy on enables session-local screenshot access for clients; disabled by default. --media-keys on routes media keys only to an explicitly configured shell. Explicit --shell-program PATH [--shell-arg ARG] starts a cooperating shell and private control channel. Optional --launcher-program PATH [--launcher-arg ARG] and --terminal-program PATH [--terminal-arg ARG] enable deliberate nested Super+Space and Super+Enter launches. Optional --scale DECIMAL configures nested output scale from 1 to 3 in steps of 1/120 (native and scaled XWayland are refused). Optional --shortcuts PATH loads a complete validated version-1 shortcut map at startup; defaults remain available without a file. --describe-shortcuts and --validate-shortcuts PATH are headless JSON commands. --input-profile PATH selects a validated session-local keyboard profile (optional native mouse acceleration); --describe-input-profile and --validate-input-profile PATH are headless JSON commands."
        );
        return Ok(());
    }
    Err("Unknown option; use --help".into())
}
