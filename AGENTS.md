# Working on bd-compositor

The Wayland compositor: surfaces, input, rendering and window policy.

Follow the [shared rules](../baby-dragon/AGENTS.md). [HANDOFF.md](HANDOFF.md) says what is true now.

**Start in** [README.md](README.md), then the owning file in `src`.

**Rules here**

- Keep protocol handlers, input, rendering and state separate. Prefer Smithay's primitives to new dependencies.
- Never alter a running session, activate DRM or start applications implicitly. Only the user starts the
  native backend, from a spare text console. Checks never open real DRM or input devices.
- Graphical tests must opt into the nested backend.
- Desktop presentation, collaboration history and context belong to other repositories.

**Focused check** `./scripts/check --native`
