// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use cgs::collection::SettingsList;
use cgs::controls::{
    AddRemoveControl, Button, Checkbox, IconButton, NumberField, Popup, SheetActions,
};
use cgs::image::Image;
use cgs::input::{SearchField, TextField};
use cgs::layout::{
    Disclosure, Divider, GroupBox, HStack, ScrollView, Spacer, VStack, uniform_insets,
};
use cgs::menu::{Menu, MenuItem};
use cgs::settings::{Section, SettingsPage, SettingsRow, Validation, ValidationMessage};
use cgs::text::{Caption, Label, SectionTitle};
use cgs::view::{Metrics, NativeControl, NativeView, PageHost, WeakView};
use cgs::window::Popover;
use cgs::{CGPoint, Insets, Ui};
use objc2_app_kit::NSAccessibility;

use super::pages::{layouts, optional_number};
use super::*;
use crate::common::config::*;

/// Workspace records use a native collection and a small attached detail editor.
type WorkspaceEntry = (usize, String, Option<LayoutMode>);

/// Retain only the open editor, so its controls stay synchronized with ConfigActor.
fn record_editor(
    ui: Ui,
    model: &Rc<Model>,
    title: &str,
    build: impl FnOnce(&Rc<Model>) -> Page,
    scrolling: bool,
) {
    record_editor_with_delete(ui, model, title, build, scrolling, None);
}

fn record_editor_with_delete(
    ui: Ui,
    model: &Rc<Model>,
    title: &str,
    build: impl FnOnce(&Rc<Model>) -> Page,
    scrolling: bool,
    delete_rule: Option<usize>,
) {
    let parent = model.env.window.borrow().clone();
    if !parent.is_open() {
        return;
    }
    let draft = model.draft();
    let page = Rc::new(build(&draft));
    page.synchronize(&draft);
    *draft.draft.as_ref().unwrap().page.borrow_mut() = Some(page.clone());
    let weak = Rc::downgrade(model);
    let cancel = Rc::new(SheetActions::new(&ui));
    cancel.set_on_cancel(move || {
        if let Some(model) = weak.upgrade() {
            model.close_sheet();
        }
    });
    cancel.set_changed(draft.draft.as_ref().is_some_and(|d| *draft.source.borrow() != d.base));
    let dirty_cancel = Rc::downgrade(&cancel);
    *draft.draft.as_ref().unwrap().changed.borrow_mut() = Some(Box::new(move |dirty| {
        if let Some(cancel) = dirty_cancel.upgrade() {
            cancel.set_changed(dirty);
        }
    }));
    let message = Rc::new(ValidationMessage::new(&ui));
    let error = Rc::downgrade(&message);
    let weak = Rc::downgrade(model);
    let weak_draft = Rc::downgrade(&draft);
    cancel.set_on_done(move || {
        // Commit the field editor before reading the draft, including numeric fields.
        let (Some(model), Some(draft)) = (weak.upgrade(), weak_draft.upgrade()) else {
            return;
        };
        if model.sheet.borrow().as_ref().is_some_and(|sheet| !sheet.end_editing()) {
            return;
        }
        let value = draft.source.borrow().clone();
        let base = draft.draft.as_ref().unwrap().base.clone();
        if value == base {
            model.close_sheet();
            return;
        }
        let weak = Rc::downgrade(&model);
        let error = error.clone();
        model.submit_edit(
            Box::new(move |source| {
                if *source != *base {
                    return Err(
                        "Settings changed elsewhere. Cancel and reopen this editor to try again."
                            .into(),
                    );
                }
                *source = value.as_ref().clone();
                Ok(())
            }),
            Box::new(move |result| {
                if let Some(model) = weak.upgrade() {
                    match result {
                        Ok(()) => {
                            model.close_sheet();
                        }
                        Err(text) => {
                            if let Some(error) = error.upgrade() {
                                error.set_validation(&Validation::Error(text));
                            }
                        }
                    }
                }
            }),
        );
    });
    let footer: Rc<dyn NativeView> = if let Some(index) = delete_rule {
        let weak = Rc::downgrade(model);
        let base = draft.draft.as_ref().unwrap().base.clone();
        let error = Rc::downgrade(&message);
        let delete = Button::new(&ui, "Delete Rule").on_click(move || {
            let Some(model) = weak.upgrade() else { return };
            let base = base.clone();
            let weak = Rc::downgrade(&model);
            let error = error.clone();
            model.submit_edit(
                Box::new(move |source| {
                    if *source != *base {
                        return Err(
                            "Settings changed elsewhere. Reopen this rule before deleting it."
                                .into(),
                        );
                    }
                    source.virtual_workspaces.app_rules.remove(index);
                    Ok(())
                }),
                Box::new(move |result| {
                    if let Some(model) = weak.upgrade() {
                        match result {
                            Ok(()) => model.close_sheet(),
                            Err(text) => {
                                if let Some(error) = error.upgrade() {
                                    error.set_validation(&Validation::Error(text));
                                }
                            }
                        }
                    }
                }),
            );
        });
        delete
            .ns_button()
            .setContentTintColor(Some(&objc2_app_kit::NSColor::systemRedColor()));
        Rc::new(HStack::new(&ui).push(delete).spacer(&ui).push(cancel))
    } else {
        cancel
    };
    let sheet = cgs::settings::editor_sheet(
        &ui,
        title,
        page.view.clone(),
        scrolling.then_some(430.0),
        message,
        footer,
    );
    model.sheet.borrow_mut().take();
    *model.sheet_model.borrow_mut() = Some(draft);
    sheet.show(&parent);
    *model.sheet.borrow_mut() = Some(sheet);
}

pub(super) fn workspaces(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let mode = VirtualWorkspaceSettings::field("mode").unwrap();
    let separate = f.switch(
        mode.title,
        |s| s.virtual_workspaces.mode == WorkspaceMode::PerDisplay,
        |s, on| {
            s.virtual_workspaces.mode = if on {
                WorkspaceMode::PerDisplay
            } else {
                WorkspaceMode::Global
            };
        },
    );
    let separate = f.schema_metadata(separate, mode, |s| &s.virtual_workspaces);
    let mut section = f.schema_rows(
        Section::new(&ui, "Workspace behavior").row(separate),
        "",
        |s| &s.virtual_workspaces,
        |s| &mut s.virtual_workspaces,
    );
    let defaults = workspace_popup(
        &mut f,
        "Default workspace",
        false,
        |s| Some(WorkspaceSelector::Index(s.virtual_workspaces.default_workspace)),
        |s, v| {
            if let Some(WorkspaceSelector::Index(i)) = v {
                s.virtual_workspaces.default_workspace = i;
            }
        },
    );
    section = section.row(defaults);
    let selected = Rc::new(Cell::new(None));
    let weak = Rc::downgrade(model);
    let edit_workspace: Rc<dyn Fn(usize)> = Rc::new(move |index| {
        if let Some(model) = weak.upgrade() {
            record_editor(
                ui,
                &model,
                &workspace_name(&model.source.borrow(), index),
                |draft| {
                    if index == draft.source.borrow().virtual_workspaces.default_workspace_count {
                        Arc::make_mut(&mut draft.source.borrow_mut())
                            .virtual_workspaces
                            .resize(index + 1);
                    }
                    workspace_detail(ui, draft, index)
                },
                false,
            );
        }
    });
    let open_added = edit_workspace.clone();
    let table = Rc::new(
        SettingsList::<WorkspaceEntry>::new(
            &ui,
            |item| item.1.clone(),
            |(i, name, layout): &WorkspaceEntry| {
                let layout = layout.map(super::pages::layout_title).unwrap_or("Default layout");
                if name == &format!("Workspace {}", i + 1) {
                    layout.to_string()
                } else {
                    format!("Workspace {} · {}", i + 1, layout)
                }
            },
        )
        .empty_message("No workspaces")
        .full_length()
        .symbol("rectangle.on.rectangle")
        .on_open(move |index| edit_workspace(index)),
    );
    let message = Rc::new(ValidationMessage::new(&ui));
    let weak = Rc::downgrade(model);
    let error = Rc::downgrade(&message);
    let weak_remove = weak.clone();
    let remove_error = error.clone();
    let remove_selected = selected.clone();
    let actions = Rc::new(
        AddRemoveControl::new(&ui)
            .on_add(move || {
                if let Some(model) = weak.upgrade() {
                    let index = model.source.borrow().virtual_workspaces.default_workspace_count;
                    if index >= MAX_WORKSPACES {
                        if let Some(error) = error.upgrade() {
                            error.set_validation(&Validation::Error(format!(
                                "Use at most {MAX_WORKSPACES} workspaces."
                            )));
                        }
                    } else {
                        open_added(index);
                    }
                }
            })
            .on_remove(move || {
                if let Some(index) = remove_selected.get() {
                    Model::submit(
                        &weak_remove,
                        Box::new(move |s| {
                            let i = index;
                            if i + 1 != s.virtual_workspaces.default_workspace_count {
                                return Err("Only the last workspace can be removed.".into());
                            }
                            if i == 0 {
                                return Err("Keep at least one workspace.".into());
                            }
                            s.virtual_workspaces.resize(i);
                            Ok(())
                        }),
                        remove_error.clone(),
                    );
                }
            }),
    );
    let weak_actions = Rc::downgrade(&actions);
    let weak_model = Rc::downgrade(model);
    let selection = selected.clone();
    table.set_on_select(move |index| {
        selection.set(index);
        if let (Some(actions), Some(model)) = (weak_actions.upgrade(), weak_model.upgrade()) {
            actions.set_remove_enabled(index.is_some_and(|i| {
                i > 0 && i + 1 == model.source.borrow().virtual_workspaces.default_workspace_count
            }));
        }
    });
    let weak_table = Rc::downgrade(&table);
    let weak_actions = Rc::downgrade(&actions);
    f.sync.push(Box::new(move |source| {
        let s = source;
        let values: Vec<WorkspaceEntry> = {
            (0..s.virtual_workspaces.default_workspace_count)
                .map(|i| {
                    (
                        i,
                        workspace_name(s, i),
                        Some(workspace_layout(s, i).unwrap_or(s.settings.layout.mode)),
                    )
                })
                .collect()
        };
        if let Some(table) = weak_table.upgrade() {
            let index = selected.get().filter(|i| *i < values.len());
            table.set_rows_if_changed(values);
            table.set_selected(index);
        }
        if let Some(actions) = weak_actions.upgrade() {
            actions.set_remove_enabled(selected.get().is_some_and(|i| {
                i > 0 && i + 1 == source.virtual_workspaces.default_workspace_count
            }));
        }
    }));
    f.finish(
        SettingsPage::new(&ui, "")
            .section(section)
            .section(Section::new(&ui, "Workspaces").content(table).footer(message))
            .bottom_bar(HStack::new(&ui).push(actions).spacer(&ui)),
    )
}

pub(super) fn workspace_detail(ui: Ui, model: &Rc<Model>, i: usize) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let name = f.text(
        "Name",
        move |s| s.virtual_workspaces.workspace_names.get(i).cloned().unwrap_or_default(),
        move |s, v| {
            let old = s.virtual_workspaces.workspace_names.get(i).cloned();
            if s.virtual_workspaces.workspace_names.len() <= i {
                s.virtual_workspaces.workspace_names.resize(i + 1, String::new());
            }
            s.virtual_workspaces.workspace_names[i] = v.clone();
            if let Some(old) = old.filter(|v| !v.is_empty()) {
                for rule in &mut s.virtual_workspaces.workspace_rules {
                    if rule.workspace == WorkspaceSelector::Name(old.clone()) {
                        rule.workspace = WorkspaceSelector::Index(i);
                    }
                }
                for rule in &mut s.virtual_workspaces.app_rules {
                    if rule.workspace == Some(WorkspaceSelector::Name(old.clone())) {
                        rule.workspace = Some(WorkspaceSelector::Index(i));
                    }
                }
            }
            while s.virtual_workspaces.workspace_names.last().is_some_and(String::is_empty) {
                s.virtual_workspaces.workspace_names.pop();
            }
            Ok(())
        },
    );
    let values = layouts().to_vec();
    let layout = f.inherited_popup(
        "Layout",
        values,
        move |s| workspace_layout(s, i),
        |s| s.settings.layout.mode,
        move |s, mode| set_workspace_layout(s, i, mode),
    );
    let display = workspace_display_row(&mut f, model, i);
    f.finish(
        VStack::new(&ui)
            .spacing(16.0)
            .push(Section::new(&ui, "").row(name).row(layout))
            .push(display),
    )
}

/// The list is ordered intent; all mutations use the workspace sheet's draft.
fn workspace_display_row(f: &mut FormBuilder, model: &Rc<Model>, i: usize) -> Section {
    type Entry = (String, String, String);
    struct State {
        this: Weak<State>,
        ui: Ui,
        model: Weak<Model>,
        menu: Menu,
        list: std::cell::OnceCell<Rc<SettingsList<Entry>>>,
        controls: std::cell::OnceCell<Rc<AddRemoveControl>>,
        edit: std::cell::OnceCell<Rc<IconButton>>,
        field: Rc<TextField>,
        editing: RefCell<Option<String>>,
        status: Caption,
        message: Rc<ValidationMessage>,
        active: Cell<bool>,
    }
    impl State {
        fn change(&self, i: usize, edit: impl FnOnce(&mut Vec<String>) + Send + 'static) {
            if !self.active.get() {
                return;
            }
            Model::submit(
                &self.model,
                Box::new(move |s| {
                    let mut values = workspace_display(s, i).to_vec();
                    edit(&mut values);
                    set_workspace_display(s, i, values);
                    Ok(())
                }),
                Rc::downgrade(&self.message),
            );
        }

        fn enter(&self, value: Option<String>) {
            if !self.active.get() {
                return;
            }
            self.field.set_value(value.as_deref().unwrap_or(""));
            *self.editing.borrow_mut() = value;
            self.field.set_hidden(false);
            self.field.focus();
        }

        fn submit(&self, i: usize, value: &str) {
            if self.field.ns_view().isHidden() {
                return;
            }
            self.field.set_hidden(true);
            let value = value.trim().to_owned();
            let old = self.editing.borrow_mut().take();
            if value.is_empty() {
                return;
            }
            self.change(i, move |values| {
                if values.contains(&value) {
                    return;
                }
                if let Some(index) = old.and_then(|old| values.iter().position(|v| *v == old)) {
                    values[index] = value;
                } else {
                    values.push(value);
                }
            });
        }

        fn selected(&self) -> Option<String> {
            let list = self.list.get()?;
            list.row(list.selection()?).map(|entry| entry.0)
        }

        fn add_item(&self, ui: &Ui, i: usize, title: &str, value: String, saved: &[String]) {
            let owner = self.this.clone();
            let added = saved.contains(&value);
            let item = MenuItem::new(ui, title).on_click(move || {
                if let Some(state) = owner.upgrade() {
                    let value = value.clone();
                    state.change(i, move |values| {
                        if !values.contains(&value) {
                            values.push(value);
                        }
                    });
                }
            });
            item.set_checked(added);
            item.set_enabled(!added);
            self.menu.add(item);
        }

        fn refresh(&self, source: &ConfigSource, i: usize) {
            let (Some(model), Some(list)) = (self.model.upgrade(), self.list.get()) else {
                return;
            };
            let ui = self.ui;
            let displays = model.env.displays.borrow();
            let saved = workspace_display(source, i);
            list.set_rows_if_changed(
                saved
                    .iter()
                    .map(|value| {
                        if let Some(title) = display_preference_title(value) {
                            return (value.clone(), title.into(), String::new());
                        }
                        if let Some(name) = display_name(&displays, value).or_else(|| {
                            displays
                                .iter()
                                .any(|d| d.name.as_deref() == Some(value))
                                .then(|| value.clone())
                        }) {
                            return (value.clone(), name, String::new());
                        }
                        let uuid = value.len() == 36
                            && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
                        if uuid {
                            let id = &value[..8];
                            (
                                value.clone(),
                                "Unknown Display".into(),
                                format!("Not connected · {id}"),
                            )
                        } else {
                            (value.clone(), value.clone(), "Not connected".into())
                        }
                    })
                    .collect(),
            );
            self.menu.clear();
            self.menu.add_section_header("Connected Displays");
            for display in displays.iter() {
                let title = display_name(&displays, &display.display_uuid).unwrap_or_default();
                self.add_item(&ui, i, &title, display.display_uuid.clone(), saved);
            }
            self.menu.add_section_header("Automatic");
            for value in ["builtin", "left", "right", "top", "bottom"] {
                let title = display_preference_title(value).unwrap_or_default();
                self.add_item(&ui, i, title, value.into(), saved);
            }
            self.menu.add_separator();
            let owner = self.this.clone();
            self.menu.add(MenuItem::new(&ui, "Other Display…").on_click(move || {
                if let Some(state) = owner.upgrade() {
                    state.enter(None);
                }
            }));
            let active = source.virtual_workspaces.mode == WorkspaceMode::Global;
            self.active.set(active);
            list.ns_table_view().setEnabled(active);
            self.field.set_enabled(active);
            if !active {
                self.field.set_hidden(true);
            }
            let selected = active && list.selection().is_some();
            if let Some(controls) = self.controls.get() {
                WeakView::new(&**controls).set_enabled(active);
                controls.set_remove_enabled(selected);
            }
            if let Some(edit) = self.edit.get() {
                edit.set_enabled(selected);
            }
            self.status.set_text(if active {
                "Uses the first connected display in the list. Drag to reorder."
            } else {
                "To use display preferences, turn off “Displays have separate workspaces.”"
            });
        }
    }
    let ui = f.ui;
    let state = Rc::new_cyclic(|weak: &Weak<State>| {
        let owner = weak.clone();
        let field = Rc::new(
            TextField::new(&ui).placeholder("Display UUID or name").on_commit(move |value| {
                if let Some(state) = owner.upgrade() {
                    state.submit(i, &value);
                }
            }),
        );
        field.accessibility_label("Display UUID or name");
        field.set_hidden(true);
        let menu = Menu::new(&ui);
        menu.ns_menu().setAutoenablesItems(false);
        State {
            this: weak.clone(),
            ui,
            model: Rc::downgrade(model),
            menu,
            list: Default::default(),
            controls: Default::default(),
            edit: Default::default(),
            field,
            editing: RefCell::default(),
            status: Caption::new(&ui, ""),
            message: Rc::new(ValidationMessage::new(&ui)),
            active: Cell::new(false),
        }
    });
    let owner = Rc::downgrade(&state);
    let list = Rc::new(
        SettingsList::<Entry>::new(&ui, |entry| entry.1.clone(), |entry| entry.2.clone())
            .empty_message("Any display")
            .full_length()
            .symbol("display")
            .reorderable(true)
            .on_reorder(move |from, to| {
                if let Some(state) = owner.upgrade() {
                    state.change(i, move |values| {
                        if from < values.len() && to < values.len() {
                            let value = values.remove(from);
                            values.insert(to, value);
                        }
                    });
                }
            }),
    );
    list.ns_table_view()
        .setAccessibilityLabel(Some(&objc2_foundation::NSString::from_str(
            "Display Preferences",
        )));
    _ = state.list.set(list.clone());
    let add_owner = Rc::downgrade(&state);
    let owner = Rc::downgrade(&state);
    let controls = Rc::new(
        AddRemoveControl::new(&ui)
            .on_add(move || {
                let Some(state) = add_owner.upgrade() else { return };
                let Some(controls) = state.controls.get() else { return };
                let Some(add) = controls.ns_view().subviews().firstObject() else {
                    return;
                };
                let y = if add.isFlipped() {
                    add.bounds().size.height + 4.0
                } else {
                    -4.0
                };
                state.menu.popup(CGPoint::new(0.0, y), &add);
            })
            .on_remove(move || {
                if let Some(state) = owner.upgrade()
                    && let Some(value) = state.selected()
                {
                    state.change(i, move |values| values.retain(|v| *v != value));
                }
            }),
    );
    if let Some(add) = controls.ns_view().subviews().firstObject() {
        add.setAccessibilityLabel(Some(&objc2_foundation::NSString::from_str(
            "Add Display Preference",
        )));
        // The button retains the menu; this also exposes it to secondary clicks.
        unsafe { add.setMenu(Some(state.menu.ns_menu())) };
    }
    let owner = Rc::downgrade(&state);
    let edit = Rc::new(
        IconButton::new(&ui, "pencil", "Edit Display Preference").on_click(move || {
            if let Some(state) = owner.upgrade()
                && let Some(value) = state.selected()
            {
                state.enter(Some(value));
            }
        }),
    );
    _ = state.controls.set(controls.clone());
    _ = state.edit.set(edit.clone());
    let owner = Rc::downgrade(&state);
    list.set_on_select(move |selected| {
        if let Some(state) = owner.upgrade() {
            let enabled = state.active.get() && selected.is_some();
            if let Some(controls) = state.controls.get() {
                controls.set_remove_enabled(enabled);
            }
            if let Some(edit) = state.edit.get() {
                edit.set_enabled(enabled);
            }
        }
    });
    let owner = Rc::downgrade(&state);
    f.sync.push(Box::new(move |source| {
        if let Some(state) = owner.upgrade() {
            state.refresh(source, i);
        }
    }));
    let control = VStack::new(&ui)
        .spacing(8.0)
        .push(list)
        .push(HStack::new(&ui).push(controls).push(Spacer::new(&ui)).push(edit))
        .push(state.field.clone())
        .push(objc2::Message::retain(state.status.ns_view()));
    let message = state.message.clone();
    Section::new(&ui, "Display Preferences")
        .content(VStack::new(&ui).spacing(4.0).push(control.keep(state)).push(message))
}

