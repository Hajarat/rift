//! The dictation glow's microphone meter: how loud one input device is, as an RMS value for
//! every 25 ms of sound, and the microphone permission it needs.
//!
//! The meter keeps no sound. The audio thread squares and sums samples into two numbers and,
//! every 25 ms of input, writes one RMS value into a fixed ring. It allocates nothing and takes
//! no lock, so a slow main thread can never stall audio. Nothing is saved or sent anywhere.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use block2::RcBlock;
use objc2::msg_send;
use objc2::runtime::{AnyClass, Bool};
use objc2_foundation::NSString;

use super::audio_process::{
    AudioBuffer, AudioBufferList, AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID,
    AudioDeviceStart, AudioDeviceStop, AudioObjectId, IoProcId, OsStatus, nominal_sample_rate,
};

/// Readings kept for the main thread: 1.6 s at one reading per 25 ms.
const RING: usize = 64;
const BLOCK_SECONDS: f64 = 0.025;

/// What the audio thread shares with the meter.
struct Shared {
    /// Samples in one 25 ms reading.
    block: u32,
    /// Running sum of squares and sample count of the current block. Only the audio thread
    /// writes these.
    sum: AtomicU64,
    count: AtomicU32,
    /// RMS readings as `f32` bits, and how many have been written in total.
    readings: [AtomicU32; RING],
    written: AtomicUsize,
}

impl Shared {
    fn new(block: u32) -> Self {
        Self {
            block: block.max(1),
            sum: AtomicU64::new(0f64.to_bits()),
            count: AtomicU32::new(0),
            readings: std::array::from_fn(|_| AtomicU32::new(0)),
            written: AtomicUsize::new(0),
        }
    }

    /// Adds one frame's mean-squared amplitude on the audio thread, finishing a reading every
    /// `block` frames.
    fn push_frame_energy(&self, sum: &mut f64, count: &mut u32, frame_energy: f64) {
        *sum += frame_energy;
        *count += 1;
        if *count >= self.block {
            let rms = (*sum / f64::from(*count)).sqrt() as f32;
            let written = self.written.load(Ordering::Relaxed);
            self.readings[written % RING].store(rms.to_bits(), Ordering::Relaxed);
            self.written.store(written.wrapping_add(1), Ordering::Release);
            *sum = 0.0;
            *count = 0;
        }
    }

    /// Adds mono samples on the audio thread, finishing a reading every `block` frames.
    #[cfg(test)]
    fn add(&self, samples: &[f32]) {
        let mut sum = f64::from_bits(self.sum.load(Ordering::Relaxed));
        let mut count = self.count.load(Ordering::Relaxed);
        for sample in samples {
            let sample = f64::from(*sample);
            self.push_frame_energy(&mut sum, &mut count, sample * sample);
        }
        self.sum.store(sum.to_bits(), Ordering::Relaxed);
        self.count.store(count, Ordering::Relaxed);
    }
}

/// Why a meter could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterError {
    CreateFailed(OsStatus),
    StartFailed(OsStatus),
}

/// A running input meter on one device. Dropping it closes the microphone.
pub struct MicMeter {
    device: AudioObjectId,
    proc_id: IoProcId,
    shared: Arc<Shared>,
    read: usize,
}

extern "C" fn io_proc(
    _device: AudioObjectId,
    _now: *const c_void,
    input: *const AudioBufferList,
    _input_time: *const c_void,
    _output: *mut AudioBufferList,
    _output_time: *const c_void,
    client: *mut c_void,
) -> OsStatus {
    // SAFETY: `client` is the `Shared` the meter keeps alive until this proc is destroyed.
    let Some(shared) = (unsafe { client.cast::<Shared>().as_ref() }) else {
        return 0;
    };
    // SAFETY: CoreAudio passes a valid buffer list, or null, for the length of the call.
    let Some(list) = (unsafe { input.as_ref() }) else {
        return 0;
    };
    let first = (&raw const list.buffers).cast::<AudioBuffer>();
    let buf_count = list.count as usize;
    let mut max_frames = 0usize;
    for index in 0..buf_count {
        // SAFETY: the list holds `count` buffers one after another, starting at `buffers`.
        let buffer = unsafe { first.add(index) };
        // SAFETY: `buffer` points at one of those buffers.
        let buffer = unsafe { &*buffer };
        if buffer.data.is_null() {
            continue;
        }
        let channels = (buffer.channels as usize).max(1);
        let frames = (buffer.byte_size as usize / size_of::<f32>()) / channels;
        max_frames = max_frames.max(frames);
    }
    if max_frames == 0 {
        return 0;
    }

    let mut sum = f64::from_bits(shared.sum.load(Ordering::Relaxed));
    let mut count = shared.count.load(Ordering::Relaxed);
    for frame in 0..max_frames {
        let mut frame_sum = 0.0f64;
        let mut frame_channels = 0usize;
        for index in 0..buf_count {
            // SAFETY: the list holds `count` buffers one after another, starting at `buffers`.
            let buffer = unsafe { first.add(index) };
            // SAFETY: `buffer` points at one of those buffers.
            let buffer = unsafe { &*buffer };
            if buffer.data.is_null() {
                continue;
            }
            let channels = (buffer.channels as usize).max(1);
            let sample_count = buffer.byte_size as usize / size_of::<f32>();
            let offset = frame.saturating_mul(channels);
            if offset.saturating_add(channels) > sample_count {
                continue;
            }
            // SAFETY: an IOProc's input is 32-bit float samples, `byte_size` bytes of them, valid
            // for the length of the call.
            let samples =
                unsafe { std::slice::from_raw_parts(buffer.data.cast::<f32>(), sample_count) };
            for sample in &samples[offset..offset + channels] {
                let sample = f64::from(*sample);
                frame_sum += sample * sample;
            }
            frame_channels += channels;
        }
        if frame_channels > 0 {
            shared.push_frame_energy(&mut sum, &mut count, frame_sum / frame_channels as f64);
        }
    }
    shared.sum.store(sum.to_bits(), Ordering::Relaxed);
    shared.count.store(count, Ordering::Relaxed);
    0
}

