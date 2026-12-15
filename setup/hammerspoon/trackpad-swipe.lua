-- Three-finger vertical swipes -> Rift's overview (built-in and external trackpads).
--   3 fingers up   : open the overview (all workspaces)
--   3 fingers down : close it
-- Left/right three-finger swipes are Rift's own (settings.gestures in ~/.config/rift/config.toml).
-- macOS's own three-finger swipes are turned off in System Settings > Trackpad so they don't compete;
-- four-finger swipes keep their macOS jobs.
--
-- The swipes come from trackswipe/trackswipe, which reads the trackpads straight from the
-- multitouch driver (Rift's overview swallows gesture events, so an event tap never sees "down").
-- It fires mid-swipe and blocks scroll events until the fingers lift, so the overview opens on its
-- own animation and settles at its home zoom instead of being dragged by the rest of the swipe.
-- See the header of trackswipe.swift for the details.

local M = {}

local RIFT = os.getenv("HOME") .. "/.local/bin/rift-cli"
local HELPER = os.getenv("HOME") .. "/.hammerspoon/trackswipe/trackswipe"
local ACTIONS = { open = "show-all", close = "dismiss" }
M.log = {} -- the helper's last few stderr lines, for debugging from the hs console

local function start()
  if M.stopped or (M.task and M.task:isRunning()) then return end
  M.task = hs.task.new(HELPER, function()
    -- Restart if it ever exits. Timers must be kept in M: Hammerspoon garbage-collects
    -- unreferenced ones before they fire, which would leave the helper dead.
    if not M.stopped then M.startTimer = hs.timer.doAfter(0.5, start) end
  end, function(_, out, err)
    for word in (out or ""):gmatch("%a+") do
      local action = ACTIONS[word]
      if action then hs.task.new(RIFT, nil, { "execute", "mission-control", action }):start() end
    end
    for line in (err or ""):gmatch("[^\n]+") do
      table.insert(M.log, line)
      if #M.log > 10 then table.remove(M.log, 1) end
    end
    return true
  end)
  M.task:start()
end
start()

local function restart()
  if M.task and M.task:isRunning() then M.task:terminate() else start() end -- the exit callback starts a fresh one
end

-- Docking, undocking and waking fire bursts of events: wait for them to settle, then restart once.
local function restartSoon(delay)
  if M.restartTimer then M.restartTimer:stop() end
  M.restartTimer = hs.timer.doAfter(delay or 3, restart)
end

-- A trackpad connected later is only seen by a fresh helper.
M.usb = hs.usb.watcher.new(function() restartSoon() end):start()
M.screens = hs.screen.watcher.new(function() restartSoon() end):start()
M.wake = hs.caffeinate.watcher.new(function(event)
  if event == hs.caffeinate.watcher.systemDidWake then restartSoon(5) end
end):start()

-- Every 5 s: bring the helper back if it is dead, and start a fresh one after Rift restarts, as
-- the helper's scroll blocker must sit in front of Rift's event tap. Rift's process ID is compared
-- because Rift is a background app, and Hammerspoon's launch events never fire for those.
local function riftPid()
  local app = hs.application.applicationsForBundleID("git.acsandmann.rift")[1]
  return app and app:pid()
end
M.riftPid = riftPid()
M.watchdog = hs.timer.doEvery(5, function()
  start()
  local pid = riftPid()
  if pid and pid ~= M.riftPid then
    M.riftPid = pid
    restartSoon(2)
  end
end)

function M.stop()
  M.stopped = true
  M.watchdog:stop()
  if M.restartTimer then M.restartTimer:stop() end
  M.usb:stop()
  M.screens:stop()
  M.wake:stop()
  if M.task then M.task:terminate() end
end

return M
