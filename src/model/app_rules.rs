// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag; the overview asks which rule wins a window and how specific a rule is.
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use regex::{Regex, RegexBuilder};
use tracing::warn;

use crate::actor::app::WindowId;
use crate::common::collections::HashMap;
use crate::common::config::{
    AppRulePosition, AppRuleSize, AppWorkspaceRule, DimensionComparison, WorkspaceSelector,
};
use crate::model::VirtualWorkspaceId;
use crate::sys::screen::SpaceId;

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowRuleContext<'a> {
    pub app_bundle_id: Option<&'a str>,
    pub app_name: Option<&'a str>,
    pub window_title: Option<&'a str>,
    pub ax_role: Option<&'a str>,
    pub ax_subrole: Option<&'a str>,
    pub window_tags: Option<u64>,
    pub initial_size: Option<CGSize>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AppRuleDecision {
    pub manage: Option<bool>,
    pub workspace: Option<WorkspaceSelector>,
    /// What the rule says about floating; None leaves it to the window's own evidence.
    pub floating: Option<bool>,
    pub position: Option<AppRulePosition>,
    pub size: Option<AppRuleSize>,
    pub focus: bool,
}

/// Complete result of applying a managed app rule to workspace policy.
///
/// The layout engine consumes this as one unit so rule effects do not get
/// independently re-derived at each integration point.
#[derive(Debug, Clone, Copy)]
pub struct AppRuleEffects {
    /// Source captured by the membership mutation, used only to update layout projections.
    pub source_workspace: Option<VirtualWorkspaceId>,
    pub workspace_id: VirtualWorkspaceId,
    pub(crate) names_workspace: bool,
    /// The rule floats the window or, without a rule's word, its own evidence does.
    pub floating: bool,
    pub position: Option<AppRulePosition>,
    pub size: Option<AppRuleSize>,
    pub focus: bool,
    pub was_rule_floating: bool,
    /// Whether the user floated (true) or tiled this one window, which outranks `floating`.
    pub(crate) by_hand: Option<bool>,
    /// The size the window opened with, when it floats on its own evidence.
    pub(crate) natural_size: Option<CGSize>,
    /// The window took its saved placement and floating state from a layout file.
    pub(crate) restored: bool,
}

impl AppRuleEffects {
    pub(crate) fn should_float(self, was_floating: bool) -> bool {
        match self.by_hand {
            Some(true) => true,
            // Only its workspace can still float it, which is no business of rules.
            Some(false) => was_floating,
            None => self.floating || (!self.was_rule_floating && was_floating),
        }
    }

    /// The window floats for a rule or its own evidence, whatever else floats it.
    pub(crate) fn floats_itself(self) -> bool { self.floating && self.by_hand != Some(false) }

    pub(crate) fn floating_placement(
        self,
        window: WindowId,
        space: SpaceId,
    ) -> Option<AppRulePlacement> {
        (self.floats_itself() && (self.position.is_some() || self.size.is_some())).then_some(
            AppRulePlacement {
                window,
                space,
                position: self.position,
                size: self.size,
            },
        )
    }

    pub(crate) fn tiled_resize(
        self,
        window: WindowId,
        space: SpaceId,
        was_floating: bool,
    ) -> Option<AppRuleResize> {
        // A floating rule's size is not meant for the tile the user made of the window.
        (!self.should_float(was_floating) && !self.floating).then_some(AppRuleResize {
            window,
            space,
            workspace_id: self.workspace_id,
            size: self.size?,
        })
    }
}

