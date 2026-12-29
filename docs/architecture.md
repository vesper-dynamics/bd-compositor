# Boundaries

- `server.rs`: protocol state, socket-independent display setup, space, output, seat, and pending imports.
- `protocol.rs`: protocol dispatch, lifecycle, configure, and client requests.
- `input.rs`: hit testing and input routing; focus follows deliberate interaction.
- `nested.rs`: host window, GLES renderer, socket, event loop and frame callbacks.
- `window_state.rs`: placement, geometry restoration, minimized windows and deliberate focus.
- `workspaces.rs`: preserve and move live windows independently of visibility.
- `popup.rs`: root-scoped one-use seat serial authority, position constraints and Smithay grabs.
- `toplevels.rs`: foreign handle lifecycle tied to real buffer mapping, not visibility alone.
- `src/tests/protocol.rs`: headless real-client negotiation and state-machine verification.

Future sessions require a separate explicit backend and output/session policy. Keep them out of the nested startup path. A desktop shell may present compact functional views derived from authorized application events; no screenshots or global keystroke logging are necessary. Context history, switching and merging belong to bd-collaboration, and relevance/compaction belongs to bd-context.

`launch.rs`: explicit program configuration, in-session shortcut requests and child reaping. No default command, shell invocation or global environment change. Nested rendering uses host named cursors or a client cursor buffer with its hotspot.

`control.rs`: bounded nonblocking private socket for the explicitly configured shell, versioned typed snapshot/activate/minimize/workspace requests with per-session bearer, no control on the ordinary Wayland connection. Named parent redraw events pace rendering so occluded or throttled host frames cannot starve protocol dispatch; host CloseRequested exits the nested loop.

The version-1 authenticated snapshot includes the logical `work_area` rectangle,
`mapped_panels` count and bounded `panel_rects` for actual mapped
`org.babydragon.panel` layers. These are presentation hints, not privileged
client identity or authentication. Session readiness no longer assumes a
fixed reservation; non-reserving docks can map without reducing the work area.
