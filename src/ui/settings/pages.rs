// Modified in the Hajarat/rift fork, December 2026: the About page loses the update check,
// the upstream links and the sponsor credit; the Licenses page is added.
// Also three layouts (bsp, master_stack, scrolling), a workspace floating flag,
// overview swipe with its macOS note, and mouse buttons.
use cgs::app::Application;
use cgs::controls::{
    Button, ChipEdit, LayoutPreview, NumberField, Popup, PreviewAnimation, PreviewWindow,
    ValueChips,
};
use cgs::input::{KeyRecorder, ModifierRecorder, Modifiers};
use cgs::layout::{Disclosure, HStack, Spacer, VStack};
use cgs::settings::{Section, SettingsPage, SettingsRow, ValidationMessage};
use cgs::style::Font;
use cgs::tabs::TabSelector;
use cgs::text::{Caption, Label, SubsectionTitle};
use cgs::view::{Metrics, NativeControl, NativeView};
use cgs::{CGPoint, CGRect, CGSize, Insets, Ui};
use objc2_app_kit::NSAccessibility;

use super::*;
use crate::common::config::*;
use crate::layout_engine::Orientation;

/// Popup choices for every layout mode.
pub(super) fn layouts() -> &'static [(&'static str, LayoutMode)] {
    static LAYOUTS: std::sync::LazyLock<Vec<(&'static str, LayoutMode)>> =
        std::sync::LazyLock::new(|| {
            LayoutMode::CONFIG_CHOICES
                .iter()
                .enumerate()
                .map(|(index, choice)| (choice.0, LayoutMode::from_config_choice(index).unwrap()))
                .collect()
        });
    &LAYOUTS
}

pub(super) fn layout_title(mode: LayoutMode) -> &'static str {
    LayoutMode::CONFIG_CHOICES[mode.config_choice_index()].0
}

fn insertion() -> Vec<(&'static str, WindowInsertionPoint)> {
    vec![
        ("Next to selection", WindowInsertionPoint::NextToSelection),
        ("End of layout", WindowInsertionPoint::EndOfTree),
    ]
}
fn arrangement() -> Vec<(&'static str, Orientation)> {
    vec![
        ("Horizontal", Orientation::Horizontal),
        ("Vertical", Orientation::Vertical),
    ]
}

pub(super) fn build(ui: Ui, model: &Rc<Model>, id: Category) -> Page {
    match id {
        Category::General => general(ui, model),
        Category::Workspaces => super::editors::workspaces(ui, model),
        Category::Rules => super::editors::rules(ui, model),
        Category::Keyboard => super::commands::keyboard(ui, model),
        Category::Mouse => input(ui, model),
        Category::MenuBar => super::interface::menu_bar(ui, model),
        Category::Overview => super::interface::overview(ui, model),
        Category::StackTabs => super::interface::stack_tabs(ui, model),
        Category::Border => super::border::page(ui, model),
        Category::DictationGlow => super::glow::page(ui, model),
        Category::About => FormBuilder::new(ui, model).finish(about(ui)),
        Category::Licenses => FormBuilder::new(ui, model).finish(super::licenses::page(ui)),
        Category::Advanced => advanced(ui, model),
        Category::Layouts => unreachable!("Layouts owns its inline inspector"),
    }
}

fn general(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let section = f.schema_section(
        "Window behavior",
        "general",
        |s| &s.settings,
        |s| &mut s.settings,
    );
    f.finish(SettingsPage::new(&ui, "").section(section))
}

/// Stable window identities let the emblem demonstrate Rift without rebuilding views.
fn about_layout(index: usize) -> [PreviewWindow; 3] {
    let frames = match index {
        1 => [
            (0.0, 0.0, 76.0, 140.0),
            (84.0, 0.0, 68.0, 140.0),
            (160.0, 0.0, 76.0, 140.0),
        ],
        2 => [
            (0.0, 0.0, 114.0, 66.0),
            (122.0, 0.0, 114.0, 66.0),
            (0.0, 74.0, 236.0, 66.0),
        ],
        _ => [
            (0.0, 0.0, 138.0, 140.0),
            (146.0, 0.0, 90.0, 66.0),
            (146.0, 74.0, 90.0, 66.0),
        ],
    };
    std::array::from_fn(|id| {
        let (x, y, w, h) = frames[id];
        PreviewWindow::new(id as u64, CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)))
    })
}

