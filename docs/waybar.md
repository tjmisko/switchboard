# Waybar

`examples/waybar.jsonc` and `examples/waybar.css` draw the circles with ten
`custom` modules, one per slot. Each runs
`switchboard bar --follow --format waybar --slot N`. A click focuses the session
in that slot and needs `jq`. Remove the `format` lines for chips. For a bar of
its own, put the modules in a second Waybar config with `"position": "bottom"`
and run `waybar -c` on it.

- Waybar has no vertical centring for a label, so the CSS margin sets the circle's
  height: (bar height - 24px) / 2.
- The config chooses circles or chips; `display mode` has no effect.
- At most ten sessions show.
- A tooltip's age updates only when `live.json` changes.

Circles and chips share CSS classes, order, tooltips, focus highlight, click
navigation, scroll navigation, picker, and abbreviation editor.
The first class is the tone: `working`, `idle`, `permission` or `unknown`. A status
that differs from its tone follows as a second class, such as `working waiting` or
`idle scheduled`.
Selectors include boot identity, PID, and starttime. Project abbreviations come
from `projects.json` in the config directory (`switchboard names path` prints it). Labels fit a shared width budget;
`SWITCHBOARD_BAR_WIDTH` overrides its conservative 1,400-pixel default.

Personal setup comes from the environment of the daemon:

- `SWITCHBOARD_KITTY_SOCKET`: a kitty socket path with `{pid}` for the kitty process, tried besides the socket in its `KITTY_LISTEN_ON`. Unset means only that one.

Harness coverage is that of the daemon. A session without status evidence
is unknown; the display does not manufacture idle or working state.

## Validation

```sh
cargo test --test waybar --test bar_formats
```
