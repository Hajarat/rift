use std::cell::RefCell;
use std::rc::Rc;

use Kind::{FullScreen, User};
use test_log::test;

use super::*;

/// A Mac whose Mission Control does what macOS's does, unless told otherwise.
struct World {
    screens: Vec<&'static str>,
    spaces: Vec<(u64, Kind)>,
    shown: u64,
    separate: bool,
    /// Whether Mission Control opens when asked, and the user has it open already.
    opens: bool,
    open: bool,
    /// Buttons in the row beyond the desktops there are.
    extra_buttons: usize,
    row_found: bool,
    refuses: Vec<u64>,
    /// Screens that are there once this many desktops have closed.
    screens_after_closes: Option<(usize, Vec<&'static str>)>,
    closed: Vec<u64>,
    toggles: usize,
}

struct Fake(Rc<RefCell<World>>);

impl Mac for Fake {
    type Button = Option<u64>;

    fn screens(&mut self) -> Vec<String> {
        self.0.borrow().screens.iter().map(|uuid| uuid.to_string()).collect()
    }

    fn separate_spaces(&mut self) -> bool { self.0.borrow().separate }

    fn spaces(&mut self, _screen: &str) -> Vec<(SpaceId, Kind)> {
        self.0
            .borrow()
            .spaces
            .iter()
            .map(|&(id, kind)| (SpaceId::new(id), kind))
            .collect()
    }

    fn shown(&mut self, _screen: &str) -> Option<SpaceId> {
        Some(SpaceId::new(self.0.borrow().shown))
    }

    fn row(&mut self) -> Option<Vec<Option<u64>>> {
        let world = self.0.borrow();
        (world.open && world.row_found).then(|| {
            let buttons = world.spaces.iter().map(|&(id, _)| Some(id));
            buttons.chain(std::iter::repeat_n(None, world.extra_buttons)).collect()
        })
    }

    fn toggle(&mut self) {
        let mut world = self.0.borrow_mut();
        world.toggles += 1;
        world.open = !world.open && world.opens;
    }

    fn is_open(&mut self) -> bool { self.0.borrow().open }

    fn close(&mut self, button: &Option<u64>) -> bool {
        let mut world = self.0.borrow_mut();
        assert!(world.open, "Mission Control must be open to close a desktop");
        let space = button.expect("a button without a desktop must not be used");
        if world.refuses.contains(&space) {
            return false;
        }
        world.spaces.retain(|&(id, _)| id != space);
        world.closed.push(space);
        if let Some((closes, screens)) = world.screens_after_closes.clone()
            && world.closed.len() == closes
        {
            world.screens = screens;
        }
        true
    }
}

const NONE: [u64; 0] = [];

pub(crate) struct Rig {
    merger: Merger<Fake>,
    world: Rc<RefCell<World>>,
    now: Instant,
}

/// A screen at `x`, showing a desktop (0 for a full-screen app) and having `desktops`.
fn screen(uuid: &str, x: f64, shown: u64, desktops: &[u64]) -> Screen {
    Screen {
        uuid: uuid.into(),
        origin: CGPoint::new(x, 0.),
        shown: (shown != 0).then(|| SpaceId::new(shown)),
        desktops: desktops.iter().copied().map(SpaceId::new).collect(),
    }
}

impl Rig {
    pub(crate) fn with_desktops(ids: &[u64]) -> Self {
        Self::new(&ids.iter().map(|&id| (id, User)).collect::<Vec<_>>())
    }

    /// The built-in screen shows desktop 1, and the external one, to its right, desktop 2.
    /// macOS then puts `spaces` on the built-in one.
    fn new(spaces: &[(u64, Kind)]) -> Self {
        let world = Rc::new(RefCell::new(World {
            screens: vec!["built-in"],
            spaces: spaces.to_vec(),
            shown: 1,
            separate: true,
            opens: true,
            open: false,
            extra_buttons: 0,
            row_found: true,
            refuses: vec![],
            screens_after_closes: None,
            closed: vec![],
            toggles: 0,
        }));
        let merger = Merger::new(Fake(world.clone()), true, true);
        let mut rig = Self {
            merger,
            world,
            now: Instant::now(),
        };
        rig.screens(vec![
            screen("built-in", 0., 1, &[1]),
            screen("external", 1000., 2, &[2, 3]),
        ]);
        rig
    }

