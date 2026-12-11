local wezterm = require 'wezterm'

local M = {}
local GUI_PID = wezterm.procinfo.pid()
local installed = false

function M.marker(window_id)
  return string.format('[sbw:%d:%d]', GUI_PID, window_id)
end

function M.format_window_title(base_title, tab)
  local title = tostring(base_title or '')
  title = title:gsub('%s*%[sbw:%d+:%d+%]%s*$', '')
  title = title:gsub('%s*%[sbp:%d+%]%s*$', '')
  if not tab or tab.window_id == nil then
    return title
  end
  local marker = M.marker(tab.window_id)
  if tab.active_pane and tab.active_pane.pane_id ~= nil then
    marker = string.format('[sbp:%d] ', tab.active_pane.pane_id) .. marker
  end
  if title == '' then
    return marker
  end
  return title .. ' ' .. marker
end

local function runtime_dir()
  local dir = os.getenv('SWITCHBOARD_RUNTIME_DIR')
  if not dir or dir == '' then
    local xdg = os.getenv('XDG_RUNTIME_DIR')
    dir = (xdg and xdg ~= '') and (xdg .. '/switchboard') or ((os.getenv('HOME') or '') .. '/Library/Caches/switchboard')
  end
  return dir
end

local function default_token_file()
  return runtime_dir() .. '/focus-token'
end

-- The panes of this GUI in the shape of `wezterm cli list --format json`, plus the
-- focused pane, so the daemon need not run `wezterm cli` to find them.
function M.panes_file()
  return runtime_dir() .. '/wezterm-panes-' .. tostring(GUI_PID) .. '.json'
end

local function encode(value)
  if wezterm.serde and wezterm.serde.json_encode then
    return wezterm.serde.json_encode(value)
  end
  return wezterm.json_encode(value)
end

local published = nil

function M.publish_panes(focused)
  local panes = {}
  for _, mux_window in ipairs(wezterm.mux.all_windows()) do
    local window_id = mux_window:window_id()
    for _, tab in ipairs(mux_window:tabs()) do
      local tab_id = tab:tab_id()
      for _, info in ipairs(tab:panes_with_info()) do
        local pane = info.pane
        local tty = pane:get_tty_name()
        if tty then
          table.insert(panes, {
            window_id = window_id,
            tab_id = tab_id,
            pane_id = pane:pane_id(),
            tty_name = tty,
            title = pane:get_title(),
            is_active = info.is_active,
            left_col = info.left,
            top_row = info.top,
          })
        end
      end
    end
  end
  local text = encode({ focused = focused, panes = panes })
  if text == published then
    return
  end
  local path = M.panes_file()
  local file = io.open(path .. '.tmp', 'w')
  if not file then
    return
  end
  file:write(text)
  file:close()
  if os.rename(path .. '.tmp', path) then
    published = text
  end
end

-- Raise the window of a pane when the value carries the daemon's secret, which
-- only a process that can read the 0600 token file knows. `window:focus()` needs
-- WezTerm 20230712 or later, so a failure is logged and ignored.
function M.raise(window, pane, value, token_file)
  local file = io.open(token_file, 'r')
  if not file then
    wezterm.log_warn('switchboard cannot read ' .. tostring(token_file) .. '; window raising is off')
    return false
  end
  local token = file:read('*l')
  file:close()
  value = tostring(value or '')
  if not token or token == '' or value:sub(1, #token + 1) ~= token .. ':' then
    return false
  end
  local focused = pcall(function() window:focus() end)
  if not focused then
    wezterm.log_error('switchboard window:focus failed')
  end
  return focused
end

local function now_ms()
  local ok, ms = pcall(function()
    return tonumber(wezterm.time.now():format('%s%3f'))
  end)
  if ok then
    return ms
  end
  return nil
end

function M.setup(opts)
  if installed then
    return
  end
  opts = opts or {}
  local bin = opts.bin or 'switchboard'
  assert(type(bin) == 'string' and bin ~= '', 'bin must be a non-empty string')
  local token_file = opts.focus_token_file or default_token_file()
  installed = true

  local last = {}
  local seen = {}
  local stamp_refused = false
  local focused_pane = nil

  local function report(window, pane)
    if not window or not pane then
      return
    end
    if window:is_focused() then
      focused_pane = pane:pane_id()
    end
    pcall(M.publish_panes, focused_pane)
    local window_id = tostring(window:window_id())
    local pane_id = tostring(pane:pane_id())
    local focused = window:is_focused() and 'true' or 'false'
    local signature = pane_id .. ':' .. focused
    local seen_before = seen[window_id]
    local now = now_ms()
    if last[window_id] == signature then
      seen[window_id] = now
      return
    end
    local argv = { bin, 'pane-state', tostring(GUI_PID), window_id, pane_id, focused }
    local stamped = seen_before ~= nil and not stamp_refused
    if stamped then
      argv[#argv + 1] = string.format('%d', seen_before)
    end
    local called, success, _, stderr = pcall(wezterm.run_child_process, argv)
    if stamped and called and not success and tostring(stderr or ''):find('usage:', 1, true) then
      -- An older daemon refuses the SEEN_MS word.
      stamp_refused = true
      called, success = pcall(wezterm.run_child_process, { table.unpack(argv, 1, #argv - 1) })
    end
    if not called or not success then
      wezterm.log_error('switchboard pane-state failed')
      return
    end
    last[window_id] = signature
    seen[window_id] = now
  end

  -- Report at once rather than at the next status tick (a second by default), so the
  -- board follows a click into or out of a WezTerm window without lag.
  wezterm.on('window-focus-changed', function(window, pane)
    if window then
      last[tostring(window:window_id())] = nil
    end
    report(window, pane)
  end)
  wezterm.on('update-status', report)

  wezterm.on('user-var-changed', function(window, pane, name, value)
    if not window or not pane then
      return
    end
    if name == 'SWITCHBOARD_FOCUS' then
      M.raise(window, pane, value, token_file)
      return
    end
    if name ~= 'SWITCHBOARD_SESSION' then
      return
    end
    value = tostring(value or '')
    if value == '' or value:find('%s') then
      return
    end
    local called, success = pcall(wezterm.run_child_process, {
      bin, 'pane-bind', value, tostring(GUI_PID), tostring(window:window_id()), tostring(pane:pane_id()),
    })
    if not called or not success then
      wezterm.log_error('switchboard pane-bind failed')
    end
  end)
end

return M
