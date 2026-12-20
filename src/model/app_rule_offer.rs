//! The saved rules offered for one window: what each would cover, and the rules after saving it.

use objc2_core_foundation::CGSize;

use crate::common::config::{
    AppRuleDimensions, AppWorkspaceRule, DimensionComparison, DimensionOperator, RuleDimension,
};
use crate::model::app_rules::{AppRuleEngine, WindowRuleContext};
use crate::sys::axuielement::{AX_STANDARD_WINDOW_SUBROLE, AX_WINDOW_ROLE};

/// What rules can tell about one window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RuleFacts {
    pub(crate) app_id: String,
    pub(crate) app_name: String,
    pub(crate) title: String,
    pub(crate) ax_role: Option<String>,
    pub(crate) ax_subrole: Option<String>,
    pub(crate) window_tags: Option<u64>,
    /// The size the window opened with, which size conditions compare.
    pub(crate) opened_size: CGSize,
    pub(crate) has_fixed_size: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleScope {
    /// The windows of the app that share what sets this one apart.
    Similar,
    Application,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RuleOffer {
    /// The windows the rule covers, in words.
    pub(crate) covers: String,
    /// All rules, in order, with this one saved.
    pub(crate) rules: Vec<AppWorkspaceRule>,
    /// This rule then decides about the window it was offered for.
    pub(crate) decides: bool,
}

impl RuleFacts {
    fn context(&self) -> WindowRuleContext<'_> {
        WindowRuleContext {
            app_bundle_id: Some(&self.app_id),
            app_name: Some(&self.app_name),
            window_title: Some(&self.title),
            ax_role: self.ax_role.as_deref(),
            ax_subrole: self.ax_subrole.as_deref(),
            window_tags: self.window_tags,
            initial_size: Some(self.opened_size),
        }
    }

    fn winner(&self, rules: &[AppWorkspaceRule]) -> Option<(usize, usize)> {
        AppRuleEngine::new(rules).winner(self.context())
    }

    /// The windows covered by the rule that floats or tiles this one.
    pub(crate) fn decided_by(&self, rules: &[AppWorkspaceRule], floating: bool) -> Option<String> {
        let (index, _) = self.winner(rules)?;
        (rules[index].floating == Some(floating)).then(|| self.describe(&conditions(&rules[index])))
    }

    /// A rule that floats or tiles the windows of `scope`. None where no condition tells such
    /// windows from the rest of the app, for a rule must not cover more than it says.
    pub(crate) fn offer(
        &self,
        rules: &[AppWorkspaceRule],
        scope: RuleScope,
        floating: bool,
    ) -> Option<RuleOffer> {
        let winner = self.winner(rules);
        let (wanted, replaces) = match scope {
            RuleScope::Application => (self.app_only(), None),
            RuleScope::Similar => (self.similar(rules, winner)?, winner),
        };
        let mut rules = rules.to_vec();
        let same = rules.iter().position(|rule| conditions(rule) == wanted);
        let index = same.unwrap_or_else(|| {
            // Only one rule decides about a window, so a narrower one takes over what the
            // current one does besides floating.
            let actions = replaces.map(|(index, _)| rules[index].clone()).unwrap_or_default();
            rules.push(with_conditions(actions, &wanted));
            rules.len() - 1
        });
        rules[index].floating = Some(floating);
        if !floating {
            // A position is for floating windows only.
            rules[index].position = None;
        }
        let mut covers = self.describe(&wanted);
        let decides = self.winner(&rules).is_some_and(|(winner, _)| winner == index);
        if !decides {
            covers.push_str(" without a narrower rule, unlike this one");
        }
        Some(RuleOffer { covers, rules, decides })
    }

    fn app_only(&self) -> AppWorkspaceRule {
        AppWorkspaceRule {
            app_id: Some(self.app_id.to_ascii_lowercase()),
            ..Default::default()
        }
    }

    /// Conditions that match this window and never more than its app's windows like it.
    fn similar(
        &self,
        rules: &[AppWorkspaceRule],
        winner: Option<(usize, usize)>,
    ) -> Option<AppWorkspaceRule> {
        let mut own = self.app_only();
        if self.is_named_settings() {
            own.title_regex = Some(format!("^{}$", regex::escape(&self.title)));
        } else if self.has_fixed_size {
            let equal = |value| {
                DimensionComparison::new(DimensionOperator::Equal, value)
                    .ok()
                    .map(RuleDimension::Match)
            };
            own.size = Some(AppRuleDimensions {
                w: equal(self.opened_size.width),
                h: equal(self.opened_size.height),
            });
        } else if self.ax_subrole.as_deref().is_some_and(is_special_subrole) {
            own.ax_subrole = self.ax_subrole.clone();
        }
        let strength = self.winner(std::slice::from_ref(&own)).map(|(_, specificity)| specificity);
        if let Some((index, specificity)) = winner
            && (!sets_apart(&own) || strength.is_none_or(|strength| specificity >= strength))
        {
            // Add to the conditions of the rule that decides now, or it would go on deciding.
            let current = conditions(&rules[index]);
            own = AppWorkspaceRule {
                app_id: own.app_id,
                app_name: current.app_name,
                title_regex: current.title_regex.or(own.title_regex),
                title_substring: current.title_substring,
                ax_role: current.ax_role,
                ax_subrole: current.ax_subrole.or(own.ax_subrole),
                window_tags: current.window_tags,
                size: own.size.or(current.size),
                ..Default::default()
            };
        }
        sets_apart(&own).then_some(own)
    }

    fn is_named_settings(&self) -> bool {
        ["Settings", "Preferences"].iter().any(|name| {
            self.title.eq_ignore_ascii_case(name)
                || self.title.eq_ignore_ascii_case(&format!("{} {name}", self.app_name))
        })
    }

    fn describe(&self, rule: &AppWorkspaceRule) -> String {
        let app = match &rule.app_id {
            Some(id) if id.eq_ignore_ascii_case(&self.app_id) => &self.app_name,
            Some(id) => id,
            None => rule.app_name.as_ref().map_or("Any app", |name| name),
        };
        let kind = |value: &str| value.trim_start_matches("AX").to_owned();
        let mut parts = Vec::new();
        if let Some(pattern) = &rule.title_regex {
            parts.push(if *pattern == format!("^{}$", regex::escape(&self.title)) {
                format!("titled “{}”", self.title)
            } else {
                format!("with a title matching “{pattern}”")
            });
        }
        if let Some(text) = &rule.title_substring {
            parts.push(format!("with “{text}” in the title"));
        }
        if let Some(role) = rule.ax_role.as_deref().filter(|role| *role != AX_WINDOW_ROLE) {
            parts.push(format!("of type {}", kind(role)));
        }
        if let Some(subrole) = rule.ax_subrole.as_deref().filter(|kind| is_special_subrole(kind)) {
            parts.push(format!("of type {}", kind(subrole)));
        }
        if rule.window_tags.is_some() {
            parts.push("with certain system tags".into());
        }
        if let Some([width, height]) = rule.size.map(AppRuleDimensions::comparisons) {
            let text =
                |size: DimensionComparison| size.to_string().trim_start_matches('=').to_owned();
            parts.push(match (width, height) {
                (Some(width), Some(height)) => {
                    format!("that open at {} × {}", text(width), text(height))
                }
                (Some(width), None) => format!("that open {} wide", text(width)),
                (None, Some(height)) => format!("that open {} high", text(height)),
                (None, None) => String::new(),
            });
        }
        if parts.is_empty() {
            format!("{app}: all windows")
        } else {
            format!("{app}: windows {}", parts.join(" and "))
        }
    }
}