fn about_identity(ui: &Ui) -> VStack {
    let preview = Rc::new(LayoutPreview::illustration(ui, CGSize::new(236.0, 140.0)));
    preview.set_windows(&about_layout(0), PreviewAnimation::Immediate);
    preview.ns_view().setAccessibilityElement(false);
    let weak_preview = Rc::downgrade(&preview);
    let mut layout = 0;
    let emblem = Button::new(ui, "").borderless().on_click(move || {
        if let Some(preview) = weak_preview.upgrade() {
            layout = (layout + 1) % 3;
            preview.set_windows(
                &about_layout(layout),
                PreviewAnimation::Animated(std::time::Duration::from_millis(280)),
            );
        }
    });
    emblem.width(268.0);
    emblem.height(144.0);
    emblem.accessibility_label("Rearrange windows");
    emblem.accessibility_help("Show another Rift layout. Respects Reduce Motion.");
    emblem.tooltip("A place for every window. Click to try another layout.");
    emblem.ns_button().setFocusRingType(objc2_app_kit::NSFocusRingType::Exterior);
    emblem.ns_view().addSubview(preview.ns_view());
    preview
        .ns_view()
        .centerXAnchor()
        .constraintEqualToAnchor(&emblem.ns_view().centerXAnchor())
        .setActive(true);
    preview
        .ns_view()
        .centerYAnchor()
        .constraintEqualToAnchor(&emblem.ns_view().centerYAnchor())
        .setActive(true);
    let centered = |text: &str, font: &objc2_app_kit::NSFont, color: &objc2_app_kit::NSColor| {
        let label = Label::new(ui, text).font(font).color(color).wrapping();
        label.ns_text_field().setAlignment(objc2_app_kit::NSTextAlignment::Center);
        label
    };
    VStack::new(ui)
        .spacing(6.0)
        .push(stage(ui, emblem, None))
        .push(centered(
            "Rift",
            &objc2_app_kit::NSFont::systemFontOfSize_weight(28.0, unsafe {
                objc2_app_kit::NSFontWeightSemibold
            }),
            &cgs::style::Color::label(),
        ))
        .push(centered(
            &format!("Version {}", env!("CARGO_PKG_VERSION")),
            &Font::caption(),
            &cgs::style::Color::secondary_label(),
        ))
        .keep(preview)
}

fn about(ui: Ui) -> SettingsPage {
    let credit = super::licenses::caption(
        &ui,
        "A modified version of Rift by acsandmann, which began as glide by tmandry. \
         Settings > Licenses lists their licences and every open-source component.",
    );
    credit.ns_text_field().setAlignment(objc2_app_kit::NSTextAlignment::Center);
    let (top, bottom) = (Spacer::new(&ui), Spacer::new(&ui));
    top.height(8.0);
    bottom.min_height(8.0);
    let content = VStack::new(&ui)
        .spacing(0.0)
        .push(top)
        .push(VStack::new(&ui).spacing(20.0).push(about_identity(&ui)).push(credit))
        .push(bottom);
    let page = SettingsPage::new(&ui, "").content_width(648.0).section(content);
    let scroll = page.ns_scroll_view();
    let document = scroll.documentView().unwrap();
    document
        .heightAnchor()
        .constraintGreaterThanOrEqualToAnchor(&scroll.contentView().heightAnchor())
        .setActive(true);
    page
}

/// The shared new-window position each layout follows unless it overrides it.
pub(super) fn window_position(f: &mut FormBuilder) -> SettingsRow {
    f.inherited_popup(
        "New window position",
        insertion(),
        |s| s.settings.layout.base.window_insertion_point,
        |_| WindowInsertionPoint::default(),
        |s, v| s.settings.layout.base.window_insertion_point = v,
    )
    .tooltip("Where layouts insert new windows, unless a layout chooses its own.")
}

/// A screen-shaped spacing preview, 16:10 like a Mac display.
pub(super) const PREVIEW: CGSize = CGSize::new(192.0, 120.0);

/// Spacing on a representative desktop, shared or as `display` sees it, following
/// slider drags live.
pub(super) fn gap_preview(
    ui: Ui,
    f: &mut FormBuilder,
    display: Option<String>,
    size: CGSize,
) -> impl NativeView {
    let preview = Rc::new(LayoutPreview::new(&ui, size));
    let illustration = preview.clone();
    let update: Rc<dyn Fn(&ConfigSource)> = Rc::new(move |s| {
        let size = illustration.canvas_size();
        let gaps = s.settings.layout.gaps.effective_for_display(display.as_deref());
        // Compress gaps so small ones stay visible and large ones still leave room for windows.
        let scaled = |v: f64| v.clamp(0.0, 200.0).sqrt() * size.width / 140.0;
        let left = scaled(gaps.outer.left);
        let top = scaled(gaps.outer.top);
        let width = (size.width - left - scaled(gaps.outer.right)).max(24.0);
        let height = (size.height - top - scaled(gaps.outer.bottom)).max(24.0);
        let horizontal = scaled(gaps.inner.horizontal);
        let vertical = scaled(gaps.inner.vertical);
        let half = ((width - horizontal) / 2.0).max(8.0);
        let right = left + half + horizontal;
        let half_height = ((height - vertical) / 2.0).max(8.0);
        let window = |id, x, y, height| {
            PreviewWindow::new(id, CGRect::new(CGPoint::new(x, y), CGSize::new(half, height)))
        };
        illustration.set_windows(
            &[
                window(0, left, top, height),
                window(1, right, top, half_height),
                window(2, right, top + half_height + vertical, half_height),
            ],
            PreviewAnimation::default(),
        );
    });
    f.live_preview = Some(update.clone());
    f.sync.push(Box::new(move |source| update(source)));
    preview.accessibility_label("Preview of screen edges and spacing between windows");
    preview
}

/// Screen edges, in the order spacing editors list them.
pub(super) const EDGES: [&str; 4] = ["Top", "Right", "Bottom", "Left"];
/// Directions between windows.
pub(super) const AXES: [&str; 2] = ["Horizontal", "Vertical"];

