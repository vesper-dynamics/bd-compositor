# Native gaming input and deliberate activation checkpoint

Native libinput now has Smithay-backed pointer constraints and relative motion
with original accelerated/raw deltas and microsecond timestamp; no fake raw
events or host grabs in the nested absolute-only Winit backend. Actual private
socket tests verify locked absolute suppression, committed hint release,
confinement, persistent and one-shot workspace lifetime. Both backends offer
bounded single-use xdg activation validated against focused-source seat and
recent forwarded serial authority, current workspace and optional app ID.
An unmapped registered target is revalidated on first map; expired, duplicated,
replayed and cross-workspace grants are refused. Lock/VT pause revoke grants
and constraints, no production lock activation introduced. Opt-in media queue
also relays volume_up/down/mute only; it never mutates host audio. Physical
hardware/accelerated gaming and XWayland confinement remain unverified.

# Task-list lifecycle regression

The compositor now explicitly takes and closes each foreign-toplevel handle
before terminal removal, shared by XDG role destruction, dead-client refresh
and XWayland unmap/destruction. Dropping the compositor's reference is
insufficient because every independent observer holds its own strong handle.
Removal clears scene membership, remembered workspace focus, matching drag
and stale input authority, without stealing focus from a live unrelated
panel or lock surface. Null-buffer unmap still closes the handle explicitly
and permits a future remap.

Both real socketpair regressions (mapped XDG destruction and minimized
abrupt disconnect with no null attach) failed before this fix and pass after:
one Closed event to an independent observer, no reannouncement to a later
observer, empty scene and workspace references. Private XWayland smoke also
observed an actual X11 fixture map, focus, minimize/restore, close and exactly
one independent foreign Closed notification. No host display touched.

# Shortcut configuration development checkpoint

Version-1 nine-action map, exact Super/Alt chords and headless describe/validate
JSON. Configuration is explicitly selected at startup only, bounded regular
file, no duplicate commands/keys and no reserved workspace, native recovery
or media chords in grammar. Existing enabled launcher/terminal gates and
lock, popup, data-drag and hardware policies are unchanged. Default 24 and DRM 29 tests passed (one optional lock probe ignored in each),
including the actual headless CLI and invalid nested/native startup refusal.
Optional `scripts/shortcuts-smoke` mapped an isolated virtual KWin nested
session from a custom Alt+X configuration, no clients started. Default and
DRM/XWayland development binaries were built and staged separately.
No host display, input device or configuration changes were made. Physical key input and
native hardware session testing remain outstanding.

# bd-compositor · 0.5.0-dev

Rust build, formatting, Clippy and real-client protocol test passed. The test connects over a private stream, announces globals, configures an XDG toplevel and a 1280×44 layer panel. No live host compositor, display settings or login session were changed. Nested renderer and GPU interoperability still need live verification.

Window-management milestone: private SHM client verifies foreign-toplevel create/title/close, reserved work area maximize, fullscreen, restoring prior geometry, workspace moves/focus, minimizing and cycling back, and rejection/acceptance of popup grabs based on test seat serials. Pure resize math passes. Real pointer/keyboard and visual behavior still require nested graphical smoke tests.

Opt-in shortcut parser tests pass, and the nested cursor and explicit launch code compile. No processes launched in tests; actual nested graphics/shortcut behavior remains unverified.

Virtual KWin integration smoke passed: temporary HOME, XDG runtime/cache/config/data, separate DBus session, software rendering; real GPUI panel with 44 px work-area reservation and mapped window, denied invalid token, activate/minimize/restore and workspace switches. Fixed a first-frame stall by pacing submission on Winit Redraw events. No actual Plasma process or system configuration was touched. Real physical-device and manual input/menus remain untested.

Native milestone: default and drm-feature checks passed (4 and 8 tests respectively), compiled native binary rejects a graphical-session invocation before opening the seat. Virtual KWin nested panel/window and private notifications/tray smoke passed after scene extraction. The new backend is restricted to a foreground active text VT, one monitor at preferred size/highest advertised refresh, scale 1. Native rendering, physical input, VT loss/reacquisition and exit have not been tested on hardware. Do not install a greeter entry before that validation.