/// Workspace-policy result for one evaluated window.
#[derive(Debug, Clone, Copy)]
pub enum AppRuleResult {
    Managed(AppRuleEffects),
    Rejected(AppRuleRejection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRuleRejection {
    ExplicitRule,
    Heuristic,
}

/// Frame and workspace requests from observing a single window.
#[derive(Debug, Default)]
pub(crate) struct AppRuleOutcome {
    pub(crate) frame: Option<AppRuleFrame>,
    pub(crate) workspace_focus: Option<AppRuleWorkspaceFocus>,
}

#[derive(Debug)]
pub(crate) enum AppRuleFrame {
    Place(AppRulePlacement),
    Resize(AppRuleResize),
}

/// One-shot frame request derived from a floating app rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AppRulePlacement {
    pub(crate) window: WindowId,
    pub(crate) space: SpaceId,
    pub(crate) position: Option<AppRulePosition>,
    pub(crate) size: Option<AppRuleSize>,
}

impl AppRulePlacement {
    pub(crate) fn resolve_frame(self, current: CGRect, screen: CGRect) -> CGRect {
        let mut frame = current;
        if let Some(size) = self.size {
            if let Some(width) = size.w {
                frame.size.width = width;
            }
            if let Some(height) = size.h {
                frame.size.height = height;
            }
        }
        if let Some(position) = self.position {
            let travel_x = (screen.size.width - frame.size.width).max(0.0);
            let travel_y = (screen.size.height - frame.size.height).max(0.0);
            frame.origin = CGPoint::new(
                screen.origin.x + travel_x * position.x,
                screen.origin.y + travel_y * position.y,
            );
        }
        frame
    }
}

/// One-time tiled resize applied after the window has entered its layout tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AppRuleResize {
    pub(crate) window: WindowId,
    pub(crate) space: SpaceId,
    pub(crate) workspace_id: VirtualWorkspaceId,
    pub(crate) size: AppRuleSize,
}

/// Reactor-owned part of a focus rule: switching workspaces requires saving
/// the currently visible floating frames before the engine activates the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppRuleWorkspaceFocus {
    pub(crate) window: WindowId,
    pub(crate) space: SpaceId,
    pub(crate) workspace: VirtualWorkspaceId,
}

#[derive(Debug, Clone)]
struct CompiledRule {
    action: AppRuleDecision,
    app_id: Option<String>,
    app_name: Option<String>,
    title_regex: Option<Regex>,
    title_substring: Option<String>,
    ax_role: Option<String>,
    ax_subrole: Option<String>,
    window_tags: Option<u64>,
    dimensions: Option<[Option<DimensionComparison>; 2]>,
    specificity: usize,
    index: usize,
}

/// Compiles and evaluates app policy without depending on workspaces, windows,
/// the reactor, or the layout engine.
#[derive(Debug, Clone, Default)]
pub struct AppRuleEngine {
    rules_by_app_id: HashMap<String, Vec<CompiledRule>>,
    wildcard_rules: Vec<CompiledRule>,
    has_size_rules: bool,
}

impl AppRuleEngine {
    pub fn new(rules: &[AppWorkspaceRule]) -> Self {
        let mut engine = Self::default();
        for (index, rule) in rules.iter().cloned().enumerate() {
            let Some(rule) = CompiledRule::new(index, rule) else {
                continue;
            };
            engine.has_size_rules |= rule.dimensions.is_some();
            if let Some(app_id) = rule.app_id.clone() {
                engine.rules_by_app_id.entry(app_id).or_default().push(rule);
            } else {
                engine.wildcard_rules.push(rule);
            }
        }
        engine
    }

    pub(crate) fn has_size_rules(&self) -> bool { self.has_size_rules }

    /// Prefilter valid native dimensions before AX discovery.
    pub(crate) fn may_match_size(&self, size: CGSize, app_id: Option<&str>) -> bool {
        let matches = |rule: &CompiledRule| {
            rule.dimensions.is_some_and(|dims| CompiledRule::matches_size(dims, size))
        };
        self.wildcard_rules.iter().any(matches)
            || self.rules_by_app_id.iter().any(|(id, rules)| {
                app_id.is_none_or(|app_id| id.eq_ignore_ascii_case(app_id))
                    && rules.iter().any(matches)
            })
    }

    pub fn evaluate(&self, context: WindowRuleContext<'_>) -> Option<AppRuleDecision> {
        self.evaluate_observation(context, false, || None)
    }

    pub fn evaluate_for_title_change(
        &self,
        context: WindowRuleContext<'_>,
    ) -> Option<AppRuleDecision> {
        self.evaluate_observation(context, true, || None)
    }

