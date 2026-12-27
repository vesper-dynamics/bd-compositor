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
