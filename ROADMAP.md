# Daily-driver roadmap

Keep small focused modules, forbid local unsafe code where possible, and run scripts/check after each milestone. Nested development must never change the host Plasma session.

## 1. Nested window management

- [x] Nested window operation implementation: edge/corner resize, minimize/restore, fullscreen, close, half-screen snap and maximize/restore. Private protocol/geometry tests pass; live pointer and shortcut smoke tests pending.
- [x] Validated XDG popup and pointer/keyboard grabs (private protocol test).
- [ ] Real GPUI/Qt/GTK nested menus and tooltips smoke tests. Virtual KWin GPUI window/panel rendering passes.
- [x] Read-only ext-foreign-toplevel-list and four virtual workspaces, switch/move, Alt+Tab. Private state tests pass.
- [x] Explicit private shell control and workspace pills, task activate/minimize; integration smoke passed in separate virtual KWin with real GPUI clients.
- [x] Nested close/fullscreen/snap/maximize/minimize/workspace shortcuts implemented.
- [x] Opt-in Super+Space launcher and Super+Enter terminal with literal configured argv; named host-theme cursor and client surface rendering.
- [ ] Live nested shortcut and cursor behavior verification; direct hardware xcursor theme backend.

## 2. Desktop shell

- [x] Optional live taskbar/workspace pills with explicit focus/minimize/restore; isolated integration test.
- [x] XDG icon resolution, configured terminal for Terminal=true, keyboard-first launcher (Up/Down/Enter/Escape, optional single-Enter launch). Headless model and renderer checks; real keyboard smoke pending.
- [ ] D-Bus notification daemon, layer-shell toasts, dismissal/actions/history. Scope the bus to the Baby Dragon session.
- [ ] Isolated clock/date/calendar, audio (PipeWire/WirePlumber), network (NetworkManager), power/session (logind/UPower), tray (SNI) adapters. Effects require deliberate user action.
- [ ] Real compositor focus and cooperating app semantic events feed bd-collaboration and bd-context; no duplicate history or ambient capture.

## Wayland interoperability

- [x] Focus-scoped clipboard and primary selection, client data drag with origin authorization, drag icon composition, cancellation on focus/VT loss; private two-client transfer test.
- [x] Explicit opt-in one-shot wlr-screencopy v1 (full/region/optional cursor), private virtual KWin pixel-accurate test.
- [x] Explicit XWayland rootless X server, X11 window mapping, real X keyboard focus and task/workspace controls verified in private virtual smoke.
- [ ] Real toolkit/file-manager drag and clipboard testing, mixed X11/Wayland selection, physical capture, X11 grab/acceleration/game testing and screen locking.

## 3. Separate hardware session

- [x] Optional single-output DRM/KMS/GBM/EGL + libinput backend with udev and libseat. Build, guard and selection tests pass.
- [ ] Test physical single-output rendering, high-refresh mode, input, VT switch away/back, and clean exit; add multi-output layout, HiDPI and HiDPI.
- [x] Explicit advertised-output mode request and opt-in KMS VRR property, mode policy tests only.
- [ ] ext-session-lock-v1, independently tested recovery and session script.
- [ ] Optional SDDM session entry alongside KDE, only installed when explicitly requested. No automatic changes to default session, display manager, host configuration or boot.