    pub(crate) fn evaluate_observation(
        &self,
        context: WindowRuleContext<'_>,
        title_change: bool,
        read_tags: impl FnOnce() -> Option<u64>,
    ) -> Option<AppRuleDecision> {
        let read_tags = std::cell::LazyCell::new(|| context.window_tags.or_else(read_tags));
        self.matching_rule(context, || *read_tags).map(|rule| {
            let mut decision = rule.action.clone();
            // A title-independent fallback must not reassert initial placement.
            if title_change && !rule.matches_title() {
                decision.workspace = None;
                decision.focus = false;
            }
            decision
        })
    }

    /// The index and specificity of the rule that decides about a window.
    pub(crate) fn winner(&self, context: WindowRuleContext<'_>) -> Option<(usize, usize)> {
        let rule = self.matching_rule(context, || context.window_tags)?;
        Some((rule.index, rule.specificity))
    }

    fn matching_rule(
        &self,
        mut context: WindowRuleContext<'_>,
        tags: impl Fn() -> Option<u64>,
    ) -> Option<&CompiledRule> {
        let app_id = context.app_bundle_id.map(str::to_ascii_lowercase);
        let app_name = context.app_name.map(str::to_lowercase);
        let title = context.window_title.map(str::to_lowercase);
        if self.has_size_rules
            && let Some(size) = &mut context.initial_size
        {
            // NaN fails every supported comparison. Validate once per observation.
            for value in [&mut size.width, &mut size.height] {
                if !value.is_finite() || *value <= 0.0 {
                    *value = f64::NAN;
                }
            }
        }
        self.wildcard_rules
            .iter()
            .chain(
                app_id
                    .as_ref()
                    .and_then(|id| self.rules_by_app_id.get(id))
                    .into_iter()
                    .flatten(),
            )
            .filter(|rule| {
                rule.matches(context, app_id.as_deref(), app_name.as_deref(), title.as_deref())
                    && rule
                        .window_tags
                        .is_none_or(|mask| tags().is_some_and(|tags| tags & mask == mask))
            })
            // More matcher fields win; configuration order is the deterministic tie-breaker.
            .max_by_key(|rule| (rule.specificity, std::cmp::Reverse(rule.index)))
    }
}

impl CompiledRule {
    fn matches_title(&self) -> bool { self.title_regex.is_some() || self.title_substring.is_some() }

    fn new(index: usize, rule: AppWorkspaceRule) -> Option<Self> {
        let specificity = specificity(&rule);
        let AppWorkspaceRule {
            app_id,
            workspace,
            floating,
            position,
            size,
            focus,
            manage,
            app_name,
            title_regex,
            title_substring,
            ax_role,
            ax_subrole,
            window_tags,
        } = rule;
        if window_tags == Some(0) {
            return None;
        }
        let app_id = nonempty(app_id).map(|value| value.to_ascii_lowercase());
        let app_name = nonempty(app_name).map(|value| value.to_lowercase());
        let title_substring = nonempty(title_substring).map(|value| value.to_lowercase());
        let ax_role = nonempty(ax_role);
        let ax_subrole = nonempty(ax_subrole);
        let title_regex = match nonempty(title_regex) {
            Some(pattern) => match RegexBuilder::new(&pattern).case_insensitive(true).build() {
                Ok(regex) => Some(regex),
                Err(error) => {
                    warn!(%error, %pattern, index, "Ignoring app rule with invalid title regex");
                    return None;
                }
            },
            None => None,
        };
        let size = size.unwrap_or_default();
        let dimensions = size.comparisons();
        if specificity == 0 {
            warn!(index, "Ignoring app rule without a matcher");
            return None;
        }
        Some(Self {
            action: AppRuleDecision {
                manage,
                workspace,
                floating,
                position,
                size: size.resize(),
                focus,
            },
            app_id,
            app_name,
            title_regex,
            title_substring,
            ax_role,
            ax_subrole,
            window_tags,
            dimensions: (dimensions != [None, None]).then_some(dimensions),
            specificity,
            index,
        })
    }