Clipboard/DnD milestone: both default and DRM-feature checks pass. Two actual Wayland clients on private socket pairs transferred synthetic clipboard and primary-selection payloads, rejected a nonfocused clipboard writer and cross-client drag-serial spoof, negotiated a real copy drop and finished its data transfer. A second accepted drag was cancelled without emitting a drop. Drag icon and cursor frame callbacks share the renderer; physical cross-toolkit menus, drag icons and file drag behavior are still to be checked. No host clipboard is accessed.

Screenshot milestone: explicit opt-in wlr-screencopy v1 via --screencopy on, absent by default. Synthetic virtual KWin real-client capture passed exact cropped colors/orientation and full-frame cursor difference. Native builds/checks pass but actual hardware screenshot is not verified.

Media keys: opt-in --media-keys on requires a cooperating shell, routes new hardware media presses through authenticated poll_media, and rejects unauthorized or repeated consumption in tests. No player or D-Bus dependency in compositor. Native physical keys remain unverified.

Mode/XWayland milestone: explicit --mode WIDTHxHEIGHT@HZ and --vrr on build and pass native policy tests. XWayland is explicit --xwayland on; compiled into the compositor, separate high-number local display, actual X11 focus and window management. The final real X11 smoke runs in separate mount/network namespaces, private /tmp, virtual KWin and software rendering, verifies X11 mapping, actual keyboard focus, minimize/restore, workspace switch, and socket/lock cleanup on graceful exit. Physical native rendering, VRR, accelerated XWayland and games remain untested. Mixed X11/Wayland selection bridge is not implemented. Earlier development smoke exposed Smithay's stale-PID lock reclaim on shared host X paths; allocation now randomly chooses :64..:127 and rejects any pre-existing lock/socket or visible abstract socket, including allegedly stale paths. Shared namespaces are not a supported isolated testing environment; the final smoke requires private mount/network namespaces.

Session-lock foundation (private protocol tests only): dedicated authorized
client, single-output configure/ack, mapped lock-surface renderer path over
opaque black, input/focus/control/drag guards, authorized unlock and abandoned
lock fail-closed state. The protocol is **not advertised by either runtime
backend**. In its private test configuration, clipboard/primary-selection and
foreign-toplevel discovery are absent from startup to prevent stale offer or
metadata leakage; normal desktop globals and behavior are unchanged.
Eight private real-client tests cover the presentation gate (simulated by
the harness), invalid/duplicate/premature unlock, disconnect, configuration
serial and pre-ack/null-buffer errors, and held-input release before exposing
normal applications. The optional `scripts/lock-protocol-smoke` runs the actual
bd-lock client over an inherited socketpair with synthetic SHM and simulated
presentation, confirming authorized unlock and crash abandonment.

A private virtual KWin experiment found the Winit host's second EGL swap could
block waiting on frame completion before committing the blank frame. A swap or
wl_surface.frame callback is not proof of presentation, so the experimental
runtime registration and foreign-display feedback implementation were removed
rather than weaken acknowledgement semantics. No host screen, system
configuration, authentication or real credentials were touched. Production
activation requires proven presentation for every output, native seat/VT loss
handling, revocable selection offers, explicit trusted locker authorization,
GPUI lock surfaces, reviewed authentication and recovery. Do not ship or
configure this probe as a real lock screen.

Idle and viewport foundation: ext-idle-notify v1/v2 and zwp-idle-inhibit v1
are registered on both runtime backends. Monotonic notification clocks are
reset by actual seat backend keyboard/button/nonzero motion/scroll input only,
not client messages, focus events, or simulated VT releases. Input-only v2
notifications ignore inhibitors. Visible mapped surfaces inhibit ordinary idle
notifications only while relevant to the logical scene; duplicate objects,
unmapped/minimized/occluded surfaces, active-output loss and disconnect are
covered by private protocol tests. Requests are bounded to 32 notifications
and 32 inhibitors per client, 256 of each globally. No idle path powers off,
locks, dims or suspends the host. Viewporter and fractional-scale v1 now report
the actual 1× scale; a real private client supplied a 240×160 SHM buffer with
a 120×80 logical viewport/geometry. Output resize preserved preferred scale
120/120. Default/DRM checks passed 37/42 unit/protocol tests plus the startup
CLI test; external lock probe remains explicitly ignored by the normal suite.
No physical output, host display or credential access.

