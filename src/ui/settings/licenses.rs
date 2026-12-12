//! Settings > Licenses: the projects this app derives from, and every third-party crate
//! in the build with its licence. build.rs writes the crate list from cargo-about's
//! report on Cargo.lock.

use cgs::Ui;
use cgs::layout::{Disclosure, VStack};
use cgs::settings::{Section, SettingsPage};
use cgs::style::Font;
use cgs::text::Label;
use serde::Deserialize;

use crate::common::PRODUCT_NAME;

/// One licence text and the crates that ship under it.
#[derive(Debug, Deserialize)]
pub(super) struct Licence {
    pub name: String,
    pub text: String,
    pub crates: Vec<String>,
}

const CRATES: &str = include_str!(concat!(env!("OUT_DIR"), "/licenses.json"));
const RIFT: &str = include_str!("../../../LICENSE");
const GLIDE: &str = include_str!("../../../assets/licenses/glide.txt");
const NOTICE: &str = include_str!("../../../NOTICE");

/// The crate licences in the build, grouped by text; empty when the build had no report.
pub(super) fn crate_licences() -> Vec<Licence> { serde_json::from_str(CRATES).unwrap_or_default() }

fn caption(ui: &Ui, text: &str) -> Label {
    Label::new(ui, text)
        .wrapping()
        .font(&Font::caption())
        .color(&cgs::style::Color::secondary_label())
}

fn licence_text(ui: &Ui, title: &str, text: &str) -> Disclosure {
    Disclosure::new(
        ui,
        title,
        Label::new(ui, text.trim()).wrapping().selectable().font(&Font::caption()),
    )
    .compact()
}

fn project(ui: &Ui, title: &str, summary: &str, text: &str) -> Section {
    Section::new(ui, title).content(
        VStack::new(ui).spacing(6.0).push(caption(ui, summary)).push(licence_text(
            ui,
            "Licence text",
            text,
        )),
    )
}

pub(super) fn page(ui: Ui) -> SettingsPage {
    let mut page = SettingsPage::new(&ui, "")
        .content_width(648.0)
        .section(Section::new(&ui, "Notice").content(caption(&ui, NOTICE.trim())))
        .section(project(
            &ui,
            "Rift",
            &format!(
                "{PRODUCT_NAME} is a modified version of Rift by acsandmann, under the \
                 Apache License 2.0."
            ),
            RIFT,
        ))
        .section(project(
            &ui,
            "glide",
            "Rift began as a fork of glide (glide-wm) by tmandry, under the MIT License or \
             the Apache License 2.0.",
            GLIDE,
        ));
    let licences = crate_licences();
    let crates = Section::new(&ui, "Open-source components");
    page = if licences.is_empty() {
        page.section(crates.content(caption(
            &ui,
            "This build has no component list. Release builds generate it from Cargo.lock \
             with cargo-about.",
        )))
    } else {
        let mut list = VStack::new(&ui).spacing(4.0);
        for licence in &licences {
            let names = licence.crates.join(", ");
            let body = VStack::new(&ui).spacing(6.0).push(caption(&ui, &names)).push(
                Label::new(&ui, licence.text.trim())
                    .wrapping()
                    .selectable()
                    .font(&Font::caption()),
            );
            let title = match licence.crates.as_slice() {
                [only] => format!("{}: {only}", licence.name),
                many => format!("{}: {} crates", licence.name, many.len()),
            };
            list = list.push(Disclosure::new(&ui, &title, body).compact());
        }
        page.section(crates.content(list))
    };
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crate_list_parses_and_names_its_licences() {
        for licence in crate_licences() {
            assert!(
                !licence.name.is_empty() && !licence.text.trim().is_empty(),
                "{licence:?}"
            );
            assert!(!licence.crates.is_empty(), "{} lists no crates", licence.name);
        }
    }

    #[test]
    fn the_projects_carry_their_licence_texts() {
        assert!(RIFT.contains("Apache License") && RIFT.contains("acsandmann"));
        assert!(GLIDE.contains("Permission is hereby granted") && GLIDE.contains("tmandry"));
        assert!(NOTICE.contains("acsandmann") && NOTICE.contains("tmandry"));
    }
}
