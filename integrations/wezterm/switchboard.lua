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

function M.setup(opts)
  if installed then
    return
  end
  opts = opts or {}
  local bin = opts.bin or 'switchboard'
  assert(type(bin) == 'string' and bin ~= '', 'bin must be a non-empty string')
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
      window:focus()
      pane:activate()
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
