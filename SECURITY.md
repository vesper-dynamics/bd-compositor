# Security

Report Wayland client isolation, protocol handling, and input issues privately to the repository owner. Do not include private host data. Treat every client request and buffer as untrusted.

Opt-in XWayland uses a separate rootless X server with no abstract listener and a mode-0600 filesystem socket. X11 clients are not isolated from other X11 clients on that display. No host DISPLAY or XAUTHORITY is propagated. The preflight rejects existing X11 lock/socket paths and visible abstract sockets, rather than using Smithay's automatic stale-PID reclamation; an unrelated concurrent allocator can still race the underlying reservation. Never test from a namespace that hides host PIDs but shares their X11 socket directory; use the provided independent mount/network smoke.
