# bd-compositor

<img align="right" src="assets/repo-mark.svg" width="96" height="96" alt="Baby Dragon compositor layer mark">

**A focused Wayland compositor for Baby Dragon, built on Rust and Smithay.**

Four workspaces, floating and optional grid tiling, live window geometry, popup grabs, focus-scoped clipboard and drag-and-drop, layer-shell panels, and optional explicit screenshots are implemented in the nested development compositor. The cooperating shell is [bd-desktop](https://github.com/vesper-dynamics/bd-desktop).

[Baby Dragon](https://github.com/vesper-dynamics/baby-dragon) · [Run nested](#run) · [Tiling](#optional-workspace-grid-tiling) · [Native hardware experiment](#experimental-native-hardware-session) · [Roadmap](ROADMAP.md)

**Development snapshot.** The default runs in a normal nested host window. An optional native DRM/KMS backend is an experimental separate foreground VT session; physical display, input and recovery still need validation. Neither mode installs or replaces your existing login session.

![Real nested Baby Dragon compositor with cooperating workspace overview and tiled windows](assets/screenshots/workspaces.png)

*Actual 1280 × 800 render of a disposable nested compositor with bd-desktop, Vesper Dusk and four real app windows distributed across workspaces. The overview displays compositor-owned geometry, not captured thumbnails. [Shell screenshot source](https://github.com/vesper-dynamics/bd-desktop/blob/main/assets/screenshots/workspace-overview.png).*

From sibling checkouts, try the complete nested shell:

```sh
../baby-dragon/scripts/nested-desktop shared saved
```

The [configurable compositor shortcuts](docs/shortcuts.md) support a validated explicit startup map and reserved recovery/workspace keys.

## Run

```sh
cargo run --locked -- --nested
```

The compositor prints its private Wayland socket name. From another terminal, run a Wayland client with `WAYLAND_DISPLAY` set to that name for that command only. For example, run bd-desktop's panel in the nested display. No clients are started automatically.

`./scripts/check` formats/checks the source, runs Clippy and tests the actual Wayland protocol over a private connection. A graphical host and compatible EGL drivers are needed for nested rendering.

## What exists

- Nested Smithay/winit output, software shared-memory buffers, and validated DMA-BUF imports when the renderer exposes formats.
- XDG toplevels and popups, WLR layer shell, output and seat globals, focus-scoped clipboard, primary selection (middle click), and drag-and-drop. Clipboard payloads pass directly between clients within the Baby Dragon display; there is no host clipboard bridge. A private two-client protocol test verifies exact data transfer, rejected cross-client requests and negotiated drop cancellation.
- Keyboard and pointer routing, explicit click focus, validated move/resize requests, maximize/restore, fullscreen, snap, minimize/restore and four virtual workspaces.
- XDG popup position constraints and Smithay popup grabs authorized by a fresh matching seat event.
- Read-only ext-foreign-toplevel-list-v1: mapped window titles and application IDs for clients on the private nested display. The standard protocol is read-only; an explicitly spawned cooperating shell can additionally use the opt-in private control channel.
- A private real-client test verifies SHM mapping, foreign-toplevel updates, panel geometry, maximize/fullscreen/restore, minimize, workspace moves, and valid/invalid popup serials.

### Nested shortcuts

- Alt+F4 or Super+Q: request clean close of focused application.
- Super+F: toggle true full-output fullscreen. Shell islands hide and temporarily reveal at the corresponding screen edge. Normal maximized and snapped windows also use the complete non-reserved work area; non-reserving Split islands dodge only when an actual capsule is covered.
- Super+Left/Right: snap; Super+Up: maximize; Super+Down: minimize.
- Alt+Tab: cycle current workspace's windows, including minimized windows.
- Super+1–4: switch workspace; Super+Shift+1–4: move focused window.
- Super+Shift+T: toggle current workspace tiling; Super+Shift+W: show/hide the configured shell workspace overview.

These keys belong only to the nested seat; the host compositor may intercept them. With the cooperating desktop shell configured, Super+Space toggles the very same launcher used by the dock Apps button through the private shell control channel. In shell-less usage, optional program configuration enables the standalone Super+Space launcher (a clean close request to the direct child toggles it) and Super+Enter (terminal):

```sh
cargo run --locked -- --nested \
  --launcher-program /absolute/path/to/bd-desktop --launcher-arg --launcher \
  --terminal-program foot
```

Programs are literal argv, started only on the deliberate shortcut. The child receives the nested Wayland display and no X11 DISPLAY unless XWayland is explicitly enabled; application behavior outside the compositor is still its own. Without a cooperating shell or explicitly configured programs, launch shortcuts are not enabled. Named cursors use the host window's cursor theme; client cursor images are rendered with their hotspots inside the nested scene. No host cursor setting is changed.

This is a compositor foundation, not a production greeter session. Physical rendering, input/VT recovery and broader client interoperability need hardware tests. Nested fractional scale, private protocol tests for the session-lock foundation and rootless XWayland are implemented within the documented development boundaries; native multi-output/scaling, authentication, and expanded XWayland interoperability remain work. The compositor owns surfaces and input, never activity history or model context: bd-collaboration and bd-context provide that state for bd-desktop.

MIT; Smithay attribution is in docs/SMITHAY-LICENSE.txt.

## Experimental native hardware session

Native support is opt-in: Linux libdrm, Mesa GBM/EGL, libinput, libudev and
libseat development libraries are needed in addition to nested requirements.
Use logind or seatd through libseat; never run the compositor as root.

Build while still in Plasma (no device or session access):

```sh
cargo build --locked --features drm
./scripts/check --drm
```

From a **separate unused text VT**, log in normally; do not log out of Plasma.
Record the Plasma VT before switching (e.g. `loginctl session-status`). Run
the following only as the foreground job of that new VT, not in a terminal
emulator or over SSH:

```sh
./target/debug/bd-compositor --drm --terminal-program foot
```

Super+Enter starts the configured terminal. Ctrl+Alt+Esc exits; Ctrl+Alt+F1–F12
asks libseat to switch VTs. Switch back to the original Plasma VT after exiting.
Use `--device /dev/dri/card1 --connector DP-3` to choose an explicitly
connected output, if needed (names vary by machine). The compositor discovers
seat-owned cards through udev and selects one connected monitor, its preferred
resolution and highest advertised refresh at that resolution. To require the
advertised 3440×1440 nominal 144 Hz mode, use `--mode 3440x1440@144`. Whole Hz
requests choose the closest advertised timing within strictly 0.5 Hz; fractional
requests (e.g. `--mode 3440x1440@143.970`) require exact millihertz. A missing
mode is an error, never a silent resolution/refresh fallback. Add `--vrr on`
to request the KMS adaptive-sync property if the selected connector/CRTC
reports support; unsupported hardware fails clearly. This is property enablement,
not yet application-paced adaptive frame scheduling or validated FreeSync behavior.
Other connectors
on that card are not enabled in the native session. The Wayland output
advertises the actual KMS mode and physical size. Rendering uses GBM/EGL with
page-flip pacing; relative and absolute pointer input and keyboard use libinput.
On VT loss the backend suspends input, releases grabs and pressed state, pauses
DRM and discards swapchain state. On reacquisition it rebuilds scanout, clears
pending flips and resumes input. If the display disappears or flip completion
stalls for three seconds, it exits rather than continuously retrying modesets.

For a panel/wallpaper/taskbar/launcher and separate private D-Bus session, see
`../baby-dragon/scripts/native-desktop --help`. Build the distinct native
binary with `--build`, then use `--run` on a spare active text VT.
No greeter/session file, host settings or default desktop are modified.

**Validation boundary:** native-feature formatting, Clippy, build, mode/card
selection and text-VT guard tests pass; the existing nested tests and virtual
KWin smoke tests pass. No physical KMS mode, input or VT switch was exercised
during development. Treat the first hardware run as an experiment (one
display, scale 1, software fallback cursor). Test terminal drawing, pointer,
keyboard, switch away/back, then clean exit to text and Plasma before adding a
greeter entry. Production screen locking and live multi-monitor layout are not yet available. Physical XWayland/VRR behavior is unverified.

## Optional XWayland

Install the distro's XWayland runtime (Arch: `xorg-xwayland`), then explicitly
pass `--xwayland on` with either backend. The compositor starts a separate
rootless X server before the configured shell, prints its new DISPLAY, and
passes that value only to explicitly started children. Without the flag,
DISPLAY is removed and the X server is not started. Host XAUTHORITY is not
inherited by launched clients. The X server never uses the host Wayland socket
or the host DISPLAY; it is connected by a private compositor socket pair.

```sh
cargo run --locked -- --nested --xwayland on
# In another terminal, substitute the printed high display number, not the host DISPLAY.
DISPLAY=:NUMBER xmessage 'Baby Dragon X11'
```

Managed X11 windows use the same compositor scene, foreign-toplevel list,
keyboard focus, workspace and minimize/restore policies as native Wayland
windows. Move, resize, maximize, fullscreen, snap, close and override-redirect
surfaces have initial support; mixed X11/Wayland selection transfer, X11 grabs,
games/Steam, acceleration and real toolkit interoperability are not verified
or complete. X11 clients on one X display can inspect each other; it is not a
security sandbox. The display is randomly selected in :64..:127 from slots
without any existing lock, filesystem socket or visible abstract socket.
Smithay's underlying reservation is not atomic with the preflight, so a
concurrent unrelated X server claiming that same slot remains a residual
race. Do not run XWayland in a process/container namespace sharing another
desktop's X socket directory without separate mount/network isolation.
The new filesystem socket is restricted to mode 0600 (no abstract listener).
Startup failure or X server disconnect exits the explicitly enabled session;
there is no host display fallback.

`./scripts/xwayland-smoke` requires unprivileged user/mount/network namespaces
and a virtual KWin with XWayland tools. It creates an entirely private /tmp,
HOME, runtime, network namespace, D-Bus and software-rendered nested display;
it fails if this isolation cannot be established. A real X11 client verifies
mapping, actual X keyboard focus, minimize/restore, workspace switching, and
socket/lock removal at graceful shutdown.

## Cooperating shell with live task controls

Build bd-desktop in its sibling checkout, then explicitly start it with the nested compositor:

```sh
cargo run --locked -- --nested \
  --shell-program ../bd-desktop/target/debug/bd-desktop \
  --shell-arg --panel --shell-arg --live-tasks --shell-arg --reserve
```

The compositor starts just the requested shell on its private Wayland socket and provides a separate mode-0600, randomized local control socket with a per-session bearer. The shell can ask for snapshots or explicitly activate, minimize, move windows, switch workspaces and toggle workspace tiling. This is cooperative same-user isolation, not a sandbox against hostile processes running as the same OS user. The ordinary Wayland client socket has only the read-only list. No control socket exists in default --nested mode.

The integration map's optional `../baby-dragon/scripts/nested-smoke` uses a separate virtual KWin instance, temporary home/runtime/DBus and software rendering. It verified mapped GPUI window/panel, 44 px reservation and authorized control. It does not use your running Plasma session or test physical GPU, real pointer/keyboard/menu behavior, or DRM.

For the complete nested development session use
`../baby-dragon/scripts/nested-desktop shared saved`. The integration launcher
starts its own temporary private D-Bus daemon and the cooperating shell, and
allows explicit top/bottom placement. No service claims a host-session name
or installs a real hardware session. Ordinary shortcut clients receive the
nested bus address but not the private-service marker or shell credential.

Nested frame callbacks are paced independently of outer Winit redraw events,
so an idle outer frame does not leave mapped clients waiting forever for a
drawing opportunity. `../baby-dragon/scripts/theme-sync-smoke` tests two actual
private Wayland clients automatically repainting after a shared palette choice.

## Explicit screenshots

Pass `--screencopy on` to either backend to advertise the one-shot
`zwlr_screencopy_manager_v1` version 1 protocol. It is absent by default;
when explicitly enabled, any app on that Baby Dragon display can request a
screenshot. It never reads the host Plasma framebuffer. Captures are
composed from Baby Dragon surfaces only, using a separate offscreen GLES
target; the client supplies exact ARGB8888 shared-memory storage. Supports
full-output and clipped region captures, with optional cursor overlay.
One in-flight request and a 100 ms minimum interval bound repeated capture;
64 MiB frame cap, buffer bounds and output/mode checks reject bad requests.
No files are written or history retained by the compositor. This is not a
continuous screen-sharing/damage-capture service.

`../baby-dragon/scripts/screencopy-smoke` verifies full and clipped capture,
exact red/blue fixture pixels and orientation, and cursor-only differences
using real separate Wayland clients inside a disposable virtual KWin host.
No user content is captured. Physical native screenshot validation is pending.

### Input protocol extensions

Native libinput sessions advertise pointer constraints and relative pointer.
Locked motion suppresses absolute events; accelerated and raw deltas are
preserved, confined motion remains inside the focused input surface, and valid
committed cursor hints can reposition the local cursor on release. The nested
Winit backend exposes only absolute positions, so does **not** advertise
either pointer extension or simulate raw deltas by grabbing the host pointer.
Both backends expose deliberate xdg-activation with recent focused-source
seat serial authority, single-use expiring tokens, and no workspace/lock
bypass. See [input extension policy](docs/input-extensions.md).

## Media keys

An explicitly configured shell can opt in with `--media-keys on` to receive
compositor-local XF86 Play/Pause, Previous, Next and Stop key presses. Only a
new physical key press is queued; held/repeated keys, expired events and a
lost shell/VT are discarded. The cooperating shell consumes each event at
most once over its authenticated local control socket. No D-Bus, player,
shell command or host session is accessed by the compositor itself. Nested
host shortcuts may intercept hardware keys; native physical input still
requires a manual test.

### Session lock foundation (development tests only)

The compositor contains an ext-session-lock-v1 protocol/state foundation,
verified with private client sockets, but neither nested nor DRM mode
advertises this global. A host commit/frame callback alone is not proof
of actual opaque-frame presentation; this must be solved before activation.
The optional sibling [bd-lock](https://github.com/vesper-dynamics/bd-lock)
probe runs only as part of the private test:
`./scripts/lock-protocol-smoke`. There is no real authentication or production
screen-lock guarantee. See [HANDOFF](HANDOFF.md).

### Explicit nested output scale

`bd-compositor --nested --scale 1.25` opts into scaled logical coordinates
without changing host settings. Accepted decimal values are 1–3 in
increments of 1/120; the default remains 1×. Fractional-scale and viewporter
clients receive the actual scale, not a nominal hint. Screenshots return
physical pixels even when capture regions are specified in logical pixels.
Native DRM scaling and scaled XWayland are explicitly unavailable, and
tearing remains unsupported. See [the verified scale contract](docs/nested-scale.md).

### Session-local input profiles

Specify `--input-profile PATH` to select a checked XKB layout/group/variant
configuration and keyboard repeat policy. An optional native-only libinput
mouse acceleration profile/speed is applied to supported device additions
inside the active session, never to the host desktop. Use
`--describe-input-profile` for a JSON template and
`--validate-input-profile PATH` for headless validation.
See [input profiles and current multi-output limitations](docs/input-profiles.md).

### Read-only display topology and controllers

`--list-outputs` reads connector metadata and stable topology IDs;
`--validate-output-layout PATH` and `--plan-output-layout PATH` validate
mixed-scale, rotated multi-output placements without applying them.
`--list-controllers` lists candidate evdev controller capabilities without
opening devices. The native single-output session can explicitly select
`--output-id ID`. See [topology and controller inventory](docs/output-topology.md)
for the development contract and remaining runtime work.

### Optional workspace grid tiling

All four workspaces start floating. **Super+Shift+T** toggles the current
workspace's grid; **Super+Shift+W** requests the explicitly configured
shell's workspace overview. Clients receive real configure sizes, tiles
use the reserved work area, and turning tiling off restores remembered
floating/manual placement. See [tiling policy and shell contract](docs/tiling.md)
for constraints, overflow behavior, private control and verification.
