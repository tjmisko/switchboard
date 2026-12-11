local callbacks = {}
local ran = {}
local logs = {}
local warnings = {}
local fail_run = false
local fail_stamped = false
local clock = nil

package.preload['wezterm'] = function()
  return {
    procinfo = { pid = function() return 4321 end },
    on = function(name, callback) callbacks[name] = callback end,
    run_child_process = function(argv)
      table.insert(ran, argv)
      if fail_run then return false, '', 'failed' end
      if fail_stamped and argv[2] == 'pane-state' and #argv == 7 then
        return false, '', 'error: usage: pane-state GUI WINDOW PANE true|false'
      end
      return true, '', ''
    end,
    log_error = function(message) table.insert(logs, message) end,
    log_warn = function(message) table.insert(warnings, message) end,
    time = {
      now = function()
        if not clock then error('no wezterm.time') end
        return { format = function(_, fmt)
          assert(fmt == '%s%3f')
          return tostring(clock)
        end }
      end,
    },
  }
end

local switchboard = dofile(arg[1] or 'switchboard.lua')

local raised = {}
local focus_fails = false
local function window(id, focused)
  return {
    window_id = function() return id end,
    is_focused = function() return focused end,
    focus = function()
      if focus_fails then error('old wezterm') end
      table.insert(raised, 'window ' .. id)
    end,
  }
end
local function pane(id)
  return {
    pane_id = function() return id end,
  }
end

assert(switchboard.marker(9) == '[sbw:4321:9]')
assert(switchboard.format_window_title('project', { window_id = 9 }) == 'project [sbw:4321:9]')
assert(switchboard.format_window_title('project [sbw:1:2]', { window_id = 9 }) == 'project [sbw:4321:9]')
local tab = { window_id = 9, active_pane = { pane_id = 3 } }
assert(switchboard.format_window_title('project', tab) == 'project [sbp:3] [sbw:4321:9]')
assert(switchboard.format_window_title('project [sbp:3] [sbw:4321:9]', tab) == 'project [sbp:3] [sbw:4321:9]')
assert(switchboard.format_window_title('', tab) == '[sbp:3] [sbw:4321:9]')
assert(switchboard.format_window_title(nil, nil) == '')

local token_file = os.tmpname()
local f = io.open(token_file, 'w')
f:write('s3cret\n')
f:close()
switchboard.setup { bin = '/bin/switchboard', focus_token_file = token_file }
switchboard.setup { bin = '/other' }
assert(callbacks['update-status'] and callbacks['window-focus-changed'])

callbacks['update-status'](window(9, true), pane(3))
assert(#ran == 1)
assert(table.concat(ran[1], ' ') == '/bin/switchboard pane-state 4321 9 3 true')

callbacks['update-status'](window(9, true), pane(3))
assert(#ran == 1, 'unchanged state is not re-reported')

callbacks['update-status'](window(9, true), pane(4))
assert(#ran == 2 and ran[2][6] == 'true' and ran[2][5] == '4')

callbacks['update-status'](window(9, false), pane(4))
assert(#ran == 3 and ran[3][6] == 'false')

callbacks['window-focus-changed'](window(9, false), pane(4))
callbacks['update-status'](window(9, false), pane(4))
assert(#ran == 4, 'focus change invalidates the dedupe')

fail_run = true
callbacks['update-status'](window(9, true), pane(5))
assert(#logs == 1 and #ran == 5)
fail_run = false
callbacks['update-status'](window(9, true), pane(5))
assert(#ran == 6, 'a failed report is retried')

callbacks['update-status'](nil, nil)
assert(#ran == 6)

clock = 1700000000000
callbacks['update-status'](window(7, true), pane(1))
assert(#ran == 7 and #ran[7] == 6, 'the first report of a window carries no SEEN_MS')
clock = 1700000000250
callbacks['update-status'](window(7, true), pane(1))
assert(#ran == 7)
clock = 1700000001250
callbacks['update-status'](window(7, true), pane(2))
assert(#ran == 8 and ran[8][7] == '1700000000250', 'a change carries the time the window was last seen unchanged')
fail_run = true
clock = 1700000002000
callbacks['update-status'](window(7, true), pane(3))
assert(#ran == 9 and #ran[9] == 7, 'a daemon that is down is not asked twice')
assert(#logs == 2)
fail_run = false
clock = 1700000003000
callbacks['update-status'](window(7, true), pane(3))
assert(#ran == 10 and ran[10][7] == '1700000001250', 'a failed report does not move the last unchanged time')
fail_stamped = true
clock = 1700000004000
callbacks['update-status'](window(7, true), pane(1))
assert(#ran == 12 and #ran[11] == 7 and #ran[12] == 6, 'an older daemon gets the report without SEEN_MS')
clock = 1700000005000
callbacks['update-status'](window(7, true), pane(2))
assert(#ran == 13 and #ran[13] == 6, 'SEEN_MS is not sent again once a daemon refused it')
fail_stamped = false
assert(#logs == 2)
local before = #ran
callbacks['user-var-changed'](window(9, true), pane(3), 'OTHER', 'x')
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_SESSION', '')
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_SESSION', 'a b')
callbacks['user-var-changed'](nil, nil, 'SWITCHBOARD_SESSION', 'box:boot:1')
assert(#ran == before, 'unrelated or invalid user vars run nothing')

callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_SESSION', 'box:boot:00:pid:7:start:8')
assert(#ran == before + 1)
assert(table.concat(ran[#ran], ' ') == '/bin/switchboard pane-bind box:boot:00:pid:7:start:8 4321 9 3')

fail_run = true
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_SESSION', 'box:x')
assert(#logs == 3 and #ran == before + 2)
fail_run = false

callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 's3cret:1')
assert(#raised == 1 and raised[1] == 'window 9', 'a request with the token raises the window')
assert(#ran == before + 2, 'a focus request runs no child process')
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 'wrong:1')
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 's3cret')
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 'bm9uY2U=')
assert(#raised == 1, 'a request without the token is ignored')
focus_fails = true
local logged = #logs
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 's3cret:3')
assert(#raised == 1 and #logs == logged + 1, 'a failing window:focus is logged, not raised')
focus_fails = false
callbacks['user-var-changed'](nil, nil, 'SWITCHBOARD_FOCUS', 's3cret:4')
assert(#raised == 1, 'a focus request without a window is ignored')
os.remove(token_file)
callbacks['user-var-changed'](window(9, true), pane(3), 'SWITCHBOARD_FOCUS', 's3cret:5')
assert(#raised == 1 and #warnings == 1, 'a missing token file raises nothing and warns')
print('ok')
