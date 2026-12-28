# bd-compositor · 0.5.0-dev

Rust build, formatting, Clippy and real-client protocol test passed. The test connects over a private stream, announces globals, configures an XDG toplevel and a 1280×44 layer panel. No live host compositor, display settings or login session were changed. Nested renderer and GPU interoperability still need live verification.

Window-management milestone: private SHM client verifies foreign-toplevel create/title/close, reserved work area maximize, fullscreen, restoring prior geometry, workspace moves/focus, minimizing and cycling back, and rejection/acceptance of popup grabs based on test seat serials. Pure resize math passes. Real pointer/keyboard and visual behavior still require nested graphical smoke tests.

Opt-in shortcut parser tests pass, and the nested cursor and explicit launch code compile. No processes launched in tests; actual nested graphics/shortcut behavior remains unverified.

Virtual KWin integration smoke passed: temporary HOME, XDG runtime/cache/config/data, separate DBus session, software rendering; real GPUI panel with 44 px work-area reservation and mapped window, denied invalid token, activate/minimize/restore and workspace switches. Fixed a first-frame stall by pacing submission on Winit Redraw events. No actual Plasma process or system configuration was touched. Real physical-device and manual input/menus remain untested.

Native milestone: default and drm-feature checks passed (4 and 8 tests respectively), compiled native binary rejects a graphical-session invocation before opening the seat. Virtual KWin nested panel/window and private notifications/tray smoke passed after scene extraction. The new backend is restricted to a foreground active text VT, one monitor at preferred size/highest advertised refresh, scale 1. Native rendering, physical input, VT loss/reacquisition and exit have not been tested on hardware. Do not install a greeter entry before that validation.

Clipboard/DnD milestone: both default and DRM-feature checks pass. Two actual Wayland clients on private socket pairs transferred synthetic clipboard and primary-selection payloads, rejected a nonfocused clipboard writer and cross-client drag-serial spoof, negotiated a real copy drop and finished its data transfer. A second accepted drag was cancelled without emitting a drop. Drag icon and cursor frame callbacks share the renderer; physical cross-toolkit menus, drag icons and file drag behavior are still to be checked. No host clipboard is accessed.

Screenshot milestone: explicit opt-in wlr-screencopy v1 via --screencopy on, absent by default. Synthetic virtual KWin real-client capture passed exact cropped colors/orientation and full-frame cursor difference. Native builds/checks pass but actual hardware screenshot is not verified.

Media keys: opt-in --media-keys on requires a cooperating shell, routes new hardware media presses through authenticated poll_media, and rejects unauthorized or repeated consumption in tests. No player or D-Bus dependency in compositor. Native physical keys remain unverified.
