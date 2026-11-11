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

local function default_token_file()
  local dir = os.getenv('SWITCHBOARD_RUNTIME_DIR')
  if not dir or dir == '' then
    local xdg = os.getenv('XDG_RUNTIME_DIR')
    dir = (xdg and xdg ~= '') and (xdg .. '/switchboard') or ((os.getenv('HOME') or '') .. '/Library/Caches/switchboard')
  end
  return dir .. '/focus-token'
end

-- Raise the window of a local pane when the value carries the daemon's secret, which
-- only a process that can read the 0600 token file knows. `window:focus()` needs
-- WezTerm 20230712 or later, so a failure is logged and ignored.
function M.raise(window, pane, value, token_file)
  local file = io.open(token_file, 'r')
  if not file then
    return false
  end
  local token = file:read('*l')
  file:close()
  value = tostring(value or '')
  if not token or token == '' or value:sub(1, #token + 1) ~= token .. ':' then
    return false
  end
  local ok, domain = pcall(function() return pane:get_domain_name() end)
  if not ok or domain ~= 'local' then
    return false
  end
  local focused = pcall(function() window:focus() end)
  if not focused then
    wezterm.log_error('switchboard window:focus failed')
  end
  return focused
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

  local function report(window, pane)
    if not window or not pane then
      return
    end
    local window_id = tostring(window:window_id())
    local pane_id = tostring(pane:pane_id())
    local focused = window:is_focused() and 'true' or 'false'
    local signature = pane_id .. ':' .. focused
    if last[window_id] == signature then
      return
    end
    local called, success = pcall(wezterm.run_child_process, {
      bin, 'pane-state', tostring(GUI_PID), window_id, pane_id, focused,
    })
    if not called or not success then
      wezterm.log_error('switchboard pane-state failed')
      return
    end
    last[window_id] = signature
  end

  wezterm.on('window-focus-changed', function(window, pane)
    if window then
      last[tostring(window:window_id())] = nil
    end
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