fn is_special_subrole(subrole: &str) -> bool { subrole != AX_STANDARD_WINDOW_SUBROLE }

/// The conditions tell some windows of an app from others.
fn sets_apart(rule: &AppWorkspaceRule) -> bool {
    rule.title_regex.is_some()
        || rule.title_substring.is_some()
        || rule.ax_role.as_deref().is_some_and(|role| role != AX_WINDOW_ROLE)
        || rule.ax_subrole.as_deref().is_some_and(is_special_subrole)
        || rule.window_tags.is_some()
        || rule.size.is_some()
}

/// The conditions of a rule without what it does, spelled one way.
fn conditions(rule: &AppWorkspaceRule) -> AppWorkspaceRule {
    let text = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    let [w, h] = rule
        .size
        .unwrap_or_default()
        .comparisons()
        .map(|size| size.map(RuleDimension::Match));
    AppWorkspaceRule {
        app_id: text(&rule.app_id).map(|id| id.to_ascii_lowercase()),
        app_name: text(&rule.app_name),
        title_regex: text(&rule.title_regex),
        title_substring: text(&rule.title_substring),
        ax_role: text(&rule.ax_role),
        ax_subrole: text(&rule.ax_subrole),
        window_tags: rule.window_tags,
        size: (w.is_some() || h.is_some()).then_some(AppRuleDimensions { w, h }),
        ..Default::default()
    }
}