    pub(crate) fn send(&mut self, event: Event) { self.merger.handle(event, self.now); }

    fn screens(&mut self, screens: Vec<Screen>) { self.send(Event::Screens(screens)); }

    fn unplug(&mut self) { self.screens(vec![screen("built-in", 0., 1, &[1, 2, 3])]); }

    /// Lets time pass, running every step that becomes due.
    pub(crate) fn wait(&mut self, seconds: f64) {
        let until = self.now + Duration::from_secs_f64(seconds);
        while let Some(at) = self.merger.next().filter(|&at| at <= until) {
            self.now = self.now.max(at);
            self.merger.tick(self.now);
        }
        self.now = until;
    }

    pub(crate) fn toggles(&self) -> usize { self.world.borrow().toggles }

    /// Runs until nothing is left to do, and returns the desktops closed.
    pub(crate) fn finish(&mut self) -> Vec<u64> {
        self.wait(120.);
        assert!(self.merger.next().is_none(), "the merge must come to an end");
        assert!(
            !self.world.borrow().open,
            "Mission Control must not be left open"
        );
        self.world.borrow().closed.clone()
    }
}

#[test]
fn unplugging_a_screen_leaves_the_desktop_it_showed() {
    for (spaces, closed) in [
        (vec![(1, User), (2, User)], vec![1]),
        (vec![(1, User), (2, User), (3, User)], vec![3, 1]),
        (
            vec![
                (1, User),
                (8, FullScreen),
                (2, User),
                (9, FullScreen),
                (3, User),
                (4, User),
            ],
            vec![4, 3, 1],
        ),
    ] {
        let mut rig = Rig::new(&spaces);
        rig.unplug();
        rig.wait(3.9);
        assert_eq!(rig.world.borrow().toggles, 0, "wait for the screens to settle");
        assert_eq!(rig.finish(), closed);
        assert_eq!(rig.world.borrow().toggles, 2, "opened and closed once");
        let left = rig.world.borrow().spaces.clone();
        let full_screen = spaces.iter().filter(|(_, kind)| *kind == FullScreen);
        assert!(full_screen.into_iter().all(|space| left.contains(space)));
    }
}

#[test]
fn which_desktop_stays() {
    let all = [(1, User), (2, User), (3, User), (4, User)];
    let built_in = || screen("built-in", 0., 1, &[1]);
    for (case, before, shown, keep) in [
        ("shown", vec![built_in(), screen("a", 1000., 3, &[2, 3])], 1, 3),
        (
            "full screen",
            vec![built_in(), screen("a", 1000., 0, &[3, 2])],
            1,
            2,
        ),
        (
            "shown one closed since",
            vec![built_in(), screen("a", 1000., 7, &[2, 3, 7])],
            4,
            4,
        ),
        ("none found", vec![built_in(), screen("a", 1000., 7, &[7])], 4, 4),
        (
            "none found, full screen on show",
            vec![built_in(), screen("a", 1000., 7, &[7])],
            9,
            1,
        ),
        (
            "two removed",
            vec![
                screen("right", 1000., 3, &[3]),
                built_in(),
                screen("left", -1000., 2, &[2]),
            ],
            1,
            2,
        ),
    ] {
        let mut rig = Rig::new(&all);
        rig.world.borrow_mut().shown = shown;
        rig.merger.screens = before;
        rig.unplug();
        rig.finish();
        assert_eq!(rig.world.borrow().spaces, [(keep, User)], "{case}");
    }
}

#[test]
fn swapping_the_only_screen_counts_and_the_apps_start_does_not() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    rig.merger.screens = vec![];
    rig.unplug();
    assert_eq!(rig.finish(), NONE, "nothing runs at the app's start");
    rig.unplug();
    assert_eq!(rig.finish(), NONE, "the same screens are not a change");
    rig.world.borrow_mut().screens = vec!["other"];
    rig.screens(vec![screen("other", 0., 2, &[1, 2])]);
    assert_eq!(rig.finish(), [2], "the old screen showed desktop 1");
}

