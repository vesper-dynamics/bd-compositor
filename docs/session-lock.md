# Session lock trust boundary

The current production registry has **no** ext-session-lock global. A private
socketpair test can register it only before any client connects and grant
visibility to explicitly designated client state. No CLI flag enables it.

The single-output state is Open → Blanking → Locked → Draining → Open, with
Abandoned permanent until session termination. Blanking and Abandoned draw
opaque black; Locked may draw the authorized lock-surface tree only after
matching configured dimensions. The test harness explicitly calls the
presentation transition; this is not a renderer or scanout acknowledgement.
Non-owner and premature unlock requests are protocol errors and cannot open
the session. Normal window focus, input authority, control requests, and
frame callbacks are blocked while active. Unlock waits for held keys/buttons
to be released; normal focus requires fresh input.

The test configuration entirely removes clipboard/primary-selection/drag and
foreign-toplevel globals before clients bind. Smithay's existing selection
offer objects may relay stale data even after focus changes; merely clearing
focus is insufficient. Screenshot and XWayland are not enabled in protocol
tests. Production support requires resolving this and limiting metadata
without permanently disabling everyday desktop capabilities.

No production presentation callback exists. A separate private virtual KWin
experiment showed a forced blank frame swap could stall before compositor
commit due to the host frame callback. The experiment was removed rather
than falsely acknowledge presentation. Native DRM/KMS page-flip completion,
VT loss and reacquisition, output geometry changes, authenticated locker
startup, secure credential handling and recovery must be verified separately.

```sh
./scripts/check
./scripts/check --drm
./scripts/lock-protocol-smoke
```

The last command builds the sibling bd-lock test client, gives it only a
socketpair endpoint, and runs a real Wayland configure/ack/SHM protocol
exercise with a **simulated** presentation event. It reads no host credentials,
opens no host display or DRM device, and changes no system configuration.
