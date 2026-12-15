-- Apps open on the screen you are focused on.
--
-- Many apps reopen where they were last closed, and Rift tiles a window on whichever screen it
-- appears. So: note Rift's focused screen the moment an app starts (or a running app without
-- windows is activated), and if its first windows show up on another screen, move them over.
--   - Apps that already have a window are left alone: switching to them goes to that window.
--   - Windows opened later (Cmd+N and so on) are left alone too.
--   - Does nothing with one screen.

local RIFT = os.getenv("HOME") .. "/.local/bin/rift-cli"
local POLL, PATIENCE, SETTLE = 0.2, 15, 1.5 -- seconds: between looks / for a first window / for its siblings
local M = { log = {}, jobs = {}, tasks = {} } -- jobs (with their timers) live here so they aren't garbage-collected
local W = hs.application.watcher
local fit = require("rift-fit")

local function log(s)
  table.insert(M.log, os.date("%F %T ") .. s)
  if #M.log > 30 then table.remove(M.log, 1) end
end

-- Running tasks are kept in M.tasks: Hammerspoon garbage-collects unreferenced ones, and then
-- their callback never runs.
local function rift(args, fn)
  local t
  t = hs.task.new(RIFT, function(code, out)
    M.tasks[t] = nil
    if fn then fn(code, out) end
  end, args)
  M.tasks[t] = true
  if not t:start() then M.tasks[t] = nil; if fn then fn(1, "") end end
end

local function query(args, fn)
  rift(args, function(code, out)
    local ok, v = pcall(hs.json.decode, code == 0 and out or "")
    fn(ok and type(v) == "table" and v or nil)
  end)
end

local function stop(key)
  local j = M.jobs[key]
  if j and j.timer then j.timer:stop() end
  M.jobs[key] = nil
end

-- Look for the app's windows on the other screens and bring them to job.target.
local function look(key, job)
  local now = hs.timer.secondsSinceEpoch()
  if now > (job.firstSeen and job.firstSeen + SETTLE or job.started + PATIENCE) then return stop(key) end
  if not job.target or not job.pid or job.busy then return end
  job.busy = true
  local left = #job.screens
  for _, uuid in ipairs(job.screens) do
    query({ "query", "workspaces", "--display", uuid }, function(list)
      left = left - 1
      if left == 0 then job.busy = false end
      for _, ws in ipairs(list or {}) do
        for _, w in ipairs(ws.windows or {}) do
          if w.id.pid == job.pid and not job.done[w.id.idx] then
            job.done[w.id.idx] = true
            job.firstSeen = job.firstSeen or hs.timer.secondsSinceEpoch()
            if uuid ~= job.target then
              log("moving " .. tostring(w.app_name) .. " to the focused screen")
              rift({ "execute", "display", "move-window", "--uuid", job.target, "--window-id", tostring(w.id.idx) }, function()
                fit.soon() -- it can arrive too narrow, see rift-fit.lua
                -- Keep the new window focused, unless you have moved on to another app.
                job.refocus = hs.timer.doAfter(0.25, function()
                  local front, win = hs.application.frontmostApplication(), hs.window.get(w.id.idx)
                  if win and front and front:pid() == job.pid then win:focus() end
                end)
              end)
            end
          end
        end
      end
    end)
  end
end

local function begin(key, pid)
  if #hs.screen.allScreens() < 2 or hs.timer.absoluteTime() / 1e9 < 180 then return end -- not while logging in
  stop(key)
  local job = { pid = pid, started = hs.timer.secondsSinceEpoch(), done = {}, screens = {} }
  M.jobs[key] = job
  query({ "query", "displays" }, function(list)
    for _, d in ipairs(list or {}) do
      table.insert(job.screens, d.uuid)
      if d.is_active_context then job.target = d.uuid end
    end
  end)
  job.timer = hs.timer.doEvery(POLL, function() look(key, job) end)
end

M.apps = W.new(function(name, event, app)
  local key = app and app:bundleID() or name
  if not key then return end
  if event == W.launching then
    begin(key, nil)
  elseif event == W.launched then
    local pid = app and app:pid()
    if M.jobs[key] then M.jobs[key].pid = pid else begin(key, pid) end
  elseif event == W.activated then
    if app and not M.jobs[key] and key ~= "com.apple.finder" and #app:allWindows() == 0 then begin(key, app:pid()) end
  elseif event == W.terminated then
    stop(key)
  end
end):start()

return M
