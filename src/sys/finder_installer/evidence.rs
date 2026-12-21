//! Whether the items Finder shows are a disk image's installer. Looks at names and links only:
//! listing a volume or opening a file on it can make macOS ask for permission.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Finding {
    Installer,
    Other,
    /// Nothing contradicts an installer yet, but Finder may still be adding icons.
    Incomplete,
}

/// The window URL identifies the directory independently of search results. The application
/// paths come from macOS, never from guessing the executable's name.
pub(super) fn judge(
    folder: Option<&Path>,
    icons: &[PathBuf],
    images: &BTreeSet<PathBuf>,
    apps: &[(PathBuf, PathBuf)],
) -> Finding {
    judge_for(Path::new("/Applications"), folder, icons, images, apps)
}

fn judge_for(
    applications: &Path,
    folder: Option<&Path>,
    icons: &[PathBuf],
    images: &BTreeSet<PathBuf>,
    apps: &[(PathBuf, PathBuf)],
) -> Finding {
    let Some(folder) = folder.filter(|root| images.contains(*root)) else {
        return Finding::Other;
    };
    if icons.iter().any(|icon| icon.parent() != Some(folder)) {
        return Finding::Other;
    }
    if apps.iter().any(|(bundle, code)| icons.contains(bundle) && is_app(bundle, code))
        && icons.iter().any(|icon| leads_to(applications, folder, icon))
    {
        Finding::Installer
    } else {
        Finding::Incomplete
    }
}

fn is_app(path: &Path, code: &Path) -> bool {
    let contents = path.join("Contents");
    let binaries = contents.join("MacOS");
    let directory = |p: &Path| p.symlink_metadata().is_ok_and(|entry| entry.is_dir());
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        && code.parent() == Some(binaries.as_path())
        && directory(path)
        && directory(&contents)
        && directory(&binaries)
        && contents
            .join("Info.plist")
            .symlink_metadata()
            .is_ok_and(|info| info.is_file() && info.len() > 0)
        && code
            .symlink_metadata()
            .is_ok_and(|file| file.is_file() && file.len() > 0 && file.mode() & 0o111 != 0)
}

/// The name of the link means nothing; it must lead to `applications`.
fn leads_to(applications: &Path, folder: &Path, link: &Path) -> bool {
    // Reading the link fails for anything else. Its text is enough to leave alone a link that
    // leads to some other place, which might be a volume that is slow to answer.
    let Ok(target) = std::fs::read_link(link) else {
        return false;
    };
    let mut named = PathBuf::new();
    for component in folder.join(target).components() {
        match component {
            Component::ParentDir => {
                named.pop();
            }
            Component::CurDir => {}
            part => named.push(part),
        }
    }
    let identity = |path: &Path| path.metadata().ok().map(|found| (found.dev(), found.ino()));
    named == applications && identity(link).is_some_and(|id| Some(id) == identity(applications))
}

/// The mount points in the output of `hdiutil info -plist`.
pub(super) fn image_mounts(plist: &str) -> BTreeSet<PathBuf> {
    plist
        .split("<key>mount-point</key>")
        .skip(1)
        .filter_map(|rest| {
            let (value, _) = rest.trim_start().strip_prefix("<string>")?.split_once("</string>")?;
            unescape(value)
        })
        .map(PathBuf::from)
        .filter(|path| path.parent() == Some(Path::new("/Volumes")))
        .collect()
}