/// An outer edge (`EDGES`) or inner axis (`AXES`) of the effective spacing.
/// `None` reads the first and writes every one.
pub(super) fn spacing_gap(
    source: &ConfigSource,
    display: Option<&str>,
    outer: bool,
    axis: Option<usize>,
) -> f64 {
    let gaps = source.settings.layout.gaps.effective_for_display(display);
    let axis = axis.unwrap_or(0);
    if outer {
        [
            gaps.outer.top,
            gaps.outer.right,
            gaps.outer.bottom,
            gaps.outer.left,
        ][axis]
    } else {
        [gaps.inner.horizontal, gaps.inner.vertical][axis]
    }
}

/// Writes global spacing, or a display override seeded from the effective values.
pub(super) fn set_spacing_gap(
    source: &mut ConfigSource,
    display: Option<&str>,
    outer: bool,
    axis: Option<usize>,
    value: f64,
) {
    let gaps = &mut source.settings.layout.gaps;
    let mut effective = gaps.effective_for_display(display);
    let slots = if outer {
        let o = &mut effective.outer;
        vec![&mut o.top, &mut o.right, &mut o.bottom, &mut o.left]
    } else {
        let i = &mut effective.inner;
        vec![&mut i.horizontal, &mut i.vertical]
    };
    for (index, slot) in slots.into_iter().enumerate() {
        if axis.is_none_or(|axis| axis == index) {
            *slot = value;
        }
    }
    match (display, outer) {
        (Some(display), true) => {
            gaps.per_display.entry(display.to_owned()).or_default().outer = Some(effective.outer)
        }
        (Some(display), false) => {
            gaps.per_display.entry(display.to_owned()).or_default().inner = Some(effective.inner)
        }
        (None, true) => gaps.outer = effective.outer,
        (None, false) => gaps.inner = effective.inner,
    }
}

/// Shared spacing. Simple sets every edge, and both directions between windows, with
/// one slider each; Custom sets each value. Switching only changes the controls, so
/// custom values stay until a simple slider is moved.
pub(super) fn layout_spacing(ui: Ui, model: &Rc<Model>) -> Page {
    let source = model.source.borrow();
    let gaps = source.settings.layout.gaps.effective_for_display(None);
    let custom = gaps.outer.top != gaps.outer.bottom
        || gaps.outer.top != gaps.outer.left
        || gaps.outer.top != gaps.outer.right
        || gaps.inner.horizontal != gaps.inner.vertical;
    drop(source);
    let mut f = FormBuilder::new(ui, model);
    // Built first, so the sliders preview their drags in it.
    let preview = gap_preview(ui, &mut f, None, PREVIEW);
    let alignment = cgs::settings::FormAlignment::new(180.0);
    let mut simple = Section::form(&ui, "").aligned(&alignment);
    let mut detailed = Section::form(&ui, "").aligned(&alignment);
    for (outer, title, names) in [
        (true, "Screen edges", &EDGES[..]),
        (false, "Between windows", &AXES[..]),
    ] {
        let (slider, input, message) = f.numeric_controls(
            title,
            1.0,
            true,
            Some(Rc::new(|_: &ConfigSource| (0.0, 100.0))),
            move |source| spacing_gap(source, None, outer, None),
            move |source, value| set_spacing_gap(source, None, outer, None, value),
        );
        let value = input.unit_field(&ui, "pt");
        input.min_width(Metrics::VALUE_FIELD_WIDTH);
        // The bezel hosts the field’s view; keep its Rust owner with the row.
        let slider = slider.unwrap();
        let control = HStack::new(&ui).spacing(8.0).push(slider.clone()).push(value).keep(input);
        simple = simple.row(f.row(title, control, message).stretch_slider(slider.ns_slider()));
        let mut messages = Vec::new();
        let fields = names
            .iter()
            .enumerate()
            .map(|(axis, name)| {
                let (_, input, message) = f.numeric_controls(
                    &format!("{title}, {name}"),
                    1.0,
                    true,
                    None,
                    move |source| spacing_gap(source, None, outer, Some(axis)),
                    move |source, value| set_spacing_gap(source, None, outer, Some(axis), value),
                );
                messages.push(message);
                (*name, input)
            })
            .collect::<Vec<_>>();
        let first = objc2::Message::retain(fields[0].1.ns_text_field());
        let control = messages.into_iter().fold(
            VStack::new(&ui)
                .spacing(2.0)
                .push(cgs::controls::number_field_group(&ui, "pt", fields)),
            |stack, message| stack.push(message),
        );
        detailed = detailed.row(SettingsRow::new(&ui, title, control).label_baseline(&first));
    }
    let (simple, detailed) = (Rc::new(simple), Rc::new(detailed));
    simple.set_hidden(custom);
    detailed.set_hidden(!custom);
    let (weak_simple, weak_detailed) = (Rc::downgrade(&simple), Rc::downgrade(&detailed));
    let mode = TabSelector::new(&ui, &["Simple", "Custom"]).on_change(move |index| {
        if let (Some(simple), Some(detailed)) = (weak_simple.upgrade(), weak_detailed.upgrade()) {
            simple.set_hidden(index != 0);
            detailed.set_hidden(index == 0);
        }
    });
    mode.set_selected(usize::from(custom));
    mode.accessibility_label("Spacing controls");
    let page = VStack::new(&ui)
        .spacing(12.0)
        .push(stage(&ui, preview, Some(Box::new(mode))))
        .push(simple)
        .push(detailed);
    alignment.apply();
    f.finish(page)
}

