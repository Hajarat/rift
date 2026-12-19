//! The dictation glow's look and motion, as pure functions: its shape for a loudness, each
//! microphone's calibration, smoothing, the steady pulse and the fades. The panel that draws it
//! is `sys::overlay_panel::GlowPanel`; the overlay actor decides where it goes.

use std::f64::consts::PI;

use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use crate::common::config::RgbaColor;

/// Levels below this many dB are digital silence (a muted mic): they teach calibration nothing.
const SILENCE_DB: f64 = -110.0;
/// Frames per second the smoothing factors are defined at.
const SMOOTHING_RATE: f64 = 60.0;
const SMOOTH_UP: f64 = 0.35;
const SMOOTH_DOWN: f64 = 0.10;
pub const FADE_IN_SECONDS: f64 = 0.2;
pub const FADE_OUT_SECONDS: f64 = 0.35;
const PULSE_LOW: f64 = 0.15;
const PULSE_HIGH: f64 = 0.5;
const PULSE_PERIOD_SECONDS: f64 = 2.0;
/// Corner radius the glow is clipped to when macOS does not report the window's: ordinary
/// windows use 16 (probe 2).
pub const FALLBACK_CLIP_RADIUS: f64 = 16.0;

/// Converts a block's RMS amplitude (0 to 1) to decibels.
pub fn db_from_rms(rms: f64) -> f64 { 20.0 * rms.max(1e-6).log10() }

/// One microphone's learned quiet floor and loud peak, in dB. Kept in memory per microphone
/// until the app quits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicCalibration {
    pub floor: f64,
    pub peak: f64,
}

impl Default for MicCalibration {
    fn default() -> Self { Self { floor: -60.0, peak: -32.0 } }
}

impl MicCalibration {
    /// Learns from one reading and returns its level, 0 (quiet) to 1 (loud).
    pub fn level(&mut self, db: f64) -> f64 {
        if db.is_finite() && db > SILENCE_DB {
            if db < self.floor {
                // A quieter room: follow at once.
                self.floor = db;
            } else if db < self.floor + 6.0 {
                // Drift only in pauses, so speech never lifts the floor.
                self.floor += (db - self.floor) * 0.01;
            }
            self.floor = self.floor.clamp(-90.0, -30.0);
            if db > self.peak {
                self.peak = db;
            } else {
                self.peak -= 0.025;
            }
            self.peak = self.peak.max(self.floor + 25.0);
        }
        if !db.is_finite() {
            return 0.0;
        }
        ((db - self.floor - 5.0) / (self.peak - self.floor - 8.0)).clamp(0.0, 1.0)
    }
}

/// The steady pulse used without a microphone reading: 0.15 to 0.5 and back every 2 seconds.
pub fn pulse_level(seconds: f64) -> f64 {
    let middle = (PULSE_LOW + PULSE_HIGH) / 2.0;
    let swing = (PULSE_HIGH - PULSE_LOW) / 2.0;
    middle - swing * (2.0 * PI * seconds / PULSE_PERIOD_SECONDS).cos()
}

/// The glow's shown level and opacity, stepped once per frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlowMotion {
    /// Smoothed loudness, 0 to 1.
    pub level: f64,
    /// Fade, 0 (gone) to 1 (fully shown).
    pub fade: f64,
}

impl GlowMotion {
    /// Moves towards `target` (eased: quick up, slow down) and fades in or out, over `dt`
    /// seconds. A change of direction during a fade reverses it from where it is.
    pub fn step(&mut self, target: f64, shown: bool, dt: f64) {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.25)
        } else {
            0.0
        };
        let target = if target.is_finite() {
            target.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let factor = if target > self.level {
            SMOOTH_UP
        } else {
            SMOOTH_DOWN
        };
        let eased = 1.0 - (1.0 - factor).powf(dt * SMOOTHING_RATE);
        self.level += (target - self.level) * eased;
        self.fade = if shown {
            (self.fade + dt / FADE_IN_SECONDS).min(1.0)
        } else {
            (self.fade - dt / FADE_OUT_SECONDS).max(0.0)
        };
    }

    /// Whether anything is left to draw.
    pub fn is_visible(&self) -> bool { self.fade > 0.0 }
}

