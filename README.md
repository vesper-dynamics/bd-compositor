# bd-compositor

A small Rust Wayland compositor for Baby Dragon, using Smithay. The first backend runs nested in a normal host window, so development does not replace the existing desktop or login session.

## Run

```sh
cargo run --locked -- --nested
```

The compositor prints its private Wayland socket name. From another terminal, run a Wayland client with `WAYLAND_DISPLAY` set to that name for that command only. For example, run bd-desktop's panel in the nested display. No clients are started automatically.

`./scripts/check` formats/checks the source, runs Clippy and tests the actual Wayland protocol over a private connection. A graphical host and compatible EGL drivers are needed for nested rendering.

## What exists

- Nested Smithay/winit output, software shared-memory buffers, and validated DMA-BUF imports when the renderer exposes formats.
- XDG toplevels and popups, WLR layer shell, output and seat globals, clipboard/data-device protocol.
- Keyboard and pointer routing, explicit click focus, validated move/resize requests, maximize/restore, fullscreen, snap, minimize/restore and four virtual workspaces.
- XDG popup position constraints and Smithay popup grabs authorized by a fresh matching seat event.
- Read-only ext-foreign-toplevel-list-v1: mapped window titles and application IDs for clients on the private nested display. The standard protocol is read-only; an explicitly spawned cooperating shell can additionally use the opt-in private control channel.
- A private real-client test verifies SHM mapping, foreign-toplevel updates, panel geometry, maximize/fullscreen/restore, minimize, workspace moves, and valid/invalid popup serials.

### Nested shortcuts

- Super+Q: request clean close of focused application.
- Super+F: toggle fullscreen; panel and other surfaces are hidden while focused fullscreen is shown.
- Super+Left/Right: snap; Super+Up: maximize; Super+Down: minimize.
- Alt+Tab: cycle current workspace's windows, including minimized windows.
- Super+1–4: switch workspace; Super+Shift+1–4: move focused window.

These keys belong only to the nested seat; the host compositor may intercept them. Optional program configuration enables Super+Space (launcher toggle with a clean close request to a direct child) and Super+Enter (terminal):

```sh
cargo run --locked -- --nested \
  --launcher-program /absolute/path/to/bd-desktop --launcher-arg --launcher \
  --terminal-program foot
```

Programs are literal argv, started only on the deliberate shortcut. The child receives the nested Wayland display and no X11 DISPLAY; application behavior outside the compositor is still its own. No launch shortcuts are enabled by default. Named cursors use the host window's cursor theme; client cursor images are rendered with their hotspots inside the nested scene. No host cursor setting is changed.

This is a compositor foundation, not an installable desktop session yet. Physical rendering, client resize behavior, real menu/grab interaction and client interoperability need manual nested smoke tests. Real keyboard/pointer/menu and shortcut/cursor tests, multi-output, session locking, DRM/KMS, and hardware input remain work. The compositor owns surfaces and input, never activity history or model context: bd-collaboration and bd-context provide that state for bd-desktop.

MIT; Smithay attribution is in docs/SMITHAY-LICENSE.txt.

## Cooperating shell with live task controls

Build bd-desktop in its sibling checkout, then explicitly start it with the nested compositor:

```sh
cargo run --locked -- --nested \
  --shell-program ../bd-desktop/target/debug/bd-desktop \
  --shell-arg --panel --shell-arg --live-tasks --shell-arg --reserve
```

The compositor starts just the requested shell on its private Wayland socket and provides a separate mode-0600, randomized local control socket with a per-session bearer. The shell can ask for snapshots or explicitly activate, minimize and switch workspaces. This is cooperative same-user isolation, not a sandbox against hostile processes running as the same OS user. The ordinary Wayland client socket has only the read-only list. No control socket exists in default --nested mode.

The integration map's optional `../baby-dragon/scripts/nested-smoke` uses a separate virtual KWin instance, temporary home/runtime/DBus and software rendering. It verified mapped GPUI window/panel, 44 px reservation and authorized control. It does not use your running Plasma session or test physical GPU, real pointer/keyboard/menu behavior, or DRM.

For the complete nested development session use
`../baby-dragon/scripts/nested-desktop vesper bottom`. The integration launcher
starts its own temporary private D-Bus daemon and the cooperating shell, and
allows explicit top/bottom placement. No service claims a host-session name
or installs a real hardware session. Ordinary shortcut clients receive the
nested bus address but not the private-service marker or shell credential.

Nested frame callbacks are paced independently of outer Winit redraw events,
so an idle outer frame does not leave mapped clients waiting forever for a
drawing opportunity. `../baby-dragon/scripts/theme-sync-smoke` tests two actual
private Wayland clients automatically repainting after a shared palette choice.