/// A spacing preview centered above its editor, like a display arrangement, with an
/// optional control beneath it.
pub(super) fn stage(
    ui: &Ui,
    preview: impl NativeView,
    below: Option<Box<dyn NativeView>>,
) -> VStack {
    let centered = |view: Box<dyn NativeView>| {
        let (leading, trailing) = (Spacer::new(ui), Spacer::new(ui));
        let equal = leading.ns_view().widthAnchor();
        let other = trailing.ns_view().widthAnchor();
        let row = HStack::new(ui).push(leading).push(view).push(trailing);
        // Equal margins once both share the row.
        equal.constraintEqualToAnchor(&other).setActive(true);
        row
    };
    let stage = VStack::new(ui).spacing(10.0).insets(Insets {
        top: 4.0,
        left: 0.0,
        bottom: 4.0,
        right: 0.0,
    });
    let stage = stage.push(centered(Box::new(preview)));
    match below {
        Some(view) => stage.push(centered(view)),
        None => stage,
    }
}

/// A ratio as a percentage, without float noise such as `56.99999999999999`.
pub(super) fn percentage_text(ratio: f64) -> String {
    format!("{:.2}", ratio * 100.0)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

type Following = (&'static str, &'static str, fn(&str) -> String);
const SHARED_POSITION: Following = ("Use shared setting", "Shared", |value| {
    format!("Shared setting: {value}")
});
const AUTOMATIC: Following = ("Automatic", "Automatic", |value| {
    format!("{value}, to suit the master side")
});

pub(super) fn layout_options(ui: Ui, model: &Rc<Model>, mode: LayoutMode) -> Page {
    let mut f = FormBuilder::new(ui, model);
    f.tooltips = true;
    let alignment = cgs::settings::FormAlignment::new(180.0);
    let subsection = |title: &str| {
        let title = SubsectionTitle::new(&ui, title);
        title
            .ns_text_field()
            .setFont(Some(&objc2_app_kit::NSFont::systemFontOfSize_weight(
                objc2_app_kit::NSFont::smallSystemFontSize(),
                unsafe { objc2_app_kit::NSFontWeightMedium },
            )));
        Section::form(&ui, "").aligned(&alignment).content(title)
    };
    let options = || match mode {
        LayoutMode::MasterStack => subsection("Master area"),
        LayoutMode::Scrolling => subsection("Column sizing"),
        _ => Section::form(&ui, "").aligned(&alignment),
    };
    // A layout either follows the shared position or overrides it.
    macro_rules! insertion_point {
        ($layout:ident) => {
            f.following_popup(
                "New window position",
                SHARED_POSITION,
                insertion(),
                |s| s.settings.layout.$layout.base.window_insertion_point,
                |s| s.settings.layout.base.window_insertion_point.unwrap_or_default(),
                |s, v| s.settings.layout.$layout.base.window_insertion_point = v,
            )
            .tooltip("Where this layout inserts new windows. Use shared setting follows New window position in Shared settings.")
        };
    }
    let mut page = VStack::new(&ui).spacing(12.0);
    let section = match mode {
        LayoutMode::Bsp => {
            page = page.push(
                f.fields(
                    options(),
                    &["split_by_aspect_ratio"],
                    |s| &s.settings.layout.bsp,
                    |s| &mut s.settings.layout.bsp,
                )
                .row(insertion_point!(bsp))
                .row(aspect_ratio(&mut f)),
            );
            // Stacked groups inside a BSP tree.
            f.fields(
                subsection("Stacked windows"),
                &["stack_offset", "default_orientation"],
                |s| &s.settings.layout.stack,
                |s| &mut s.settings.layout.stack,
            )
        }
        LayoutMode::MasterStack => {
            let master = options().row(
                f.percentage(
                    "Master width",
                    |_| (5.0, 95.0),
                    |s| s.settings.layout.master_stack.master_ratio,
                    |s, v| s.settings.layout.master_stack.master_ratio = v,
                )
                .suffix("%"),
            );
            page = page.push(f.fields(
                master,
                &["master_count", "master_side"],
                |s| &s.settings.layout.master_stack,
                |s| &mut s.settings.layout.master_stack,
            ));
            let natural = |s: &ConfigSource| match s.settings.layout.master_stack.master_side {
                MasterStackSide::Left | MasterStackSide::Right => Orientation::Vertical,
                MasterStackSide::Top | MasterStackSide::Bottom => Orientation::Horizontal,
            };
            f.fields(
                subsection("Arrangement"),
                &["new_window_placement"],
                |s| &s.settings.layout.master_stack,
                |s| &mut s.settings.layout.master_stack,
            )
            .row(f.following_popup(
                "Master arrangement",
                AUTOMATIC,
                arrangement(),
                |s| s.settings.layout.master_stack.master_arrangement,
                natural,
                |s, v| s.settings.layout.master_stack.master_arrangement = v,
            ))
            .row(f.following_popup(
                "Stack arrangement",
                AUTOMATIC,
                arrangement(),
                |s| s.settings.layout.master_stack.stack_arrangement,
                natural,
                |s, v| s.settings.layout.master_stack.stack_arrangement = v,
            ))
            .row(insertion_point!(master_stack))
        }
        LayoutMode::Scrolling => {
            let sizing = options()
                .row(
                    f.percentage(
                        "Default column width",
                        |s| {
                            let scrolling = &s.settings.layout.scrolling;
                            (
                                scrolling.min_column_width_ratio * 100.0,
                                scrolling.max_column_width_ratio * 100.0,
                            )
                        },
                        |s| s.settings.layout.scrolling.column_width_ratio,
                        |s, v| s.settings.layout.scrolling.column_width_ratio = v,
                    )
                    .suffix("%"),
                )
                .row(width_presets(&mut f));
            page = page.push(f.fields(
                sizing,
                &[
                    "preserve_window_sizes",
                    "min_column_width_ratio",
                    "max_column_width_ratio",
                ],
                |s| &s.settings.layout.scrolling,
                |s| &mut s.settings.layout.scrolling,
            ));
            let navigation = f
                .fields(
                    subsection("Navigation"),
                    &["alignment", "focus_navigation_style"],
                    |s| &s.settings.layout.scrolling,
                    |s| &mut s.settings.layout.scrolling,
                )
                // Unset means animated, so only turning it off is written.
                .row(
                    f.switch(
                        "Animate navigation",
                        |s| s.settings.layout.scrolling.animate.unwrap_or(true),
                        |s, v| s.settings.layout.scrolling.animate = (!v).then_some(false),
                    )
                    .description("Recommended")
                    .tooltip("Recommended. Motion shows where columns move as the strip scrolls."),
                );
            page = page.push(navigation);
            subsection("Window placement").row(insertion_point!(scrolling))
        }
    };
    let page = page.push(section);
    alignment.apply();
    f.finish(page)
}

/// BSP’s single-window shape: Automatic fills the space; Custom keeps a width-to-height
/// ratio, entered in its own field rather than mixed with a keyword.
fn aspect_ratio(f: &mut FormBuilder) -> SettingsRow {
    const SIXTEEN_NINE: f64 = 16.0 / 9.0;
    let ui = f.ui;
    let message = Rc::new(ValidationMessage::new(&ui));
    let ratio = |s: &ConfigSource| s.settings.layout.bsp.single_window_aspect_ratio;
    let change = f.assign(
        ratio,
        |s, v| s.settings.layout.bsp.single_window_aspect_ratio = v,
        Rc::downgrade(&message),
    );
    let field = Rc::new(NumberField::new(&ui).range(0.1, 10.0).on_change({
        let change = change.clone();
        move |value| change(Some(value))
    }));
    field.accessibility_label("Width-to-height ratio");
    let model = f.model.clone();
    let mode = Rc::new(Popup::new(&ui).sections([["Automatic"], ["Custom"]]).on_change(
        move |index| {
            let custom = model.upgrade().and_then(|model| ratio(&model.source.borrow()));
            change(if index == 0 {
                None
            } else {
                custom.or(Some(SIXTEEN_NINE))
            });
        },
    ));
    mode.accessibility_label("Single window aspect ratio");
    mode.set_item_badge(0, Some("Default"));
    let value = field.unit_field(&ui, ": 1");
    field.min_width(Metrics::VALUE_FIELD_WIDTH);
    let custom = Rc::new(
        HStack::new(&ui)
            .spacing(8.0)
            .push(value)
            .push(Caption::single_line(&ui, "1.78 is 16:9")),
    );
    let weak = Rc::downgrade(&custom);
    f.sync_when(&mode, ratio, move |mode, ratio| {
        mode.set_selected(usize::from(ratio.is_some()));
        if let Some(custom) = weak.upgrade() {
            custom.set_hidden(ratio.is_none());
        }
    });
    f.sync_when(&field, ratio, |field, ratio| {
        field.set_value(ratio.unwrap_or(SIXTEEN_NINE))
    });
    let control = HStack::new(&ui).spacing(10.0).push(mode).push(custom).keep(field);
    f.row("Single window aspect ratio", control, message).tooltip(
        "Automatic fills the available space with a single window. Custom keeps it at a fixed width-to-height shape.",
    )
}

/// Scrolling’s width presets as chips, in percent of the screen width.
fn width_presets(f: &mut FormBuilder) -> SettingsRow {
    let message = Rc::new(ValidationMessage::new(&f.ui));
    // A chip collection contains distinct controls and structural operations;
    // keep each submission as an ordered transaction rather than coalescing it.
    let model = f.model.clone();
    let error = Rc::downgrade(&message);
    let chips = Rc::new(
        ValueChips::new(&f.ui, "Width preset", "%", 5.0, 100.0)
            .compact()
            .format(|percent| percentage_text(percent / 100.0))
            .on_edit(move |edit| {
                let snapshot = model.upgrade().map(|model| {
                    model.source.borrow().settings.layout.scrolling.preset_column_widths.clone()
                });
                let Some(snapshot) = snapshot else { return };
                Model::submit(
                    &model,
                    Box::new(move |source| {
                        let widths = &mut source.settings.layout.scrolling.preset_column_widths;
                        if let ChipEdit::Add(percent) = edit {
                            widths.push(percent / 100.0);
                            return Ok(());
                        }
                        let resolve = |index: usize| -> Option<usize> {
                            let value = snapshot.get(index)?;
                            if widths.as_slice() == snapshot {
                                return Some(index);
                            }
                            // Duplicates have no stable record identity. If a snapshot
                            // has shifted, only an unambiguous value can identify a chip.
                            if snapshot.iter().filter(|item| *item == value).count() != 1 {
                                return None;
                            }
                            let mut candidates =
                                widths.iter().enumerate().filter(|(_, v)| *v == value);
                            let (found, _) = candidates.next()?;
                            candidates.next().is_none().then_some(found)
                        };
                        let conflict =
                            || "Width presets changed elsewhere. Try the edit again.".to_owned();
                        match edit {
                            ChipEdit::Change(index, percent) => {
                                let index = resolve(index).ok_or_else(conflict)?;
                                widths[index] = percent / 100.0;
                            }
                            ChipEdit::Remove(index) => {
                                let index = resolve(index).ok_or_else(conflict)?;
                                widths.remove(index);
                            }
                            ChipEdit::Move(from, to) if from != to => {
                                let (source, target) = (
                                    resolve(from).ok_or_else(conflict)?,
                                    resolve(to).ok_or_else(conflict)?,
                                );
                                let width = widths.remove(source);
                                let target =
                                    target - usize::from(source < target) + usize::from(from < to);
                                widths.insert(target, width);
                            }
                            ChipEdit::Move(..) => {}
                            ChipEdit::Add(_) => unreachable!(),
                        }
                        Ok(())
                    }),
                    error.clone(),
                );
            }),
    );
    f.sync_when(
        &chips,
        |s| s.settings.layout.scrolling.preset_column_widths.clone(),
        |chips, widths| {
            chips.set_values(&widths.iter().map(|width| width * 100.0).collect::<Vec<_>>());
        },
    );
    f.row("Width presets", chips, message).tooltip(
        "Column widths the preset column width command cycles through, as percentages of the screen width. Drag widths to reorder them; click to adjust, or hover to remove.",
    )
}

fn input(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let mut page = SettingsPage::new(&ui, "");
    let section = f.schema_section("Focus", "pointer", |s| &s.settings, |s| &mut s.settings);
    page = page.section(section);
    page = page.section(title_bar_double_click_section(&ui, &mut f, model));
    let section = f.schema_section(
        "Workspace swipes",
        "main",
        |s| &s.settings.gestures,
        |s| &mut s.settings.gestures,
    );
    let section = add_overview_swipe_rows(&ui, &mut f, model, section);
    let tuning = f.schema_section(
        "",
        "advanced",
        |s| &s.settings.gestures,
        |s| &mut s.settings.gestures,
    );
    page = page.section(section.content(Disclosure::new(&ui, "Advanced swipe settings", tuning)));
    let mut section = Section::new(&ui, "Scrolling layout gestures")
        .description("These gestures navigate the Scrolling layout strip.");
    let mut tuning = Section::new(&ui, "");
    for field in ScrollingGestureSettings::fields() {
        let row = f.schema_field(
            field,
            |s| &s.settings.layout.scrolling.gestures,
            |s| &mut s.settings.layout.scrolling.gestures,
        );
        if let Some(row) = row {
            if matches!(field.key, "vertical_tolerance" | "workspace_switch_threshold") {
                tuning = tuning.row(row);
            } else {
                section = section.row(row);
            }
        }
    }
    page =
        page.section(section.content(Disclosure::new(&ui, "Advanced scrolling settings", tuning)));

    let mut section = Section::new(&ui, "Drag & Drop");

    for field in DragDropSettings::fields() {
        let row = if field.key == "modifier" {
            let row = f.text(
                field.title,
                |s| s.settings.drag_drop.modifier.to_string(),
                |s, value| {
                    s.settings.drag_drop.modifier =
                        value.parse().map_err(|error: anyhow::Error| error.to_string())?;

                    Ok(())
                },
            );

            Some(f.schema_metadata(row, field, |s| &s.settings.drag_drop))
        } else {
            f.schema_field(field, |s| &s.settings.drag_drop, |s| &mut s.settings.drag_drop)
        };

        if let Some(row) = row {
            section = section.row(row);
        }
    }

    page = page.section(section);
    page = page.section(mouse_buttons_section(&ui, &mut f, model));

    let section = Section::new(&ui, "Pointer movement").row(f.popup(
        "Horizontal pointer warp",
        vec![
            ("Disabled", None),
            ("Top to bottom", Some(HorizontalMouseWarp::TopToBottom)),
            ("Bottom to top", Some(HorizontalMouseWarp::BottomToTop)),
        ],
        |s| s.settings.horizontal_mouse_warp,
        |s, v| s.settings.horizontal_mouse_warp = v,
    ));
    page = page.section(section);
    page = page.section(Disclosure::new(
        &ui,
        "Advanced focus settings",
        focus_suspend(&mut f),
    ));
    f.finish(page)
}

fn advanced(ui: Ui, model: &Rc<Model>) -> Page {
    let mut f = FormBuilder::new(ui, model);
    let path = model.env.config_path.to_string_lossy().into_owned();
    let (open, reveal) = (path.clone(), path.clone());
    let message = Rc::new(ValidationMessage::new(&ui));
    let error = Rc::downgrade(&message);
    let env = Rc::downgrade(&model.env);
    let actions = HStack::new(&ui)
        .push(Button::new(&ui, "Open…").on_click(move || {
            Application::open(&open);
        }))
        .push(Button::new(&ui, "Reveal in Finder").on_click(move || Application::reveal(&reveal)))
        .push(Button::new(&ui, "Reload").on_click(move || {
            if let Some(env) = env.upgrade() {
                let error = error.clone();
                env.send(Action::Reload, Box::new(move |result| report(&error, &result)));
            }
        }));
    let location = Label::new(&ui, &path).wrapping().max_lines(1).selectable();
    location.tooltip(&path);
    let file = f
        .fields(
            Section::new(&ui, "Configuration file").content(location),
            &["hot_reload"],
            |s| &s.settings,
            |s| &mut s.settings,
        )
        .content(actions)
        .footer(message);
    let startup = super::editors::strings(
        &mut f,
        "Startup commands",
        |s| s.settings.run_on_start.clone(),
        |s, values| s.settings.run_on_start = values,
    );
    let switching = Section::new(&ui, "Workspace switching").row(f.field(
        "auto_switch_workspace_on_activation",
        |s| &s.settings,
        |s| &mut s.settings,
    ));
    let blacklist = super::editors::strings(
        &mut f,
        "Autofocus blacklist",
        |s| s.settings.auto_focus_blacklist.clone(),
        |s, values| s.settings.auto_focus_blacklist = values,
    );
    f.finish(
        SettingsPage::new(&ui, "")
            .section(file)
            .section(startup)
            .section(switching)
            .section(blacklist),
    )
}

pub(super) fn optional_number(value: &str) -> Result<Option<f64>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(Some)
        .ok_or_else(|| "Enter a number, or leave blank to use Default".into())
}

