# Compositor shortcuts · version 1

The compositor owns the following fixed action names. These defaults
remain unchanged when no file is supplied:

| Action | Default |
| --- | --- |
| `close` | Super+Q |
| `launcher` | Super+Space |
| `terminal` | Ctrl+Alt+T |
| `fullscreen` | Super+F |
| `cycle` | Alt+Tab |
| `snap_left` | Super+Left |
| `snap_right` | Super+Right |
| `maximize` | Super+Up |
| `minimize` | Super+Down |

## Configure and validate

The Settings application can ask the local compositor binary for its feature
description directly, without starting a display:

```sh
bd-compositor --describe-shortcuts
bd-compositor --validate-shortcuts /path/to/shortcuts.json
```

The first emits JSON with `version`, `defaults` (complete version-1 configuration),
`actions`, `modifiers`, `keys`, `reserved` and `activation: "restart"`. The second
accepts an explicitly selected bounded regular file, prints the normalized
configuration JSON, and rejects invalid content with nonzero status.

Example configuration (all nine bindings are required):

```json
{
  "version": 1,
  "bindings": {
    "close": "Alt+Q",
    "launcher": "Super+Space",
    "terminal": "Ctrl+Alt+T",
    "fullscreen": "Super+F",
    "cycle": "Alt+Tab",
    "snap_left": "Super+Left",
    "snap_right": "Super+Right",
    "maximize": "Super+Up",
    "minimize": "Super+Down"
  }
}
```

At startup explicitly pass `--shortcuts PATH` to either backend. The configuration
is not watched or applied to the host; restart the Baby Dragon session to load
a new validated map. No configuration file is created, rewritten or read
automatically by the compositor. Existing unconfigured defaults remain
available by omitting the option.

Only exact canonical strings `Super+Key`, `Alt+Key` or `Ctrl+Alt+Key` are accepted, where Key
is an uppercase A–Z letter or Space, Enter, Tab, Left, Right, Up, Down. Unknown,
missing or duplicate fields, duplicate chords, unsupported versions and
plain, combined or reserved keys are rejected. No arbitrary command strings
are expressible. Files are bounded to 8 KiB, must be regular, and final links
are refused. The parser checks a complete snapshot before the backend opens.

Extra Ctrl/Shift/AltGr/level-5 or both Super and Alt do not match a configurable
chord. Caps Lock does not change the letter association. Workspace keys
Super+1..4 and Super+Shift+1..4, media hardware keys, drag cancellation and
native Ctrl+Alt+Esc / Ctrl+Alt+F1..F12 retain their separate existing policy.
Alt+F4 is a fixed conventional alias for clean close of the focused ordinary
window; it does not replace the remappable close chord.
The lock, popup and drag gates remain in effect. A cooperating shell owns the
launcher toggle, even when a legacy standalone launcher program is configured.
Without a shell the standalone launcher, and in either case the terminal,
require explicit program configuration. Editing a launcher binding never
authorizes a program to run.

## Checks

`./scripts/check` and `./scripts/check --drm` exercise the pure map and
public headless CLI, including conflicting bindings and invalid startup
refusal before display/device access. Optional `./scripts/shortcuts-smoke`
uses a fresh private mount/network namespace and virtual KWin to verify
that a valid non-default map starts only a nested session. Physical key
delivery and native hardware still need explicit real-device validation.