impl MicMeter {
    /// Opens `device` for input and starts measuring.
    pub fn start(device: AudioObjectId) -> Result<Self, MeterError> {
        let rate = nominal_sample_rate(device).unwrap_or(48_000.0);
        let shared = Arc::new(Shared::new((rate * BLOCK_SECONDS).round() as u32));
        let mut proc_id: IoProcId = None;
        let client = Arc::as_ptr(&shared).cast_mut().cast::<c_void>();
        // SAFETY: `client` stays valid while the proc exists: the meter owns `shared` and
        // destroys the proc before dropping it.
        let status = unsafe { AudioDeviceCreateIOProcID(device, io_proc, client, &mut proc_id) };
        if status != 0 || proc_id.is_none() {
            return Err(MeterError::CreateFailed(status));
        }
        let meter = Self {
            device,
            proc_id,
            shared,
            read: 0,
        };
        // SAFETY: `proc_id` was just created on this device.
        let status = unsafe { AudioDeviceStart(device, proc_id) };
        if status != 0 {
            // Dropping the meter destroys the proc.
            return Err(MeterError::StartFailed(status));
        }
        Ok(meter)
    }

    pub fn device(&self) -> AudioObjectId { self.device }

    /// Hands each RMS reading finished since the last call, oldest first. Readings older than
    /// the ring are skipped.
    pub fn drain(&mut self, mut reading: impl FnMut(f64)) {
        let written = self.shared.written.load(Ordering::Acquire);
        let start = self.read.max(written.saturating_sub(RING));
        for index in start..written {
            let bits = self.shared.readings[index % RING].load(Ordering::Relaxed);
            reading(f64::from(f32::from_bits(bits)));
        }
        self.read = written;
    }
}

impl Drop for MicMeter {
    fn drop(&mut self) {
        // SAFETY: the proc belongs to this device; stopping it twice is harmless.
        unsafe { AudioDeviceStop(self.device, self.proc_id) };
        // SAFETY: after this returns CoreAudio no longer calls the proc, so `shared` can go.
        unsafe { AudioDeviceDestroyIOProcID(self.device, self.proc_id) };
    }
}

/// Whether the app may use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Allowed,
    Refused,
    /// macOS has not asked yet.
    NotAsked,
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

fn capture_device_class() -> Option<&'static AnyClass> { AnyClass::get(c"AVCaptureDevice") }

/// The microphone permission, as macOS has it now.
pub fn microphone_access() -> MicrophoneAccess {
    let Some(class) = capture_device_class() else {
        return MicrophoneAccess::Refused;
    };
    // SAFETY: a constant AVFoundation exports.
    let media = unsafe { AVMediaTypeAudio };
    // SAFETY: `authorizationStatusForMediaType:` takes an AVMediaType and returns an
    // AVAuthorizationStatus (NSInteger).
    let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: media] };
    match status {
        3 => MicrophoneAccess::Allowed,
        0 => MicrophoneAccess::NotAsked,
        _ => MicrophoneAccess::Refused,
    }
}

