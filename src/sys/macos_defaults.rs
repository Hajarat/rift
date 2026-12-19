//! Read-only lookups of macOS settings that can compete with Rift's own gestures or actions.
//! Rift never writes any macOS setting.

use objc2_core_foundation::{
    CFBoolean, CFNumber, CFPreferencesAppSynchronize, CFPreferencesCopyAppValue, CFRetained,
    CFString, CFType, kCFPreferencesAnyApplication,
};

const BUILTIN_TRACKPAD_DOMAIN: &str = "com.apple.AppleMultitouchTrackpad";
const BLUETOOTH_TRACKPAD_DOMAIN: &str = "com.apple.driver.AppleBluetoothMultitouch.trackpad";
const THREE_FINGER_VERT_SWIPE_KEY: &str = "TrackpadThreeFingerVertSwipeGesture";
const FOUR_FINGER_VERT_SWIPE_KEY: &str = "TrackpadFourFingerVertSwipeGesture";
const DOUBLE_CLICK_ACTION_KEY: &str = "AppleActionOnDoubleClick";

pub const TRACKPAD_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Trackpad-Settings.extension";
pub const DESKTOP_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Desktop-Settings.extension";

/// Key macOS uses for its vertical swipe gesture with `fingers`, if any.
pub fn trackpad_vertical_swipe_key(fingers: usize) -> Option<&'static str> {
    match fingers {
        3 => Some(THREE_FINGER_VERT_SWIPE_KEY),
        4 => Some(FOUR_FINGER_VERT_SWIPE_KEY),
        _ => None,
    }
}

/// Whether macOS's vertical trackpad swipe would compete with Rift's overview swipe.
///
/// Only 3- and 4-finger swipes can clash; if neither domain reports a non-zero value
/// (or a value cannot be read), no note is shown.
pub fn trackpad_vertical_swipe_conflicts(fingers: usize) -> bool {
    trackpad_vertical_swipe_conflicts_with(fingers, read_int_preference)
}

fn trackpad_vertical_swipe_conflicts_with(
    fingers: usize,
    read: impl Fn(&str, &str) -> Option<i64>,
) -> bool {
    let Some(key) = trackpad_vertical_swipe_key(fingers) else {
        return false;
    };
    read(BUILTIN_TRACKPAD_DOMAIN, key).is_some_and(|v| v != 0)
        || read(BLUETOOTH_TRACKPAD_DOMAIN, key).is_some_and(|v| v != 0)
}

#[cfg(test)]
fn trackpad_values_conflict(fingers: usize, builtin: Option<i64>, bluetooth: Option<i64>) -> bool {
    trackpad_vertical_swipe_conflicts_with(fingers, |domain, _| match domain {
        BUILTIN_TRACKPAD_DOMAIN => builtin,
        BLUETOOTH_TRACKPAD_DOMAIN => bluetooth,
        _ => None,
    })
}

/// Whether macOS's title-bar double-click action would compete with Rift's.
///
/// A missing or unreadable value means macOS's default applies, which acts.
pub fn title_bar_double_click_conflicts() -> bool {
    let value = read_global_string_preference(DOUBLE_CLICK_ACTION_KEY);
    title_bar_action_conflicts(value.as_deref())
}

/// Pure rule for the title-bar double-click conflict note.
pub fn title_bar_action_conflicts(action: Option<&str>) -> bool { action != Some("None") }

fn copy_app_value(domain: &CFString, key: &str) -> Option<CFRetained<CFType>> {
    let cf_key = CFString::from_str(key);
    CFPreferencesAppSynchronize(domain);
    CFPreferencesCopyAppValue(&cf_key, domain)
}

fn read_int_preference(domain: &str, key: &str) -> Option<i64> {
    let domain = CFString::from_str(domain);
    let value = copy_app_value(&domain, key)?;
    if let Ok(number) = value.clone().downcast::<CFNumber>() {
        return number.as_i64();
    }
    if let Ok(boolean) = value.downcast::<CFBoolean>() {
        return Some(i64::from(boolean.value()));
    }
    None
}

fn read_global_string_preference(key: &str) -> Option<String> {
    // SAFETY: `kCFPreferencesAnyApplication` is a CoreFoundation constant string.
    let domain = unsafe { kCFPreferencesAnyApplication };
    let value = copy_app_value(domain, key)?;
    let string = value.downcast::<CFString>().ok()?;
    Some(string.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackpad_conflict_rule_matches_spec() {
        // Both off or missing -> no note.
        assert!(!trackpad_values_conflict(3, None, None));
        assert!(!trackpad_values_conflict(3, Some(0), Some(0)));
        assert!(!trackpad_values_conflict(3, Some(0), None));
        assert!(!trackpad_values_conflict(3, None, Some(0)));

        // Either built-in or Bluetooth non-zero -> note shows.
        assert!(trackpad_values_conflict(3, Some(2), Some(0)));
        assert!(trackpad_values_conflict(3, Some(0), Some(1)));
        assert!(trackpad_values_conflict(3, None, Some(2)));
        assert!(trackpad_values_conflict(4, Some(2), None));
        assert!(trackpad_values_conflict(4, None, Some(1)));

        // Other finger counts -> never shows a note.
        assert!(!trackpad_values_conflict(2, Some(2), Some(2)));
        assert!(!trackpad_values_conflict(5, Some(2), Some(2)));
    }

    #[test]
    fn title_bar_conflict_rule_matches_spec() {
        assert!(!title_bar_action_conflicts(Some("None")));
        assert!(title_bar_action_conflicts(None));
        assert!(title_bar_action_conflicts(Some("Maximize")));
        assert!(title_bar_action_conflicts(Some("Minimize")));
        assert!(title_bar_action_conflicts(Some("Fill")));
        assert!(title_bar_action_conflicts(Some("")));
    }
}
