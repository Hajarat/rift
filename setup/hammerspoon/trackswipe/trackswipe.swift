// Three-finger vertical swipes for Rift's overview, read from every trackpad (built-in and
// external) straight from the multitouch driver. Hammerspoon's trackpad-swipe.lua runs it.
//
// Prints "open" when three fingers travel up far enough (overview closed), and "close" when they
// travel down (overview open). It fires mid-swipe, as soon as the travel is clearly vertical, so it
// answers the moment the swipe is recognised; reversing direction in the same swipe undoes it.
//
// Rift's overview pans on scroll events and stops its zoom-out animation on any scroll. So from the
// moment three fingers land until every finger has lifted (and any momentum scrolling that follows
// has died down), an HID event tap drops scroll events before Rift's own tap sees them. The overview
// then opens on its own animation and settles at its home zoom, with nothing dragging it around.
// Rift's left/right workspace swipe reads gesture events, not scroll events, so it is untouched.
import CoreGraphics
import Foundation

setvbuf(stdout, nil, _IOLBF, 0)
func log(_ s: String) { FileHandle.standardError.write("trackswipe: \(s)\n".data(using: .utf8)!) }

// MARK: multitouch driver

struct MTPoint { var x: Float; var y: Float }
struct MTVector { var position: MTPoint; var velocity: MTPoint }
struct MTTouch {
  var frame: Int32; var timestamp: Double; var identifier: Int32; var state: Int32
  var fingerId: Int32; var handId: Int32; var normalized: MTVector; var size: Float
  var zero1: Int32; var angle: Float; var majorAxis: Float; var minorAxis: Float
  var mm: MTVector; var zero2: (Int32, Int32); var unk2: Float
}
typealias MTContactCallback = @convention(c) (UnsafeMutableRawPointer?, UnsafeMutableRawPointer?, Int32, Double, Int32) -> Int32
// Byte offsets inside MTTouch (the struct above only documents the layout and gives its stride)
let STRIDE = MemoryLayout<MTTouch>.stride
let OFF_STATE = MemoryLayout<MTTouch>.offset(of: \MTTouch.state)!
let OFF_X = MemoryLayout<MTTouch>.offset(of: \MTTouch.normalized)!
let OFF_Y = OFF_X + 4

// MARK: tuning

let TRIGGER: Float = 0.07  // vertical travel, as a fraction of the trackpad height, that fires
let VERTICAL: Float = 1.6  // vertical travel must beat horizontal travel by this factor
let SETTLE = 0.25          // seconds scroll stays blocked after the last finger lifts
let MOMENTUM_CAP = 1.5     // longest momentum tail (seconds after lift) that is still blocked

// MARK: overview state

/// Rift's overview is a display-sized Rift window above the status bar, so it covers the menu bar
/// (its level is set in src/ui/mission_control.rs). Size alone is not enough: Rift's focus border
/// windows are as large as the window they surround and sit at that window's layer, as does its
/// Settings window. Rift's menu bar items sit at the status bar's layer and are small.
let STATUS_LAYER = Int(CGWindowLevelForKey(.statusWindow))

func overviewOpen() -> Bool {
  guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
          as? [[String: Any]] else { return false }
  return list.contains { w in
    guard (w[kCGWindowOwnerName as String] as? String)?.lowercased() == "rift",
          (w[kCGWindowLayer as String] as? Int ?? 0) > STATUS_LAYER,
          let b = w[kCGWindowBounds as String] as? [String: CGFloat] else { return false }
    return (b["Width"] ?? 0) >= 400 && (b["Height"] ?? 0) >= 300
  }
}

// MARK: gesture tracking

struct Swipe {
  var x0: Float; var y0: Float       // where the swipe (or its last reversal) started
  var x: Float; var y: Float
  var fired: Int = 0                 // +1 opened, -1 closed, 0 nothing yet
  var peak: Float = 0                // furthest point reached in the fired direction
}
var swipes: [UInt: Swipe] = [:]      // per device
var fingers: [UInt: Int] = [:]       // fingers down per device
var liftedAt = Date.distantPast      // when the last finger of a blocked gesture lifted
var blocking = false                 // a three-finger gesture is (or just was) on the pad
let lock = NSLock()

func fire(_ dir: Int) {
  DispatchQueue.main.async {
    let open = overviewOpen()
    if dir > 0 && !open { print("open") }
    if dir < 0 && open { print("close") }
  }
}