/// `rule` with other conditions. A size it gives to windows stays where no condition needs the
/// place.
fn with_conditions(rule: AppWorkspaceRule, conditions: &AppWorkspaceRule) -> AppWorkspaceRule {
    let resize = rule.size.and_then(AppRuleDimensions::resize);
    let wanted = conditions.size.unwrap_or_default();
    let size = AppRuleDimensions {
        w: wanted.w.or(resize.and_then(|size| size.w).map(RuleDimension::Resize)),
        h: wanted.h.or(resize.and_then(|size| size.h).map(RuleDimension::Resize)),
    };
    AppWorkspaceRule {
        workspace: rule.workspace,
        floating: rule.floating,
        position: rule.position,
        focus: rule.focus,
        manage: rule.manage,
        size: (size != AppRuleDimensions::default()).then_some(size),
        ..conditions.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::{AppRulePosition, WorkspaceSelector};

    fn facts() -> RuleFacts {
        RuleFacts {
            app_id: "com.example.Editor".into(),
            app_name: "Editor".into(),
            title: "notes.txt".into(),
            ax_role: Some(AX_WINDOW_ROLE.into()),
            ax_subrole: Some(AX_STANDARD_WINDOW_SUBROLE.into()),
            window_tags: None,
            opened_size: CGSize::new(900., 700.),
            has_fixed_size: false,
        }
    }

    fn settings() -> RuleFacts {
        RuleFacts {
            title: "Settings".into(),
            opened_size: CGSize::new(500., 400.),
            ..facts()
        }
    }

    fn palette() -> RuleFacts {
        RuleFacts {
            title: "Colours".into(),
            opened_size: CGSize::new(320., 240.),
            has_fixed_size: true,
            ..facts()
        }
    }

    fn app_rule(floating: Option<bool>) -> AppWorkspaceRule {
        AppWorkspaceRule {
            app_id: Some("com.example.Editor".into()),
            floating,
            ..Default::default()
        }
    }

    fn floats(rules: &[AppWorkspaceRule], facts: &RuleFacts) -> Option<bool> {
        AppRuleEngine::new(rules).evaluate(facts.context())?.floating
    }

    #[test]
    fn a_rule_for_windows_like_one_leaves_the_rest_of_the_app_alone() {
        for (window, covers) in [
            (settings(), "Editor: windows titled “Settings”"),
            (palette(), "Editor: windows that open at 320 × 240"),
            (
                RuleFacts {
                    ax_subrole: Some("AXDialog".into()),
                    ..facts()
                },
                "Editor: windows of type Dialog",
            ),
        ] {
            for floating in [true, false] {
                let offer = window.offer(&[], RuleScope::Similar, floating).unwrap();
                assert_eq!(offer.covers, covers);
                assert_eq!(offer.rules.len(), 1);
                assert_eq!(floats(&offer.rules, &window), Some(floating));
                assert_eq!(floats(&offer.rules, &facts()), None);
            }
        }
    }

    #[test]
    fn a_window_like_any_other_gets_no_rule_of_its_own() {
        assert_eq!(facts().offer(&[], RuleScope::Similar, true), None);
        // Neither does an app-wide rule help, by id, by name or by the common window type.
        let named = AppWorkspaceRule {
            app_name: Some("Editor".into()),
            ..Default::default()
        };
        let typed = AppWorkspaceRule {
            ax_role: Some(AX_WINDOW_ROLE.into()),
            ax_subrole: Some(AX_STANDARD_WINDOW_SUBROLE.into()),
            ..app_rule(None)
        };
        for rule in [app_rule(Some(true)), named, typed] {
            assert_eq!(facts().offer(&[rule], RuleScope::Similar, false), None);
        }
        assert_eq!(
            facts().offer(&[], RuleScope::Application, true).unwrap().covers,
            "Editor: all windows"
        );
    }

    #[test]
    fn saving_again_changes_the_same_rule() {
        let other = AppWorkspaceRule {
            app_id: Some("com.example.Other".into()),
            focus: true,
            ..Default::default()
        };
        for (window, scope) in [
            (palette(), RuleScope::Similar),
            (settings(), RuleScope::Similar),
            (facts(), RuleScope::Application),
        ] {
            let mut rules = vec![other.clone()];
            for floating in [true, true, false, true] {
                rules = window.offer(&rules, scope, floating).unwrap().rules;
                assert_eq!(rules.len(), 2);
                assert_eq!(rules[0], other);
                assert_eq!(floats(&rules, &window), Some(floating));
            }
        }
        // An app id is the same in any case.
        let mut shouted = app_rule(Some(false));
        shouted.app_id = Some("COM.EXAMPLE.EDITOR".into());
        let offer = facts().offer(&[shouted], RuleScope::Application, true).unwrap();
        assert_eq!(offer.rules.len(), 1);
    }

    #[test]
    fn a_narrower_rule_keeps_what_the_broader_one_did() {
        let broad = AppWorkspaceRule {
            workspace: Some(WorkspaceSelector::Index(2)),
            focus: true,
            manage: Some(true),
            position: Some(AppRulePosition { x: 1., y: 0. }),
            size: Some(AppRuleDimensions {
                w: Some(RuleDimension::Resize(640.)),
                h: None,
            }),
            ..app_rule(Some(true))
        };
        for floating in [true, false] {
            let offer = settings()
                .offer(std::slice::from_ref(&broad), RuleScope::Similar, floating)
                .unwrap();
            assert_eq!(offer.rules[0], broad);
            assert_eq!(offer.rules[1], AppWorkspaceRule {
                floating: Some(floating),
                title_regex: Some("^Settings$".into()),
                app_id: Some("com.example.editor".into()),
                position: broad.position.filter(|_| floating),
                ..broad.clone()
            });
        }
    }

    #[test]
    fn a_new_rule_decides_even_beside_an_equally_narrow_one() {
        let wide = AppWorkspaceRule {
            title_substring: Some("Col".into()),
            ax_role: Some(AX_WINDOW_ROLE.into()),
            ..app_rule(Some(true))
        };
        let offer =
            palette().offer(std::slice::from_ref(&wide), RuleScope::Similar, false).unwrap();
        assert_eq!(offer.rules.len(), 2);
        assert_eq!(floats(&offer.rules, &palette()), Some(false));
        assert_eq!(
            offer.covers,
            "Editor: windows with “Col” in the title and that open at 320 × 240"
        );
        let larger = RuleFacts {
            opened_size: CGSize::new(640., 480.),
            ..palette()
        };
        assert_eq!(floats(&offer.rules, &larger), Some(true));

        // A rule for every app is narrowed to this one.
        let any = AppWorkspaceRule {
            title_substring: Some("notes".into()),
            floating: Some(true),
            ..Default::default()
        };
        let offer = facts().offer(std::slice::from_ref(&any), RuleScope::Similar, false).unwrap();
        assert_eq!(offer.rules[0], any);
        let elsewhere = RuleFacts {
            app_id: "com.example.Other".into(),
            ..facts()
        };
        assert_eq!(floats(&offer.rules, &facts()), Some(false));
        assert_eq!(floats(&offer.rules, &elsewhere), Some(true));
    }

    #[test]
    fn an_app_rule_says_when_a_narrower_rule_still_decides() {
        let rules = settings().offer(&[], RuleScope::Similar, true).unwrap().rules;
        let offer = settings().offer(&rules, RuleScope::Application, false).unwrap();
        assert_eq!(
            offer.covers,
            "Editor: all windows without a narrower rule, unlike this one"
        );
        assert!(!offer.decides);
        assert_eq!(floats(&offer.rules, &settings()), Some(true));
        assert_eq!(floats(&offer.rules, &facts()), Some(false));
        assert_eq!(
            settings().decided_by(&offer.rules, true).as_deref(),
            Some("Editor: windows titled “Settings”")
        );
    }

    #[test]
    fn offered_rules_survive_the_config_file() {
        let rules = [settings(), palette()].iter().fold(Vec::new(), |rules, window| {
            window.offer(&rules, RuleScope::Similar, false).unwrap().rules
        });
        let mut document = crate::common::config::ConfigDocument::parse(
            "# mine\n[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [\n  # keep\n  \
             { app_id = \"com.example.Other\", floating = true },\n]\n",
        )
        .unwrap();
        document
            .update(|source| source.virtual_workspaces.app_rules.extend(rules.clone()))
            .unwrap();
        let text = document.to_string();
        assert!(text.contains("# mine") && text.contains("# keep"), "{text}");
        let saved = crate::common::config::ConfigDocument::parse(&text).unwrap();
        let saved = saved.source().unwrap().virtual_workspaces.app_rules;
        assert_eq!(saved[1..], rules);
        for window in [settings(), palette()] {
            assert_eq!(floats(&saved, &window), Some(false));
        }
    }
}
