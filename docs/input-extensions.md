# Pointer, activation and media extension policy

## Pointer constraints / relative pointer

The native libinput backend supplies real accelerated and unaccelerated
deltas with microsecond timestamps; both are forwarded through Smithay's
relative pointer protocol without reconstructing raw motion. It advertises
`zwp_pointer_constraints_v1` and `zwp_relative_pointer_manager_v1`. The
nested Winit backend has no relative device-motion events: it exposes
neither protocol, never grabs the host cursor or pretends absolute motion
is raw direction. The test harness can enable these extensions on a private
synthetic seat without any DRM/input hardware.

A constraint activates only for the actual pointer-focused surface within
the visible keyboard-focused normal window's input surface and requested
region. Unmapped, covered, background, unfocused, popup/drag and locked
desktop targets are denied. Workspace visibility, committed region and
focus change are refreshed even at rest. Persistent constraints can
reactivate; one-shot constraints cannot. Valid committed local cursor hints
are applied only to an otherwise still-visible and focused surface when
its lock is released. Invalid hints clear the prior hint; focus loss,
session lock and VT pause must not warp. Locking suppresses absolute motion
and hides the compositor cursor, while preserving genuine relative deltas.
Confinement clips proposed off-region motion to a valid point on the motion
segment; motion endpoints in the allowed input region are valid.

No physical gaming, pointer timing/latency, KMS or hardware scanout test is
claimed. XWayland confinement behavior and individual game compatibility
still require physical native validation.

## Xdg activation

Both backends advertise xdg-activation. Grant policy requires the recent
forwarded input authority from the same seat, serial, requesting client
and source root surface as the keyboard focus. The source must still be
visible. One token per forwarded input serial, 64 stored tokens maximum,
five-second lifetime. The random Smithay token is never logged; even a
rejected activation attempt consumes it. A target must be registered in the
current workspace, and any specified application ID must match the mapped
target. An initially unmapped target may hold one pending grant, revalidated
when its registered window first maps. No focus stealing via stale source,
superseded input, popup/drag, lock or workspace bypass. Session lock and
native seat pause revoke outstanding grants. App ID is only an additional
consistency check, not cryptographic application identity.

## Deliberate media volume

The existing `--media-keys on` opt-in requires an explicitly configured
shell. Raise/lower/mute keys route `volume_up`, `volume_down`, `volume_mute`
to the same bounded one-second private queue. The compositor performs no
volume changes, does not connect to audio services, and routes nothing
when the shell is unconfigured or the desktop lock gate is active.

## Tests

`./scripts/check` and `./scripts/check --drm` include real separate socketpair
client tests: lock suppresses absolute motion while forwarding exact
accelerated/raw deltas; committed release warp, confined region boundary,
persistent and oneshot lifetime across workspace changes; independent
activation source/target validates serial/seat/focus and app target, rejects
duplicate and replayed grants, workspace bypass and expired storage; pending
unmapped target activates on first map. Optional private nested startup smoke
also checks actual protocol advertisement when wayland-info is present.
