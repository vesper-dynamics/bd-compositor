# Optional workspace tiling and workspace overview

The initial layout on all four workspaces remains floating. The compositor
has an independent, bounded `LayoutPolicy` slot planner and separate window
mechanics. The current optional policy is a deterministic balanced grid;
other slot policies can be added without changing the private shell action
or rendering path. No host setting is loaded, edited or persisted.

- **Super+Shift+T** toggles the current workspace between floating and grid.
- **Super+Shift+W** requests the cooperating shell's workspace overview.
  It is intercepted only with an explicitly configured shell. The shell can
  also use explicit panel/overview actions. Fixed Shift chords cannot
  conflict with the existing editable Super/Alt-only version-1 map.
- A configured shell may explicitly set tiling on any workspace or move a
  mapped window to another workspace by its stable foreign-toplevel ID.

Grid slots fill a panel's reserved work area in creation order, with precise
integer boundaries (including odd-sized work areas). The policy finds the
largest compatible balanced grid subject to advertised minimum and maximum
window dimensions, up to 128 eligible windows. If all windows cannot fit
(e.g. three 480×400 apps in 1280×756), the remaining windows retain their
manual/floating placement, are marked `tiled:false`, and may overlap
the tiles. No window is silently minimized or given illegal dimensions.
Maximum-constrained clients are centered within their slot. Fullscreen is
a separate explicit policy, removed from the grid until unfullscreen.
Manual maximize and snap preferences are remembered; while grid mode is
active, compatible non-fullscreen windows use their grid geometry instead.
Tiled windows are not manually dragged or resized. Disable tiling to
restore their saved prior geometry and manual placement. Restoration keeps
saved floating geometry across late configure/commit responses and rapid
toggles rather than capturing the old tiled buffer as the new floating size.

Window mapping, minimization, restoration, closing, workspace switching,
output resize and reserved layer geometry reflow the active grid; hidden
workspaces are recomputed when shown. Toplevels receive actual XDG
configure dimensions and tiled-edge flags. Main window surface trees are
clipped to the tile in rendering, screenshot capture, hit testing and idle
visibility, even while waiting for a client to acknowledge/commit a resize.
XDG popup menus can extend outside tiles; they are intentionally not
clipped by the main-window crop. One normal XWayland window also receives
real X11 configure requests and restores prior floating geometry; legacy
increment/aspect hints, override-redirect windows, and unusual X11
applications are not covered by a general tiling compatibility claim.
Client-specific negotiation, physical input, native multi-output behavior
and runtime layout-policy editing still require future work.

## Private shell control protocol (version 1, additive)

Use the explicitly provisioned shell's existing newline JSON socket and
token. All actions require the same version and bearer. No control global
is offered to Wayland clients. Existing snapshot consumers may ignore
new fields.

```json
{"version":1,"token":"<private bearer>","action":{"kind":"set_tiling","workspace":0,"enabled":true}}
{"version":1,"token":"<private bearer>","action":{"kind":"move_window","id":"<foreign-toplevel identifier>","workspace":1}}
{"version":1,"token":"<private bearer>","action":{"kind":"poll_shell"}}
```

Workspace indices are zero-based 0–3. Setting a workspace layout does not
switch to it; moving a window does not switch workspaces. Existing
`activate` switches to the specified window's workspace and focuses it.
Invalid or stale window IDs, unknown workspace indices, unauthorized
requests and requests while session-locked are refused. Mutations are
blocked during popup/keyboard grabs and active compositor/data drags.

Success returns the existing snapshot plus `tiling:[bool;4]`,
`output_width`/existing `output_height` (logical pixels),
`toggle_overview:bool` (one-shot parity of pending toggle events), and
`exclusive_layer_focused:bool` (whether a mapped exclusive layer currently
owns keyboard focus). Each window adds:

- `tiled`: whether the mapped or remembered workspace window is assigned
  an automatic tile; minimized and fullscreen windows are not tiled.
- `placement`: remembered manual preference
  `floating|maximized|fullscreen|left|right`.
- `geometry`: assigned tile or remembered/observed floating rectangle,
  nullable if no known positive-sized geometry. Geometry may be estimated
  for a hidden workspace until activation recomputes the layout.
- `committed_geometry`: actual mapped Space rectangle, nullable when
  hidden/unmapped. Both rectangles contain signed `x, y, width, height`
  in logical desktop pixels. The assigned tile can differ from the
  committed client size while resize negotiation is in flight.

`poll_shell` and existing `poll_media` both drain pending media keys plus the
one-shot overview toggle. Snapshot, wrong-token and other requests do not
consume these events. The overview toggle is discarded at session lock,
native VT pause, nested focus loss and shell exit; no replay across sessions.
The shell can render real workspace/window cards with the standard
foreign-toplevel list for title/app ID, joined by identifier. No private
screen capture is required for overview.

Mapped exclusive top/overlay layer-shell surfaces receive keyboard focus;
the overview uses this to allow Escape and Tab navigation without first
clicking the surface. Window/control actions preserve exclusive keyboard
ownership until that surface disappears; then restore only a live mapped
nonminimized window in the current workspace. Do not acquire exclusive
focus during lock, popup, keyboard/pointer grabs, data drag or compositor
drag. As standard layer-shell behavior, ordinary clients within this
cooperative session can request an exclusive layer; this is not a privilege
boundary or a production screen-lock implementation. A fullscreen surface
hides top panels; overlay layers remain available.

## Verification

`./scripts/tiling-smoke` starts a real isolated nested compositor, with two
independent SHM Wayland clients and only an explicitly configured test
shell receiving the private control token. It checks assigned *and
committed* dimensions, work-area fill, authorization, minimization and
restore, moving windows, per-workspace toggles, rapid toggle restoration,
and stale ID rejection. `./scripts/xwayland-smoke` separately tests a
real X11 application with actual configure and restore, focus,
minimization, workspace switching and one-shot foreign close. These tests
run in fresh private mount/net/user/PID namespaces with a private tmpfs
and virtual KWin. No physical hardware or Plasma session is touched.
