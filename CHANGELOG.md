# Development

- Isolated nested Wayland compositor with XDG toplevels, layer shell, seat, output, clipboard, frame callbacks and validated DMA-BUF imports.
- Private protocol negotiation test for window and panel.

- Window placement and workspace state; validated grabs and resize geometry; foreign-toplevel list; richer private protocol tests.

- Opt-in private typed shell control; parent-redraw-paced nested rendering and proper host-window close. Separate virtual KWin integration passed.

- Added optional explicit single-output native DRM/KMS/GBM/EGL and libinput backend via udev/libseat. Shared scene and input routing, kernel mode selection, page-flip pacing, VT checks, pause/resume and exit handling. Native hardware still requires a manual test.

- Session-local normal and primary selection with focused-client offers. Verified two real independent Wayland clients transfer exact synthetic text through protocol file descriptors. Validated client drag origin and pointer grab, rendered drag icons, and cancelled negotiated drags safely on focus/VT loss. No host clipboard bridge.

- Added opt-in one-shot wlr-screencopy v1 using bounded offscreen rendering, checked ARGB8888 SHM and optional cursor. Real isolated synthetic client verified exact full and cropped capture.

- Explicit shell-only media key routing with bounded, expiring, one-shot events over the authenticated control channel; cleared on VT/focus loss.

- Explicit native advertised mode selection with whole/fractional refresh matching and opt-in KMS VRR property support. No implicit fallback on unsupported requests.
- Opt-in rootless XWayland server, shared X11/Wayland window scene and actual X11 keyboard focus, task/workspace operations, isolated display allocation and graceful cleanup. Private namespace virtual smoke passed; native hardware, mixed X11/Wayland selection and games remain unverified.
