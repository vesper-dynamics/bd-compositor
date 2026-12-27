# Daily-driver roadmap

Keep small focused modules, forbid local unsafe code where possible, and run scripts/check after each milestone. Nested development must never change the host Plasma session.

## 1. Nested window management

- [x] Nested window operation implementation: edge/corner resize, minimize/restore, fullscreen, close, half-screen snap and maximize/restore. Private protocol/geometry tests pass; live pointer and shortcut smoke tests pending.
- [x] Validated XDG popup and pointer/keyboard grabs (private protocol test).
- [ ] Real GPUI/Qt/GTK nested menus and tooltips smoke tests.
- [x] Read-only ext-foreign-toplevel-list and four virtual workspaces, switch/move, Alt+Tab. Private state tests pass.
- [ ] Shell control/workspace protocol and taskbar integration.
- [x] Nested close/fullscreen/snap/maximize/minimize/workspace shortcuts implemented.
- [x] Opt-in Super+Space launcher and Super+Enter terminal with literal configured argv; named host-theme cursor and client surface rendering.
- [ ] Live nested shortcut and cursor behavior verification; direct hardware xcursor theme backend.

## 2. Desktop shell

- [ ] Live taskbar and workspace bar with explicit focus/minimize and workspace pills.
- [ ] XDG icon resolution, configured terminal for Terminal=true, keyboard-first launcher (Up/Down/Enter/Escape, optional single-Enter launch).
- [ ] D-Bus notification daemon, layer-shell toasts, dismissal/actions/history. Scope the bus to the Baby Dragon session.
- [ ] Isolated clock/date/calendar, audio (PipeWire/WirePlumber), network (NetworkManager), power/session (logind/UPower), tray (SNI) adapters. Effects require deliberate user action.
- [ ] Real compositor focus and cooperating app semantic events feed bd-collaboration and bd-context; no duplicate history or ambient capture.

## 3. Separate hardware session

- [ ] Explicit DRM/KMS + libinput backend with udev and logind/seatd. Validate ultrawide high refresh, HiDPI and multiple outputs.
- [ ] On-demand XWayland, ext-session-lock-v1, independently tested recovery and session script.
- [ ] Optional SDDM session entry alongside KDE, only installed when explicitly requested. No automatic changes to default session, display manager, host configuration or boot.
