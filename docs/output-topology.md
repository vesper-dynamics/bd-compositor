# Display topology and controller inventory (development foundation)

The compositor provides a read-only Linux inventory and a separate deterministic
topology planner. Neither activates multiple monitors, changes refresh rates,
writes configuration, or accesses device nodes. The current running compositor
still scans out a single connector; native hotplug of the active output still
exits safely rather than leaving a broken session. Nested fractional scale
remains independent (one output). Do not confuse a valid plan with an applied
display configuration.

## Discover and select a connector

```sh
bd-compositor --list-outputs
# Example explicit single-output native session, only from an active text VT:
# bd-compositor --drm --output-id 'pci0000:00/0000:0a:00.0#DP-1' --mode 3440x1440@144
```

Inventory reads `/sys/class/drm` connector status and mode-name dimensions
only. It neither opens card nodes nor reads EDID, monitor serials or user
configuration. Identity combines the canonical kernel GPU device path
relative to `/sys/devices` with the connector name. The current `cardN`
node is reported separately. This survives DRM card minor renumbering,
not moving hardware to another bus/port or changes to connector numbering
(such as some MST topology changes). Missing or ambiguous identities are
skipped and counted rather than guessed. Sysfs mode names do not expose
refresh, preferred timing, CRTC capabilities or full timings; the native
backend must validate the actual advertised KMS timing and seat before scanout.

The optional `--output-id` selector resolves one connected stable ID only
after the native seat's text-VT guard; it cannot be combined with
`--device`/`--connector`. It then uses the original seat membership, connector,
mode, CRTC and KMS checks. No physical native selection was exercised in tests.

## Plan a multi-output topology, without applying it

```json
{
  "version": 1,
  "outputs": [
    {
      "id": "pci0000:00/0000:0a:00.0#DP-1",
      "resolution": {"width": 3440, "height": 1440},
      "scale_120": 150,
      "rotation": "normal",
      "x": 0,
      "y": 0
    },
    {
      "id": "pci0000:00/0000:0a:00.0#DP-2",
      "resolution": {"width": 1920, "height": 1080},
      "scale_120": 120,
      "rotation": "clockwise90",
      "x": -1080,
      "y": 0
    }
  ]
}
```

```sh
bd-compositor --validate-output-layout layout.json
bd-compositor --plan-output-layout layout.json
```

Validation is headless and only reads the supplied regular, non-symlink
JSON file (32 KiB maximum). Coordinates are signed logical desktop positions;
scale is 120–360 in 1/120 units, rotations are `normal`, `clockwise90`,
`clockwise180`, `clockwise270`. This example has a 2752×1152 logical main
output and a 1080×1920 logical portrait output to its left. Rectangles are
half-open; overlap and duplicate identities are rejected (no mirroring).
The planner preserves disconnected output placement and does not
automatically enable/move an unconfigured connector. An absent,
disconnected, unknown, or missing-resolution sink is marked unavailable.
A connected output is only considered available for the plan if its requested
resolution name occurs in sysfs, not a promise that scanout will succeed.

The public `output_topology` library exposes `Layout::plan`,
`Layout::hit`, output rotation/scale pixel mapping, and
`HotplugDelta::between` (appeared, disappeared, changed) for comparing
snapshots. A discovered card renumber is a changed mapping, not a
disconnect/reconnect. Logical gaps are not clickable outputs. Partial
fractional edge pixels are clamped into the advertised logical rectangle.
This supplies layout and event-reconciliation math for future output
management, not a runtime output manager. No Wayland output-management
protocol is advertised. Hotplug still needs actual per-connector KMS
resource allocation/release, atomic commits, per-output rendering and
frame clocks, and correct layer, window, cursor, screencopy, lock and shell
behavior before production use.

## Controller candidates

```sh
bd-compositor --list-controllers
```

Read-only `/sys/class/input/eventN/device/capabilities/{key,abs}` bitmaps
identify interfaces reporting joystick/gamepad button codes, standard
analogue stick axes, and direction-pad/hat capabilities. This lists
*candidates*, not device models, permissions, connection reliability,
mappings, or a complete list of controllers. It doesn't read names/serials,
open `/dev/input` or hidraw nodes, transmit input, configure udev ACLs, grab
devices, or change Bluetooth settings. A single physical controller can
expose multiple event interfaces. Devices implemented only through hidraw
or nonstandard interfaces may not appear. Linux game applications may open
controllers independently via SDL/evdev/hidraw when seat/kernel permissions
permit; controller support is not inherently a compositor keyboard/pointer
function. No compositor gamepad routing, mapping or focus policy exists yet.

## Verification

`./scripts/topology-smoke` runs the actual public CLI against fabricated
sysfs in fresh user/mount/network/PID namespaces with private tmpfs over
both `/sys` and `/tmp`. It covers mixed sizes/scales, rotation, signed logical
placement, overlap refusal, card renumbering, disconnect/reconnect and
gamepad/joystick candidates. Unit tests cover geometry and hotplug deltas.
No host display, GPU, input device, login session or host configuration is
used or changed.
