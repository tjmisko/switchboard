# Key bindings

`switchboard next`, `switchboard prev` and `switchboard attention` are ordinary
commands. On Linux your compositor binds them to keys. On macOS Switchboard
registers the keys itself.

`switchboard mode attention` makes `next` and `prev` visit only the sessions that
need you; `switchboard mode all` goes back.

## Hyprland

With the Lua configuration, as in `examples/hyprland.lua`:

```lua
hl.bind("SUPER + A", hl.dsp.exec_cmd("switchboard attention"))
hl.bind("SUPER + ALT + right", hl.dsp.exec_cmd("switchboard next"))
hl.bind("SUPER + ALT + left", hl.dsp.exec_cmd("switchboard prev"))
```

With `hyprland.conf`:

```
bind = SUPER, A, exec, switchboard attention
bind = SUPER ALT, right, exec, switchboard next
bind = SUPER ALT, left, exec, switchboard prev
```

## sway and i3

```
bindsym $mod+a exec switchboard attention
bindsym $mod+Mod1+Right exec switchboard next
bindsym $mod+Mod1+Left exec switchboard prev
```

## Other X11 window managers

Use the window manager's own key table, or a hotkey daemon such as sxhkd:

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
