require("hs.ipc")
-- =====================================================================
-- Window keys that work on every Rift workspace
--   Tiled workspaces   -> passed to Rift
--   Floating workspace -> Hammerspoon places the window with the same 8px gaps
--   Ctrl+Enter / Ctrl+]   maximize within gaps (again = restore)
--   Ctrl+[                almost maximize, 90% centred (Escape in terminals; tiled = maximize)
--   Ctrl+;  / Ctrl+'      left / right half   (tiled: move window left / right)
--   Ctrl+Shift+] / [      grow / shrink
--   Double-click title bar = Ctrl+Enter
-- =====================================================================
local RIFT = os.getenv("HOME") .. "/.local/bin/rift-cli"
local GAP = 8

local function riftRun(...)
  hs.task.new(RIFT, nil, { "execute", ... }):start()
end

local function onFloatingWorkspace()
  local out = hs.execute(RIFT .. " query workspaces")
  local ok, ws = pcall(hs.json.decode, out or "")
  if not ok or type(ws) ~= "table" then return false end
  for _, w in ipairs(ws) do
    if w.is_focused then return w.floating == true end
  end
  return false
end

local prevFrames = {}
local function usable(win)
  local f = win:screen():frame()
  return hs.geometry.rect(f.x + GAP, f.y + GAP, f.w - 2 * GAP, f.h - 2 * GAP)
end
local function near(a, b)
  return math.abs(a.x - b.x) < 4 and math.abs(a.y - b.y) < 4 and math.abs(a.w - b.w) < 4 and math.abs(a.h - b.h) < 4
end

local function place(action, win)
  win = win or hs.window.focusedWindow()
  if not win then return end
  local u, f = usable(win), win:frame()
  if action == "max" then
    local id = win:id()
    if near(f, u) and prevFrames[id] then
      win:setFrame(prevFrames[id], 0); prevFrames[id] = nil
    else
      prevFrames[id] = f; win:setFrame(u, 0)
    end
  elseif action == "almost" then -- Rectangle-style almost maximize: 90%, centred (again = restore)
    local id = win:id()
    local a = { w = u.w * 0.9, h = u.h * 0.9 }
    a.x, a.y = u.x + (u.w - a.w) / 2, u.y + (u.h - a.h) / 2
    if near(f, a) and prevFrames[id] then
      win:setFrame(prevFrames[id], 0); prevFrames[id] = nil
    else
      prevFrames[id] = prevFrames[id] or f; win:setFrame(a, 0)
    end
  elseif action == "left" or action == "right" then
    local w = (u.w - GAP) / 2
    local x = action == "left" and u.x or (u.x + w + GAP)
    win:setFrame({ x = x, y = u.y, w = w, h = u.h }, 0)
  elseif action == "grow" or action == "shrink" then
    -- Edges resting on the screen edge (inside the gaps) stay put; only free edges move.
    -- Left half -> width only (right edge moves); right half -> left edge moves.
    local d, T = (action == "grow") and 30 or -30, 6
    local L, R, Tp, B = f.x, f.x + f.w, f.y, f.y + f.h
    local onL, onR = math.abs(L - u.x) < T, math.abs(R - (u.x + u.w)) < T
    local onT, onB = math.abs(Tp - u.y) < T, math.abs(B - (u.y + u.h)) < T
    if onL and onR and onT and onB then
      if d > 0 then return end           -- already maximized
      onL, onR, onT, onB = false, false, false, false -- shrink evenly
    end
    if not onL then L = L - d end
    if not onR then R = R + d end
    if not onT then Tp = Tp - d end
    if not onB then B = B + d end
    L, Tp = math.max(L, u.x), math.max(Tp, u.y)
    R, B = math.min(R, u.x + u.w), math.min(B, u.y + u.h)
    if R - L > 200 and B - Tp > 150 then win:setFrame({ x = L, y = Tp, w = R - L, h = B - Tp }, 0) end
  end
end

local tiled = {
  max    = function() riftRun("window", "toggle-fullscreen-within-gaps") end,
  almost = function() riftRun("window", "toggle-fullscreen-within-gaps") end,
  left   = function() riftRun("layout", "move-node", "left") end,
  right  = function() riftRun("layout", "move-node", "right") end,
  grow   = function() riftRun("window", "resize-grow") end,
  shrink = function() riftRun("window", "resize-shrink") end,
}

local function act(action, win)
  if onFloatingWorkspace() then place(action, win) else tiled[action]() end
end

hs.hotkey.bind({ "ctrl" }, "return", function() act("max") end)
hs.hotkey.bind({ "ctrl" }, "]", function() act("max") end)

-- Ctrl+[ = almost maximize, except in terminals where it stays Escape
local TERMINALS = { ["com.stablyai.orca"] = true, ["com.googlecode.iterm2"] = true, ["com.apple.Terminal"] = true,
  ["com.mitchellh.ghostty"] = true, ["com.github.wez.wezterm"] = true, ["net.kovidgoyal.kitty"] = true,
  ["org.alacritty"] = true, ["dev.warp.Warp-Stable"] = true }
local almostKey
almostKey = hs.hotkey.bind({ "ctrl" }, "[", function()
  local app = hs.application.frontmostApplication()
  if app and TERMINALS[app:bundleID()] then
    almostKey:disable(); hs.eventtap.keyStroke({ "ctrl" }, "[", 0); almostKey:enable()
  else
    act("almost")
  end
end)
hs.hotkey.bind({ "ctrl" }, ";", function() act("left") end)
hs.hotkey.bind({ "ctrl" }, "'", function() act("right") end)
hs.hotkey.bind({ "ctrl", "shift" }, "]", function() act("grow") end, nil, function() act("grow") end)
hs.hotkey.bind({ "ctrl", "shift" }, "[", function() act("shrink") end, nil, function() act("shrink") end)

-- Double-click on a title bar -> maximize within gaps (macOS's own action is set to "Do Nothing")
local T = hs.eventtap.event.types
local P = hs.eventtap.event.properties
local TITLE_BAND = 40
local SKIP_ROLES = { AXButton = true, AXTextField = true, AXRadioButton = true, AXTab = true, AXMenuButton = true,
  AXCheckBox = true, AXPopUpButton = true, AXComboBox = true, AXSearchField = true, AXTextArea = true, AXLink = true }

riftTitleDblTap = hs.eventtap.new({ T.leftMouseDown }, function(e)
  if e:getProperty(P.mouseEventClickState) ~= 2 then return false end
  local pos = e:location()
  hs.timer.doAfter(0, function()
    local win
    for _, w in ipairs(hs.window.orderedWindows()) do
      if w:isStandard() and pos:inside(w:frame()) then win = w; break end
    end
    if not win then return end
    local dy = pos.y - win:frame().y
    if dy < 0 or dy > TITLE_BAND then return end
    local el = hs.axuielement.systemElementAtPosition(pos)
    local role = el and el:attributeValue("AXRole")
    if role and SKIP_ROLES[role] then return end
    win:focus()
    act("max", win)
  end)
  return false
end)
riftTitleDblTap:start()

-- One macOS desktop per screen: closes the extra desktop left behind when a screen is unplugged
desktopMerge = require("desktop-merge")

-- Apps open on the focused screen, not where they were last closed
openHere = require("open-here")
