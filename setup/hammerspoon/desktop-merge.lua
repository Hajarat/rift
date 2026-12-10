-- One macOS desktop per screen, always.
--
-- Unplugging a screen moves its desktop onto the remaining screen, next to the one already there.
-- Rift keeps separate workspaces per desktop, so windows then seem to vanish when an app on the
-- other desktop opens. When the set of screens changes and one screen is left with several
-- desktops, this closes the extras; macOS moves their windows onto the desktop that stays.
--   - The desktop that stays is the unplugged screen's, so its windows can go back with it.
--   - Desktops added by hand are left alone (nothing runs unless the screens change).
--   - Full-screen apps' own desktops are never touched.
--   - If the Mac is locked, it waits for the unlock (Mission Control can't open before that).
--
-- hs.spaces.removeSpace can't do this on macOS 27: Mission Control's controls moved from the Dock
-- to WindowManager, so they are driven here directly.

local ax = require("hs.axuielement")
local spaces = require("hs.spaces")

local M = { log = {} }
local T = {} -- timers, kept here because Hammerspoon garbage-collects unreferenced ones

local function log(s)
  table.insert(M.log, os.date("%F %T ") .. s)
  if #M.log > 30 then table.remove(M.log, 1) end
end

local function find(el, id, depth)
  if not el or depth > 8 then return end
  if el:attributeValue("AXIdentifier") == id then return el end
  for _, k in ipairs(el:attributeValue("AXChildren") or {}) do
    local r = find(k, id, depth + 1)
    if r then return r end
  end
end

-- Opens Mission Control, calls fn(list, root) once its desktop list is there, then closes it.
function M.withMissionControl(fn, done)
  local app = hs.application.applicationsForBundleID("com.apple.WindowManager")[1]
  if not app then log("WindowManager not running"); return done(false) end
  local root, tries = ax.applicationElement(app), 0
  if not find(root, "mc.spaces.list", 0) then spaces.openMissionControl() end
  T.poll = hs.timer.doEvery(0.2, function()
    tries = tries + 1
    local list = find(root, "mc.spaces.list", 0)
    if not list and tries < 25 then return end
    T.poll:stop()
    if not list then log("Mission Control did not open"); spaces.closeMissionControl(); return done(false) end
    T.act = hs.timer.doAfter(0.4, function()
      local ok, err = pcall(fn, find(root, "mc.spaces.list", 0), root)
      if not ok then log("error: " .. tostring(err)) end
      T.close = hs.timer.doAfter(0.8, function() spaces.closeMissionControl(); done(ok) end)
    end)
  end)
end

-- Closes every ordinary desktop except `keep` on the only screen.
function M.merge(uuid, keep, done)
  M.withMissionControl(function(list)
    local ids = spaces.allSpaces()[uuid] or {}
    local buttons = list:attributeValue("AXChildren") or {}
    -- The bar lists desktops and full-screen apps in the same order as allSpaces().
    if #buttons ~= #ids then error(#buttons .. " desktops shown but " .. #ids .. " exist") end
    for i = #ids, 1, -1 do -- from the end, so earlier positions stay valid
      if ids[i] ~= keep and spaces.spaceType(ids[i]) == "user" then
        local ok = buttons[i]:performAction("AXRemoveDesktop")
        log("closing desktop " .. ids[i] .. ", keeping " .. keep .. (ok and "" or " (refused)"))
      end
    end
  end, done)
end

-- Which desktop each screen is showing, by screen UUID.
local function snapshot()
  local s = {}
  for _, scr in ipairs(hs.screen.allScreens()) do
    local id = scr:getUUID()
    if id then s[id] = spaces.activeSpaceOnScreen(scr) or 0 end
  end
  return s
end

local function sameScreens(a, b)
  for k in pairs(a) do if b[k] == nil then return false end end
  for k in pairs(b) do if a[k] == nil then return false end end
  return true
end

local function locked()
  local p = hs.caffeinate.sessionProperties()
  return p and p.CGSSessionScreenIsLocked and true or false
end

M.before = snapshot() -- the screens as they were before the latest change
M.attempts = 0

function M.check()
  if locked() then M.waiting = true; return end -- picked up again on unlock
  M.waiting = false
  local now = snapshot()
  local uuid = next(now)
  if not uuid or sameScreens(M.before, now) then M.attempts = 0; return end
  if next(now, uuid) then M.before = now; return end -- several screens: nothing to merge

  local here, users = {}, 0
  for _, id in ipairs(spaces.allSpaces()[uuid] or {}) do
    if spaces.spaceType(id) == "user" then here[id] = true; users = users + 1 end
  end
  if users < 2 then M.before, M.attempts = now, 0; return end

  local keep
  for screen, space in pairs(M.before) do -- prefer the desktop of the screen that went away
    if now[screen] == nil and here[space] then keep = space end
  end
  if not keep then keep = here[now[uuid]] and now[uuid] or next(here) end

  M.attempts = M.attempts + 1
  if M.attempts > 3 then log("gave up after 3 tries"); M.before, M.attempts = now, 0; return end
  M.merge(uuid, keep, function() T.verify = hs.timer.doAfter(2, M.check) end) -- check it worked
end

local function checkSoon(delay)
  if T.check then T.check:stop() end
  T.check = hs.timer.doAfter(delay, M.check)
end

M.screens = hs.screen.watcher.new(function() checkSoon(4) end):start()
M.power = hs.caffeinate.watcher.new(function(event)
  if event == hs.caffeinate.watcher.screensDidUnlock then checkSoon(3) end
end):start()
-- While the screens stay the same, remember which desktop each one is showing.
M.spaceWatch = spaces.watcher.new(function()
  local now = snapshot()
  if sameScreens(M.before, now) then M.before = now end
end):start()

return M
