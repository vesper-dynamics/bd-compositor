# bd-compositor · 0.5.0-dev

Rust build, formatting, Clippy and real-client protocol test passed. The test connects over a private stream, announces globals, configures an XDG toplevel and a 1280×44 layer panel. No live host compositor, display settings or login session were changed. Nested renderer and GPU interoperability still need live verification.

Window-management milestone: private SHM client verifies foreign-toplevel create/title/close, reserved work area maximize, fullscreen, restoring prior geometry, workspace moves/focus, minimizing and cycling back, and rejection/acceptance of popup grabs based on test seat serials. Pure resize math passes. Real pointer/keyboard and visual behavior still require nested graphical smoke tests.

Opt-in shortcut parser tests pass, and the nested cursor and explicit launch code compile. No processes launched in tests; actual nested graphics/shortcut behavior remains unverified.