#[test]
fn nothing_happens_when_the_condition_is_not_met() {
    for case in [
        "setting off",
        "macOS not confirmed",
        "shared desktops",
        "one desktop",
    ] {
        let mut rig = Rig::new(&[(1, User), (2, User)]);
        match case {
            "setting off" => rig.send(Event::Enabled(false)),
            "macOS not confirmed" => rig.merger.supported = false,
            "shared desktops" => rig.world.borrow_mut().separate = false,
            _ => rig.world.borrow_mut().spaces = vec![(1, User), (8, FullScreen)],
        }
        rig.unplug();
        assert_eq!(rig.finish(), NONE, "{case}");
        assert_eq!(rig.world.borrow().toggles, 0, "{case}");
    }
}

#[test]
fn two_screens_left_are_not_merged() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    let left = [
        screen("built-in", 0., 1, &[1, 3]),
        screen("external", 1000., 2, &[2]),
    ];
    let mut before = left.to_vec();
    before.push(screen("third", 2000., 3, &[3]));
    rig.screens(before);
    rig.screens(left.to_vec());
    assert!(rig.merger.next().is_none());
}

#[test]
fn another_change_restarts_the_wait() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    rig.unplug();
    rig.wait(3.);
    rig.screens(vec![
        screen("built-in", 0., 1, &[1]),
        screen("external", 1000., 2, &[2]),
    ]);
    rig.unplug();
    rig.wait(3.);
    assert_eq!(rig.world.borrow().toggles, 0);
    assert_eq!(rig.finish(), [1]);
}

#[test]
fn turning_the_setting_off_lets_a_merge_under_way_finish() {
    let mut rig = Rig::new(&[(1, User), (2, User), (3, User)]);
    rig.world.borrow_mut().refuses = vec![1];
    rig.unplug();
    rig.wait(4.);
    assert_eq!(rig.world.borrow().toggles, 1);
    rig.send(Event::Enabled(false));
    assert_eq!(rig.finish(), [3, 2], "the second pass still runs");
}

#[test]
fn a_lock_during_the_wait_cancels_the_merge() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    rig.unplug();
    rig.wait(1.);
    rig.send(Event::Held);
    assert_eq!(rig.finish(), NONE);
    // The screens are the same after the unlock.
    rig.unplug();
    assert_eq!(rig.finish(), NONE);
    assert_eq!(rig.toggles(), 0);
}

#[test]
fn a_screen_connected_during_the_wait_ends_it_and_one_that_goes_again_restarts_it() {
    for stays in [true, false] {
        let mut rig = Rig::new(&[(1, User), (2, User), (3, User)]);
        rig.unplug();
        rig.wait(3.65);
        rig.send(Event::Connected);
        rig.wait(0.2);
        if !stays {
            rig.unplug();
        }
        rig.wait(3.9);
        assert_eq!(rig.toggles(), 0, "stays: {stays}");
        let closed = if stays { vec![] } else { vec![3, 1] };
        assert_eq!(rig.finish(), closed, "stays: {stays}");
    }
}

/// Seconds after unplugging: Mission Control is opening, then settling.
const OPENING: f64 = 4.1;
const SETTLING: f64 = 4.3;