fn display_preference_title(value: &str) -> Option<&'static str> {
    Some(match value {
        "builtin" => "Built-in Display",
        "left" => "Leftmost Display",
        "right" => "Rightmost Display",
        "top" => "Topmost Display",
        "bottom" => "Bottommost Display",
        _ => return None,
    })
}

fn selector_matches(selector: &WorkspaceSelector, i: usize, name: Option<&str>) -> bool {
    match selector {
        WorkspaceSelector::Index(index) => *index == i,
        WorkspaceSelector::Name(n) => Some(n.as_str()) == name,
    }
}
/// Change only this property's effective rule. Clearing removes every matching
/// override so an earlier rule cannot unexpectedly become effective again.
fn edit_workspace_rule<T>(
    s: &mut ConfigSource,
    i: usize,
    property: fn(&mut WorkspaceLayoutRule) -> &mut Option<T>,
    value: Option<T>,
) {
    let name = s.virtual_workspaces.workspace_name(i);
    let rules = &mut s.virtual_workspaces.workspace_rules;
    let matches = |r: &WorkspaceLayoutRule| selector_matches(&r.workspace, i, Some(&name));
    let target = rules.iter_mut().rposition(|r| matches(r) && property(r).is_some());
    if let Some(value) = value {
        if let Some(index) = target.or_else(|| rules.iter().rposition(matches)) {
            *property(&mut rules[index]) = Some(value);
        } else {
            let mut rule = WorkspaceLayoutRule {
                floating: None,
                workspace: WorkspaceSelector::Name(name),
                layout: None,
                display: None,
            };
            *property(&mut rule) = Some(value);
            rules.push(rule);
        }
    } else {
        for rule in rules.iter_mut().filter(|r| matches(r)) {
            *property(rule) = None;
        }
        rules.retain(|rule| {
            !matches(rule)
                || rule.layout.is_some()
                || rule.floating.is_some()
                || rule.display.is_some()
        });
    }
}

/// Give workspace `i` its own layout, or let it follow the default with `None`.
pub(super) fn set_workspace_layout(s: &mut ConfigSource, i: usize, mode: Option<LayoutMode>) {
    edit_workspace_rule(s, i, |rule| &mut rule.layout, mode);
}

/// Set ordered display intent; an empty collection removes the display property.
pub(super) fn set_workspace_display(s: &mut ConfigSource, i: usize, display: Vec<String>) {
    edit_workspace_rule(
        s,
        i,
        |rule| &mut rule.display,
        (!display.is_empty()).then_some(display),
    );
}

/// Ordered preferences from the last matching display rule, independently of layout.
pub(super) fn workspace_display(s: &ConfigSource, i: usize) -> &[String] {
    let name = s.virtual_workspaces.workspace_name(i);
    s.virtual_workspaces
        .workspace_rules
        .iter()
        .rev()
        .filter(|r| selector_matches(&r.workspace, i, Some(&name)))
        .find_map(|r| r.display.as_deref())
        .unwrap_or_default()
}

/// The layout workspace `i` sets for itself, if any.
pub(super) fn workspace_layout(s: &ConfigSource, i: usize) -> Option<LayoutMode> {
    let name = s.virtual_workspaces.workspace_name(i);
    s.virtual_workspaces
        .workspace_rules
        .iter()
        .rev()
        .filter(|r| selector_matches(&r.workspace, i, Some(&name)))
        .find_map(|r| r.layout)
}
pub(super) fn workspace_name(s: &ConfigSource, i: usize) -> String {
    s.virtual_workspaces.workspace_name(i)
}

fn workspace_popup(
    f: &mut FormBuilder,
    title: &str,
    optional: bool,
    get: impl Fn(&ConfigSource) -> Option<WorkspaceSelector> + 'static,
    set: impl Fn(&mut ConfigSource, Option<WorkspaceSelector>) + Copy + Send + 'static,
) -> SettingsRow {
    let message = Rc::new(ValidationMessage::new(&f.ui));
    let error = Rc::downgrade(&message);
    let model = f.model.clone();
    let input = Rc::new(Popup::new(&f.ui).on_change(move |i| {
        let target = if optional && i == 0 {
            None
        } else {
            Some(WorkspaceSelector::Index(i - usize::from(optional)))
        };
        Model::submit(
            &model,
            Box::new(move |s| {
                set(s, target);
                Ok(())
            }),
            error.clone(),
        );
    }));
    let weak = Rc::downgrade(&input);
    f.sync.push(Box::new(move |s| {
        if let Some(input) = weak.upgrade() {
            let mut names = Vec::new();
            if optional {
                names.push("Current workspace".into());
            }
            names.extend(
                (0..s.virtual_workspaces.default_workspace_count)
                    .map(|i| format!("{} · {}", i + 1, workspace_name(s, i))),
            );
            input.set_items(&names);
            let selection = match get(s) {
                Some(WorkspaceSelector::Index(i)) => i + usize::from(optional),
                Some(WorkspaceSelector::Name(n)) => s
                    .virtual_workspaces
                    .workspace_names
                    .iter()
                    .position(|v| *v == n)
                    .map(|i| i + usize::from(optional))
                    .unwrap_or(0),
                None => 0,
            };
            input.set_selected(selection);
        }
    }));
    f.row(title, input, message)
}

pub(super) fn rules(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let visible = Rc::new(RefCell::new(Vec::<usize>::new()));
    let query = Rc::new(RefCell::new(String::new()));
    let filter = Rc::new(Cell::new(0usize));
    let message = Rc::new(ValidationMessage::new(&ui));
    let weak = Rc::downgrade(model);
    let edit_rule: Rc<dyn Fn(usize)> = Rc::new(move |index| {
        if let Some(model) = weak.upgrade() {
            let title = model
                .source
                .borrow()
                .virtual_workspaces
                .app_rules
                .get(index)
                .map(|rule| rule_name(&model, rule))
                .unwrap_or_else(|| "App Rule".into());
            record_editor_with_delete(
                ui,
                &model,
                &title,
                |draft| rule_detail(ui, draft, index),
                true,
                Some(index),
            );
        }
    });
    let edit_record = edit_rule;
    let indices = visible.clone();
    let edit_rule: Rc<dyn Fn(usize)> = Rc::new(move |row| {
        if let Some(&index) = indices.borrow().get(row) {
            edit_record(index);
        }
    });
    let action = edit_rule.clone();
    let app_names = Rc::downgrade(model);
    let table = Rc::new(
        SettingsList::<AppWorkspaceRule>::new(
            &ui,
            move |rule| {
                app_names
                    .upgrade()
                    .map(|model| rule_name(&model, rule))
                    .unwrap_or_else(|| rule_summary(rule))
            },
            rule_behavior,
        )
        .full_length()
        .empty_message("No matching rules")
        .symbol("app")
        .images(application_icons(model, |rule: &AppWorkspaceRule| {
            rule.app_id.as_deref()
        }))
        .on_open(move |index| action(index))
        .reorderable(true)
        .on_reorder({
            let weak = Rc::downgrade(model);
            let error = Rc::downgrade(&message);
            let indices = visible.clone();
            move |from, to| {
                let indices = indices.borrow();
                let (Some(&from), Some(&to)) = (indices.get(from), indices.get(to)) else {
                    return;
                };
                Model::submit(
                    &weak,
                    Box::new(move |s| {
                        let rules = &mut s.virtual_workspaces.app_rules;
                        if from < rules.len() && to < rules.len() {
                            let rule = rules.remove(from);
                            rules.insert(to, rule);
                        }
                        Ok(())
                    }),
                    error.clone(),
                )
            }
        }),
    );
    let weak_table = Rc::downgrade(&table);
    if model.env.installed_applications.borrow().is_none() {
        model.env.send(Action::RefreshRuntime, Box::new(|_| {}));
    }
    let edit_action = edit_rule.clone();
    let edit = IconButton::new(&ui, "pencil", "Edit Rule…").on_click(move || {
        if let Some(index) = weak_table.upgrade().and_then(|table| table.selection()) {
            edit_action(index);
        }
    });
    let weak = Rc::downgrade(model);
    let add = Button::new(&ui, "Add").symbol("plus").on_click(move || {
        if let Some(model) = weak.upgrade() {
            add_rule(ui, &model);
        }
    });
    add.accessibility_label("Add App Rule…");
    add.tooltip("Add App Rule…");
    let weak = Rc::downgrade(model);
    let weak_table = Rc::downgrade(&table);
    let error = Rc::downgrade(&message);
    let indices = visible.clone();
    let remove_rule: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(index) = weak_table
            .upgrade()
            .and_then(|table| table.selection())
            .and_then(|row| indices.borrow().get(row).copied())
        {
            Model::submit(
                &weak,
                Box::new(move |s| {
                    if index < s.virtual_workspaces.app_rules.len() {
                        s.virtual_workspaces.app_rules.remove(index);
                    }
                    Ok(())
                }),
                error.clone(),
            );
        }
    });
    let action = remove_rule.clone();
    let remove = Rc::new(IconButton::new(&ui, "trash", "Remove Rule").on_click(move || action()));
    let weak_table = Rc::downgrade(&table);
    table.set_context_menu(
        Menu::new(&ui)
            .item(MenuItem::new(&ui, "Edit Rule…").on_click(move || {
                if let Some(index) = weak_table.upgrade().and_then(|table| table.selection()) {
                    edit_rule(index);
                }
            }))
            .item(MenuItem::new(&ui, "Remove").on_click(move || remove_rule())),
    );
    remove.set_enabled(false);
    edit.set_enabled(false);
    let weak_remove = Rc::downgrade(&remove);
    let weak_edit = WeakView::new(&edit);
    table.set_on_select(move |selection| {
        if let Some(remove) = weak_remove.upgrade() {
            remove.set_enabled(selection.is_some());
        }
        weak_edit.set_enabled(selection.is_some());
    });
    let weak_table = Rc::downgrade(&table);
    let weak_model = Rc::downgrade(model);
    let indices = visible.clone();
    let search_query = query.clone();
    let search_index = Rc::new(RefCell::new(std::cell::OnceCell::new()));
    let cached_index = search_index.clone();
    let indexed_revision = Cell::new(None);
    let selected_filter = filter.clone();
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let (Some(model), Some(table)) = (weak_model.upgrade(), weak_table.upgrade()) else {
            return;
        };
        let source = model.source.borrow();
        let query = search_query.borrow();
        let revision = model.source_revision.get();
        if indexed_revision.replace(Some(revision)) != Some(revision) {
            cached_index.borrow_mut().take();
        }
        let cached_index = cached_index.borrow();
        let metadata = (!query.is_empty()).then(|| {
            cached_index.get_or_init(|| {
                source
                    .virtual_workspaces
                    .app_rules
                    .iter()
                    .map(|rule| {
                        format!(
                            "{} {} {} {rule:?}",
                            rule_name(&model, rule),
                            rule_summary(rule),
                            rule_behavior(rule)
                        )
                        .to_lowercase()
                    })
                    .collect::<Vec<_>>()
            })
        });
        let matches: Vec<_> = source
            .virtual_workspaces
            .app_rules
            .iter()
            .enumerate()
            .filter(|(row, rule)| {
                let kind = match selected_filter.get() {
                    0 => true,
                    index => match &rule.workspace {
                        Some(WorkspaceSelector::Index(workspace)) => *workspace == index - 1,
                        Some(WorkspaceSelector::Name(name)) => {
                            *name == workspace_name(&source, index - 1)
                        }
                        None => false,
                    },
                };
                kind && metadata.is_none_or(|metadata| metadata[*row].contains(query.as_str()))
            })
            .collect();
        drop(cached_index);
        *indices.borrow_mut() = matches.iter().map(|(index, _)| *index).collect();
        table.set_rows_if_changed(matches.into_iter().map(|(_, rule)| rule.clone()).collect());
    });
    let names = Rc::downgrade(&table);
    let inventory_refresh = Rc::downgrade(&refresh);
    let inventory_index = search_index;
    model.env.application_views.borrow_mut().push(Box::new(move || {
        let (Some(table), Some(refresh)) = (names.upgrade(), inventory_refresh.upgrade()) else {
            return false;
        };
        inventory_index.borrow_mut().take();
        refresh();
        table.reload();
        true
    }));
    let update = refresh.clone();
    f.sync.push(Box::new(move |_| update()));
    let update = refresh.clone();
    let search = SearchField::new(&ui).placeholder("Search rules").on_change(move |value| {
        *query.borrow_mut() = value.to_lowercase();
        update();
    });
    let menu = Menu::new(&ui);
    let mut filter_items = Vec::new();
    let mut choices = vec!["All workspaces".to_owned()];
    choices.extend(
        (0..model.source.borrow().virtual_workspaces.default_workspace_count)
            .map(|index| workspace_name(&model.source.borrow(), index)),
    );
    for (index, title) in choices.into_iter().enumerate() {
        let filter = filter.clone();
        let update = refresh.clone();
        let item = MenuItem::new(&ui, &title).on_click(move || {
            filter.set(index);
            update();
        });
        filter_items.push(item.weak());
        menu.add(item);
    }
    let menu = menu.on_tracking(move |_| {
        for (index, item) in filter_items.iter().enumerate() {
            item.set_checked(filter.get() == index);
        }
    });
    let header = Rc::new(cgs::settings::ShortcutPresentation::toolbar(
        &ui,
        add,
        Popup::actions(&ui, "Filter rules by workspace", menu),
    ));
    let mut page = f.finish(
        SettingsPage::new(&ui, "")
            .subtitle(
                "Choose which windows Rift manages and where they open. Drag rules to change their order.",
            )
            .section(search)
            .section(table)
            .bottom_bar(HStack::new(&ui).push(remove).spacer(&ui).push(edit))
            .section(message),
    );
    page.header = Some(header);
    page
}

fn rule_behavior(rule: &AppWorkspaceRule) -> String {
    let mut parts = vec![if rule.manage == Some(false) {
        "Ignore".into()
    } else if rule.floating {
        "Floating".into()
    } else if rule.manage == Some(true) {
        "Manage".into()
    } else {
        "Automatic".into()
    }];
    if let Some(workspace) = &rule.workspace {
        parts.push(match workspace {
            WorkspaceSelector::Index(index) => format!("Workspace {}", index + 1),
            WorkspaceSelector::Name(name) => name.clone(),
        });
    }
    if rule.focus {
        parts.push("Focus".into());
    }
    parts.join(" · ")
}

use super::applications::{AppMatch, Choice};

