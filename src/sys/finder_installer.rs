//! Recognizes a Finder window that shows an app's installer: the root of a mounted disk image
//! holding the app beside a link to /Applications. One thread does all file, process and
//! accessibility work, and nothing it reads is logged.

use std::collections::{BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use objc2_application_services::AXError;
use objc2_core_foundation::CFURL;
use parking_lot::Mutex;

use self::evidence::Finding;
use super::axuielement::{AX_STANDARD_WINDOW_SUBROLE, AXUIElement, Error};
use super::window_server::WindowServerId;
use crate::actor::app::WindowId;

mod evidence;

pub(crate) const FINDER: &str = "com.apple.finder";
/// Finder's name for its folder windows, unlike its settings, info and progress windows.
const FOLDER_WINDOW: &str = "FinderWindow";
/// Waits between looks at a window whose icons are not all there yet.
const LOOKS: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_millis(80),
    Duration::from_millis(160),
    Duration::from_millis(320),
];
const IMAGE_LIST_TIMEOUT: Duration = Duration::from_secs(3);
/// Finder does not tell when a window goes to another view or to a folder of the same name, so
/// a window that shows an installer is looked at again this often.
const RECHECK: Duration = Duration::from_secs(2);

/// A window to look at, by both its names so a reused one is noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    pub(crate) window: WindowId,
    pub(crate) server: WindowServerId,
    /// Counts the questions about the window. Only the answer to the last one holds.
    pub(crate) question: u32,
}

pub(crate) type Sender = mpsc::Sender<Check>;

/// `report` hears whether each window shows an installer, from the checking thread.
pub(crate) fn spawn(report: impl Fn(Check, bool) + Send + 'static) -> std::io::Result<Sender> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("finder-installer".into())
        .spawn(move || run(&rx, RECHECK, is_installer, still_shown, report))?;
    Ok(tx)
}

