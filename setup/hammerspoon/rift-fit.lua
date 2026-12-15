-- Makes tiled windows fill the tile Rift gave them.
--
-- A window moved to another screen is resized while macOS still counts it as on the old one, so
-- it can come out cut off at the old screen's edge, leaving a gap. Asking again once it has
-- arrived works. Runs after open-here.lua moves a window, and on hammerspoon://rift-fit
-- (opened by ~/.config/rift/other-screen.sh). Floating windows are never touched.

local RIFT = os.getenv("HOME") .. "/.local/bin/rift-cli"
local M = { log = {}, timers = {}, tasks = {} } -- timers are kept here so they aren't garbage-collected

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
    if ok and type(v) == "table" then fn(v) end
  end)
end

local function windows(node, out)
  if type(node) ~= "table" then return out end
  if node.node_type == "window" and node.window_id then table.insert(out, node) end
  for _, c in ipairs(node.children or {}) do windows(c, out) end
  return out
end

local function fitOne(node)
  local win = hs.window.get(node.window_id.idx)
  if not win then return end
  local want, f = node.frame, win:frame()
  local x, y, w, h = want.origin.x, want.origin.y, want.size.width, want.size.height
  if math.abs(f.x - x) < 3 and math.abs(f.y - y) < 3 and math.abs(f.w - w) < 3 and math.abs(f.h - h) < 3 then return end
  local el = hs.axuielement.windowElement(win)
  el:setAttributeValue("AXPosition", { x = x, y = y })
  el:setAttributeValue("AXSize", { w = w, h = h })
  table.insert(M.log, string.format("%s %s: %d wide, wanted %d", os.date("%T"), win:application():name(), f.w, w))
  if #M.log > 30 then table.remove(M.log, 1) end
end

function M.fit()
  query({ "query", "displays" }, function(displays)
    for _, d in ipairs(displays) do
      query({ "query", "layout", "--display", d.uuid }, function(l)
        if l.floating then return end
        for _, node in ipairs(windows(l.container_tree, {})) do pcall(fitOne, node) end
      end)
    end
  end)
end

-- Twice: soon for most apps, again for slow ones. Does nothing when everything already fits.
function M.soon()
  for i, delay in ipairs({ 0.4, 1.2 }) do
    if M.timers[i] then M.timers[i]:stop() end
    M.timers[i] = hs.timer.doAfter(delay, M.fit)
  end
end

hs.urlevent.bind("rift-fit", M.soon)
return M