/// One application search/list used by both matcher editors.
fn application_picker(
    ui: Ui,
    model: &Rc<Model>,
    height: f64,
    mut choose: impl FnMut(Option<AppMatch>) + 'static,
) -> VStack {
    let refreshing = Rc::new(Cell::new(false));
    let selecting = refreshing.clone();
    let list = Rc::new(
        SettingsList::new(
            &ui,
            |app: &Rc<Choice>| app.name.clone(),
            |app| app.target.0.clone().unwrap_or_default(),
        )
        .empty_message("No matching applications")
        .fit_content(height)
        .symbol("app")
        .images(application_icons(model, |app: &Rc<Choice>| {
            app.target.0.as_deref()
        }))
        .on_select_item(move |app| {
            if !selecting.get() {
                choose(app.map(|app| app.target.clone()));
            }
        }),
    );
    list.set_rows(model.env.inventory.borrow().matching(""));
    let weak_env = Rc::downgrade(&model.env);
    let weak_list = Rc::downgrade(&list);
    let search = Rc::new(
        SearchField::new(&ui)
            .placeholder("Search by app name or bundle identifier")
            .on_change(move |query| {
                if let (Some(env), Some(list)) = (weak_env.upgrade(), weak_list.upgrade()) {
                    list.set_selected(None);
                    list.set_rows(env.inventory.borrow().matching(&query.trim().to_lowercase()));
                }
            }),
    );
    let weak_env = Rc::downgrade(&model.env);
    let weak_list = Rc::downgrade(&list);
    let weak_search = Rc::downgrade(&search);
    model.env.application_views.borrow_mut().push(Box::new(move || {
        let (Some(env), Some(list), Some(search)) =
            (weak_env.upgrade(), weak_list.upgrade(), weak_search.upgrade())
        else {
            return false;
        };
        let rows = env.inventory.borrow().matching(&search.get_value().trim().to_lowercase());
        let selected = list
            .selected_row()
            .and_then(|selected| rows.iter().position(|app| app.target == selected.target));
        // Native reload/selection notifications must not change the user's matcher.
        refreshing.set(true);
        list.set_rows_if_changed(rows);
        list.set_selected(selected);
        refreshing.set(false);
        true
    }));
    if model.env.installed_applications.borrow().is_none() {
        model.env.send(Action::RefreshRuntime, Box::new(|_| {}));
    }
    VStack::new(&ui).push(search).push(list)
}

fn application_icons<T, F: Fn(&T) -> Option<&str> + 'static>(
    model: &Rc<Model>,
    bundle_id: F,
) -> impl Fn(&T) -> Option<Image> + 'static {
    let env = Rc::downgrade(&model.env);
    move |item| env.upgrade()?.application_icons.get(bundle_id(item)?)
}

fn app_picker(
    ui: Ui,
    model: &Rc<Model>,
    initial: AppMatch,
    mut choose: impl FnMut(AppMatch) + 'static,
) -> (Rc<HStack>, Rc<Label>) {
    let title = Rc::new(Label::new(
        &ui,
        &model.env.inventory.borrow().display_name(&initial),
    ));
    let dismissal = Rc::new(RefCell::new(Weak::<Popover>::new()));
    let dismiss = dismissal.clone();
    let content = application_picker(ui, model, 240.0, move |target| {
        if let Some(target) = target {
            choose(target);
            if let Some(popover) = dismiss.borrow().upgrade() {
                popover.close();
            }
        }
    })
    .insets(uniform_insets(12.0));
    // A popover sizes to its content, and the search field and list have no width of their own.
    content.width(360.0);
    let popover = Rc::new(Popover::new(&ui, content));
    *dismissal.borrow_mut() = Rc::downgrade(&popover);
    let button = Button::new(&ui, "Change…");
    let anchor = WeakView::new(&button);
    let button = button.on_click(move || {
        if let Some(view) = anchor.load() {
            popover.show(&view);
        }
    });
    (
        Rc::new(HStack::new(&ui).push(title.clone()).spacer(&ui).push(button)),
        title,
    )
}

fn add_rule(ui: Ui, model: &Rc<Model>) {
    // Use the same local draft as editing: an incomplete rule stays in the sheet
    // until the user supplies at least one matcher and commits it.
    record_editor(
        ui,
        model,
        "Add App Rule",
        |draft| {
            let index = draft.source.borrow().virtual_workspaces.app_rules.len();
            Arc::make_mut(&mut draft.source.borrow_mut())
                .virtual_workspaces
                .app_rules
                .push(AppWorkspaceRule::default());
            rule_detail(ui, draft, index)
        },
        true,
    );
}

fn rule_name(model: &Model, rule: &AppWorkspaceRule) -> String {
    rule.app_id
        .as_deref()
        .and_then(|id| model.env.inventory.borrow().name_for_bundle(id).map(str::to_owned))
        .map_or_else(
            || rule_summary(rule),
            |name| rule_summary_with_size(rule, Some(name)),
        )
}
fn rule_summary(r: &AppWorkspaceRule) -> String {
    let name = r
        .app_name
        .as_ref()
        .or(r.app_id.as_ref())
        .or(r.title_substring.as_ref())
        .or(r.title_regex.as_ref())
        .or(r.ax_subrole.as_ref())
        .or(r.ax_role.as_ref())
        .cloned()
        .or_else(|| {
            r.window_tags
                .map(|bits| format!("Raw window tags · {} selected", bits.count_ones()))
        });
    rule_summary_with_size(r, name)
}

fn rule_summary_with_size(rule: &AppWorkspaceRule, name: Option<String>) -> String {
    let sizes = rule.size.unwrap_or_default().comparisons();
    if sizes == [None, None] {
        return name.unwrap_or_else(|| "Any application".into());
    }
    let mut parts: Vec<_> = name.into_iter().collect();
    for (label, comparison) in ["Width", "Height"].into_iter().zip(sizes) {
        if let Some(c) = comparison {
            parts.push(format!("{label} {} {}", <&str>::from(c.operator), c.threshold()));
        }
    }
    format!("{} pt", parts.join(" · "))
}
/// Keep the long private-tag catalog out of the rule form.
fn window_tag_picker(f: &mut FormBuilder, model: &Rc<Model>, i: usize) -> SettingsRow {
    let ui = f.ui;
    let message = Rc::new(ValidationMessage::new(&ui));
    let summary = Rc::new(Label::new(&ui, "").truncating());
    let selected_count = Rc::new(Caption::single_line(&ui, ""));
    let weak_count = Rc::downgrade(&selected_count);
    let weak_summary = Rc::downgrade(&summary);
    f.sync.push(Box::new(move |source| {
        if let Some(summary) = weak_summary.upgrade() {
            let bits = source
                .virtual_workspaces
                .app_rules
                .get(i)
                .and_then(|r| r.window_tags)
                .unwrap_or(0);
            let names: Vec<_> = crate::sys::skylight::SLSWindowTags::from_bits_retain(bits)
                .iter_names()
                .map(|(name, _)| tag_label(name))
                .collect();
            if let Some(count) = weak_count.upgrade() {
                count.set_text(&format!("{} selected", bits.count_ones()));
            }
            let text = match names.len() {
                0 => "Not configured".to_string(),
                1..=2 => names.join(", "),
                count => format!("{}, {} +{}", names[0], names[1], count - 2),
            };
            summary.set_text(&text);
            summary.tooltip(&names.join(", "));
        }
    }));
    let mut catalog: Vec<_> = crate::sys::skylight::SLSWindowTags::all()
        .iter_names()
        .filter(|(_, tag)| tag.bits() <= i64::MAX as u64)
        .collect();
    // Alphabetical order avoids presenting particular private flags as recommendations.
    catalog.sort_by_key(|(name, _)| tag_label(name));
    let mut rows = VStack::new(&ui).spacing(0.0);
    let mut filters = Vec::new();
    for (name, tag) in catalog {
        let mask = tag.bits();
        let label = tag_label(name);
        let get = move |s: &ConfigSource| {
            s.virtual_workspaces
                .app_rules
                .get(i)
                .and_then(|r| r.window_tags)
                .is_some_and(|bits| bits & mask != 0)
        };
        let change = f.assign(
            get,
            move |s, checked| {
                if let Some(rule) = s.virtual_workspaces.app_rules.get_mut(i) {
                    let bits = rule.window_tags.unwrap_or(0);
                    let bits = if checked { bits | mask } else { bits & !mask };
                    rule.window_tags = (bits != 0).then_some(bits);
                }
            },
            Rc::downgrade(&message),
        );
        let checkbox = Rc::new(Checkbox::new(&ui, &label).on_change(change));
        checkbox.ns_button().setFont(Some(&cgs::style::Font::caption()));
        checkbox.tooltip(&format!("{name} · bit {}", mask.trailing_zeros()));
        f.sync_when(&checkbox, get, |input, value| input.set_value(*value));
        let bit = Caption::single_line(&ui, &format!("Bit {}", mask.trailing_zeros()));
        bit.width(40.0);
        let row = Rc::new(
            HStack::new(&ui)
                .insets(Insets {
                    top: 6.0,
                    bottom: 6.0,
                    left: 10.0,
                    right: 10.0,
                })
                .push(checkbox)
                .spacer(&ui)
                .push(bit),
        );
        filters.push((
            format!("{label} {name} bit {}", mask.trailing_zeros()).to_lowercase(),
            Rc::downgrade(&row),
        ));
        rows = rows.push(row);
    }
    let empty = Rc::new(Caption::new(&ui, "No matching tags"));
    empty.set_hidden(true);
    let empty_search = empty.clone();
    let search = SearchField::new(&ui).placeholder("Search raw tags").on_change(move |query| {
        let query = query.trim().to_lowercase();
        let mut visible = 0;
        for (name, view) in &filters {
            if let Some(view) = view.upgrade() {
                let matches = name.contains(&query);
                view.set_hidden(!matches);
                visible += usize::from(matches);
            }
        }
        empty_search.set_hidden(visible != 0);
    });
    let scroll = ScrollView::new(&ui, rows.push(empty));
    scroll.fit_width();
    scroll.height(252.0);
    let raw = Section::new(&ui, "").row(f.text(
        "Tag bitmask (decimal)",
        move |s| {
            s.virtual_workspaces
                .app_rules
                .get(i)
                .and_then(|r| r.window_tags)
                .map(|v| v.to_string())
                .unwrap_or_default()
        },
        move |s, v| {
            let mask = if v.trim().is_empty() {
                None
            } else {
                let mask =
                    v.trim().parse::<u64>().map_err(|_| "Enter a positive integer bitmask")?;
                if mask == 0 || mask > i64::MAX as u64 {
                    return Err("Enter a mask from 1 to 9223372036854775807, or leave blank".into());
                }
                Some(mask)
            };
            let rule = s.virtual_workspaces.app_rules.get_mut(i).ok_or("Rule no longer exists")?;
            rule.window_tags = mask;
            Ok(())
        },
    ));

    let weak = Rc::downgrade(model);
    let error = Rc::downgrade(&message);
    let clear = Button::new(&ui, "Clear selection").borderless().on_click(move || {
        Model::submit(
            &weak,
            Box::new(move |source| {
                let rule = source
                    .virtual_workspaces
                    .app_rules
                    .get_mut(i)
                    .ok_or("Rule no longer exists")?;
                rule.window_tags = None;
                Ok(())
            }),
            error.clone(),
        );
    });
    let dismissal = Rc::new(RefCell::new(Weak::<Popover>::new()));
    let dismiss = dismissal.clone();
    let done = Button::new(&ui, "Done").on_click(move || {
        if let Some(popover) = dismiss.borrow().upgrade() {
            popover.close();
        }
    });
    let heading = HStack::new(&ui)
        .push(SectionTitle::new(&ui, "Raw window tags"))
        .spacer(&ui)
        .push(Caption::single_line(&ui, "Advanced use"));
    let warning = GroupBox::with_insets(
        &ui,
        Caption::new(
            &ui,
            "Low-level WindowServer flags can match unexpectedly and vary across apps and macOS versions. Use application or title matching for normal rules.",
        ),
        uniform_insets(10.0),
    );
    let list_header = HStack::new(&ui)
        .push(Caption::single_line(&ui, "Required tags"))
        .spacer(&ui)
        .push(selected_count);
    let footer = HStack::new(&ui).push(clear).spacer(&ui).push(done);
    let content = VStack::new(&ui)
        .spacing(10.0)
        .insets(uniform_insets(16.0))
        .push(heading)
        .push(warning)
        .push(search)
        .push(list_header)
        .push(GroupBox::with_insets(&ui, scroll, uniform_insets(0.0)))
        .push(Caption::new(
            &ui,
            "All selected bits must be present. Other bits are allowed.",
        ))
        .push(Disclosure::new(&ui, "Custom bitmask", raw).compact())
        .push(message.clone())
        .push(Divider::new(&ui))
        .push(footer);
    content.width(440.0);
    let popover = Rc::new(Popover::new(&ui, content));
    *dismissal.borrow_mut() = Rc::downgrade(&popover);
    let button = Button::new(&ui, "Configure…");
    let anchor = WeakView::new(&button);
    let button = button.on_click(move || {
        if let Some(view) = anchor.load() {
            popover.show(&view);
        }
    });
    SettingsRow::new(
        &ui,
        "Raw window tags",
        HStack::new(&ui).push(summary).spacer(&ui).push(button),
    )
    .description("Advanced use only. Low-level WindowServer flags can match unexpectedly.")
}

fn tag_label(name: &str) -> String {
    let label = name.to_lowercase().replace('_', " ");
    let mut chars = label.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn rule_detail(ui: Ui, model: &Rc<Model>, i: usize) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let mut matches = Section::new(&ui, "Match windows").description(
        "All conditions must match. Leave the application unset to match across apps.",
    );
    let existing = model
        .source
        .borrow()
        .virtual_workspaces
        .app_rules
        .get(i)
        .map(|r| (r.app_id.clone(), r.app_name.clone()))
        .unwrap_or_default();
    let weak = Rc::downgrade(model);
    let message = Rc::new(ValidationMessage::new(&ui));
    let error = Rc::downgrade(&message);
    let (picker_view, picker) = app_picker(ui, model, existing, move |target| {
        Model::submit(
            &weak,
            Box::new(move |s| {
                let rule =
                    s.virtual_workspaces.app_rules.get_mut(i).ok_or("Rule no longer exists")?;
                rule.app_id = target.0;
                rule.app_name = target.1;
                Ok(())
            }),
            error.clone(),
        );
    });
    let weak_picker = Rc::downgrade(&picker);
    let weak_model = Rc::downgrade(model);
    f.sync.push(Box::new(move |source| {
        if let Some(picker) = weak_picker.upgrade() {
            let target = source
                .virtual_workspaces
                .app_rules
                .get(i)
                .map(|r| (r.app_id.clone(), r.app_name.clone()))
                .unwrap_or_default();
            let name = weak_model
                .upgrade()
                .map(|model| model.env.inventory.borrow().display_name(&target))
                .unwrap_or_default();
            picker.set_text(&name);
        }
    }));
    let weak = Rc::downgrade(model);
    let error = Rc::downgrade(&message);
    let any_app = Rc::new(
        Button::new(&ui, "Any application").borderless().on_click(move || {
            Model::submit(
                &weak,
                Box::new(move |source| {
                    let rule = source
                        .virtual_workspaces
                        .app_rules
                        .get_mut(i)
                        .ok_or("Rule no longer exists")?;
                    rule.app_id = None;
                    rule.app_name = None;
                    Ok(())
                }),
                error.clone(),
            );
        }),
    );
    f.sync_when(
        &any_app,
        move |source| {
            source
                .virtual_workspaces
                .app_rules
                .get(i)
                .is_some_and(|rule| rule.app_id.is_some() || rule.app_name.is_some())
        },
        |button, constrained| button.set_hidden(!constrained),
    );
    matches = matches
        .row(SettingsRow::new(
            &ui,
            "Application",
            HStack::new(&ui).push(picker_view).push(any_app),
        ))
        .footer(message);
    let mut advanced = Section::new(&ui, "");
    for (title, field) in [
        ("Bundle identifier", 0),
        ("Application name", 1),
        ("Window title contains", 2),
        ("Title regex", 3),
        ("Accessibility role", 4),
        ("Accessibility subrole", 5),
    ] {
        let row = f.text(
            title,
            move |s| {
                s.virtual_workspaces
                    .app_rules
                    .get(i)
                    .and_then(|r| match field {
                        0 => r.app_id.clone(),
                        1 => r.app_name.clone(),
                        2 => r.title_substring.clone(),
                        3 => r.title_regex.clone(),
                        4 => r.ax_role.clone(),
                        _ => r.ax_subrole.clone(),
                    })
                    .unwrap_or_default()
            },
            move |s, v| {
                let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) else {
                    return Err("Rule no longer exists".into());
                };
                let value = (!v.trim().is_empty()).then_some(v);
                match field {
                    0 => r.app_id = value,
                    1 => r.app_name = value,
                    2 => r.title_substring = value,
                    3 => r.title_regex = value,
                    4 => r.ax_role = value,
                    _ => r.ax_subrole = value,
                };
                Ok(())
            },
        );
        if field == 2 {
            matches = matches.row(row);
        } else {
            advanced = advanced.row(row);
        }
    }
    let workspace = workspace_popup(
        &mut f,
        "Workspace",
        true,
        move |s| s.virtual_workspaces.app_rules.get(i).and_then(|r| r.workspace.clone()),
        move |s, v| {
            if let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) {
                r.workspace = v;
            }
        },
    );
    let actions = Section::new(&ui, "Window behavior")
        .row(workspace)
        .row(f.switch(
            "Floating",
            move |s| s.virtual_workspaces.app_rules.get(i).is_some_and(|r| r.floating),
            move |s, v| {
                if let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) {
                    r.floating = v;
                    if !v {
                        r.position = None;
                    }
                }
            },
        ))
        .row(f.switch(
            "Focus window",
            move |s| s.virtual_workspaces.app_rules.get(i).is_some_and(|r| r.focus),
            move |s, v| {
                if let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) {
                    r.focus = v;
                }
            },
        ))
        .row(f.popup(
            "Management",
            vec![
                ("Automatic", None),
                ("Manage", Some(true)),
                ("Ignore", Some(false)),
            ],
            move |s| s.virtual_workspaces.app_rules.get(i).and_then(|r| r.manage),
            move |s, v| {
                if let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) {
                    r.manage = v;
                }
            },
        ).help("Automatic manages normal windows and ignores special windows when appropriate. Manage always includes matching windows; Ignore excludes them."));
    let mut geometry = Section::new(&ui, "Initial size and position").description(
        "Leave blank to use the existing geometry. Position applies to floating windows.",
    );
    for (title, horizontal) in [
        ("Horizontal position (%)", true),
        ("Vertical position (%)", false),
    ] {
        let row = f.text(
            title,
            move |s| {
                s.virtual_workspaces
                    .app_rules
                    .get(i)
                    .and_then(|r| r.position)
                    .map(|p| super::pages::percentage_text(if horizontal { p.x } else { p.y }))
                    .unwrap_or_default()
            },
            move |s, v| {
                let value = optional_number(&v)?;
                if let Some(r) = s.virtual_workspaces.app_rules.get_mut(i) {
                    r.position = value.map(|v| {
                        let mut p = r.position.unwrap_or(AppRulePosition { x: 0.0, y: 0.0 });
                        if horizontal {
                            p.x = v / 100.0;
                        } else {
                            p.y = v / 100.0;
                        }
                        p
                    });
                }
                Ok(())
            },
        );
        f.enabled(&row, move |s| {
            s.virtual_workspaces.app_rules.get(i).is_some_and(|r| r.floating)
        });
        geometry = geometry.row(row);
    }
    for (title, resize_title, width) in [
        ("Window width", "Width (points)", true),
        ("Window height", "Height (points)", false),
    ] {
        let (condition, resize) = rule_dimension_rows(&mut f, i, width, title, resize_title);
        advanced = advanced.row(condition);
        geometry = geometry.row(resize);
    }
    advanced = advanced.content(Caption::new(
        &ui,
        "Matches the window’s initial size, before Rift arranges it.",
    ));
    let raw_tags = Section::new(&ui, "").row(window_tag_picker(&mut f, model, i));
    advanced = advanced.content(Disclosure::new(&ui, "Raw WindowServer tags", raw_tags).compact());
    matches = matches.content(Disclosure::new(&ui, "Advanced matching", advanced));
    f.finish(
        VStack::new(&ui)
            .spacing(Metrics::SECTION_SPACING)
            .push(matches)
            .push(actions)
            .push(Disclosure::new(&ui, "Set initial size and position", geometry)),
    )
}

