// Prints a microphone's level as "rms peak" lines (0...1), about 40 times a second.
// Usage: miclevel [device-UID]   (no UID, or an unknown one = the system default input)
// Hammerspoon's dictation-glow.lua runs it only while Superwhisper is recording,
// passing the UID of the microphone Superwhisper opened.
//
// Reads the device directly with a CoreAudio IOProc. (AVAudioEngine, used before, sometimes
// started silently with no samples when pointed at a non-default mic.) Exits non-zero if the
// device cannot be opened, so the caller can retry.
import CoreAudio
import Foundation

setvbuf(stdout, nil, _IOLBF, 0)

func fail(_ msg: String) -> Never {
  FileHandle.standardError.write("miclevel: \(msg)\n".data(using: .utf8)!)
  exit(1)
}

func deviceID(forUID uid: String) -> AudioDeviceID? {
  var cfUID = uid as CFString
  var dev = AudioDeviceID(0)
  var size = UInt32(MemoryLayout<AudioDeviceID>.size)
  var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
    mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
  let status = withUnsafeMutablePointer(to: &cfUID) { p in
    AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr,
      UInt32(MemoryLayout<CFString>.size), p, &size, &dev)
  }
  return (status == noErr && dev != kAudioObjectUnknown) ? dev : nil
}

func defaultInput() -> AudioDeviceID? {
  var dev = AudioDeviceID(0)
  var size = UInt32(MemoryLayout<AudioDeviceID>.size)
  var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice,
    mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
  let status = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &dev)
  return (status == noErr && dev != kAudioObjectUnknown) ? dev : nil
}

let uid = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : nil
guard let dev = uid.flatMap(deviceID(forUID:)) ?? defaultInput() else { fail("no input device") }

// Levels are gathered on the audio thread and printed from a timer, so slow stdout never
// blocks audio. A lock guards the running sums.
let lock = NSLock()
var sumSq: Double = 0, count = 0, peak: Float = 0

var procID: AudioDeviceIOProcID?
let status = AudioDeviceCreateIOProcIDWithBlock(&procID, dev, nil) { _, inputData, _, _, _ in
  let abl = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: inputData))
  var s: Double = 0, n = 0, p: Float = 0
  for buf in abl {
    guard let raw = buf.mData else { continue }
    let samples = raw.assumingMemoryBound(to: Float.self)
    let len = Int(buf.mDataByteSize) / MemoryLayout<Float>.size
    for i in 0..<len {
      let v = abs(samples[i])
      s += Double(v * v)
      if v > p { p = v }
    }
    n += len
  }
  lock.lock(); sumSq += s; count += n; if p > peak { peak = p }; lock.unlock()
}
guard status == noErr, let procID else { fail("cannot open device (\(status))") }
guard AudioDeviceStart(dev, procID) == noErr else { fail("cannot start device") }

func shutdown() -> Never {
  AudioDeviceStop(dev, procID)
  AudioDeviceDestroyIOProcID(dev, procID)
  exit(0)
}

Timer.scheduledTimer(withTimeInterval: 0.025, repeats: true) { _ in
  lock.lock()
  let n = count, s = sumSq, p = peak
  sumSq = 0; count = 0; peak = 0
  lock.unlock()
  if n > 0 { print(String(format: "%.4f %.4f", sqrt(s / Double(n)), p)) }
}

// Exit when Hammerspoon goes away (stdin closes) or terminates us.
signal(SIGTERM) { _ in exit(0) }
DispatchQueue.global().async { while readLine() != nil {}; DispatchQueue.main.async { shutdown() } }
RunLoop.main.run()