fn focus_suspend(f: &mut FormBuilder) -> Section {
    use super::commands::{from_rift_modifiers, recorded_key, to_rift_modifiers};
    use crate::sys::hotkey::{Hotkey, HotkeySpec};
    let ui = f.ui;
    let message = Rc::new(ValidationMessage::new(&ui));
    let submit = {
        let model = f.model.clone();
        let error = Rc::downgrade(&message);
        move |value: Option<HotkeySpec>| {
            Model::submit(
                &model,
                Box::new(move |s| {
                    s.settings.focus_follows_mouse_disable_hotkey = value;
                    Ok(())
                }),
                error.clone(),
            )
        }
    };
    let record = submit.clone();
    let recorder = Rc::new(KeyRecorder::new(&ui).on_change(move |value| {
        record(
            value
                .as_ref()
                .and_then(recorded_key)
                .and_then(|v| v.parse::<Hotkey>().ok())
                .map(HotkeySpec::Hotkey),
        );
    }));
    let record = submit.clone();
    let modifier_recorder = Rc::new(ModifierRecorder::new(&ui).on_change(move |flags| {
        record((!flags.is_empty()).then(|| HotkeySpec::ModifiersOnly {
            modifiers: to_rift_modifiers(flags),
        }));
    }));
    f.sync_when(
        &recorder,
        |s| {
            (
                match &s.settings.focus_follows_mouse_disable_hotkey {
                    Some(HotkeySpec::Hotkey(key)) => Some(key.clone()),
                    _ => None,
                },
                s.settings.focus_follows_mouse,
            )
        },
        |recorder, (key, enabled)| {
            recorder.set_value(None);
            if let Some(key) = key {
                recorder.set_title(&key.to_string());
            }
            recorder.set_enabled(*enabled);
        },
    );
    f.sync_when(
        &modifier_recorder,
        |s| {
            (
                match &s.settings.focus_follows_mouse_disable_hotkey {
                    Some(HotkeySpec::ModifiersOnly { modifiers }) => {
                        from_rift_modifiers(*modifiers)
                    }
                    _ => Modifiers::empty(),
                },
                s.settings.focus_follows_mouse,
            )
        },
        |recorder, (modifiers, enabled)| {
            recorder.set_value(*modifiers);
            recorder.set_enabled(*enabled);
        },
    );
    let clear = Button::new(&ui, "Clear").on_click(move || submit(None));
    Section::new(&ui, "Suspend pointer focus while held")
        .description("Record either a shortcut or modifiers. Recording one replaces the other.")
        .row(SettingsRow::new(&ui, "Shortcut", recorder))
        .row(SettingsRow::new(&ui, "Modifiers only", modifier_recorder))
        .content(clear)
        .footer(message)
}