fn rule_dimension_rows(
    f: &mut FormBuilder,
    i: usize,
    width: bool,
    title: &str,
    resize_title: &str,
) -> (SettingsRow, SettingsRow) {
    use strum::IntoEnumIterator;

    let ui = f.ui;
    let get = move |s: &ConfigSource| {
        let size = s.virtual_workspaces.app_rules.get(i)?.size?;
        if width { size.w } else { size.h }
    };
    let set = move |s: &mut ConfigSource, matching: bool, value: Option<RuleDimension>| {
        let rule = s.virtual_workspaces.app_rules.get_mut(i).ok_or("Rule no longer exists")?;
        let mut size = rule.size.unwrap_or_default();
        let axis = if width { &mut size.w } else { &mut size.h };
        if axis.is_some_and(|v| v.comparison().is_some() != matching) {
            return Err(if matching {
                "Clear the resize value first"
            } else {
                "Choose Any in Advanced matching first"
            }
            .into());
        }
        *axis = value;
        rule.size = (size.w.is_some() || size.h.is_some()).then_some(size);
        Ok(())
    };
    let comparison = move |s: &ConfigSource| get(s).and_then(RuleDimension::comparison);
    let message = Rc::new(ValidationMessage::new(&ui));
    let selected = Rc::new(Cell::new(None::<DimensionOperator>));
    // Operator changes reuse the current threshold. The draft stays empty until a number is entered.
    let change = f.change(
        move |s| comparison(s).map_or((None, None), |c| (Some(c.operator), Some(c.threshold()))),
        move |s, (operator, threshold)| {
            let threshold = threshold.or_else(|| comparison(s).map(DimensionComparison::threshold));
            let value = operator
                .zip(threshold)
                .map(|(op, threshold)| DimensionComparison::new(op, threshold))
                .transpose()?
                .map(RuleDimension::Match);
            set(s, true, value)
        },
        Rc::downgrade(&message),
    );
    let selection = selected.clone();
    let edit_threshold = change.clone();
    let number = Rc::new(NumberField::new(&ui).on_change_optional(move |value| {
        if let Some(op) = selection.get() {
            edit_threshold((value.map(|_| op), value));
        }
    }));
    number.accessibility_label(title);
    number.ns_number_formatter().setMaximumFractionDigits(340);
    let threshold_field = number.clone();
    let selection = selected.clone();
    let popup = Rc::new(ChoicePopup::new(
        &ui,
        std::iter::once(("Any", None))
            .chain(DimensionOperator::iter().map(|op| (op.into(), Some(op)))),
        move |op| {
            selection.set(op);
            threshold_field.set_enabled(op.is_some());
            if op.is_none() {
                threshold_field.set_inherited("Enter size");
            }
            change((op, None));
        },
    ));
    popup.accessibility_label(&format!("{title} comparison"));
    let resize_status = Rc::new(Caption::new(&ui, "Used for resizing in Window behavior."));
    let controls = Rc::new(HStack::new(&ui).push(popup.clone()).push(number.clone()));
    let status = resize_status.clone();
    f.sync_when(&controls, get, move |_, value| {
        let comparison = value.and_then(RuleDimension::comparison);
        let op = comparison.map(|c| c.operator);
        selected.set(op);
        popup.select_or_first(&op);
        let resizing = matches!(value, Some(RuleDimension::Resize(_)));
        WeakView::new(popup.as_ref()).set_enabled(!resizing);
        status.set_hidden(!resizing);
        number.set_enabled(op.is_some());
        if let Some(c) = comparison {
            number.set_value(c.threshold());
        } else {
            number.set_inherited("Enter size");
        }
    });
    let can_resize = move |s: &ConfigSource| comparison(s).is_none();
    let resize = f.text(
        resize_title,
        move |s| match get(s) {
            Some(RuleDimension::Resize(value)) => value.to_string(),
            Some(RuleDimension::Match(_)) => "Used for matching".into(),
            None => String::new(),
        },
        move |s, value| set(s, false, optional_number(&value)?.map(RuleDimension::Resize)),
    );
    f.enabled(&resize, can_resize);
    let condition = f.row(title, controls, message).suffix("pt").description_view(resize_status);
    (condition, resize)
}

pub(super) fn strings(
    f: &mut FormBuilder,
    title: &str,
    get: impl Fn(&ConfigSource) -> Vec<String> + Copy + Send + 'static,
    set: impl Fn(&mut ConfigSource, Vec<String>) + Copy + Send + 'static,
) -> Section {
    use cgs::settings::{StringListEdit, editable_strings};

    let ui = f.ui;
    let message = Rc::new(ValidationMessage::new(&ui));
    let error = Rc::downgrade(&message);
    let model = f.model.clone();
    let (input, list) = editable_strings(&ui, move |edit| {
        Model::submit(
            &model,
            Box::new(move |source| {
                let mut values = get(source);
                match edit {
                    StringListEdit::Add(value) => values.push(value),
                    StringListEdit::Remove(index, expected) => {
                        if values.get(index) != Some(&expected) {
                            return Err(
                                "The list changed elsewhere. Select the entry again.".into()
                            );
                        }
                        values.remove(index);
                    }
                }
                set(source, values);
                Ok(())
            }),
            error.clone(),
        );
    });
    f.sync_when(&list, get, |list, values| list.set_items(values.clone()));
    Section::new(&ui, title).content(input).content(list).footer(message)
}

/// A connected display’s name.
pub(super) fn display_name(displays: &[ScreenInfo], uuid: &str) -> Option<String> {
    let display = displays.iter().find(|display| display.display_uuid == uuid)?;
    Some(
        display
            .name
            .clone()
            .unwrap_or_else(|| format!("Display {}", display.id.as_u32())),
    )
}

/// Whether `uuid` has any saved spacing or Scrolling width overrides.
fn has_overrides(source: &ConfigSource, uuid: &str) -> bool {
    let layout = &source.settings.layout;
    layout.gaps.per_display.contains_key(uuid) || layout.scrolling.per_display.contains_key(uuid)
}

/// Inline display overrides: a display popup, then that display’s spacing and Scrolling
/// column widths. Connected displays come first; disconnected ones stay listed while
/// they have saved overrides, and Add Display… accepts any display’s UUID, so settings
/// can be prepared before it’s connected. Each display’s editor is built when chosen.
pub(super) fn display_inspector(ui: Ui, model: &Rc<Model>) -> Page {
    struct State {
        ui: Ui,
        model: Weak<Model>,
        popup: Rc<Popup>,
        host: Rc<PageHost>,
        status: Caption,
        adding: Rc<VStack>,
        uuid: Rc<TextField>,
        /// (uuid, connected) for each popup choice, before Add Display….
        choices: RefCell<Vec<(String, bool)>>,
        /// Displays added by UUID this session, listed until they have saved settings.
        added: RefCell<Vec<String>>,
        selected: RefCell<Option<String>>,
        pages: RefCell<std::collections::HashMap<String, Page>>,
    }
    impl State {
        fn refresh(&self, source: &ConfigSource) {
            let Some(model) = self.model.upgrade() else { return };
            let displays = model.env.displays.borrow();
            let layout = &source.settings.layout;
            let mut choices: Vec<_> =
                displays.iter().map(|d| (d.display_uuid.clone(), true)).collect();
            let mut saved: Vec<_> = layout
                .gaps
                .per_display
                .keys()
                .chain(layout.scrolling.per_display.keys())
                .chain(self.added.borrow().iter())
                .filter(|uuid| !displays.iter().any(|d| d.display_uuid == **uuid))
                .map(|uuid| (uuid.clone(), false))
                .collect();
            saved.sort();
            saved.dedup();
            let title = |(uuid, _): &(String, bool)| {
                display_name(&displays, uuid).unwrap_or_else(|| {
                    format!(
                        "Display {}",
                        uuid.get(..8).map_or(uuid.clone(), |id| format!("{id}…"))
                    )
                })
            };
            self.popup.set_sections([
                choices.iter().map(title).collect::<Vec<_>>(),
                saved.iter().map(title).collect(),
                vec!["Add Display…".into()],
            ]);
            drop(displays);
            choices.extend(saved);
            for (index, (uuid, _)) in choices.iter().enumerate() {
                self.popup
                    .set_item_badge(index, has_overrides(source, uuid).then_some("Customized"));
            }
            let current = self
                .selected
                .borrow()
                .clone()
                .filter(|uuid| choices.iter().any(|c| c.0 == *uuid));
            let current = current.or_else(|| choices.first().map(|c| c.0.clone()));
            *self.choices.borrow_mut() = choices;
            self.show(current);
        }

        fn show(&self, uuid: Option<String>) {
            let Some(model) = self.model.upgrade() else { return };
            if *self.selected.borrow() != uuid
                && !super::layouts::finish_editing(self.host.ns_view())
            {
                return self.select_current();
            }
            self.host.set_hidden(uuid.is_none());
            *self.selected.borrow_mut() = uuid.clone();
            self.select_current();
            let Some(uuid) = uuid else {
                self.status.set_text(
                    "No displays are connected. Add one by its UUID to prepare its settings.",
                );
                return self.status.set_hidden(false);
            };
            let connected =
                self.choices.borrow().iter().any(|(id, connected)| *id == uuid && *connected);
            self.status
                .set_text("Not connected. These settings apply when this display connects.");
            self.status.set_hidden(connected);
            let mut pages = self.pages.borrow_mut();
            let page = pages
                .entry(uuid.clone())
                .or_insert_with(|| display_options(self.ui, &model, uuid));
            page.synchronize(&model);
            self.host.set_cached_page(page.view.clone());
        }

        /// Point the popup back at the shown display, such as after Add Display….
        fn select_current(&self) {
            let selected = self.selected.borrow();
            if let Some(index) =
                self.choices.borrow().iter().position(|c| Some(&c.0) == selected.as_ref())
            {
                self.popup.set_selected(index);
            }
        }

        fn add(&self) {
            let uuid = self.uuid.get_value().trim().to_owned();
            let Some(model) = self.model.upgrade() else { return };
            if uuid.is_empty() {
                return;
            }
            if !self.added.borrow().contains(&uuid) {
                self.added.borrow_mut().push(uuid.clone());
            }
            self.uuid.set_value("");
            self.adding.set_hidden(true);
            *self.selected.borrow_mut() = Some(uuid);
            self.refresh(&model.source.borrow());
        }
    }
    let state = Rc::new_cyclic(|weak: &Weak<State>| {
        let owner = weak.clone();
        let popup = Rc::new(Popup::new(&ui).on_change(move |index| {
            let Some(state) = owner.upgrade() else { return };
            let uuid = state.choices.borrow().get(index).map(|choice| choice.0.clone());
            match uuid {
                Some(uuid) => state.show(Some(uuid)),
                // Add Display…: keep showing the current display while a UUID is entered.
                None => {
                    state.select_current();
                    state.adding.set_hidden(false);
                    state.uuid.focus();
                }
            }
        }));
        popup.accessibility_label("Display");
        let uuid = Rc::new(TextField::new(&ui).placeholder("Display UUID"));
        uuid.accessibility_label("Display UUID");
        let owner = weak.clone();
        let add = Button::new(&ui, "Add").push().key_equivalent("\r").on_click(move || {
            if let Some(state) = owner.upgrade() {
                state.add();
            }
        });
        let owner = weak.clone();
        let cancel =
            Button::new(&ui, "Cancel").push().key_equivalent("\u{1b}").on_click(move || {
                if let Some(state) = owner.upgrade() {
                    state.adding.set_hidden(true);
                }
            });
        let adding = Rc::new(
            VStack::new(&ui)
                .spacing(4.0)
                .push(uuid.clone())
                .push(HStack::new(&ui).push(Spacer::new(&ui)).push(cancel).push(add))
                .push({
                    let hint =
                        Caption::new(&ui, "Find a display’s UUID with rift-cli query displays.");
                    hint.ns_text_field().setAlignment(objc2_app_kit::NSTextAlignment::Right);
                    hint
                }),
        );
        adding.set_hidden(true);
        State {
            ui,
            model: Rc::downgrade(model),
            popup,
            host: Rc::new(PageHost::content_sized(&ui)),
            status: {
                let status = Caption::new(&ui, "");
                status.ns_text_field().setAlignment(objc2_app_kit::NSTextAlignment::Right);
                status
            },
            adding,
            uuid,
            choices: RefCell::default(),
            added: RefCell::default(),
            selected: RefCell::default(),
            pages: RefCell::default(),
        }
    });
    let mut f = FormBuilder::new(ui, model);
    let weak = Rc::downgrade(&state);
    f.sync.push(Box::new(move |source| {
        if let Some(state) = weak.upgrade() {
            state.refresh(source);
        }
    }));
    let control = VStack::new(&ui)
        .spacing(6.0)
        .push(HStack::new(&ui).push(Spacer::new(&ui)).push(state.popup.clone()))
        .push(state.adding.clone())
        .push(objc2::Message::retain(state.status.ns_view()));
    let row = SettingsRow::new(&ui, "Display", control).label_baseline(state.popup.ns_view());
    let alignment = cgs::settings::FormAlignment::new(180.0);
    let page = VStack::new(&ui)
        .spacing(10.0)
        .push(Section::form(&ui, "").aligned(&alignment).row(row))
        .push(state.host.clone())
        .keep(state);
    alignment.apply();
    f.finish(page)
}

/// One display’s overrides. Empty fields show the inherited value in gray; entering a
/// value overrides it, and clearing it, or Use Shared, inherits again. Spacing groups
/// and each Scrolling width inherit independently, as the configuration stores them.
fn display_options(ui: Ui, model: &Rc<Model>, uuid: String) -> Page {
    use super::pages::{AXES, EDGES, set_spacing_gap, spacing_gap};
    let mut f = FormBuilder::new(ui, model);
    let alignment = cgs::settings::FormAlignment::new(180.0);
    let mut section = Section::form(&ui, "").aligned(&alignment);
    for outer in [true, false] {
        let names: &[&str] = if outer { &EDGES } else { &AXES };
        let message = Rc::new(ValidationMessage::new(&ui));
        let id = uuid.clone();
        let overridden = move |s: &ConfigSource| {
            s.settings.layout.gaps.per_display.get(&id).is_some_and(|o| {
                if outer {
                    o.outer.is_some()
                } else {
                    o.inner.is_some()
                }
            })
        };
        let fields = names
            .iter()
            .enumerate()
            .map(|(axis, name)| {
                let (get_id, set_id) = (uuid.clone(), uuid.clone());
                let overridden = overridden.clone();
                (
                    *name,
                    inherited_field(
                        &mut f,
                        &format!(
                            "{}, {name}",
                            if outer {
                                "Screen edges"
                            } else {
                                "Between windows"
                            }
                        ),
                        "pt",
                        1.0,
                        Rc::downgrade(&message),
                        move |s| {
                            (
                                overridden(s)
                                    .then(|| spacing_gap(s, Some(&get_id), outer, Some(axis))),
                                spacing_gap(s, None, outer, Some(axis)),
                            )
                        },
                        move |s, value| match value {
                            Some(value) => {
                                set_spacing_gap(s, Some(&set_id), outer, Some(axis), value)
                            }
                            None => clear_gaps(s, &set_id, outer),
                        },
                    ),
                )
            })
            .collect();
        let id = uuid.clone();
        section = section.row(override_group(
            &mut f,
            (
                if outer {
                    "Screen edges"
                } else {
                    "Between windows"
                },
                "Shared settings",
                "Use Shared",
            ),
            "pt",
            fields,
            message,
            overridden,
            move |s| clear_gaps(s, &id, outer),
        ));
    }
    const WIDTHS: [&str; 3] = ["Default", "Minimum", "Maximum"];
    fn width_mut(o: &mut ScrollingWidthOverride, field: usize) -> &mut Option<f64> {
        match field {
            0 => &mut o.column_width_ratio,
            1 => &mut o.min_column_width_ratio,
            _ => &mut o.max_column_width_ratio,
        }
    }
    fn inherited_width(s: &ScrollingLayoutSettings, field: usize) -> f64 {
        [
            s.column_width_ratio,
            s.min_column_width_ratio,
            s.max_column_width_ratio,
        ][field]
    }
    let message = Rc::new(ValidationMessage::new(&ui));
    let fields = (0..3)
        .map(|field| {
            let (get_id, set_id) = (uuid.clone(), uuid.clone());
            (
                WIDTHS[field],
                inherited_field(
                    &mut f,
                    &format!("{} column width", WIDTHS[field]),
                    "%",
                    100.0,
                    Rc::downgrade(&message),
                    move |s| {
                        let scrolling = &s.settings.layout.scrolling;
                        let own = scrolling.per_display.get(&get_id).and_then(|o| {
                            [
                                o.column_width_ratio,
                                o.min_column_width_ratio,
                                o.max_column_width_ratio,
                            ][field]
                        });
                        (own, inherited_width(scrolling, field))
                    },
                    move |s, value| {
                        let scrolling = &mut s.settings.layout.scrolling;
                        let inherited = inherited_width(scrolling, field);
                        let o = scrolling.per_display.entry(set_id.clone()).or_default();
                        *width_mut(o, field) = value.filter(|v| (*v - inherited).abs() > 1e-9);
                        if (0..3).all(|field| width_mut(o, field).is_none()) {
                            scrolling.per_display.remove(&set_id);
                        }
                    },
                ),
            )
        })
        .collect();
    let id = uuid.clone();
    let clear_id = uuid.clone();
    section = section.row(override_group(
        &mut f,
        (
            "Scrolling column widths",
            "the Scrolling layout",
            "Use Layout Widths",
        ),
        "%",
        fields,
        message,
        move |s| s.settings.layout.scrolling.per_display.contains_key(&id),
        move |s| {
            s.settings.layout.scrolling.per_display.remove(&clear_id);
        },
    ));
    let preview = super::pages::gap_preview(ui, &mut f, Some(uuid.clone()), super::pages::PREVIEW);
    let page = VStack::new(&ui)
        .spacing(10.0)
        .push(super::pages::stage(&ui, preview, None))
        .push(section)
        .push(Caption::new(
            &ui,
            "Empty fields inherit. Enter a value to customize it for this display.",
        ));
    alignment.apply();
    f.finish(page)
}