    fn matches(
        &self,
        context: WindowRuleContext<'_>,
        app_id: Option<&str>,
        app_name: Option<&str>,
        title: Option<&str>,
    ) -> bool {
        self.dimensions.is_none_or(|dims| {
            context.initial_size.is_some_and(|size| Self::matches_size(dims, size))
        }) && self.app_id.as_deref().is_none_or(|rule| app_id == Some(rule))
            && self.app_name.as_deref().is_none_or(|rule| {
                app_name.is_some_and(|actual| rule.contains(actual) || actual.contains(rule))
            })
            && self.title_regex.as_ref().is_none_or(|regex| {
                context.window_title.is_some_and(|actual| regex.is_match(actual))
            })
            && self
                .title_substring
                .as_deref()
                .is_none_or(|rule| title.is_some_and(|actual| actual.contains(rule)))
            && self.ax_role.as_deref().is_none_or(|rule| context.ax_role == Some(rule))
            && self.ax_subrole.as_deref().is_none_or(|rule| context.ax_subrole == Some(rule))
    }

    fn matches_size([width, height]: [Option<DimensionComparison>; 2], size: CGSize) -> bool {
        width.is_none_or(|rule| rule.matches(size.width))
            && height.is_none_or(|rule| rule.matches(size.height))
    }
}

fn nonempty(value: Option<String>) -> Option<String> { value.filter(|value| !value.is_empty()) }