Nested fractional scale + layer layout milestone: opt-in `--scale DECIMAL`
accepts 1–3 inclusive in protocol units of 1/120, default remains 1×. The
output advertises its actual preferred fractional scale and supports viewport
destination geometry. Mode/framebuffer remains physical, logical output size
matches xdg-output and layer arrangement (nearest-pixel rounding), and the
input backend converts physical motion into logical seat coordinates. Renderer
damage and screenshot buffers are physical; region requests are logical and
clipped/rounded at shared pixel boundaries including partial outer pixels.
The prior layer renderer positioned layers by bbox rather than the arranged
LayerMap geometry; rendering and inhibitor visibility now share stable
front-to-back roots with actual geometry. Fullscreen suppresses background,
bottom and top layers while Overlay stays above the fullscreen client;
pointer hit-testing follows that policy.

Private virtual KWin at 1.25× verified actual preferred scale 150, scaled
viewport and screenshot crop 100×75 physical for 80×60 logical, exact
red/blue orientation, full capture matching physical wl_output mode, cursor
overlay, actual arranged overlay/top layer positions before fullscreen and
overlay-only above fullscreen. Actual GPUI panel reserved 44 logical pixels
on 640-logical-height output. Independently, bd-desktop's appearance smoke
verified real bottom-center OSD and live wallpaper. The default 1× capture
smoke also passed. Default/DRM checks pass 41/46 unit/protocol tests plus two
CLI tests, one explicit lock probe ignored. Both native scale and scaled
XWayland are refused before backend access. No mixed-DPI, runtime scale
change, physical DRM scaling, or asynchronous tearing mode is claimed.

## Native feature verification

`./scripts/check --native` checks the combined DRM and XWayland feature set
without opening physical hardware. The combined build and tests passed;
private XWayland and fractional-scale protocol tests also passed. Real VT,
physical output, suspend/resume and session security are separate gates.

## 2026-12-30 · Shell transient dismissal
An actual pointer press outside the named cooperating shell's mapped popovers and anchor layers closes those exact transient layers through the existing layer-shell closed event. The original click still reaches its target; unrelated layers, session lock and active grabs are excluded. No new socket action, permission or protocol dependency. Strict lint, all 49 unit and four CLI tests (one existing lock probe ignored), and the private Split smoke passed.

## Native first-use keyboard focus
Deliberate compositor-shortcut and cooperating shell launches issue one
five-second focus grant for the actual child PID on the current workspace.
Only the first matching native Wayland toplevel can consume it; a later
keyboard/button press, workspace switch, lock or explicit activation cancels
it. Ordinary background clients have no grant. This is separate from the
standard XDG activation authorization path. Strict native checks passed;
private Split smoke opened actual Ember through Super+Enter while Settings
was active and a synthetic PTY read the typed text without a pointer click.

## Guarded managed login and graceful session exit
The separate experimental Wayland session entry can only acquire native
DRM in the actual active local seat0 logind Wayland session, verified via
loginctl self, user, session type, VT and foreground seat. Existing active
desktop or SSH environment remains refused. A native-only private Logout
request tells mapped normal windows to close; the compositor waits until
they have closed and permits cancellation. No host login or power was
exercised. The installed KDE authentication agent, if available, is
explicitly scoped to the new native session as a transitional provider.
Secure locker activation remains disabled until presentation/selection
revocation and real authentication are validated.

## Local working-day iteration — do not publish/package until requested

- `snap.rs` owns pure half/quarter/top-maximize geometry; pointer movement
  previews and commits only on actual release, respects usable work area,
  and restores prior floating size on drag-out. Real private GPUI Settings
  top-right quarter/restore passed.