/// A window asked about again meanwhile may show another folder, so only the last look at it
/// is reported. A window found to show an installer is watched until it no longer does.
fn run(
    rx: &mpsc::Receiver<Check>,
    recheck: Duration,
    look: impl Fn(Check) -> bool,
    still_shown: impl Fn(Check) -> bool,
    report: impl Fn(Check, bool),
) {
    let mut asked = VecDeque::<Check>::new();
    let mut shown = VecDeque::<Check>::new();
    loop {
        let next = match asked.pop_front() {
            Some(check) => Ok(check),
            None if shown.is_empty() => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            None => rx.recv_timeout(recheck),
        };
        let (check, installer) = match next {
            Ok(check) => {
                asked.extend(rx.try_iter());
                if asked.iter().any(|later| later.window == check.window) {
                    continue;
                }
                (check, look(check))
            }
            Err(RecvTimeoutError::Timeout) => {
                let Some(check) = shown.pop_front() else {
                    continue;
                };
                if still_shown(check) {
                    shown.push_back(check);
                    continue;
                }
                (check, false)
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        shown.retain(|known| known.window != check.window);
        asked.extend(rx.try_iter());
        if !asked.iter().any(|later| later.window == check.window) {
            report(check, installer);
            if installer {
                shown.push_back(check);
            }
        }
    }
}

/// Whether a new Finder folder window could show an installer. Cheap and never blocks.
pub(crate) fn is_possible(window: &AXUIElement) -> bool {
    let volumes = mounted_volumes();
    !volumes.is_empty()
        && IMAGES
            .lock()
            .as_ref()
            .is_none_or(|(known, images)| *known != volumes || !images.is_empty())
        && window.identifier().is_ok_and(|identifier| identifier == FOLDER_WINDOW)
}

fn is_installer(check: Check) -> bool {
    let Some(images) = images().filter(|images| !images.is_empty()) else {
        return false;
    };
    let Some(window) = folder_window(check) else {
        return false;
    };
    for wait in LOOKS {
        std::thread::sleep(wait);
        let finding = match shown_by(&window) {
            Shown::Icons(icons) => evidence::judge(&icons, &images),
            Shown::Unclear => Finding::Incomplete,
            Shown::SomethingElse => Finding::Other,
        };
        match finding {
            Finding::Other => return false,
            Finding::Incomplete => {}
            // Ask again what is mounted and shown, for both may have changed since.
            Finding::Installer => return confirm(&window),
        }
    }
    false
}

fn confirm(window: &AXUIElement) -> bool {
    let Some(images) = list_images() else {
        return false;
    };
    matches!(shown_by(window), Shown::Icons(icons)
        if evidence::judge(&icons, &images) == Finding::Installer)
}

/// Whether a window found to show an installer still does. What a busy Finder leaves out says
/// nothing, so the window stays as it is until something contradicts the installer.
fn still_shown(check: Check) -> bool {
    let Ok(windows) = AXUIElement::application(check.window.pid).windows() else {
        return true;
    };
    let (Some(window), Some(images)) = (find_folder_window(windows, check), images()) else {
        return false;
    };
    match shown_by(&window) {
        Shown::Icons(icons) => evidence::judge(&icons, &images) != Finding::Other,
        Shown::Unclear => true,
        Shown::SomethingElse => false,
    }
}

fn folder_window(check: Check) -> Option<AXUIElement> {
    find_folder_window(AXUIElement::application(check.window.pid).windows().ok()?, check)
}

fn find_folder_window(windows: Vec<AXUIElement>, check: Check) -> Option<AXUIElement> {
    windows.into_iter().find(|window| {
        WindowServerId::try_from(window).is_ok_and(|id| id == check.server)
            && window.subrole().is_ok_and(|subrole| subrole == AX_STANDARD_WINDOW_SUBROLE)
            && window.identifier().is_ok_and(|identifier| identifier == FOLDER_WINDOW)
    })
}

#[derive(Debug)]
enum Shown {
    /// Every item of the window, none while they load.
    Icons(Vec<PathBuf>),
    /// Finder did not answer for a part of it.
    Unclear,
    /// A view that does not say where its items are, an active search, or far more items than
    /// an installer has.
    SomethingElse,
}

/// What a folder window displays. Never part of it as if it were all.
fn shown_by(window: &AXUIElement) -> Shown {
    fn walk(
        node: &AXUIElement,
        in_icons: bool,
        left: &mut usize,
        found: &mut Vec<PathBuf>,
    ) -> Result<(), Shown> {
        if *left == 0 {
            return Err(Shown::SomethingElse);
        }
        *left -= 1;
        let role = node.role().map_err(|_| Shown::Unclear)?;
        if in_icons && role == "AXImage" {
            let url = match node.attribute("AXURL") {
                // A picture that is no item.
                Err(Error::Ax(AXError::AttributeUnsupported)) => None,
                url => url.map_err(|_| Shown::Unclear)?,
            };
            let url = url.and_then(|url| url.downcast::<CFURL>().ok());
            found.extend(url.and_then(|url| url.to_file_path()));
            return Ok(());
        }
        let view = if in_icons {
            None
        } else {
            node.identifier().ok()
        };
        // The radio buttons choose where an active search looks.
        if matches!(view.as_deref(), Some("ListView" | "ColumnView" | "GalleryView"))
            || (!in_icons && role == "AXRadioGroup")
        {
            return Err(Shown::SomethingElse);
        }
        // The way to the icons leaves out the sidebar and the toolbar.
        if !matches!(
            role.as_str(),
            "AXWindow" | "AXSplitGroup" | "AXScrollArea" | "AXList" | "AXGroup"
        ) {
            return Ok(());
        }
        let in_icons = in_icons || (role == "AXList" && view.as_deref() == Some("IconView"));
        let children = node.children().map_err(|_| Shown::Unclear)?;
        children.iter().try_for_each(|child| walk(child, in_icons, left, found))
    }
    let mut found = Vec::new();
    match walk(window, false, &mut 256, &mut found) {
        Ok(()) => Shown::Icons(found),
        Err(other) => other,
    }
}

/// What is mounted under /Volumes, as device and mount point.
type Volumes = Vec<(PathBuf, PathBuf)>;

/// The disk images among the volumes they were listed for.
static IMAGES: Mutex<Option<(Volumes, BTreeSet<PathBuf>)>> = Mutex::new(None);

fn images() -> Option<BTreeSet<PathBuf>> {
    let volumes = mounted_volumes();
    if volumes.is_empty() {
        return None;
    }
    if let Some((known, images)) = &*IMAGES.lock()
        && *known == volumes
    {
        return Some(images.clone());
    }
    let images = list_images()?;
    *IMAGES.lock() = Some((volumes, images.clone()));
    Some(images)
}

/// Ask macOS which volumes are disk images. None if it does not say in time.
fn list_images() -> Option<BTreeSet<PathBuf>> {
    let mut child = Command::new("/usr/bin/hdiutil")
        .args(["info", "-plist"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let mut text = String::new();
        let read = output.read_to_string(&mut text);
        _ = tx.send(read.ok().map(|_| text));
    });
    let text = reader.ok().and_then(|_| rx.recv_timeout(IMAGE_LIST_TIMEOUT).ok()).flatten();
    if text.is_none() {
        _ = child.kill();
    }
    let finished = child.wait().is_ok_and(|status| status.success());
    text.filter(|_| finished).map(|text| evidence::image_mounts(&text))
}

/// Reads the kernel's table without asking the file systems, so a stalled volume cannot block.
fn mounted_volumes() -> Volumes {
    use nix::libc::{MNT_NOWAIT, getfsstat, statfs};
    // SAFETY: without a buffer the call only counts the entries.
    let count = unsafe { getfsstat(std::ptr::null_mut(), 0, MNT_NOWAIT) };
    // Room for a volume mounted between the two calls.
    let mut table = Vec::<statfs>::with_capacity(usize::try_from(count).unwrap_or(0) + 4);
    let bytes = table.capacity() * size_of::<statfs>();
    // SAFETY: the buffer is writable, and `bytes` is no more than its length.
    let filled = unsafe { getfsstat(table.as_mut_ptr(), bytes as i32, MNT_NOWAIT) };
    let filled = usize::try_from(filled).unwrap_or(0).min(table.capacity());
    // SAFETY: the kernel has written the first `filled` entries.
    unsafe { table.set_len(filled) };
    let path = |name: &[std::ffi::c_char]| {
        use std::os::unix::ffi::OsStringExt;
        let name = name.iter().take_while(|byte| **byte != 0).map(|byte| *byte as u8).collect();
        PathBuf::from(std::ffi::OsString::from_vec(name))
    };
    table
        .iter()
        .map(|volume| (path(&volume.f_mntfromname), path(&volume.f_mntonname)))
        .filter(|(_, mount)| mount.parent() == Some(Path::new("/Volumes")))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn check(id: u32, question: u32) -> Check {
        Check {
            window: WindowId::new(1, id),
            server: WindowServerId::new(id),
            question,
        }
    }

    #[test]
    fn only_the_last_look_at_a_window_is_reported() {
        let (tx, rx) = mpsc::channel();
        for asked in [check(1, 1), check(2, 1), check(1, 2)] {
            tx.send(asked).unwrap();
        }
        let again = RefCell::new(Some(tx));
        let looks = RefCell::new(Vec::new());
        let reports = RefCell::new(Vec::new());
        run(
            &rx,
            Duration::ZERO,
            |seen| {
                looks.borrow_mut().push(seen);
                // Window 1 goes to another folder while its first look is under way.
                if seen == check(1, 2)
                    && let Some(tx) = again.take()
                {
                    tx.send(check(1, 3)).unwrap();
                    return true;
                }
                false
            },
            |_| panic!("no window shows an installer"),
            |seen, installer| reports.borrow_mut().push((seen, installer)),
        );
        assert_eq!(*looks.borrow(), [check(2, 1), check(1, 2), check(1, 3)]);
        assert_eq!(*reports.borrow(), [(check(2, 1), false), (check(1, 3), false)]);
    }

    #[test]
    fn a_window_with_an_installer_is_watched_until_it_shows_something_else() {
        let (tx, rx) = mpsc::channel();
        tx.send(check(1, 1)).unwrap();
        let open = RefCell::new(Some(tx));
        let looks = RefCell::new(0);
        let reports = RefCell::new(Vec::new());
        run(
            &rx,
            Duration::ZERO,
            |_| true,
            |seen| {
                assert_eq!(seen, check(1, 1));
                *looks.borrow_mut() += 1;
                *looks.borrow() < 3
            },
            |seen, installer| {
                reports.borrow_mut().push((seen, installer));
                if !installer {
                    open.take();
                }
            },
        );
        assert_eq!(*looks.borrow(), 3);
        // Each change is reported once, and nothing is looked at after the last.
        assert_eq!(*reports.borrow(), [(check(1, 1), true), (check(1, 1), false)]);
    }

    /// Run by hand on a Mac, with Accessibility allowed for the terminal:
    /// `cargo test --lib live_finder_windows -- --ignored --nocapture`. Prints no names.
    #[test]
    #[ignore = "reads the Finder windows of this Mac"]
    fn live_finder_windows() {
        let finder = objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(
            &objc2_foundation::NSString::from_str(FINDER),
        );
        let pid = finder.firstObject().unwrap().processIdentifier();
        println!(
            "volumes={} images={:?}",
            mounted_volumes().len(),
            images().map(|images| images.len())
        );
        for window in AXUIElement::application(pid).windows().unwrap() {
            let Ok(server) = WindowServerId::try_from(&window) else {
                continue;
            };
            let Some(idx) = server.as_nonzero() else {
                continue;
            };
            let check = Check {
                window: WindowId { pid, idx },
                server,
                question: 0,
            };
            let start = std::time::Instant::now();
            let installer = is_installer(check);
            println!(
                "window={} folder={} possible={} shows={} installer={installer} ms={}",
                server.as_u32(),
                folder_window(check).is_some(),
                is_possible(&window),
                match shown_by(&window) {
                    Shown::Icons(icons) => format!("{} icons", icons.len()),
                    other => format!("{other:?}"),
                },
                start.elapsed().as_millis()
            );
        }
    }
}
