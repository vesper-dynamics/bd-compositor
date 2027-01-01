# bd-compositor · handoff

Updated 2026-12-31.

## True now

- Runs nested for tests and natively from a text console, on one output.
- Windows float by default, snap to halves and quarters, or tile per workspace.
  Pointer constraints, relative motion, activation, idle and fractional scale
  (nested, 1–3×) work.
- Split's dock and top islands hide only where a window covers them, and return
  at the screen edge. Fullscreen always covers the whole output.
- X11 apps run through XWayland with a small title strip and Alt+F4.
- A crashed shell restarts without closing apps. Log out asks windows to close
  first and can be cancelled.
- A window opened by the owner of an open shell popover appears in its place and
  can be moved by the press still held (`own_popover`, `valid_drag`).
- A click elsewhere takes the keyboard from the shell's popovers, which then animate
  out themselves; after half a second they are closed (`src/layer_focus.rs`).
- Answers `desktop.health` and `desktop.layout` for bd-bridge (`src/bridge.rs`),
  apart from the shell's control channel.
- Locking uses `swaylock` with `--secure-lock on`, native only.

## Broken or untested

- Native lock, suspend, VRR and GPU reset are untested on hardware.
- Switching consoles ended the session on 2026-12-31. A refused frame is now dropped
  until the switch arrives (`src/native/refusal.rs`); it remains unverified on hardware.
- One output only. Native scaling and scaled XWayland are refused.
- X11 title strips show no title. X11 and Wayland do not share a clipboard.
- Apps start near the top left, which is far away on an ultrawide screen.
- No window thumbnails, blur or HDR.

## Next

- Exercise lock, VT switching and suspend with the user present.
- Then multiple outputs: [current limits](docs/input-profiles.md).