#[test]
fn locking_or_connecting_a_screen_stops_a_merge_until_the_screens_change_again() {
    for case in ["locked", "connected", "connected, not told yet"] {
        for at in [OPENING, SETTLING] {
            let mut rig = Rig::new(&[(1, User), (2, User), (3, User)]);
            rig.unplug();
            rig.wait(at);
            assert_eq!(rig.world.borrow().toggles, 1);
            match case {
                "locked" => rig.send(Event::Held),
                "connected" => rig.send(Event::Connected),
                _ => rig.world.borrow_mut().screens = vec!["built-in", "external"],
            }
            assert_eq!(rig.finish(), NONE, "{case}, at {at}");
            assert_eq!(rig.world.borrow().toggles, 2, "Mission Control closes again");
            // Later changes count again.
            rig.world.borrow_mut().screens = vec!["built-in"];
            rig.screens(vec![
                screen("built-in", 0., 1, &[1]),
                screen("external", 1., 2, &[2]),
            ]);
            rig.unplug();
            assert_eq!(rig.finish(), [3, 1]);
        }
    }
}

#[test]
fn a_screen_connected_during_the_wait_or_between_two_closes_stops_the_rest() {
    let mut rig = Rig::new(&[(1, User), (2, User), (3, User)]);
    rig.unplug();
    rig.wait(2.);
    // macOS has the screen before a snapshot of it is accepted.
    rig.world.borrow_mut().screens = vec!["built-in", "external"];
    assert_eq!(rig.finish(), NONE);
    assert_eq!(rig.world.borrow().toggles, 0);

    let mut rig = Rig::new(&[(1, User), (2, User), (3, User), (4, User)]);
    rig.world.borrow_mut().screens_after_closes = Some((1, vec!["built-in", "external"]));
    rig.unplug();
    assert_eq!(
        rig.finish(),
        [4],
        "the first close stays, the others don't happen"
    );
}

#[test]
fn mission_control_that_appears_after_a_cancel_is_closed() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    rig.world.borrow_mut().opens = false;
    rig.unplug();
    rig.wait(OPENING);
    rig.send(Event::Held);
    rig.wait(1.);
    rig.world.borrow_mut().open = true;
    assert_eq!(rig.finish(), NONE);
}

#[test]
fn the_merge_waits_until_the_user_leaves_mission_control() {
    for row_found in [true, false] {
        let mut rig = Rig::new(&[(1, User), (2, User), (3, User)]);
        rig.world.borrow_mut().open = true;
        rig.world.borrow_mut().row_found = row_found;
        rig.unplug();
        rig.wait(60.);
        assert_eq!(rig.toggles(), 0, "row found: {row_found}");
        assert_eq!(rig.world.borrow().closed, NONE);
        // The condition is read again: the user closed one of the three there.
        rig.world.borrow_mut().spaces.pop();
        rig.world.borrow_mut().open = false;
        rig.world.borrow_mut().row_found = true;
        assert_eq!(rig.finish(), [1]);
    }
}

#[test]
fn desktop_edits_are_provisional_until_mission_control_closes() {
    for during_poll in [false, true] {
        for add_another in [false, true] {
            let mut rig = Rig::with_desktops(&[1, 2, 3]);
            rig.unplug();
            rig.world.borrow_mut().open = true;
            rig.wait(4.1);
            rig.world.borrow_mut().spaces.truncate(1);
            if during_poll {
                rig.wait(1.);
            }
            if add_another {
                rig.world.borrow_mut().spaces.push((4, User));
            }
            rig.wait(1.);
            assert_eq!(rig.toggles(), 0);
            assert_eq!(rig.world.borrow().closed, NONE);
            rig.world.borrow_mut().open = false;
            let expected = if add_another { vec![4] } else { vec![] };
            assert_eq!(rig.finish(), expected);
            assert_eq!(rig.toggles(), if add_another { 2 } else { 0 });
        }
    }
}

