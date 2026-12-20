//! The menu the right button opens on a preview: why that window floats or tiles, and the
//! choices about it. It is drawn in the scene, whose input never reaches AppKit.
use objc2::rc::Retained;
use objc2_app_kit::NSColor;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_quartz_core::CALayer;

use super::{color, contains, layer, pill, rect, text, window_name};
use crate::actor::app::WindowId;
use crate::common::PRODUCT_NAME;
use crate::common::config::AppWorkspaceRule;
use crate::model::app_rule_offer::{NoOffer, RuleFacts, RuleScope};
use crate::model::server::{PlacementReason, RuntimeWindowData};
use crate::sys::app::AutomaticFloat;
use crate::sys::window_server::window_tags;

const WIDTH: f64 = 400.;
const PADDING: f64 = 6.;
const INSET: f64 = 12.;
const TITLE: f64 = 13.;
const DETAIL: f64 = 11.;

/// What the user chose, for the reactor or the config to carry out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WindowChoice {
    /// Float or tile this one window from now on.
    Once {
        window: WindowId,
        floating: bool,
        frame: CGRect,
    },
    /// Save an app rule.
    Always(Box<RuleChoice>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RuleChoice {
    pub(crate) window: WindowId,
    pub(crate) facts: RuleFacts,
    pub(crate) scope: RuleScope,
    pub(crate) floating: bool,
    /// The scope the user was shown. A rule that would cover anything else is not saved.
    pub(crate) covers: String,
    /// Whether the window floats (true) or tiles by hand, which a rule does not change.
    pub(crate) by_hand: Option<bool>,
}

pub(super) struct Row {
    label: String,
    detail: String,
    /// None for a row that only explains why it offers nothing.
    choice: Option<WindowChoice>,
    frame: CGRect,
}

pub(super) struct WindowMenu {
    pub(super) window: WindowId,
    /// The display it is open on.
    pub(super) display: u32,
    pub(super) at: CGPoint,
    rows: Vec<Row>,
    pub(super) highlighted: Option<usize>,
    pub(super) root: Retained<CALayer>,
    highlight: Retained<CALayer>,
}

/// In words, why the window is where it is.
pub(super) fn explain(window: &RuntimeWindowData, rules: &[AppWorkspaceRule]) -> String {
    let floats = window.is_floating;
    match window.reason {
        PlacementReason::External => "Another app places this window.".into(),
        PlacementReason::Unmanaged => "Left alone, as it stays on top or on every Space.".into(),
        PlacementReason::Workspace => "Floats because its workspace floats every window.".into(),
        PlacementReason::ByHand if floats => "Floats because you floated it.".into(),
        PlacementReason::ByHand => "Tiles because you tiled it.".into(),
        PlacementReason::Rule => {
            let verb = if floats { "Floats" } else { "Tiles" };
            // The title may have changed since the rule decided.
            match facts(window, rules).and_then(|facts| facts.decided_by(rules, floats)) {
                Some(covers) => format!("{verb} because of a saved rule. {covers}."),
                None => format!("{verb} because of a saved rule."),
            }
        }
        PlacementReason::Evidence(evidence) => match evidence {
            AutomaticFloat::FixedSize => "Floats because its size cannot be changed.",
            AutomaticFloat::Settings => "Floats because it is a settings window.",
            AutomaticFloat::Progress => "Floats because it shows progress.",
            AutomaticFloat::Installer => "Floats because it shows an app installer.",
            AutomaticFloat::CheckingInstaller => "Floats while it is checked for an app installer.",
        }
        .into(),
        PlacementReason::Other if floats => "Floats as it did before.".into(),
        PlacementReason::Other => "Tiles like other windows.".into(),
    }
}

/// What rules can tell about the window. None for an app without an identifier to go by.
fn facts(window: &RuntimeWindowData, rules: &[AppWorkspaceRule]) -> Option<RuleFacts> {
    let info = &window.info;
    let app_id = info.bundle_id.clone().filter(|id| !id.is_empty())?;
    Some(RuleFacts {
        app_name: window.app_name.clone().unwrap_or_else(|| app_id.clone()),
        app_id,
        title: info.title.clone(),
        ax_role: info.ax_role.clone(),
        ax_subrole: info.ax_subrole.clone(),
        window_tags: info
            .sys_id
            .filter(|_| rules.iter().any(|rule| rule.window_tags.is_some()))
            .and_then(window_tags),
        opened_size: window.opened_size,
        has_fixed_size: info.automatic_float == Some(AutomaticFloat::FixedSize),
    })
}

/// The rows for a window drawn at `desktop` when its workspace is shown.
fn rows(window: &RuntimeWindowData, desktop: CGRect, rules: &[AppWorkspaceRule]) -> Vec<Row> {
    let row = |label: &str, detail: &str, choice| Row {
        label: label.into(),
        detail: detail.into(),
        choice,
        frame: CGRect::ZERO,
    };
    let managed = window.reason.is_placed();
    let floating = !window.is_floating;
    let once = WindowChoice::Once {
        window: window.id,
        floating,
        frame: desktop,
    };
    let unplaced = format!("{PRODUCT_NAME} does not place it");
    let mut rows = vec![row(
        if floating {
            "Float this window"
        } else {
            "Tile this window"
        },
        match window.reason {
            _ if !managed => &unplaced,
            PlacementReason::Workspace => "Not while its workspace floats every window",
            _ => "Only this window, until it closes",
        },
        Some(once).filter(|_| managed && window.reason != PlacementReason::Workspace),
    )];
    let facts = facts(window, rules);
    for (label, scope, floating) in [
        ("Always float windows like this", RuleScope::Similar, true),
        ("Always tile windows like this", RuleScope::Similar, false),
        ("Always float this application", RuleScope::Application, true),
    ] {
        let offer = facts.as_ref().map(|facts| facts.offer(rules, scope, floating));
        rows.push(match (offer, &facts) {
            _ if !managed => row(label, &unplaced, None),
            (Some(Ok(offer)), Some(facts)) => {
                let saved = if offer.rules == rules { "✓ " } else { "" };
                let choice = RuleChoice {
                    window: window.id,
                    facts: facts.clone(),
                    scope,
                    floating,
                    covers: offer.covers.clone(),
                    by_hand: (window.reason == PlacementReason::ByHand)
                        .then_some(window.is_floating),
                };
                row(
                    &format!("{saved}{label}"),
                    &offer.covers,
                    Some(WindowChoice::Always(Box::new(choice))),
                )
            }
            (Some(Err(NoOffer::OverridesAnother)), Some(facts)) => row(
                label,
                &format!(
                    "Such a rule would also take windows from another {} rule. Change the \
                     rules in Settings",
                    facts.app_name
                ),
                None,
            ),
            (Some(Err(NoOffer::NothingSetsApart)), Some(facts)) => row(
                label,
                &format!(
                    "A rule tells windows apart by a settings title, a fixed size or a window \
                     kind, and this {} window has none of these",
                    facts.app_name
                ),
                None,
            ),
            _ => row(label, "This app has no identifier for a rule", None),
        });
    }
    rows
}

/// The height of text of `size`, over as many lines as it takes. Six lines show a long saved
/// condition in full, which three cut short.
fn text_height(value: &str, size: f64) -> f64 {
    let lines = (value.chars().count() as f64 * size * 0.56 / (WIDTH - 2. * INSET)).ceil();
    lines.clamp(1., 6.) * (size * 1.3).ceil()
}

impl WindowMenu {
    /// Open at `at` on a display of `bounds`, both in its own coordinates, below `top`.
    pub(super) fn new(
        window: &RuntimeWindowData,
        desktop: CGRect,
        rules: &[AppWorkspaceRule],
        display: u32,
        at: CGPoint,
        (bounds, top, scale): (CGSize, f64, f64),
    ) -> Self {
        let reason = explain(window, rules);
        let mut rows = rows(window, desktop, rules);
        let reason_height = text_height(&reason, DETAIL);
        let header = 10. + 18. + reason_height + 8.;
        let mut y = header + PADDING;
        for row in &mut rows {
            let height = 6. + 17. + text_height(&row.detail, DETAIL) + 6.;
            row.frame = rect(PADDING, y, WIDTH - 2. * PADDING, height);
            y += height;
        }
        let height = y + PADDING;
        let place = |at: f64, size: f64, from: f64, to: f64| at.min(to - size).max(from);
        let frame = rect(
            place(at.x, WIDTH, 8., bounds.width - 8.),
            place(at.y, height, top + 8., bounds.height - 8.),
            WIDTH,
            height,
        );
        let root = pill(frame, scale, 12.);
        root.setZPosition(5.);
        let shade = layer(root.bounds(), scale);
        shade.setBackgroundColor(Some(&color(0.10, 0.105, 0.115, 0.6)));
        root.addSublayer(&shade);
        let highlight = layer(CGRect::ZERO, scale);
        highlight.setCornerRadius(7.);
        highlight.setBackgroundColor(Some(&NSColor::controlAccentColor().CGColor()));
        highlight.setHidden(true);
        root.addSublayer(&highlight);
        let write = |value: &str, y: f64, height: f64, size: f64, alpha: f64| {
            let line = text(
                &root,
                value,
                rect(INSET, y, WIDTH - 2. * INSET, height),
                scale,
                size,
            );
            line.setForegroundColor(Some(&color(1., 1., 1., alpha)));
            line.setWrapped(height > size * 2.);
        };
        write(window_name(window), 9., 19., TITLE + 1., 1.);
        write(&reason, 28., reason_height, DETAIL, 0.75);
        let line = layer(rect(INSET, header, WIDTH - 2. * INSET, 0.5), scale);
        line.setBackgroundColor(Some(&color(1., 1., 1., 0.2)));
        root.addSublayer(&line);
        for row in &rows {
            let y = row.frame.origin.y + 6.;
            let strength = if row.choice.is_some() { 1. } else { 0.45 };
            write(&row.label, y, 17., TITLE, 0.95 * strength);
            write(
                &row.detail,
                y + 17.,
                row.frame.size.height - 29.,
                DETAIL,
                0.7 * strength,
            );
        }
        Self {
            window: window.id,
            display,
            at,
            rows,
            highlighted: None,
            root,
            highlight,
        }
    }

    pub(super) fn contains(&self, local: CGPoint) -> bool { contains(self.root.frame(), local) }

    pub(super) fn row_at(&self, local: CGPoint) -> Option<usize> {
        let origin = self.root.frame().origin;
        let inner = CGPoint::new(local.x - origin.x, local.y - origin.y);
        self.rows.iter().position(|row| contains(row.frame, inner))
    }

    /// Mark the row a click or Return would choose. A row without a choice is never marked.
    pub(super) fn highlight(&mut self, row: Option<usize>) {
        self.highlighted =
            row.filter(|&row| self.rows.get(row).is_some_and(|row| row.choice.is_some()));
        if let Some(row) = self.highlighted {
            self.highlight.setFrame(self.rows[row].frame);
        }
        self.highlight.setHidden(self.highlighted.is_none());
    }

    /// Go `steps` choices down, around the end.
    pub(super) fn step(&mut self, steps: i64) {
        let choices: Vec<_> =
            (0..self.rows.len()).filter(|&row| self.rows[row].choice.is_some()).collect();
        if choices.is_empty() {
            return;
        }
        let current = choices.iter().position(|&row| Some(row) == self.highlighted);
        let from = current.map_or(if steps > 0 { -1 } else { 0 }, |row| row as i64);
        let next = (from + steps).rem_euclid(choices.len() as i64) as usize;
        self.highlight(Some(choices[next]));
    }

    pub(super) fn choice(&self) -> Option<WindowChoice> {
        self.rows[self.highlighted?].choice.clone()
    }
}

/// A line of text at the bottom of a display of `bounds`.
pub(super) fn notice(message: &str, bounds: CGSize, scale: f64) -> Retained<CALayer> {
    let height = text_height(message, TITLE) + 16.;
    let width = WIDTH.min(message.chars().count() as f64 * TITLE * 0.6 + 2. * INSET);
    let frame = rect(
        (bounds.width - width) / 2.,
        bounds.height - 24. - height,
        width,
        height,
    );
    let root = pill(frame, scale, 12.);
    root.setZPosition(5.);
    let line = text(
        &root,
        message,
        rect(INSET, 8., width - 2. * INSET, height - 16.),
        scale,
        TITLE,
    );
    line.setWrapped(height - 16. > TITLE * 2.);
    root
}

#[cfg(test)]
impl WindowMenu {
    pub(super) fn labels(&self) -> Vec<(&str, &str, bool)> {
        self.rows
            .iter()
            .map(|row| (row.label.as_str(), row.detail.as_str(), row.choice.is_some()))
            .collect()
    }

    pub(super) fn middle_of(&self, row: usize) -> CGPoint {
        let (origin, frame) = (self.root.frame().origin, self.rows[row].frame);
        CGPoint::new(origin.x + frame.mid().x, origin.y + frame.mid().y)
    }
}