fn title_bar_double_click_section(ui: &Ui, f: &mut FormBuilder, model: &Rc<Model>) -> Section {
    use crate::sys::macos_defaults;

    let mut row = f
        .switch(
            "Double-click a title bar for full size",
            |s| s.settings.maximize_on_title_bar_double_click,
            |s, v| s.settings.maximize_on_title_bar_double_click = v,
        )
        .description("Fills the screen within your gaps. Double-click again to go back.");
    if let Some(field) = crate::common::config::Settings::fields()
        .iter()
        .find(|field| field.key == "maximize_on_title_bar_double_click")
    {
        row = f.schema_metadata(row, field, |s| &s.settings);
    }

    let note_text = Caption::new(
        ui,
        "macOS also does something when you double-click a title bar. \
         Set it to Do Nothing so they don’t compete.",
    );
    let open_desktop = Button::new(ui, "Open Desktop & Dock…").on_click(|| {
        Application::open(macos_defaults::DESKTOP_SETTINGS_URL);
    });
    let note = Rc::new(HStack::new(ui).spacing(8.0).push(note_text).push(open_desktop));
    let refresh_note: Rc<dyn Fn(&HStack, &ConfigSource)> = Rc::new(|note, source| {
        let show = source.settings.maximize_on_title_bar_double_click
            && macos_defaults::title_bar_double_click_conflicts();
        note.set_hidden(!show);
    });
    {
        let refresh = refresh_note.clone();
        f.sync(&note, move |note, source| refresh(note, source));
    }
    {
        let weak_model = Rc::downgrade(model);
        let refresh = refresh_note;
        f.on_live_refresh(&note, move |note| {
            if let Some(model) = weak_model.upgrade() {
                refresh(note, &model.source.borrow());
            }
        });
    }

    Section::new(ui, "Title bar").row(row).content(note)
}