#[test]
fn interruption_while_the_user_edits_desktops_leaves_their_session_alone() {
    for event in [Event::Held, Event::Connected] {
        let mut rig = Rig::with_desktops(&[1, 2, 3]);
        rig.unplug();
        rig.world.borrow_mut().open = true;
        rig.world.borrow_mut().row_found = false;
        rig.wait(5.);
        rig.send(event);
        rig.wait(1.);
        assert_eq!(rig.toggles(), 0);
        rig.world.borrow_mut().open = false;
        rig.world.borrow_mut().row_found = true;
        assert_eq!(rig.finish(), NONE);
        assert_eq!(rig.toggles(), 0);
    }
}

#[test]
fn only_the_first_removed_screen_can_supply_the_desktop_to_keep() {
    for also_right in [false, true] {
        for shown in [0, 2] {
            let mut rig = Rig::with_desktops(&[1, 2, 3]);
            let mut before = vec![screen("built-in", 0., 1, &[1])];
            if also_right {
                before.push(screen("right", 1000., 3, &[3]));
            }
            before.push(screen(
                "left",
                -1000.,
                shown,
                if also_right { &[2] } else { &[2, 3] },
            ));
            rig.screens(before);
            rig.unplug();
            rig.world.borrow_mut().spaces.retain(|(id, _)| *id != 2);
            let keep_three = shown == 0 && !also_right;
            assert_eq!(rig.finish(), [if keep_three { 1 } else { 3 }]);
        }
    }
}

#[test]
fn three_failed_passes_are_the_last() {
    for (case, toggles) in [("does not open", 3), ("no row", 6), ("another count", 6)] {
        let mut rig = Rig::new(&[(1, User), (2, User)]);
        match case {
            "does not open" => rig.world.borrow_mut().opens = false,
            "no row" => rig.world.borrow_mut().row_found = false,
            _ => rig.world.borrow_mut().extra_buttons = 1,
        }
        rig.unplug();
        assert_eq!(rig.finish(), NONE, "{case}");
        assert_eq!(rig.world.borrow().toggles, toggles, "{case}");
    }
}

#[test]
fn after_a_refused_close_the_desktop_on_show_stays() {
    let mut rig = Rig::new(&[(1, User), (2, User)]);
    rig.world.borrow_mut().refuses = vec![1];
    rig.unplug();
    assert_eq!(rig.finish(), [2]);

    let mut rig = Rig::new(&[(1, User), (2, User), (9, FullScreen)]);
    rig.world.borrow_mut().refuses = vec![1];
    rig.world.borrow_mut().shown = 9;
    rig.unplug();
    assert_eq!(rig.finish(), NONE, "no desktop is on show");
    assert_eq!(rig.world.borrow().toggles, 2, "one pass, and no second");
}

#[derive(Clone)]
struct Node(&'static str, Vec<Node>);

impl Element for Node {
    fn has_identifier(&self, identifier: &str) -> bool { self.0 == identifier }

    fn children(&self) -> Vec<Self> { self.1.clone() }
}

#[test]
fn the_row_is_found_in_either_of_its_homes() {
    let row = Node(ROW_IDENTIFIER, vec![
        Node("desktop", vec![]),
        Node("desktop", vec![]),
    ]);
    let home = |children| Node("", vec![Node("mc", vec![Node("mc.spaces", children)])]);
    let buttons = |owners: Vec<Node>| find_row(owners).map(|row| row.children().len());
    assert_eq!(buttons(vec![home(vec![row.clone()]), home(vec![])]), Some(2));
    assert_eq!(buttons(vec![home(vec![]), home(vec![row.clone()])]), Some(2));
    assert_eq!(buttons(vec![row]), Some(2));
    assert_eq!(buttons(vec![home(vec![]), home(vec![])]), None);
    assert_eq!(buttons(vec![]), None);
}

#[test]
fn only_an_explicit_true_asks_for_the_merge() {
    for (config, asks) in [
        ("[settings]\nmerge_desktops_on_unplug = true", true),
        ("[settings]\nmerge_desktops_on_unplug = false", false),
        ("[settings]\nanimate = true", false),
        ("", false),
    ] {
        assert_eq!(asks_to_merge(config), asks, "{config}");
    }
}
