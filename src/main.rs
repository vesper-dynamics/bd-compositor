//! Explicit backend selection. Never selects or installs a host login session.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--list-controllers"] {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &bd_compositor::controllers::ControllerInventory::discover()?
            )?
        );
        return Ok(());
    }
    if args == ["--list-outputs"] {
        println!(
            "{}",
            serde_json::to_string_pretty(&bd_compositor::output_topology::Inventory::discover()?)?
        );
        return Ok(());
    }
    if let [flag, path] = args.as_slice()
        && (flag == "--validate-output-layout" || flag == "--plan-output-layout")
    {
        let layout = bd_compositor::output_topology::Layout::read(std::path::Path::new(path))?;
        if flag == "--plan-output-layout" {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &layout.plan(&bd_compositor::output_topology::Inventory::discover()?)?
                )?
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&layout)?);
        }
        return Ok(());
    }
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
                "bd-compositor --drm [--device /dev/dri/cardN] [--connector DP-1] [--output-id ID (instead of device/connector)] [--mode WIDTHxHEIGHT@HZ] [--vrr on] [--managed-session on] [--polkit-agent on] [--xwayland on] [--shortcuts PATH] [--input-profile PATH] [same explicit launch options as --nested] [--screencopy on]\nExperimental single-output; separate active text VT or verified display-manager Wayland session."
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
            "bd-compositor --nested | --drm (optional drm feature)\nExplicitly open an isolated Smithay Wayland compositor in a normal host window. No clients are autostarted by default. Optional --xwayland on starts a separate rootless X11 display for this session. Optional --screencopy on enables session-local screenshot access for clients; disabled by default. --media-keys on routes media keys only to an explicitly configured shell. Explicit --shell-program PATH [--shell-arg ARG] starts a cooperating shell and private control channel. Optional --launcher-program PATH [--launcher-arg ARG] and --terminal-program PATH [--terminal-arg ARG] enable deliberate nested Super+Space and Super+Enter launches. Optional --scale DECIMAL configures nested output scale from 1 to 3 in steps of 1/120 (native and scaled XWayland are refused). Optional --shortcuts PATH loads a complete validated version-1 shortcut map at startup; defaults remain available without a file. --describe-shortcuts and --validate-shortcuts PATH are headless JSON commands. --input-profile PATH selects a validated session-local keyboard profile (optional native mouse acceleration); --describe-input-profile and --validate-input-profile PATH are headless JSON commands. --list-outputs reads sysfs only; --validate-output-layout PATH and --plan-output-layout PATH validate or plan a desired multi-output topology, without applying it. --list-controllers lists candidate Linux evdev interfaces from sysfs only."
        );
        return Ok(());
    }
    Err("Unknown option; use --help".into())
}