- `shell_restart.rs` is the replaceable shell child supervisor, preserves
  ordinary clients and private control identity, bounds crash loops.
  `native/dev_reload_marker.rs` opts in only for the local dev overlay.
  The private Split test killed the shell and saw the same ordinary app
  survive with the new shell layers. Native manual reload remains for
  the user to exercise. GPU/KMS renderer reset recovery is not implemented.
- `selection/gate.rs` proxies data FDs with revocable generation identity;
  real two-client clipboard/primary tests prove old offers yield EOF after
  revoke, and fresh copy works. `native/locker.rs` starts trusted swaylock
  on a private Wayland socket, with the real native blank-frame page-flip
  acknowledgment. Lock is explicit opt-in, installed swaylock required;
  no user credential handling in Baby Dragon. The official signed
  swaylock 1.8.6 binary passed isolated pam_unix wrong/correct password
  authentication, simulated presentation in the protocol fixture.
  Physical native lock scanout/auth/VT-loss still require local testing;
  do not claim unattended session readiness yet.

## 2026-12-31 · Fullscreen and edge access

Fullscreen geometry is the complete logical output, never the reserved work
area. Shared scene and hit policy hides normal shell panel layers until actual
pointer motion reaches their edge, retains the reveal over inset islands,
and keeps a deliberate shell popover and its anchor visible until dismissal.
The overlay does not reflow the fullscreen client or change reserved geometry;
unrelated top layers remain hidden. XDG fullscreen identifies the client's
bound output. X11 requests before Wayland association retain their state;
transient/override-redirect controllers can remain above the owning fullscreen
X11 window, also when a related transient receives focus.

Strict combined native checks passed (58 unit/protocol tests + four CLI,
two opt-in lock probes ignored). Real private fractional screencopy verified
existing generic layer suppression and Overlay visibility. Optional
`scripts/vlc-fullscreen-smoke` ran installed VLC 3.0.24 using the normal
mixed Qt/XWayland environment, synthetic software-decoded clip and real Split
shell under virtual KWin. F11 entered and exited full output, video pixels
were colourful and advancing, windowed transport controls were present, top
and bottom edges revealed the panels over paused video, the actual calendar
opened and retained fullscreen, outside click closed it and hid the anchor,
and prior floating geometry was restored. X11 compositor-managed titlebar
and window action buttons remain a separate decoration gap. Physical native
GPU/video acceleration and VLC's own fullscreen controls remain unverified.

## 2026-12-31 · Legacy X11 window controls

Ordinary X11 clients requesting WM decorations now receive a small
compositor-owned title strip with close, maximize/restore, minimize and
a dependable drag region. Motif opt-out, override-redirect, fullscreen,
and menu/tooltip-like windows receive no duplicate strip. The title
strip is deliberately minimal: no font dependency or title text yet.
Space and X11 retain client geometry; snap, grid, maximize and control
snapshots use the outer rectangle (including 30 logical pixels for the
strip). Decoration pointer presses/releases are intercepted independently
of client pointer grabs and the existing drag/snap mechanics are reused.
This is not a complete X11 decoration protocol implementation: Smithay
does not publicly expose EWMH frame extents, and its Motif cache does not
reset on property deletion; explicit changed Motif hints are supported.

Strict native checks passed (59 unit/protocol, four CLI; two opt-in
lock probes ignored). The private actual VLC regression exercised
windowed video, F11 full output and edge overlays, then used actual
pointer events on the visible strip to maximize/restore, drag to snap
and restore floating size, minimize/activate, and close VLC. A second
ordinary X11 xmessage confirmed client/outer height, explicit Motif
opt-out/opt-in, and actual close. Existing private xwayland-smoke
passed client-size grid tiling/restore, keyboard focus, minimize/restore,
workspace switching, foreign-toplevel closure and lock/socket cleanup.
Physical native hardware remains untested. No runtime overlay, package
or published source was modified by this checkpoint.

## 2026-12-31 · Unified managed launcher shortcut

