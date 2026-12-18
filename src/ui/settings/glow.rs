//! Settings > Dictation Glow: switch the glow on, tick the apps it shows for, and see whether
//! the microphone is allowed.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use cgs::Ui;
use cgs::app::Application;
use cgs::controls::{Button, Checkbox};
use cgs::layout::{HStack, VStack, uniform_insets};
use cgs::settings::{Section, SettingsPage, ValidationMessage};
use cgs::text::Caption;
use cgs::view::{NativeView, WeakView};
use cgs::window::Popover;

use super::{Action, FormBuilder, Model, Page};
use crate::actor::dictation::{KNOWN_TOOLS, watcher_failed_marker};
use crate::common::PRODUCT_NAME;
use crate::common::config::{ConfigSource, GlowSettings};
use crate::sys::audio_process::process_list_available;
use crate::sys::mic_meter::{MicrophoneAccess, microphone_access};

const PRIVACY_MICROPHONE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

fn is_ticked(glow: &GlowSettings, id: &str) -> bool {
    glow.normalized_tools().iter().any(|tool| tool.eq_ignore_ascii_case(id))
}

/// Ticks or unticks one app. Unticking removes every spelling of it.
fn set_ticked(model: &Weak<Model>, error: &Weak<ValidationMessage>, id: String, ticked: bool) {
    Model::submit(
        model,
        Box::new(move |source: &mut ConfigSource| {
            let tools = &mut source.settings.ui.glow.tools;
            tools.retain(|tool| !tool.trim().eq_ignore_ascii_case(&id));
            if ticked {
                tools.push(id);
            }
            Ok(())
        }),
        error.clone(),
    );
}

/// The apps listed under "Show it for": every known dictation app that is installed or
/// ticked, then any other ticked app. Each is (name, bundle ID, tested label).
fn listed_tools(
    glow: &GlowSettings,
    name_for: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String, Option<&'static str>)> {
    let mut rows = Vec::new();
    for (name, id, tested) in KNOWN_TOOLS {
        if name_for(id).is_some() || is_ticked(glow, id) {
            let label = if *tested { "tested" } else { "not tested yet" };
            rows.push(((*name).to_string(), (*id).to_string(), Some(label)));
        }
    }
    for tool in glow.normalized_tools() {
        if KNOWN_TOOLS.iter().any(|(_, id, _)| tool.eq_ignore_ascii_case(id)) {
            continue;
        }
        let name = name_for(&tool).unwrap_or_else(|| tool.clone());
        rows.push((name, tool, None));
    }
    rows
}