/// How many conditions a rule has: the rule with most wins a window, the earlier one on a tie.
pub(crate) fn specificity(rule: &AppWorkspaceRule) -> usize {
    let text = |value: &Option<String>| value.as_deref().is_some_and(|value| !value.is_empty());
    let [w, h] = rule.size.unwrap_or_default().comparisons();
    [
        text(&rule.app_id),
        text(&rule.app_name),
        text(&rule.title_regex),
        text(&rule.title_substring),
        text(&rule.ax_role),
        text(&rule.ax_subrole),
        rule.window_tags.is_some(),
        w.is_some(),
        h.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(app_id: &str, workspace: usize) -> AppWorkspaceRule {
        AppWorkspaceRule {
            app_id: Some(app_id.into()),
            workspace: Some(WorkspaceSelector::Index(workspace)),
            ..Default::default()
        }
    }

    #[test]
    fn tag_mask_requires_all_bits_and_known_tags() {
        let engine = AppRuleEngine::new(&[AppWorkspaceRule {
            window_tags: Some(130),
            floating: Some(true),
            ..Default::default()
        }]);
        for (tags, matches) in [
            (Some(130), true),
            (Some(131), true),
            (Some(2), false),
            (Some(128), false),
            (Some(0), false),
            (None, false),
        ] {
            assert_eq!(
                engine
                    .evaluate(WindowRuleContext {
                        window_tags: tags,
                        ..Default::default()
                    })
                    .is_some(),
                matches
            );
        }
        let encoded = toml::to_string(&AppWorkspaceRule {
            window_tags: Some(130),
            ..Default::default()
        })
        .unwrap();
        assert!(encoded.contains("window_tags = 130"));
        assert_eq!(
            toml::from_str::<AppWorkspaceRule>(&encoded).unwrap().window_tags,
            Some(130)
        );
    }

    #[test]
    fn evaluates_without_workspace_or_layout_state() {
        let rule = AppWorkspaceRule {
            app_id: Some("com.example.Editor".into()),
            workspace: None,
            floating: Some(true),
            position: Some(AppRulePosition { x: 0.4, y: 0.7 }),
            size: Some(toml::from_str("w = 640\nh = 480").unwrap()),
            focus: true,
            manage: Some(true),
            title_regex: Some("project \\d+".into()),
            ..Default::default()
        };
        let engine = AppRuleEngine::new(&[rule]);
        assert_eq!(
            engine.evaluate(WindowRuleContext {
                app_bundle_id: Some("COM.EXAMPLE.EDITOR"),
                window_title: Some("Project 42"),
                ..Default::default()
            }),
            Some(AppRuleDecision {
                manage: Some(true),
                workspace: None,
                floating: Some(true),
                position: Some(AppRulePosition { x: 0.4, y: 0.7 }),
                size: Some(AppRuleSize { w: Some(640.0), h: Some(480.0) }),
                focus: true,
            })
        );
    }

    #[test]
    fn specificity_wins_then_earlier_configuration_order_breaks_ties() {
        let first = rule("com.example.Editor", 0);
        let mut equally_specific = rule("com.example.Editor", 1);
        equally_specific.title_substring = Some("project".into());
        let mut most_specific = rule("com.example.Editor", 2);
        most_specific.title_substring = Some("project".into());
        most_specific.ax_role = Some("AXWindow".into());
        let mut tied_later = most_specific.clone();
        tied_later.workspace = Some(WorkspaceSelector::Index(3));
        let engine = AppRuleEngine::new(&[first, equally_specific, most_specific, tied_later]);

        let decision = engine
            .evaluate(WindowRuleContext {
                app_bundle_id: Some("com.example.editor"),
                window_title: Some("Project notes"),
                ax_role: Some("AXWindow"),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(decision.workspace, Some(WorkspaceSelector::Index(2)));
    }

    #[test]
    fn invalid_or_empty_matchers_never_become_wildcards() {
        let mut invalid_regex = rule("com.example.Editor", 1);
        invalid_regex.title_regex = Some("[".into());
        let mut empty = rule("", 2);
        empty.app_id = Some(String::new());
        let engine = AppRuleEngine::new(&[invalid_regex, empty]);

        assert!(
            engine
                .evaluate(WindowRuleContext {
                    app_bundle_id: Some("com.example.Editor"),
                    window_title: Some("anything"),
                    ..Default::default()
                })
                .is_none()
        );
    }

    #[test]
    fn title_change_does_not_reassert_workspace_from_non_title_fallback() {
        let generic = rule("com.example.Editor", 1);
        let mut titled = rule("com.example.Editor", 2);
        titled.title_substring = Some("special".into());
        titled.size = Some(toml::from_str("w = 80").unwrap());
        let engine = AppRuleEngine::new(&[generic, titled]);

        let fallback = engine
            .evaluate_for_title_change(WindowRuleContext {
                app_bundle_id: Some("com.example.Editor"),
                window_title: Some("ordinary window"),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(fallback.workspace, None);

        let title_match = engine
            .evaluate_for_title_change(WindowRuleContext {
                app_bundle_id: Some("com.example.Editor"),
                window_title: Some("special window"),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(title_match.workspace, Some(WorkspaceSelector::Index(2)));
        assert_eq!(title_match.size, Some(AppRuleSize { w: Some(80.0), h: None }));
    }

    #[test]
    fn size_rules_match_boundaries_and_preserve_numeric_actions() {
        for (op, expected) in [
            ("<", [true, false, false]),
            ("<=", [true, true, false]),
            ("=", [false, true, false]),
            (">=", [false, true, true]),
            (">", [false, false, true]),
        ] {
            let rule = toml::from_str(&format!("size = {{ w = '{op}50', h = 500 }}")).unwrap();
            let engine = AppRuleEngine::new(&[rule]);
            let cases = [49., 50., 51.]
                .map(|width| Some(CGSize::new(width, 40.)))
                .into_iter()
                .zip(expected);
            for (initial_size, matches) in cases.chain([
                (None, false),
                (Some(CGSize::new(0., 40.)), false),
                (Some(CGSize::new(f64::INFINITY, 40.)), false),
            ]) {
                let decision = engine.evaluate(WindowRuleContext {
                    initial_size,
                    ..Default::default()
                });
                assert_eq!(
                    decision.map(|d| d.size),
                    matches.then_some(Some(AppRuleSize { w: None, h: Some(500.) }))
                );
            }
        }

        let engine = AppRuleEngine::new(&[
            toml::from_str("app_id = 'com.example.Editor'\nsize = { h = 500 }\nfloating = true")
                .unwrap(),
            toml::from_str("size = { w = '<50', h = '<50' }\nmanage = false").unwrap(),
            toml::from_str("size = { w = '<60', h = '<60' }\nworkspace = 2").unwrap(),
        ]);
        for (height, manage, workspace) in [
            (40.0, Some(false), None),
            (50.0, None, Some(WorkspaceSelector::Index(2))),
            (60.0, None, None),
        ] {
            let decision = engine
                .evaluate(WindowRuleContext {
                    app_bundle_id: Some("com.example.Editor"),
                    initial_size: Some(CGSize::new(40.0, height)),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!((decision.manage, decision.workspace), (manage, workspace));
        }
    }
}