/// Asks macOS for the microphone; `done` runs on some queue with the answer.
pub fn request_microphone_access(done: impl Fn(bool) + 'static) {
    let Some(class) = capture_device_class() else {
        done(false);
        return;
    };
    // SAFETY: a constant AVFoundation exports.
    let media = unsafe { AVMediaTypeAudio };
    let block = RcBlock::new(move |granted: Bool| done(granted.as_bool()));
    // SAFETY: `requestAccessForMediaType:completionHandler:` takes an AVMediaType and a
    // block taking a BOOL; AVFoundation copies the block.
    let () =
        unsafe { msg_send![class, requestAccessForMediaType: media, completionHandler: &*block] };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_rms_reading_per_block_of_samples() {
        let shared = Shared::new(4);
        shared.add(&[0.5, -0.5, 0.5]);
        assert_eq!(shared.written.load(Ordering::Relaxed), 0);
        shared.add(&[-0.5, 1.0, 1.0, 1.0, 1.0, 0.0]);
        assert_eq!(shared.written.load(Ordering::Relaxed), 2);
        let reading = |i: usize| f32::from_bits(shared.readings[i].load(Ordering::Relaxed));
        assert!((reading(0) - 0.5).abs() < 1e-6);
        assert!((reading(1) - 1.0).abs() < 1e-6);
        assert_eq!(shared.count.load(Ordering::Relaxed), 1);
    }

    /// Runs the IOProc once on `streams`, each interleaved with `channels`.
    fn callback(shared: &Shared, channels: u32, streams: &mut [Vec<f32>]) {
        // A buffer list is a count, then (after padding) one 16-byte buffer per stream.
        let mut list = vec![0u64; 1 + 2 * streams.len()];
        let buffers = list.as_mut_ptr().wrapping_add(1).cast::<AudioBuffer>();
        for (index, samples) in streams.iter_mut().enumerate() {
            let buffer = AudioBuffer {
                channels,
                byte_size: size_of_val(samples.as_slice()) as u32,
                data: samples.as_mut_ptr().cast(),
            };
            // SAFETY: `list` has room for one buffer per stream after its count.
            let slot = unsafe { buffers.add(index) };
            // SAFETY: `slot` points to a buffer entry inside `list`.
            unsafe { slot.write(buffer) };
        }
        // SAFETY: the count is the first field, and nothing else refers to `list`.
        unsafe { list.as_mut_ptr().cast::<u32>().write(streams.len() as u32) };
        let client = std::ptr::from_ref(shared).cast_mut().cast::<c_void>();
        let null = std::ptr::null();
        io_proc(
            0,
            null,
            list.as_ptr().cast(),
            null,
            std::ptr::null_mut(),
            null,
            client,
        );
    }

    fn readings(shared: &Shared) -> Vec<f32> {
        let written = shared.written.load(Ordering::Relaxed);
        (0..written.min(RING))
            .map(|i| f32::from_bits(shared.readings[i].load(Ordering::Relaxed)))
            .collect()
    }

    /// The block `MicMeter::start` picks at 48 kHz.
    fn at_48_khz() -> Shared { Shared::new((48_000.0 * BLOCK_SECONDS).round() as u32) }

    #[test]
    fn a_stereo_microphone_gives_one_reading_per_25_ms() {
        let shared = at_48_khz();
        // One second: 100 callbacks of 480 stereo frames.
        for _ in 0..100 {
            callback(&shared, 2, &mut [vec![0.1; 960]]);
        }
        assert_eq!(shared.written.load(Ordering::Relaxed), 40);
    }

    #[test]
    fn a_steady_tone_on_one_of_several_streams_reads_steadily() {
        let shared = at_48_khz();
        // Eight one-channel streams of 512 frames; a steady voice on the first only.
        for _ in 0..8 {
            let mut streams = vec![vec![0.0; 512]; 8];
            streams[0] = vec![0.3; 512];
            callback(&shared, 1, &mut streams);
        }
        let all = readings(&shared);
        let low = all.iter().copied().fold(f32::MAX, f32::min);
        let high = all.iter().copied().fold(0.0, f32::max);
        assert!(low > 0.8 * high, "a steady tone read as {low}..{high}: {all:?}");
    }

    #[test]
    fn interleaved_stereo_with_signal_on_one_channel_reads_steadily() {
        let shared = at_48_khz();
        // 10 callbacks of 480 stereo frames (4800 frames = 4 readings): left = 0.4, right = 0.0.
        let mut frame_buf = Vec::with_capacity(960);
        for _ in 0..480 {
            frame_buf.push(0.4);
            frame_buf.push(0.0);
        }
        for _ in 0..10 {
            let copy = frame_buf.clone();
            callback(&shared, 2, &mut [copy]);
        }
        let all = readings(&shared);
        assert_eq!(all.len(), 4);
        let expected = (0.4f32 * 0.4 / 2.0).sqrt();
        for r in all {
            assert!((r - expected).abs() < 1e-5, "got {r}, expected {expected}");
        }
    }
}
