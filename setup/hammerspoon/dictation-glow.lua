-- Edge glow while Superwhisper dictates (after Omarchy's Superwhisper "edge glow").
-- A soft mist in the border colours rises from the bottom of the focused window and up
-- its sides, growing taller and brighter as you speak, then fades out when you stop.
-- Loudness comes from ~/.hammerspoon/miclevel; a watchdog restarts it if its readings stop.
-- Recording is read from macOS's own audio log: CoreAudio logs
-- "setPlayState Started  Input {<mic UID>, …}" when Superwhisper opens a microphone and
-- "setPlayState Stopped  Input {…}" when it closes it. (Superwhisper's "Input/Output"
-- muffle session and its "Output" sounds are different lines and are ignored.)

local M = {}

local MICLEVEL = os.getenv("HOME") .. "/.hammerspoon/miclevel/miclevel"
-- Same colours as active_color in ~/.config/borders/bordersrc
local LEFT = { red = 0x14 / 255, green = 0xa9 / 255, blue = 0xde / 255 }
local RIGHT = { red = 0xdc / 255, green = 0x41 / 255, blue = 0xe3 / 255 }
local CORNER = 12 -- window corner radius, so the glow stays inside the window
local FADE_IN, FADE_OUT = 0.2, 0.35

local function clamp(v, lo, hi) return math.max(lo, math.min(hi, v)) end
local function rgba(c, a) return { red = c.red, green = c.green, blue = c.blue, alpha = a } end

local function targetFrame()
  local win = hs.window.focusedWindow()
  if win and win:application() and win:application():name():lower() ~= "superwhisper" then
    return win:frame()
  end
  return (hs.mouse.getCurrentScreen() or hs.screen.mainScreen()):frame()
end

-- Drawing ------------------------------------------------------------------

local canvas = hs.canvas.new({ x = 0, y = 0, w = 10, h = 10 })
canvas:level(hs.canvas.windowLevels.overlay)
canvas:behavior({ "canJoinAllSpaces", "stationary" })

-- Soft edges come from thin slices whose opacity steps down: the bottom band is cut
-- into rows (colour runs left to right, fading upwards); each side into columns
-- (colour fades upwards, columns fade inwards).
local ROWS, COLS = 32, 12
canvas[1] = { type = "rectangle", action = "clip", roundedRectRadii = { xRadius = CORNER, yRadius = CORNER } }
for i = 1, ROWS + 2 * COLS do
  canvas[i + 1] = { type = "rectangle", action = "fill", fillGradient = "linear",
    fillGradientAngle = (i <= ROWS) and 0 or 90 }
end

local function ease(t) return t * t end -- slower start, so the mist stays soft at its edge

-- Mix a colour towards white: louder speech makes the glow hotter, not just stronger.
local function hot(c, t)
  return { red = c.red + (1 - c.red) * t, green = c.green + (1 - c.green) * t, blue = c.blue + (1 - c.blue) * t }
end

local function draw(level)
  local f = canvas:frame()
  local W, H = f.w, f.h
  local rise = 0.35 + 0.85 * level         -- quiet: a low mist, loud: climbs the window
  local a = 0.25 + 0.75 * level            -- quiet: dim, loud: full colour
  local L, R = hot(LEFT, 0.35 * level), hot(RIGHT, 0.35 * level)
  local zone = clamp(H * 0.4, 120, 560) * rise
  local band = clamp(H * 0.18, 80, 240) * rise
  local side = clamp(W * 0.05, 30, 90)
  canvas[1].frame = { x = 0, y = 0, w = W, h = H }
  -- bottom band: row 1 is the bottom edge
  local rh = band / ROWS
  for r = 1, ROWS do
    local ra = a * ease(1 - (r - 1) / ROWS)
    local e = canvas[r + 1]
    e.frame = { x = 0, y = H - r * rh, w = W, h = rh }
    e.fillGradientColors = { rgba(L, ra), rgba(R, ra) }
  end
  -- sides: column 1 hugs the window edge
  local cw = side / COLS
  for c = 1, COLS do
    local ca = a * ease(1 - (c - 1) / COLS)
    local l, rt = canvas[ROWS + 1 + c], canvas[ROWS + 1 + COLS + c]
    l.frame = { x = (c - 1) * cw, y = H - zone, w = cw, h = zone }
    l.fillGradientColors = { rgba(L, 0), rgba(L, ca) } -- angle 90: first colour is the top
    rt.frame = { x = W - c * cw, y = H - zone, w = cw, h = zone }
    rt.fillGradientColors = { rgba(R, 0), rgba(R, ca) }
  end
end

-- Microphone level -----------------------------------------------------------

local target, level = 0, 0
local mic, micUID, lastSample = nil, nil, 0
local STALE = 0.6 -- seconds without a level reading before the helper is restarted
M.restarts = 0    -- how often the watchdog had to restart the helper, for debugging

-- Mics differ a lot in gain (the OBSBOT idles ~20 dB quieter than the DJI), so each mic's
-- loudness is mapped between its own learned noise floor and its loudest recent speech.
-- Learned values are kept per mic UID across reloads.
local CAL_KEY = "dictationGlow.calibration"
M.cal = hs.settings.get(CAL_KEY) or {}
local calDirty = false
local timers = {}
timers.cal = hs.timer.doEvery(10, function()
  if calDirty then hs.settings.set(CAL_KEY, M.cal); calDirty = false end
end)

function M.scale(uid, db)
  local c = M.cal[uid]
  if not c then c = { floor = -60, peak = -32 }; M.cal[uid] = c end
  if db > -110 then -- exact digital silence (muted or lid-closed mic) teaches nothing
    if db < c.floor then c.floor = db                                   -- quieter room: follow at once
    elseif db < c.floor + 6 then c.floor = c.floor + (db - c.floor) * 0.01 end -- drift only in pauses
    c.floor = clamp(c.floor, -90, -30)
    if db > c.peak then c.peak = db else c.peak = c.peak - 0.025 end  -- louder: at once; fades ~1 dB/s
    c.peak = math.max(c.peak, c.floor + 25)
    calDirty = true
  end
  local lo, hi = c.floor + 5, c.peak - 3
  return clamp((db - lo) / (hi - lo), 0, 1)
end

local startMic

local function now() return hs.timer.secondsSinceEpoch() end

startMic = function(uid)
  if mic and mic:isRunning() then return end
  micUID, lastSample = uid, now()
  local task
  task = hs.task.new(MICLEVEL, function(code, _, err)
    -- The helper died on its own (device busy, unplugged…): start it again while recording.
    if task == mic and micUID then
      mic = nil
      M.lastError = (err or "") .. " exit " .. tostring(code)
      timers.mic = hs.timer.doAfter(0.25, function() if micUID and not mic then startMic(micUID) end end)
    end
  end, function(_, out)
    local last = out:match("([%d%.]+ [%d%.]+)%s*$")
    if last then
      lastSample = now()
      local rms = tonumber(last:match("^([%d%.]+)")) or 0
      local db = 20 * math.log(math.max(rms, 1e-6), 10)
      target = M.scale(uid, db)
      M.maxDb = math.max(M.maxDb or -120, db)
    end
    return true
  end, { uid })
  mic = task
  task:start()
end

local function stopMic()
  micUID = nil
  if mic then local t = mic; mic = nil; t:terminate() end
  target = 0
end

-- Watchdog: if levels stop arriving while recording, restart the helper.
local function checkMic()
  if micUID and now() - lastSample > STALE then
    M.restarts = M.restarts + 1
    local uid = micUID
    if mic then local t = mic; mic = nil; t:terminate() end
    startMic(uid)
  end
end

-- Lifecycle ------------------------------------------------------------------

-- Timers are kept in `timers` or a local that stays in use: Hammerspoon garbage-collects
-- unreferenced ones before they fire.
local anim, active, hiddenAt = nil, false, 0

local function show(uid)
  active = true
  level, target = 0, 0
  canvas:frame(targetFrame())
  draw(0)
  startMic(uid)
  if not anim then
    anim = hs.timer.doEvery(1 / 60, function()
      -- The redraw stops itself once the glow has faded out, so it can't be left running.
      if not active and now() >= hiddenAt then anim:stop(); anim = nil; return end
      local k = (target > level) and 0.35 or 0.10 -- snap up with your voice, ease back down
      level = level + (target - level) * k
      draw(level)
      checkMic()
    end)
  end
  canvas:show(FADE_IN)
end

local function hide()
  active = false
  stopMic()
  hiddenAt = now() + FADE_OUT + 0.05
  canvas:hide(FADE_OUT)
end

-- Keep the glow on the focused window while it shows.
M.follow = hs.timer.doEvery(0.15, function()
  if active then canvas:frame(targetFrame()) end
end)

M.events = {} -- recent start/stop events, for debugging
function M.handle(line)
  local state, uid = line:match("setPlayState (%a+)  Input {(.-), 0x%x+}")
  if not state then return end
  table.insert(M.events, os.date("%H:%M:%S") .. " " .. state .. " " .. uid)
  if #M.events > 20 then table.remove(M.events, 1) end
  if state == "Started" and not active then show(uid)
  elseif state == "Started" and active and uid ~= micUID then
    -- Superwhisper switched microphones mid-recording: follow it.
    stopMic(); startMic(uid)
  elseif state == "Stopped" and active then hide() end
end

-- Watch macOS's audio log for Superwhisper opening and closing a microphone.
local logWatch
local function watchLog()
  logWatch = hs.task.new("/usr/bin/log", function()
    if not M.stopped then timers.log = hs.timer.doAfter(2, watchLog) end -- restart if the stream ever ends
  end, function(_, out)
    for line in out:gmatch("[^\n]+") do M.handle(line) end
    return true
  end, { "stream", "--style", "compact", "--predicate",
    'process == "superwhisper" AND eventMessage CONTAINS "setPlayState"' })
  logWatch:start()
  M.logWatch = logWatch
end
watchLog()

-- Stop everything (used by tests that load a second copy).
function M.stop()
  M.stopped = true
  if logWatch then logWatch:terminate() end
  M.follow:stop()
  if anim then anim:stop(); anim = nil end
  stopMic()
  canvas:delete()
end

M.timers = timers
function M.redrawing() return anim ~= nil end -- for debugging
M.canvas, M.draw, M.show, M.hide = canvas, draw, show, hide
return M
