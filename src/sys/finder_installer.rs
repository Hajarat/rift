//! Recognizes a Finder window that shows an app's installer: the root of a mounted disk image
//! holding the app beside a link to /Applications. One thread does all file, process and
//! accessibility work, and nothing it reads is logged.

use std::collections::{BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use objc2_core_foundation::CFURL;
use parking_lot::Mutex;

use self::evidence::Finding;
use super::axuielement::{AX_STANDARD_WINDOW_SUBROLE, AXUIElement};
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

/// A window to look at, by both its names so a reused one is noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    pub(crate) window: WindowId,
    pub(crate) server: WindowServerId,
}

pub(crate) type Sender = mpsc::Sender<Check>;

/// `report` hears whether each window shows an installer, from the checking thread.
pub(crate) fn spawn(report: impl Fn(Check, bool) + Send + 'static) -> std::io::Result<Sender> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("finder-installer".into())
        .spawn(move || run(&rx, is_installer, report))?;
    Ok(tx)
}

/// A window asked about again meanwhile may show another folder, so only the last look at it
/// is reported.
fn run(rx: &mpsc::Receiver<Check>, look: impl Fn(Check) -> bool, report: impl Fn(Check, bool)) {
    let mut waiting = VecDeque::new();
    while let Some(check) = waiting.pop_front().or_else(|| rx.recv().ok()) {
        waiting.extend(rx.try_iter());
        if waiting.contains(&check) {
            continue;
        }
        let installer = look(check);
        waiting.extend(rx.try_iter());
        if !waiting.contains(&check) {
            report(check, installer);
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
        let Some(icons) = icons(&window) else {
            return false;
        };
        match evidence::judge(&icons, &images) {
            Finding::Other => return false,
            Finding::Incomplete => {}
            // Ask again what is mounted and shown, for both may have changed since.
            Finding::Installer => return still_installer(&window),
        }
    }
    false
}

fn still_installer(window: &AXUIElement) -> bool {
    list_images()
        .zip(icons(window))
        .is_some_and(|(images, icons)| evidence::judge(&icons, &images) == Finding::Installer)
}

fn folder_window(check: Check) -> Option<AXUIElement> {
    let windows = AXUIElement::application(check.window.pid).windows().ok()?;
    windows.into_iter().find(|window| {
        WindowServerId::try_from(window).is_ok_and(|id| id == check.server)
            && window.subrole().is_ok_and(|subrole| subrole == AX_STANDARD_WINDOW_SUBROLE)
            && window.identifier().is_ok_and(|identifier| identifier == FOLDER_WINDOW)
    })
}

/// The items a folder window displays as icons, none while they load. None in another view,
/// which does not say where its items are.
fn icons(window: &AXUIElement) -> Option<Vec<PathBuf>> {
    /// Returns false on meeting another view than icons.
    fn walk(
        node: &AXUIElement,
        in_icons: bool,
        left: &mut usize,
        found: &mut Vec<PathBuf>,
    ) -> bool {
        if *left == 0 {
            return true;
        }
        *left -= 1;
        let Ok(role) = node.role() else { return true };
        if in_icons && role == "AXImage" {
            let url = node.attribute("AXURL").ok().flatten();
            let url = url.and_then(|url| url.downcast::<CFURL>().ok());
            found.extend(url.and_then(|url| url.to_file_path()));
            return true;
        }
        let view = if in_icons {
            None
        } else {
            node.identifier().ok()
        };
        if matches!(view.as_deref(), Some("ListView" | "ColumnView" | "GalleryView")) {
            return false;
        }
        // The way to the icons leaves out the sidebar and the toolbar.
        if !matches!(
            role.as_str(),
            "AXWindow" | "AXSplitGroup" | "AXScrollArea" | "AXList" | "AXGroup"
        ) {
            return true;
        }
        let in_icons = in_icons || (role == "AXList" && view.as_deref() == Some("IconView"));
        let children = node.children().unwrap_or_default();
        children.iter().all(|child| walk(child, in_icons, left, found))
    }
    let mut found = Vec::new();
    walk(window, false, &mut 256, &mut found).then_some(found)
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

    #[test]
    fn only_the_last_look_at_a_window_is_reported() {
        let check = |id| Check {
            window: WindowId::new(1, id),
            server: WindowServerId::new(id),
        };
        let (tx, rx) = mpsc::channel();
        for id in [1, 2, 1] {
            tx.send(check(id)).unwrap();
        }
        let again = RefCell::new(Some(tx));
        let looks = RefCell::new(Vec::new());
        let reports = RefCell::new(Vec::new());
        run(
            &rx,
            |seen| {
                looks.borrow_mut().push(seen.window.idx.get());
                // Window 1 goes to another folder while its first look is under way.
                if seen == check(1)
                    && let Some(tx) = again.take()
                {
                    tx.send(seen).unwrap();
                    return true;
                }
                false
            },
            |seen, installer| reports.borrow_mut().push((seen.window.idx.get(), installer)),
        );
        assert_eq!(*looks.borrow(), [2, 1, 1]);
        assert_eq!(*reports.borrow(), [(2, false), (1, false)]);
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
            };
            let start = std::time::Instant::now();
            let installer = is_installer(check);
            println!(
                "window={} folder={} possible={} icons={:?} installer={installer} ms={}",
                server.as_u32(),
                folder_window(check).is_some(),
                is_possible(&window),
                icons(&window).map(|icons| icons.len()),
                start.elapsed().as_millis()
            );
        }
    }
}