/// None for an entity this does not know, so that a name is never guessed.
fn unescape(text: &str) -> Option<String> {
    let mut parts = text.split('&');
    let mut plain = parts.next()?.to_owned();
    for part in parts {
        let (entity, rest) = part.split_once(';')?;
        plain.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = entity.strip_prefix('#')?;
                let code = match number.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => number.parse(),
                };
                char::from_u32(code.ok()?)?
            }
        });
        plain.push_str(rest);
    }
    Some(plain)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A bundle as an app has it: an Info.plist with something in it and an executable named
    /// after the bundle.
    fn app(bundle: &Path) {
        let code = bundle.join("Contents/MacOS").join(bundle.file_stem().unwrap());
        std::fs::create_dir_all(code.parent().unwrap()).unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), "<plist/>").unwrap();
        std::fs::write(&code, "stub").unwrap();
        std::fs::set_permissions(&code, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn registered(bundle: &Path) -> [(PathBuf, PathBuf); 1] {
        [(
            bundle.to_owned(),
            bundle.join("Contents/MacOS").join(bundle.file_stem().unwrap()),
        )]
    }

    /// A folder with an app, a link to `applications` and a read-me, and its displayed items.
    fn folder(root: &Path, applications: &Path) -> Vec<PathBuf> {
        app(&root.join("Tool.app"));
        std::fs::write(root.join("Read Me.txt"), "").unwrap();
        symlink(applications, root.join("Applications")).unwrap();
        ["Read Me.txt", "Applications", "Tool.app"].map(|name| root.join(name)).into()
    }

    /// Stands in for /Applications beside a folder for mounted images.
    fn machine() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let applications = path.join("Applications");
        std::fs::create_dir_all(applications.join("Utilities")).unwrap();
        let volumes = path.join("Volumes");
        std::fs::create_dir(&volumes).unwrap();
        (dir, applications, volumes)
    }

    #[test]
    fn an_app_beside_a_link_to_applications_at_the_image_root_is_an_installer() {
        let (_dir, applications, volumes) = machine();
        let root = volumes.join("Tool # 100%");
        let icons = folder(&root, &applications);
        let images = BTreeSet::from([root.clone()]);
        let apps = registered(&root.join("Tool.app"));
        let judge =
            |icons: &[PathBuf]| judge_for(&applications, Some(&root), icons, &images, &apps);
        assert_eq!(judge(&icons), Finding::Installer);
        // A same-name search with exactly these icons but no matching window URL.
        for folder in [None, Some(volumes.as_path())] {
            assert_eq!(
                judge_for(&applications, folder, &icons, &images, &apps),
                Finding::Other
            );
        }
        assert_eq!(
            judge_for(&applications, Some(&root), &icons, &images, &[]),
            Finding::Incomplete
        );
        let mut mixed = icons.clone();
        mixed.push(PathBuf::from("/"));
        assert_eq!(judge(&mixed), Finding::Other);
        // The link may have any name and spelling; where it leads is what counts.
        let spelled = format!("{}/", applications.display());
        for (name, target) in [
            ("Drop here", spelled.as_str()),
            ("Up", "../../Applications"),
        ] {
            symlink(target, root.join(name)).unwrap();
            let icons = [root.join("Tool.app"), root.join(name)];
            assert_eq!(judge(&icons), Finding::Installer, "{name}");
        }
        // Icons arrive one by one.
        assert_eq!(judge(&[]), Finding::Incomplete);
        assert_eq!(judge(&icons[..2]), Finding::Incomplete);
    }

    #[test]
    fn the_same_items_anywhere_else_are_not_an_installer() {
        let (dir, applications, volumes) = machine();
        let image = volumes.join("Tool");
        let shown = folder(&image, &applications);
        let images = BTreeSet::from([image.clone()]);
        let judge = |icons: &[PathBuf], images| {
            judge_for(
                &applications,
                Some(&image),
                icons,
                images,
                &registered(&image.join("Tool.app")),
            )
        };
        // An external drive.
        let none = BTreeSet::new();
        assert_eq!(judge(&shown, &none), Finding::Other);
        // An ordinary folder of the same name while the image is mounted.
        let copy = folder(&dir.path().canonicalize().unwrap().join("Tool"), &applications);
        assert_eq!(judge(&copy, &images), Finding::Other);
        // A folder inside the image.
        let nested = folder(&image.join("Tool"), &applications);
        assert_eq!(judge(&nested, &images), Finding::Other);
        // Items from several folders, as a search shows them.
        assert_eq!(judge(&[shown, copy].concat(), &images), Finding::Other);
    }

    #[test]
    fn a_data_image_and_misleading_names_are_not_an_installer() {
        let (_dir, applications, volumes) = machine();
        let root = volumes.join("Data");
        let images = BTreeSet::from([root.clone()]);
        app(&root.join("Real.app"));
        std::fs::create_dir(root.join("Empty.app")).unwrap();
        // An empty Info.plist, no executable, one that cannot run or one of another name: none
        // of these is taken for an app.
        app(&root.join("Fake.app"));
        std::fs::write(root.join("Fake.app/Contents/Info.plist"), "not a plist").unwrap();
        std::fs::write(root.join("Fake.app/Contents/MacOS/Fake"), "").unwrap();
        app(&root.join("Blank.app"));
        std::fs::write(root.join("Blank.app/Contents/Info.plist"), "").unwrap();
        app(&root.join("Codeless.app"));
        std::fs::remove_file(root.join("Codeless.app/Contents/MacOS/Codeless")).unwrap();
        app(&root.join("Plain.app"));
        let plain = std::fs::Permissions::from_mode(0o644);
        std::fs::set_permissions(root.join("Plain.app/Contents/MacOS/Plain"), plain).unwrap();
        app(&root.join("Renamed.app"));
        let renamed = root.join("Renamed.app/Contents/MacOS");
        std::fs::rename(renamed.join("Renamed"), renamed.join("Other")).unwrap();
        std::fs::write(root.join("File.app"), "").unwrap();
        symlink("Real.app", root.join("Link.app")).unwrap();
        std::fs::create_dir(root.join("Applications")).unwrap();
        symlink(applications.join("Utilities"), root.join("Utilities")).unwrap();
        symlink("Applications", root.join("Inside")).unwrap();
        symlink("missing/../../../Applications", root.join("Broken")).unwrap();
        symlink(&applications, root.join("Good")).unwrap();
        let shown = |names: [&str; 2]| {
            judge_for(
                &applications,
                Some(&root),
                &names.map(|name| root.join(name)),
                &images,
                &registered(&root.join(names[0])),
            )
        };
        assert_eq!(shown(["Real.app", "Good"]), Finding::Installer);
        for app in [
            "Empty.app",
            "Blank.app",
            "Fake.app",
            "Codeless.app",
            "Plain.app",
            "Renamed.app",
            "File.app",
            "Link.app",
            "Missing.app",
        ] {
            assert_eq!(shown([app, "Good"]), Finding::Incomplete, "{app}");
        }
        for link in ["Applications", "Utilities", "Inside", "Broken", "Missing"] {
            assert_eq!(shown(["Real.app", link]), Finding::Incomplete, "{link}");
        }
    }

    #[test]
    fn a_different_executable_name_requires_independent_confirmation() {
        let (_dir, applications, volumes) = machine();
        let root = volumes.join("Tool 1");
        let icons = folder(&root, &applications);
        let bundle = root.join("Tool.app");
        let code = bundle.join("Contents/MacOS/Other");
        std::fs::rename(bundle.join("Contents/MacOS/Tool"), &code).unwrap();
        let images = BTreeSet::from([root.clone()]);
        let check = |apps: &[(PathBuf, PathBuf)]| {
            judge_for(&applications, Some(&root), &icons, &images, apps)
        };
        assert_eq!(check(&[]), Finding::Incomplete);
        assert_eq!(check(&registered(&bundle)), Finding::Incomplete);
        assert_eq!(check(&[(bundle, code)]), Finding::Installer);
    }

    #[test]
    fn mount_points_come_from_the_image_list_only() {
        let plist = "<dict><key>images</key><array><dict><key>system-entities</key><array>
            <dict><key>dev-entry</key><string>/dev/disk4</string></dict>
            <dict><key>dev-entry</key><string>/dev/disk4s1</string>
                <key>mount-point</key>
                <string>/Volumes/R&amp;D &#8212; &lt;Tool&gt;</string></dict>
            <dict><key>mount-point</key><string>/private/tmp/elsewhere</string></dict>
            <dict><key>mount-point</key><string>/Volumes/&unknown;</string></dict>
            <dict><key>mount-point</key><string></string></dict>
            </array></dict></array></dict>";
        let expected = BTreeSet::from([PathBuf::from("/Volumes/R&D — <Tool>")]);
        assert_eq!(image_mounts(plist), expected);
        assert!(image_mounts("").is_empty());
        assert!(image_mounts("<key>mount-point</key><string>/Volumes/cut").is_empty());
    }
}
