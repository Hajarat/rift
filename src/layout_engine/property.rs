//! Random layout operation sequences: fuzz target 4 and its fixed-seed property test
//! (foundation spec, appendix C). The bytes drive adds, removes, moves, resizes, focus
//! moves and layout switches on the kept layouts. No sequence may panic, and after every
//! operation each tiled frame must stay on the screen.

use std::fmt;

use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use crate::actor::app::WindowId;
use crate::common::collections::HashMap;
use crate::common::config::{
    GapSettings, MasterStackSettings, ScrollingLayoutSettings, StackLineReserve,
    WindowInsertionPoint,
};
use crate::layout_engine::systems::{Focus, LayoutEdit, LayoutSystem, WindowChange, WindowQuery};
use crate::layout_engine::{
    BspLayoutSystem, Direction, LayoutId, LayoutSystemKind, MasterStackLayoutSystem,
    ResizeOrientation, ScrollingLayoutSystem,
};

const MAX_OPERATIONS: usize = 96;
const MAX_WINDOWS: usize = 24;
/// Frames are rounded to whole points, so allow for that.
const TOLERANCE: f64 = 1.0;

/// Screens of the shapes and positions real displays have, including one left of
/// the main display and one in portrait.
const SCREENS: [(f64, f64, f64, f64); 4] = [
    (0.0, 25.0, 1440.0, 875.0),
    (-1920.0, 0.0, 1920.0, 1080.0),
    (0.0, 0.0, 1080.0, 1920.0),
    (2560.0, 38.0, 3008.0, 1654.0),
];

/// The layouts Kerf keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bsp,
    MasterStack,
    Scrolling,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Bsp, Kind::MasterStack, Kind::Scrolling];

    fn system(self) -> LayoutSystemKind {
        match self {
            Kind::Bsp => {
                LayoutSystemKind::Bsp(BspLayoutSystem::new(WindowInsertionPoint::default()))
            }
            Kind::MasterStack => LayoutSystemKind::MasterStack(MasterStackLayoutSystem::new(
                MasterStackSettings::default(),
            )),
            Kind::Scrolling => LayoutSystemKind::Scrolling(ScrollingLayoutSystem::new(
                &ScrollingLayoutSettings::default(),
            )),
        }
    }
}

/// A frame the layout put where it must not be, with the operations that led there.
#[derive(Debug)]
pub struct Violation {
    pub kind: Kind,
    pub window: WindowId,
    pub frame: CGRect,
    pub screen: CGRect,
    pub operations: Vec<String>,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} put {:?} at {:?}, off the screen {:?}, after {:?}",
            self.kind, self.window, self.frame, self.screen, self.operations
        )
    }
}

/// Reads the input a byte at a time; past the end every byte reads as 0.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn next(&mut self) -> u8 {
        let Some((&first, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        first
    }

    fn is_empty(&self) -> bool { self.0.is_empty() }

    fn direction(&mut self) -> Direction {
        match self.next() % 4 {
            0 => Direction::Left,
            1 => Direction::Right,
            2 => Direction::Up,
            _ => Direction::Down,
        }
    }
}

struct Harness {
    kind: Kind,
    system: LayoutSystemKind,
    layout: LayoutId,
    windows: Vec<WindowId>,
    next_window: u32,
    screen: CGRect,
    gaps: GapSettings,
    operations: Vec<String>,
}

impl Harness {
    fn new(kind: Kind, screen: CGRect) -> Self {
        let mut system = kind.system();
        let layout = system.create_layout();
        Self {
            kind,
            system,
            layout,
            windows: Vec::new(),
            next_window: 1,
            screen,
            gaps: GapSettings::default(),
            operations: Vec::new(),
        }
    }

    fn pick(&self, bytes: &mut Bytes<'_>) -> Option<WindowId> {
        let index = usize::from(bytes.next());
        (!self.windows.is_empty()).then(|| self.windows[index % self.windows.len()])
    }

    fn select(&mut self, window: WindowId) {
        let _ = self.system.focus(self.layout, Focus::Select(window));
    }