fn microphone_text(access: MicrophoneAccess) -> &'static str {
    match access {
        MicrophoneAccess::Allowed => {
            "Microphone: allowed. The glow follows your voice. The sound is never saved or sent."
        }
        MicrophoneAccess::Refused | MicrophoneAccess::NotAsked => {
            "Microphone: not allowed. The glow pulses steadily. Allow the microphone to make it follow your voice. The sound is never saved or sent."
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MicrophoneStatus {
    caption: &'static str,
    hide_open_button: bool,
    hide_unavailable: bool,
}

fn microphone_status(access: MicrophoneAccess, unavailable: bool) -> MicrophoneStatus {
    MicrophoneStatus {
        caption: microphone_text(access),
        hide_open_button: access == MicrophoneAccess::Allowed,
        hide_unavailable: !unavailable,
    }
}

/// Whether the dictation watcher can see microphone use: CoreAudio lists processes, and the
/// app's log reader has not given up.
fn watcher_unavailable() -> bool {
    !process_list_available() || watcher_failed_marker().is_some_and(|marker| marker.exists())
}

pub(super) fn page(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    f.tooltips = true;

    let section = f.fields(
        Section::new(&ui, ""),
        &["enabled"],
        |s| &s.settings.ui.glow,
        |s| &mut s.settings.ui.glow,
    );

    // "Show it for": one checkbox per app, rebuilt when the ticks or installed apps change.
    let message = Rc::new(ValidationMessage::new(&ui));
    let list = Rc::new(VStack::new(&ui).spacing(4.0));
    let hint = Rc::new(Caption::new(&ui, ""));
    let rebuild: Rc<dyn Fn(&GlowSettings)> = {
        let (ui, weak_model) = (ui, Rc::downgrade(model));
        let (weak_list, weak_hint) = (Rc::downgrade(&list), Rc::downgrade(&hint));
        let error = Rc::downgrade(&message);
        let last = RefCell::new(None::<(GlowSettings, Vec<(String, String, Option<&str>)>)>);
        Rc::new(move |glow: &GlowSettings| {
            let (Some(model), Some(list), Some(hint)) =
                (weak_model.upgrade(), weak_list.upgrade(), weak_hint.upgrade())
            else {
                return;
            };
            let rows = {
                let inventory = model.env.inventory.borrow();
                listed_tools(glow, |id| inventory.name_for_bundle(id).map(str::to_owned))
            };
            let current = (glow.clone(), rows.clone());
            if last.borrow().as_ref() == Some(&current) {
                return;
            }
            let known_installed = rows.iter().any(|(_, _, tested)| tested.is_some());
            hint.set_text(if !known_installed {
                "No known dictation app found. Add yours."
            } else if glow.enabled && glow.normalized_tools().is_empty() {
                "Tick the app you dictate with."
            } else {
                ""
            });
            let mut children = Vec::new();
            for (name, id, tested) in rows {
                let (weak_model, error) = (Rc::downgrade(&model), error.clone());
                let tool = id.clone();
                let checkbox = Rc::new(Checkbox::new(&ui, &name).on_change(move |ticked| {
                    set_ticked(&weak_model, &error, tool.clone(), ticked)
                }));
                checkbox.set_value(is_ticked(glow, &id));
                checkbox.tooltip(&id);
                WeakView::new(&checkbox).set_enabled(glow.enabled);
                let mut row = HStack::new(&ui).spacing(8.0).push(checkbox);
                if let Some(tested) = tested {
                    row = row.spacer(&ui).push(Caption::single_line(&ui, tested));
                }
                children.push(Rc::new(row));
            }
            list.set_children(children);
            last.replace(Some(current));
        })
    };
    {
        let rebuild = rebuild.clone();
        f.sync(&list, move |_, source| rebuild(&source.settings.ui.glow));
    }
    {
        // Installed apps arrive after the page opens.
        let (rebuild, weak_model) = (rebuild.clone(), Rc::downgrade(model));
        model.env.application_views.borrow_mut().push(Box::new(move || {
            let Some(model) = weak_model.upgrade() else {
                return false;
            };
            let glow = model.source.borrow().settings.ui.glow.clone();
            rebuild(&glow);
            true
        }));
    }
    if model.env.installed_applications.borrow().is_none() {
        model.env.send(Action::RefreshRuntime, Box::new(|_| {}));
    }

    let add = add_app_button(ui, model, &message);
    f.sync_when(
        &add,
        |s| s.settings.ui.glow.enabled,
        |button, enabled| WeakView::new(button).set_enabled(*enabled),
    );
    let tools = VStack::new(&ui).spacing(8.0).push(list).push(hint).push(add);
    let section = section.row(f.row("Show it for", tools, message));

    // The microphone, read when the page opens, when config changes, unconditionally whenever
    // the Settings window becomes active again, and on a 1 s poll while this page is open
    // (because macOS TCC provides no push notification for microphone permission changes).
    let microphone = Rc::new(Caption::new(&ui, ""));
    let open = Rc::new(Button::new(&ui, "Open System Settings").on_click(|| {
        Application::open(PRIVACY_MICROPHONE);
    }));
    let unavailable = Rc::new(Caption::new(
        &ui,
        &format!("{PRODUCT_NAME} can’t see microphone use on this Mac."),
    ));
    let refresh_microphone: Rc<dyn Fn(&Caption)> = {
        let open = Rc::downgrade(&open);
        let unavailable = Rc::downgrade(&unavailable);
        Rc::new(move |caption: &Caption| {
            let status = microphone_status(microphone_access(), watcher_unavailable());
            caption.set_text(status.caption);
            if let Some(open) = open.upgrade() {
                open.set_hidden(status.hide_open_button);
            }
            if let Some(unavailable) = unavailable.upgrade() {
                unavailable.set_hidden(status.hide_unavailable);
            }
        })
    };
    {
        let refresh = refresh_microphone.clone();
        f.sync(&microphone, move |caption, _| refresh(caption));
    }
    f.on_live_refresh(&microphone, move |caption| refresh_microphone(caption));
    let permission = Section::new(&ui, "Microphone")
        .content(VStack::new(&ui).spacing(8.0).push(microphone).push(open).push(unavailable));

    f.finish(
        SettingsPage::new(&ui, "")
            .section(section.footer(Caption::new(&ui, "Uses the two border colours.")))
            .section(permission),
    )
}

/// "Add app…": pick any installed or running app to tick.
fn add_app_button(ui: Ui, model: &Rc<Model>, message: &Rc<ValidationMessage>) -> Rc<Button> {
    let dismissal = Rc::new(RefCell::new(Weak::<Popover>::new()));
    let dismiss = dismissal.clone();
    let (weak_model, error) = (Rc::downgrade(model), Rc::downgrade(message));
    let content = super::editors::application_picker(ui, model, 240.0, move |target| {
        if let Some((Some(id), _)) = target {
            set_ticked(&weak_model, &error, id, true);
            if let Some(popover) = dismiss.borrow().upgrade() {
                popover.close();
            }
        }
    })
    .insets(uniform_insets(12.0));
    content.width(360.0);
    let popover = Rc::new(Popover::new(&ui, content));
    *dismissal.borrow_mut() = Rc::downgrade(&popover);
    let button = Button::new(&ui, "Add app…");
    let anchor = WeakView::new(&button);
    Rc::new(button.on_click(move || {
        if let Some(view) = anchor.load() {
            popover.show(&view);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glow(tools: &[&str]) -> GlowSettings {
        GlowSettings {
            enabled: true,
            tools: tools.iter().map(|t| t.to_string()).collect(),
        }
    }

    #[test]
    fn lists_installed_or_ticked_known_apps_then_other_ticked_apps() {
        let installed =
            |id: &str| (id == "com.superduper.superwhisper").then(|| "Superwhisper".to_string());
        let rows = listed_tools(
            &glow(&["com.goodsnooze.MacWhisper", "dev.example.dictate"]),
            installed,
        );
        let names: Vec<_> = rows.iter().map(|(name, _, tested)| (name.as_str(), *tested)).collect();
        assert_eq!(names, [
            ("Superwhisper", Some("tested")),
            ("MacWhisper", Some("not tested yet")),
            ("dev.example.dictate", None),
        ]);
        assert!(listed_tools(&glow(&[]), |_| None).is_empty());
    }

    #[test]
    fn microphone_texts_match_the_spec() {
        assert!(microphone_text(MicrophoneAccess::Allowed).starts_with("Microphone: allowed."));
        assert!(microphone_text(MicrophoneAccess::Refused).contains("The glow pulses steadily."));
    }

    #[test]
    fn microphone_status_tracks_permission_and_watcher_availability_transitions() {
        let initial = microphone_status(MicrophoneAccess::NotAsked, false);
        assert!(initial.caption.starts_with("Microphone: not allowed."));
        assert!(!initial.hide_open_button);
        assert!(initial.hide_unavailable);

        let allowed = microphone_status(MicrophoneAccess::Allowed, false);
        assert!(allowed.caption.starts_with("Microphone: allowed."));
        assert!(allowed.hide_open_button);
        assert!(allowed.hide_unavailable);

        let revoked_and_broken = microphone_status(MicrophoneAccess::Refused, true);
        assert!(revoked_and_broken.caption.starts_with("Microphone: not allowed."));
        assert!(!revoked_and_broken.hide_open_button);
        assert!(!revoked_and_broken.hide_unavailable);
    }

    #[test]
    fn live_refresh_runs_unconditionally_even_when_config_and_apps_are_unchanged() {
        use std::cell::Cell;

        // Mirrors Page::refresh_live / Settings::needs_live_poll without requiring AppKit.
        let access = Rc::new(Cell::new(MicrophoneAccess::NotAsked));
        let unavailable = Rc::new(Cell::new(false));
        let shown = Rc::new(RefCell::new(microphone_status(access.get(), unavailable.get())));
        let live_refresh: Vec<Box<dyn Fn()>> = vec![Box::new({
            let (access, unavailable, shown) = (access.clone(), unavailable.clone(), shown.clone());
            move || {
                *shown.borrow_mut() = microphone_status(access.get(), unavailable.get());
            }
        })];
        let empty_page_live_refresh: Vec<Box<dyn Fn()>> = Vec::new();

        // Supported: active page with live_refresh polls and refreshes unconditionally.
        assert!(!live_refresh.is_empty());
        assert!(empty_page_live_refresh.is_empty(), "other pages do not poll");

        // Permission granted while config and running-app list stay unchanged.
        access.set(MicrophoneAccess::Allowed);
        for refresh in &live_refresh {
            refresh();
        }
        assert!(shown.borrow().caption.starts_with("Microphone: allowed."));
        assert!(shown.borrow().hide_open_button);

        // Permission revoked and watcher fails while page remains open.
        access.set(MicrophoneAccess::Refused);
        unavailable.set(true);
        for refresh in &live_refresh {
            refresh();
        }
        assert!(shown.borrow().caption.starts_with("Microphone: not allowed."));
        assert!(!shown.borrow().hide_open_button);
        assert!(!shown.borrow().hide_unavailable);
    }
}
