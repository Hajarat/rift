//! Settings > Border page, with live preview and native colour wells.

use std::rc::Rc;

use cgs::Ui;
use cgs::controls::NumberSlider;
use cgs::layout::HStack;
use cgs::settings::{Section, SettingsPage, ValidationMessage};
use cgs::text::Caption;
use cgs::view::NativeView;
use objc2_app_kit::NSView;

use super::{FormBuilder, Model, Page};
use crate::common::config::{
    BorderSettings, ConfigSchema, GapSettings, RgbaColor, format_hex_color,
};
use crate::sys::border_controls::{BorderPreviewControl, ColorWellControl};

struct ColorWell(ColorWellControl);

impl ColorWell {
    fn new(ui: &Ui, supports_alpha: bool, on_change: impl Fn(RgbaColor) + 'static) -> Self {
        let control = ColorWellControl::new(ui.mtm(), supports_alpha, on_change);
        let well = Self(control);
        well.width(54.0);
        well.height(22.0);
        well
    }

    fn set_color(&self, color: RgbaColor) {
        self.0.set_color(color);
    }

    fn set_enabled(&self, enabled: bool) {
        self.0.set_enabled(enabled);
    }
}

impl NativeView for ColorWell {
    fn ns_view(&self) -> &NSView {
        self.0.view()
    }
}

struct BorderPreview(BorderPreviewControl);

impl BorderPreview {
    fn new(ui: &Ui) -> Self {
        Self(BorderPreviewControl::new(ui.mtm()))
    }

    fn update(&self, border: &BorderSettings, gaps: &GapSettings) {
        self.0.update(border, gaps);
    }
}

impl NativeView for BorderPreview {
    fn ns_view(&self) -> &NSView {
        self.0.view()
    }
}

fn format_points(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

fn effective_inner_gap(gaps: &GapSettings) -> f64 {
    gaps.inner.horizontal.min(gaps.inner.vertical).max(0.0)
}

pub(super) fn page(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    f.tooltips = true;

    let preview = Rc::new(BorderPreview::new(&ui));
    preview.height(140.0);
    preview.accessibility_label("Border preview showing focused and unfocused windows");
    f.sync_when(
        &preview,
        |s| (s.settings.ui.border.clone(), s.settings.layout.gaps.clone()),
        |view, (border, gaps)| view.update(border, gaps),
    );
    let weak_preview = Rc::downgrade(&preview);
    f.live_preview = Some(Rc::new(move |source| {
        if let Some(preview) = weak_preview.upgrade() {
            preview.update(&source.settings.ui.border, &source.settings.layout.gaps);
        }
    }));

    let mut section = f.fields(
        Section::new(&ui, ""),
        &["enabled"],
        |s| &s.settings.ui.border,
        |s| &mut s.settings.ui.border,
    );

    // Width slider + number field (1 to 20 pt).
    let (slider, input, width_message) = f.numeric_controls(
        "Width",
        1.0,
        false,
        Some(Rc::new(|_| (BorderSettings::MIN_WIDTH, BorderSettings::MAX_WIDTH))),
        |s| s.settings.ui.border.width,
        |s, v| s.settings.ui.border.width = v,
    );
    if let Some(slider) = slider {
        let width_row = f.row(
            "Width",
            NumberSlider::with_unit(&ui, slider, input, "pt"),
            width_message,
        );
        if let Some(field) = BorderSettings::field("width") {
            section = section.row(f.schema_metadata(width_row, field, |s| &s.settings.ui.border));
        } else {
            section = section.row(width_row);
        }
    }

    // Colours: start_color (top-left) and end_color (bottom-right) side by side.
    let colors_message = Rc::new(ValidationMessage::new(&ui));
    let commit_start = f.assign(
        |s| s.settings.ui.border.start_color.clone(),
        |s, value| s.settings.ui.border.start_color = value,
        Rc::downgrade(&colors_message),
    );
    let commit_end = f.assign(
        |s| s.settings.ui.border.end_color.clone(),
        |s, value| s.settings.ui.border.end_color = value,
        Rc::downgrade(&colors_message),
    );
    let start_well = Rc::new(ColorWell::new(&ui, true, move |rgba| {
        commit_start(format_hex_color(rgba, false));
    }));
    start_well.accessibility_label("Top-left border colour");
    let end_well = Rc::new(ColorWell::new(&ui, true, move |rgba| {
        commit_end(format_hex_color(rgba, false));
    }));
    end_well.accessibility_label("Bottom-right border colour");

    f.sync_when(
        &start_well,
        |s| (s.settings.ui.border.enabled, s.settings.ui.border.start_rgba()),
        |well, (enabled, color)| {
            well.set_enabled(*enabled);
            well.set_color(*color);
        },
    );
    f.sync_when(
        &end_well,
        |s| (s.settings.ui.border.enabled, s.settings.ui.border.end_rgba()),
        |well, (enabled, color)| {
            well.set_enabled(*enabled);
            well.set_color(*color);
        },
    );
    let colors_control = HStack::new(&ui).spacing(10.0).push(start_well).push(end_well);
    let colors_row = f.row("Colours", colors_control, colors_message);
    if let Some(field) = BorderSettings::field("start_color") {
        section = section.row(f.schema_metadata(colors_row, field, |s| &s.settings.ui.border));
    } else {
        section = section.row(colors_row);
    }

    // Border on other windows toggle.
    section = f.fields(
        section,
        &["unfocused"],
        |s| &s.settings.ui.border,
        |s| &mut s.settings.ui.border,
    );

    // Other windows' colour well (supports alpha).
    let unfocused_message = Rc::new(ValidationMessage::new(&ui));
    let commit_unfocused = f.assign(
        |s| s.settings.ui.border.unfocused_color.clone(),
        |s, value| s.settings.ui.border.unfocused_color = value,
        Rc::downgrade(&unfocused_message),
    );
    let unfocused_well = Rc::new(ColorWell::new(&ui, true, move |rgba| {
        commit_unfocused(format_hex_color(rgba, true));
    }));
    unfocused_well.accessibility_label("Other windows’ border colour");
    f.sync_when(
        &unfocused_well,
        |s| {
            (
                s.settings.ui.border.enabled && s.settings.ui.border.unfocused,
                s.settings.ui.border.unfocused_rgba(),
            )
        },
        |well, (enabled, color)| {
            well.set_enabled(*enabled);
            well.set_color(*color);
        },
    );
    let unfocused_row = f.row("Other windows’ colour", unfocused_well, unfocused_message);
    if let Some(field) = BorderSettings::field("unfocused_color") {
        section = section.row(f.schema_metadata(unfocused_row, field, |s| &s.settings.ui.border));
    } else {
        section = section.row(unfocused_row);
    }

    // Note below the form: warns when unfocused is on with no room, otherwise shows gap guidance.
    let note = Rc::new(Caption::new(&ui, ""));
    f.sync_when(
        &note,
        |s| (s.settings.ui.border.clone(), s.settings.layout.gaps.clone()),
        |caption, (border, gaps)| {
            if border.enabled
                && border.unfocused
                && border.unfocused_width(&gaps.inner).is_none()
            {
                caption.set_text("Other windows’ borders need gaps wider than the border.");
            } else {
                let n = format_points(effective_inner_gap(gaps));
                caption.set_text(&format!(
                    "Width below or equal to your gaps looks best. Yours are {n} pt."
                ));
            }
        },
    );

    f.finish(
        SettingsPage::new(&ui, "")
            .section(Section::form(&ui, "").content(preview))
            .section(section.footer(note)),
    )
}