let callback: MTContactCallback = { device, touches, count, _, _ in
  let key = UInt(bitPattern: device)
  var n = 0; var sx: Float = 0; var sy: Float = 0
  if let touches = touches {
    for i in 0..<Int(count) {
      let base = i * STRIDE
      let state = touches.load(fromByteOffset: base + OFF_STATE, as: Int32.self)
      if state == 4 || state == 5 { // make/touching
        n += 1
        sx += touches.load(fromByteOffset: base + OFF_X, as: Float.self)
        sy += touches.load(fromByteOffset: base + OFF_Y, as: Float.self)
      }
    }
  }
  lock.lock(); defer { lock.unlock() }
  fingers[key] = n
  if n == 3 {
    blocking = true
    let x = sx / 3, y = sy / 3
    guard var s = swipes[key] else { swipes[key] = Swipe(x0: x, y0: y, x: x, y: y); return 0 }
    s.x = x; s.y = y
    if s.fired == 0 {
      let dx = x - s.x0, dy = y - s.y0
      if abs(dy) >= TRIGGER && abs(dy) >= VERTICAL * abs(dx) {
        s.fired = dy > 0 ? 1 : -1; s.peak = y
        fire(s.fired)
      } else if abs(dx) >= TRIGGER * 1.5 {
        s.fired = 2 // a sideways swipe: Rift's workspace switch, leave it alone
      }
    } else if s.fired == 1 || s.fired == -1 {
      // Follow the swipe; travelling back the other way by TRIGGER undoes it.
      let f = Float(s.fired)
      if (y - s.peak) * f > 0 { s.peak = y }
      if (s.peak - y) * f >= TRIGGER {
        s.fired = -s.fired; s.peak = y
        fire(s.fired)
      }
    }
    swipes[key] = s
  } else {
    if n == 0 || n > 3 { swipes[key] = nil } // fewer fingers keep the swipe until all lift
    if blocking && fingers.values.allSatisfy({ $0 == 0 }) {
      blocking = false
      liftedAt = Date()
    }
  }
  return 0
}

// MARK: scroll blocking

let MOMENTUM = CGEventField(rawValue: 123)! // kCGScrollWheelEventMomentumPhase
var tap: CFMachPort?
var lastMomentum = Date.distantPast

let tapCallback: CGEventTapCallBack = { _, type, event, _ in
  if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
    if let tap = tap { CGEvent.tapEnable(tap: tap, enable: true) }
    return Unmanaged.passUnretained(event)
  }
  guard type == .scrollWheel else { return Unmanaged.passUnretained(event) }
  lock.lock(); defer { lock.unlock() }
  let now = Date()
  let sinceLift = now.timeIntervalSince(liftedAt)
  let momentum = event.getIntegerValueField(MOMENTUM) != 0
  if blocking || sinceLift < SETTLE || (momentum && sinceLift < MOMENTUM_CAP) {
    return nil
  }
  return Unmanaged.passUnretained(event)
}

// Head of the HID chain, so it runs before Rift's tap (Hammerspoon restarts this helper whenever
// Rift relaunches, keeping it in front).
let mask = CGEventMask(1 << CGEventType.scrollWheel.rawValue)
tap = CGEvent.tapCreate(tap: .cghidEventTap, place: .headInsertEventTap, options: .defaultTap,
                        eventsOfInterest: mask, callback: tapCallback, userInfo: nil)
if let tap = tap {
  RunLoop.main.add(tap, forMode: .common)
  CGEvent.tapEnable(tap: tap, enable: true)
} else {
  log("no scroll tap (Accessibility permission?); swipes still work")
}

// MARK: start

guard let mts = dlopen("/System/Library/PrivateFrameworks/MultitouchSupport.framework/MultitouchSupport", RTLD_NOW),
      let pList = dlsym(mts, "MTDeviceCreateList"), let pReg = dlsym(mts, "MTRegisterContactFrameCallback"),
      let pStart = dlsym(mts, "MTDeviceStart") else {
  log("MultitouchSupport unavailable"); exit(1)
}
typealias ListFn = @convention(c) () -> Unmanaged<CFArray>
typealias RegFn = @convention(c) (UnsafeMutableRawPointer, MTContactCallback) -> Void
typealias StartFn = @convention(c) (UnsafeMutableRawPointer, Int32) -> Int32
let devices = unsafeBitCast(pList, to: ListFn.self)().takeUnretainedValue() as [AnyObject]
for d in devices {
  let ptr = Unmanaged.passUnretained(d).toOpaque()
  unsafeBitCast(pReg, to: RegFn.self)(ptr, callback)
  _ = unsafeBitCast(pStart, to: StartFn.self)(ptr, 0)
}
log("watching \(devices.count) trackpad(s), scroll tap \(tap != nil ? "on" : "off")")
// Exit when Hammerspoon goes away (stdin closes).
DispatchQueue.global().async { while readLine() != nil {}; exit(0) }
RunLoop.main.run()
