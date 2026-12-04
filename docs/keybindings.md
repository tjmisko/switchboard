# Key bindings

`switchboard next`, `switchboard prev` and `switchboard attention` are ordinary
commands. On Linux your compositor binds them to keys. On macOS Switchboard
registers the keys itself.

`switchboard mode attention` makes `next` and `prev` visit only the sessions that
need you; `switchboard mode all` goes back.

Each block below is a file in `examples/`, checked by
`tests/keybindings_test.py`.

## Hyprland

Hyprland 0.55 and later read `~/.config/hypr/hyprland.lua`; 0.57 dropped
`hyprland.conf`. From `examples/hyprland.lua`:

```lua
hl.bind("SUPER + A", hl.dsp.exec_cmd("switchboard attention"))
hl.bind("SUPER + ALT + right", hl.dsp.exec_cmd("switchboard next"))
hl.bind("SUPER + ALT + left", hl.dsp.exec_cmd("switchboard prev"))
```

## sway

Add to `~/.config/sway/config`, which sets `$mod`. From `examples/sway.conf`:

```
bindsym $mod+a exec switchboard attention
bindsym $mod+Mod1+Right exec switchboard next
bindsym $mod+Mod1+Left exec switchboard prev
```

## i3

Add to `~/.config/i3/config`, which sets `$mod`. From `examples/i3.conf`:

```
bindsym $mod+a exec --no-startup-id switchboard attention
bindsym $mod+Mod1+Right exec --no-startup-id switchboard next
bindsym $mod+Mod1+Left exec --no-startup-id switchboard prev
```

## Other X11 window managers

Switchboard focuses windows on any EWMH window manager. Bind the commands with
its own shortcut settings, or with a hotkey daemon such as sxhkd. From
`examples/sxhkdrc`:

```
super + a
    switchboard attention

super + alt + {Right,Left}
    switchboard {next,prev}
```

## macOS

`switchboard ui`, which the installer runs, registers these without any setup:

```
ctrl+alt+right next
ctrl+alt+left  prev
ctrl+alt+a     attention
```

To change them, write your own lines to `~/.config/switchboard/keys`. The format,
the key names and the limits are in [macos.md](macos.md#hotkeys).