fn add_overview_swipe_rows(
    ui: &Ui,
    f: &mut FormBuilder,
    model: &Rc<Model>,
    section: Section,
) -> Section {
    use crate::sys::macos_defaults;

    let mut row = f.switch(
        "Swipe up to open the overview",
        |s| s.settings.gestures.overview_swipe,
        |s, v| s.settings.gestures.overview_swipe = v,
    );
    if let Some(field) =
        GestureSettings::fields().iter().find(|field| field.key == "overview_swipe")
    {
        row = f.schema_metadata(row, field, |s| &s.settings.gestures);
    }
    f.enabled(&row, |s| s.settings.ui.mission_control.enabled);
    let off_hint = Rc::new(Caption::new(
        ui,
        "Turn on the overview first, in Settings › Overview.",
    ));
    f.sync_when(
        &off_hint,
        |s| s.settings.ui.mission_control.enabled,
        |hint, enabled| hint.set_hidden(*enabled),
    );

    let note_text = Caption::new(
        ui,
        "macOS also opens Mission Control on this swipe. Turn that off so only one of them opens.",
    );
    let open_trackpad = Button::new(ui, "Open Trackpad…").on_click(|| {
        Application::open(macos_defaults::TRACKPAD_SETTINGS_URL);
    });
    let note = Rc::new(HStack::new(ui).spacing(8.0).push(note_text).push(open_trackpad));
    let refresh_note: Rc<dyn Fn(&HStack, &ConfigSource)> = Rc::new(|note, source| {
        let show = source.settings.ui.mission_control.enabled
            && source.settings.gestures.overview_swipe
            && macos_defaults::trackpad_vertical_swipe_conflicts(source.settings.gestures.fingers);
        note.set_hidden(!show);
    });
    {
        let refresh = refresh_note.clone();
        f.sync(&note, move |note, source| refresh(note, source));
    }
    {
        let weak_model = Rc::downgrade(model);
        let refresh = refresh_note;
        f.on_live_refresh(&note, move |note| {
            if let Some(model) = weak_model.upgrade() {
                refresh(note, &model.source.borrow());
            }
        });
    }

    section.row(row).content(off_hint).content(note)
}

