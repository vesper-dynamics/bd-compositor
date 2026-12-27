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
- Read-only ext-foreign-toplevel-list-v1: mapped window titles and application IDs for clients on the private nested display. The protocol does not supply window control.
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

This is a compositor foundation, not an installable desktop session yet. Physical rendering, client resize behavior, real menu/grab interaction and client interoperability need manual nested smoke tests. Shell control/workspace protocols, real shortcut/cursor tests, multi-output, session locking, DRM/KMS, and hardware input remain work. The compositor owns surfaces and input, never activity history or model context: bd-collaboration and bd-context provide that state for bd-desktop.

MIT; Smithay attribution is in docs/SMITHAY-LICENSE.txt.