fn clear_gaps(s: &mut ConfigSource, uuid: &str, outer: bool) {
    let gaps = &mut s.settings.layout.gaps;
    if let Some(o) = gaps.per_display.get_mut(uuid) {
        if outer {
            o.outer = None
        } else {
            o.inner = None
        }
        if o.outer.is_none() && o.inner.is_none() {
            gaps.per_display.remove(uuid);
        }
    }
}

/// Labelled fields in one row, captioned beneath like an inspector, with a Use Shared
/// button while the group is overridden.
fn override_group(
    f: &mut FormBuilder,
    (title, source, revert): (&str, &str, &str),
    unit: &str,
    fields: Vec<(&str, Rc<NumberField>)>,
    message: Rc<ValidationMessage>,
    overridden: impl Fn(&ConfigSource) -> bool + Clone + 'static,
    clear: impl Fn(&mut ConfigSource) + Send + Clone + 'static,
) -> SettingsRow {
    let ui = f.ui;
    let model = f.model.clone();
    let error = Rc::downgrade(&message);
    let reset = Rc::new(
        Button::new(&ui, "")
            .symbol("arrow.uturn.backward.circle.fill")
            .borderless()
            .on_click(move || {
                let clear = clear.clone();
                let edit = move |s: &mut ConfigSource| {
                    clear(s);
                    Ok(())
                };
                Model::submit(&model, Box::new(edit), error.clone());
            }),
    );
    reset
        .ns_button()
        .setContentTintColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    reset.accessibility_label(&format!("{revert} for {}", title.to_lowercase()));
    reset.tooltip(&format!("{revert}: follow {source} again on this display"));
    // Under the label, whether this display follows the shared values or its own.
    let status = Rc::new(Caption::single_line(&ui, ""));
    let first = objc2::Message::retain(fields[0].1.ns_text_field());
    let weak_reset = Rc::downgrade(&reset);
    let source = source.to_owned();
    f.sync_when(&status, overridden, move |status, custom| {
        status.set_text(&if *custom {
            "Custom for this display".to_owned()
        } else {
            format!("From {source}")
        });
        if let Some(reset) = weak_reset.upgrade() {
            reset.set_hidden(!custom);
        }
    });
    let control = cgs::controls::number_field_group(&ui, unit, fields).push(reset);
    f.row(title, control, message).description_view(status).label_baseline(&first)
}