fn set_mouse_button_slot(
    source: &mut ConfigSource,
    button: &str,
    slot: fn(&mut MouseButtonBinding) -> &mut Option<crate::actor::wm_controller::WmCommand>,
    value: Option<crate::actor::wm_controller::WmCommand>,
) {
    let entry = source.mouse_buttons.entry(button.to_string()).or_default();
    *slot(entry) = value;
    if entry.is_empty() {
        source.mouse_buttons.remove(button);
    }
}

fn mouse_buttons_section(ui: &Ui, f: &mut FormBuilder, model: &Rc<Model>) -> Section {
    let mut section = Section::new(ui, "Mouse buttons");
    section = section.content(SubsectionTitle::new(ui, "Middle button")).row(
        super::commands::mouse_button_slot(
            f,
            model,
            "Click",
            |s| s.mouse_buttons.get("middle").and_then(|b| b.click.clone()),
            |s, v| set_mouse_button_slot(s, "middle", |b| &mut b.click, v),
        ),
    );

    for (title, key) in [("Button 4", "button4"), ("Button 5", "button5")] {
        section = section
            .content(SubsectionTitle::new(ui, title))
            .row(super::commands::mouse_button_slot(
                f,
                model,
                "Click",
                move |s| s.mouse_buttons.get(key).and_then(|b| b.click.clone()),
                move |s, v| set_mouse_button_slot(s, key, |b| &mut b.click, v),
            ))
            .row(super::commands::mouse_button_slot(
                f,
                model,
                "Hold, move left",
                move |s| s.mouse_buttons.get(key).and_then(|b| b.drag_left.clone()),
                move |s, v| set_mouse_button_slot(s, key, |b| &mut b.drag_left, v),
            ))
            .row(super::commands::mouse_button_slot(
                f,
                model,
                "Hold, move right",
                move |s| s.mouse_buttons.get(key).and_then(|b| b.drag_right.clone()),
                move |s, v| set_mouse_button_slot(s, key, |b| &mut b.drag_right, v),
            ));
    }

    section.footer(Caption::new(
        ui,
        "A button with an action stops doing its usual job in every app. \
         Browsers use the middle button to open and close tabs. \
         Buttons 6 and up can be set in the config file.",
    ))
}