    fn step(&mut self, bytes: &mut Bytes<'_>) {
        match bytes.next() % 7 {
            0 | 1 if self.windows.len() < MAX_WINDOWS => {
                let window = WindowId::new(1 + i32::from(bytes.next() % 3), self.next_window);
                self.next_window += 1;
                let direction = (bytes.next() % 2 == 0).then(|| bytes.direction());
                self.operations.push(format!("add {window:?} {direction:?}"));
                self.system.update(WindowChange::Add(self.layout, window, direction));
                self.windows.push(window);
            }
            2 => {
                let Some(window) = self.pick(bytes) else { return };
                let rebalance = bytes.next() % 2 == 0;
                self.operations.push(format!("remove {window:?} rebalance={rebalance}"));
                self.system.update(if rebalance {
                    WindowChange::RemoveAndRebalance(window)
                } else {
                    WindowChange::Remove(window)
                });
                self.windows.retain(|w| *w != window);
            }
            3 => {
                let Some(window) = self.pick(bytes) else { return };
                let direction = bytes.direction();
                self.operations.push(format!("move {window:?} {direction:?}"));
                self.select(window);
                let _ = self.system.edit(self.layout, LayoutEdit::Move {
                    direction,
                    has_display_neighbor: false,
                });
            }
            4 => {
                let Some(window) = self.pick(bytes) else { return };
                let amount = (f64::from(bytes.next()) - 128.0) / 128.0;
                let orientation = match bytes.next() % 3 {
                    0 => ResizeOrientation::Horizontal,
                    1 => ResizeOrientation::Vertical,
                    _ => ResizeOrientation::Smart,
                };
                self.operations.push(format!("resize {window:?} {amount} {orientation:?}"));
                self.select(window);
                let _ = self.system.edit(self.layout, LayoutEdit::Resize { amount, orientation });
            }
            5 => {
                let direction = bytes.direction();
                self.operations.push(format!("focus {direction:?}"));
                let _ = self.system.focus(self.layout, Focus::Direction(direction));
            }
            _ => {
                let kind = Kind::ALL[usize::from(bytes.next()) % Kind::ALL.len()];
                self.operations.push(format!("switch to {kind:?}"));
                // As the engine does on a layout change: the windows move, in order,
                // into a fresh layout of the new kind.
                let windows = self.system.windows(self.layout, WindowQuery::All);
                self.kind = kind;
                self.system = kind.system();
                self.layout = self.system.create_layout();
                for window in windows {
                    self.system.update(WindowChange::Add(self.layout, window, None));
                }
            }
        }
    }

    fn check(&mut self) -> Result<(), Violation> {
        let constraints = HashMap::default();
        self.system.prepare_layout(self.layout, self.screen, &constraints, &self.gaps);
        let frames = self.system.calculate_layout(
            self.layout,
            self.screen,
            0.0,
            &constraints,
            &self.gaps,
            StackLineReserve::default(),
        );
        for (window, frame) in frames {
            if !on_screen(self.kind, frame, self.screen) {
                return Err(Violation {
                    kind: self.kind,
                    window,
                    frame,
                    screen: self.screen,
                    operations: std::mem::take(&mut self.operations),
                });
            }
        }
        Ok(())
    }
}

/// bsp and master_stack keep every tile inside the screen. scrolling parks columns
/// outside the view at the screen's edge with a sliver showing, so its tiles only
/// have to stay within the screen's height and touch it horizontally.
fn on_screen(kind: Kind, frame: CGRect, screen: CGRect) -> bool {
    let finite = [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ]
    .iter()
    .all(|value| value.is_finite());
    if !finite || frame.size.width < 0.0 || frame.size.height < 0.0 {
        return false;
    }
    let vertical = frame.origin.y >= screen.origin.y - TOLERANCE
        && frame.origin.y + frame.size.height <= screen.origin.y + screen.size.height + TOLERANCE;
    let left = screen.origin.x - TOLERANCE;
    let right = screen.origin.x + screen.size.width + TOLERANCE;
    let horizontal = match kind {
        Kind::Scrolling => frame.origin.x + frame.size.width >= left && frame.origin.x <= right,
        Kind::Bsp | Kind::MasterStack => {
            frame.origin.x >= left && frame.origin.x + frame.size.width <= right
        }
    };
    vertical && horizontal
}

/// Runs one sequence of operations described by `data`.
pub fn run(data: &[u8]) -> Result<(), Violation> {
    let mut bytes = Bytes(data);
    let kind = Kind::ALL[usize::from(bytes.next()) % Kind::ALL.len()];
    let (x, y, width, height) = SCREENS[usize::from(bytes.next()) % SCREENS.len()];
    let screen = CGRect::new(CGPoint::new(x, y), CGSize::new(width, height));
    let mut harness = Harness::new(kind, screen);
    for _ in 0..MAX_OPERATIONS {
        if bytes.is_empty() {
            break;
        }
        harness.step(&mut bytes);
        harness.check()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64*, so the sequences are the same on every run and machine.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
    }

    #[test]
    fn random_operation_sequences_keep_frames_on_screen() {
        let mut rng = Rng(0x6b65_7266_6761_7465);
        for case in 0..400 {
            let len = 2 + (rng.next() % 300) as usize;
            let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            if let Err(violation) = run(&data) {
                panic!("case {case} ({data:?}): {violation}");
            }
        }
    }

    #[test]
    fn every_layout_is_reached() {
        for (index, kind) in Kind::ALL.iter().enumerate() {
            // Two adds, a move, a resize and a switch back to the same kind.
            let data = [
                index as u8,
                0,
                0,
                0,
                1,
                0,
                0,
                1,
                3,
                0,
                1,
                4,
                1,
                200,
                0,
                6,
                index as u8,
            ];
            assert!(run(&data).is_ok(), "{kind:?}");
        }
    }
}