/// A numeric field showing `get`’s inherited value (second) as a placeholder unless it’s
/// overridden (first). Values are shown multiplied by `scale`.
fn inherited_field(
    f: &mut FormBuilder,
    name: &str,
    unit: &str,
    scale: f64,
    error: Weak<ValidationMessage>,
    get: impl Fn(&ConfigSource) -> (Option<f64>, f64) + 'static,
    set: impl Fn(&mut ConfigSource, Option<f64>) + Send + Clone + 'static,
) -> Rc<NumberField> {
    let get = Rc::new(get);
    let current = get.clone();
    let change = f.assign(move |s| current(s).0, set, error);
    let input = Rc::new(
        NumberField::new(&f.ui).on_change_optional(move |value| change(value.map(|v| v / scale))),
    );
    // Assistive apps read an empty field’s placeholder: the inherited value.
    input.accessibility_label(name);
    input.tooltip(&format!("In {unit}. Leave empty to inherit."));
    f.sync_when(
        &input,
        move |s| get(s),
        move |input, values| match *values {
            (Some(value), _) => input.set_value(value * scale),
            // At most two decimals, without float noise.
            (None, inherited) => {
                input.set_inherited(&super::pages::percentage_text(inherited * scale / 100.0))
            }
        },
    );
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::ConfigDocument;

    // Edits keep the rules they leave alone where they were.
    #[test]
    fn a_display_reset_leaves_the_first_rule_in_place() {
        let input = "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[\n  {workspace=0,layout='floating'},\n  {workspace=0,layout='floating',display='left'},\n]\n";
        let mut doc = ConfigDocument::parse(input).unwrap();
        doc.update(|s| set_workspace_display(s, 0, vec![])).unwrap();
        let saved = doc.to_string();
        assert!(
            saved.contains("workspace_rules=[\n  {workspace=0,layout='floating'},"),
            "untouched first rule changed: {saved}"
        );
    }

    #[test]
    fn a_display_reset_that_deletes_a_rule_keeps_the_first_survivor() {
        let input = "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[\n  {workspace=0,display='right'},\n  # keep first surviving rule\n  {workspace=0,layout='floating'},\n  {workspace=0,layout='floating',display='left'},\n]\n";
        let mut doc = ConfigDocument::parse(input).unwrap();
        doc.update(|s| set_workspace_display(s, 0, vec![])).unwrap();
        let saved = doc.to_string();
        assert!(saved.contains("workspace_rules=[\n  # keep first surviving rule\n  {workspace=0,layout='floating'},"),"untouched first survivor moved: {saved}");
    }

    #[test]
    fn picking_a_layout_leaves_an_equal_translated_rule_in_place() {
        let input = "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[\n  {workspace=0,layout='traditional'},\n  {workspace=0,layout='scrolling'},\n]\n";
        let mut doc = ConfigDocument::parse(input).unwrap();
        doc.update(|s| set_workspace_layout(s, 0, Some(LayoutMode::Bsp))).unwrap();
        let saved = doc.to_string();
        assert!(
            saved.contains("workspace_rules=[\n  {workspace=0,layout='traditional'},"),
            "untouched first rule changed: {saved}"
        );
    }

    #[test]
    fn workspace_edits_preserve_named_rule_and_file_style() {
        let mut repeated = ConfigDocument::parse(
            r#"[settings]
[keys]
[virtual_workspaces]
workspace_names = ["Dev"]
workspace_rules = [
    # first
    {workspace="Dev", layout="master_stack", display="right"},
    # second
    { workspace = "Dev", display = "right" },
    {workspace="Dev", layout="master_stack"},
]
"#,
        )
        .unwrap();
        repeated.update(|s| set_workspace_layout(s, 0, None)).unwrap();
        assert!(repeated.to_string().contains("# first\n    {workspace="));
        assert!(repeated.to_string().contains("# second\n    { workspace ="));
        assert!(repeated.to_string().find("# first") < repeated.to_string().find("# second"));
        let mut document = ConfigDocument::parse(
            r#"[settings]
[keys]
[virtual_workspaces]
workspace_names = ["a", "b", "c", "d"]
workspace_rules = [
    # layout
    {workspace = "d", layout = "master_stack"},
    { workspace = 3, layout = "master_stack", display = "right" },
    # pinned
    { workspace = "d", display = "portrait" },
]
"#,
        )
        .unwrap();
        document.update(|s| set_workspace_layout(s, 3, Some(LayoutMode::Bsp))).unwrap();
        document.update(|s| set_workspace_display(s, 3, vec!["laptop".into()])).unwrap();
        let rules = document.source().unwrap().virtual_workspaces.workspace_rules;
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].workspace, WorkspaceSelector::Name("d".into()));
        assert_eq!(rules[0].layout, Some(LayoutMode::MasterStack));
        assert_eq!(rules[1].workspace, WorkspaceSelector::Index(3));
        assert_eq!(rules[1].layout, Some(LayoutMode::Bsp));
        assert_eq!(rules[1].display, Some(vec!["right".into()]));
        assert_eq!(rules[2].display, Some(vec!["laptop".into()]));
        assert!(document.to_string().contains("\n    { workspace = \"d\""));
        assert_eq!(document.to_string().matches("# pinned").count(), 1);
        assert_eq!(document.to_string().matches("# layout").count(), 1);
        let unchanged = document.to_string();
        document.update(|s| set_workspace_display(s, 3, vec!["laptop".into()])).unwrap();
        assert_eq!(document.to_string(), unchanged);
        document.update(|s| set_workspace_layout(s, 3, None)).unwrap();
        assert_eq!(
            document.source().unwrap().virtual_workspaces.workspace_rules[0].display,
            Some(vec!["right".into()])
        );
        assert_eq!(workspace_layout(&document.source().unwrap(), 3), None);
        document.update(|s| set_workspace_display(s, 3, vec![])).unwrap();
        assert!(document.source().unwrap().virtual_workspaces.workspace_rules.is_empty());
    }

    #[test]
    fn clearing_layout_or_display_keeps_the_floating_workspace_rule() {
        let mut document = ConfigDocument::parse(
            r#"[settings]
[keys]
[virtual_workspaces]
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { floating = true, workspace = "three" },
]
"#,
        )
        .unwrap();

        document.update(|s| set_workspace_layout(s, 2, None)).unwrap();
        let rules = document.source().unwrap().virtual_workspaces.workspace_rules;
        assert_eq!(
            rules.len(),
            1,
            "clearing layout to Default deleted the floating = true rule: {document}"
        );
        assert_eq!(rules[0].floating, Some(true));

        let mut with_display = ConfigDocument::parse(
            r#"[settings]
[keys]
[virtual_workspaces]
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { floating = true, display = "builtin", workspace = "three" },
]
"#,
        )
        .unwrap();

        with_display.update(|s| set_workspace_display(s, 2, vec![])).unwrap();
        let rules = with_display.source().unwrap().virtual_workspaces.workspace_rules;
        assert_eq!(
            rules.len(),
            1,
            "clearing display deleted the floating = true rule: {with_display}"
        );
        assert_eq!(rules[0].floating, Some(true));
        assert_eq!(rules[0].display, None);
    }

    #[test]
    fn clearing_a_layout_to_default_in_a_migrated_floating_config_removes_the_rule() {
        // Case A: default mode = "floating" with a layout rule for workspace "one". Selecting
        // Default for its layout in Settings removes the rule, so "one" follows the defaults.
        let mut default_floating = ConfigDocument::parse(
            r#"[settings.layout]
mode = "floating"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { workspace = "one", layout = "bsp" },
]
"#,
        )
        .unwrap();
        default_floating.update(|s| set_workspace_layout(s, 0, None)).unwrap();
        assert!(
            default_floating.source().unwrap().virtual_workspaces.workspace_rules.is_empty(),
            "clearing layout to Default left a rule behind:\n{default_floating}"
        );

        // Case B: mode = "bsp" with an old floating rule for "three" and a layout rule for "one".
        // Clearing "one"'s layout to Default must delete "one"'s rule, leaving only "three".
        let mut rule_floating = ConfigDocument::parse(
            r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { workspace = "three", layout = "floating" },
    { workspace = "one", layout = "scrolling" },
]
"#,
        )
        .unwrap();
        rule_floating.update(|s| set_workspace_layout(s, 0, None)).unwrap();
        let rules = rule_floating.source().unwrap().virtual_workspaces.workspace_rules;
        assert_eq!(
            rules.len(),
            1,
            "clearing workspace \"one\"'s layout to Default left more than \"three\"'s rule:\n{rule_floating}"
        );
        assert_eq!(rules[0].workspace, WorkspaceSelector::Name("three".into()));
    }

    #[test]
    fn picking_a_layout_keeps_a_migrated_floating_workspace_floating() {
        use crate::model::virtual_workspace::WorkspaceStore;
        use crate::sys::screen::SpaceId;

        let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { workspace = "three", layout = "floating" },
    { workspace = "three", display = "builtin" },
]
"#;
        let (mut doc, initial) = ConfigDocument::load(toml).unwrap();
        let mut before =
            WorkspaceStore::new_with_config(&initial.virtual_workspaces, &initial.settings.layout);
        let ws = before.list_workspaces(SpaceId::new(1));
        assert!(before[ws[2].0].floating, "workspace \"three\" starts floating");

        let updated =
            doc.update(|s| set_workspace_layout(s, 2, Some(LayoutMode::Scrolling))).unwrap();
        let mut after =
            WorkspaceStore::new_with_config(&updated.virtual_workspaces, &updated.settings.layout);
        let ws = after.list_workspaces(SpaceId::new(1));
        assert_eq!(after[ws[2].0].layout_mode, LayoutMode::Scrolling);
        assert!(
            after[ws[2].0].floating,
            "setting layout on workspace \"three\" silently unfloated it because a display-only rule followed layout = \"floating\":\n{doc}"
        );
    }

    #[test]
    fn resetting_a_layout_to_default_keeps_floating_unchanged() {
        use crate::model::virtual_workspace::WorkspaceStore;
        use crate::sys::screen::SpaceId;

        let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { workspace = "three", layout = "floating" },
    { workspace = "three", layout = "bsp" },
]
"#;
        let (mut doc, initial) = ConfigDocument::load(toml).unwrap();
        let mut before =
            WorkspaceStore::new_with_config(&initial.virtual_workspaces, &initial.settings.layout);
        let ws = before.list_workspaces(SpaceId::new(1));
        assert!(before[ws[2].0].floating, "workspace \"three\" starts floating");

        let updated = doc.update(|s| set_workspace_layout(s, 2, None)).unwrap();
        let mut after =
            WorkspaceStore::new_with_config(&updated.virtual_workspaces, &updated.settings.layout);
        let ws = after.list_workspaces(SpaceId::new(1));
        assert!(
            after[ws[2].0].floating,
            "resetting workspace \"three\"'s layout to Default changed its floating:\n{doc}"
        );
        assert_eq!(after[ws[2].0].layout_mode, LayoutMode::Bsp);
    }

    #[test]
    fn picking_a_layout_on_an_old_floating_rule_reads_back_unchanged() {
        let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
    { workspace = "three", layout = "floating" },
]
"#;
        let (doc, _) = ConfigDocument::load(toml).unwrap();
        let mut source = doc.source().unwrap();
        set_workspace_layout(&mut source, 2, Some(LayoutMode::Scrolling));
        let json = serde_json::to_value(&source).unwrap();
        let roundtripped: ConfigSource = serde_json::from_value(json).unwrap();
        assert!(
            roundtripped == source,
            "after picking a layout the source does not read back equal through JSON (orig={:?}, rt={:?})",
            source.virtual_workspaces.workspace_rules,
            roundtripped.virtual_workspaces.workspace_rules,
        );
    }

    /// Whether workspace `index` floats once `config` is loaded.
    fn workspace_floats(config: &crate::common::config::Config, index: usize) -> bool {
        use crate::model::virtual_workspace::WorkspaceStore;
        use crate::sys::screen::SpaceId;

        let mut store =
            WorkspaceStore::new_with_config(&config.virtual_workspaces, &config.settings.layout);
        let id = store.list_workspaces(SpaceId::new(1))[index].0;
        store[id].floating
    }

    /// Mirrors workspace_detail's Name editor.
    fn rename(s: &mut ConfigSource, i: usize, v: String) {
        let old = s.virtual_workspaces.workspace_names.get(i).cloned();
        if s.virtual_workspaces.workspace_names.len() <= i {
            s.virtual_workspaces.workspace_names.resize(i + 1, String::new());
        }
        s.virtual_workspaces.workspace_names[i] = v;
        if let Some(old) = old.filter(|v| !v.is_empty()) {
            for rule in &mut s.virtual_workspaces.workspace_rules {
                if rule.workspace == WorkspaceSelector::Name(old.clone()) {
                    rule.workspace = WorkspaceSelector::Index(i);
                }
            }
            for rule in &mut s.virtual_workspaces.app_rules {
                if rule.workspace == Some(WorkspaceSelector::Name(old.clone())) {
                    rule.workspace = Some(WorkspaceSelector::Index(i));
                }
            }
        }
        while s.virtual_workspaces.workspace_names.last().is_some_and(String::is_empty) {
            s.virtual_workspaces.workspace_names.pop();
        }
    }

    /// Saves `edit` of `rules` the way the sheet's Done action does, as one edit of the whole
    /// draft, and checks that the saved text loads back to the draft, floating flags and layouts
    /// included.
    fn save(rules: &str, edit: impl FnOnce(&mut ConfigSource)) -> String {
        use crate::model::virtual_workspace::WorkspaceStore;
        use crate::sys::screen::SpaceId;

        let doc = ConfigDocument::parse(&format!("{WORKSPACES}mode='global'\n{rules}\n")).unwrap();
        let mut draft = doc.source().unwrap();
        edit(&mut draft);
        let wire: ConfigSource =
            serde_json::from_value(serde_json::to_value(&draft).unwrap()).unwrap();
        assert!(wire == draft);
        let edited = doc
            .edited(|s| {
                *s = wire;
                Ok(())
            })
            .unwrap();
        let saved = edited.document.to_string();
        let (doc, runtime) = ConfigDocument::load(&saved).unwrap();
        assert!(doc.source().unwrap() == draft, "{rules}\n=> {saved}");
        let mut store =
            WorkspaceStore::new_with_config(&runtime.virtual_workspaces, &runtime.settings.layout);
        for (i, (id, name)) in store.list_workspaces(SpaceId::new(1)).iter().enumerate() {
            let flag = draft
                .virtual_workspaces
                .workspace_rules
                .iter()
                .rev()
                .filter(|r| {
                    r.workspace == WorkspaceSelector::Index(i)
                        || r.workspace == WorkspaceSelector::Name(name.clone())
                })
                .find_map(|r| r.floating)
                .unwrap_or(false);
            assert_eq!(store[*id].floating, flag, "{saved}");
            assert_eq!(
                store[*id].layout_mode,
                workspace_layout(&draft, i).unwrap_or(draft.settings.layout.mode),
                "{saved}"
            );
        }
        saved
    }

    /// An edited rule still spelled `layout = "floating"` is written the new way.
    #[test]
    fn a_display_edit_writes_an_old_floating_rule_the_new_way() {
        let text = r#"[settings]
[keys]
[virtual_workspaces]
mode = "global"
workspace_names = ["one", "two"]
workspace_rules = [
  { workspace = "two",
    # keep video calls untiled
    layout = "floating", display = "builtin" },
]
"#;
        let mut doc = ConfigDocument::parse(text).unwrap();
        doc.update(|s| set_workspace_display(s, 1, vec!["right".into()])).unwrap();
        assert!(workspace_floats(&doc.runtime().unwrap(), 1));
        let text = doc.to_string();
        assert!(
            !text.contains("layout = \"floating\"") && text.contains("floating = true"),
            "{text}"
        );
    }

    #[test]
    fn a_rename_and_a_display_edit_in_one_sheet_keep_the_rule_floating() {
        let rules = "workspace_rules = [{ workspace = 'two',\n # keep video calls untiled\n layout = 'floating', display = 'builtin' }]";
        let saved = save(rules, |s| {
            rename(s, 1, "scratch".into());
            set_workspace_display(s, 1, vec!["right".into()]);
        });
        assert!(
            !saved.contains("layout = 'floating'") && saved.contains("floating = true"),
            "{saved}"
        );
    }

    /// A rename edits one of two floating rules of the same workspace: the other keeps its
    /// text and its comment.
    #[test]
    fn a_rename_leaves_an_unchanged_rule_of_the_same_workspace_alone() {
        let rules = "workspace_rules = [\n  { workspace = 'two',\n    # keep video calls untiled\n    layout = 'floating' },\n  # display rule\n  { workspace = 1, layout = 'floating', display = 'builtin' },\n]";
        let saved = save(rules, |s| rename(s, 1, "scratch".into()));
        assert!(
            saved.contains(
                "# display rule\n  { workspace = 1, layout = 'floating', display = 'builtin' }"
            ),
            "{saved}"
        );
    }

    #[test]
    fn a_rename_onto_another_selector_leaves_the_other_rules_alone() {
        let rules = "workspace_rules = [\n # original\n {workspace='two', layout='floating'},\n # already indexed\n {workspace=1, floating=true},\n # dormant until rename\n {workspace='scratch', layout='stack'}\n]";
        let saved = save(rules, |s| rename(s, 1, "scratch".into()));
        assert!(
            !saved.contains("layout='floating'")
                && saved.contains("# already indexed\n {workspace=1, floating=true},")
                && saved.contains("# dormant until rename\n {workspace='scratch', layout='stack'}"),
            "{saved}"
        );
    }

    #[test]
    fn a_rename_in_an_array_of_tables_leaves_the_unchanged_rule_alone() {
        let rules = "[[virtual_workspaces.workspace_rules]]\nworkspace = 'two'\nlayout = 'floating'\n[[virtual_workspaces.workspace_rules]]\nworkspace = 1\nlayout = 'floating'\ndisplay = 'builtin'";
        let saved = save(rules, |s| rename(s, 1, "scratch".into()));
        assert_eq!(saved.matches("layout = 'floating'").count(), 1, "{saved}");
        assert!(saved.contains("display = 'builtin'"), "{saved}");
    }

    #[test]
    fn picking_a_layout_keeps_other_rules_spellings_in_an_array_of_tables() {
        let text = r#"[settings]
[keys]
[virtual_workspaces]
workspace_names = ["one", "two"]
[[virtual_workspaces.workspace_rules]]
workspace = "two"
layout = "floating"
"#;
        let mut doc = ConfigDocument::parse(text).unwrap();
        doc.update(|s| set_workspace_layout(s, 0, Some(LayoutMode::Scrolling))).unwrap();
        assert!(workspace_floats(&doc.runtime().unwrap(), 1));
        assert!(
            doc.to_string().contains("layout = \"floating\""),
            "only workspace one was edited:\n{doc}"
        );
    }

    #[test]
    fn picking_a_layout_keeps_an_explicit_floating_comment() {
        let text = r#"[settings]
[keys]
[virtual_workspaces]
workspace_rules = [{ workspace = 0, layout = "floating",
    # Tile this one even when the default is floating.
    floating = false }]
"#;
        let mut doc = ConfigDocument::parse(text).unwrap();
        doc.update(|s| set_workspace_layout(s, 0, Some(LayoutMode::Scrolling))).unwrap();
        assert!(!workspace_floats(&doc.runtime().unwrap(), 0));
        assert!(
            doc.to_string().contains("# Tile this one"),
            "lost the explicit floating comment:\n{doc}"
        );
    }
    const WORKSPACES: &str = "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace_count=3\nworkspace_names=['one','two','three']\n";

    #[test]
    fn a_reset_keeps_equal_rules_after_it_in_their_order() {
        let same = "  # old form\n  { workspace = 1, layout = 'floating' },\n  # positional\n  [1, 'floating'],";
        let text = format!(
            "{WORKSPACES}workspace_rules = [\n  {{workspace=0,layout='scrolling'}},\n{same}\n]\n"
        );
        let mut doc = ConfigDocument::parse(&text).unwrap();
        doc.update(|s| set_workspace_layout(s, 0, None)).unwrap();
        assert!(doc.to_string().contains(same), "{doc}");
    }

    #[test]
    fn deleting_the_last_workspace_keeps_the_other_rules_in_order() {
        let rules = "  {workspace=0,layout='stack'},\n  {workspace=0,layout='traditional'},";
        let text = format!(
            "{WORKSPACES}workspace_rules = [\n  {{workspace=2,layout='bsp'}},\n{rules}\n]\n"
        );
        let mut doc = ConfigDocument::parse(&text).unwrap();
        doc.update(|s| s.virtual_workspaces.resize(2)).unwrap();
        assert!(doc.to_string().contains(rules), "{doc}");
    }

    #[test]
    fn a_display_reset_pairs_edited_and_untouched_rules_in_order() {
        let text = format!(
            "{WORKSPACES}workspace_rules = [\n  {{workspace=0,display='left'}},\n  {{workspace=0,layout='floating',display='right'}},\n  # keep third\n  {{workspace=0,layout='floating'}},\n]\n"
        );
        let mut doc = ConfigDocument::parse(&text).unwrap();
        doc.update(|s| set_workspace_display(s, 0, vec![])).unwrap();
        let saved = doc.to_string();
        assert!(
            saved.find("floating = true").unwrap() < saved.find("# keep third").unwrap(),
            "{doc}"
        );
    }

    /// Removed layout names through config set and Settings edits, the verifier's checks with
    /// their assertions as written.
    mod verify_9_config_repros {
        use serde_json::json;

        use super::{rename, set_workspace_display, set_workspace_layout};
        use crate::common::config::*;

        const PREFIX: &str = "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace_count=2\nworkspace_names=['one','two']\n";

        fn save(text: &str, change: impl FnOnce(&mut ConfigSource)) -> String {
            let doc = ConfigDocument::parse(text).unwrap();
            let mut candidate = doc.source().unwrap();
            change(&mut candidate);
            let request = rift_protocol::RiftRequest::ApplySettingsSource {
                expected_revision: 0,
                source: serde_json::to_value(&candidate).unwrap(),
            };
            let rift_protocol::RiftRequest::ApplySettingsSource { source, .. } =
                serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap()
            else {
                return "the request did not decode as ApplySettingsSource".to_owned();
            };
            let incoming = serde_json::from_value(source).unwrap();
            let edited = doc
                .edited(|s| {
                    *s = incoming;
                    Ok(())
                })
                .unwrap();
            let saved = edited.document.to_string();
            assert!(
                edited.source == ConfigDocument::parse(&saved).unwrap().source().unwrap(),
                "wrong reload:\n{text} -> {saved}"
            );
            saved
        }

        #[test]
        fn display_reset_and_layout_pick_in_one_sheet() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  {{workspace=0,display='left'}},\n  # keep first surviving rule\n  {{workspace=0,layout='traditional'}},\n  {{workspace=0,layout='scrolling',display='right'}},\n]\n"
            );
            let saved = save(&text, |s| {
                set_workspace_display(s, 0, vec![]);
                set_workspace_layout(s, 0, Some(LayoutMode::Bsp));
            });
            assert!(saved.contains("workspace_rules=[\n  # keep first surviving rule\n  {workspace=0,layout='traditional'},"), "first survivor moved: {saved}");
        }

        #[test]
        fn rename_reset_moves_untouched_last_row() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  {{workspace='one',display='left'}},\n  {{workspace='one',layout='floating',display='right'}},\n  # keep last survivor\n  {{workspace=0,layout='floating'}},\n  {{workspace=0,display='right'}},\n]\n"
            );
            let saved = save(&text, |s| {
                rename(s, 0, "scratch".into());
                set_workspace_display(s, 0, vec![]);
            });
            assert!(
                saved.ends_with("  # keep last survivor\n  {workspace=0,layout='floating'},\n]\n"),
                "last survivor moved: {saved}"
            );
        }

        #[test]
        fn set_changes_existing_positional_default() {
            let text = "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{mode='traditional'}]\n[keys]\n";
            let mut doc =
                ConfigDocument::parse(text).expect("must load legacy positional settings");
            let mut replacement = serde_json::to_value(
                toml::from_str::<toml::Value>(text).unwrap(),
            )
            .unwrap()["settings"]
                .clone();
            replacement[12]["mode"] = json!("stack");
            let result = doc.set("settings", &replacement);
            assert!(result.is_err(), "config set changed traditional to stack: {doc}");
            assert_eq!(doc.to_string(), text);
        }

        #[test]
        fn set_replacing_removed_name_with_another() {
            let mut accepted = Vec::new();
            for (key, text, value) in [
                (
                    "settings",
                    "[settings.layout]\nmode='traditional'\n[keys]\n".to_owned(),
                    json!([true,0.3,60.0,"linear",false,false,false,false,"top-to-bottom","Fn",true,[],{"mode":"stack"}]),
                ),
                (
                    "virtual_workspaces",
                    format!("{PREFIX}workspace_rules=[[0,'traditional']]\n"),
                    json!(["global",true,2,true,true,false,false,false,false,["one","two"],0,false,[],[[1,{"stack":[]}]]]),
                ),
                (
                    "virtual_workspaces",
                    format!("{PREFIX}workspace_rules=[[0,'floating']]\n"),
                    json!([
                        "global",
                        true,
                        2,
                        true,
                        true,
                        false,
                        false,
                        false,
                        false,
                        ["one", "two"],
                        0,
                        false,
                        [],
                        [[1, "floating"]]
                    ]),
                ),
            ] {
                let mut doc = ConfigDocument::parse(&text).unwrap();
                if doc.set(key, &value).is_ok() {
                    accepted.push(doc.to_string());
                }
            }
            assert!(
                accepted.is_empty(),
                "config set accepted removed names: {accepted:?}"
            );
        }

        #[test]
        fn multiline_warning_line() {
            // The layout names are on lines 2, 5 and 8, not on the opening delimiters.
            let input = "settings.layout.mode=\"\"\"\nstack\"\"\"\n[keys]\n'Alt + 1'={set_workspace_layout={mode='''\nfloating'''}}\n[virtual_workspaces]\nworkspace_rules=[[0,\"\"\"\ntraditional\"\"\"]]\n";
            Config::parse_validated(input).unwrap();
            let warnings = removed_layout_warnings(input);
            assert_eq!(warnings.len(), 3);
            for (line, name) in [(2, "stack"), (5, "floating"), (8, "traditional")] {
                assert!(
                    warnings
                        .iter()
                        .any(|w| w.starts_with(&format!("line {line}:")) && w.contains(name)),
                    "{warnings:?}"
                );
            }
        }
    }

    mod verify_9_shared_repros {
        use super::set_workspace_layout;
        use crate::common::config::*;

        #[test]
        fn positional_container_keeps_untouched_names() {
            let text = "virtual_workspaces = ['global',true,3,true,true,false,false,false,false,['one','two','three'],0,false,[],[[0,'bsp'],[1,'stack'],['three','floating','builtin']]]\n[settings]\n[keys]\n";
            let mut doc =
                ConfigDocument::parse(text).expect("must load legacy positional workspaces");
            doc.update(|s| set_workspace_layout(s, 0, Some(LayoutMode::Scrolling))).unwrap();
            // Both versions rewrite the outer container; check the untouched rules' layout names,
            // regardless of the choice of delimiters around each rule or field.
            let saved = doc.to_string();
            let rewritten: toml::Value = toml::from_str(&saved).unwrap();
            let rules = &rewritten["virtual_workspaces"]["workspace_rules"];
            assert_eq!(
                (
                    rules[1].get("layout").and_then(toml::Value::as_str),
                    rules[2].get("layout").and_then(toml::Value::as_str)
                ),
                (Some("stack"), Some("floating")),
                "untouched names changed: {saved}"
            );
        }
    }

    /// config set and positional rewrites around removed layout names: the verifier's checks with
    /// their assertions as written.
    mod verify_10_config_repros {
        use serde_json::json;

        use super::{rename, set_workspace_display, set_workspace_layout};
        use crate::common::config::*;

        fn save_sheet(rows: &str, change: impl FnOnce(&mut ConfigSource)) -> String {
            let text = format!(
                "[settings]\n[keys]\n[virtual_workspaces]\nmode='global'\ndefault_workspace_count=2\nworkspace_names=['one','two']\nworkspace_rules=[\n{rows}\n]\n"
            );
            let doc = ConfigDocument::parse(&text).unwrap();
            let mut draft = doc.source().unwrap();
            change(&mut draft);
            let incoming = serde_json::from_value(serde_json::to_value(&draft).unwrap()).unwrap();
            let edited = doc
                .edited(|s| {
                    *s = incoming;
                    Ok(())
                })
                .unwrap();
            let saved = edited.document.to_string();
            assert!(
                ConfigDocument::parse(&saved).unwrap().source().unwrap() == draft,
                "meaning changed: {saved}"
            );
            saved
        }

        #[test]
        fn rename_and_pick_keeps_third_rule() {
            let rows = "  {workspace='one',layout='bsp'},\n  {workspace='one',layout='scrolling'},\n  # third, untouched\n  {workspace=0,layout='traditional'},\n  {workspace=0,layout='scrolling'},";
            let saved = save_sheet(rows, |s| {
                rename(s, 0, "scratch".into());
                set_workspace_layout(s, 0, Some(LayoutMode::MasterStack));
            });
            let rules = toml::from_str::<toml::Value>(&saved).unwrap();
            assert_eq!(
                rules["virtual_workspaces"]["workspace_rules"][2]["layout"].as_str(),
                Some("traditional"),
                "third rule moved: {saved}"
            );
            assert!(
                saved.contains("  # third, untouched\n  {workspace=0,layout='traditional'},"),
                "lost third rule's text: {saved}"
            );
        }

        #[test]
        fn clear_and_readd_display_keeps_second_rule() {
            let rows = "  {workspace=0,layout='bsp',display='right'},\n  # second, untouched\n  {workspace=0,layout='traditional'},\n  {workspace='one',layout='stack'},\n  {workspace='one',display='left'},";
            let saved = save_sheet(rows, |s| {
                set_workspace_display(s, 0, vec![]);
                set_workspace_display(s, 0, vec!["left".into()]);
            });
            let rules = toml::from_str::<toml::Value>(&saved).unwrap();
            assert_eq!(
                rules["virtual_workspaces"]["workspace_rules"][1]["layout"].as_str(),
                Some("traditional"),
                "second rule moved: {saved}"
            );
        }

        #[test]
        fn set_names_list_is_not_an_existing_rule() {
            let text = "virtual_workspaces = ['global',true,2,true,true,false,false,false,false,['one','floating'],0,false,[],[]]\n[settings]\n[keys]\n";
            let mut doc = ConfigDocument::parse(text).unwrap();
            assert!(removed_layout_warnings(text).is_empty());
            let value = json!([
                "global",
                true,
                2,
                true,
                true,
                false,
                false,
                false,
                false,
                ["one", "two"],
                0,
                false,
                [],
                [["one", "floating"]]
            ]);
            assert!(
                doc.set("virtual_workspaces", &value).is_err(),
                "added the first removed layout to a clean config: {doc}"
            );
        }

        #[test]
        fn set_moves_removed_enum_to_other_workspace() {
            let mut accepted = vec![];
            for name in ["traditional", "stack", "floating"] {
                for empty in ["{}", "[]"] {
                    let text = format!(
                        "virtual_workspaces = ['global',true,2,true,true,false,false,false,false,['one','two'],0,false,[],[[0,{{{name}={empty}}}]]]\n[settings]\n[keys]\n"
                    );
                    let mut doc = ConfigDocument::parse(&text).unwrap();
                    let mut replacement =
                        serde_json::to_value(toml::from_str::<toml::Value>(&text).unwrap())
                            .unwrap()["virtual_workspaces"]
                            .clone();
                    replacement[13][0][0] = json!(1);
                    if doc.set("virtual_workspaces", &replacement).is_ok() {
                        accepted.push(format!("{name}={empty}: {doc}"));
                    }
                }
            }
            assert!(accepted.is_empty(), "moved from 0 to 1: {accepted:?}");
        }

        #[test]
        fn ipc_settings_refuse_removed_layouts() {
            let doc = ConfigDocument::parse("settings.layout.mode='bsp'\n[keys]\n").unwrap();
            let original = serde_json::to_value(doc.source().unwrap()).unwrap();
            let mut count = 0;
            for name in ["traditional", "stack", "floating", "scrolling"] {
                for value in [json!(name), json!({(name):null})] {
                    for rules in [json!([[0, value]]), json!([{"workspace":0,"layout":value}])] {
                        let mut candidate = original.clone();
                        candidate["virtual_workspaces"]["workspace_rules"] = rules;
                        assert_eq!(
                            serde_json::from_value::<ConfigSource>(candidate).is_ok(),
                            name == "scrolling",
                            "rule {value}"
                        );
                        count += 1;
                    }
                    if name != "floating" {
                        let mut candidate = original.clone();
                        candidate["settings"]["layout"]["mode"] = value.clone();
                        assert_eq!(
                            serde_json::from_value::<ConfigSource>(candidate).is_ok(),
                            name == "scrolling",
                            "mode {value}"
                        );
                        count += 1;
                    }
                }
            }
            assert_eq!(count, 22);
        }

        #[test]
        fn warning_start_lines() {
            let mut bad = vec![];
            for (s, expected) in [
                ("'stack'", 1),
                ("\"stack\"", 1),
                ("'''\nstack'''", 2),
                ("\"\"\"\r\nstack\"\"\"", 2),
                ("\"\"\"\\\n   stack\"\"\"", 2),
                ("\"\"\"\nst\\\n  ack\"\"\"", 2),
                ("\"\"\"\r\nsta\\u0063k\"\"\"", 2),
                ("\"\"\"\\\n\n  \\u0073tack\"\"\"", 3),
            ] {
                let text = format!("settings.layout.mode={s}\n[keys]\n");
                Config::parse_validated(&text).unwrap();
                let warnings = removed_layout_warnings(&text);
                if warnings.len() != 1 || !warnings[0].starts_with(&format!("line {expected}:")) {
                    bad.push(format!("{s:?}: expected line {expected}, got {warnings:?}"));
                }
            }
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }

        /// Of two tied pairings, the edit that keeps its workspace wins, so a deleted rule's
        /// removed name never moves onto another workspace.
        #[test]
        fn removing_a_rule_never_moves_its_removed_name_to_another_rule() {
            let rows =
                "  {workspace=0,layout='stack'},\n  {workspace=1,layout='bsp',display='left'},";
            let saved = save_sheet(rows, |s| {
                set_workspace_layout(s, 0, None);
                set_workspace_display(s, 1, vec![]);
            });
            assert!(!saved.contains("stack"), "the stack name moved: {saved}");
        }
    }

    /// Edits next to removed layout names, which origin/main's harness runs too: the verifier's
    /// checks with their assertions as written.
    mod verify_10_shared_repros {
        use serde_json::json;

        use super::{set_workspace_display, set_workspace_layout};
        use crate::common::config::*;

        fn positional(names: &str, rules: &str) -> ConfigDocument {
            let text = format!(
                "virtual_workspaces = ['global',true,2,true,true,false,false,false,false,[{names}],0,false,[],[{rules}]]\n[settings]\n[keys]\n"
            );
            ConfigDocument::parse(&text).unwrap()
        }

        fn written(doc: &ConfigDocument) -> toml::Value {
            let text = doc.to_string();
            let reloaded = ConfigDocument::parse(&text).unwrap();
            assert!(reloaded.source().unwrap() == doc.source().unwrap());
            toml::from_str(&text).unwrap()
        }

        #[test]
        fn set_non_layout_values() {
            let mut rejected = vec![];
            for (key, value) in [
                ("virtual_workspaces.workspace_names", json!(["stack", "two"])),
                (
                    "virtual_workspaces.workspace_rules",
                    json!([{"workspace":0,"display":"floating"}]),
                ),
                (
                    "virtual_workspaces.app_rules",
                    json!([{"app_name":"traditional"}]),
                ),
            ] {
                let mut doc =
                    ConfigDocument::parse("settings.layout.mode='traditional'\n[keys]\n").unwrap();
                if let Err(e) = doc.set(key, &value) {
                    rejected.push(format!("{key}={value}: {e}"));
                }
            }
            assert!(rejected.is_empty(), "unrelated changes rejected: {rejected:?}");
        }

        #[test]
        fn set_sibling_without_moving_layout() {
            let mut doc = ConfigDocument::parse("settings.layout.mode='stack'\n[keys]\n").unwrap();
            doc.set(
                "settings.layout",
                &json!({"mode":"stack","exit_fullscreen_on_move_focus":true}),
            )
            .expect("mode is unchanged in the same place");
            assert_eq!(
                written(&doc)["settings"]["layout"]["mode"].as_str(),
                Some("stack")
            );
        }

        #[test]
        fn set_changes_only_the_other_workspace() {
            let mut doc = ConfigDocument::parse("[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[[0,'traditional'],[1,'master_stack']]\n").unwrap();
            doc.set(
                "virtual_workspaces.workspace_rules",
                &json!([[0, "traditional"], [1, "scrolling"]]),
            )
            .expect("first rule unchanged");
        }

        #[test]
        fn set_delete_obsolete_stack_option() {
            let mut doc = ConfigDocument::parse("[settings.layout.stack]\nwindow_insertion_point='end_of_tree'\n[keys]\n[virtual_workspaces]\nworkspace_rules=[[0,'traditional']]\n").unwrap();
            doc.set("settings.layout.stack.window_insertion_point", &json!(null))
                .expect("remove obsolete option without setting any layout");
            assert!(!doc.to_string().contains("window_insertion_point"));
        }

        #[test]
        fn set_empty_kept_stack_table() {
            let mut doc = ConfigDocument::parse(
                "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[[0,'traditional']]\n",
            )
            .unwrap();
            doc.set("settings.layout.stack", &json!({}))
                .expect("the shared stack settings table was not removed");
        }

        #[test]
        fn positional_mixed_pick() {
            // The entire outer positional container is rewritten. No layout on workspace 0 should move.
            let mut doc = positional("'one','two'", "[0,'bsp'],[0,{stack=[]}],[1,'master_stack']");
            doc.update(|s| set_workspace_layout(s, 1, Some(LayoutMode::Scrolling))).unwrap();
            let v = written(&doc);
            let rules = &v["virtual_workspaces"]["workspace_rules"];
            assert_eq!(
                rules[0]["layout"].as_str(),
                Some("bsp"),
                "unrelated layouts swapped: {rules}"
            );
            assert!(
                rules[1]["layout"].get("stack").is_some()
                    || rules[1]["layout"].as_str() == Some("stack")
            );
        }

        #[test]
        fn positional_reset_to_equal() {
            let mut doc = positional("'one','two'", "[0,'bsp','left'],[0,'traditional']");
            doc.update(|s| set_workspace_display(s, 0, vec![])).unwrap();
            let v = written(&doc);
            let rules = &v["virtual_workspaces"]["workspace_rules"];
            assert_eq!(
                rules[1]["layout"].as_str(),
                Some("traditional"),
                "untouched rule moved: {rules}"
            );
        }

        #[test]
        fn positional_workspace_names_are_not_rules() {
            let mut doc = positional("'one','stack'", "['one','bsp'],[1,'scrolling']");
            doc.update(|s| set_workspace_layout(s, 1, Some(LayoutMode::MasterStack)))
                .unwrap();
            let v = written(&doc);
            let rules = &v["virtual_workspaces"]["workspace_rules"];
            assert_eq!(
                rules[0]["layout"].as_str(),
                Some("bsp"),
                "invented legacy layout: {rules}"
            );
        }

        #[test]
        fn positional_option_next_to_mode() {
            let text = "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{mode='stack'}]\n[keys]\n";
            let mut doc = ConfigDocument::parse(text).unwrap();
            doc.update(|s| s.settings.layout.exit_fullscreen_on_move_focus = true).unwrap();
            let v = written(&doc);
            assert_eq!(
                v["settings"]["layout"]["mode"].as_str(),
                Some("stack"),
                "only exit_fullscreen_on_move_focus changed"
            );
        }

        /// A rule the edit changes is written as edited, even where the container kept the other
        /// rules' removed names.
        #[test]
        fn positional_edit_of_a_rule_with_a_removed_name_keeps_the_edit() {
            let doc = positional("'one','two'", "[0,'traditional'],[1,'stack']");
            let mut draft = doc.source().unwrap();
            set_workspace_display(&mut draft, 0, vec!["left".into()]);
            let edited = doc
                .edited(|s| {
                    *s = draft.clone();
                    Ok(())
                })
                .unwrap();
            assert!(edited.document.source().unwrap() == draft, "{}", edited.document);
            assert!(
                edited.document.to_string().contains("stack"),
                "{}",
                edited.document
            );
        }
    }

    /// Settings and `config set` edits around removed layout names: the verifier's checks
    /// with their assertions as written.
    mod verify_11_shared_repros {
        use serde_json::json;

        use super::{rename, set_workspace_display, set_workspace_layout};
        use crate::common::config::*;

        const PREFIX: &str = "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace_count=2\nworkspace_names=['one','two']\n";

        fn save(text: &str, change: impl FnOnce(&mut ConfigSource)) -> String {
            let doc = ConfigDocument::parse(text).unwrap();
            let mut candidate = doc.source().unwrap();
            change(&mut candidate);
            let request = rift_protocol::RiftRequest::ApplySettingsSource {
                expected_revision: 0,
                source: serde_json::to_value(&candidate).unwrap(),
            };
            let rift_protocol::RiftRequest::ApplySettingsSource { source, .. } =
                serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap()
            else {
                panic!("the request reads back as itself")
            };
            let incoming = serde_json::from_value(source).unwrap();
            let edited = doc
                .edited(|s| {
                    *s = incoming;
                    Ok(())
                })
                .unwrap();
            let saved = edited.document.to_string();
            assert!(
                candidate == ConfigDocument::parse(&saved).unwrap().source().unwrap(),
                "wrong reload: {saved}"
            );
            saved
        }

        /// A rule selecting a list of workspaces is refused, read or set.
        #[test]
        fn list_selector_rejected() {
            let input = format!("{PREFIX}workspace_rules=[[['one','two'],'stack']]\n");
            assert!(ConfigDocument::parse(&input).is_err());
            let mut doc = ConfigDocument::parse(PREFIX).unwrap();
            assert!(
                doc.set(
                    "virtual_workspaces.workspace_rules",
                    &json!([{"workspace":[0,1],"layout":"bsp"}])
                )
                .is_err()
            );
        }

        /// An unrelated edit of positional settings keeps the ignored traditional table.
        #[test]
        fn positional_animate_keeps_traditional_table() {
            let text = "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{mode='traditional',traditional={equalize_nodes=false}}]\n[keys]\n";
            let saved = save(text, |s| s.settings.animate = false);
            let raw = toml::from_str::<toml::Value>(&saved).unwrap();
            let layout = &raw["settings"]["layout"];
            assert_eq!(
                layout
                    .get("traditional")
                    .and_then(|v| v.get("equalize_nodes"))
                    .and_then(toml::Value::as_bool),
                Some(false),
                "layout keys after animate: {:?}",
                layout.as_table().unwrap().keys().collect::<Vec<_>>()
            );
        }

        /// Clearing and picking a workspace's layout leaves another workspace's rule and comment in
        /// place.
        #[test]
        fn clear_pick_keeps_other_workspace() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  {{workspace=0,layout='stack'}},\n  {{workspace='one',layout='bsp'}},\n  # for workspace two only\n  {{workspace=1,layout='traditional'}},\n]\n"
            );
            let saved = save(&text, |s| {
                set_workspace_layout(s, 0, None);
                set_workspace_layout(s, 0, Some(LayoutMode::Bsp));
            });
            assert!(
                saved.contains("  # for workspace two only\n  {workspace=1,layout='traditional'},"),
                "lost the other workspace: {saved}"
            );
        }

        /// A new rule for another workspace takes no deleted rule's removed name.
        #[test]
        fn ipc_new_workspace_pick_does_not_inherit_removed_name() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  # workspace one only\n  {{workspace=0,layout='stack'}},\n]\n"
            );
            let saved = save(&text, |s| {
                set_workspace_layout(s, 0, None);
                set_workspace_layout(s, 1, Some(LayoutMode::Bsp));
            });
            let raw = toml::from_str::<toml::Value>(&saved).unwrap();
            let row = &raw["virtual_workspaces"]["workspace_rules"][0];
            assert_eq!(row["layout"].as_str(), Some("bsp"), "fresh pick: {saved}");
        }

        /// As clear_pick_keeps_other_workspace, with positional workspace settings.
        #[test]
        fn positional_clear_pick_keeps_other_workspace() {
            let text = "virtual_workspaces=['global',true,2,true,true,false,false,false,false,['one','two'],0,false,[],[[0,'bsp'],['one','bsp'],[1,'traditional']]]\n[settings]\n[keys]\n";
            let saved = save(text, |s| {
                set_workspace_layout(s, 0, None);
                set_workspace_layout(s, 0, Some(LayoutMode::Bsp));
            });
            let raw = toml::from_str::<toml::Value>(&saved).unwrap();
            let rows = &raw["virtual_workspaces"]["workspace_rules"];
            assert_eq!(
                rows[0]["layout"].as_str(),
                Some("traditional"),
                "untouched rule: {rows}"
            );
            assert_eq!(rows[1]["layout"].as_str(), Some("bsp"), "fresh pick: {rows}");
        }

        /// Resetting and setting a display leaves an untouched middle rule in place.
        #[test]
        #[ignore = "a decision for Hassan: compound Settings edits that make an edited rule equal to an untouched one (decisions log, Round 12)"]
        fn reset_display_keeps_middle() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  {{workspace=0,layout='bsp',display='left'}},\n  {{workspace=0,layout='scrolling',display='right'}},\n  # third, untouched\n  {{workspace=0,layout='traditional'}},\n  {{workspace=0,layout='scrolling'}},\n]\n"
            );
            let saved = save(&text, |s| {
                set_workspace_display(s, 0, vec![]);
                set_workspace_display(s, 0, vec!["left".into()]);
            });
            let rows = toml::from_str::<toml::Value>(&saved).unwrap();
            assert_eq!(
                rows["virtual_workspaces"]["workspace_rules"][2]["layout"].as_str(),
                Some("traditional"),
                "third row moved: {saved}"
            );
        }

        /// A rename, a cleared display and a pick leave an untouched rule in place.
        #[test]
        #[ignore = "a decision for Hassan: compound Settings edits that make an edited rule equal to an untouched one (decisions log, Round 12)"]
        fn rename_clear_display_pick() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  {{workspace='scratch',layout='bsp',display='left'}},\n  # untouched\n  {{workspace='scratch',layout='traditional'}},\n  {{workspace='one',layout='bsp'}},\n]\n"
            );
            let saved = save(&text, |s| {
                rename(s, 0, "scratch".into());
                set_workspace_display(s, 0, vec![]);
                set_workspace_display(s, 0, vec!["left".into()]);
            });
            let rows = toml::from_str::<toml::Value>(&saved).unwrap();
            assert_eq!(
                rows["virtual_workspaces"]["workspace_rules"][1]["layout"].as_str(),
                Some("traditional"),
                "second row moved: {saved}"
            );
        }

        /// config set takes a binding respelled in place (positional or named arguments).
        #[test]
        fn binding_same_place() {
            let mut bad = vec![];
            for name in ["traditional", "stack", "floating"] {
                for path in ["keys", "binding_modes.nav"] {
                    let header = if path == "keys" {
                        "[settings]\n[keys]"
                    } else {
                        "[settings]\n[keys]\n[binding_modes.nav]"
                    };
                    for (from, to) in [
                        (format!("[0,'{name}']"), json!({"workspace":0,"mode":name})),
                        (format!("{{workspace=0,mode='{name}'}}"), json!([0, name])),
                    ] {
                        let orig = format!("{{set_workspace_layout={from}}}");
                        let cmd = json!({"set_workspace_layout":to});
                        for (orig, cmd) in [
                            (orig.clone(), cmd.clone()),
                            (format!("[[{orig}]]"), json!([[cmd]])),
                        ] {
                            let input = format!("{header}\n'Alt + 1'={orig}\n");
                            let mut doc = ConfigDocument::parse(&input).unwrap();
                            let before = doc.source().unwrap();
                            if let Err(e) = doc.set(&format!("{path}.Alt + 1"), &cmd) {
                                bad.push(format!("{input} => {cmd}: {e}"));
                            } else {
                                assert!(doc.source().unwrap() == before);
                            }
                        }
                    }
                }
            }
            assert!(
                bad.is_empty(),
                "rejected {} spelling-only changes; first: {}",
                bad.len(),
                bad[0]
            );
        }

        /// Renaming a keymap rewrites only the steps that name it.
        #[test]
        fn keymap_reference_edit_keeps_other_steps() {
            let text = "[settings]\n[keys]\n'Alt + 1'=[{set_workspace_layout={mode='stack'}},{set_workspace_layout={mode='bsp'}},{set_workspace_layout={mode='traditional'}},{binding_mode='nav'}]\n[binding_modes.nav]\n";
            let saved = save(text, |s| s.rename_keymap("nav", "browse".into()).unwrap());
            let raw = toml::from_str::<toml::Value>(&saved).unwrap();
            let steps = raw["keys"]["Alt + 1"].as_array().unwrap();
            let names = steps[..3]
                .iter()
                .map(|s| s["set_workspace_layout"]["mode"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                ["stack", "bsp", "traditional"],
                "changed sibling steps: {saved}"
            );
        }

        /// A renamed keymap keeps its commands as written.
        #[test]
        fn renamed_keymap_keeps_commands() {
            let text = "[settings]\n[keys]\n[binding_modes.nav]\n'Alt + 1'={set_workspace_layout={mode='stack'}}\n";
            let saved = save(text, |s| s.rename_keymap("nav", "browse".into()).unwrap());
            let raw = toml::from_str::<toml::Value>(&saved).unwrap();
            let cmd = &raw["binding_modes"]["browse"]["Alt + 1"];
            assert_eq!(
                cmd["set_workspace_layout"]["mode"].as_str(),
                Some("stack"),
                "lost old name: {saved}"
            );
        }
    }

    /// What `config set` takes and refuses around removed layout names, and where their warnings
    /// point: the verifier's controls with their assertions as written.
    mod verify_11_config_repros {
        use serde_json::json;

        use crate::common::config::*;

        /// config set takes a rule list that keeps each removed name for its workspace, and refuses
        /// one that sets a removed name anew.
        #[test]
        fn rule_multisets() {
            let mut count = 0;
            let mut bad = vec![];
            for name in ["traditional", "stack", "floating"] {
                for layout in [json!(name), json!({(name):{}}), json!({(name):[]})] {
                    for (raw, selector, other) in [
                        ("0", json!(0), json!("0")),
                        ("'0'", json!("0"), json!(0)),
                        ("'one'", json!("one"), json!(0)),
                        ("'stack'", json!("stack"), json!("one")),
                    ] {
                        let text = format!(
                            "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_names=['one','stack']\nworkspace_rules=[[{raw},'{name}'],[{raw},'{name}'],[1,'scrolling']]\n"
                        );
                        let doc = ConfigDocument::parse(&text).unwrap();
                        let row = json!({"workspace":selector,"layout":layout,"display":["stack","floating"]});
                        let same = json!([selector, layout]);
                        let moved = json!([other, layout]);
                        for (allowed, rules) in [
                            (true, json!([row, same, [1, "master_stack"]])),
                            (true, json!([same, same])),
                            (true, json!([row])),
                            (true, json!([[other, "bsp"], same])),
                            (true, json!([])),
                            (false, json!([same, same, row])),
                            (false, json!([row, moved])),
                            (false, json!([moved])),
                            (
                                false,
                                json!([same, [
                                    selector,
                                    if name == "stack" {
                                        "traditional"
                                    } else {
                                        "stack"
                                    }
                                ]]),
                            ),
                        ] {
                            for (key, value) in [
                                ("virtual_workspaces.workspace_rules", rules.clone()),
                                ("virtual_workspaces", json!({"workspace_rules":rules})),
                                (
                                    "virtual_workspaces",
                                    json!([
                                        "global",
                                        true,
                                        2,
                                        true,
                                        true,
                                        false,
                                        false,
                                        false,
                                        false,
                                        ["one", "stack"],
                                        0,
                                        false,
                                        [],
                                        rules
                                    ]),
                                ),
                            ] {
                                let mut draft = doc.clone();
                                let res = draft.set(key, &value);
                                if res.is_ok() != allowed
                                    || (!allowed
                                        && !res
                                            .as_ref()
                                            .unwrap_err()
                                            .to_string()
                                            .contains("removed layout"))
                                {
                                    bad.push(format!("{raw} {key} {value} => {:?}", res.err()));
                                }
                                count += 1;
                            }
                        }
                    }
                }
            }
            assert_eq!(count, 972);
            assert!(
                bad.is_empty(),
                "{}/{count}: {:?}",
                bad.len(),
                &bad[..bad.len().min(4)]
            );
        }

        /// config set takes a binding that keeps a removed name in its place, and refuses one that
        /// moves or adds it.
        #[test]
        fn binding_identity_controls() {
            let mut count = 0;
            for name in ["traditional", "stack", "floating"] {
                for layout in [json!(name), json!({(name):{}}), json!({(name):[]})] {
                    for (header, path) in [
                        ("[keys]", "keys"),
                        ("[keys]\n[binding_modes.nav]", "binding_modes.nav"),
                    ] {
                        let text = format!(
                            "[settings]\n{header}\n'Alt + 1'=['next_window',[{{set_workspace_layout=[0,'{name}']}}]]\n"
                        );
                        let doc = ConfigDocument::parse(&text).unwrap();
                        let cmd = json!({"set_workspace_layout":[1,layout]});
                        let same = json!(["next_window", [cmd]]);
                        for (allowed, map) in [
                            (true, json!({"Alt + 1":same})),
                            (true, json!({"Alt + 1":["prev_window",[cmd]]})),
                            (true, json!({"Alt + 1":["next_window"]})),
                            (false, json!({"Alt + 2":same})),
                            (false, json!({"Alt + 1":[[cmd],"next_window"]})),
                            (false, json!({"Alt + 1":["next_window",[cmd,cmd]]})),
                            (false, json!({"Alt + 1":["next_window",cmd]})),
                        ] {
                            let result = doc.clone().set(path, &map);
                            assert_eq!(result.is_ok(), allowed, "{path} {map}: {:?}", result.err());
                            if let Err(e) = result {
                                assert!(e.to_string().contains("removed layout"), "{e}");
                            }
                            count += 1;
                        }
                    }
                }
            }
            assert_eq!(count, 126);
        }

        /// Each removed name's warning names its line, however the string is spelled, with LF and
        /// CRLF.
        #[test]
        fn warning_matrix() {
            let mut bad = vec![];
            let mut count = 0;
            for (v, offset) in [
                ("'stack'", 0),
                ("\"stack\"", 0),
                ("\"st\\u0061ck\"", 0),
                ("'''stack'''", 0),
                ("'''\nstack'''", 1),
                ("\"\"\"stack\"\"\"", 0),
                ("\"\"\"\nst\\\n ack\"\"\"", 1),
                ("\"\"\"\\\n \t \\\n \n \t \\u0073tack\"\"\"", 3),
                ("\"\"\"\n\\ \t\n \n \t \\U00000073tack\"\"\"", 3),
                ("{\n\"st\\u0061ck\"=[]}", 1),
            ] {
                for (input, line) in [
                    (format!("settings.layout.mode={v}\n[keys]\n"), 1),
                    (
                        format!(
                            "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules=[[0,{v}]]\n"
                        ),
                        4,
                    ),
                    (
                        format!(
                            "[settings]\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace=1\nlayout={v}\n"
                        ),
                        5,
                    ),
                    (
                        format!(
                            "[settings]\n[keys]\n'Alt + 1'=[[{{set_workspace_layout=[0,{v}]}}]]\n"
                        ),
                        3,
                    ),
                    (
                        format!(
                            "[settings]\n[keys]\n[[binding_modes.nav.'Alt + 1']]\nset_workspace_layout.mode={v}\n"
                        ),
                        4,
                    ),
                ] {
                    for newline in ["\n", "\r\n"] {
                        let input = input.replace('\n', newline);
                        Config::parse_validated(&input).unwrap();
                        let messages = removed_layout_warnings(&input);
                        count += 1;
                        if messages.len() != 1
                            || !messages[0].starts_with(&format!("line {}:", line + offset))
                        {
                            bad.push(format!(
                                "{input:?} expected {} => {messages:?}",
                                line + offset
                            ));
                        }
                    }
                }
            }
            assert!(bad.is_empty(), "{}/{count}: {bad:?}", bad.len());
        }

        /// A removed name a document no longer holds cannot be set again, by key or over IPC.
        #[test]
        fn unsaved_draft_does_not_inherit_removed_names() {
            let template = |layout: &str| {
                format!(
                    "settings.layout.mode='{layout}'\n[keys]\n[virtual_workspaces]\nworkspace_rules=[[0,'{layout}']]\n"
                )
            };
            let mut doc = ConfigDocument::parse(&template("stack")).unwrap();
            let mut old = doc.clone();
            doc.set("settings.layout.mode", &json!("bsp")).unwrap();
            doc.set("virtual_workspaces.workspace_rules", &json!([])).unwrap();
            assert!(ConfigDocument::parse(&template("unknown")).is_err());
            let _ = ConfigDocument::load(&template("traditional")).unwrap();
            old.set("settings.layout.mode", &json!("stack")).unwrap();
            old.set("virtual_workspaces.workspace_rules", &json!([[0, "stack"]])).unwrap();
            for candidate in ["traditional", "stack", "floating"] {
                let before = doc.to_string();
                assert!(doc.set("settings.layout.mode", &json!(candidate)).is_err());
                assert!(
                    doc.set("virtual_workspaces.workspace_rules", &json!([[0, candidate]]))
                        .is_err()
                );
                assert_eq!(doc.to_string(), before);
                let mut wire = serde_json::to_value(doc.source().unwrap()).unwrap();
                wire["virtual_workspaces"]["workspace_rules"] = json!([[0, candidate]]);
                assert!(serde_json::from_value::<ConfigSource>(wire).is_err());
            }
        }
    }

    /// Settings saves around removed layout names: verify-12's checks with their assertions
    /// as written.
    mod verify_12_shared_repros {
        use serde_json::json;

        use super::{rename, set_workspace_display, set_workspace_layout};
        use crate::common::config::*;

        const PREFIX: &str = "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace_count=2\nworkspace_names=['one','two']\n";

        fn save(text: &str, change: impl FnOnce(&mut ConfigSource)) -> String {
            let doc = ConfigDocument::parse(text).unwrap();
            let mut candidate = doc.source().unwrap();
            change(&mut candidate);
            let request = rift_protocol::RiftRequest::ApplySettingsSource {
                expected_revision: 0,
                source: serde_json::to_value(&candidate).unwrap(),
            };
            let rift_protocol::RiftRequest::ApplySettingsSource { source, .. } =
                serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap()
            else {
                panic!("the request is a settings source")
            };
            let incoming = serde_json::from_value(source).unwrap();
            let edited = doc
                .edited(|s| {
                    *s = incoming;
                    Ok(())
                })
                .unwrap();
            let saved = edited.document.to_string();
            assert!(
                candidate == ConfigDocument::parse(&saved).unwrap().source().unwrap(),
                "wrong reload: {saved}"
            );
            saved
        }

        fn renamed(text: &str) -> toml::Value {
            let saved = save(text, |s| s.rename_keymap("nav", "browse".into()).unwrap());
            toml::from_str(&saved).unwrap()
        }

        /// A renamed keymap keeps the removed layout names its bindings write, beside a binding that switches to it.
        #[test]
        fn a_renamed_keymap_keeps_the_removed_names_in_its_own_bindings() {
            let text = "[settings]\n[keys]\n[binding_modes.nav]\n'Alt + 1'={set_workspace_layout={mode='stack'}}\n'Alt + 2'={binding_mode='nav'}\n";
            let raw = renamed(text);
            let map = &raw["binding_modes"]["browse"];
            assert_eq!(map["Alt + 2"]["binding_mode"].as_str(), Some("browse"));
            assert_eq!(
                map["Alt + 1"]["set_workspace_layout"]["mode"].as_str(),
                Some("stack"),
                "{map}"
            );
        }

        /// A sequence nested in a binding keeps its removed layout name when another step of it names a renamed keymap.
        #[test]
        fn a_rename_keeps_removed_names_in_a_nested_sequence_naming_the_keymap() {
            let text = "[settings]\n[keys]\n'Alt + 1'=[[{set_workspace_layout={mode='traditional'}},{binding_mode='nav'}]]\n[binding_modes.nav]\n";
            let raw = renamed(text);
            let seq = &raw["keys"]["Alt + 1"][0];
            assert_eq!(seq[1]["binding_mode"].as_str(), Some("browse"));
            assert_eq!(
                seq[0]["set_workspace_layout"]["mode"].as_str(),
                Some("traditional"),
                "{seq}"
            );
        }

        /// A sequence written as an array of tables keeps its removed layout name when another step names a renamed keymap.
        #[test]
        fn a_rename_keeps_removed_names_in_a_sequence_written_as_an_array_of_tables() {
            let text = "[settings]\n[keys]\n[binding_modes.nav]\n[[binding_modes.stack.'Alt + 1']]\nset_workspace_layout={mode='stack'}\n[[binding_modes.stack.'Alt + 1']]\nbinding_mode='nav'\n";
            let raw = renamed(text);
            let seq = &raw["binding_modes"]["stack"]["Alt + 1"];
            assert_eq!(seq[1]["binding_mode"].as_str(), Some("browse"));
            assert_eq!(
                seq[0]["set_workspace_layout"]["mode"].as_str(),
                Some("stack"),
                "{seq}"
            );
        }

        /// Two keymaps renamed in one save keep their own removed layout names.
        #[test]
        #[ignore = "verify-12 blockers 1-2, two renamed keymaps whose bindings read the same: a decision for Hassan (decision 2)"]
        fn two_renamed_keymaps_keep_their_own_removed_names() {
            let text = "[settings]\n[keys]\n[binding_modes.nav]\n'Alt + 1'={set_workspace_layout={mode='stack'}} # nav\n[binding_modes.edit]\n'Alt + 1'={set_workspace_layout={mode='traditional'}} # edit\n";
            let saved = save(text, |s| {
                s.rename_keymap("nav", "browse".into()).unwrap();
                s.rename_keymap("edit", "change".into()).unwrap();
            });
            let raw: toml::Value = toml::from_str(&saved).unwrap();
            let mode = |key: &str| {
                raw["binding_modes"][key]["Alt + 1"]["set_workspace_layout"]["mode"]
                    .as_str()
                    .unwrap()
            };
            assert_eq!(
                (mode("browse"), mode("change")),
                ("stack", "traditional"),
                "{saved}"
            );
        }

        /// A keymap written inline, in any of its spellings, keeps its removed layout names when renamed.
        #[test]
        fn a_renamed_inline_keymap_keeps_its_removed_names() {
            for input in [
                "binding_modes={nav={'Alt + 1'={set_workspace_layout=[0,'stack']}}}",
                "[binding_modes]\nnav={'Alt + 1'={set_workspace_layout=[0,'stack']}}",
                "binding_modes.nav.'Alt + 1'.set_workspace_layout=[0,'stack']",
            ] {
                let raw = renamed(&format!("{input}\n[settings]\n[keys]\n"));
                let map = &raw["binding_modes"]["browse"];
                let args = &map["Alt + 1"]["set_workspace_layout"];
                assert_eq!(
                    args.get(1).or_else(|| args.get("mode")).unwrap().as_str(),
                    Some("stack"),
                    "{map}"
                );
            }
        }

        /// A step that a save writes anew is written as it reads, not in a neighbouring step's removed name.
        #[test]
        fn a_new_step_does_not_take_its_neighbours_removed_name() {
            let text = "[settings]\n[keys]\n'Alt + 1'=[{set_workspace_layout={mode='stack'}},'next_window']\n";
            let saved = save(text, |s| {
                let crate::actor::wm_controller::WmCommand::Sequence(steps) =
                    s.keys.get_mut("Alt + 1").unwrap()
                else {
                    panic!("the binding is a sequence")
                };
                steps[1] =
                    serde_json::from_value(json!({"set_workspace_layout":{"mode":"bsp"}})).unwrap();
            });
            let raw: toml::Value = toml::from_str(&saved).unwrap();
            let seq = &raw["keys"]["Alt + 1"];
            assert_eq!(seq[0]["set_workspace_layout"]["mode"].as_str(), Some("stack"));
            assert_eq!(
                seq[1]["set_workspace_layout"]["mode"].as_str(),
                Some("bsp"),
                "{saved}"
            );
        }

        /// Moving the later of two rules that read the same to another workspace keeps the first one's text and place.
        #[test]
        fn moving_the_last_of_two_equal_rules_keeps_the_first_in_place() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  # first, stays on one\n  {{workspace=0,layout='stack'}},\n  # second, moves to two\n  {{workspace=0,layout='traditional'}},\n]\n"
            );
            let saved = save(&text, |s| {
                let last = &mut s.virtual_workspaces.workspace_rules[1];
                last.workspace = WorkspaceSelector::Index(1);
                last.layout = Some(LayoutMode::Bsp);
            });
            assert!(
                saved.contains("  # first, stays on one\n  {workspace=0,layout='stack'},"),
                "{saved}"
            );
        }

        /// A rule whose name the renames gave to another workspace is a new rule, written as it reads.
        #[test]
        fn a_rule_for_a_name_given_to_another_workspace_is_written_anew() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  # only on the first workspace\n  {{workspace='one',layout='stack'}},\n]\n"
            );
            let saved = save(&text, |s| {
                set_workspace_layout(s, 0, None);
                rename(s, 0, "first".into());
                rename(s, 1, "one".into());
                set_workspace_layout(s, 1, Some(LayoutMode::Bsp));
            });
            let raw: toml::Value = toml::from_str(&saved).unwrap();
            let row = &raw["virtual_workspaces"]["workspace_rules"][0];
            assert_eq!(row["layout"].as_str(), Some("bsp"), "{saved}");
        }

        /// A workspace rename and a rule moved to another workspace keep the untouched rule's text and place.
        #[test]
        fn a_rename_and_a_move_keep_the_untouched_rule_in_place() {
            let text = format!(
                "{PREFIX}workspace_rules=[\n  # first, stays here\n  {{workspace=0,layout='stack'}},\n  # named rule\n  {{workspace='one',layout='traditional'}},\n]\n"
            );
            let saved = save(&text, |s| {
                rename(s, 0, "first".into());
                let last = &mut s.virtual_workspaces.workspace_rules[1];
                last.workspace = WorkspaceSelector::Index(1);
                last.layout = Some(LayoutMode::Bsp);
            });
            assert!(
                saved.contains("  # first, stays here\n  {workspace=0,layout='stack'},"),
                "{saved}"
            );
        }

        /// Setting a binding writes the payload whatever place and spelling held it before.
        #[test]
        fn a_binding_set_writes_each_place_and_spelling() {
            let mut count = 0;
            for name in ["stack", "traditional", "floating"] {
                for map in ["keys", "stack", "floating", "nav.edit"] {
                    let other = if name == "stack" {
                        "traditional"
                    } else {
                        "stack"
                    };
                    let path = if map == "keys" {
                        "keys".to_owned()
                    } else {
                        format!("binding_modes.'{map}'")
                    };
                    let header = if map == "keys" {
                        "[settings]"
                    } else {
                        "[settings]\n[keys]"
                    };
                    for (original, to) in [
                        (format!("[0,'{name}']"), json!({"mode": name, "workspace": 1})),
                        (format!("{{mode='{name}',workspace=1}}"), json!([1, name])),
                    ] {
                        let first = format!("set_workspace_layout={original}");
                        let second = format!("set_workspace_layout=[1,'{other}']");
                        let cmd = json!({"set_workspace_layout":to});
                        let sibling = json!({"set_workspace_layout":[1,other]});
                        for (body, payload) in [
                            (
                                format!(
                                    "[[{path}.'Alt + 1']]\n{first}\n[[{path}.'Alt + 1']]\n{second}"
                                ),
                                json!([cmd, sibling]),
                            ),
                            (
                                format!("[{path}]\n'Alt + 1'=[[[{{{first}}},{{{second}}}]]]"),
                                json!([[[cmd, sibling]]]),
                            ),
                            (
                                format!("[{path}]\n'Alt + 1'=[{{{first}}},{{{second}}}]"),
                                json!([cmd, sibling]),
                            ),
                        ] {
                            let text = format!("{header}\n{body}\n");
                            let mut doc = ConfigDocument::parse(&text).unwrap();
                            let (key, payload) = if map == "keys" {
                                ("keys", json!({"Alt + 1":payload}))
                            } else {
                                ("binding_modes", json!({(map):{"Alt + 1":payload}}))
                            };
                            doc.set(key, &payload)
                                .unwrap_or_else(|e| panic!("rejected: {text} => {payload}: {e}"));
                            let saved = doc.to_string();
                            let raw: toml::Value = toml::from_str(&saved).unwrap();
                            assert_eq!(serde_json::to_value(&raw[key]).unwrap(), payload);
                            count += 1;
                        }
                    }
                }
            }
            assert_eq!(count, 72);
        }

        /// Each rule edit keeps the untouched rules around it in order, with their text.
        #[test]
        fn edits_keep_the_untouched_neighbouring_rules_in_order() {
            for a in ["stack", "traditional", "floating", "bsp"] {
                for b in ["stack", "traditional", "floating", "bsp"] {
                    for left in [
                        format!("[0,'{a}']"),
                        format!("{{workspace=0,layout='{a}'}}"),
                    ] {
                        let right = format!("{{workspace='one',layout='{b}'}}");
                        let text = format!(
                            "{PREFIX}workspace_rules=[\n  # first\n  {left},\n  {{workspace=1,layout='master_stack'}},\n  # third\n  {right},\n]\n"
                        );
                        for edit in 0..4 {
                            let saved = save(&text, |s| match edit {
                                0 => set_workspace_layout(s, 1, None),
                                1 => set_workspace_display(s, 1, vec!["left".into()]),
                                2 => rename(s, 1, "new".into()),
                                _ => {
                                    s.virtual_workspaces.workspace_rules[1].workspace =
                                        WorkspaceSelector::Name("fresh".into())
                                }
                            });
                            let l = saved.find(&format!("  # first\n  {left},")).unwrap();
                            let r = saved.find(&format!("  # third\n  {right},")).unwrap();
                            assert!(l < r, "{saved}");
                        }
                    }
                }
            }
        }
    }
}