/// One coloured part of the glow, in layer coordinates with the origin at the bottom left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlowPart {
    pub frame: CGRect,
    /// Colour at the window's left or bottom edge side of the part.
    pub start: RgbaColor,
    pub end: RgbaColor,
}

/// Everything the panel draws for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlowShape {
    /// Along the bottom edge; colour runs left to right and fades upwards.
    pub bottom: GlowPart,
    /// Up the left edge; fades upwards and inwards.
    pub left: GlowPart,
    /// Up the right edge; fades upwards and inwards.
    pub right: GlowPart,
}

/// Mixes a colour towards white by `t` (0 to 1).
fn hot(color: RgbaColor, t: f64) -> RgbaColor {
    RgbaColor {
        r: color.r + (1.0 - color.r) * t,
        g: color.g + (1.0 - color.g) * t,
        b: color.b + (1.0 - color.b) * t,
        a: color.a,
    }
}

fn with_alpha(color: RgbaColor, alpha: f64) -> RgbaColor {
    RgbaColor { a: color.a * alpha, ..color }
}

impl GlowShape {
    /// The glow over an area of `size` at loudness `level` (0 to 1), in the border colours.
    /// `None` for an empty area.
    pub fn compute(size: CGSize, level: f64, left: RgbaColor, right: RgbaColor) -> Option<Self> {
        let (w, h) = (size.width, size.height);
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return None;
        }
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Quiet: a low, dim mist. Loud: it climbs the window and turns hotter.
        let rise = 0.35 + 0.85 * level;
        let alpha = 0.25 + 0.75 * level;
        let left = with_alpha(hot(left, 0.35 * level), alpha);
        let right = with_alpha(hot(right, 0.35 * level), alpha);
        let band = ((h * 0.18).clamp(80.0, 240.0) * rise).min(h);
        let side = (w * 0.05).clamp(30.0, 90.0).min(w / 2.0);
        let zone = ((h * 0.4).clamp(120.0, 560.0) * rise).min(h);
        let rect = |x: f64, width: f64, height: f64| {
            CGRect::new(CGPoint::new(x, 0.0), CGSize::new(width, height))
        };
        Some(Self {
            bottom: GlowPart {
                frame: rect(0.0, w, band),
                start: left,
                end: right,
            },
            left: GlowPart {
                frame: rect(0.0, side, zone),
                start: left,
                end: with_alpha(left, 0.0),
            },
            right: GlowPart {
                frame: rect(w - side, side, zone),
                start: right,
                end: with_alpha(right, 0.0),
            },
        })
    }
}

/// Opacity stops of the quadratic falloff from an edge (1) to the far side (0), as
/// `(location, alpha)` pairs.
pub fn falloff_stops() -> [(f64, f64); 9] {
    let mut stops = [(0.0, 0.0); 9];
    for (i, stop) in stops.iter_mut().enumerate() {
        let t = i as f64 / 8.0;
        *stop = (t, (1.0 - t) * (1.0 - t));
    }
    stops
}

#[cfg(test)]
mod tests {
    use super::*;

    const CYAN: RgbaColor = RgbaColor {
        r: 0x14 as f64 / 255.0,
        g: 0xa9 as f64 / 255.0,
        b: 0xde as f64 / 255.0,
        a: 1.0,
    };
    const MAGENTA: RgbaColor = RgbaColor {
        r: 0xdc as f64 / 255.0,
        g: 0x41 as f64 / 255.0,
        b: 0xe3 as f64 / 255.0,
        a: 1.0,
    };

    fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-9 }

    #[test]
    fn calibration_starts_at_minus_60_and_minus_32_and_maps_between_them() {
        let mut cal = MicCalibration::default();
        // Exact digital silence teaches nothing and reads as quiet.
        assert_eq!(cal.level(-120.0), 0.0);
        assert_eq!(cal, MicCalibration::default());
        // (dB − floor − 5) / (peak − floor − 8) with floor −60, peak −32: −45 dB is the middle.
        let mut fresh = MicCalibration::default();
        let middle = fresh.level(-45.0);
        assert!((middle - 0.5).abs() < 0.01, "{middle}");
        assert!(close(fresh.peak, -32.025));
    }

    #[test]
    fn floor_drops_at_once_and_drifts_one_percent_only_within_6_db() {
        let mut cal = MicCalibration::default();
        cal.level(-70.0);
        assert!(close(cal.floor, -70.0));
        cal.level(-66.0);
        assert!(close(cal.floor, -70.0 + 4.0 * 0.01));
        let before = cal.floor;
        cal.level(-50.0); // speech: more than 6 dB above the floor
        assert!(close(cal.floor, before));
        // Clamped to −90 to −30.
        cal.level(-105.0);
        assert!(close(cal.floor, -90.0));
    }

    #[test]
    fn peak_rises_at_once_falls_slowly_and_stays_25_above_the_floor() {
        let mut cal = MicCalibration::default();
        cal.level(-10.0);
        assert!(close(cal.peak, -10.0));
        for _ in 0..40 {
            cal.level(-60.0);
        }
        assert!(close(cal.peak, -10.0 - 40.0 * 0.025));
        let mut quiet = MicCalibration { floor: -40.0, peak: -20.0 };
        quiet.level(-39.0);
        assert!(quiet.peak >= quiet.floor + 25.0 - 1e-9);
    }

    #[test]
    fn recorded_levels_from_two_mics_settle_into_the_same_range() {
        // A loud mic and one 20 dB quieter, each alternating pauses and speech.
        for offset in [0.0, -20.0] {
            let mut cal = MicCalibration::default();
            let mut last_pause = 0.0;
            let mut last_speech = 0.0;
            for i in 0..2000 {
                let speaking = (i / 40) % 2 == 1;
                let db = if speaking { -20.0 } else { -55.0 } + offset;
                let level = cal.level(db);
                if speaking {
                    last_speech = level;
                } else {
                    last_pause = level;
                }
            }
            assert!(last_pause < 0.1, "offset {offset}: pause {last_pause}");
            assert!(last_speech > 0.8, "offset {offset}: speech {last_speech}");
        }
    }

    #[test]
    fn smoothing_takes_035_up_and_010_down_per_60hz_frame() {
        let mut motion = GlowMotion::default();
        motion.step(1.0, true, 1.0 / 60.0);
        assert!(close(motion.level, 0.35));
        let mut falling = GlowMotion { level: 1.0, fade: 1.0 };
        falling.step(0.0, true, 1.0 / 60.0);
        assert!(close(falling.level, 0.9));
        // Two half frames equal one frame.
        let mut halves = GlowMotion::default();
        halves.step(1.0, true, 1.0 / 120.0);
        halves.step(1.0, true, 1.0 / 120.0);
        assert!(close(halves.level, 0.35));
    }

    #[test]
    fn fades_in_over_02_s_out_over_035_s_and_reverse_midway() {
        let mut motion = GlowMotion::default();
        motion.step(0.0, true, 0.1);
        assert!(close(motion.fade, 0.5));
        motion.step(0.0, true, 0.1);
        assert!(close(motion.fade, 1.0));
        motion.step(0.0, false, 0.175);
        assert!(close(motion.fade, 0.5));
        // A restart during the fade-out turns it round from where it is.
        motion.step(0.0, true, 0.05);
        assert!(close(motion.fade, 0.75));
        // One step covers at most 0.25 s, so a stalled frame cannot skip the fade.
        motion.step(0.0, false, 1.0);
        assert!(close(motion.fade, 0.75 - 0.25 / 0.35));
        motion.step(0.0, false, 0.25);
        assert_eq!(motion.fade, 0.0);
        assert!(!motion.is_visible());
    }

    #[test]
    fn the_pulse_breathes_between_015_and_05_every_2_seconds() {
        assert!(close(pulse_level(0.0), 0.15));
        assert!(close(pulse_level(1.0), 0.5));
        assert!(close(pulse_level(2.0), 0.15));
        for i in 0..200 {
            let level = pulse_level(f64::from(i) * 0.01);
            assert!((0.15 - 1e-9..=0.5 + 1e-9).contains(&level));
        }
    }

    #[test]
    fn shape_follows_the_spec_for_quiet_and_loud() {
        let size = CGSize::new(1000.0, 800.0);
        let quiet = GlowShape::compute(size, 0.0, CYAN, MAGENTA).unwrap();
        // Bottom band: clamp(18% of 800, 80, 240) = 144, times rise 0.35.
        assert!(close(quiet.bottom.frame.size.height, 144.0 * 0.35));
        assert!(close(quiet.bottom.frame.size.width, 1000.0));
        // Sides: clamp(5% of 1000, 30, 90) = 50 wide, clamp(40% of 800, 120, 560) = 320 · rise.
        assert!(close(quiet.left.frame.size.width, 50.0));
        assert!(close(quiet.left.frame.size.height, 320.0 * 0.35));
        assert!(close(quiet.right.frame.origin.x, 950.0));
        assert!(close(quiet.bottom.start.a, 0.25));
        assert_eq!(quiet.bottom.start.r, CYAN.r);

        let loud = GlowShape::compute(size, 1.0, CYAN, MAGENTA).unwrap();
        assert!(close(loud.bottom.frame.size.height, 144.0 * 1.2));
        assert!(close(loud.bottom.start.a, 1.0));
        // 35% of the way to white.
        assert!(close(loud.bottom.end.g, MAGENTA.g + (1.0 - MAGENTA.g) * 0.35));
    }

    #[test]
    fn shape_stays_inside_small_areas_and_refuses_empty_ones() {
        let tiny = GlowShape::compute(CGSize::new(40.0, 50.0), 1.0, CYAN, MAGENTA).unwrap();
        assert!(tiny.bottom.frame.size.height <= 50.0);
        assert!(tiny.left.frame.size.height <= 50.0);
        assert!(tiny.left.frame.size.width <= 20.0);
        assert!(GlowShape::compute(CGSize::new(0.0, 50.0), 1.0, CYAN, MAGENTA).is_none());
        assert!(GlowShape::compute(CGSize::new(f64::NAN, 50.0), 1.0, CYAN, MAGENTA).is_none());
    }

    #[test]
    fn falloff_is_quadratic_from_the_edge() {
        let stops = falloff_stops();
        assert_eq!(stops[0], (0.0, 1.0));
        assert_eq!(stops[8], (1.0, 0.0));
        assert!(close(stops[4].1, 0.25));
    }

    #[test]
    fn side_strips_fade_to_zero_at_the_top_at_every_level() {
        let size = CGSize::new(1000.0, 800.0);
        for level in [0.0, 0.5, 1.0] {
            let shape = GlowShape::compute(size, level, CYAN, MAGENTA).unwrap();
            assert!(shape.left.start.a > 0.0, "level {level}: left bottom opaque");
            assert_eq!(shape.left.end.a, 0.0, "level {level}: left top must reach 0");
            assert!(shape.right.start.a > 0.0, "level {level}: right bottom opaque");
            assert_eq!(shape.right.end.a, 0.0, "level {level}: right top must reach 0");
        }
        // The bottom band's top edge and both side strips' inner edges fade via falloff_stops.
        assert_eq!(falloff_stops().last().copied(), Some((1.0, 0.0)));
    }
}
