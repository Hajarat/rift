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

/// Why no rule is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoOffer {
    /// No condition tells such windows from the rest of the app.
    NothingSetsApart,
    /// The rule would outrank another one for windows that one covers now.
    OverridesAnother,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RuleOffer {
    /// The windows the rule covers, in words.
    pub(crate) covers: String,
    /// All rules, in order, with this one saved.
    pub(crate) rules: Vec<AppWorkspaceRule>,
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
    /// windows from the rest of the app, for a rule must not cover more than it says, and where
    /// the rule would take windows from another rule that covers them now.
    pub(crate) fn offer(
        &self,
        rules: &[AppWorkspaceRule],
        scope: RuleScope,
        floating: bool,
    ) -> Result<RuleOffer, NoOffer> {
        let winner = self.winner(rules);
        let (wanted, same, replaces) = match scope {
            // The app's own rule stays where it is, with what else it does, for a new one
            // after it would lose to it.
            RuleScope::Application => (self.app_only(), self.app_rule(rules), None),
            RuleScope::Similar => {
                let wanted = self.similar(rules, winner).ok_or(NoOffer::NothingSetsApart)?;
                let same = rules.iter().position(|rule| conditions(rule) == wanted);
                (wanted, same, winner)
            }
        };
        // Ties go to the earlier rule, so a rule only as narrow as the one it narrows goes
        // right before it.
        let strength = self.covered_by(&wanted).unwrap_or_default();
        let at = replaces
            .filter(|&(_, specificity)| specificity >= strength)
            .map_or(rules.len(), |(index, _)| index);
        if same.is_none() && self.overrides(rules, &wanted, at) {
            return Err(NoOffer::OverridesAnother);
        }
        let mut rules = rules.to_vec();
        let index = same.unwrap_or_else(|| {
            // Only one rule decides about a window. The new one covers no window the current
            // one does not, so it takes over what that one does besides floating.
            let actions = replaces.map(|(index, _)| rules[index].clone()).unwrap_or_default();
            rules.insert(at, with_conditions(actions, &wanted));
            at
        });
        rules[index].floating = Some(floating);
        if !floating {
            // A position is for floating windows only.
            rules[index].position = None;
        }
        let mut covers = self.describe(&conditions(&rules[index]));
        if self.winner(&rules).is_none_or(|(winner, _)| winner != index) {
            covers.push_str(" without a narrower rule, unlike this one");
        }
        Ok(RuleOffer { covers, rules })
    }

    /// Of the rules that name only an app and cover this window, the one that decides.
    fn app_rule(&self, rules: &[AppWorkspaceRule]) -> Option<usize> {
        let names_app_only = |rule: &AppWorkspaceRule| {
            let named = conditions(rule);
            named
                == AppWorkspaceRule {
                    app_id: named.app_id.clone(),
                    app_name: named.app_name.clone(),
                    ..Default::default()
                }
        };
        rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| names_app_only(rule))
            .filter_map(|(index, rule)| Some((self.covered_by(rule)?, index)))
            .max_by_key(|&(specificity, index)| (specificity, std::cmp::Reverse(index)))
            .map(|(_, index)| index)
    }

    /// How specific `rule` is, if it covers this window.
    fn covered_by(&self, rule: &AppWorkspaceRule) -> Option<usize> {
        self.winner(std::slice::from_ref(rule)).map(|(_, specificity)| specificity)
    }

    /// A new rule of `wanted`, saved at `at`, would decide for windows that another rule
    /// decides now. A rule that covers this window already lost to the one `wanted` narrows.
    fn overrides(&self, rules: &[AppWorkspaceRule], wanted: &AppWorkspaceRule, at: usize) -> bool {
        let strength = self.covered_by(wanted).unwrap_or_default();
        rules.iter().map(conditions).enumerate().any(|(index, other)| {
            let weaker =
                specificity(&other) < strength || (specificity(&other) == strength && index >= at);
            self.covered_by(&other).is_none() && weaker && !self.apart(wanted, &other)
        })
    }

    /// No window matches both `wanted` and `other`. Each part `wanted` pins to this window's
    /// own value, such as an exact title, rules `other` out where its condition on that part
    /// does not hold for this window.
    fn apart(&self, wanted: &AppWorkspaceRule, other: &AppWorkspaceRule) -> bool {
        let pins_title = wanted.title_regex.as_deref() == Some(exactly(&self.title).as_str());
        let pins_size = wanted.size == Some(self.opened_at());
        let parts = [
            (true, AppWorkspaceRule {
                app_id: other.app_id.clone(),
                app_name: other.app_name.clone(),
                ..Default::default()
            }),
            (pins_title, AppWorkspaceRule {
                title_regex: other.title_regex.clone(),
                title_substring: other.title_substring.clone(),
                ..Default::default()
            }),
            (pins_size, AppWorkspaceRule {
                size: other.size,
                ..Default::default()
            }),
            (wanted.ax_role.is_some(), AppWorkspaceRule {
                ax_role: other.ax_role.clone(),
                ..Default::default()
            }),
            (wanted.ax_subrole.is_some(), AppWorkspaceRule {
                ax_subrole: other.ax_subrole.clone(),
                ..Default::default()
            }),
        ];
        parts.into_iter().any(|(pinned, part)| {
            pinned && specificity(&part) > 0 && self.covered_by(&part).is_none()
        })
    }

    /// Conditions on exactly the size this window opened with.
    fn opened_at(&self) -> AppRuleDimensions {
        let equal = |value| {
            DimensionComparison::new(DimensionOperator::Equal, value)
                .ok()
                .map(RuleDimension::Match)
        };
        AppRuleDimensions {
            w: equal(self.opened_size.width),
            h: equal(self.opened_size.height),
        }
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
            own.title_regex = Some(exactly(&self.title));
        } else if self.has_fixed_size {
            own.size = Some(self.opened_at());
        } else if self.ax_subrole.as_deref().is_some_and(is_special_subrole) {
            own.ax_subrole = self.ax_subrole.clone();
        }
        if let Some((index, _)) = winner {
            // Keep what the rule that decides now asks too, so that the new rule covers no
            // window that one does not. This window's own value is narrower than any condition
            // it meets, so it takes the place of one on the same part.
            let current = conditions(&rules[index]);
            own = AppWorkspaceRule {
                app_id: own.app_id,
                app_name: current.app_name,
                title_regex: own.title_regex.or(current.title_regex),
                title_substring: current.title_substring,
                ax_role: current.ax_role,
                ax_subrole: own.ax_subrole.or(current.ax_subrole),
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

/// A title pattern that matches only `title`.
fn exactly(title: &str) -> String { format!("^{}$", regex::escape(title)) }

/// How many conditions a rule has, which is how the app rule engine ranks rules.
fn specificity(rule: &AppWorkspaceRule) -> usize {
    let named = conditions(rule);
    let [w, h] = named.size.unwrap_or_default().comparisons();
    [
        named.app_id.is_some(),
        named.app_name.is_some(),
        named.title_regex.is_some(),
        named.title_substring.is_some(),
        named.ax_role.is_some(),
        named.ax_subrole.is_some(),
        named.window_tags.is_some(),
        w.is_some(),
        h.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count()
}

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
    use crate::model::app_rules::AppRuleDecision;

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
        assert_eq!(
            facts().offer(&[], RuleScope::Similar, true),
            Err(NoOffer::NothingSetsApart)
        );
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
            assert_eq!(
                facts().offer(&[rule], RuleScope::Similar, false),
                Err(NoOffer::NothingSetsApart)
            );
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
        assert_eq!(floats(&offer.rules, &settings()), Some(true));
        assert_eq!(floats(&offer.rules, &facts()), Some(false));
        assert_eq!(
            settings().decided_by(&offer.rules, true).as_deref(),
            Some("Editor: windows titled “Settings”")
        );
    }

    #[test]
    fn offered_rules_survive_the_config_file() {
        // A size outranks a title, so the palette's rule comes first: the other way round it
        // could take a settings window that opens at the palette's size.
        let rules = [palette(), settings()].iter().fold(Vec::new(), |rules, window| {
            window.offer(&rules, RuleScope::Similar, false).unwrap().rules
        });
        let mut document = crate::common::config::ConfigDocument::parse(
            "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [\n  \
             { app_id = \"com.example.Other\", floating = true },\n]\n",
        )
        .unwrap();
        document
            .update(|source| source.virtual_workspaces.app_rules.extend(rules.clone()))
            .unwrap();
        let text = document.to_string();
        let saved = crate::common::config::ConfigDocument::parse(&text).unwrap();
        let saved = saved.source().unwrap().virtual_workspaces.app_rules;
        assert_eq!(saved[1..], rules);
        for window in [settings(), palette()] {
            assert_eq!(floats(&saved, &window), Some(false));
        }
    }

    /// The rules as the config file has them once saved and read again.
    fn saved(rules: &[AppWorkspaceRule]) -> Vec<AppWorkspaceRule> {
        use crate::common::config::ConfigDocument;
        let mut document =
            ConfigDocument::parse("[settings]\n[keys]\n[virtual_workspaces]\n").unwrap();
        document
            .update(|source| source.virtual_workspaces.app_rules = rules.to_vec())
            .unwrap();
        let saved = ConfigDocument::parse(&document.to_string()).unwrap();
        saved.source().unwrap().virtual_workspaces.app_rules
    }

    fn decision(rules: &[AppWorkspaceRule], facts: &RuleFacts) -> AppRuleDecision {
        AppRuleEngine::new(rules).evaluate(facts.context()).unwrap_or_default()
    }

    fn titled(title: &str, width: f64, height: f64, has_fixed_size: bool) -> RuleFacts {
        RuleFacts {
            title: title.into(),
            opened_size: CGSize::new(width, height),
            has_fixed_size,
            ..facts()
        }
    }

    #[test]
    fn a_rule_for_windows_like_one_takes_no_window_from_another_rule() {
        let private = AppWorkspaceRule {
            title_substring: Some("Private".into()),
            manage: Some(false),
            ..app_rule(None)
        };
        // A size outranks a title, and a private window may open at that size too.
        let palette = titled("Palette", 800., 600., true);
        for floating in [true, false] {
            let offer = palette.offer(std::slice::from_ref(&private), RuleScope::Similar, floating);
            assert_eq!(offer, Err(NoOffer::OverridesAnother));
        }
        // A title rule comes after the other title rule and loses to it.
        let rules = settings().offer(std::slice::from_ref(&private), RuleScope::Similar, true);
        let rules = saved(&rules.unwrap().rules);
        assert_eq!(
            decision(&rules, &titled("Private Notes", 500., 400., false)).manage,
            Some(false)
        );
        assert_eq!(decision(&rules, &settings()).floating, Some(true));
        // A rule about windows of another size never covers this one.
        let wide = AppWorkspaceRule {
            size: Some(AppRuleDimensions {
                w: DimensionComparison::new(DimensionOperator::Equal, 1200.)
                    .ok()
                    .map(RuleDimension::Match),
                h: None,
            }),
            manage: Some(false),
            ..app_rule(None)
        };
        let rules = palette.offer(std::slice::from_ref(&wide), RuleScope::Similar, true);
        let rules = saved(&rules.unwrap().rules);
        assert_eq!(decision(&rules, &palette).floating, Some(true));
        assert_eq!(
            decision(&rules, &titled("Wide", 1200., 600., false)).manage,
            Some(false)
        );
    }

    #[test]
    fn a_narrower_rule_takes_over_actions_only_for_the_windows_it_narrows() {
        let palette_rule = AppWorkspaceRule {
            title_substring: Some("Palette".into()),
            workspace: Some(WorkspaceSelector::Index(1)),
            focus: true,
            ..app_rule(None)
        };
        let palette = titled("Palette", 800., 600., true);
        for floating in [true, false] {
            let offer =
                palette.offer(std::slice::from_ref(&palette_rule), RuleScope::Similar, floating);
            let rules = saved(&offer.unwrap().rules);
            let notes = titled("Notes", 800., 600., false);
            assert_eq!(AppRuleEngine::new(&rules).evaluate(notes.context()), None);
            let own = decision(&rules, &palette);
            assert_eq!(
                (own.floating, own.workspace, own.focus),
                (Some(floating), Some(WorkspaceSelector::Index(1)), true)
            );
        }
    }

    #[test]
    fn a_rule_for_every_title_keeps_its_place_beside_a_precise_one() {
        let every = AppWorkspaceRule {
            title_regex: Some(".*".into()),
            workspace: Some(WorkspaceSelector::Index(1)),
            ..app_rule(None)
        };
        for floating in [true, false] {
            let offer =
                settings().offer(std::slice::from_ref(&every), RuleScope::Similar, floating);
            let offer = offer.unwrap();
            assert_eq!(offer.covers, "Editor: windows titled “Settings”");
            let rules = saved(&offer.rules);
            assert_eq!(rules[1], every);
            let own = decision(&rules, &settings());
            assert_eq!(
                (own.floating, own.workspace),
                (Some(floating), Some(WorkspaceSelector::Index(1)))
            );
            let notes = decision(&rules, &facts());
            assert_eq!(
                (notes.floating, notes.workspace),
                (None, Some(WorkspaceSelector::Index(1)))
            );
        }
    }

    #[test]
    fn an_app_rule_by_name_is_the_one_that_changes() {
        let named = AppWorkspaceRule {
            app_name: Some("Editor".into()),
            workspace: Some(WorkspaceSelector::Index(1)),
            ..Default::default()
        };
        for floating in [true, false] {
            let offer =
                facts().offer(std::slice::from_ref(&named), RuleScope::Application, floating);
            let offer = offer.unwrap();
            assert_eq!(offer.covers, "Editor: all windows");
            assert_eq!(offer.rules.len(), 1);
            let rules = saved(&offer.rules);
            let own = decision(&rules, &facts());
            assert_eq!(
                (own.floating, own.workspace),
                (Some(floating), Some(WorkspaceSelector::Index(1)))
            );
        }
    }
}
