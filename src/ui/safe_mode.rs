//! Safe mode (foundation spec, appendix D). After repeated crashes, or when startup
//! fails, the app shows only a menu bar item that says why, with Restart and Show log.
//! It neither tiles nor hides windows, and it stays running so launchd does not
//! restart it.

use std::os::unix::process::CommandExt;
use std::process::Command;

use cgs::Ui;
use cgs::menu::{Menu, MenuItem, StatusItem};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::NSString;
use tracing::{error, warn};

use crate::common::{PRODUCT_NAME, crash_guard};

/// Why the app is in safe mode.
pub enum Reason {
    RepeatedCrashes { recent_crashes: usize },
    StartupFailed(String),
}

impl Reason {
    fn headline(&self) -> String {
        match self {
            Reason::RepeatedCrashes { .. } => {
                format!("{PRODUCT_NAME} stopped after repeated crashes")
            }
            Reason::StartupFailed(_) => format!("{PRODUCT_NAME} could not start"),
        }
    }

    /// The explanation under the headline, wrapped for a menu.
    fn details(&self) -> Vec<String> {
        match self {
            Reason::RepeatedCrashes { recent_crashes } => vec![format!(
                "It crashed {recent_crashes} times in a few minutes, so it is not tiling."
            )],
            Reason::StartupFailed(message) => wrap(message, 64, 8),
        }
    }
}

/// Splits `text` into lines of at most `width` characters, at spaces where it can.
fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            last.push_str(" …");
        }
    }
    lines
}

/// Shows the safe-mode menu and runs the app's event loop until the user quits or
/// restarts. Never returns.
pub fn run(mtm: MainThreadMarker, reason: Reason) -> ! {
    warn!("starting in safe mode: {}", reason.headline());
    for line in reason.details() {
        warn!("  {line}");
    }
    let ui = Ui::new(mtm);
    let menu = Menu::new(&ui);
    menu.ns_menu().setAutoenablesItems(false);
    let note = |title: &str| {
        let item = MenuItem::new(&ui, title);
        item.ns_menu_item().setEnabled(false);
        menu.add(item);
    };
    note(&reason.headline());
    for line in reason.details() {
        note(&line);
    }
    menu.add_separator();
    let repeated_crashes = matches!(reason, Reason::RepeatedCrashes { .. });
    menu.add(
        MenuItem::new(&ui, &format!("Restart {PRODUCT_NAME}"))
            .on_activate(move |_| restart(repeated_crashes)),
    );
    menu.add(MenuItem::new(&ui, "Show log").on_activate(|_| show_log()));
    menu.add_separator();
    menu.add(
        MenuItem::new(&ui, &format!("Quit {PRODUCT_NAME}")).on_activate(|_| std::process::exit(0)),
    );

    let status_item = StatusItem::new(&ui);
    status_item.ns_status_item().setMenu(Some(menu.ns_menu()));
    if let Some(button) = status_item.ns_status_item().button(mtm) {
        button.setTitle(&NSString::from_str(&format!("{PRODUCT_NAME} ⚠︎")));
    }
    status_item.ns_status_item().setVisible(true);

    NSApplication::sharedApplication(mtm).run();
    std::process::exit(0)
}

/// Starts the app again in this process. After repeated crashes it forgets them first;
/// after a startup failure the record stays as it is.
fn restart(repeated_crashes: bool) {
    if repeated_crashes && let Some(guard) = crash_guard::installed() {
        guard.clear();
    }
    match std::env::current_exe() {
        Ok(exe) => {
            let error = Command::new(exe).args(std::env::args_os().skip(1)).exec();
            error!("could not restart {PRODUCT_NAME}: {error}");
        }
        Err(error) => error!("could not find the {PRODUCT_NAME} executable: {error}"),
    }
}

fn show_log() {
    let Some(dir) = crash_guard::log_dir() else { return };
    let log = crash_guard::error_log(&dir);
    let target = if log.exists() { log } else { dir };
    if let Err(error) = Command::new("/usr/bin/open").arg(&target).spawn() {
        error!("could not open {}: {error}", target.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_keeps_words_whole_and_caps_the_line_count() {
        assert_eq!(wrap("one two three", 7, 5), ["one two", "three"]);
        assert_eq!(wrap("a\nb", 10, 5), ["a", "b"]);
        let long = "word ".repeat(100);
        let lines = wrap(&long, 10, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].ends_with('…'));
    }

    #[test]
    fn the_headline_names_the_product() {
        let crashes = Reason::RepeatedCrashes { recent_crashes: 3 };
        assert_eq!(
            crashes.headline(),
            format!("{PRODUCT_NAME} stopped after repeated crashes")
        );
        assert!(crashes.details()[0].contains('3'));
        assert_eq!(
            Reason::StartupFailed("x".into()).headline(),
            format!("{PRODUCT_NAME} could not start")
        );
    }
}