Super+Space routes a one-shot toggle to the configured cooperating shell
instead of creating an external launcher process. Shell-less explicit
standalone launch configuration remains supported. The private authenticated
poll consumes toggle parity exactly once; lock, shell reset, and backend
focus/VT loss clear queued requests. The managed shell owns the same palette
for both shortcut and dock activation, even with old standalone launcher
flags still present. Strict native tests (59 unit/protocol + four CLI)
passed, as did bd-desktop's actual isolated launcher-smoke.

## 2026-12-31 · Reachable floating X11 frames and standard close

Alt+F4 is now a fixed exact-Alt clean-close alias on ordinary focused
windows, separate from the configurable close chord and subject to existing
lock/grab rules. X11 floating client geometry respects work area and frame
height when mapped, configured, restored, dragged or resized. Changes to
shell reservation/output geometry reflow only actual floating outliers.
Hard client minimum size wins over fit; an oversized minimum keeps the
top edge and right-side frame actions inside the output.

The actual VLC smoke now tests real virtual-seat Alt+F4 in windowed and
fullscreen playback and the dock right-click task menu's per-window ×
action while fullscreen; in all three cases VLC exits. Both default H264
and optional `scripts/vlc-fullscreen-smoke --hevc10` passed, including
windowed/restore frame geometry, titlebar drag/snap and window controls.
HEVC10 uses a generated 1920×1040 Main10 yuv420p10le test clip and software
decoding (`--avcodec-hw=none`), not the user's film or physical GPU.
Strict native tests (61 unit/protocol and four CLI; two opt-in lock tests
ignored) and existing private XWayland grid/workspace smoke passed.
Hardware decoding and physical native frame timing remain unverified.

## 2026-12-31 · Ephemeral non-reserving Split edges

Split has explicit anchor namespaces `org.babydragon.split-dock` and
`org.babydragon.split-information`. Their non-reserving variants dodge
ordinary visible windows only when committed geometry intersects a real
capsule's committed input region, so transparent gaps are not bars.
X11 legacy frames are included in the window rectangle; override-redirect,
menu and tooltip-like X11 surfaces do not trigger dodge. The two edges
are independent and the actual screen edge reveals the corresponding
anchor above the window. Related open shell popovers retain their anchor
until normal dismissal; unrelated explicit Overlay surfaces remain visible.
Rendering, hit testing and exclusive keyboard focus use the same policy.
Stationary-pointer presses refresh stale focus without creating an
artificial edge reveal. Explicitly reserved Split and legacy panels retain
their prior ordinary placement behavior, as does true fullscreen for
both presentations.

`scripts/split-dodge-smoke` is an isolated actual Split shell, ordinary
X11 fixture, virtual seat and screenshots: committed work area 1280×800,
floating center/transparent top gap visible, covered top hidden without
hiding bottom, hidden hits delivered to app, actual calendar reveal and
dismissal, maximize across full output, top/bottom edge overlay reveals
without reflow, and independent top-right/bottom-right quarter and
left-half snapping. Existing explicit-reserve VLC fullscreen regression
also passed with the renamed Split namespaces. Strict native checks
passed (64 unit/protocol, four CLI; two opt-in lock tests ignored).
No physical desktop, devices, packages or installed binaries were changed.

## 2026-12-31 · Grouped preview pointer reconciliation

The private authenticated shell snapshot exposes one additional boolean,
`pointer_on_task_menu`, computed from the currently mapped task-menu
layer bounds and logical pointer location. It supports cross-layer hover
leave reconciliation without recording input or capturing the screen.
Desktop grouped preview tests exercise the real value during maximized
nonreserving Split dock reveal, preview transit, leave/hide and re-entry.
Native strict suite passed (64 unit/protocol, four CLI; two opt-in ignored).

## 2026-12-31 · Pulling a window out of a popover

A window opened by the client that owns an open shell popover appears in the
popover's place, and may be moved by the press still held on that popover
(`own_popover`, `valid_drag`). Tested by bd-desktop's `daily-driver-smoke --split`.
