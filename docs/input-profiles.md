# Session-local keyboard and mouse input preferences

Input remains owned by the active compositor seat. Baby Dragon does not edit
Plasma, desktop preference files, Xorg settings, kernel devices or udev rules.
The optional profile is applied at compositor startup, not automatically
loaded, and changes require a restart.

```sh
bd-compositor --describe-input-profile > input.json
bd-compositor --validate-input-profile input.json
bd-compositor --nested --input-profile input.json
# Native experimental session, ONLY from a separate active text VT:
# bd-compositor --drm --input-profile input.json
```

Example version-1 profile:

```json
{
  "version": 1,
  "keyboard": {
    "layouts": ["us", "de"],
    "variants": ["dvorak", ""],
    "options": ["grp:alt_shift_toggle"],
    "repeat_rate": 25,
    "repeat_delay_ms": 200
  }
}
```

This selects US Dvorak and German through actual XKB compilation using the
installed evdev rules and pc105 model. Alt+Shift changes XKB groups. Empty
variants use the layout's default; variants may either be omitted or have an
entry for every layout. Layout names and options use the installed
xkeyboard-config catalogue. Compiler errors and a mismatched group count
reject the profile before opening a backend; options are subject to the
installed XKB rules (unrecognized option names can be ignored by XKB). The
compiled keymap and repeat rate/delay are delivered to Wayland clients. Repeat
rate is 0–100 events/second (0 disables repeat) and delay is 100–2000 ms.
Nested host shortcuts can still intercept physical keys; configured
compositor shortcuts use actual XKB key symbols. Without a profile, existing
keyboard defaults remain unchanged.

For the experimental **native** backend only, add this top-level field:

```json
"mouse": {"acceleration": "flat", "speed": 0.0}
```

Profiles are `flat` or `adaptive` with libinput speed from -1 to +1 inclusive.
Settings apply within the session's own libinput context to supported
acceleration devices when attached (and when recreated on seat resume). If a
device cannot support the requested profile, its settings are left alone;
errors are logged when libinput refuses a supported change. This is a shared
policy for supported native pointers, not per-device settings. No direct
physical input test was performed. Nested motion is already processed by the
outer compositor, so nested mode explicitly rejects a mouse policy rather
than double-applying acceleration or changing host options.

The headless CLI checks a regular, non-symlink input file limited to 8 KiB,
strict versioned JSON, bounded names, layouts and repeat parameters, and
compiles the keymap. `./scripts/input-profile-smoke` verifies a real Wayland
client receives the two actual groups and exact repeat info, and tests group
switching on that delivered keymap. The test runs in isolated virtual KWin,
private tmpfs, private environment, user/mount/network/PID namespaces and a
private D-Bus session, with no physical devices.

## Remaining display and input work

Native scanout currently operates on one connector and exits safely if the
active display disconnects or changes mode. Multi-monitor output
hotplug/reallocation, per-output layout/scaling and controller routing have
not been implemented. Nested supports one fractional-scaled output; native
scaling and multi-monitor fractional scaling are not advertised. A full
multi-output change must give each output distinct render targets, KMS
resources, layer/work-area geometry, frame clocks, captures and surface
enter/leave/scale events; pointer hit testing, focus, workspaces, fullscreen,
lock coverage and shell panel placement then need multi-output semantics.
Controller devices need an explicit mapping/selection design and private
synthetic fixtures before testing on hardware.
