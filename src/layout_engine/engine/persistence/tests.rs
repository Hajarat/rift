// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use super::matcher::MatchScope;
use super::*;
use crate::actor::app::WindowInfo;
use crate::common::config::LayoutMode;
use crate::layout_engine::systems::{Focus, WindowQuery};
use crate::layout_engine::{LayoutEvent, LayoutSystemKind};
use crate::model::VirtualWorkspace;
use crate::model::virtual_workspace::WorkspaceTransferReason;
use crate::sys::window_server::WindowServerId;

type Inventory<'a> = &'a [(&'a str, &'a [SpaceId])];

const LEGACY_V2: &str = r#"{"workspace_layouts":(map:{((901),(idx:3,version:1)):(configurations:{(width:1200,height:800):(idx:1,version:1)},active_size:(width:1200,height:800),last_saved:None),((901),(idx:1,version:1)):(configurations:{(width:1600,height:1000):(idx:2,version:1),(width:1200,height:800):(idx:1,version:1)},active_size:(width:1200,height:800),last_saved:Some((idx:1,version:1))),((901),(idx:2,version:1)):(configurations:{(width:1200,height:800):(idx:1,version:1)},active_size:(width:1200,height:800),last_saved:None),((901),(idx:4,version:1)):(configurations:{(width:1200,height:800):(idx:1,version:1)},active_size:(width:1200,height:800),last_saved:None)}),"schema_version":2,"floating":(floating_windows:[(pid:9,idx:3)],last_floating_focus:None),"floating_positions":(positions:{((901),(idx:1,version:1),(pid:9,idx:3)):(origin:(x:12.0,y:34.0),size:(width:400.0,height:300.0))}),"virtual_workspace_manager":(workspaces:[(value:None,version:0),(value:Some((name:"Main",space:(901),last_focused:Some((pid:9,idx:2)),layout_system:stack((inner:(tree:(map:(map:[(value:None,version:0),(value:Some((parent:None,prev_sibling:None,next_sibling:None,first_child:Some((idx:2,version:3)),last_child:Some((idx:3,version:1)))),version:1),(value:Some((parent:Some((idx:1,version:1)),prev_sibling:None,next_sibling:Some((idx:3,version:1)),first_child:None,last_child:None)),version:3),(value:Some((parent:Some((idx:1,version:1)),prev_sibling:Some((idx:2,version:3)),next_sibling:None,first_child:None,last_child:None)),version:1),(value:Some((parent:None,prev_sibling:None,next_sibling:None,first_child:Some((idx:6,version:3)),last_child:Some((idx:5,version:3)))),version:1),(value:Some((parent:Some((idx:4,version:1)),prev_sibling:Some((idx:6,version:3)),next_sibling:None,first_child:None,last_child:None)),version:3),(value:Some((parent:Some((idx:4,version:1)),prev_sibling:None,next_sibling:Some((idx:5,version:3)),first_child:None,last_child:None)),version:3)]),data:(selection:(nodes:[(value:None,version:0),(value:Some((selected_child:(idx:3,version:1),stop_here:false)),version:1),(value:None,version:0),(value:None,version:0),(value:Some((selected_child:(idx:6,version:3),stop_here:false)),version:1)]),layout:(info:[(value:None,version:0),(value:Some((size:0.0,total:1.0,kind:vertical_stack,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1),(value:Some((size:0.5,total:0.0,kind:horizontal,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:3),(value:Some((size:0.5,total:0.0,kind:horizontal,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1),(value:Some((size:0.0,total:2.0,kind:vertical_stack,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1),(value:Some((size:1.0,total:0.0,kind:horizontal,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:3),(value:Some((size:1.0,total:0.0,kind:horizontal,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:3)]),window:(windows:[(value:None,version:0),(value:None,version:0),(value:Some((pid:9,idx:1)),version:3),(value:Some((pid:9,idx:2)),version:1),(value:None,version:0),(value:Some((pid:9,idx:2)),version:3),(value:Some((pid:9,idx:1)),version:3)],window_nodes:{(pid:9,idx:1):([(layout:(idx:1,version:1),node:(idx:2,version:3)),(layout:(idx:2,version:1),node:(idx:6,version:3))]),(pid:9,idx:2):([(layout:(idx:1,version:1),node:(idx:3,version:1)),(layout:(idx:2,version:1),node:(idx:5,version:3))])}))),layout_roots:[(value:None,version:0),(value:Some((Some((idx:1,version:1)),"layout_root")),version:1),(value:Some((Some((idx:4,version:1)),"layout_root")),version:1)]),default_orientation:perpendicular)),layout_mode:stack)),version:1),(value:Some((name:"Development",space:(901),last_focused:None,layout_system:stack((inner:(tree:(map:(map:[(value:None,version:0),(value:Some((parent:None,prev_sibling:None,next_sibling:None,first_child:None,last_child:None)),version:1)]),data:(selection:(nodes:[(value:None,version:0)]),layout:(info:[(value:None,version:0),(value:Some((size:0.0,total:0.0,kind:vertical_stack,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1)]),window:(windows:[(value:None,version:0)],window_nodes:{}))),layout_roots:[(value:None,version:0),(value:Some((Some((idx:1,version:1)),"layout_root")),version:1)]),default_orientation:perpendicular)),layout_mode:stack)),version:1),(value:Some((name:"Communication",space:(901),last_focused:None,layout_system:stack((inner:(tree:(map:(map:[(value:None,version:0),(value:Some((parent:None,prev_sibling:None,next_sibling:None,first_child:None,last_child:None)),version:1)]),data:(selection:(nodes:[(value:None,version:0)]),layout:(info:[(value:None,version:0),(value:Some((size:0.0,total:0.0,kind:vertical_stack,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1)]),window:(windows:[(value:None,version:0)],window_nodes:{}))),layout_roots:[(value:None,version:0),(value:Some((Some((idx:1,version:1)),"layout_root")),version:1)]),default_orientation:perpendicular)),layout_mode:stack)),version:1),(value:Some((name:"Utilities",space:(901),last_focused:None,layout_system:stack((inner:(tree:(map:(map:[(value:None,version:0),(value:Some((parent:None,prev_sibling:None,next_sibling:None,first_child:None,last_child:None)),version:1)]),data:(selection:(nodes:[(value:None,version:0)]),layout:(info:[(value:None,version:0),(value:Some((size:0.0,total:0.0,kind:vertical_stack,last_ungrouped_kind:horizontal,is_fullscreen:false,is_fullscreen_within_gaps:false)),version:1)]),window:(windows:[(value:None,version:0)],window_nodes:{}))),layout_roots:[(value:None,version:0),(value:Some((Some((idx:1,version:1)),"layout_root")),version:1)]),default_orientation:perpendicular)),layout_mode:stack)),version:1)],workspaces_by_space:{(901):[(idx:1,version:1),(idx:2,version:1),(idx:3,version:1),(idx:4,version:1)]},active_workspace_per_space:{(901):(None,(idx:1,version:1))},workspace_counter:1),"space_display_map":{},"display_last_space":{},"persisted_windows":{(pid:9,idx:2):(window_server_id:Some(2),title:Some("WindowId { pid: 9, idx: 2 }"),width:400.0,height:300.0,app_id:Some("test.app")),(pid:9,idx:1):(window_server_id:Some(1),title:Some("WindowId { pid: 9, idx: 1 }"),width:400.0,height:300.0,app_id:Some("test.app")),(pid:9,idx:3):(window_server_id:Some(3),title:Some("WindowId { pid: 9, idx: 3 }"),width:400.0,height:300.0,app_id:Some("test.app"))},"saved_active_space":None}"#;

/// `LEGACY_V2` saved with master_stack in place of the removed stack layout.
fn legacy_v2() -> String {
    LEGACY_V2
        .replace("layout_system:stack(", "layout_system:master_stack(")
        .replace(",default_orientation:perpendicular))", "))")
        .replace("layout_mode:stack", "layout_mode:master_stack")
}

fn win(pid: pid_t, idx: u32) -> WindowId { WindowId::new(pid, idx) }

fn ws(engine: &LayoutEngine, space: SpaceId, index: usize) -> VirtualWorkspaceId {
    engine.workspaces.workspace_ids(space)[index]
}

fn evidence(window: WindowId) -> WindowFingerprint {
    WindowFingerprint {
        window_server_id: Some(10_000 + window.idx.get()),
        title: Some(format!("window {}", window.idx.get())),
        width: 800.0,
        height: 600.0,
        app_id: Some(format!("com.example.app{}", window.pid)),
    }
}

fn live_state(window: WindowId) -> WindowState {
    let saved = evidence(window);
    let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(saved.width, saved.height));
    WindowState {
        native_transient: false,
        info: WindowInfo {
            has_native_tabs: false,
            is_standard: true,
            is_root: true,
            is_minimized: false,
            is_resizable: true,
            min_size: None,
            max_size: None,
            title: saved.title.unwrap(),
            frame,
            sys_id: saved.window_server_id.map(WindowServerId::new),
            bundle_id: saved.app_id,
            path: None,
            ax_role: None,
            ax_subrole: None,
            ignores_mouse_events: false,
            automatic_float: None,
        },
        frame_monotonic: frame,
        is_manageable: true,
        manage_override: None,
        shows_installer: None,
        rule_floats: None,
        installer_questions: 0,
    }
}

fn fresh(
    settings: &VirtualWorkspaceSettings,
    spaces: &[(SpaceId, &str)],
) -> (LayoutEngine, WindowStore) {
    let mut engine = LayoutEngine::new(settings, &LayoutSettings::default());
    let mut store = WindowStore::default();
    let all: Vec<_> = spaces.iter().map(|(space, _)| *space).collect();
    engine.workspaces.ensure_visible_spaces(&all, all.len(), |_| None);
    for (space, display) in spaces {
        let size = CGSize::new(1200.0, 800.0);
        let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(*space, size));
        engine.update_space_display(*space, Some(*display));
    }
    (engine, store)
}

fn open(
    engine: &mut LayoutEngine,
    store: &mut WindowStore,
    id: VirtualWorkspaceId,
    window: WindowId,
) {
    let space = engine.workspaces[id].space;
    store.insert_window(window, live_state(window));
    assert!(engine.workspaces.assign_window_to_workspace(store, space, window, id));
    engine.add_window_to_layout(store, space, window);
}

/// A file saved by a session with `windows` tiled on each Space's first workspace.
fn session(settings: &VirtualWorkspaceSettings, spaces: &[(SpaceId, &str, &[WindowId])]) -> String {
    let displays: Vec<_> = spaces.iter().map(|(space, display, _)| (*space, *display)).collect();
    let (mut engine, mut store) = fresh(settings, &displays);
    for (space, _, windows) in spaces {
        let id = ws(&engine, *space, 0);
        for window in *windows {
            open(&mut engine, &mut store, id, *window);
        }
    }
    engine.serialize_to_string(&store)
}

fn boot(settings: &VirtualWorkspaceSettings, saved: &str) -> (LayoutEngine, WindowStore) {
    let mut engine = LayoutEngine::deserialize_from_str(saved).unwrap();
    engine.await_topology();
    engine.finish_loading(settings, &LayoutSettings::default()).unwrap();
    (engine, WindowStore::default())
}

fn resolve(
    engine: &mut LayoutEngine,
    store: &mut WindowStore,
    current: &[(SpaceId, &str)],
    inventory: Inventory<'_>,
) {
    let size = CGSize::new(1200.0, 800.0);
    let current: Vec<_> = current.iter().map(|(s, d)| (*s, (*d).to_owned(), size)).collect();
    let inventory = inventory.iter().map(|(d, s)| ((*d).to_owned(), s.to_vec())).collect();
    engine.resolve_saved_spaces(store, &current, current.len(), &inventory);
}

fn observe(
    engine: &mut LayoutEngine,
    store: &mut WindowStore,
    space: SpaceId,
    window: WindowId,
    live: &WindowFingerprint,
) -> bool {
    engine.is_restoring()
        && engine.reconcile_saved_window(store, window, live, MatchScope::Space(space), None)
}

fn restore(
    engine: &mut LayoutEngine,
    store: &mut WindowStore,
    file: &str,
    scope: RestoreScope,
    active_space: SpaceId,
    source: RestoreSource,
) -> anyhow::Result<RestoreReport> {
    restore_on(engine, store, file, scope, active_space, source, &[active_space])
}

fn restore_on(
    engine: &mut LayoutEngine,
    store: &mut WindowStore,
    file: &str,
    scope: RestoreScope,
    active_space: SpaceId,
    source: RestoreSource,
    visible: &[SpaceId],
) -> anyhow::Result<RestoreReport> {
    let path = std::env::temp_dir().join(format!(
        "rift-persistence-test-{}-{}.ron",
        std::process::id(),
        SAVE_TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed),
    ));
    fs::write(&path, file).unwrap();
    let request = RestoreRequest { scope, active_space, source };
    let result =
        engine.restore_layout(path.clone(), request, visible, store, &LayoutSettings::default());
    let _ = fs::remove_file(path);
    result
}

fn tree(engine: &LayoutEngine, id: VirtualWorkspaceId) -> Vec<WindowId> {
    let entry = &engine.workspaces[id];
    (entry.layout_state.all_layouts())
        .flat_map(|layout| entry.layout_system.windows(layout, WindowQuery::All))
        .collect()
}

fn with_active_space(file: String, space: SpaceId) -> String {
    file.replace(
        r#""saved_active_space":None"#,
        &format!(r#""saved_active_space":Some({})"#, space.get()),
    )
}

/// A file carrying raw floating state, as older versions wrote it.
fn with_floating(
    file: String,
    marked: &[WindowId],
    frames: &[(VirtualWorkspaceId, WindowId, CGRect)],
) -> String {
    let mut floating = FloatingManager::new();
    marked.iter().for_each(|window| floating.add_floating(*window));
    let mut positions = FloatingPositionStore::default();
    frames
        .iter()
        .for_each(|(id, window, frame)| positions.store(*id, *window, *frame));
    file.replacen(
        r#""floating":(floating_windows:[],last_floating_focus:None,reasons_saved:true),"floating_positions":(positions:{})"#,
        &format!(
            r#""floating":{},"floating_positions":{}"#,
            ron::ser::to_string(&floating).unwrap(),
            ron::ser::to_string(&positions).unwrap(),
        ),
        1,
    )
}

fn assert_rejected(file: &str, message: &str) {
    let error = LayoutEngine::deserialize_from_str(file).err().expect("file must be rejected");
    assert!(error.to_string().contains(message), "{error}");
}

#[test]
fn restores_legacy_slots_and_atomically_installs_workspace_contents() {
    let per_display = VirtualWorkspaceSettings::default();
    let shared = VirtualWorkspaceSettings {
        mode: WorkspaceMode::Global,
        default_workspace_count: 2,
        workspace_names: vec!["One".into(), "Two".into()],
        ..Default::default()
    };
    let [a, b, c] = [900, 901, 902].map(SpaceId::new);
    let (w1, w2, w3) = (win(7, 1), win(7, 2), win(7, 3));
    let other = win(8, 4);
    let settings = LayoutSettings::default();

    // Format: every layout system keeps its exact structure, in files of every age.
    for (mode, tag) in [
        (LayoutMode::Bsp, "bsp"),
        (LayoutMode::MasterStack, "master_stack"),
        (LayoutMode::Scrolling, "scrolling"),
    ] {
        let (mut engine, mut store) = fresh(&per_display, &[(a, "x")]);
        let id = ws(&engine, a, 0);
        let _ = engine.switch_workspace_layout_mode(&store, a, id, mode);
        [w1, w2, w3].iter().for_each(|w| open(&mut engine, &mut store, id, *w));
        let saved = engine.serialize_to_string(&store);
        let loaded = LayoutEngine::deserialize_from_str(&saved).unwrap();
        let ron_of = |engine: &LayoutEngine| ron::ser::to_string(&engine.workspaces[id]).unwrap();
        assert_eq!(ron_of(&loaded), ron_of(&engine));

        let system = VirtualWorkspace::create_layout_system(mode, &settings);
        let current = ron::ser::to_string(&system).unwrap();
        let prefix = format!("{tag}((");
        let legacy = format!("(kind:\"{tag}\",{})", &current[prefix.len()..current.len() - 2]);
        let migrated = super::snapshot::migrate_legacy_layout_system_tags(&legacy).unwrap();
        let _: LayoutSystemKind = ron::from_str(&migrated).unwrap();
    }
    let empty = session(&per_display, &[(a, "x", &[])]);
    LayoutEngine::deserialize_from_str(&empty.replacen("\"schema_version\":5,", "", 1)).unwrap();
    assert_rejected(
        &empty.replacen("\"schema_version\":5", "\"schema_version\":6", 1),
        "newer than supported",
    );
    for version in [None, Some(1), Some(2)] {
        let header = version.map(|v| format!("\"schema_version\":{v},")).unwrap_or_default();
        let old = legacy_v2().replacen("\"schema_version\":2,", &header, 1);
        let mut loaded = LayoutEngine::deserialize_from_str(&old).unwrap();
        let id = loaded.workspaces.active_workspace(SpaceId::new(901)).unwrap();
        assert_eq!(loaded.workspaces[id].layout_mode, LayoutMode::MasterStack);
        assert_eq!(loaded.workspaces[id].layout_state.all_layouts().count(), 2);
        assert_eq!(loaded.workspaces[id].last_focused(), Some(win(9, 2)));
        assert_eq!(tree(&loaded, id).len(), 4);
        for layout in loaded.workspaces[id].layout_state.all_layouts() {
            assert!(
                loaded.workspaces[id]
                    .layout_system
                    .windows(layout, WindowQuery::Visible)
                    .is_empty()
            );
        }
        loaded.workspaces[id].ensure_layout_for_size(CGSize::new(1600.0, 1000.0));
        assert_eq!(loaded.workspaces[id].layout_state.all_layouts().count(), 1);
        let canonical = loaded.serialize_to_string(&WindowStore::default());
        assert!(!canonical.contains("\"workspace_layouts\":"));
        let reloaded = LayoutEngine::deserialize_from_str(&canonical).unwrap();
        assert_eq!(reloaded.persistence.pending[&win(9, 3)].workspace, id);
        assert_eq!(
            reloaded.persistence.pending[&win(9, 3)].frame,
            Some(CGRect::new(CGPoint::new(12.0, 34.0), CGSize::new(400.0, 300.0))),
        );
    }
    let (mut engine, _) = fresh(&shared, &[(a, "x"), (b, "y")]);
    let moved = engine.workspaces.active_workspace(a).unwrap();
    engine
        .workspaces
        .transfer_workspace(moved, b, None, WorkspaceTransferReason::DisplayDeparture);
    let replacement = engine.workspaces.active_workspace(a);
    let current = ron::ser::to_string(&engine.workspaces.active_workspace_per_space).unwrap();
    let old = ron::ser::to_string(&HashMap::from_iter([
        (a, (None::<VirtualWorkspaceId>, moved)),
        (b, (None, engine.workspaces.active_workspace(b).unwrap())),
    ]))
    .unwrap();
    let file = engine.serialize_to_string(&WindowStore::default()).replacen(&current, &old, 1);
    let loaded = LayoutEngine::deserialize_from_str(&file).unwrap();
    assert_eq!(loaded.workspaces.active_workspace(a), replacement);
    assert_eq!(
        loaded.workspaces.active_workspace_per_space[&a].remembered,
        Some(moved)
    );

    // Validation: a bad file fails whole and leaves the live engine exactly as it was.
    let good = session(&per_display, &[(a, "x", &[w1])]);
    let id = LayoutEngine::deserialize_from_str(&good).unwrap().workspaces.workspace_ids(a)[0];
    let negative = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(-1.0, 1.0));
    assert_rejected(
        &good.replacen("width:800.0", "width:-1.0", 1),
        "invalid persisted size",
    );
    assert_rejected(
        &with_floating(good.clone(), &[], &[(id, w1, negative)]),
        "invalid floating frame",
    );
    assert_rejected(
        &legacy_v2().replacen("((901),", "((902),", 1),
        "invalid workspace layouts",
    );
    assert_rejected(
        &legacy_v2().replacen("(idx:3,version:1)", "(idx:999999,version:1)", 1),
        "invalid workspace layouts",
    );
    assert_rejected(
        &legacy_v2().replacen(
            "selected_child:(idx:3,version:1)",
            "selected_child:(idx:999999,version:1)",
            1,
        ),
        "layout selection references an invalid child",
    );
    let layout = good.find("layout:Some((idx:").unwrap();
    let version = layout + good[layout..].find("version:1").unwrap();
    let mut dangling = good.clone();
    dangling.replace_range(version..version + 9, "version:9999");
    assert_rejected(&dangling, "references missing layout");
    let (mut engine, mut store) = boot(&per_display, &good);
    resolve(&mut engine, &mut store, &[(a, "x")], &[("x", &[a])]);
    let before = engine.serialize_to_string(&store);
    for bad in [
        good[..good.len() - 20].to_owned(),
        good.replacen("\"schema_version\":5", "\"schema_version\":99", 1),
        good.replacen("width:800.0", "width:-1.0", 1),
    ] {
        for scope in [RestoreScope::Space, RestoreScope::Workspace] {
            let source = RestoreSource::CurrentSpace;
            assert!(restore(&mut engine, &mut store, &bad, scope, a, source).is_err());
            assert_eq!(engine.serialize_to_string(&store), before);
        }
    }

    // Restore: matched windows take saved slots, current windows stay, the rest leave no trace.
    let portable = with_active_space(
        session(&per_display, &[(a, "x", &[w1, w2]), (b, "y", &[other])]),
        a,
    );
    let (mut engine, mut store) = fresh(&per_display, &[(c, "z")]);
    let target = ws(&engine, c, 0);
    let name = engine.workspaces[target].name.clone();
    let absent = win(9, 1);
    let outsider = win(7, 2);
    open(&mut engine, &mut store, target, absent);
    open(&mut engine, &mut store, target, w1);
    let sibling = ws(&engine, c, 1);
    open(&mut engine, &mut store, sibling, outsider);
    let report = restore(
        &mut engine,
        &mut store,
        &portable,
        RestoreScope::Workspace,
        c,
        RestoreSource::SavedActiveSpace,
    )
    .unwrap();
    assert_eq!(
        (report.matched, report.unmatched, report.workspaces_replaced),
        (1, 1, 1)
    );
    assert_eq!(tree(&engine, target), [w1, absent]);
    assert_eq!(
        tree(&engine, sibling),
        [outsider],
        "a sibling's live window is not consumed"
    );
    assert_eq!(
        engine.workspaces[target].name, name,
        "contents replace, identity stays"
    );
    assert_eq!(engine.workspaces[target].space, c);
    assert!(engine.persistence.pending.is_empty());
}

#[test]
fn single_display_restore_keeps_the_surviving_desktops_catalog() {
    let settings = VirtualWorkspaceSettings {
        mode: WorkspaceMode::Global,
        default_workspace_count: 2,
        workspace_names: vec!["1".into(), "2".into()],
        ..Default::default()
    };
    let (old, current) = (SpaceId::new(801), SpaceId::new(802));
    for exposed in [true, false] {
        let mut engine = LayoutEngine::new(&settings, &LayoutSettings::default());
        engine.workspaces.ensure_visible_spaces(&[current], 1, |_| None);
        engine.workspaces.ensure_space_initialized(old);
        if exposed {
            engine.update_space_display(old, Some("display"));
        }
        engine.update_space_display(current, Some("display"));
        let expected = engine.workspaces.workspace_ids(current);
        let saved = engine.serialize_to_string(&WindowStore::default());
        let (mut engine, mut store) = boot(&settings, &saved);
        resolve(&mut engine, &mut store, &[(current, "display")], &[(
            "display",
            &[current],
        )]);
        assert_eq!(engine.workspaces.workspace_ids(current), expected);
    }
}

#[test]
fn global_single_display_restore_stays_in_the_windows_native_space() {
    let settings = VirtualWorkspaceSettings {
        mode: WorkspaceMode::Global,
        ..Default::default()
    };
    let (a, b) = (SpaceId::new(801), SpaceId::new(802));
    let window = win(80, 1);
    let file = session(&settings, &[(a, "display", &[window])]);
    for current in [a, b] {
        let (mut engine, mut store) = boot(&settings, &file);
        resolve(&mut engine, &mut store, &[(current, "display")], &[(
            "display",
            &[a, b],
        )]);
        engine.workspaces.ensure_visible_spaces(&[current], 1, |_| None);
        let target = ws(&engine, current, 0);
        open(&mut engine, &mut store, target, window);
        assert_eq!(
            observe(&mut engine, &mut store, current, window, &evidence(window)),
            current == a
        );
        assert_eq!(store.workspace_for_window(window), Some(target));
    }
}

#[test]
fn checkpoint_keeps_unavailable_tile_dormant_until_readmission() {
    let settings = VirtualWorkspaceSettings::default();
    let space = SpaceId::new(900);
    let (ardia, mail) = (win(7, 1), win(8, 2));
    let (mut engine, mut store) = fresh(&settings, &[(space, "display")]);
    let workspace = ws(&engine, space, 0);
    engine.switch_workspace_layout_mode(&store, space, workspace, LayoutMode::Bsp);
    open(&mut engine, &mut store, workspace, ardia);
    open(&mut engine, &mut store, workspace, mail);
    let screen = CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0));
    let frames = |engine: &mut LayoutEngine| {
        engine.calculate_layout(space, screen, &Default::default(), Default::default())
    };
    let split = frames(&mut engine);
    assert_eq!(split.len(), 2);
    assert!(split.iter().all(|(_, frame)| frame.size.width == 960.0));
    let checkpoint = engine.serialize_to_string(&store);

    store.window_mut(mail).unwrap().info.is_minimized = true;
    let _ = engine.handle_event(&mut store, LayoutEvent::WindowSuspended(mail));
    assert_eq!(frames(&mut engine), [(ardia, screen)]);
    for _ in 0..2 {
        let report = restore(
            &mut engine,
            &mut store,
            &checkpoint,
            RestoreScope::Space,
            space,
            RestoreSource::CurrentSpace,
        )
        .unwrap();
        assert_eq!(report.matched, 2);
        assert_eq!(frames(&mut engine), [(ardia, screen)]);
        assert_eq!(tree(&engine, workspace), [ardia, mail]);
        assert!(!engine.workspaces[workspace].layout_system.window_participates(mail));
    }

    store.window_mut(mail).unwrap().info.is_minimized = false;
    let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, mail));
    assert_eq!(frames(&mut engine), split);
}

#[test]
fn startup_slots_stay_dormant_until_matched_and_admitted() {
    let settings = VirtualWorkspaceSettings::default();
    let space = SpaceId::new(900);
    let (first, saved, restarted) = (win(7, 1), win(8, 2), win(9, 3));
    for mode in [
        LayoutMode::Bsp,
        LayoutMode::MasterStack,
        LayoutMode::Scrolling,
    ] {
        let (mut engine, mut store) = fresh(&settings, &[(space, "display")]);
        let workspace = ws(&engine, space, 0);
        engine.switch_workspace_layout_mode(&store, space, workspace, mode);
        open(&mut engine, &mut store, workspace, first);
        open(&mut engine, &mut store, workspace, saved);
        let expected = tree(&engine, workspace)
            .into_iter()
            .map(|window| if window == saved { restarted } else { window })
            .collect::<Vec<_>>();
        let checkpoint = engine.serialize_to_string(&store);
        let (mut engine, mut store) = boot(&settings, &checkpoint);
        let displays = [(space, "display")];
        resolve(&mut engine, &mut store, &displays, &[("display", &[space])]);
        let screen = CGRect::new(CGPoint::ZERO, CGSize::new(1200.0, 800.0));
        let frames = |engine: &mut LayoutEngine| {
            engine.calculate_layout(space, screen, &Default::default(), Default::default())
        };
        assert!(frames(&mut engine).is_empty(), "{mode:?}");

        let mut live = live_state(saved);
        live.info.sys_id = live_state(restarted).info.sys_id;
        live.info.is_minimized = true;
        let fingerprint = WindowFingerprint::of(restarted, &live);
        store.insert_window(restarted, live);
        assert!(observe(&mut engine, &mut store, space, restarted, &fingerprint));
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, restarted));
        assert_eq!(tree(&engine, workspace), expected, "{mode:?}");
        assert!(frames(&mut engine).is_empty(), "{mode:?}");
        assert!(!engine.workspaces[workspace].layout_system.window_participates(restarted));

        assert_eq!(
            engine.discard_unmatched_candidates_for_app(first.pid, None, &[space]),
            1
        );
        assert_eq!(tree(&engine, workspace), [restarted], "{mode:?}");

        store.window_mut(restarted).unwrap().info.is_minimized = false;
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, restarted));
        assert!(engine.workspaces[workspace].layout_system.window_participates(restarted));
        assert_eq!(frames(&mut engine)[0].0, restarted, "{mode:?}");
    }
}

#[test]
fn scrolling_checkpoint_preserves_selection_and_viewport_through_readmission() {
    let settings = VirtualWorkspaceSettings::default();
    let space = SpaceId::new(900);
    let windows = [win(7, 1), win(8, 2), win(9, 3)];
    let selected = windows[2];
    let (mut engine, mut store) = fresh(&settings, &[(space, "display")]);
    let workspace = ws(&engine, space, 0);
    engine.switch_workspace_layout_mode(&store, space, workspace, LayoutMode::Scrolling);
    for window in windows {
        open(&mut engine, &mut store, workspace, window);
    }
    let layout = engine.workspaces[workspace].active_layout().unwrap();
    let screen = CGRect::new(CGPoint::ZERO, CGSize::new(1200.0, 800.0));
    let frames = |engine: &mut LayoutEngine| {
        engine.calculate_layout(space, screen, &Default::default(), Default::default())
    };
    let _ = frames(&mut engine);
    engine.workspaces[workspace]
        .layout_system
        .focus(layout, Focus::Select(selected))
        .handled;
    let expected = frames(&mut engine);
    assert_ne!(expected[0].1.origin.x, screen.origin.x);
    let checkpoint = engine.serialize_to_string(&store);

    for minimize_selection in [false, true] {
        store.window_mut(selected).unwrap().info.is_minimized = minimize_selection;
        restore(
            &mut engine,
            &mut store,
            &checkpoint,
            RestoreScope::Space,
            space,
            RestoreSource::CurrentSpace,
        )
        .unwrap();
        assert_eq!(tree(&engine, workspace), windows);
        if minimize_selection {
            let visible = frames(&mut engine);
            assert_eq!(
                visible.iter().map(|&(window, _)| window).collect::<Vec<_>>(),
                windows[..2]
            );
            assert!(visible.iter().any(|(_, frame)| frame.origin.x >= screen.origin.x
                && frame.origin.x < screen.max().x - 1.0));
            store.window_mut(selected).unwrap().info.is_minimized = false;
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, selected));
        }
        assert_eq!(
            engine.workspaces[workspace].layout_system.selected_window(layout),
            Some(selected)
        );
        assert_eq!(frames(&mut engine), expected);
    }
}

#[test]
fn a_file_with_a_removed_layout_is_dropped_and_a_fresh_bsp_layout_starts() {
    assert_rejected(LEGACY_V2, "removed stack layout");
    let settings = VirtualWorkspaceSettings::default();
    let good = session(&settings, &[(SpaceId::new(900), "x", &[win(7, 1)])]);
    LayoutEngine::deserialize_from_str(&good).unwrap();
    for removed in ["traditional", "floating"] {
        let file = good.replacen("layout_mode:bsp", &format!("layout_mode:{removed}"), 1);
        assert_ne!(file, good);
        assert_rejected(&file, &format!("removed {removed} layout"));
    }
    // Files older than layout_system tags named the system with `kind`.
    for removed in ["traditional", "stack"] {
        let legacy = format!("(kind:\"{removed}\",tiles:())");
        assert_eq!(super::snapshot::removed_layout(&legacy), Some(removed));
    }
    // A window title that names a removed layout is not a layout.
    let titled = good.replacen("title:Some(\"", "title:Some(\"layout_mode:stack ", 1);
    assert_ne!(titled, good);
    LayoutEngine::deserialize_from_str(&titled).unwrap();

    // Without a file Rift starts the way it does on first launch: bsp, not floating.
    let space = SpaceId::new(900);
    let (engine, _) = fresh(&settings, &[(space, "x")]);
    let (workspace, _) = engine.workspaces.active_layout_for_space(space).unwrap();
    assert_eq!(engine.workspaces[workspace].layout_mode, LayoutMode::Bsp);
    assert!(!engine.workspaces[workspace].floating);
}

// Restoring and describing a saved session, used to compare a file written before the layout
// cut with what that version restored from it.

/// The ten windows of the session: (pid, idx, title, bundle id). Titles and bundle ids name the
/// removed layouts in every shape the removed-layout scanner looks for.
const SESSION_WINDOWS: [(pid_t, u32, &str, &str); 10] = [
    (7, 1, "traditional", "com.traditional.Stack"),
    (7, 2, "Stack", "com.traditional.Stack"),
    (7, 3, "Floating", "com.traditional.Stack"),
    (
        7,
        4,
        "layout_mode:stack layout_system:traditional( (kind:\"stack\", \\\" \\",
        "com.traditional.Stack",
    ),
    (8, 5, "My Traditional Notes", "org.Floating.app"),
    (8, 6, "Stack Overflow - layout_mode:floating", "org.Floating.app"),
    (8, 7, "(kind:\"traditional\",tiles:())", "org.Floating.app"),
    (9, 8, "floating", "stack"),
    (9, 9, "stack", "stack"),
    (9, 10, "layout_system:floating((x))", "stack"),
];

/// Start from `file` the way a launch does, let every saved window reappear, and describe what
/// each workspace then holds: its layout mode, its windows in tree order, its drawn tree, and
/// the frames the visible workspace is given.
fn restore_and_describe(file: &str) -> String {
    let settings = VirtualWorkspaceSettings::default();
    let space = SpaceId::new(900);
    let (mut engine, mut store) = boot(&settings, file);
    resolve(&mut engine, &mut store, &[(space, "display")], &[(
        "display",
        &[space],
    )]);
    for (pid, idx, title, bundle) in SESSION_WINDOWS {
        let window = win(pid, idx);
        let mut state = live_state(window);
        state.info.title = title.to_string();
        state.info.bundle_id = Some(bundle.to_string());
        let fingerprint = WindowFingerprint::of(window, &state);
        store.insert_window(window, state);
        assert!(
            observe(&mut engine, &mut store, space, window, &fingerprint),
            "saved window {window:?} was not matched"
        );
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, window));
    }
    let mut out = String::new();
    for (index, id) in engine.workspaces.workspace_ids(space).into_iter().enumerate() {
        let entry = &engine.workspaces[id];
        out += &format!("workspace {index} {:?} mode={}\n", entry.name, entry.layout_mode);
        out += &format!("  tree {:?}\n", tree(&engine, id));
        for layout in entry.layout_state.all_layouts() {
            out += &format!(
                "  drawn {}\n",
                entry.layout_system.draw_tree(layout).trim().replace('\n', " | ")
            );
        }
        let mut members = store.workspace_windows(id);
        members.sort();
        out += &format!("  members {members:?}\n");
    }
    for (pid, idx, _, _) in SESSION_WINDOWS {
        let window = win(pid, idx);
        if engine.is_window_floating(window) {
            let workspace = store.workspace_for_window(window).unwrap();
            out += &format!(
                "floating {window:?} at {:?}\n",
                engine.get_floating_position(workspace, window)
            );
        }
    }
    let screen = CGRect::new(CGPoint::ZERO, CGSize::new(1200.0, 800.0));
    let mut frames =
        engine.calculate_layout(space, screen, &Default::default(), Default::default());
    frames.sort_by_key(|(window, _)| *window);
    for (window, frame) in frames {
        out += &format!("frame {window:?} {frame:?}\n");
    }
    out
}

/// The fixture is a layout file written by Rift before the layout cut: four workspaces using bsp,
/// master_stack, scrolling and bsp, ten windows whose titles and bundle ids name the removed
/// layouts, one of them floating. The `.expected` file is what that version restored from it.
#[test]
fn a_file_from_before_the_cut_restores_its_kept_layouts_unchanged() {
    let file = include_str!("kept_layouts_session.ron");
    let expected = include_str!("kept_layouts_session.expected");
    for title in ["traditional", "Stack", "Floating", "layout_mode:stack"] {
        assert!(file.contains(title), "the fixture holds a window titled {title}");
    }
    assert_eq!(
        super::snapshot::removed_layout(file),
        None,
        "titles and bundle ids are not layouts"
    );
    assert_eq!(restore_and_describe(file), expected);
}

/// A floating workspace holds three windows; a save_layout file of that workspace, taken when it
/// was tiled with two of them, is restored into it. The file turns the flag off, so the third
/// window, which only floated because of the flag, tiles with the others, as it did when floating
/// was a layout.
#[test]
fn restoring_a_tiled_file_into_a_floating_workspace_tiles_every_window() {
    let settings = VirtualWorkspaceSettings::default();
    let space = SpaceId::new(900);
    let (w1, w2, w3) = (win(7, 1), win(7, 2), win(7, 3));
    let tiled_file = session(&settings, &[(space, "x", &[w1, w2])]);
    let (mut engine, mut store) = fresh(&settings, &[(space, "x")]);
    let id = ws(&engine, space, 0);
    for window in [w1, w2, w3] {
        open(&mut engine, &mut store, id, window);
    }
    assert!(engine.set_workspace_floating(&store, id, true));
    restore(
        &mut engine,
        &mut store,
        &tiled_file,
        RestoreScope::Workspace,
        space,
        RestoreSource::SavedActiveSpace,
    )
    .unwrap();
    assert!(!engine.workspaces[id].floating, "the file's workspace was tiled");
    assert!(
        !engine.is_window_floating(w3),
        "the window that floated only because of the flag still floats"
    );
    assert_eq!(tree(&engine, id), [w1, w2, w3]);
}

/// The left display's workspace floats; window 1 floats there only for the flag, at a frame of
/// its own. macOS moves it to the right display's tiled workspace, where it tiles, and it does
/// the same after a restart from the saved file.
#[test]
fn after_a_restart_a_window_floating_for_the_flag_still_tiles_on_a_native_move() {
    let settings = VirtualWorkspaceSettings::default();
    let (left, right) = (SpaceId::new(900), SpaceId::new(901));
    let displays = [(left, "left"), (right, "right")];
    let (w1, w2) = (win(7, 1), win(8, 2));
    // A floating window is saved as one only with a remembered frame.
    let frame = CGRect::new(CGPoint::new(100.0, 100.0), CGSize::new(500.0, 400.0));
    // The engine calls of Reactor::reassign_window_to_authoritative_space.
    let native_move = |engine: &mut LayoutEngine, store: &mut WindowStore| {
        let destination = ws(engine, right, 0);
        let _ = engine.handle_event(store, LayoutEvent::WindowRemovedPreserveFloating(w1));
        assert!(engine.workspaces.assign_window_to_workspace(store, right, w1, destination));
        let _ = engine.handle_event(store, LayoutEvent::WindowAdded(right, w1));
        (engine.is_window_floating(w1), tree(engine, destination))
    };
    let session = || {
        let (mut engine, mut store) = fresh(&settings, &displays);
        let floating = ws(&engine, left, 0);
        assert!(engine.set_workspace_floating(&store, floating, true));
        let tiled = ws(&engine, right, 0);
        open(&mut engine, &mut store, floating, w1);
        open(&mut engine, &mut store, tiled, w2);
        engine.store_floating_position(floating, w1, frame);
        assert!(engine.is_window_floating(w1) && !engine.is_window_floating(w2));
        (engine, store)
    };

    let (mut engine, mut store) = session();
    assert_eq!(
        native_move(&mut engine, &mut store),
        (false, vec![w2, w1]),
        "without a restart the window tiles"
    );

    let (engine, store) = session();
    let checkpoint = engine.serialize_to_string(&store);
    let (mut engine, mut store) = boot(&settings, &checkpoint);
    resolve(&mut engine, &mut store, &displays, &[
        ("left", &[left]),
        ("right", &[right]),
    ]);
    for (space, window) in [(left, w1), (right, w2)] {
        let live = live_state(window);
        let fingerprint = WindowFingerprint::of(window, &live);
        store.insert_window(window, live);
        assert!(observe(&mut engine, &mut store, space, window, &fingerprint));
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, window));
    }
    let floating = ws(&engine, left, 0);
    assert!(engine.workspaces[floating].floating && engine.is_window_floating(w1));
    assert_eq!(tree(&engine, ws(&engine, right, 0)), [w2]);

    let (still_floating, tiles) = native_move(&mut engine, &mut store);
    assert!(
        !still_floating && tiles == [w2, w1],
        "after a restart, window 1 (floating only for its workspace's flag) was moved by macOS \
         to a tiled workspace and still floats there: floating={still_floating}, that \
         workspace's tiles are {tiles:?}"
    );
}

#[cfg(test)]
mod floating_records_and_shown_windows {
    use objc2_core_foundation::{CGRect, CGSize};

    use super::super::*;
    use crate::common::config::*;
    use crate::layout_engine::engine::hidden_floating_workspace_tests::{
        live_state, live_state_titled, open_with_app_rule, rect,
    };
    use crate::layout_engine::{Direction, LayoutCommand, LayoutEvent, ResolvedWindow};

    #[test]
    fn restore_layout_keeps_the_hand_record_for_the_same_window_id() {
        let settings = VirtualWorkspaceSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_hand = WindowId::new(8, 3);
        let dir = tempfile::tempdir().unwrap();
        let saved_file = dir.path().join("hand_float.ron");

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_r, true));

        st.insert_window(w_hand, live_state(w_hand, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w_hand));
        eng.save_current_layout(saved_file.clone(), &st, Some(left)).unwrap();

        // Tile w_hand, then restore the saved layout where w_hand was floated by hand.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_hand));

        eng.restore_layout(
            saved_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: left,
                source: RestoreSource::SavedActiveSpace,
            },
            &[left, right],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();
        assert!(eng.is_window_floating(w_hand));

        // Park on floating `right` without laying out there, then return to tiled `left`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_hand, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        assert!(
            eng.is_window_floating(w_hand),
            "restore_layout dropped by_hand (floated_by_hand={}), so hand float tiled on return from parked floating desktop",
            eng.floating.floated_by_hand(w_hand)
        );
    }

    #[test]
    fn an_older_file_keeps_a_hand_float_on_a_tiled_workspace_restoring_the_saved_space() {
        let settings = VirtualWorkspaceSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_hand = WindowId::new(8, 3);
        let dir = tempfile::tempdir().unwrap();
        let saved_file = dir.path().join("hand_float.ron");

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_r, true));

        st.insert_window(w_hand, live_state(w_hand, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w_hand));
        eng.save_current_layout(saved_file.clone(), &st, Some(left)).unwrap();

        // A file written before the reasons were saved.
        let text = std::fs::read_to_string(&saved_file).unwrap();
        let older = text
            .replace(",reasons_saved:true", "")
            .replace(&format!("by_hand:[{}]", ron::to_string(&w_hand).unwrap()), "");
        assert_ne!(older, text, "{text}");
        std::fs::write(&saved_file, &older).unwrap();
        // Tile w_hand, then restore the saved layout where w_hand was floated by hand.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_hand));

        eng.restore_layout(
            saved_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: left,
                source: RestoreSource::SavedActiveSpace,
            },
            &[left, right],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();
        assert!(eng.is_window_floating(w_hand));

        // Park on floating `right` without laying out there, then return to tiled `left`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_hand, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        assert!(
            eng.is_window_floating(w_hand),
            "restore_layout dropped by_hand (floated_by_hand={}), so hand float tiled on return from parked floating desktop",
            eng.floating.floated_by_hand(w_hand)
        );
    }

    #[test]
    fn restore_layout_keeps_the_hand_record_for_a_restarted_app() {
        let settings = VirtualWorkspaceSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_old = WindowId::new(8, 3);
        let w_new = WindowId::new(99, 1);
        let dir = tempfile::tempdir().unwrap();
        let saved_file = dir.path().join("hand_float_restarted.ron");

        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
            );
            let ws_l = eng.workspaces.active_workspace(left).unwrap();
            st.insert_window(
                w_old,
                live_state_titled(Some("com.example.Notes"), "MyNotes", 5001),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, left, w_old, ws_l);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_old));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_old));
            let _ = eng.handle_command(
                &mut st,
                Some(left),
                &[left, right],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
            eng.save_current_layout(saved_file.clone(), &st, Some(left)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_r, true));

        // Restarted Notes has a new WindowId and is already floated by hand.
        st.insert_window(
            w_new,
            live_state_titled(Some("com.example.Notes"), "MyNotes", 6002),
        );
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_new, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_new));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_new));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w_new));

        let rep = eng
            .restore_layout(
                saved_file,
                RestoreRequest {
                    scope: RestoreScope::Workspace,
                    active_space: left,
                    source: RestoreSource::SavedActiveSpace,
                },
                &[left, right],
                &mut st,
                &LayoutSettings::default(),
            )
            .unwrap();
        assert_eq!(rep.matched, 1);

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_new));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_new, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_new));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_new, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_new));
        assert!(
            eng.is_window_floating(w_new),
            "restore_layout wiped live by_hand on restarted app (floated_by_hand={})",
            eng.floating.floated_by_hand(w_new)
        );
    }

    #[test]
    fn a_reused_window_id_does_not_inherit_a_saved_hand_record() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let reused_id = WindowId::new(100, 1);

        // Session 1: Notes (pid 100, idx 1) floated by hand on tiled left.
        let checkpoint_1 = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
            );
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
            );
            let ws_l = eng.workspaces.active_workspace(left).unwrap();
            let ws_r = eng.workspaces.active_workspace(right).unwrap();
            assert!(eng.set_workspace_floating(&st, ws_r, true));
            st.insert_window(
                reused_id,
                live_state_titled(Some("com.example.Notes"), "Notes", 5001),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, left, reused_id, ws_l);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, reused_id));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, reused_id));
            let _ = eng.handle_command(
                &mut st,
                Some(left),
                &[left, right],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
            assert!(eng.floating.floated_by_hand(reused_id));
            eng.serialize_to_string(&st)
        };

        // Session 2: startup restore (awaiting_topology = true).
        let mut eng = LayoutEngine::deserialize_from_str(&checkpoint_1).unwrap();
        eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        eng.await_topology();
        let mut st = WindowStore::default();

        // While awaiting_topology, Calculator (app rule floating=true) opens with reused WindowId(100, 1).
        st.insert_window(
            reused_id,
            live_state_titled(Some("com.apple.Calculator"), "Calculator", 9999),
        );
        let effects = match eng
            .assign_window_with_app_info(
                &mut st,
                reused_id,
                left,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some("com.apple.Calculator"),
                    ..Default::default()
                },
                false,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("unexpected {other:?}"),
        };
        let info = st.window(reused_id).unwrap().layout_info(reused_id);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(left, ResolvedWindow { info, effects }),
        );
        assert!(st.rule_floating(reused_id) && eng.is_window_floating(reused_id));

        // Topology resolves: the saved Notes window is dropped, and its hand record with it.
        let mut inv = crate::common::collections::HashMap::default();
        inv.insert("disp-1".to_owned(), vec![left]);
        inv.insert("disp-2".to_owned(), vec![right]);
        eng.resolve_saved_spaces(
            &mut st,
            &[
                (left, "disp-1".to_owned(), CGSize::new(1440., 900.)),
                (right, "disp-2".to_owned(), CGSize::new(1440., 900.)),
            ],
            2,
            &inv,
        );

        // Save session 2: no hand record may reach layout.ron for Calculator.
        let checkpoint_2 = eng.serialize_to_string(&st);

        // Session 3: user removes Calculator's app rule and restarts.
        let no_rules = VirtualWorkspaceSettings::default();
        let mut eng3 = LayoutEngine::deserialize_from_str(&checkpoint_2).unwrap();
        eng3.finish_loading(&no_rules, &LayoutSettings::default()).unwrap();
        // Calculator's saved entry is its own: an app rule floated it, and no hand record came
        // from the saved Notes window that held the id before.
        let saved = &eng3.persistence.pending[&reused_id];
        assert!(
            !saved.by_hand && saved.by_rule,
            "Calculator's saved entry records by_hand={} by_rule={}",
            saved.by_hand,
            saved.by_rule
        );
        let mut st3 = WindowStore::default();
        let calc_live = live_state_titled(Some("com.apple.Calculator"), "Calculator", 9999);
        st3.insert_window(reused_id, calc_live);
        assert!(eng3.observe_window_for_persistence(
            &mut st3,
            left,
            reused_id,
            Some("Calculator"),
            CGSize::new(400., 300.),
            Some("com.apple.Calculator"),
            None,
        ));
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowAdded(left, reused_id));

        // Park Calculator on floating `right` and return to tiled `left`. Its rule is gone, so
        // it floats on by hand, as origin/main keeps a saved float floating (verify-9 blocker 17),
        // and session 2's engine never held a hand record for it.
        let ws_l = eng3.workspaces.active_workspace(left).unwrap();
        let ws_r = eng3.workspaces.active_workspace(right).unwrap();
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowRemovedPreserveFloating(reused_id));
        eng3.workspaces.assign_window_to_workspace(&mut st3, right, reused_id, ws_r);
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowRemovedPreserveFloating(reused_id));
        eng3.workspaces.assign_window_to_workspace(&mut st3, left, reused_id, ws_l);
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowAdded(left, reused_id));
        assert!(
            eng3.is_window_floating(reused_id) && !eng.floating.floated_by_hand(reused_id),
            "Calculator (app-rule float reusing saved Notes' WindowId) had by_hand={} in session 2; session 3 floating={}",
            eng.floating.floated_by_hand(reused_id),
            eng3.is_window_floating(reused_id)
        );
    }

    #[test]
    fn a_window_dropped_with_its_space_at_startup_leaves_no_hand_record() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (s1, s2) = (SpaceId::new(900), SpaceId::new(901));
        let w_gone = WindowId::new(100, 1);

        let checkpoint = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[s1, s2], 2, |_| None);
            let _ =
                eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, CGSize::new(1440., 900.)));
            let _ =
                eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s2, CGSize::new(1440., 900.)));
            let ws2 = eng.workspaces.active_workspace(s2).unwrap();
            st.insert_window(
                w_gone,
                live_state_titled(Some("com.example.Notes"), "Notes", 5001),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, s2, w_gone, ws2);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w_gone));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s2, w_gone));
            let _ = eng.handle_command(
                &mut st,
                Some(s2),
                &[s1, s2],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
            eng.serialize_to_string(&st)
        };

        let mut eng = LayoutEngine::deserialize_from_str(&checkpoint).unwrap();
        eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        eng.await_topology();
        let mut st = WindowStore::default();

        // Only s1 exists now; s2 is dropped via forget_workspace -> forget_persisted_workspace.
        let mut inv = crate::common::collections::HashMap::default();
        inv.insert("disp-1".to_owned(), vec![s1]);
        eng.resolve_saved_spaces(
            &mut st,
            &[(s1, "disp-1".to_owned(), CGSize::new(1440., 900.))],
            1,
            &inv,
        );

        // Later, Calculator opens on s1 reusing WindowId(100, 1).
        open_with_app_rule(&mut eng, &mut st, s1, w_gone, "com.apple.Calculator");
        let saved_again = eng.serialize_to_string(&st);
        assert!(
            !eng.floating.floated_by_hand(w_gone) && !saved_again.contains("by_hand"),
            "dropping gone space s2 left zombie by_hand for {:?}, contaminating a later app-rule float and writing by_hand into saved layout",
            w_gone
        );
    }

    #[test]
    fn a_window_restore_layout_drops_leaves_no_hand_record() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let space = SpaceId::new(900);
        let w_pending = WindowId::new(100, 1);
        let dir = tempfile::tempdir().unwrap();
        let empty_file = dir.path().join("empty.ron");

        let checkpoint = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            eng.save_current_layout(empty_file.clone(), &st, Some(space)).unwrap();

            let ws0 = eng.workspaces.active_workspace(space).unwrap();
            st.insert_window(
                w_pending,
                live_state_titled(Some("com.example.Notes"), "Notes", 5001),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, space, w_pending, ws0);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w_pending));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w_pending));
            let _ = eng.handle_command(
                &mut st,
                Some(space),
                &[space],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
            eng.serialize_to_string(&st)
        };

        let mut eng = LayoutEngine::deserialize_from_str(&checkpoint).unwrap();
        eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st = WindowStore::default();

        // Replace ws0 while w_pending is still pending there.
        eng.restore_layout(
            empty_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: space,
                source: RestoreSource::SavedActiveSpace,
            },
            &[space],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();

        open_with_app_rule(&mut eng, &mut st, space, w_pending, "com.apple.Calculator");
        let saved_again = eng.serialize_to_string(&st);
        assert!(
            !eng.floating.floated_by_hand(w_pending) && !saved_again.contains("by_hand"),
            "restore_layout dropped pending candidate via pending.retain without clearing by_hand, contaminating a later app-rule float"
        );
    }

    #[test]
    fn transfer_workspace_does_not_show_a_hidden_workspaces_floats() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::Global;
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );

        let ws_right_active = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_right_active, true));

        let w_right = WindowId::new(1, 1);
        st.insert_window(w_right, live_state(w_right, Some("com.example.App")));
        eng.workspaces
            .assign_window_to_workspace(&mut st, right, w_right, ws_right_active);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_right));
        assert!(eng.floating_shown(&st, right, w_right));

        // Move left's active workspace onto right: ws_right_active becomes hidden on right.
        let _ = eng.move_active_workspace_to_space(&mut st, left, right, CGSize::new(1440., 900.));
        assert_ne!(eng.workspaces.active_workspace(right), Some(ws_right_active));
        assert!(
            !eng.floating_shown(&st, right, w_right)
                && eng.projected_space_in(&st, ws_right_active, w_right).is_none(),
            "transfer_workspace left now-hidden floating workspace's window active on target space: floating_shown={}, projected={:?}",
            eng.floating_shown(&st, right, w_right),
            eng.projected_space_in(&st, ws_right_active, w_right)
        );
    }

    #[test]
    fn transfer_workspace_shows_the_floats_it_brings_into_view() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::Global;
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );

        let ws_left_active = eng.workspaces.active_workspace(left).unwrap();
        let ws_left_hidden = eng
            .workspaces
            .workspace_ids(left)
            .into_iter()
            .find(|&id| id != ws_left_active)
            .unwrap();
        assert!(eng.set_workspace_floating(&st, ws_left_hidden, true));

        let (w_a, w_b) = (WindowId::new(1, 2), WindowId::new(1, 3));
        let mut sa = live_state(w_a, Some("com.example.App"));
        sa.frame_monotonic = rect(100., 200., 300., 300.);
        let mut sb = live_state(w_b, Some("com.example.App"));
        sb.frame_monotonic = rect(800., 200., 300., 300.);
        st.insert_window(w_a, sa);
        st.insert_window(w_b, sb);
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_a, ws_left_hidden);
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_b, ws_left_hidden);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_a));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_b));
        eng.store_floating_position(ws_left_hidden, w_a, rect(100., 200., 300., 300.));
        eng.store_floating_position(ws_left_hidden, w_b, rect(800., 200., 300., 300.));

        // Move active workspace ws_left_active off left: ws_left_hidden becomes active on left.
        let _ = eng.move_active_workspace_to_space(&mut st, left, right, CGSize::new(1440., 900.));
        assert_eq!(eng.workspaces.active_workspace(left), Some(ws_left_hidden));

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_a));
        let frames: crate::common::collections::HashMap<SpaceId, CGRect> = [
            (left, rect(0., 0., 1440., 900.)),
            (right, rect(1440., 0., 1440., 900.)),
        ]
        .into_iter()
        .collect();
        let resp = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveFocus(Direction::Right),
        );
        assert_eq!(
            resp.focus_window,
            Some(w_b),
            "MoveFocus(Right) from w_a on newly-shown floating workspace returned {:?} (is_active: a={}, b={})",
            resp.focus_window,
            eng.floating_shown(&st, left, w_a),
            eng.floating_shown(&st, left, w_b),
        );
    }

    #[test]
    fn transfer_workspace_does_not_show_a_minimized_float() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::Global;
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );

        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_l, true));
        let w_min = WindowId::new(1, 1);
        st.insert_window(w_min, live_state(w_min, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_min, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_min));
        st.window_mut(w_min).unwrap().info.is_minimized = true;
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_min));
        assert!(!eng.floating_shown(&st, left, w_min));

        let _ = eng.move_active_workspace_to_space(&mut st, left, right, CGSize::new(1440., 900.));
        assert!(
            !eng.floating_shown(&st, right, w_min),
            "transfer_workspace marked minimized floating window active on target space"
        );
    }

    #[test]
    fn restore_layout_hides_the_floats_of_the_workspace_it_switches_away_from() {
        let settings = VirtualWorkspaceSettings::default();
        let space = SpaceId::new(900);
        let (w0, w1) = (WindowId::new(7, 1), WindowId::new(7, 2));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("switch_active.ron");

        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            let ws = eng.workspaces.workspace_ids(space);
            assert!(eng.set_workspace_floating(&st, ws[0], true));
            for (w, wsid) in [(w0, ws[0]), (w1, ws[1])] {
                st.insert_window(w, live_state(w, Some("com.example.App")));
                eng.workspaces.assign_window_to_workspace(&mut st, space, w, wsid);
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            }
            let _ = eng.activate_workspace(&mut st, space, ws[1], None);
            eng.save_current_layout(file.clone(), &st, Some(space)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws = eng.workspaces.workspace_ids(space);
        assert!(eng.set_workspace_floating(&st, ws[0], true));
        for (w, wsid) in [(w0, ws[0]), (w1, ws[1])] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, wsid);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        }
        assert!(eng.floating_shown(&st, space, w0));

        eng.restore_layout(
            file,
            RestoreRequest {
                scope: RestoreScope::Space,
                active_space: space,
                source: RestoreSource::SavedActiveSpace,
            },
            &[space],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();

        assert_eq!(eng.workspaces.active_workspace(space), Some(ws[1]));
        assert!(
            !eng.floating_shown(&st, space, w0) && eng.projected_space_in(&st, ws[0], w0).is_none(),
            "restore_layout switched active workspace to ws1 but left w0 (on hidden ws0) active: floating_shown={}, projected={:?}",
            eng.floating_shown(&st, space, w0),
            eng.projected_space_in(&st, ws[0], w0)
        );
    }

    #[test]
    fn restore_layout_hides_a_float_it_moves_to_a_hidden_workspace() {
        let settings = VirtualWorkspaceSettings::default();
        let space = SpaceId::new(900);
        let w0 = WindowId::new(7, 1);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("move_to_hidden.ron");

        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            let ws = eng.workspaces.workspace_ids(space);
            assert!(eng.set_workspace_floating(&st, ws[0], true));
            assert!(eng.set_workspace_floating(&st, ws[1], true));
            st.insert_window(w0, live_state(w0, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w0, ws[1]);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w0));
            eng.save_current_layout(file.clone(), &st, Some(space)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws = eng.workspaces.workspace_ids(space);
        assert!(eng.set_workspace_floating(&st, ws[0], true));
        assert!(eng.set_workspace_floating(&st, ws[1], true));
        st.insert_window(w0, live_state(w0, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w0, ws[0]);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w0));
        assert!(eng.floating_shown(&st, space, w0));

        eng.restore_layout(
            file,
            RestoreRequest {
                scope: RestoreScope::Space,
                active_space: space,
                source: RestoreSource::SavedActiveSpace,
            },
            &[space],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();

        assert_eq!(st.workspace_for_window(w0), Some(ws[1]));
        assert_eq!(eng.workspaces.active_workspace(space), Some(ws[0]));
        assert!(
            !eng.floating_shown(&st, space, w0) && eng.projected_space_in(&st, ws[1], w0).is_none(),
            "restore_layout moved same-id w0 from active ws0 to hidden ws1 but left it active: floating_shown={}, projected={:?}",
            eng.floating_shown(&st, space, w0),
            eng.projected_space_in(&st, ws[1], w0)
        );
    }

    #[test]
    fn startup_settle_hides_a_float_it_moves_to_a_hidden_workspace() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let space = SpaceId::new(900);
        let w0 = WindowId::new(7, 1);

        let checkpoint = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            let ws = eng.workspaces.workspace_ids(space);
            assert!(eng.set_workspace_floating(&st, ws[1], true));
            st.insert_window(w0, live_state(w0, Some("com.apple.Calculator")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w0, ws[1]);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w0));
            eng.serialize_to_string(&st)
        };

        let mut eng = LayoutEngine::deserialize_from_str(&checkpoint).unwrap();
        eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        eng.await_topology();
        let mut st = WindowStore::default();
        let ws = eng.workspaces.workspace_ids(space);
        open_with_app_rule(&mut eng, &mut st, space, w0, "com.apple.Calculator");
        assert_eq!(st.workspace_for_window(w0), Some(ws[0]));
        assert!(eng.floating_shown(&st, space, w0));

        let mut inv = crate::common::collections::HashMap::default();
        inv.insert("disp-1".to_owned(), vec![space]);
        eng.resolve_saved_spaces(
            &mut st,
            &[(space, "disp-1".to_owned(), CGSize::new(1440., 900.))],
            1,
            &inv,
        );

        assert_eq!(st.workspace_for_window(w0), Some(ws[1]));
        assert_eq!(eng.workspaces.active_workspace(space), Some(ws[0]));
        assert!(
            !eng.floating_shown(&st, space, w0) && eng.projected_space_in(&st, ws[1], w0).is_none(),
            "settle_awaited_windows moved same-id w0 to hidden ws1 but left it active: floating_shown={}, projected={:?}",
            eng.floating_shown(&st, space, w0),
            eng.projected_space_in(&st, ws[1], w0)
        );
    }

    #[test]
    fn remap_space_shows_only_the_shown_workspaces_floats() {
        let settings = VirtualWorkspaceSettings::default();
        let (old_space, new_space) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[old_space, new_space], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(old_space, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(new_space, CGSize::new(1440., 900.)),
        );

        let old_ws = eng.workspaces.workspace_ids(old_space);
        let new_ws = eng.workspaces.workspace_ids(new_space);
        for &wsid in &[old_ws[0], old_ws[1], new_ws[0], new_ws[1]] {
            assert!(eng.set_workspace_floating(&st, wsid, true));
        }
        let _ = eng.activate_workspace(&mut st, new_space, new_ws[1], None);

        let (w_old, w_new0, w_new1) =
            (WindowId::new(1, 1), WindowId::new(1, 2), WindowId::new(1, 3));
        for (w, sp, wsid) in [
            (w_old, old_space, old_ws[0]),
            (w_new0, new_space, new_ws[0]),
            (w_new1, new_space, new_ws[1]),
        ] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, sp, w, wsid);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(sp, w));
        }
        assert!(eng.floating_shown(&st, old_space, w_old));
        assert!(!eng.floating_shown(&st, new_space, w_new0));
        assert!(eng.floating_shown(&st, new_space, w_new1));

        eng.remap_space(&mut st, old_space, new_space);

        assert_eq!(eng.workspaces.active_workspace(new_space), Some(old_ws[0]));
        assert_eq!(st.workspace_for_window(w_new0), Some(old_ws[0]));
        assert_eq!(st.workspace_for_window(w_new1), Some(old_ws[1]));
        assert!(
            !eng.floating_shown(&st, new_space, w_new1)
                && eng.floating_shown(&st, new_space, w_new0),
            "remap_space left hidden w_new1 active={} and shown w_new0 active={}",
            eng.floating_shown(&st, new_space, w_new1),
            eng.floating_shown(&st, new_space, w_new0)
        );
    }

    #[test]
    fn a_hand_tiled_app_rule_window_takes_no_focus_on_reload_or_rediscovery() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            focus: true,
            ..Default::default()
        });
        let space = SpaceId::new(1);
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws = eng.workspaces.workspace_ids(space);

        let w_calc = WindowId::new(1, 1);
        let w_other = WindowId::new(2, 1);
        open_with_app_rule(&mut eng, &mut st, space, w_calc, "com.apple.Calculator");
        assert!(eng.is_window_floating(w_calc));

        // User tiles Calculator by hand, then switches to ws1 to work in w_other.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w_calc));
        let _ = eng.handle_command(
            &mut st,
            Some(space),
            &[space],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_calc));

        st.insert_window(w_other, live_state(w_other, Some("com.example.Editor")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w_other, ws[1]);
        let _ = eng.activate_workspace(&mut st, space, ws[1], Some(w_other));
        assert_eq!(eng.workspaces.active_workspace(space), Some(ws[1]));

        // An unrelated config reload or app rediscovery evaluates the rules, unchanged.
        let effects = match eng
            .assign_window_with_app_info(
                &mut st,
                w_calc,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some("com.apple.Calculator"),
                    ..Default::default()
                },
                false,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("unexpected {other:?}"),
        };
        let info = st.window(w_calc).unwrap().layout_info(w_calc);
        let outcome = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );

        assert!(
            outcome.app_rules.workspace_focus.is_none() && outcome.response.focus_window.is_none(),
            "hand-tiled app-rule window stole focus / yanked workspace on reload/rediscovery without any rule change: workspace_focus={:?}, focus_window={:?}",
            outcome.app_rules.workspace_focus,
            outcome.response.focus_window
        );
    }

    #[test]
    fn a_hand_tiled_app_rule_window_takes_no_focus_on_a_title_change() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.reapply_app_rules_on_title_change = true;
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.example.Chat".into()),
            title_substring: Some("Chat".into()),
            floating: Some(true),
            focus: true,
            ..Default::default()
        });
        let space = SpaceId::new(1);
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws = eng.workspaces.workspace_ids(space);

        let w_chat = WindowId::new(1, 1);
        let w_other = WindowId::new(2, 1);
        st.insert_window(
            w_chat,
            live_state_titled(Some("com.example.Chat"), "Chat (1)", 10_001),
        );
        let effects = match eng
            .assign_window_with_app_info(
                &mut st,
                w_chat,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some("com.example.Chat"),
                    ..Default::default()
                },
                false,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("unexpected {other:?}"),
        };
        let info = st.window(w_chat).unwrap().layout_info(w_chat);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
        assert!(eng.is_window_floating(w_chat));

        // User tiles Chat by hand and focuses Editor.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w_chat));
        let _ = eng.handle_command(
            &mut st,
            Some(space),
            &[space],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_chat));
        st.insert_window(w_other, live_state(w_other, Some("com.example.Editor")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w_other, ws[0]);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w_other));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w_other));

        // Title updates ("Chat (1)" -> "Chat (2)"), still matching the same rule.
        st.window_mut(w_chat).unwrap().info.title = "Chat (2)".into();
        let effects = match eng
            .assign_window_with_app_info(
                &mut st,
                w_chat,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some("com.example.Chat"),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("unexpected {other:?}"),
        };
        let info = st.window(w_chat).unwrap().layout_info(w_chat);
        let outcome = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
        assert!(
            outcome.response.focus_window.is_none(),
            "title change on hand-tiled app-rule window stole focus from w_other: focus_window={:?}",
            outcome.response.focus_window
        );
    }

    #[test]
    fn an_app_rule_float_tiled_by_the_flag_going_off_tiles_on_a_native_move() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();

        assert!(eng.set_workspace_floating(&st, ws_l, true));
        let w_calc = WindowId::new(9, 1);
        open_with_app_rule(&mut eng, &mut st, left, w_calc, "com.apple.Calculator");

        // Turn floating OFF (tiles every window), then back ON.
        assert!(eng.set_workspace_floating(&st, ws_l, false));
        assert!(!eng.is_window_floating(w_calc));
        assert!(eng.set_workspace_floating(&st, ws_l, true));

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_calc));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_calc, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_calc));
        assert!(
            !eng.is_window_floating(w_calc),
            "app-rule float tiled by set_workspace_floating(false) still floated on a native move to a tiled space (floated_by_rule={})",
            eng.floating.floated_by_rule(w_calc)
        );
    }

    #[test]
    fn an_app_rule_float_tiled_by_hand_then_floated_by_a_flag_tiles_on_a_native_move() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.workspace_ids(left);
        let ws_r = eng.workspaces.active_workspace(right).unwrap();

        assert!(eng.set_workspace_floating(&st, ws_l[0], true));
        let w_calc = WindowId::new(9, 1);
        open_with_app_rule(&mut eng, &mut st, left, w_calc, "com.apple.Calculator");

        // Move w_calc from floating ws_l[0] to tiled ws_l[1]: it floats on for its rule, as a
        // drop or native move keeps it. Tiling it by hand there clears
        // the rule reason.
        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            left,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(1),
                follow: true,
                window_id: Some(w_calc.idx.get()),
            },
        );
        assert!(eng.is_window_floating(w_calc) && eng.floating.floated_by_rule(w_calc));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_calc));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_calc));

        assert!(eng.set_workspace_floating(&st, ws_l[1], true));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_calc));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_calc, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_calc));
        assert!(
            !eng.is_window_floating(w_calc),
            "app-rule float tiled by hand, then floated by a workspace flag, still floats on a tiled workspace (floated_by_rule={})",
            eng.floating.floated_by_rule(w_calc)
        );
    }

    /// A rule float tiled by hand loses its rule reason; restoring a layout saved while it
    /// floated brings the reason back, from a file that records it and from one written before
    /// the reason was saved alike. After a restart without the rule the window floats for no rule.
    #[test]
    fn a_restored_rule_float_floats_for_its_rule_while_the_rule_lasts() {
        let mut with_rule = VirtualWorkspaceSettings::default();
        with_rule.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let calculator = WindowId::new(9, 1);
        let dir = tempfile::tempdir().unwrap();
        let mut eng = LayoutEngine::new(&with_rule, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        for space in [left, right] {
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
        }
        open_with_app_rule(&mut eng, &mut st, left, calculator, "com.apple.Calculator");
        assert!(eng.floating.floated_by_rule(calculator));
        let saved = eng.serialize_to_string(&st);
        let legacy = saved.replace(",reasons_saved:true", "").replace(
            &format!("by_rule:[{}]", ron::to_string(&calculator).unwrap()),
            "",
        );
        assert_ne!(legacy, saved, "the saved file records the rule reason: {saved}");

        for (name, text) in [
            ("a file with the reason", &saved),
            ("an older file", &legacy),
        ] {
            let path = dir.path().join("layout.ron");
            std::fs::write(&path, text).unwrap();
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, calculator));
            let _ = eng.handle_command(
                &mut st,
                Some(left),
                &[left, right],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
            assert!(
                !eng.is_window_floating(calculator) && !eng.floating.floated_by_rule(calculator)
            );
            let _ = eng.restore_layout(
                path,
                RestoreRequest {
                    scope: RestoreScope::Space,
                    active_space: left,
                    source: RestoreSource::CurrentSpace,
                },
                &[left, right],
                &mut st,
                &LayoutSettings::default(),
            );
            assert!(
                eng.is_window_floating(calculator) && eng.floating.floated_by_rule(calculator),
                "restoring {name}: floating={} floated_by_rule={}",
                eng.is_window_floating(calculator),
                eng.floating.floated_by_rule(calculator)
            );
        }

        let mut eng = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
            .unwrap();
        let mut st = WindowStore::default();
        open_with_app_rule(&mut eng, &mut st, left, calculator, "com.apple.Calculator");
        assert!(eng.is_window_floating(calculator) && !eng.floating.floated_by_rule(calculator));
    }

    /// Tiling a window by hand is saved and loaded, and outranks the rule that floats it until
    /// the user floats the window again.
    #[test]
    fn a_window_tiled_by_hand_stays_tiled_after_a_restart() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let space = SpaceId::new(900);
        let calculator = WindowId::new(9, 1);
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let toggle = |eng: &mut LayoutEngine, st: &mut WindowStore| {
            let _ = eng.handle_event(st, LayoutEvent::WindowFocused(space, calculator));
            let _ = eng.handle_command(
                st,
                Some(space),
                &[space],
                &Default::default(),
                LayoutCommand::ToggleWindowFloating,
            );
        };
        open_with_app_rule(&mut eng, &mut st, space, calculator, "com.apple.Calculator");
        assert!(eng.is_window_floating(calculator));
        toggle(&mut eng, &mut st);
        for _ in 0..2 {
            let saved = eng.serialize_to_string(&st);
            assert!(saved.contains("hand_tiled"), "{saved}");
            eng = LayoutEngine::deserialize_from_str(&saved).unwrap();
            eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
            // Saved again before the app is back, the choice is still there.
            let pending = eng.serialize_to_string(&WindowStore::default());
            assert!(pending.contains("hand_tiled"), "{pending}");
            st = WindowStore::default();
            for _ in 0..2 {
                open_with_app_rule(&mut eng, &mut st, space, calculator, "com.apple.Calculator");
                assert!(!eng.is_window_floating(calculator));
            }
        }
        toggle(&mut eng, &mut st);
        open_with_app_rule(&mut eng, &mut st, space, calculator, "com.apple.Calculator");
        assert!(eng.is_window_floating(calculator));
        assert!(!eng.serialize_to_string(&st).contains("hand_tiled"));

        // A window that takes the id of a closed one starts without its choice.
        toggle(&mut eng, &mut st);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(calculator));
        st.remove_window(calculator);
        open_with_app_rule(&mut eng, &mut st, space, calculator, "com.apple.Calculator");
        assert!(eng.is_window_floating(calculator));
    }

    /// Random journeys through everything that changes why or where a window floats: opening
    /// (reusing closed window ids), closing, floating by hand, the workspace flag, switching and
    /// moving workspaces, macOS moving windows, minimising, re-applying app rules, saving and
    /// restoring the layout, and directional focus across two displays. After every step the
    /// floating state must mean what it says, and focus must never land on a hidden window,
    /// cross onto a display that shows only hand floats, or leave no way back.
    mod journeys {
        use super::*;
        use crate::common::collections::HashMap;

        const DIRECTIONS: [Direction; 4] = [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ];

        const RULE_APP: &str = "com.apple.Calculator";
        const OTHER_APP: &str = "com.example.App";

        struct Rng(u64);

        impl Rng {
            fn below(&mut self, n: usize) -> usize {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                (self.0 % n as u64) as usize
            }
        }

        struct Journey {
            eng: LayoutEngine,
            st: WindowStore,
            spaces: Vec<SpaceId>,
            frames: HashMap<SpaceId, CGRect>,
            global: bool,
            alive: Vec<WindowId>,
            closed: Vec<WindowId>,
            minimized: Vec<WindowId>,
            next: u32,
            dir: tempfile::TempDir,
            steps: Vec<String>,
        }

        impl Journey {
            fn new(global: bool) -> Self {
                let mut settings = VirtualWorkspaceSettings::default();
                if global {
                    settings.mode = WorkspaceMode::Global;
                }
                settings.app_rules.push(AppWorkspaceRule {
                    app_id: Some(RULE_APP.into()),
                    floating: Some(true),
                    ..Default::default()
                });
                let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
                let mut st = WindowStore::default();
                let spaces = vec![SpaceId::new(1), SpaceId::new(2)];
                eng.workspaces.ensure_visible_spaces(&spaces, 2, |_| None);
                let mut frames = HashMap::default();
                for (index, &space) in spaces.iter().enumerate() {
                    let _ = eng.handle_event(
                        &mut st,
                        LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
                    );
                    frames.insert(space, rect(1440. * index as f64, 0., 1440., 900.));
                }
                Self {
                    eng,
                    st,
                    spaces,
                    frames,
                    global,
                    alive: vec![],
                    closed: vec![],
                    minimized: vec![],
                    next: 0,
                    dir: tempfile::tempdir().unwrap(),
                    steps: vec![],
                }
            }

            fn space_of(&self, window: WindowId) -> Option<SpaceId> {
                let workspace = self.st.workspace_for_window(window)?;
                Some(self.eng.workspaces.workspaces.get(workspace)?.space)
            }

            /// The window's workspace is the one its display shows, and it is not minimised.
            fn shown(&self, window: WindowId) -> bool {
                let Some(workspace) = self.st.workspace_for_window(window) else {
                    return false;
                };
                self.space_of(window).is_some_and(|space| {
                    self.eng.workspaces.active_workspace(space) == Some(workspace)
                }) && !self.minimized.contains(&window)
            }

            fn pick(&self, rng: &mut Rng, shown_only: bool) -> Option<WindowId> {
                let candidates: Vec<_> = self
                    .alive
                    .iter()
                    .copied()
                    .filter(|&window| {
                        !self.minimized.contains(&window) && (!shown_only || self.shown(window))
                    })
                    .collect();
                (!candidates.is_empty()).then(|| candidates[rng.below(candidates.len())])
            }

            fn workspaces(&self) -> Vec<VirtualWorkspaceId> {
                let mut all = vec![];
                for &space in &self.spaces {
                    for workspace in self.eng.workspaces.workspace_ids(space) {
                        if !all.contains(&workspace) {
                            all.push(workspace);
                        }
                    }
                }
                all
            }

            fn command(
                &mut self,
                space: SpaceId,
                command: LayoutCommand,
            ) -> crate::layout_engine::EventResponse {
                let (spaces, frames) = (self.spaces.clone(), self.frames.clone());
                self.eng.handle_command(&mut self.st, Some(space), &spaces, &frames, command)
            }

            fn focus(&mut self, window: WindowId) -> SpaceId {
                let space = self.space_of(window).unwrap();
                let _ =
                    self.eng.handle_event(&mut self.st, LayoutEvent::WindowFocused(space, window));
                space
            }

            /// What the reactor does when it discovers `window` on `space`, or rediscovers it
            /// where it is: evaluate the app rules, then report the window.
            fn reapply_rules(&mut self, window: WindowId, space: Option<SpaceId>) -> bool {
                let Some(space) = space.or_else(|| self.space_of(window)) else {
                    return false;
                };
                let app = if window.pid == 9 { RULE_APP } else { OTHER_APP };
                self.st.window_mut(window).unwrap().info.bundle_id = Some(app.into());
                let context = crate::model::WindowRuleContext {
                    app_bundle_id: Some(app),
                    ..Default::default()
                };
                if let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = self
                    .eng
                    .assign_window_with_app_info(&mut self.st, window, space, context, false)
                {
                    let info = self.st.window(window).unwrap().layout_info(window);
                    let _ = self.eng.handle_event(
                        &mut self.st,
                        LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
                    );
                    return true;
                }
                false
            }

            fn fail(&self, seed: u64, message: String) -> ! {
                panic!(
                    "seed {seed} ({} mode), after: {}\n{message}",
                    if self.global { "global" } else { "per-display" },
                    self.steps.join("; ")
                )
            }

            /// One random step. Returns whether it may legitimately change a window store
            /// rule mark (only evaluating app rules does).
            fn step(&mut self, rng: &mut Rng, seed: u64) -> bool {
                match rng.below(18) {
                    0 | 1 => {
                        let space = self.spaces[rng.below(2)];
                        let window = if !self.closed.is_empty() && rng.below(3) == 0 {
                            self.closed.remove(rng.below(self.closed.len()))
                        } else {
                            self.next += 1;
                            WindowId::new(if self.next % 3 == 0 { 9 } else { 1 }, self.next)
                        };
                        self.steps.push(format!("open {} on {}", window.idx, space.get()));
                        self.st.insert_window(window, live_state(window, None));
                        self.alive.push(window);
                        if !self.reapply_rules(window, Some(space)) {
                            // No workspace takes it: the window is not managed.
                            self.steps.push("(refused)".into());
                            self.st.remove_window(window);
                            self.alive.retain(|&w| w != window);
                            self.closed.push(window);
                        }
                        return true;
                    }
                    2 => {
                        if let Some(window) = self.pick(rng, false) {
                            self.steps.push(format!("close {}", window.idx));
                            let shown = self.floating_shown(window);
                            self.st.remove_window(window);
                            let changed = self
                                .eng
                                .handle_event(&mut self.st, LayoutEvent::WindowRemoved(window))
                                .response
                                .changed;
                            self.expect_changed(seed, shown, changed, "closing", window);
                            self.alive.retain(|&w| w != window);
                            self.closed.push(window);
                        }
                    }
                    3 | 4 => {
                        if let Some(window) = self.pick(rng, true) {
                            self.steps.push(format!("toggle floating {}", window.idx));
                            let space = self.focus(window);
                            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
                        }
                    }
                    5 => {
                        let workspaces = self.workspaces();
                        let workspace = workspaces[rng.below(workspaces.len())];
                        let on = rng.below(2) == 0;
                        self.steps.push(format!("flag {on} on {workspace:?}"));
                        let _ = self.eng.set_workspace_floating(&self.st, workspace, on);
                    }
                    6 => {
                        let space = self.spaces[rng.below(2)];
                        let index = rng.below(3);
                        self.steps.push(format!("show workspace {index} on {}", space.get()));
                        let _ = self.eng.handle_virtual_workspace_command(
                            &mut self.st,
                            space,
                            &LayoutCommand::SwitchToWorkspace(index),
                        );
                    }
                    7 => {
                        if let Some(window) = self.pick(rng, true) {
                            let (index, follow) = (rng.below(3), rng.below(2) == 0);
                            self.steps.push(format!("send {} to workspace {index}", window.idx));
                            let space = self.focus(window);
                            let _ = self.eng.handle_virtual_workspace_command(
                                &mut self.st,
                                space,
                                &LayoutCommand::MoveWindowToWorkspace {
                                    workspace: WorkspaceSelector::Index(index),
                                    follow,
                                    window_id: Some(window.idx.get()),
                                },
                            );
                        }
                    }
                    8 => {
                        if let Some(window) = self.pick(rng, false) {
                            let target = self.spaces[rng.below(2)];
                            let Some(destination) = self.eng.workspaces.active_workspace(target)
                            else {
                                return false;
                            };
                            self.steps.push(format!(
                                "macOS moves {} to {}",
                                window.idx,
                                target.get()
                            ));
                            let _ = self.eng.handle_event(
                                &mut self.st,
                                LayoutEvent::WindowRemovedPreserveFloating(window),
                            );
                            self.eng.workspaces.assign_window_to_workspace(
                                &mut self.st,
                                target,
                                window,
                                destination,
                            );
                            let _ = self.eng.handle_event(
                                &mut self.st,
                                LayoutEvent::WindowAdded(target, window),
                            );
                        }
                    }
                    9 => {
                        if let Some(&window) = self.minimized.first() {
                            self.steps.push(format!("unminimise {}", window.idx));
                            self.minimized.retain(|&w| w != window);
                            self.st.window_mut(window).unwrap().info.is_minimized = false;
                            let space = self.space_of(window).unwrap();
                            let _ = self.eng.handle_event(
                                &mut self.st,
                                LayoutEvent::WindowAdded(space, window),
                            );
                        } else if let Some(window) = self.pick(rng, true) {
                            self.steps.push(format!("minimise {}", window.idx));
                            let shown = self.floating_shown(window);
                            self.minimized.push(window);
                            self.st.window_mut(window).unwrap().info.is_minimized = true;
                            let changed = self
                                .eng
                                .handle_event(&mut self.st, LayoutEvent::WindowSuspended(window))
                                .response
                                .changed;
                            self.expect_changed(seed, shown, changed, "minimising", window);
                        }
                    }
                    10 => {
                        if self.global {
                            let from = rng.below(2);
                            let (from, to) = (self.spaces[from], self.spaces[1 - from]);
                            self.steps.push(format!(
                                "move the workspace on {} to {}",
                                from.get(),
                                to.get()
                            ));
                            let _ = self.eng.move_active_workspace_to_space(
                                &mut self.st,
                                from,
                                to,
                                CGSize::new(1440., 900.),
                            );
                        }
                    }
                    11 => {
                        if let Some(window) = self.pick(rng, false) {
                            self.steps.push(format!("re-apply rules to {}", window.idx));
                            self.reapply_rules(window, None);
                            return true;
                        }
                    }
                    12 => {
                        let space = self.spaces[rng.below(2)];
                        self.steps.push(format!("save and restore {}", space.get()));
                        let before: Vec<_> =
                            self.alive.iter().map(|&w| (w, self.reasons(w))).collect();
                        let path = self.dir.path().join("layout.ron");
                        self.eng.save_current_layout(path.clone(), &self.st, Some(space)).unwrap();
                        // Change one window's floating by hand before restoring, so the file has
                        // something to put back.
                        if let Some(window) = self.pick(rng, true)
                            && self.space_of(window) == Some(space)
                        {
                            self.steps.push(format!("(toggle floating {} first)", window.idx));
                            let space = self.focus(window);
                            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
                        }
                        let spaces = self.spaces.clone();
                        let _ = self.eng.restore_layout(
                            path,
                            RestoreRequest {
                                scope: RestoreScope::Space,
                                active_space: space,
                                source: RestoreSource::CurrentSpace,
                            },
                            &spaces,
                            &mut self.st,
                            &LayoutSettings::default(),
                        );
                        for (w, was) in before {
                            let now = self.reasons(w);
                            if now != was {
                                self.fail(
                                    seed,
                                    format!(
                                        "restoring the layout just saved changed window {} from \
                                         (floating, by hand, by rule) {was:?} to {now:?}",
                                        w.idx
                                    ),
                                );
                            }
                        }
                    }
                    13 => {
                        if let Some(window) = self.pick(rng, true) {
                            let direction = DIRECTIONS[rng.below(4)];
                            self.steps.push(format!("move {} {direction:?}", window.idx));
                            let space = self.focus(window);
                            let _ = self.command(space, LayoutCommand::MoveNode(direction));
                        }
                    }
                    14 => {
                        // A drag drops the window on another workspace (the overview or another
                        // display), as events/drag.rs does.
                        if let Some(window) = self.pick(rng, true) {
                            let workspaces = self.workspaces();
                            let workspace = workspaces[rng.below(workspaces.len())];
                            self.steps.push(format!("drop {} on {workspace:?}", window.idx));
                            // Dragging it clicks it first.
                            self.focus(window);
                            let _ = self.eng.relocate_window_with_drop(
                                &mut self.st,
                                &crate::layout_engine::WorkspaceDropRequest {
                                    window,
                                    workspace,
                                    target: None,
                                    frame: Some(rect(100., 100., 500., 400.)),
                                },
                            );
                        }
                    }
                    _ => {
                        if let Some(window) = self.pick(rng, true) {
                            let direction = DIRECTIONS[rng.below(4)];
                            self.steps.push(format!("press {direction:?} from {}", window.idx));
                            self.press(seed, window, direction);
                        }
                    }
                }
                false
            }

            fn press(&mut self, seed: u64, from: WindowId, direction: Direction) {
                let from_space = self.focus(from);
                let Some(target) =
                    self.command(from_space, LayoutCommand::MoveFocus(direction)).focus_window
                else {
                    return;
                };
                if !self.alive.contains(&target) || !self.shown(target) {
                    self.fail(seed, format!("focus went to {}, which is not shown", target.idx));
                }
                let to_space = self.space_of(target).unwrap();
                if to_space == from_space {
                    return;
                }
                let workspace = self.eng.workspaces.active_workspace(to_space).unwrap();
                if !self.eng.workspaces[workspace].floating && self.eng.is_window_floating(target) {
                    self.fail(
                        seed,
                        format!("focus crossed onto window {}, floating over tiles", target.idx),
                    );
                }
                // Holding the opposite direction comes back.
                let back = direction.opposite();
                let mut at = target;
                for _ in 0..self.alive.len() + 2 {
                    let space = self.focus(at);
                    match self.command(space, LayoutCommand::MoveFocus(back)).focus_window {
                        Some(next) if self.space_of(next) == Some(from_space) => return,
                        Some(next) if next != at => at = next,
                        _ => break,
                    }
                }
                self.fail(
                    seed,
                    format!(
                        "focus crossed from {} to {} with {direction:?} and holding {back:?} \
                         never came back (stopped at {})",
                        from.idx, target.idx, at.idx
                    ),
                );
            }

            /// Hiding a shown floating window is a change the reactor must hear of.
            fn expect_changed(
                &self,
                seed: u64,
                shown: bool,
                changed: bool,
                what: &str,
                window: WindowId,
            ) {
                if shown && !changed {
                    self.fail(
                        seed,
                        format!("{what} shown floating {} changed nothing", window.idx),
                    );
                }
            }

            fn floating_shown(&self, window: WindowId) -> bool {
                self.space_of(window)
                    .is_some_and(|space| self.eng.floating_shown(&self.st, space, window))
            }

            /// Whether the window floats, and whether by hand and for a rule.
            fn reasons(&self, window: WindowId) -> (bool, bool, bool) {
                (
                    self.eng.is_window_floating(window),
                    self.eng.floating.floated_by_hand(window),
                    self.eng.floating.floated_by_rule(window),
                )
            }

            fn check(&self, seed: u64, rule_marks: &[(WindowId, bool)], rules_ran: bool) {
                for &window in &self.alive {
                    let (floating, by_hand, by_rule) = self.reasons(window);
                    let workspace = self.st.workspace_for_window(window);
                    let flag =
                        workspace.is_some_and(|workspace| self.eng.workspaces[workspace].floating);
                    let state = format!(
                        "window {}: floating={floating} by_hand={by_hand} by_rule={by_rule} flag={flag}",
                        window.idx
                    );
                    if (by_hand || by_rule) && !floating {
                        self.fail(seed, format!("a floating reason outlived floating: {state}"));
                    }
                    if floating && !(by_hand || by_rule || flag) {
                        self.fail(seed, format!("it floats for no reason: {state}"));
                    }
                    if flag && !floating {
                        self.fail(seed, format!("a floating workspace tiles it: {state}"));
                    }
                    // A floating workspace holds its own windows in its layout, untiled; any other
                    // layout holding a floating window tiles it.
                    let own = self.st.workspace_for_window(window);
                    if floating
                        && self.workspaces().into_iter().any(|id| {
                            let entry = &self.eng.workspaces[id];
                            (Some(id) != own || !entry.floating)
                                && entry.layout_state.all_layouts().any(|layout| {
                                    entry
                                        .layout_system
                                        .windows(
                                            layout,
                                            crate::layout_engine::systems::WindowQuery::All,
                                        )
                                        .contains(&window)
                                })
                        })
                    {
                        self.fail(seed, format!("it floats and is also tiled: {state}"));
                    }
                    if let Some(space) = self.space_of(window)
                        && self.eng.floating_shown(&self.st, space, window)
                            != (floating && self.shown(window))
                    {
                        self.fail(
                            seed,
                            format!(
                                "shown among floating windows: {}, but shown={}: {state}",
                                self.eng.floating_shown(&self.st, space, window),
                                self.shown(window)
                            ),
                        );
                    }
                }
                for window in self.eng.floating.windows() {
                    if !self.alive.contains(&window) {
                        self.fail(seed, format!("window {} floats but is gone", window.idx));
                    }
                }
                // toggle_focus_floating goes to a floating window.
                if let Some(window) = self.eng.floating.last_focus()
                    && !self.eng.is_window_floating(window)
                {
                    self.fail(seed, format!("the floating focus {} does not float", window.idx));
                }
                // Focus is where its workspace, entered again, returns to, unless it floats
                // over a tiled workspace.
                if let Some(window) = self.eng.focused_window()
                    && let Some(workspace) = self.st.workspace_for_window(window)
                    && (self.eng.workspaces[workspace].floating
                        || !self.eng.is_window_floating(window))
                    && self.eng.workspaces[workspace].last_focused() != Some(window)
                {
                    self.fail(
                        seed,
                        format!(
                            "window {} has focus, and its workspace remembers {:?}",
                            window.idx,
                            self.eng.workspaces[workspace].last_focused().map(|w| w.idx)
                        ),
                    );
                }
                if !rules_ran {
                    for &(window, mark) in rule_marks {
                        if self.alive.contains(&window) && self.st.rule_floating(window) != mark {
                            self.fail(
                                seed,
                                format!(
                                    "window {}'s last app rule result changed without a rule running",
                                    window.idx
                                ),
                            );
                        }
                    }
                }
            }
        }

        #[test]
        fn floating_state_and_focus_hold_on_every_journey() {
            for seed in 1..=48u64 {
                let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let mut journey = Journey::new(seed % 2 == 0);
                for _ in 0..80 {
                    let marks: Vec<_> =
                        journey.alive.iter().map(|&w| (w, journey.st.rule_floating(w))).collect();
                    let rules_ran = journey.step(&mut rng, seed);
                    journey.check(seed, &marks, rules_ran);
                }
            }
        }
    }
}

#[cfg(test)]
/// Change reporting, focus memory and floating reasons across moves, restores and saves.
mod floating_changes_focus_and_reasons {
    use super::*;
    use crate::common::collections::HashMap;
    use crate::common::config::{
        AppWorkspaceRule, LayoutSettings, VirtualWorkspaceSettings, WorkspaceMode,
        WorkspaceSelector,
    };
    use crate::layout_engine::engine::hidden_floating_workspace_tests::{live_state, rect};
    use crate::layout_engine::{
        Direction, LayoutCommand, LayoutEvent, ResolvedWindow, WorkspaceDropRequest,
    };
    use crate::model::{AppRuleResult, WindowRuleContext, WindowStore};

    fn make_state(w: WindowId, app: &str, title: &str, frame: CGRect) -> WindowState {
        let mut s = live_state(w, Some(app));
        s.info.title = title.into();
        s.info.frame = frame;
        s.frame_monotonic = frame;
        s
    }

    fn expose_spaces(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        spaces: &[SpaceId],
    ) -> HashMap<SpaceId, CGRect> {
        eng.workspaces.ensure_visible_spaces(spaces, spaces.len(), |_| None);
        let mut frames = HashMap::default();
        for (i, &sp) in spaces.iter().enumerate() {
            let _ = eng.handle_event(st, LayoutEvent::SpaceExposed(sp, CGSize::new(1440., 900.)));
            frames.insert(sp, rect(1440. * i as f64, 0., 1440., 900.));
        }
        frames
    }

    /// Suspending a shown floating window, hand-floated or on a floating workspace, is a change.
    #[test]
    fn suspending_a_shown_float_is_a_change() {
        for workspace_floats in [false, true] {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            let space = SpaceId::new(900);
            let frames = expose_spaces(&mut eng, &mut st, &[space]);
            let ws = eng.workspaces.active_workspace(space).unwrap();
            if workspace_floats {
                assert!(eng.set_workspace_floating(&st, ws, true));
            }
            let w = WindowId::new(1, 1);
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            if !workspace_floats {
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w));
                let _ = eng.handle_command(
                    &mut st,
                    Some(space),
                    &[space],
                    &frames,
                    LayoutCommand::ToggleWindowFloating,
                );
            }
            assert!(eng.floating_shown(&st, space, w));

            // Reactor::handle_window_minimized sets is_minimized = true BEFORE
            // reconcile_window_membership dispatches LayoutEvent::WindowSuspended(w).
            st.window_mut(w).unwrap().info.is_minimized = true;
            let first = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w));
            let second = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w));

            assert!(
                first.response.changed,
                "workspace_floats={workspace_floats}: first WindowSuspended on a minimized \
                 floating window returned changed=false (Reactor skips cancel_window_frame_writes, \
                 arrange, membership_for, and refresh_menu)"
            );
            assert!(
                !second.response.changed,
                "workspace_floats={workspace_floats}: duplicate WindowSuspended should be a no-op"
            );
        }
    }

    /// A floating window that macOS moves onto another space is a change when it is added there.
    #[test]
    fn a_float_added_after_a_native_move_is_a_change() {
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let frames = expose_spaces(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();

        let w = WindowId::new(1, 1);
        st.insert_window(w, live_state(w, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.is_window_floating(w));

        // Exact Reactor::reassign_window_to_authoritative_space sequence:
        let removed = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w));
        assert!(removed.response.changed);
        assert!(eng.workspaces.assign_window_to_workspace(&mut st, right, w, ws_r));
        let added = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w));

        assert!(
            added.response.changed,
            "WindowAdded after native move of a floating window returned changed=false \
             (Reactor skips arrange, membership_for, and refresh_menu on the destination Space)"
        );
    }

    /// Observing a restored floating window at startup is a change, so its frame is arranged.
    #[test]
    fn observing_a_restored_float_at_startup_is_a_change() {
        let settings = VirtualWorkspaceSettings::default();
        let layout_settings = LayoutSettings::default();
        let space = SpaceId::new(900);
        let w = WindowId::new(1, 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.ron");

        {
            let mut eng = LayoutEngine::new(&settings, &layout_settings);
            let mut st = WindowStore::default();
            let frames = expose_spaces(&mut eng, &mut st, &[space]);
            eng.update_space_display(space, Some("disp-a"));
            let ws = eng.workspaces.active_workspace(space).unwrap();
            st.insert_window(
                w,
                make_state(w, "com.example.App", "Note", rect(200., 150., 500., 400.)),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w));
            let _ = eng.handle_command(
                &mut st,
                Some(space),
                &[space],
                &frames,
                LayoutCommand::ToggleWindowFloating,
            );
            eng.save_current_layout(path.clone(), &st, Some(space)).unwrap();
        }

        // Restart: load_for_startup_restore -> finish_loading -> resolve_saved_spaces -> discover w.
        let mut eng =
            LayoutEngine::deserialize_from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        eng.await_topology();
        eng.finish_loading(&settings, &layout_settings).unwrap();
        let mut st = WindowStore::default();
        let mut inv = HashMap::default();
        inv.insert("disp-a".to_string(), vec![space]);
        eng.resolve_saved_spaces(
            &mut st,
            &[(space, "disp-a".into(), CGSize::new(1440., 900.))],
            1,
            &inv,
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );

        st.insert_window(
            w,
            make_state(w, "com.example.App", "Note", rect(200., 150., 500., 400.)),
        );
        let ctx = WindowRuleContext {
            app_bundle_id: Some("com.example.App"),
            window_title: Some("Note"),
            ..Default::default()
        };
        let AppRuleResult::Managed(effects) =
            eng.assign_window_with_app_info(&mut st, w, space, ctx, false).unwrap().unwrap()
        else {
            panic!("expected managed");
        };
        let info = st.window(w).unwrap().layout_info(w);
        let outcome = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
        assert!(
            outcome.response.changed,
            "WindowObserved on startup restore of a floating window returned changed=false \
             (Reactor skips arrange/membership_for/refresh_menu on startup discovery)"
        );
    }

    /// Removing a floating window the store already dropped is a change, and its space is known.
    #[test]
    fn removing_a_float_the_store_dropped_is_a_change() {
        for workspace_floats in [false, true] {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            let space = SpaceId::new(900);
            let frames = expose_spaces(&mut eng, &mut st, &[space]);
            let ws = eng.workspaces.active_workspace(space).unwrap();
            if workspace_floats {
                assert!(eng.set_workspace_floating(&st, ws, true));
            }
            let w = WindowId::new(1, 1);
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            if !workspace_floats {
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, w));
                let _ = eng.handle_command(
                    &mut st,
                    Some(space),
                    &[space],
                    &frames,
                    LayoutCommand::ToggleWindowFloating,
                );
            }
            assert_eq!(eng.space_with_window(&st, w), Some(space));

            // WindowStore drops the record before WindowRemoved runs (as the reactor does).
            st.remove_window(w);
            let space_after_drop = eng.space_with_window(&st, w);
            let removed = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w));

            assert_eq!(
                space_after_drop,
                Some(space),
                "workspace_floats={workspace_floats}: space_with_window lost a floating window \
                 once WindowStore dropped its record"
            );
            assert!(
                removed.response.changed,
                "workspace_floats={workspace_floats}: WindowRemoved returned changed=false after \
                 WindowStore dropped a floating window"
            );
        }
    }

    /// Moving a hidden floating workspace focuses its own window, not one on the active workspace.
    #[test]
    fn transferring_a_hidden_floating_workspace_focuses_its_own_window() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::Global;
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let _frames = expose_spaces(&mut eng, &mut st, &[left, right]);

        // Put two floating workspaces on `left`: `ws_active` (shown) and `ws_hidden` (hidden).
        let left_ws = eng.workspaces.workspace_ids(left);
        assert!(left_ws.len() >= 2, "need two workspaces on left");
        let (ws_active, ws_hidden) = (left_ws[0], left_ws[1]);
        assert_eq!(eng.workspaces.active_workspace(left), Some(ws_active));
        assert!(eng.set_workspace_floating(&st, ws_active, true));
        assert!(eng.set_workspace_floating(&st, ws_hidden, true));

        let w_active = WindowId::new(1, 1);
        let w_hidden = WindowId::new(2, 1);
        st.insert_window(w_active, live_state(w_active, Some("com.example.A")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_active, ws_active);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_active));

        st.insert_window(w_hidden, live_state(w_hidden, Some("com.example.B")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hidden, ws_hidden);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hidden));

        // Transfer the hidden floating workspace to `right` (e.g. display arrival).
        let resp = eng.transfer_workspace(
            &mut st,
            ws_hidden,
            right,
            CGSize::new(1440., 900.),
            None,
            crate::model::virtual_workspace::WorkspaceTransferReason::DisplayArrival,
        );
        assert_eq!(
            resp.focus_window,
            Some(w_hidden),
            "transfer_workspace(ws_hidden) returned focus_window={:?} (ws={:?}) instead of \
             ws_hidden's own window {:?}",
            resp.focus_window,
            resp.focus_window.and_then(|w| st.workspace_for_window(w)),
            w_hidden
        );
    }

    /// Crossing between floating displays steps from the window focused last on the target one.
    #[test]
    fn crossing_between_floating_displays_steps_from_the_last_focused_window() {
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let frames = expose_spaces(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_l, true));
        assert!(eng.set_workspace_floating(&st, ws_r, true));

        let l1 = WindowId::new(1, 1);
        let (r1, r2, r3) = (WindowId::new(2, 1), WindowId::new(2, 2), WindowId::new(2, 3));

        st.insert_window(
            l1,
            make_state(l1, "com.example.L", "L1", rect(200., 200., 300., 300.)),
        );
        eng.workspaces.assign_window_to_workspace(&mut st, left, l1, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, l1));
        eng.store_floating_position(ws_l, l1, rect(200., 200., 300., 300.));

        for (w, x) in [(r1, 1500.), (r2, 1900.), (r3, 2300.)] {
            let f = rect(x, 200., 300., 300.);
            st.insert_window(w, make_state(w, "com.example.R", "R", f));
            eng.workspaces.assign_window_to_workspace(&mut st, right, w, ws_r);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w));
            eng.store_floating_position(ws_r, w, f);
        }

        // Focus r2 (middle window) on `right`, then focus l1 on `left`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(right, r2));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, l1));

        // Crossing Right onto `right` steps Right from `right`'s last focused window (r2 -> r3).
        let resp = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveFocus(Direction::Right),
        );
        assert_eq!(
            resp.focus_window,
            Some(r3),
            "crossing onto floating `right` landed on {:?} instead of stepping Right from its \
             last focused window r2 to r3 (ws_r.last_focused={:?})",
            resp.focus_window,
            eng.workspaces[ws_r].last_focused()
        );
    }

    /// Switching between floating workspaces returns to each one's last focused window.
    #[test]
    fn switching_between_floating_workspaces_returns_to_each_last_focus() {
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        let space = SpaceId::new(900);
        let _frames = expose_spaces(&mut eng, &mut st, &[space]);
        let ws = eng.workspaces.workspace_ids(space);
        let (ws0, ws1) = (ws[0], ws[1]);
        assert!(eng.set_workspace_floating(&st, ws0, true));
        assert!(eng.set_workspace_floating(&st, ws1, true));

        let (a, b, c) = (WindowId::new(1, 1), WindowId::new(1, 2), WindowId::new(2, 1));
        for (w, owner) in [(a, ws0), (b, ws0), (c, ws1)] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, owner);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        }

        // Focus `b` (the second window) on ws0.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, b));
        // Switch to ws1 and focus `c`.
        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            space,
            &LayoutCommand::SwitchToWorkspace(1),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space, c));
        // Switch back to ws0: must remember `b` as ws0's last focused window.
        let back = eng.handle_virtual_workspace_command(
            &mut st,
            space,
            &LayoutCommand::SwitchToWorkspace(0),
        );
        assert_eq!(
            back.focus_window,
            Some(b),
            "switching back to floating ws0 focused {:?} instead of its last focused window {:?} \
             (ws0.last_focused={:?})",
            back.focus_window,
            b,
            eng.workspaces[ws0].last_focused()
        );
    }

    /// An app rule moving a flag-floating window to a tiled workspace leaves no reasonless float.
    #[test]
    fn an_app_rule_move_off_a_floating_workspace_leaves_no_reasonless_float() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.example.Mover".into()),
            title_regex: Some("Done".into()),
            workspace: Some(WorkspaceSelector::Index(1)),
            floating: Some(false),
            ..Default::default()
        });
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        let space = SpaceId::new(900);
        let _frames = expose_spaces(&mut eng, &mut st, &[space]);
        let ws = eng.workspaces.workspace_ids(space);
        let (ws_float, ws_tiled) = (ws[0], ws[1]);
        assert!(eng.set_workspace_floating(&st, ws_float, true));
        assert!(!eng.workspaces[ws_tiled].floating);

        let w = WindowId::new(1, 1);
        st.insert_window(
            w,
            make_state(w, "com.example.Mover", "Draft", rect(100., 100., 500., 400.)),
        );
        let ctx_draft = WindowRuleContext {
            app_bundle_id: Some("com.example.Mover"),
            window_title: Some("Draft"),
            ..Default::default()
        };
        let AppRuleResult::Managed(effects) = eng
            .assign_window_with_app_info(&mut st, w, space, ctx_draft, false)
            .unwrap()
            .unwrap()
        else {
            panic!("expected managed");
        };
        let info = st.window(w).unwrap().layout_info(w);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
        assert!(eng.is_window_floating(w));
        assert!(!eng.floating.floated_by_hand(w) && !eng.floating.floated_by_rule(w));

        // Title changes to "Done": app rule moves `w` from floating ws0 to tiled ws1 with floating=false.
        st.window_mut(w).unwrap().info.title = "Done".into();
        let ctx_done = WindowRuleContext {
            app_bundle_id: Some("com.example.Mover"),
            window_title: Some("Done"),
            ..Default::default()
        };
        let AppRuleResult::Managed(effects) = eng
            .assign_window_with_app_info(&mut st, w, space, ctx_done, true)
            .unwrap()
            .unwrap()
        else {
            panic!("expected managed");
        };
        let info = st.window(w).unwrap().layout_info(w);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
        assert_eq!(st.workspace_for_window(w), Some(ws_tiled));
        assert!(
            !eng.is_window_floating(w)
                || eng.floating.floated_by_hand(w)
                || eng.floating.floated_by_rule(w),
            "app rule moved flag-floating window off floating ws0 onto tiled ws1, leaving a \
             reasonless float: floating={} by_hand={} by_rule={} ws_tiled.floating={}",
            eng.is_window_floating(w),
            eng.floating.floated_by_hand(w),
            eng.floating.floated_by_rule(w),
            eng.workspaces[ws_tiled].floating
        );
    }

    /// A drop of a flag-floating window on a tiled workspace leaves no reasonless float.
    #[test]
    fn a_drop_off_a_floating_workspace_leaves_no_reasonless_float() {
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        let space = SpaceId::new(900);
        let _frames = expose_spaces(&mut eng, &mut st, &[space]);
        let ws = eng.workspaces.workspace_ids(space);
        let (ws_float, ws_tiled) = (ws[0], ws[1]);
        assert!(eng.set_workspace_floating(&st, ws_float, true));

        let w = WindowId::new(1, 1);
        st.insert_window(w, live_state(w, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws_float);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        assert!(eng.is_window_floating(w));
        assert!(!eng.floating.floated_by_hand(w) && !eng.floating.floated_by_rule(w));

        // As a cross-display or overview drop of a floating window does.
        assert!(eng.relocate_window_with_drop(&mut st, &WorkspaceDropRequest {
            window: w,
            workspace: ws_tiled,
            target: None,
            frame: Some(rect(100., 100., 500., 400.)),
        }));
        assert_eq!(st.workspace_for_window(w), Some(ws_tiled));
        assert!(
            !eng.is_window_floating(w)
                || eng.floating.floated_by_hand(w)
                || eng.floating.floated_by_rule(w),
            "relocate_window_with_drop from floating ws0 to tiled ws1 left a reasonless float: \
             floating={} by_hand={} by_rule={} ws_tiled.floating={}",
            eng.is_window_floating(w),
            eng.floating.floated_by_hand(w),
            eng.floating.floated_by_rule(w),
            eng.workspaces[ws_tiled].floating
        );
    }

    /// Moving a node off a floating workspace leaves the floating focus on a floating window.
    #[test]
    fn move_node_off_a_floating_workspace_keeps_the_floating_focus_on_a_float() {
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let frames = expose_spaces(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_l, true));

        let w_move = WindowId::new(1, 1);
        let w_tiled = WindowId::new(2, 1);
        let w_float = WindowId::new(3, 1);

        st.insert_window(w_move, live_state(w_move, Some("com.example.A")));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_move, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_move));

        for w in [w_tiled, w_float] {
            st.insert_window(w, live_state(w, Some("com.example.B")));
            eng.workspaces.assign_window_to_workspace(&mut st, right, w, ws_r);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w));
        }
        // Float w_float by hand on tiled `right`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(right, w_float));
        let _ = eng.handle_command(
            &mut st,
            Some(right),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.is_window_floating(w_float));

        // Move w_move from floating `left` onto tiled `right` via MoveNode(Right):
        // first press fills the right half, second press crosses to `right`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_move));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        let moved = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        assert_eq!(moved.transferred_windows, vec![w_move]);
        assert!(!eng.is_window_floating(w_move), "w_move must tile on right");

        // Now focus tiled w_tiled on `right` and press ToggleFocusFloating: must focus w_float,
        // not the now-tiled w_move.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(right, w_tiled));
        let toggled = eng.handle_command(
            &mut st,
            Some(right),
            &[left, right],
            &frames,
            LayoutCommand::ToggleFocusFloating,
        );
        assert_ne!(
            eng.floating.last_focus(),
            Some(w_move),
            "MoveNode off floating workspace set last_floating_focus to now-tiled window {:?}",
            w_move
        );
        assert_eq!(
            toggled.focus_window,
            Some(w_float),
            "ToggleFocusFloating focused {:?} (is_floating={}) instead of actual floating window {:?}",
            toggled.focus_window,
            toggled.focus_window.is_some_and(|w| eng.is_window_floating(w)),
            w_float
        );
    }

    /// An older layout file without reasons keeps a hand float on a tiled workspace floating.
    #[test]
    fn an_older_file_keeps_a_hand_float_on_a_tiled_workspace_restoring_the_current_space() {
        let settings = VirtualWorkspaceSettings::default();
        let layout_settings = LayoutSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_hand = WindowId::new(7, 1);
        let dir = tempfile::tempdir().unwrap();
        let saved_file = dir.path().join("older_layout.ron");

        let mut eng = LayoutEngine::new(&settings, &layout_settings);
        let mut st = WindowStore::default();
        let frames = expose_spaces(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_r, true));

        st.insert_window(
            w_hand,
            make_state(
                w_hand,
                "com.example.Notes",
                "Notes",
                rect(100., 100., 500., 400.),
            ),
        );
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w_hand));

        // Strip `by_hand:[...]` to produce a file written before the reasons were saved.
        let branch_ron = eng.serialize_to_string(&st);
        let needle = format!(",by_hand:[{}]", ron::to_string(&w_hand).unwrap());
        assert!(branch_ron.contains(&needle), "expected {needle} in {branch_ron}");
        let older = branch_ron.replace(&needle, "");
        assert!(!older.contains("by_hand") && !older.contains("by_rule"));
        std::fs::write(&saved_file, &older).unwrap();

        // Tile w_hand, then restore the older layout file.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_hand));

        eng.restore_layout(
            saved_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: left,
                source: RestoreSource::CurrentSpace,
            },
            &[left, right],
            &mut st,
            &layout_settings,
        )
        .unwrap();

        assert!(eng.is_window_floating(w_hand));
        assert!(
            eng.floating.floated_by_hand(w_hand),
            "a hand float restored from an older file off a floating workspace has no floating reason: \
             floating={} by_hand={} by_rule={} ws.floating={}",
            eng.is_window_floating(w_hand),
            eng.floating.floated_by_hand(w_hand),
            eng.floating.floated_by_rule(w_hand),
            eng.workspaces[ws_l].floating
        );

        // Parking on floating `right` without laying out and returning to tiled `left` keeps
        // w_hand floating.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_hand, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        assert!(
            eng.is_window_floating(w_hand),
            "a hand float restored from an older file tiled on return from a parked floating desktop"
        );
    }

    /// restore_layout floats a minimised window on a workspace the file makes floating.
    #[test]
    fn restore_layout_floats_a_minimised_window_on_a_workspace_it_makes_floating() {
        let settings = VirtualWorkspaceSettings::default();
        let layout_settings = LayoutSettings::default();
        let space = SpaceId::new(900);
        let dir = tempfile::tempdir().unwrap();
        let floating_snap = dir.path().join("floating.ron");

        let mut eng = LayoutEngine::new(&settings, &layout_settings);
        let mut st = WindowStore::default();
        let _frames = expose_spaces(&mut eng, &mut st, &[space]);
        let ws = eng.workspaces.active_workspace(space).unwrap();

        // Save a snapshot where ws0 is floating (and empty).
        assert!(eng.set_workspace_floating(&st, ws, true));
        eng.save_current_layout(floating_snap.clone(), &st, Some(space)).unwrap();

        // Turn ws0 tiled, open window w, minimize w.
        assert!(eng.set_workspace_floating(&st, ws, false));
        let w = WindowId::new(1, 1);
        st.insert_window(w, live_state(w, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        st.window_mut(w).unwrap().info.is_minimized = true;
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w));

        // Restore the floating snapshot: ws0 is now floating, w is unmatched and minimized.
        eng.restore_layout(
            floating_snap,
            RestoreRequest {
                scope: RestoreScope::Space,
                active_space: space,
                source: RestoreSource::CurrentSpace,
            },
            &[space],
            &mut st,
            &layout_settings,
        )
        .unwrap();

        assert!(eng.workspaces[ws].floating);
        assert_eq!(st.workspace_for_window(w), Some(ws));
        assert!(
            eng.is_window_floating(w),
            "minimized unmatched window on a newly floating workspace was left non-floating \
             (ws.floating={}, is_floating={})",
            eng.workspaces[ws].floating,
            eng.is_window_floating(w)
        );
    }

    /// Saving writes a live window's own reasons, not a pending window's with the same id.
    #[test]
    fn saving_writes_a_live_windows_own_reasons_over_a_pending_id() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let layout_settings = LayoutSettings::default();
        let (space_a, space_b) = (SpaceId::new(900), SpaceId::new(901));
        let w_live_old = WindowId::new(10, 1);
        let w_collide = WindowId::new(10, 2);

        // Session 1: Display A (`space_a`) has floating ws_a with flag-only window w_live_old;
        // Display B (`space_b`) has tiled ws_b with hand-floated + rule-floated window w_collide.
        let saved_ron = {
            let mut eng = LayoutEngine::new(&settings, &layout_settings);
            let mut st = WindowStore::default();
            let frames = expose_spaces(&mut eng, &mut st, &[space_a, space_b]);
            eng.update_space_display(space_a, Some("disp-a"));
            eng.update_space_display(space_b, Some("disp-b"));
            let ws_a = eng.workspaces.active_workspace(space_a).unwrap();
            assert!(eng.workspaces.active_workspace(space_b).is_some());
            assert!(eng.set_workspace_floating(&st, ws_a, true));

            st.insert_window(
                w_live_old,
                make_state(
                    w_live_old,
                    "com.example.Safari",
                    "Tab 1",
                    rect(50., 50., 600., 500.),
                ),
            );
            eng.workspaces.assign_window_to_workspace(&mut st, space_a, w_live_old, ws_a);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space_a, w_live_old));

            // w_collide on Display B: floated by rule AND by hand.
            st.insert_window(
                w_collide,
                make_state(
                    w_collide,
                    "com.apple.Calculator",
                    "Calc",
                    rect(1500., 100., 300., 400.),
                ),
            );
            let ctx = WindowRuleContext {
                app_bundle_id: Some("com.apple.Calculator"),
                window_title: Some("Calc"),
                ..Default::default()
            };
            let AppRuleResult::Managed(effects) = eng
                .assign_window_with_app_info(&mut st, w_collide, space_b, ctx, false)
                .unwrap()
                .unwrap()
            else {
                panic!();
            };
            let info = st.window(w_collide).unwrap().layout_info(w_collide);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::WindowObserved(space_b, ResolvedWindow { info, effects }),
            );
            // Also mark by_hand on a tiled workspace by toggling off/on (or keep by_rule=true).
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(space_b, w_collide));
            let _ = eng.handle_command(
                &mut st,
                Some(space_b),
                &[space_a, space_b],
                &frames,
                LayoutCommand::ToggleWindowFloating,
            );
            let _ = eng.handle_command(
                &mut st,
                Some(space_b),
                &[space_a, space_b],
                &frames,
                LayoutCommand::ToggleWindowFloating,
            );
            assert!(eng.floating.floated_by_hand(w_collide));
            eng.serialize_to_string(&st)
        };

        // Session 2: Only Display A is connected (`space_b` stays unresolved, so w_collide stays
        // pending with by_hand=true). Safari w_live_old restores on Display A (flag-only float,
        // by_hand=false), then native-tab identity replacement rekeys w_live_old -> w_collide.
        let mut eng = LayoutEngine::deserialize_from_str(&saved_ron).unwrap();
        eng.await_topology();
        eng.finish_loading(&settings, &layout_settings).unwrap();
        let mut st = WindowStore::default();
        let mut inv = HashMap::default();
        inv.insert("disp-a".to_string(), vec![space_a]);
        eng.resolve_saved_spaces(
            &mut st,
            &[(space_a, "disp-a".into(), CGSize::new(1440., 900.))],
            1,
            &inv,
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space_a, CGSize::new(1440., 900.)),
        );

        st.insert_window(
            w_live_old,
            make_state(
                w_live_old,
                "com.example.Safari",
                "Tab 1",
                rect(50., 50., 600., 500.),
            ),
        );
        let ctx = WindowRuleContext {
            app_bundle_id: Some("com.example.Safari"),
            window_title: Some("Tab 1"),
            ..Default::default()
        };
        let AppRuleResult::Managed(effects) = eng
            .assign_window_with_app_info(&mut st, w_live_old, space_a, ctx, false)
            .unwrap()
            .unwrap()
        else {
            panic!();
        };
        let info = st.window(w_live_old).unwrap().layout_info(w_live_old);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space_a, ResolvedWindow { info, effects }),
        );
        assert!(eng.is_window_floating(w_live_old) && !eng.floating.floated_by_hand(w_live_old));

        // Native tab replacement rekeys live Safari w_live_old -> w_collide.
        st.insert_window(
            w_collide,
            make_state(
                w_collide,
                "com.example.Safari",
                "Tab 2",
                rect(50., 50., 600., 500.),
            ),
        );
        st.replace_window_identity(w_live_old, w_collide);
        eng.transfer_persistent_window_identity(w_live_old, w_collide);
        assert!(
            eng.is_window_floating(w_collide) && !eng.floating.floated_by_hand(w_collide),
            "live Safari tab floats for the workspace flag only, not by hand"
        );

        let resaved = eng.serialize_to_string(&st);
        let leaked = format!("by_hand:[{}]", ron::to_string(&w_collide).unwrap());
        assert!(
            !resaved.contains(&leaked),
            "save_current_layout leaked pending Calculator's by_hand record onto live Safari \
             window {:?} (resaved={resaved})",
            w_collide
        );
    }

    /// restore_layout keeps the hand record of a window parked on a hidden floating workspace.
    #[test]
    fn restore_layout_keeps_the_hand_record_on_a_hidden_floating_workspace() {
        let settings = VirtualWorkspaceSettings::default();
        let layout_settings = LayoutSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_hand = WindowId::new(1, 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parked_hand.ron");

        let mut eng = LayoutEngine::new(&settings, &layout_settings);
        let mut st = WindowStore::default();
        let frames = expose_spaces(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let right_ws = eng.workspaces.workspace_ids(right);
        let (ws_r0, ws_r1) = (right_ws[0], right_ws[1]);
        // Make ws_r1 floating and keep it HIDDEN (ws_r0 is active on `right`).
        assert!(eng.set_workspace_floating(&st, ws_r1, true));
        assert_eq!(eng.workspaces.active_workspace(right), Some(ws_r0));

        // Float w_hand by hand on tiled `left`, then park it on hidden floating `ws_r1`
        // without laying it out there (by_hand stays true).
        st.insert_window(
            w_hand,
            make_state(w_hand, "com.example.App", "Doc", rect(100., 100., 500., 400.)),
        );
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w_hand));

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_hand, ws_r1);
        assert!(eng.floating.floated_by_hand(w_hand));

        // Save, then immediately restore `right` (with `ws_r1` still hidden).
        eng.save_current_layout(path.clone(), &st, Some(right)).unwrap();
        eng.restore_layout(
            path,
            RestoreRequest {
                scope: RestoreScope::Space,
                active_space: right,
                source: RestoreSource::CurrentSpace,
            },
            &[left, right],
            &mut st,
            &layout_settings,
        )
        .unwrap();

        assert!(
            eng.floating.floated_by_hand(w_hand),
            "save + immediate restore_layout wiped by_hand on a hand float parked on a hidden \
             floating workspace (floating={}, by_hand={}, by_rule={})",
            eng.is_window_floating(w_hand),
            eng.floating.floated_by_hand(w_hand),
            eng.floating.floated_by_rule(w_hand)
        );
    }
}

#[cfg(test)]
/// Floating state and change reporting at the engine's entry points, the verifier's checks with
/// their assertions as written.
mod verify_9_floating_repros {
    use super::*;
    use crate::common::config::{
        AppWorkspaceRule, LayoutSettings, VirtualWorkspaceSettings, WorkspaceMode,
        WorkspaceSelector,
    };
    use crate::layout_engine::{LayoutCommand, LayoutEvent, WorkspaceDropRequest};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn make_state_full(
        w: WindowId,
        app: &str,
        title: &str,
        wsid: u32,
        frame: CGRect,
    ) -> WindowState {
        let mut s = live_state(w);
        s.info.bundle_id = Some(app.to_string());
        s.info.title = title.to_string();
        s.info.sys_id = Some(WindowServerId::new(wsid));
        s.info.frame = frame;
        s.frame_monotonic = frame;
        s
    }

    fn expose(eng: &mut LayoutEngine, st: &mut WindowStore, spaces: &[SpaceId]) {
        eng.workspaces.ensure_visible_spaces(spaces, spaces.len(), |_| None);
        for &s in spaces {
            let _ = eng.handle_event(st, LayoutEvent::SpaceExposed(s, CGSize::new(1440., 900.)));
        }
    }

    fn open_win(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        w: WindowId,
        app: &str,
        title: &str,
        wsid: u32,
        frame: CGRect,
    ) -> crate::layout_engine::EventResponse {
        let state = make_state_full(w, app, title, wsid, frame);
        let info = crate::layout_engine::WindowLayoutInfo {
            window_id: w,
            title: Some(state.info.title.clone()),
            ax_role: state.info.ax_role.clone(),
            ax_subrole: state.info.ax_subrole.clone(),
            is_resizable: state.info.is_resizable,
            current_size: state.info.frame.size,
            min_size: state.info.min_size,
            max_size: state.info.max_size,
        };
        st.insert_window(w, state);
        let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = eng
            .assign_window_with_app_info(
                st,
                w,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some(app),
                    app_name: Some(app),
                    window_title: Some(title),
                    ax_role: None,
                    ax_subrole: None,
                    window_tags: None,
                    initial_size: Some(frame.size),
                },
                false,
            )
        else {
            panic!("assign failed for {w:?}");
        };
        eng.handle_event(
            st,
            LayoutEvent::WindowObserved(space, crate::layout_engine::ResolvedWindow {
                info,
                effects,
            }),
        )
        .response
    }

    fn reasons(eng: &LayoutEngine, w: WindowId) -> (bool, bool, bool) {
        (
            eng.is_window_floating(w),
            eng.floating.floated_by_hand(w),
            eng.floating.floated_by_rule(w),
        )
    }

    #[test]
    fn remap_space_leaves_stale_floating_projection() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        eng.remap_space(&mut st, s1, s2);
        // Window is dropped from store before WindowRemoved.
        st.remove_window(w1);
        let reported_space = eng.space_with_window(&st, w1);
        assert_eq!(
            reported_space,
            Some(s2),
            "remap_space left floating_projection pointing to dead old space {s1:?} instead of {s2:?}"
        );
    }

    #[test]
    fn transfer_identity_leaves_stale_floating_projection() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let (w_old, w_new, w_new2) = (win(1, 1), win(1, 2), win(1, 3));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_old,
            "com.test.App",
            "Tab1",
            101,
            rect(10., 10., 400., 300.),
        );

        // Native tab replacement (native_tabs.rs:82-88 -> window_lifecycle.rs:155).
        st.insert_window(
            w_new,
            make_state_full(w_new, "com.test.App", "Tab2", 102, rect(10., 10., 400., 300.)),
        );
        st.replace_window_identity(w_old, w_new);
        eng.transfer_persistent_window_identity(w_old, w_new);

        // 1) Dead old id still resolves in space_with_window (blocks native_tabs.rs:30 if tab 1 returns).
        let old_space = eng.space_with_window(&st, w_old);
        // 2) Suspending new id reports changed == false because floating_projection lacks w_new.
        st.window_mut(w_new).unwrap().info.is_minimized = true;
        let susp_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_new)).response.changed;

        // 3) Store drop + WindowRemoved on a freshly tab-replaced window reports None / changed == false.
        st.window_mut(w_new).unwrap().info.is_minimized = false;
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_new));
        st.insert_window(
            w_new2,
            make_state_full(w_new2, "com.test.App", "Tab3", 103, rect(10., 10., 400., 300.)),
        );
        st.replace_window_identity(w_new, w_new2);
        eng.transfer_persistent_window_identity(w_new, w_new2);
        st.remove_window(w_new2);
        let new2_space = eng.space_with_window(&st, w_new2);
        let rem_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w_new2)).response.changed;

        assert_eq!(
            (old_space, susp_changed, new2_space, rem_changed),
            (None, true, Some(s1), true),
            "transfer_persistent_window_identity left floating_projection stale: \
             old_space={old_space:?} susp_changed={susp_changed} new2_space={new2_space:?} rem_changed={rem_changed}"
        );
    }

    #[test]
    fn move_window_to_space_leaves_stale_floating_projection() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws2, true));

        // Tiled w1 on s1 moved onto floating s2 via move_window_to_space.
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let resp = eng.move_window_to_space(&mut st, s1, s2, CGSize::new(1440., 900.), w1, true);
        assert!(resp.changed && eng.is_window_floating(w1));

        st.window_mut(w1).unwrap().info.is_minimized = true;
        let susp_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed;

        // Floating w2 moved s2 -> floating s1, then dropped from store.
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws1, true));
        let w2 = win(1, 2);
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w2,
            "com.test.App",
            "B",
            102,
            rect(10., 10., 400., 300.),
        );
        let resp2 = eng.move_window_to_space(&mut st, s2, s1, CGSize::new(1440., 900.), w2, true);
        assert!(resp2.changed);
        st.remove_window(w2);
        let sp = eng.space_with_window(&st, w2);

        assert_eq!(
            (susp_changed, sp),
            (true, Some(s1)),
            "move_window_to_space left floating_projection stale: susp_changed={susp_changed} sp={sp:?}"
        );
    }

    #[test]
    fn move_active_workspace_per_display_leaves_stale_floating_projection() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws2, true));

        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let resp = eng.move_active_workspace_to_space(&mut st, s1, s2, CGSize::new(1440., 900.));
        assert!(resp.changed && eng.is_window_floating(w1));

        st.window_mut(w1).unwrap().info.is_minimized = true;
        let susp_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed;
        assert!(
            susp_changed,
            "PerDisplay move_active_workspace_to_space did not refresh floating_projection; WindowSuspended reported changed=false"
        );
    }

    #[test]
    fn relocate_window_to_active_workspace_leaves_stale_floating_projection() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ids = eng.workspaces.workspace_ids(s1);
        assert!(eng.set_workspace_floating(&st, ids[0], true));
        assert!(eng.set_workspace_floating(&st, ids[1], true));

        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.activate_workspace(&mut st, s1, ids[1], None);
        // Reactor calls relocate_window_to_active_workspace directly (window_lifecycle.rs:311).
        assert_eq!(
            eng.relocate_window_to_active_workspace(&mut st, w1, s1),
            Some(s1)
        );

        st.window_mut(w1).unwrap().info.is_minimized = true;
        let susp_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed;
        assert!(
            susp_changed,
            "relocate_window_to_active_workspace did not refresh floating_projection; WindowSuspended reported changed=false"
        );
    }

    #[test]
    fn resolve_saved_spaces_settle_leaves_stale_floating_projection() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        eng.update_space_display(s1, Some("disp-a"));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let _ = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.is_window_floating(w1));
        let saved = eng.serialize_to_string(&st);

        // Startup restore with awaiting_topology = true: w1 arrives as tiled before topology resolves.
        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
            .unwrap();
        eng2.await_topology();
        let mut st2 = WindowStore::default();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        assert!(!eng2.is_window_floating(w1));
        let mut inv = HashMap::default();
        inv.insert("disp-a".to_string(), vec![s1]);
        eng2.resolve_saved_spaces(
            &mut st2,
            &[(s1, "disp-a".to_string(), CGSize::new(1440., 900.))],
            1,
            &inv,
        );
        assert!(eng2.is_window_floating(w1));

        st2.window_mut(w1).unwrap().info.is_minimized = true;
        let susp_changed =
            eng2.handle_event(&mut st2, LayoutEvent::WindowSuspended(w1)).response.changed;
        assert!(
            susp_changed,
            "resolve_saved_spaces / settle_awaited_windows did not refresh floating_projection; WindowSuspended reported changed=false"
        );
    }

    #[test]
    fn app_closed_on_floating_workspace_reports_changed_false() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let w1 = win(7, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );

        st.remove_windows_for_app(7);
        let resp = eng.handle_event(&mut st, LayoutEvent::AppClosed(7)).response;
        assert!(
            resp.changed,
            "AppClosed for an app shown on a floating workspace reported changed=false (origin/main returns true)"
        );
    }

    #[test]
    fn inactive_and_minimized_floating_workspace_events_diverge_from_main() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ids = eng.workspaces.workspace_ids(s1);
        assert!(eng.set_workspace_floating(&st, ids[0], true));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );

        // Switch away to ws1 so floating ws0 is inactive.
        let _ = eng.activate_workspace(&mut st, s1, ids[1], None);
        st.window_mut(w1).unwrap().info.is_minimized = true;
        let susp_inactive =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed;
        st.window_mut(w1).unwrap().info.is_minimized = false;
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w1));
        let rem_inactive =
            eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;

        // On active floating ws0, minimise w2, then query space_with_window and remove w2.
        let _ = eng.activate_workspace(&mut st, s1, ids[0], None);
        let w2 = win(1, 2);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.test.App",
            "B",
            102,
            rect(10., 10., 400., 300.),
        );
        st.window_mut(w2).unwrap().info.is_minimized = true;
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w2));
        let sp_while_min = eng.space_with_window(&st, w2);
        let rem_while_min =
            eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w2)).response.changed;

        assert_eq!(
            (susp_inactive, rem_inactive, sp_while_min, rem_while_min),
            (true, true, Some(s1), true),
            "floating workspace membership events / lookup diverged from origin/main: \
             susp_inactive={susp_inactive} rem_inactive={rem_inactive} sp_while_min={sp_while_min:?} rem_while_min={rem_while_min}"
        );
    }

    #[test]
    fn window_removed_preserve_floating_leaves_hand_float_in_projection() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let _ = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.is_window_floating(w1));

        let r1 = eng
            .handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1))
            .response
            .changed;
        let sp_after = eng.space_with_window(&st, w1);
        let r2 = eng
            .handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1))
            .response
            .changed;
        let add_same = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w1)).response.changed;

        assert_eq!(
            (r1, sp_after, r2, add_same),
            (true, None, false, true),
            "WindowRemovedPreserveFloating on a hand float left floating_projection intact (origin/main clears active entry): \
             r1={r1} sp_after={sp_after:?} r2={r2} add_same={add_same}"
        );
    }

    #[test]
    fn restore_layout_checks_target_instead_of_owner_and_floats_matched_tile() {
        let s1 = SpaceId::new(10);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.ron");
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ids = eng.workspaces.workspace_ids(s1);

        // Saved layout: ws0 is FLOATING, ws1 is TILED holding tiled w1.
        assert!(eng.set_workspace_floating(&st, ids[0], true));
        let _ = eng.activate_workspace(&mut st, s1, ids[1], None);
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.test.App",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        assert!(!eng.is_window_floating(w1));
        eng.save_current_layout(path.clone(), &st, Some(s1)).unwrap();

        // Move w1 onto floating ws0 before restoring.
        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            s1,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(0),
                follow: true,
                window_id: Some(w1.idx.get()),
            },
        );
        assert_eq!(st.workspace_for_window(w1), Some(ids[0]));
        assert!(eng.is_window_floating(w1));

        // Restore space: w1 matches saved tiled w1 on tiled ws1.
        let _ = eng
            .restore_layout(
                path,
                RestoreRequest {
                    scope: RestoreScope::Space,
                    active_space: s1,
                    source: RestoreSource::CurrentSpace,
                },
                &[s1],
                &mut st,
                &LayoutSettings::default(),
            )
            .unwrap();

        let owner = st.workspace_for_window(w1).unwrap();
        let in_tree = tree(&eng, owner).contains(&w1);
        let r = reasons(&eng, w1);
        assert_eq!(owner, ids[1]);
        assert!(
            !r.0 && in_tree,
            "restore.rs:260 checked target (ws0, floating) instead of owner (ws1, tiled): \
             w1 on tiled ws1 has reasons={r:?} and in_tree={in_tree}"
        );
    }

    #[test]
    fn remap_space_per_display_leaves_wrong_floating_state_on_rehomed_windows() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let (s_old, s_new) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s_old, s_new]);

        // s_old ws0 is TILED, s_new ws0 is FLOATING with flag-only float w_flag.
        let ws_new0 = eng.workspaces.active_workspace(s_new).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_new0, true));
        let w_flag = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s_new,
            w_flag,
            "com.test.App",
            "F",
            101,
            rect(10., 10., 400., 300.),
        );
        assert_eq!(reasons(&eng, w_flag), (true, false, false));

        // s_old ws1 is FLOATING, s_new ws1 is TILED with tiled w_tiled.
        let ws_old1 = eng.workspaces.workspace_ids(s_old)[1];
        let ws_new1 = eng.workspaces.workspace_ids(s_new)[1];
        assert!(eng.set_workspace_floating(&st, ws_old1, true));
        let _ = eng.activate_workspace(&mut st, s_new, ws_new1, None);
        let w_tiled = win(1, 2);
        let _ = open_win(
            &mut eng,
            &mut st,
            s_new,
            w_tiled,
            "com.test.App",
            "T",
            102,
            rect(10., 10., 400., 300.),
        );
        assert_eq!(reasons(&eng, w_tiled), (false, false, false));

        // Remapping s_old -> s_new deletes s_new's workspaces and rehomes their windows onto s_old's.
        eng.remap_space(&mut st, s_old, s_new);
        let ws_a = st.workspace_for_window(w_flag).unwrap();
        let ws_b = st.workspace_for_window(w_tiled).unwrap();
        let (f1, h1, r1) = reasons(&eng, w_flag);
        let (f2, h2, r2) = reasons(&eng, w_tiled);
        assert_eq!(
            f1,
            h1 || r1 || eng.workspaces[ws_a].floating,
            "rehomed flag float on tiled ws violates invariant: ws.floating={} reasons=({f1},{h1},{r1})",
            eng.workspaces[ws_a].floating
        );
        assert_eq!(
            f2,
            h2 || r2 || eng.workspaces[ws_b].floating,
            "rehomed tiled window on floating ws violates invariant: ws.floating={} reasons=({f2},{h2},{r2})",
            eng.workspaces[ws_b].floating
        );
    }

    #[test]
    fn toggle_window_floating_with_other_command_space_unfloats_floating_workspace() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws2, true));

        let w2 = win(1, 2);
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w2,
            "com.test.App",
            "B",
            102,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s2, w2));
        assert_eq!(eng.focused_window(), Some(w2));

        // Command dispatched with command_space = Some(s1) (tiled display) while focus is on floating s2.
        let _ = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1, s2],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(
            eng.is_window_floating(w2) && !tree(&eng, ws1).contains(&w2),
            "ToggleWindowFloating(Some(tiled_space)) unfloated w2 on floating ws2 (is_floating={}) \
             and added it to ws1 tree ({:?})",
            eng.is_window_floating(w2),
            tree(&eng, ws1)
        );
    }

    #[test]
    fn parked_hand_float_never_clears_by_hand_when_floating_ws_becomes_active() {
        let (left, right) = (SpaceId::new(10), SpaceId::new(20));
        let screen = rect(0., 0., 1440., 900.);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[left, right]);
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let right_ws = eng.workspaces.workspace_ids(right);
        let ws_r1 = right_ws[1];
        assert!(eng.set_workspace_floating(&st, ws_r1, true));

        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            left,
            w1,
            "com.test.App",
            "Doc",
            101,
            rect(100., 100., 500., 400.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w1));
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(eng.floating.floated_by_hand(w1));

        // Park w1 on hidden floating ws_r1 (keeps by_hand while hidden).
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w1, ws_r1);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w1));
        assert!(eng.floating.floated_by_hand(w1));

        // Now show ws_r1 and lay w1 out there.
        let _ = eng.activate_workspace(&mut st, right, ws_r1, None);
        let _ = eng.calculate_layout_with_virtual_workspaces(
            &st,
            right,
            screen,
            &Default::default(),
            Default::default(),
            |w| st.window(w).map(|s| s.frame_monotonic),
            &[screen],
        );

        // Native-move w1 from active floating ws_r1 back to tiled left: must tile (as on origin/main).
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w1, ws_l);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w1));
        assert!(
            !eng.is_window_floating(w1),
            "hand float laid out by floating ws_r1 kept by_hand={} and stayed floating on tiled left",
            eng.floating.floated_by_hand(w1)
        );
    }

    #[test]
    fn tab_replace_colliding_with_pending_id_unfloats_live_window_on_match() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws2, true));

        let w_saved = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_saved,
            "com.app.A",
            "SavedDoc",
            501,
            rect(10., 10., 400., 300.),
        );
        let saved = eng.serialize_to_string(&st);

        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
            .unwrap();
        let mut st2 = WindowStore::default();

        // Live window on floating s2 undergoes native tab replacement onto ID (1, 1) while pending[(1, 1)] exists.
        let w_live_old = win(1, 9);
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s2,
            w_live_old,
            "com.app.B",
            "BrowserTab1",
            701,
            rect(20., 20., 500., 400.),
        );
        assert!(eng2.is_window_floating(w_live_old));
        st2.insert_window(
            w_saved,
            make_state_full(
                w_saved,
                "com.app.B",
                "BrowserTab2",
                702,
                rect(20., 20., 500., 400.),
            ),
        );
        st2.replace_window_identity(w_live_old, w_saved);
        eng2.transfer_persistent_window_identity(w_live_old, w_saved);
        assert!(eng2.is_window_floating(w_saved));

        // Now the real saved window "SavedDoc" arrives with new WindowId (3, 1) and matches pending[(1, 1)].
        let w_arrived = win(3, 1);
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w_arrived,
            "com.app.A",
            "SavedDoc",
            501,
            rect(10., 10., 400., 300.),
        );

        let live_ws = st2.workspace_for_window(w_saved).unwrap();
        assert!(eng2.workspaces[live_ws].floating);
        assert!(
            eng2.is_window_floating(w_saved),
            "matching pending[(1,1)] onto (3,1) called transfer_persistent_window_identity((1,1),(3,1)) \
             and unfloated live window (1,1) on floating workspace"
        );
    }

    #[test]
    fn removed_app_rule_restore_leaves_reasonless_float_that_tiles_on_drop() {
        let mut with_rule = VirtualWorkspaceSettings::default();
        with_rule.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let s1 = SpaceId::new(10);
        let mut eng = LayoutEngine::new(&with_rule, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let w1 = win(9, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.apple.Calculator",
            "Calc",
            901,
            rect(10., 10., 400., 300.),
        );
        assert_eq!(reasons(&eng, w1), (true, false, true));
        let saved = eng.serialize_to_string(&st);

        // Restart without the app rule.
        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
            .unwrap();
        let mut st2 = WindowStore::default();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.apple.Calculator",
            "Calc",
            901,
            rect(10., 10., 400., 300.),
        );
        let restored_reasons = reasons(&eng2, w1);
        let ws_flag = eng2.workspaces[st2.workspace_for_window(w1).unwrap()].floating;

        // Dropping it onto another tiled workspace keeps it floating.
        let ws1 = eng2.workspaces.workspace_ids(s1)[1];
        assert!(eng2.relocate_window_with_drop(&mut st2, &WorkspaceDropRequest {
            window: w1,
            workspace: ws1,
            target: None,
            frame: Some(rect(50., 50., 400., 300.)),
        },));
        let after_drop = reasons(&eng2, w1);

        assert!(
            (!restored_reasons.0 || restored_reasons.1 || restored_reasons.2 || ws_flag)
                && after_drop.0,
            "restoring a by_rule float after rule removal produced reasonless float {restored_reasons:?} \
             (ws_flag={ws_flag}), which then tiled on drop to {after_drop:?} (origin/main keeps it floating)"
        );
    }

    #[test]
    fn startup_restore_of_older_file_sets_by_hand_on_app_rule_float() {
        let mut with_rule = VirtualWorkspaceSettings::default();
        with_rule.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let s1 = SpaceId::new(10);
        let w1 = win(9, 1);

        // A file written before the reasons were saved: a saved file with by_rule stripped.
        let legacy = {
            let mut eng = LayoutEngine::new(&with_rule, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.apple.Calculator",
                "Calc",
                901,
                rect(10., 10., 400., 300.),
            );
            assert_eq!(reasons(&eng, w1), (true, false, true));
            let saved = eng.serialize_to_string(&st);
            let stripped = saved
                .replace(",reasons_saved:true", "")
                .replace(&format!("by_rule:[{}]", ron::to_string(&w1).unwrap()), "");
            assert_ne!(stripped, saved);
            stripped
        };

        // Startup restore with the app rule still active.
        let mut eng2 = LayoutEngine::deserialize_from_str(&legacy).unwrap();
        eng2.finish_loading(&with_rule, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.apple.Calculator",
            "Calc",
            901,
            rect(90., 90., 300., 400.),
        );
        assert_eq!(
            reasons(&eng2, w1),
            (true, false, true),
            "startup restore of older/origin-main file ran observe_window_for_persistence before \
             apply_app_rule_decision and falsely set by_hand=true on app-rule float: {:?}",
            reasons(&eng2, w1)
        );
    }

    #[test]
    fn startup_restore_readds_by_rule_on_flag_only_float() {
        let mut with_rule = VirtualWorkspaceSettings::default();
        with_rule.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&with_rule, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws1, true));
        let w1 = win(9, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.apple.Calculator",
            "Calc",
            901,
            rect(10., 10., 400., 300.),
        );
        assert_eq!(reasons(&eng, w1), (true, false, true));

        // Toggle flag OFF (tiles w1, clears by_rule) then ON (floats for flag only: (true, false, false)).
        assert!(eng.set_workspace_floating(&st, ws1, false));
        assert!(eng.set_workspace_floating(&st, ws1, true));
        assert_eq!(reasons(&eng, w1), (true, false, false));
        let saved = eng.serialize_to_string(&st);

        // Restart with the same config, then native-move w1 to tiled s2.
        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&with_rule, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.apple.Calculator",
            "Calc",
            901,
            rect(10., 10., 400., 300.),
        );
        let after_restart = reasons(&eng2, w1);
        let ws2_b = eng2.workspaces.active_workspace(s2).unwrap();
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowRemovedPreserveFloating(w1));
        eng2.workspaces.assign_window_to_workspace(&mut st2, s2, w1, ws2_b);
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowAdded(s2, w1));

        assert_eq!(
            (after_restart, eng2.is_window_floating(w1)),
            ((true, false, false), false),
            "startup restore re-applied by_rule on a saved flag-only float ({after_restart:?}), \
             causing native move to tiled space to keep it floating (is_floating={})",
            eng2.is_window_floating(w1)
        );
    }

    #[test]
    fn last_floating_focus_survives_load_and_forget_persisted_workspace() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        // A hand float over s2's tiles: a floating workspace's own windows do not set the
        // floating focus.
        let w_dead = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w_dead,
            "com.test.App",
            "Gone",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s2, w_dead));
        let _ = eng.handle_command(
            &mut st,
            Some(s2),
            &[s1, s2],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s2, w_dead));
        assert_eq!(eng.floating.last_focus(), Some(w_dead));
        let saved = eng.serialize_to_string(&st);

        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();

        // Deleting s2's workspace via remap_space calls forget_persisted_workspace, draining pending,
        // yet leaves floating.last_focus() pointing to the dead window w_dead.
        eng2.remap_space(&mut st2, s1, s2);
        assert!(eng2.persistence.pending.is_empty());

        let w_live = win(2, 1);
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s2,
            w_live,
            "com.test.Other",
            "Live",
            201,
            rect(10., 10., 400., 300.),
        );
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowFocused(s2, w_live));
        let resp = eng2.handle_command(
            &mut st2,
            Some(s2),
            &[s2],
            &Default::default(),
            LayoutCommand::ToggleFocusFloating,
        );
        assert_eq!(
            (eng2.floating.last_focus(), resp.focus_window),
            (None, None),
            "last_floating_focus named a dead forgotten pending window and ToggleFocusFloating focused it: \
             last_focus={:?}, focus_window={:?}",
            eng2.floating.last_focus(),
            resp.focus_window
        );
    }
}

#[cfg(test)]
/// Floating membership, hand records and floating focus through moves, minimising, layout
/// replacement and restores: the verifier's checks with their assertions as written.
mod verify_10_floating_repros {
    use super::*;
    use crate::common::config::{
        AppWorkspaceRule, LayoutMode, LayoutSettings, VirtualWorkspaceSettings, WorkspaceMode,
    };
    use crate::layout_engine::{LayoutCommand, LayoutEvent, WorkspaceDropRequest};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn make_state_full(
        w: WindowId,
        app: &str,
        title: &str,
        wsid: u32,
        frame: CGRect,
    ) -> WindowState {
        let mut s = live_state(w);
        s.info.bundle_id = Some(app.to_string());
        s.info.title = title.to_string();
        s.info.sys_id = Some(WindowServerId::new(wsid));
        s.info.frame = frame;
        s.frame_monotonic = frame;
        s
    }

    fn expose(eng: &mut LayoutEngine, st: &mut WindowStore, spaces: &[SpaceId]) {
        eng.workspaces.ensure_visible_spaces(spaces, spaces.len(), |_| None);
        for &s in spaces {
            let _ = eng.handle_event(st, LayoutEvent::SpaceExposed(s, CGSize::new(1440., 900.)));
        }
    }

    fn reasons(eng: &LayoutEngine, w: WindowId) -> (bool, bool, bool) {
        (
            eng.is_window_floating(w),
            eng.floating.floated_by_hand(w),
            eng.floating.floated_by_rule(w),
        )
    }

    fn open_win(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        w: WindowId,
        app: &str,
        title: &str,
        wsid: u32,
        frame: CGRect,
    ) -> crate::layout_engine::EventResponse {
        let state = make_state_full(w, app, title, wsid, frame);
        let info = crate::layout_engine::WindowLayoutInfo {
            window_id: w,
            title: Some(state.info.title.clone()),
            ax_role: state.info.ax_role.clone(),
            ax_subrole: state.info.ax_subrole.clone(),
            is_resizable: state.info.is_resizable,
            current_size: state.info.frame.size,
            min_size: state.info.min_size,
            max_size: state.info.max_size,
        };
        st.insert_window(w, state);
        let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = eng
            .assign_window_with_app_info(
                st,
                w,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some(app),
                    app_name: Some(app),
                    window_title: Some(title),
                    ax_role: None,
                    ax_subrole: None,
                    window_tags: None,
                    initial_size: Some(frame.size),
                },
                false,
            )
        else {
            panic!("assign failed for {w:?}");
        };
        eng.handle_event(
            st,
            LayoutEvent::WindowObserved(space, crate::layout_engine::ResolvedWindow {
                info,
                effects,
            }),
        )
        .response
    }

    fn reapply_title(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        w: WindowId,
        app: &str,
        new_title: &str,
    ) -> crate::layout_engine::EventResponse {
        st.window_mut(w).unwrap().info.title = new_title.to_string();
        let size = st.window(w).unwrap().frame_monotonic.size;
        let info = crate::layout_engine::WindowLayoutInfo {
            window_id: w,
            title: Some(new_title.to_string()),
            ax_role: None,
            ax_subrole: None,
            is_resizable: true,
            current_size: size,
            min_size: None,
            max_size: None,
        };
        let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = eng
            .assign_window_with_app_info(
                st,
                w,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some(app),
                    app_name: Some(app),
                    window_title: Some(new_title),
                    ax_role: None,
                    ax_subrole: None,
                    window_tags: None,
                    initial_size: None,
                },
                true,
            )
        else {
            panic!("reapply assign failed for {w:?}");
        };
        eng.handle_event(
            st,
            LayoutEvent::WindowObserved(space, crate::layout_engine::ResolvedWindow {
                info,
                effects,
            }),
        )
        .response
    }

    fn toggle_float_hand(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        w: WindowId,
    ) {
        let _ = eng.handle_event(st, LayoutEvent::WindowFocused(space, w));
        let _ = eng.handle_command(
            st,
            Some(space),
            &[space],
            &Default::default(),
            LayoutCommand::ToggleWindowFloating,
        );
    }

    /// A float kept by a preserve-floating removal takes part again wherever a move takes it.
    #[test]
    fn a_float_kept_by_a_native_move_rejoins_where_it_is_moved() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let screen = rect(0., 0., 1440., 900.);
        let w1 = win(1, 1);

        let mut results = Vec::new();

        // 1) move_window_to_space
        {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            assert!(
                eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1))
                    .response
                    .changed
            );
            assert!(eng.move_window_to_space(&mut st, s1, s2, screen.size, w1, true).changed);
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s2,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let in_layout = frames.iter().any(|(w, _)| *w == w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push(("move_window_to_space", sw, in_layout, rem));
        }

        // 2) MoveWindowToWorkspace
        {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: rift_protocol::WorkspaceSelector::Index(1),
                    follow: true,
                    window_id: Some(w1.idx.get()),
                },
            );
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s1,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push((
                "MoveWindowToWorkspace",
                sw,
                frames.iter().any(|(w, _)| *w == w1),
                rem,
            ));
        }

        // 3) relocate_window_to_active_workspace
        {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
            assert_eq!(
                eng.relocate_window_to_active_workspace(&mut st, w1, s2),
                Some(s1)
            );
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s2,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push((
                "relocate_window_to_active_workspace",
                sw,
                frames.iter().any(|(w, _)| *w == w1),
                rem,
            ));
        }

        // 4) move_active_workspace_to_space (PerDisplay)
        {
            let mut settings = VirtualWorkspaceSettings::default();
            settings.mode = WorkspaceMode::PerDisplay;
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
            let _ = eng.move_active_workspace_to_space(&mut st, s1, s2, screen.size);
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s2,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push((
                "move_active_workspace_to_space_per_display",
                sw,
                frames.iter().any(|(w, _)| *w == w1),
                rem,
            ));
        }

        // 5) relocate_window_with_drop
        {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let ws2 = eng.workspaces.active_workspace(s2).unwrap();
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
            assert!(eng.relocate_window_with_drop(&mut st, &WorkspaceDropRequest {
                window: w1,
                workspace: ws2,
                target: None,
                frame: Some(rect(20., 20., 400., 300.)),
            },));
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s2,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push((
                "relocate_window_with_drop",
                sw,
                frames.iter().any(|(w, _)| *w == w1),
                rem,
            ));
        }

        // 6) WindowObserved app-rule relocation (relocated == true skips add_window_to_layout)
        {
            let mut settings = VirtualWorkspaceSettings::default();
            settings.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.t.A".into()),
                title_regex: Some("^Move$".into()),
                workspace: Some(rift_protocol::WorkspaceSelector::Index(1)),
                floating: Some(true),
                ..Default::default()
            });
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "Stay",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::SwitchToWorkspace(1),
            );
            let _ = reapply_title(&mut eng, &mut st, s1, w1, "com.t.A", "Move");
            let frames = eng.calculate_layout_with_virtual_workspaces(
                &st,
                s1,
                screen,
                &Default::default(),
                Default::default(),
                |w| st.window(w).map(|s| s.frame_monotonic),
                &[screen],
            );
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            results.push((
                "WindowObserved_rule_relocate",
                sw,
                frames.iter().any(|(w, _)| *w == w1),
                rem,
            ));
        }

        let expected = vec![
            ("move_window_to_space", Some(s2), true, true),
            ("MoveWindowToWorkspace", Some(s1), true, true),
            ("relocate_window_to_active_workspace", Some(s2), true, true),
            (
                "move_active_workspace_to_space_per_display",
                Some(s2),
                true,
                true,
            ),
            ("relocate_window_with_drop", Some(s2), true, true),
            ("WindowObserved_rule_relocate", Some(s1), true, true),
        ];
        assert_eq!(
            results, expected,
            "relocate_window_to_workspace callers left detached float orphaned: {results:?}"
        );
    }

    /// A minimised tile of a workspace that starts floating is found where a move takes it.
    #[test]
    fn a_minimised_tile_of_a_newly_floating_workspace_is_found_after_a_move() {
        let s1 = SpaceId::new(10);
        let screen = rect(0., 0., 1440., 900.);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws_ids = eng.workspaces.workspace_ids(s1);
        assert!(eng.set_workspace_floating(&st, ws_ids[1], true));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        st.set_minimized_visibility(w1, true);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
        assert!(eng.set_workspace_floating(&st, ws_ids[0], true));
        st.set_minimized_visibility(w1, false);
        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            s1,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: rift_protocol::WorkspaceSelector::Index(1),
                follow: true,
                window_id: Some(w1.idx.get()),
            },
        );
        let frames = eng.calculate_layout_with_virtual_workspaces(
            &st,
            s1,
            screen,
            &Default::default(),
            Default::default(),
            |w| st.window(w).map(|s| s.frame_monotonic),
            &[screen],
        );
        assert_eq!(
            (
                eng.floating.is_member(w1),
                eng.space_with_window(&st, w1),
                frames.iter().any(|(w, _)| *w == w1)
            ),
            (true, Some(s1), true),
            "minimized tile detached by flag remained orphaned after unmin + MoveWindowToWorkspace"
        );
    }

    /// A minimised tile stays in its workspace when the workspace starts floating, as origin/main's
    /// floating layout kept it.
    #[test]
    fn a_minimised_tile_stays_a_member_when_its_workspace_starts_floating() {
        let s1 = SpaceId::new(10);
        // Case A: minimized tile -> flag on -> space_with_window & WindowRemoved
        let (sw_a, rem_a) = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            st.set_minimized_visibility(w1, true);
            assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed);
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            (sw, rem)
        };
        // Case B: minimized tile -> flag on -> AppClosed
        let app_b = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            st.set_minimized_visibility(w1, true);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
            assert!(eng.set_workspace_floating(&st, ws0, true));
            eng.handle_event(&mut st, LayoutEvent::AppClosed(w1.pid)).response.changed
        };
        // Case C: minimized on floating ws -> flag off -> flag on -> space_with_window & WindowRemoved
        let (sw_c, rem_c) = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            st.set_minimized_visibility(w1, true);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
            assert!(eng.set_workspace_floating(&st, ws0, false));
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            (sw, rem)
        };
        assert_eq!(
            (sw_a, rem_a, app_b, sw_c, rem_c),
            (Some(s1), true, true, Some(s1), true),
            "minimized tile floated by flag diverged from origin/main: \
             a=({sw_a:?}, {rem_a}), app_b={app_b}, c=({sw_c:?}, {rem_c})"
        );
    }

    /// A minimised float keeps sitting out through a layout mode switch, so unminimising it is a
    /// change.
    #[test]
    fn a_layout_mode_switch_keeps_a_minimised_float_sitting_out() {
        let s1 = SpaceId::new(10);
        // Path 1: minimized hand float on tiled bsp -> SetWorkspaceLayout(MasterStack) -> WindowAdded
        let add_tiled = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            st.set_minimized_visibility(w1, true);
            assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed);
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::SetWorkspaceLayout {
                    workspace: Some(0),
                    mode: LayoutMode::MasterStack,
                },
            );
            st.set_minimized_visibility(w1, false);
            eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w1)).response.changed
        };
        // Path 2: minimized float on floating ws -> update_virtual_workspace_settings mode change
        let add_floating_ws = {
            let settings = VirtualWorkspaceSettings::default();
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            st.set_minimized_visibility(w1, true);
            assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed);
            let mut new_settings = settings.clone();
            new_settings.workspace_rules.push(crate::common::config::WorkspaceLayoutRule {
                workspace: rift_protocol::WorkspaceSelector::Index(0),
                layout: Some(LayoutMode::MasterStack),
                display: None,
                floating: Some(true),
            });
            let plan = eng.workspaces.plan_settings_names(&new_settings, false).unwrap();
            eng.update_virtual_workspace_settings(&st, &new_settings, plan);
            st.set_minimized_visibility(w1, false);
            eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w1)).response.changed
        };
        assert_eq!(
            (add_tiled, add_floating_ws),
            (true, true),
            "replacing layout_system dropped inactive on minimized float: add_tiled={add_tiled}, add_floating_ws={add_floating_ws}"
        );
    }

    /// A minimised hand float keeps sitting out when a native layout is restored, so unminimising
    /// it is a change.
    #[test]
    fn a_restored_native_layout_keeps_a_minimised_float_sitting_out() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        let (w_t1, w_t2, w_fl) = (win(1, 1), win(1, 2), win(2, 1));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_t1,
            "com.t.T",
            "T1",
            101,
            rect(0., 0., 700., 900.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_t2,
            "com.t.T",
            "T2",
            102,
            rect(700., 0., 700., 900.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_fl,
            "com.t.F",
            "F1",
            201,
            rect(100., 100., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w_fl);
        eng.begin_native_reconcile(&st, &[(w_t2, s2)]);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_t2));
        eng.workspaces.assign_window_to_workspace(&mut st, s2, w_t2, ws2);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w_t2));
        eng.finish_native_reconcile(&st);

        st.set_minimized_visibility(w_fl, true);
        assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_fl)).response.changed);

        // Returning w_t2 restores the saved native layout tree, wiping w_fl from `inactive`.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_t2));
        eng.workspaces.assign_window_to_workspace(&mut st, s1, w_t2, ws1);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_t2));

        st.set_minimized_visibility(w_fl, false);
        let add_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_fl)).response.changed;
        assert!(
            add_changed,
            "restore_native_layout cleared inactive on minimized hand float so unminimize WindowAdded returned changed=false"
        );
    }

    /// A window that floated only for the flag, removed after the store dropped it, does not float
    /// on elsewhere.
    #[test]
    fn a_flag_float_the_store_dropped_does_not_travel() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws1, true));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        st.remove_window(w1);
        assert!(
            eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1))
                .response
                .changed
        );
        let mid_reasons = reasons(&eng, w1);
        let mid_departed = st.last_workspace_for_window(w1);

        st.insert_window(
            w1,
            make_state_full(w1, "com.t.A", "A", 101, rect(10., 10., 400., 300.)),
        );
        eng.workspaces.assign_window_to_workspace(&mut st, s2, w1, ws2);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w1));
        assert_eq!(
            (mid_reasons, mid_departed, reasons(&eng, w1)),
            ((false, false, false), None, (false, false, false)),
            "flag-only float dropped before WindowRemovedPreserveFloating survived as reasonless float: \
             mid={mid_reasons:?}, departed={mid_departed:?}, on_tiled={:?}",
            reasons(&eng, w1)
        );
    }

    /// A window given another identity keeps no departed workspace under either id.
    #[test]
    fn a_rekeyed_window_has_no_departed_workspace() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let (w_old, w_live) = (win(1, 1), win(1, 2));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_old,
            "com.t.A",
            "Old",
            101,
            rect(10., 10., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w_old);
        st.remove_window(w_old);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_old));

        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w_live,
            "com.t.A",
            "Live",
            102,
            rect(10., 10., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s2, w_live);
        st.replace_window_identity(w_live, w_old);
        eng.transfer_persistent_window_identity(w_live, w_old);
        assert_eq!(eng.space_with_window(&st, w_old), Some(s2));

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_old));
        let _ = st.remove_window_assignment(w_old);
        assert_eq!(
            eng.space_with_window(&st, w_old),
            None,
            "stale departed entry for dead window on s1 resurrected as space_with_window={:?}",
            eng.space_with_window(&st, w_old)
        );
    }

    /// Restoring at startup keeps hand records on a hidden floating workspace until it lays the
    /// windows out.
    #[test]
    fn startup_restore_keeps_hand_records_on_a_hidden_floating_workspace() {
        let s1 = SpaceId::new(10);
        let settings = VirtualWorkspaceSettings::default();
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws_ids = eng.workspaces.workspace_ids(s1);
        let (ws0, ws1) = (ws_ids[0], ws_ids[1]);
        let _ = eng.activate_workspace(&mut st, s1, ws1, None);
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.t.A",
            "Doc",
            101,
            rect(100., 100., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w1);
        let _ = eng.activate_workspace(&mut st, s1, ws0, None);
        assert!(eng.set_workspace_floating(&st, ws1, true));
        assert_eq!(reasons(&eng, w1), (true, true, false));
        let saved = eng.serialize_to_string(&st);

        // Startup restore via normal assign_window_with_app_info + WindowObserved
        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.t.A",
            "Doc",
            101,
            rect(100., 100., 400., 300.),
        );
        assert_eq!(
            reasons(&eng2, w1),
            (true, true, false),
            "startup restore wiped by_hand on still-hidden floating workspace: {:?}",
            reasons(&eng2, w1)
        );
    }

    /// Observing a hand float again on a hidden floating workspace keeps its hand record.
    #[test]
    fn observing_a_window_keeps_its_hand_record_on_a_hidden_floating_workspace() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws_ids = eng.workspaces.workspace_ids(s1);
        let (ws0, ws1) = (ws_ids[0], ws_ids[1]);
        let _ = eng.activate_workspace(&mut st, s1, ws1, None);
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.t.A",
            "Doc1",
            101,
            rect(100., 100., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w1);
        let _ = eng.activate_workspace(&mut st, s1, ws0, None);
        assert!(eng.set_workspace_floating(&st, ws1, true));
        assert_eq!(reasons(&eng, w1), (true, true, false));

        let _ = reapply_title(&mut eng, &mut st, s1, w1, "com.t.A", "Doc2");
        assert_eq!(
            reasons(&eng, w1),
            (true, true, false),
            "WindowObserved wiped by_hand on still-hidden floating workspace: {:?}",
            reasons(&eng, w1)
        );
    }

    /// A move off a floating workspace keeps floating the windows that float for their own reasons.
    #[test]
    fn a_move_off_a_floating_workspace_keeps_floats_with_their_own_reason() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));

        // Case A: app-rule float (`by_rule = true`) moved from floating ws0 to tiled ws1
        let rule_after = {
            let mut settings = VirtualWorkspaceSettings::default();
            settings.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.apple.Calculator".into()),
                floating: Some(true),
                ..Default::default()
            });
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.apple.Calculator",
                "Calc",
                101,
                rect(10., 10., 300., 300.),
            );
            assert_eq!(reasons(&eng, w1), (true, false, true));
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: rift_protocol::WorkspaceSelector::Index(1),
                    follow: true,
                    window_id: Some(w1.idx.get()),
                },
            );
            reasons(&eng, w1)
        };

        // Case B: hand float parked on hidden floating ws1 (`by_hand = true`) moved to tiled ws0
        let hand_after = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let ws_ids = eng.workspaces.workspace_ids(s1);
            let (ws0, ws1) = (ws_ids[0], ws_ids[1]);
            let _ = eng.activate_workspace(&mut st, s1, ws1, None);
            let w1 = win(2, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "Doc",
                201,
                rect(10., 10., 300., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.activate_workspace(&mut st, s1, ws0, None);
            assert!(eng.set_workspace_floating(&st, ws1, true));
            assert_eq!(reasons(&eng, w1), (true, true, false));
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: rift_protocol::WorkspaceSelector::Index(0),
                    follow: false,
                    window_id: Some(w1.idx.get()),
                },
            );
            reasons(&eng, w1)
        };

        assert_eq!(
            (rule_after, hand_after),
            ((true, false, true), (true, true, false)),
            "MoveWindowToWorkspace tiled windows with their own floating reasons: rule={rule_after:?}, hand={hand_after:?}"
        );
    }

    /// A minimised window rehomed by remap_space keeps sitting out.
    #[test]
    fn remap_space_keeps_a_rehomed_minimised_window_sitting_out() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws1, true));
        let w1 = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w1,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        st.set_minimized_visibility(w1, true);
        assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed);

        eng.remap_space(&mut st, s1, s2);
        st.set_minimized_visibility(w1, false);
        let add_changed =
            eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w1)).response.changed;
        assert!(
            add_changed,
            "remap_space unsuspended minimized rehomed window so unminimize WindowAdded returned changed=false"
        );
    }

    /// restore_layout forgets a floating focus on a saved window it drops.
    #[test]
    fn restore_layout_forgets_a_floating_focus_on_a_dropped_saved_window() {
        let s1 = SpaceId::new(10);
        let settings = VirtualWorkspaceSettings::default();
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        // A floating workspace's own windows do not set the floating focus, so the focused
        // float is a hand float over tiles.
        let w_dead = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_dead,
            "com.t.A",
            "Gone",
            101,
            rect(10., 10., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w_dead);
        assert_eq!(eng.floating.last_focus(), Some(w_dead));
        let saved_with_dead = eng.serialize_to_string(&st);

        let mut eng_empty = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st_empty = WindowStore::default();
        expose(&mut eng_empty, &mut st_empty, &[s1]);
        let empty_path = std::env::temp_dir().join("restore_dangling_focus.ron");
        eng_empty.save_current_layout(empty_path.clone(), &st_empty, Some(s1)).unwrap();

        let mut eng2 = LayoutEngine::deserialize_from_str(&saved_with_dead).unwrap();
        eng2.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();
        let _ = eng2
            .restore_layout(
                empty_path.clone(),
                RestoreRequest {
                    scope: RestoreScope::Workspace,
                    active_space: s1,
                    source: RestoreSource::CurrentSpace,
                },
                &[s1],
                &mut st2,
                &LayoutSettings::default(),
            )
            .unwrap();
        let _ = std::fs::remove_file(&empty_path);

        assert!(eng2.persistence.pending.is_empty());
        assert!(!eng2.is_window_floating(w_dead));
        assert_eq!(
            eng2.floating.last_focus(),
            None,
            "restore_layout dropped pending w_dead yet left floating.last_focus()={:?}",
            eng2.floating.last_focus()
        );
    }

    /// Discarding a saved window leaves the floating focus on a live window with the same id.
    #[test]
    fn a_discarded_saved_window_leaves_a_live_floating_focus_with_its_id() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut settings = VirtualWorkspaceSettings::default();
        settings.mode = WorkspaceMode::PerDisplay;
        let w_id = win(1, 1);

        // Save a file with w_id on s1
        let mut eng_save = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st_save = WindowStore::default();
        expose(&mut eng_save, &mut st_save, &[s1, s2]);
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w_id,
            "com.t.Old",
            "OldOnS1",
            101,
            rect(10., 10., 400., 300.),
        );
        let path = std::env::temp_dir().join("collide_focus.ron");
        eng_save.save_current_layout(path.clone(), &st_save, Some(s1)).unwrap();

        // Case A: w_id is a live focused floating window on untouched floating s2
        let lf_other_display = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            // A floating workspace's own windows do not set the floating focus, so the focused
            // float is a hand float over tiles.
            let _ = open_win(
                &mut eng,
                &mut st,
                s2,
                w_id,
                "com.t.Live",
                "LiveOnS2",
                202,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s2, w_id);
            assert_eq!(eng.floating.last_focus(), Some(w_id));
            let _ = eng
                .restore_layout(
                    path.clone(),
                    RestoreRequest {
                        scope: RestoreScope::Workspace,
                        active_space: s1,
                        source: RestoreSource::CurrentSpace,
                    },
                    &[s1, s2],
                    &mut st,
                    &LayoutSettings::default(),
                )
                .unwrap();
            eng.floating.last_focus()
        };

        // Case B: w_id is a live focused hand float on s1 whose fingerprint does not match the saved slot
        let lf_same_space = {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w_id,
                "com.t.New",
                "NewOnS1",
                999,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w_id);
            assert_eq!(eng.floating.last_focus(), Some(w_id));
            let _ = eng
                .restore_layout(
                    path.clone(),
                    RestoreRequest {
                        scope: RestoreScope::Workspace,
                        active_space: s1,
                        source: RestoreSource::CurrentSpace,
                    },
                    &[s1],
                    &mut st,
                    &LayoutSettings::default(),
                )
                .unwrap();
            assert!(eng.is_window_floating(w_id));
            eng.floating.last_focus()
        };
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            (lf_other_display, lf_same_space),
            (Some(w_id), Some(w_id)),
            "discard_saved_window wiped live floating.last_focus(): other_display={lf_other_display:?}, same_space={lf_same_space:?}"
        );
    }

    /// A title change that matches a tile to a saved float is a change.
    #[test]
    fn a_title_change_that_matches_a_saved_float_is_a_change() {
        let s1 = SpaceId::new(10);
        let settings = VirtualWorkspaceSettings::default();
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws_ids = eng.workspaces.workspace_ids(s1);
        let _ = eng.activate_workspace(&mut st, s1, ws_ids[1], None);
        let w_saved = win(1, 9);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_saved,
            "com.t.App",
            "TargetTitle",
            999,
            rect(50., 50., 500., 400.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w_saved);
        let _ = eng.activate_workspace(&mut st, s1, ws_ids[0], None);
        let saved = eng.serialize_to_string(&st);

        let mut eng2 = LayoutEngine::deserialize_from_str(&saved).unwrap();
        eng2.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st2 = WindowStore::default();
        let w_live = win(2, 1);
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w_live,
            "com.t.App",
            "Initial",
            201,
            rect(50., 50., 500., 400.),
        );
        assert!(!eng2.is_window_floating(w_live));

        let resp = reapply_title(&mut eng2, &mut st2, s1, w_live, "com.t.App", "TargetTitle");
        assert!(eng2.is_window_floating(w_live));
        assert!(
            resp.changed,
            "WindowObserved returned changed=false after matching pending saved float on another workspace"
        );
    }

    /// A claimed window that floated for the flag tiles when it is readmitted after the flag went
    /// off.
    #[test]
    fn a_claimed_flag_float_tiles_when_readmitted_after_the_flag_goes() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));

        // Case A: flag turned off while window is claimed
        let r_flag_off = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let ws0 = eng.workspaces.active_workspace(s1).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
            st.insert_claim(
                w1,
                crate::model::window_store::ClaimOwner(1),
                rift_protocol::WindowClaimFlags::empty(),
            );
            assert!(eng.set_workspace_floating(&st, ws0, false));
            let claim = st.remove_claim(w1).unwrap();
            let ws_ret = claim.workspace().unwrap();
            st.assign_window_to_workspace(w1, ws_ret);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w1));
            assert!(!eng.workspaces[ws_ret].floating);
            reasons(&eng, w1)
        };

        // Case B: PerDisplay remap_space remaps claim.workspace from deleted floating ws to tiled ws
        let r_remap = {
            let mut settings = VirtualWorkspaceSettings::default();
            settings.mode = WorkspaceMode::PerDisplay;
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1, s2]);
            let ws2 = eng.workspaces.active_workspace(s2).unwrap();
            assert!(eng.set_workspace_floating(&st, ws2, true));
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s2,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
            st.insert_claim(
                w1,
                crate::model::window_store::ClaimOwner(1),
                rift_protocol::WindowClaimFlags::empty(),
            );
            // Deletes floating ws2 on s2 and remaps claim.workspace to tiled ws1 (moved to s2)
            eng.remap_space(&mut st, s1, s2);
            let claim = st.remove_claim(w1).unwrap();
            let ws_ret = claim.workspace().unwrap();
            st.assign_window_to_workspace(w1, ws_ret);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w1));
            assert!(!eng.workspaces[ws_ret].floating);
            reasons(&eng, w1)
        };

        assert_eq!(
            (r_flag_off, r_remap),
            ((false, false, false), (false, false, false)),
            "claimed flag-only float survived onto tiled workspace with no reason: flag_off={r_flag_off:?}, remap={r_remap:?}"
        );
    }

    /// Events on suspended and sitting-out hand floats report changes as origin/main does.
    #[test]
    fn hand_float_events_report_changes_as_main_does() {
        let s1 = SpaceId::new(10);
        // Active hand float -> WindowSuspended -> space_with_window, WindowRemoved
        let (sw_susp, rem_after_susp) = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            st.set_minimized_visibility(w1, true);
            assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed);
            let sw = eng.space_with_window(&st, w1);
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            (sw, rem)
        };
        // Inactive hand float -> WindowSuspended, WindowRemoved
        let (inact_susp, inact_rem) = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::SwitchToWorkspace(1),
            );
            let susp = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1)).response.changed;
            let rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
            (susp, rem)
        };
        // Active hand float -> AppClosed
        let app_closed = {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let w1 = win(1, 1);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.t.A",
                "A",
                101,
                rect(10., 10., 400., 300.),
            );
            toggle_float_hand(&mut eng, &mut st, s1, w1);
            eng.handle_event(&mut st, LayoutEvent::AppClosed(w1.pid)).response.changed
        };
        // origin/main returns (None, false, false, false, false)
        assert_eq!(
            (sw_susp, rem_after_susp, inact_susp, inact_rem, app_closed),
            (None, false, false, false, false),
            "hand float on tiled workspace diverged from origin/main active_floating_windows: \
             sw_susp={sw_susp:?}, rem_after_susp={rem_after_susp}, inact_susp={inact_susp}, inact_rem={inact_rem}, app_closed={app_closed}"
        );
    }

    /// toggle_focus_floating from a tile goes to a float shown over that display's tiles, never
    /// to the float focused last on another display.
    #[test]
    fn toggle_focus_floating_stays_on_the_display_it_is_pressed_on() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let (t1, f1, t2, f2) = (win(1, 1), win(1, 2), win(2, 1), win(2, 2));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            t1,
            "com.t.A",
            "T1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            f1,
            "com.t.A",
            "F1",
            102,
            rect(20., 20., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            t2,
            "com.t.B",
            "T2",
            201,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            f2,
            "com.t.B",
            "F2",
            202,
            rect(20., 20., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, f1);
        toggle_float_hand(&mut eng, &mut st, s2, f2);
        assert_eq!(eng.floating.last_focus(), Some(f2));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, t1));
        let resp = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1, s2],
            &Default::default(),
            LayoutCommand::ToggleFocusFloating,
        );
        assert_eq!(
            resp.focus_window,
            Some(f1),
            "toggle_focus_floating left the display"
        );
    }

    /// The flag going off leaves the focused window selected, also when it floated by hand over
    /// the tiles, whose selection was another window, when the flag went on.
    #[test]
    fn flag_off_selects_the_focused_window_not_the_old_tile_selection() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws = eng.workspaces.active_workspace(s1).unwrap();
        let (t1, t2, f3) = (win(1, 1), win(1, 2), win(1, 3));
        for (w, sys) in [(t1, 101), (t2, 102), (f3, 103)] {
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w,
                "com.t.A",
                "W",
                sys,
                rect(10., 10., 400., 300.),
            );
        }
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, t1));
        toggle_float_hand(&mut eng, &mut st, s1, f3);
        assert_eq!(eng.focused_window, Some(f3));
        assert!(eng.set_workspace_floating(&st, ws, true));
        assert!(eng.set_workspace_floating(&st, ws, false));
        let layout = eng.workspaces.active_layout(s1, ws).unwrap();
        assert_eq!(
            eng.workspaces[ws].layout_system.selected_window(layout),
            Some(f3)
        );
    }

    /// A window the store places on a workspace again is no longer a departed one: once its
    /// assignment goes, it has no workspace left to be found on.
    #[test]
    fn a_window_placed_again_is_not_departed() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        let w = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        st.remove_window(w);
        assert!(st.last_workspace_for_window(w).is_some());
        st.assign_window_to_workspace(w, ws2);
        st.remove_window_assignment(w);
        assert_eq!(st.last_workspace_for_window(w), None);
    }

    /// Observing a floating workspace's window again, with nothing about it changed, is no
    /// change: the workspace keeps holding it where it was.
    #[test]
    fn reobserving_a_floating_workspace_window_is_no_change() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws, true));
        let w = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        let resp = reapply_title(&mut eng, &mut st, s1, w, "com.t.A", "B");
        assert!(
            !resp.changed,
            "a title change on a floating workspace reported a change"
        );
    }

    /// A hand float moved onto a hidden floating workspace keeps its hand record until that
    /// workspace lays it out, so moved on to a tiled workspace first it still floats.
    #[test]
    fn a_hand_float_passing_through_a_hidden_floating_workspace_keeps_floating() {
        let s1 = SpaceId::new(10);
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let hidden = eng.workspaces.workspace_ids(s1)[1];
        assert!(eng.set_workspace_floating(&st, hidden, true));
        let w = win(1, 1);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w,
            "com.t.A",
            "A",
            101,
            rect(10., 10., 400., 300.),
        );
        toggle_float_hand(&mut eng, &mut st, s1, w);
        for index in [1, 2] {
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                s1,
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: rift_protocol::WorkspaceSelector::Index(index),
                    follow: false,
                    window_id: Some(w.idx.get()),
                },
            );
        }
        assert!(
            eng.floating.is_floating(w),
            "a hand float that passed through a hidden floating workspace tiled"
        );
    }

    /// A floating workspace keeps no native layout (remember_native_departure skips it), so a
    /// window returning to it restores none, and a minimised float there keeps sitting out:
    /// unminimising it is a change.
    #[test]
    fn a_window_returning_to_a_floating_workspace_keeps_a_minimised_float_sitting_out() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws1 = eng.workspaces.active_workspace(s1).unwrap();
        let ws2 = eng.workspaces.active_workspace(s2).unwrap();
        let (w_t1, w_t2, w_fl) = (win(1, 1), win(1, 2), win(2, 1));
        for (w, app, sys) in [
            (w_t1, "com.t.T", 101),
            (w_t2, "com.t.T", 102),
            (w_fl, "com.t.F", 201),
        ] {
            let _ = open_win(&mut eng, &mut st, s1, w, app, "W", sys, rect(0., 0., 700., 900.));
        }
        assert!(eng.set_workspace_floating(&st, ws1, true));
        eng.begin_native_reconcile(&st, &[(w_t2, s2)]);
        assert!(!eng.native_layouts.contains_key(&ws1));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_t2));
        eng.workspaces.assign_window_to_workspace(&mut st, s2, w_t2, ws2);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s2, w_t2));
        eng.finish_native_reconcile(&st);

        st.set_minimized_visibility(w_fl, true);
        assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_fl)).response.changed);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_t2));
        eng.workspaces.assign_window_to_workspace(&mut st, s1, w_t2, ws1);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_t2));

        st.set_minimized_visibility(w_fl, false);
        assert!(
            eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_fl)).response.changed,
            "the restored native layout took the minimised float back in"
        );
    }
}

/// Floating workspaces: membership, order, focus and restore. The verifier's checks with their
/// assertions as written.
#[cfg(test)]
mod verify_11_floating_repros {
    use rift_protocol::WindowClaimFlags;

    use super::*;
    use crate::common::config::{
        AppWorkspaceRule, GapSettings, LayoutMode, LayoutSettings, VirtualWorkspaceSettings,
        WorkspaceMode,
    };
    use crate::layout_engine::engine::WindowRelocation;
    use crate::layout_engine::systems::WindowQuery;
    use crate::layout_engine::{
        Direction, LayoutCommand, LayoutEvent, WindowDropAction, WindowDropRequest,
    };
    use crate::model::window_store::ClaimOwner;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn screen() -> CGRect { rect(0., 0., 1440., 900.) }

    fn ls_for(mode: LayoutMode) -> LayoutSettings {
        LayoutSettings {
            mode,
            ..LayoutSettings::default()
        }
    }

    fn make_state(w: WindowId, app: &str, title: &str, wsid: u32, frame: CGRect) -> WindowState {
        let mut s = live_state(w);
        s.info.bundle_id = Some(app.to_string());
        s.info.title = title.to_string();
        s.info.sys_id = Some(WindowServerId::new(wsid));
        s.info.frame = frame;
        s.frame_monotonic = frame;
        s
    }

    fn expose(eng: &mut LayoutEngine, st: &mut WindowStore, spaces: &[SpaceId]) {
        eng.workspaces.ensure_visible_spaces(spaces, spaces.len(), |_| None);
        for &s in spaces {
            let _ = eng.handle_event(st, LayoutEvent::SpaceExposed(s, CGSize::new(1440., 900.)));
        }
    }

    fn open_win(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        w: WindowId,
        app: &str,
        title: &str,
        wsid: u32,
        frame: CGRect,
    ) -> crate::layout_engine::EventResponse {
        let state = make_state(w, app, title, wsid, frame);
        let info = crate::layout_engine::WindowLayoutInfo {
            window_id: w,
            title: Some(state.info.title.clone()),
            ax_role: state.info.ax_role.clone(),
            ax_subrole: state.info.ax_subrole.clone(),
            is_resizable: state.info.is_resizable,
            current_size: state.info.frame.size,
            min_size: state.info.min_size,
            max_size: state.info.max_size,
        };
        st.insert_window(w, state);
        let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = eng
            .assign_window_with_app_info(
                st,
                w,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some(app),
                    app_name: Some(app),
                    window_title: Some(title),
                    ax_role: None,
                    ax_subrole: None,
                    window_tags: None,
                    initial_size: Some(frame.size),
                },
                false,
            )
        else {
            panic!("assign failed for {w:?}");
        };
        eng.handle_event(
            st,
            LayoutEvent::WindowObserved(space, crate::layout_engine::ResolvedWindow {
                info,
                effects,
            }),
        )
        .response
    }

    fn do_layout(
        eng: &mut LayoutEngine,
        st: &WindowStore,
        space: SpaceId,
    ) -> Vec<(WindowId, CGRect)> {
        let sc = screen();
        let gaps = eng.layout_settings.gaps.clone();
        eng.calculate_layout_with_virtual_workspaces(
            st,
            space,
            sc,
            &gaps,
            Default::default(),
            |w| st.window(w).map(|s| s.frame_monotonic),
            &[sc],
        )
    }

    fn make_hand_float(eng: &mut LayoutEngine, st: &mut WindowStore, space: SpaceId, w: WindowId) {
        let _ = eng.handle_event(st, LayoutEvent::WindowFocused(space, w));
        let mut frames = HashMap::default();
        frames.insert(space, screen());
        let _ = eng.handle_command(
            st,
            Some(space),
            &[space],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
    }

    fn unique_tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rift_floating_repro_{name}_{}.ron", std::process::id()))
    }

    /// Tiling queries on a floating workspace find nothing: it holds its windows untiled.
    #[test]
    fn a_floating_workspace_answers_tiling_queries_with_nothing() {
        let s1 = SpaceId::new(10);
        let (w1, w2) = (win(1, 1), win(1, 2));
        let gaps = GapSettings::default();

        // A bsp workspace that floats: no tiles from calculate_layout or workspace_frames, and no
        // tiled targets for moves or drop previews.
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let ws1 = eng.workspaces.workspace_id_at(s1, Some(1)).unwrap();
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng.activate_workspace(&mut st, s1, ws1, None);
        assert!(eng.set_workspace_floating(&st, ws0, true));

        let mut failures = Vec::new();
        let wf = eng.workspace_frames(&st, s1, ws0, screen(), &gaps, Default::default());
        if wf
            .values()
            .any(|r| (r.size.width - 720.).abs() < 1. && (r.size.height - 900.).abs() < 1.)
        {
            failures.push("workspace_frames returned 720x900 BSP splits for inactive floating ws");
        }

        let _ = eng.activate_workspace(&mut st, s1, ws0, None);
        let cl = eng.calculate_layout(s1, screen(), &gaps, Default::default());
        if cl
            .iter()
            .any(|(_, r)| (r.size.width - 720.).abs() < 1. && (r.size.height - 900.).abs() < 1.)
        {
            failures.push("calculate_layout returned 720x900 BSP splits for active floating ws");
        }
        if eng.source_move_neighbors(s1, w1) != [false; 4] {
            failures.push("source_move_neighbors != [false; 4] on floating ws");
        }
        if eng
            .drop_preview_frame(
                s1,
                w1,
                w2,
                WindowDropAction::Swap,
                screen(),
                None,
                &Default::default(),
            )
            .is_some()
        {
            failures.push("drop_preview_frame returned Some on floating ws");
        }

        // A scrolling workspace that floats: no scrolling frames or animation settings.
        let mut eng_sc = LayoutEngine::new(
            &VirtualWorkspaceSettings::default(),
            &ls_for(LayoutMode::Scrolling),
        );
        let mut st_sc = WindowStore::default();
        expose(&mut eng_sc, &mut st_sc, &[s1]);
        let ws0_sc = eng_sc.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng_sc.set_workspace_floating(&st_sc, ws0_sc, true));
        let _ = open_win(
            &mut eng_sc,
            &mut st_sc,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng_sc,
            &mut st_sc,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(500., 10., 400., 300.),
        );
        if !eng_sc.logical_window_frames(s1, ws0_sc, screen(), &gaps).is_empty() {
            failures.push("logical_window_frames non-empty on floating scrolling ws");
        }
        if eng_sc.layout_specific_animate_settings(s1).is_some() {
            failures
                .push("layout_specific_animate_settings returned Some on floating scrolling ws");
        }
        assert!(
            failures.is_empty(),
            "floating workspace queries leaked hidden layout_system: {failures:?}"
        );
    }
    /// A workspace that starts floating keeps no tiled fullscreen or stack group from its layout.
    #[test]
    fn a_floating_workspace_keeps_no_tiled_fullscreen_or_stack_groups() {
        let s1 = SpaceId::new(10);
        let (w1, w2, w3) = (win(1, 1), win(1, 2), win(2, 1));
        let gaps = GapSettings::default();
        let mut frames = HashMap::default();
        frames.insert(s1, screen());

        // A tiled fullscreen window is not fullscreen once its workspace floats.
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let _ = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::ToggleFullscreen,
        );
        assert!(eng.active_workspace_for_space_has_fullscreen(s1));

        let mut failures = Vec::new();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        if eng.active_workspace_for_space_has_fullscreen(s1)
            || eng.workspace_has_fullscreen(s1, ws0, &[w1, w2])
        {
            failures.push("stale tiled fullscreen stayed true after flag on");
        }

        // A stacked master_stack publishes no stack-tab groups once its workspace floats.
        let mut eng_ms = LayoutEngine::new(
            &VirtualWorkspaceSettings::default(),
            &ls_for(LayoutMode::MasterStack),
        );
        let mut st_ms = WindowStore::default();
        expose(&mut eng_ms, &mut st_ms, &[s1]);
        let ws0_ms = eng_ms.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w3,
            "com.b.B",
            "W3",
            103,
            rect(90., 90., 400., 300.),
        );
        assert!(eng_ms.apply_window_drop(WindowDropRequest {
            space: s1,
            source: w2,
            target: w1,
            action: WindowDropAction::Stack,
        }));
        assert_eq!(
            eng_ms.collect_group_containers(s1, screen(), &gaps, Default::default()).len(),
            1
        );
        assert!(eng_ms.set_workspace_floating(&st_ms, ws0_ms, true));
        if !eng_ms
            .collect_group_containers(s1, screen(), &gaps, Default::default())
            .is_empty()
        {
            failures
                .push("floating master_stack ws still published phantom stack-tab group container");
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// Tiling commands on a floating workspace change no layout and report no change.
    #[test]
    fn tiling_commands_leave_a_floating_workspace_alone() {
        let s1 = SpaceId::new(10);
        let (w1, w2, w3) = (win(1, 1), win(1, 2), win(2, 1));
        let mut frames = HashMap::default();
        frames.insert(s1, screen());

        // ToggleFocusFloating on a floating workspace moves no focus and raises nothing.
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(500., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let mut failures = Vec::new();
        let r_toggle = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::ToggleFocusFloating,
        );
        if (r_toggle.focus_window, r_toggle.raise_windows.len()) != (None, 0) {
            failures.push(format!(
                "ToggleFocusFloating returned focus={:?} raise={}",
                r_toggle.focus_window,
                r_toggle.raise_windows.len()
            ));
        }

        // Scrolling commands on a floating scrolling workspace hit no boundary and change nothing.
        let mut eng_sc = LayoutEngine::new(
            &VirtualWorkspaceSettings::default(),
            &ls_for(LayoutMode::Scrolling),
        );
        let mut st_sc = WindowStore::default();
        expose(&mut eng_sc, &mut st_sc, &[s1]);
        let ws0_sc = eng_sc.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng_sc,
            &mut st_sc,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng_sc,
            &mut st_sc,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(500., 10., 400., 300.),
        );
        let _ = do_layout(&mut eng_sc, &st_sc, s1);
        assert!(eng_sc.set_workspace_floating(&st_sc, ws0_sc, true));
        let _ = eng_sc.handle_event(&mut st_sc, LayoutEvent::WindowFocused(s1, w1));
        let r_scroll = eng_sc.handle_command(
            &mut st_sc,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::ScrollStrip { delta: 5000.0 },
        );
        let r_snap =
            eng_sc.handle_command(&mut st_sc, Some(s1), &[s1], &frames, LayoutCommand::SnapStrip);
        let r_preset = eng_sc.handle_command(
            &mut st_sc,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::SwitchPresetColumnWidth { backwards: false },
        );
        if (
            r_scroll.boundary_hit,
            r_snap.changed,
            r_snap.focus_window,
            r_preset.changed,
        ) != (None, false, None, false)
        {
            failures.push(format!(
                "Scrolling commands active on floating ws: bnd={:?} snap=({},{:?}) preset={}",
                r_scroll.boundary_hit, r_snap.changed, r_snap.focus_window, r_preset.changed
            ));
        }

        // master_stack rotation and MoveStackTab on a floating master_stack workspace change nothing.
        let mut eng_ms = LayoutEngine::new(
            &VirtualWorkspaceSettings::default(),
            &ls_for(LayoutMode::MasterStack),
        );
        let mut st_ms = WindowStore::default();
        expose(&mut eng_ms, &mut st_ms, &[s1]);
        let ws0_ms = eng_ms.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = open_win(
            &mut eng_ms,
            &mut st_ms,
            s1,
            w3,
            "com.b.B",
            "W3",
            103,
            rect(90., 90., 400., 300.),
        );
        assert!(eng_ms.apply_window_drop(WindowDropRequest {
            space: s1,
            source: w2,
            target: w1,
            action: WindowDropAction::Stack,
        }));
        assert!(eng_ms.set_workspace_floating(&st_ms, ws0_ms, true));
        let r_tab = eng_ms.handle_command(
            &mut st_ms,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::MoveStackTab {
                window: rift_protocol::WindowId { pid: w2.pid, idx: w2.idx.get() },
                target: rift_protocol::WindowId { pid: w1.pid, idx: w1.idx.get() },
            },
        );
        let r_rot = eng_ms.handle_command(
            &mut st_ms,
            Some(s1),
            &[s1],
            &frames,
            LayoutCommand::RotateMasterStackNext,
        );
        if (r_rot.changed, r_tab.changed) != (false, false) {
            failures.push(format!(
                "MasterStack rotate={} MoveStackTab={} on floating ws",
                r_rot.changed, r_tab.changed
            ));
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
    /// A window resized on a floating workspace changes no tiling tree.
    #[test]
    fn a_resize_on_a_floating_workspace_changes_no_tree() {
        let s1 = SpaceId::new(10);
        let (w1, w2) = (win(1, 1), win(1, 2));
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(0., 0., 720., 900.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(720., 0., 720., 900.),
        );
        assert!(eng.set_workspace_floating(&st, ws0, true));

        let lay = eng.workspaces.active_layout(s1, ws0).unwrap();
        let before = eng.workspaces[ws0].layout_system.calculate_layout(
            lay,
            screen(),
            0.0,
            &Default::default(),
            &Default::default(),
            Default::default(),
        );
        let screens: std::sync::Arc<[(SpaceId, CGRect, Option<String>)]> =
            std::sync::Arc::from([(s1, screen(), None)]);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowResized {
            wid: w1,
            old_frame: rect(0., 0., 720., 900.),
            new_frame: rect(0., 0., 1000., 900.),
            screens,
        });
        let after = eng.workspaces[ws0].layout_system.calculate_layout(
            lay,
            screen(),
            0.0,
            &Default::default(),
            &Default::default(),
            Default::default(),
        );
        assert_eq!(
            before, after,
            "WindowResized on a floating workspace mutated the hidden BSP split tree"
        );
    }

    /// restore_layout keeps a minimised hand float sitting out, as on origin/main.
    #[test]
    fn restore_layout_keeps_a_minimised_hand_float_sitting_out() {
        let s1 = SpaceId::new(10);
        let (w_tile, w_hand) = (win(1, 1), win(1, 2));
        for matched in [true, false] {
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
            let mut st = WindowStore::default();
            expose(&mut eng, &mut st, &[s1]);
            let _ = open_win(
                &mut eng,
                &mut st,
                s1,
                w_tile,
                "com.a.A",
                "Tile",
                101,
                rect(10., 10., 400., 300.),
            );
            if matched {
                let _ = open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    w_hand,
                    "com.a.A",
                    "Hand",
                    102,
                    rect(100., 100., 400., 300.),
                );
                make_hand_float(&mut eng, &mut st, s1, w_hand);
                let _ = do_layout(&mut eng, &st, s1);
            }
            let tmp = unique_tmp(&format!("restore_min_hand_{matched}"));
            eng.save_current_layout(tmp.clone(), &st, Some(s1)).unwrap();

            if !matched {
                let _ = open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    w_hand,
                    "com.a.A",
                    "Hand",
                    102,
                    rect(100., 100., 400., 300.),
                );
                make_hand_float(&mut eng, &mut st, s1, w_hand);
                let _ = do_layout(&mut eng, &st, s1);
            }
            st.window_mut(w_hand).unwrap().info.is_minimized = true;
            st.set_minimized_visibility(w_hand, true);
            assert!(
                eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_hand)).response.changed
            );
            assert_eq!(eng.space_with_window(&st, w_hand), None);

            let _ = eng
                .restore_layout(
                    tmp.clone(),
                    RestoreRequest {
                        scope: RestoreScope::Workspace,
                        active_space: s1,
                        source: RestoreSource::SavedActiveSpace,
                    },
                    &[s1],
                    &mut st,
                    &ls_for(LayoutMode::Bsp),
                )
                .unwrap();
            let _ = std::fs::remove_file(&tmp);

            let sw_post = eng.space_with_window(&st, w_hand);
            st.window_mut(w_hand).unwrap().info.is_minimized = false;
            st.set_minimized_visibility(w_hand, false);
            let ch_unmin =
                eng.handle_event(&mut st, LayoutEvent::WindowAdded(s1, w_hand)).response.changed;
            assert_eq!(
                (sw_post, ch_unmin),
                (None, true),
                "matched={matched}: restore_layout wiped inactive on minimized hand float \
                 (origin/main: space_with_window=None, unminimize changed=true)"
            );
        }
    }
    /// A minimised window the file does not match stays sitting out on a restored floating
    /// workspace, as on origin/main.
    #[test]
    fn restore_layout_keeps_an_unmatched_minimised_window_of_a_floating_workspace_sitting_out() {
        let s1 = SpaceId::new(10);
        let (w1, w2) = (win(1, 1), win(1, 2));

        let mut eng_save =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st_save = WindowStore::default();
        expose(&mut eng_save, &mut st_save, &[s1]);
        let ws_save = eng_save.workspaces.active_workspace(s1).unwrap();
        assert!(eng_save.set_workspace_floating(&st_save, ws_save, true));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w1,
            "com.a.A",
            "Saved",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = do_layout(&mut eng_save, &st_save, s1);
        let tmp = unique_tmp("restore_unmatched_min_fl");
        eng_save.save_current_layout(tmp.clone(), &st_save, Some(s1)).unwrap();

        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "Saved",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.b.B",
            "UnmatchedMin",
            102,
            rect(50., 50., 400., 300.),
        );
        st.window_mut(w2).unwrap().info.is_minimized = true;
        st.set_minimized_visibility(w2, true);
        assert!(eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w2)).response.changed);

        let _ = eng
            .restore_layout(
                tmp.clone(),
                RestoreRequest {
                    scope: RestoreScope::Workspace,
                    active_space: s1,
                    source: RestoreSource::SavedActiveSpace,
                },
                &[s1],
                &mut st,
                &ls_for(LayoutMode::Bsp),
            )
            .unwrap();
        let _ = std::fs::remove_file(&tmp);

        let sw_post = eng.space_with_window(&st, w2);
        let ch_resusp =
            eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w2)).response.changed;
        assert_eq!(
            (sw_post, ch_resusp),
            (None, false),
            "unmatched minimized window on restored floating ws must stay suspended (origin/main: (None, false))"
        );
    }

    /// A minimised window remapped between a floating and a tiled workspace floats as its new
    /// workspace says, both ways.
    #[test]
    fn remap_space_settles_whether_a_minimised_window_floats_by_its_new_workspace() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let w1 = win(1, 1);
        let mut vws = VirtualWorkspaceSettings::default();
        vws.mode = WorkspaceMode::PerDisplay;

        // Floating to tiled: a minimised window that floated only for the flag tiles, and keeps
        // tiling through a save and restart.
        let mut eng = LayoutEngine::new(&vws, &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws_s2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_s2, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w1,
            "com.a.A",
            "MinFlag",
            101,
            rect(1500., 50., 400., 300.),
        );
        let _ = do_layout(&mut eng, &st, s2);
        st.window_mut(w1).unwrap().info.is_minimized = true;
        st.set_minimized_visibility(w1, true);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));

        let mut failures = Vec::new();
        eng.remap_space(&mut st, s1, s2);
        let owner = st.workspace_for_window(w1).unwrap();
        assert!(!eng.workspaces[owner].floating, "remapped workspace is tiled");
        if eng.is_window_floating(w1) {
            failures.push(format!(
                "floating->tiled left minimized flag-only float as (fl={}, hand={}, rule={})",
                eng.is_window_floating(w1),
                eng.floating.floated_by_hand(w1),
                eng.floating.floated_by_rule(w1),
            ));
        }

        // Tiled to floating: a minimised tile floats on the floating workspace.
        let mut eng2 = LayoutEngine::new(&vws, &ls_for(LayoutMode::Bsp));
        let mut st2 = WindowStore::default();
        expose(&mut eng2, &mut st2, &[s1, s2]);
        let ws_s1 = eng2.workspaces.active_workspace(s1).unwrap();
        assert!(eng2.set_workspace_floating(&st2, ws_s1, true));
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s2,
            w1,
            "com.a.A",
            "MinTile",
            101,
            rect(1500., 50., 400., 300.),
        );
        st2.window_mut(w1).unwrap().info.is_minimized = true;
        st2.set_minimized_visibility(w1, true);
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowSuspended(w1));

        eng2.remap_space(&mut st2, s1, s2);
        let owner2 = st2.workspace_for_window(w1).unwrap();
        assert!(
            eng2.workspaces[owner2].floating,
            "remapped workspace is floating"
        );
        if !eng2.is_window_floating(w1) {
            failures.push("tiled->floating left minimized tile non-floating on floating ws".into());
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// A claimed window keeps sitting out when its workspace stops floating.
    #[test]
    fn flag_off_keeps_a_claimed_window_sitting_out() {
        let s1 = SpaceId::new(10);
        let (w_claimed, w_other) = (win(1, 1), win(1, 2));
        let mut vws = VirtualWorkspaceSettings::default();
        vws.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.r.Rule".into()),
            floating: Some(true),
            ..Default::default()
        });
        let mut eng = LayoutEngine::new(&vws, &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_claimed,
            "com.r.Rule",
            "Claimed",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w_other,
            "com.a.A",
            "Other",
            102,
            rect(50., 50., 400., 300.),
        );
        assert!(eng.floating.floated_by_rule(w_claimed));

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w_claimed));
        st.insert_claim(w_claimed, ClaimOwner(1), WindowClaimFlags::default());

        assert!(eng.set_workspace_floating(&st, ws0, false));
        let lay = do_layout(&mut eng, &st, s1);
        let claimed_tiled = lay.iter().any(|(id, _)| *id == w_claimed);
        assert!(
            !claimed_tiled && !eng.workspaces[ws0].layout_system.window_participates(w_claimed),
            "set_workspace_floating(ws, false) un-suspended and tiled a still-claimed window \
             (claimed_tiled={claimed_tiled}, participates={}, by_rule={})",
            eng.workspaces[ws0].layout_system.window_participates(w_claimed),
            eng.floating.floated_by_rule(w_claimed),
        );
    }
    /// Only windows that are found float for the flag: a saved tile discarded later leaves nothing
    /// in the floating manager.
    #[test]
    fn flag_on_floats_no_saved_window_that_is_not_found() {
        let s1 = SpaceId::new(10);
        let (w_alive, w_dead) = (win(1, 1), win(2, 1));

        let mut eng1 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st1 = WindowStore::default();
        expose(&mut eng1, &mut st1, &[s1]);
        let _ = open_win(
            &mut eng1,
            &mut st1,
            s1,
            w_alive,
            "com.a.Alive",
            "Alive",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng1,
            &mut st1,
            s1,
            w_dead,
            "com.b.Dead",
            "Dead",
            102,
            rect(50., 50., 400., 300.),
        );
        let buf = eng1.snapshot_string(&st1, Some(s1));

        let mut eng2 = LayoutEngine::deserialize_from_str(&buf).unwrap();
        let mut st2 = WindowStore::default();
        expose(&mut eng2, &mut st2, &[s1]);
        let ws0 = eng2.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w_alive,
            "com.a.Alive",
            "Alive",
            101,
            rect(10., 10., 400., 300.),
        );

        assert!(eng2.set_workspace_floating(&st2, ws0, true));
        assert_eq!(
            eng2.discard_unmatched_candidates_for_app(w_dead.pid, Some("com.b.Dead"), &[s1]),
            1
        );
        assert!(eng2.set_workspace_floating(&st2, ws0, false));

        assert!(
            !eng2.is_window_floating(w_dead),
            "discarded dormant pending tile {w_dead:?} leaked permanently in FloatingManager after flag on/off"
        );
    }

    /// A floating workspace's order follows closes, moves, relaunches and tab replacements, as on
    /// origin/main.
    #[test]
    fn a_floating_workspace_order_follows_close_move_relaunch_and_tab_replace() {
        let s1 = SpaceId::new(10);
        let (w1, w2, w3, w4) = (win(1, 1), win(1, 2), win(2, 1), win(2, 2));

        // A move out and back.
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let ws1 = eng.workspaces.workspace_id_at(s1, Some(1)).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w2));
        assert!(eng.relocate_window_to_workspace(
            &mut st,
            ws0,
            (s1, ws1),
            w1,
            WindowRelocation::Workspace
        ));
        assert!(eng.relocate_window_to_workspace(
            &mut st,
            ws1,
            (s1, ws0),
            w1,
            WindowRelocation::Workspace
        ));
        assert!(eng.set_workspace_floating(&st, ws0, false));
        let mut failures = Vec::new();
        let lay = eng.workspaces.active_layout(s1, ws0).unwrap();
        let got_a = eng.workspaces[ws0].layout_system.windows(lay, WindowQuery::All);
        if got_a != vec![w2, w1] {
            failures.push(format!("move-out-back got {got_a:?}, want [{w2:?}, {w1:?}]"));
        }

        // The focused w1 closes and w4 opens.
        let mut eng2 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st2 = WindowStore::default();
        expose(&mut eng2, &mut st2, &[s1]);
        let ws0 = eng2.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng2.set_workspace_floating(&st2, ws0, true));
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowFocused(s1, w2));
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w3,
            "com.b.B",
            "W3",
            103,
            rect(90., 90., 400., 300.),
        );
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowFocused(s1, w1));
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowRemoved(w1));
        let _ = st2.remove_window(w1);
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w4,
            "com.b.B",
            "W4",
            104,
            rect(120., 120., 400., 300.),
        );
        assert!(eng2.set_workspace_floating(&st2, ws0, false));
        let lay2 = eng2.workspaces.active_layout(s1, ws0).unwrap();
        let got_b = eng2.workspaces[ws0].layout_system.windows(lay2, WindowQuery::All);
        if got_b != vec![w2, w4, w3] {
            failures.push(format!(
                "close-focused+open got {got_b:?}, want [{w2:?}, {w4:?}, {w3:?}]"
            ));
        }

        // The app closes and relaunches, reusing a WindowId.
        let mut eng3 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st3 = WindowStore::default();
        expose(&mut eng3, &mut st3, &[s1]);
        let ws0 = eng3.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng3.set_workspace_floating(&st3, ws0, true));
        let _ = open_win(
            &mut eng3,
            &mut st3,
            s1,
            w1,
            "com.a.A",
            "A1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng3,
            &mut st3,
            s1,
            w3,
            "com.b.B",
            "B1",
            103,
            rect(500., 10., 400., 300.),
        );
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowFocused(s1, w3));
        let _ = eng3.handle_event(&mut st3, LayoutEvent::AppClosed(w1.pid));
        st3.remove_windows_for_app(w1.pid);
        let _ = open_win(
            &mut eng3,
            &mut st3,
            s1,
            w1,
            "com.a.A",
            "A1_new",
            201,
            rect(10., 10., 400., 300.),
        );
        assert!(eng3.set_workspace_floating(&st3, ws0, false));
        let lay3 = eng3.workspaces.active_layout(s1, ws0).unwrap();
        let got_c = eng3.workspaces[ws0].layout_system.windows(lay3, WindowQuery::All);
        if got_c != vec![w3, w1] {
            failures.push(format!(
                "app-close+relaunch got {got_c:?}, want [{w3:?}, {w1:?}]"
            ));
        }

        // A native tab replaces a window (transfer_persistent_window_identity).
        let mut eng4 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st4 = WindowStore::default();
        expose(&mut eng4, &mut st4, &[s1]);
        let ws0 = eng4.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng4.set_workspace_floating(&st4, ws0, true));
        let _ = open_win(
            &mut eng4,
            &mut st4,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng4.handle_event(&mut st4, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng4,
            &mut st4,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng4.handle_event(&mut st4, LayoutEvent::WindowFocused(s1, w2));
        let _ = open_win(
            &mut eng4,
            &mut st4,
            s1,
            w3,
            "com.b.B",
            "W3",
            103,
            rect(90., 90., 400., 300.),
        );
        let w_tab = win(1, 4);
        st4.insert_window(
            w_tab,
            make_state(w_tab, "com.a.A", "W1tab", 104, rect(10., 10., 400., 300.)),
        );
        st4.replace_window_identity(w1, w_tab);
        eng4.transfer_persistent_window_identity(w1, w_tab);
        assert!(eng4.set_workspace_floating(&st4, ws0, false));
        let lay4 = eng4.workspaces.active_layout(s1, ws0).unwrap();
        let got_d = eng4.workspaces[ws0].layout_system.windows(lay4, WindowQuery::All);
        if got_d != vec![w_tab, w2, w3] {
            failures.push(format!(
                "tab-replace got {got_d:?}, want [{w_tab:?}, {w2:?}, {w3:?}]"
            ));
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
    /// restore_layout replaces a floating workspace's order with the restored one.
    #[test]
    fn restore_layout_replaces_a_floating_workspace_order() {
        let s1 = SpaceId::new(10);
        let (w1, w2) = (win(1, 1), win(1, 2));

        let mut eng_save =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st_save = WindowStore::default();
        expose(&mut eng_save, &mut st_save, &[s1]);
        let ws_save = eng_save.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng_save.set_workspace_floating(&st_save, ws_save, true));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w1,
            "com.a.A",
            "One",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng_save.handle_event(&mut st_save, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w2,
            "com.a.A",
            "Two",
            102,
            rect(500., 10., 400., 300.),
        );
        let _ = eng_save.handle_event(&mut st_save, LayoutEvent::WindowFocused(s1, w2));
        let _ = do_layout(&mut eng_save, &st_save, s1);
        let tmp = unique_tmp("restore_floating_order");
        eng_save.save_current_layout(tmp.clone(), &st_save, Some(s1)).unwrap();

        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "Two",
            102,
            rect(500., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w2));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "One",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));

        let _ = eng
            .restore_layout(
                tmp.clone(),
                RestoreRequest {
                    scope: RestoreScope::Workspace,
                    active_space: s1,
                    source: RestoreSource::SavedActiveSpace,
                },
                &[s1],
                &mut st,
                &ls_for(LayoutMode::Bsp),
            )
            .unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert!(eng.set_workspace_floating(&st, ws0, false));
        let lay = eng.workspaces.active_layout(s1, ws0).unwrap();
        assert_eq!(
            eng.workspaces[ws0].layout_system.windows(lay, WindowQuery::All),
            vec![w1, w2],
            "restore_contents leaked pre-restore float_order [w2, w1] over restored workspace (origin/main: [w1, w2])"
        );
    }
    /// Choosing a layout for a floating workspace tiles its windows in their order, straight into
    /// that layout.
    #[test]
    fn set_workspace_layout_on_a_floating_workspace_tiles_in_its_order() {
        let s1 = SpaceId::new(10);
        let (w1, w2, w3) = (win(1, 1), win(1, 2), win(2, 1));
        let mut eng = LayoutEngine::new(
            &VirtualWorkspaceSettings::default(),
            &ls_for(LayoutMode::MasterStack),
        );
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "W1",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "W2",
            102,
            rect(50., 50., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w2));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w3,
            "com.b.B",
            "W3",
            103,
            rect(90., 90., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w3));

        let _ =
            eng.handle_virtual_workspace_command(&mut st, s1, &LayoutCommand::SetWorkspaceLayout {
                workspace: Some(0),
                mode: LayoutMode::Bsp,
            });
        let lay = eng.workspaces.active_layout(s1, ws0).unwrap();
        assert_eq!(
            eng.workspaces[ws0].layout_system.windows(lay, WindowQuery::All),
            vec![w1, w2, w3],
            "SetWorkspaceLayout(Bsp) from floating master_stack reversed float_order via intermediate MasterStack rebuild \
             (origin/main: [w1, w2, w3])"
        );
    }

    /// A saved floating workspace keeps its order through a restore.
    #[test]
    fn a_saved_floating_workspace_keeps_its_order_through_restore() {
        let s1 = SpaceId::new(10);
        let (w1, w3) = (win(1, 1), win(2, 1));

        let mut eng_save =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st_save = WindowStore::default();
        expose(&mut eng_save, &mut st_save, &[s1]);
        let ws_save = eng_save.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng_save.set_workspace_floating(&st_save, ws_save, true));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w3,
            "com.b.B",
            "First",
            103,
            rect(10., 10., 400., 300.),
        );
        let _ = eng_save.handle_event(&mut st_save, LayoutEvent::WindowFocused(s1, w3));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w1,
            "com.a.A",
            "Second",
            101,
            rect(500., 10., 400., 300.),
        );
        let _ = eng_save.handle_event(&mut st_save, LayoutEvent::WindowFocused(s1, w1));
        let _ = do_layout(&mut eng_save, &st_save, s1);
        let tmp = unique_tmp("saved_fl_order");
        eng_save.save_current_layout(tmp.clone(), &st_save, Some(s1)).unwrap();

        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "Second",
            101,
            rect(500., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w3,
            "com.b.B",
            "First",
            103,
            rect(10., 10., 400., 300.),
        );
        let _ = eng
            .restore_layout(
                tmp.clone(),
                RestoreRequest {
                    scope: RestoreScope::Workspace,
                    active_space: s1,
                    source: RestoreSource::SavedActiveSpace,
                },
                &[s1],
                &mut st,
                &ls_for(LayoutMode::Bsp),
            )
            .unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert!(eng.set_workspace_floating(&st, ws0, false));
        let lay = eng.workspaces.active_layout(s1, ws0).unwrap();
        assert_eq!(
            eng.workspaces[ws0].layout_system.windows(lay, WindowQuery::All),
            vec![w3, w1],
            "resolve_locations wiped saved floating workspace tree, losing saved order [w3, w1] (origin/main: [w3, w1])"
        );
    }
    /// Startup restore keeps a minimised window of a floating workspace as origin/main does.
    #[test]
    fn startup_restore_keeps_a_minimised_window_of_a_floating_workspace_as_main_does() {
        let s1 = SpaceId::new(10);
        let w1 = win(1, 1);

        let mut eng_save =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st_save = WindowStore::default();
        expose(&mut eng_save, &mut st_save, &[s1]);
        let ws_save = eng_save.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        assert!(eng_save.set_workspace_floating(&st_save, ws_save, true));
        let _ = open_win(
            &mut eng_save,
            &mut st_save,
            s1,
            w1,
            "com.a.A",
            "MinFl",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = do_layout(&mut eng_save, &st_save, s1);
        let buf = eng_save.snapshot_string(&st_save, Some(s1));

        let mut eng = LayoutEngine::deserialize_from_str(&buf).unwrap();
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);

        let mut state = make_state(w1, "com.a.A", "MinFl", 101, rect(10., 10., 400., 300.));
        state.info.is_minimized = true;
        st.insert_window(w1, state);
        st.set_minimized_visibility(w1, true);
        let _ = eng.assign_window_with_app_info(
            &mut st,
            w1,
            s1,
            crate::model::WindowRuleContext {
                app_bundle_id: Some("com.a.A"),
                app_name: Some("com.a.A"),
                window_title: Some("MinFl"),
                ax_role: None,
                ax_subrole: None,
                window_tags: None,
                initial_size: Some(CGSize::new(400., 300.)),
            },
            false,
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(w1));
        let sw_min = eng.space_with_window(&st, w1);
        let ch_rem = eng.handle_event(&mut st, LayoutEvent::WindowRemoved(w1)).response.changed;
        assert_eq!(
            (sw_min, ch_rem),
            (Some(s1), true),
            "startup-restored minimized window on floating workspace must stay a layout member (origin/main: (Some(s1), true))"
        );
    }

    /// A detached rule float on a floating workspace gets no frame until it is observed there.
    #[test]
    fn calculate_layout_places_no_detached_rule_float_on_a_floating_workspace() {
        let s1 = SpaceId::new(10);
        let w1 = win(1, 1);
        let mut vws = VirtualWorkspaceSettings::default();
        vws.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.r.Rule".into()),
            floating: Some(true),
            ..Default::default()
        });
        let mut eng = LayoutEngine::new(&vws, &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.r.Rule",
            "RF",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = do_layout(&mut eng, &st, s1);

        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w1));
        let lay = do_layout(&mut eng, &st, s1);
        assert!(
            !lay.iter().any(|(id, _)| *id == w1),
            "calculate_layout_with_virtual_workspaces placed detached floating window {w1:?} \
             after WindowRemovedPreserveFloating (origin/main: omitted)"
        );
    }

    /// The floating focus names a window floating over tiles: never one a floating workspace holds,
    /// after the flag goes on or a window moves there.
    #[test]
    fn the_floating_focus_never_names_a_window_a_floating_workspace_holds() {
        let s1 = SpaceId::new(10);
        let (w1, w2) = (win(1, 1), win(1, 2));

        // The flag going on over a hand float that has the floating focus.
        let mut eng =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1]);
        let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.a.A",
            "Tile",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w2,
            "com.a.A",
            "Hand",
            102,
            rect(100., 100., 400., 300.),
        );
        make_hand_float(&mut eng, &mut st, s1, w2);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w2));
        assert_eq!(eng.floating.last_focus(), Some(w2));

        let mut failures = Vec::new();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        if eng.floating.last_focus().is_some() {
            failures.push(format!(
                "flag-on kept last_focus={:?}",
                eng.floating.last_focus()
            ));
        }

        // A hand float relocated onto a floating workspace.
        let mut eng2 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st2 = WindowStore::default();
        expose(&mut eng2, &mut st2, &[s1]);
        let ws0 = eng2.workspaces.workspace_id_at(s1, Some(0)).unwrap();
        let ws1 = eng2.workspaces.workspace_id_at(s1, Some(1)).unwrap();
        assert!(eng2.set_workspace_floating(&st2, ws1, true));
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w1,
            "com.a.A",
            "Tile",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = open_win(
            &mut eng2,
            &mut st2,
            s1,
            w2,
            "com.a.A",
            "Hand",
            102,
            rect(100., 100., 400., 300.),
        );
        make_hand_float(&mut eng2, &mut st2, s1, w2);
        let _ = eng2.handle_event(&mut st2, LayoutEvent::WindowFocused(s1, w2));
        assert_eq!(eng2.floating.last_focus(), Some(w2));

        assert!(eng2.relocate_window_to_workspace(
            &mut st2,
            ws0,
            (s1, ws1),
            w2,
            WindowRelocation::Workspace
        ));
        if eng2.floating.last_focus().is_some() {
            failures.push(format!(
                "relocate-to-floating-ws kept last_focus={:?}",
                eng2.floating.last_focus()
            ));
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
    /// Settling the floating focus drops a window whose id a floating workspace holds.
    #[test]
    fn settling_the_floating_focus_drops_a_colliding_floating_workspace_window() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let w1 = win(1, 1);

        let mut eng1 =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_for(LayoutMode::Bsp));
        let mut st1 = WindowStore::default();
        expose(&mut eng1, &mut st1, &[s1, s2]);
        let _ = open_win(
            &mut eng1,
            &mut st1,
            s1,
            w1,
            "com.a.SavedHand",
            "Hand",
            101,
            rect(10., 10., 400., 300.),
        );
        make_hand_float(&mut eng1, &mut st1, s1, w1);
        let _ = eng1.handle_event(&mut st1, LayoutEvent::WindowFocused(s1, w1));
        let _ = do_layout(&mut eng1, &st1, s1);
        let buf = eng1.snapshot_string(&st1, Some(s1));

        let mut eng = LayoutEngine::deserialize_from_str(&buf).unwrap();
        eng.await_topology();
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws_s1 = eng.workspaces.active_workspace(s1).unwrap();
        let ws_s2 = eng.workspaces.active_workspace(s2).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_s2, true));
        // Unrelated window with colliding id w1 opens on floating workspace s2 while awaiting topology.
        let _ = open_win(
            &mut eng,
            &mut st,
            s2,
            w1,
            "com.x.Other",
            "Other",
            999,
            rect(1500., 10., 400., 300.),
        );
        eng.forget_persisted_workspace(ws_s1);

        assert_eq!(
            eng.floating.last_focus(),
            None,
            "forget_dropped_floating_focus kept last_floating_focus because an unrelated live window on a \
             floating workspace collided with the dropped pending id"
        );
    }

    /// A window its app rule floats keeps floating when moved off a floating workspace.
    #[test]
    fn a_move_off_a_floating_workspace_keeps_an_app_rule_float_floating() {
        let (s1, s2) = (SpaceId::new(10), SpaceId::new(20));
        let w1 = win(1, 1);
        let mut vws = VirtualWorkspaceSettings::default();
        vws.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.r.Rule".into()),
            floating: Some(true),
            ..Default::default()
        });
        let mut eng = LayoutEngine::new(&vws, &ls_for(LayoutMode::Bsp));
        let mut st = WindowStore::default();
        expose(&mut eng, &mut st, &[s1, s2]);
        let ws_s1 = eng.workspaces.active_workspace(s1).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_s1, true));
        let _ = open_win(
            &mut eng,
            &mut st,
            s1,
            w1,
            "com.r.Rule",
            "RF",
            101,
            rect(10., 10., 400., 300.),
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
        assert!(eng.floating.floated_by_rule(w1));

        let mut frames = HashMap::default();
        frames.insert(s1, screen());
        frames.insert(s2, rect(1440., 0., 1440., 900.));
        let _ = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1, s2],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        let resp = eng.handle_command(
            &mut st,
            Some(s1),
            &[s1, s2],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        assert_eq!(resp.transferred_windows, vec![w1]);
        assert!(
            eng.is_window_floating(w1) && eng.floating.floated_by_rule(w1),
            "MoveNode off a floating workspace tiled an app-rule float and cleared by_rule \
             (is_floating={}, by_rule={}), violating the S2/S3 own-reason invariant",
            eng.is_window_floating(w1),
            eng.floating.floated_by_rule(w1),
        );
    }

    /// Floating workspaces made by configuration or files, their floating focus and next-window
    /// order. The file-format check asserts the format a build without held layouts reads.
    mod verify_12_floating_repros {
        use std::path::PathBuf;

        use objc2_core_foundation::CGRect;

        use super::*;
        use crate::actor::app::WindowId;
        use crate::common::config::{
            AppWorkspaceRule, GapSettings, LayoutMode, LayoutSettings, VirtualWorkspaceSettings,
            WorkspaceLayoutRule,
        };
        use crate::layout_engine::engine::{LayoutEngine, LayoutEvent};
        use crate::layout_engine::systems::WindowQuery;
        use crate::layout_engine::{
            LayoutCommand, LayoutSystem, LayoutSystemKind, WindowDropAction, WindowDropRequest,
        };
        use crate::model::WindowStore;
        use crate::model::virtual_workspace::WorkspaceContext;
        use crate::sys::screen::SpaceId;

        fn open_win(
            eng: &mut LayoutEngine,
            st: &mut WindowStore,
            space: SpaceId,
            w: WindowId,
            app: &str,
            title: &str,
            wsid: u32,
            frame: CGRect,
        ) {
            st.insert_window(w, make_state(w, app, title, wsid, frame));
            let Ok(Some(crate::model::AppRuleResult::Managed(effects))) = eng
                .assign_window_with_app_info(
                    st,
                    w,
                    space,
                    crate::model::WindowRuleContext {
                        app_bundle_id: Some(app),
                        app_name: None,
                        window_title: Some(title),
                        ax_role: None,
                        ax_subrole: None,
                        window_tags: None,
                        initial_size: Some(frame.size),
                    },
                    false,
                )
            else {
                panic!("assign failed for {w:?}");
            };
            let info = crate::layout_engine::WindowLayoutInfo {
                window_id: w,
                title: Some(title.into()),
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = eng.handle_event(
                st,
                LayoutEvent::WindowObserved(space, crate::layout_engine::ResolvedWindow {
                    info,
                    effects,
                }),
            );
        }

        fn kind_name(kind: &LayoutSystemKind) -> &'static str {
            match kind {
                LayoutSystemKind::Bsp(_) => "Bsp",
                LayoutSystemKind::MasterStack(_) => "MasterStack",
                LayoutSystemKind::Scrolling(_) => "Scrolling",
                LayoutSystemKind::Held(_) => "Held",
            }
        }

        fn unique_tmp(name: &str) -> PathBuf {
            std::env::temp_dir().join(format!("rift_held_{name}_{}.ron", std::process::id()))
        }

        /// Layout files three earlier builds of this branch wrote (d7e244f, d5c1610 and 4e134f8).
        fn fixtures() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("src/layout_engine/engine/persistence/fixtures")
        }

        /// A workspace floating by a workspace rule, the floating default or CreateWorkspace under
        /// it
        /// holds its windows in the held layout: no tiling query or command finds a tile, and its
        /// layout file reloads held.
        #[test]
        fn a_workspace_floating_by_configuration_holds_its_windows_untiled() {
            let s1 = SpaceId::new(10);
            let frames_map = [(s1, screen())].into_iter().collect();

            let mut vw = VirtualWorkspaceSettings::default();
            vw.workspace_rules.push(WorkspaceLayoutRule {
                workspace: rift_protocol::WorkspaceSelector::Index(0),
                layout: Some(LayoutMode::MasterStack),
                floating: Some(true),
                display: None,
            });
            vw.workspace_rules.push(WorkspaceLayoutRule {
                workspace: rift_protocol::WorkspaceSelector::Index(1),
                layout: Some(LayoutMode::Scrolling),
                floating: Some(true),
                display: None,
            });
            let mut ls = LayoutSettings::default();
            ls.floating = true; // migrated settings.layout.mode = "floating"

            let mut eng = LayoutEngine::new(&vw, &ls);
            let mut st = WindowStore::default();
            let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, screen().size));

            let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            let ws1 = eng.workspaces.workspace_id_at(s1, Some(1)).unwrap();
            let ws2 = eng.workspaces.workspace_id_at(s1, Some(2)).unwrap();

            let mut failures = Vec::new();
            for (label, ws) in [
                ("ws0(rule+MasterStack)", ws0),
                ("ws1(rule+Scrolling)", ws1),
                ("ws2(default floating+Bsp)", ws2),
            ] {
                assert!(eng.workspaces[ws].floating, "{label} must start floating");
                if !matches!(eng.workspaces[ws].layout_system, LayoutSystemKind::Held(_)) {
                    failures.push(format!(
                        "{label}: expected LayoutSystemKind::Held, got {}",
                        kind_name(&eng.workspaces[ws].layout_system)
                    ));
                }
            }

            // CreateWorkspace when default is floating
            let before = eng.workspaces.workspace_ids(s1).len();
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                WorkspaceContext { space: s1, visible: &[s1] },
                &LayoutCommand::CreateWorkspace,
            );
            let created = eng.workspaces.workspace_ids(s1)[before];
            if !matches!(eng.workspaces[created].layout_system, LayoutSystemKind::Held(_)) {
                failures.push(format!(
                    "CreateWorkspace(default floating): expected Held, got {}",
                    kind_name(&eng.workspaces[created].layout_system)
                ));
            }

            // Tiling queries & commands on config-floating MasterStack ws0
            let (w1, w2, w3) = (WindowId::new(1, 1), WindowId::new(1, 2), WindowId::new(1, 3));
            open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.a.A",
                "W1",
                101,
                rect(10., 10., 400., 300.),
            );
            open_win(
                &mut eng,
                &mut st,
                s1,
                w2,
                "com.a.A",
                "W2",
                102,
                rect(20., 20., 400., 300.),
            );
            open_win(
                &mut eng,
                &mut st,
                s1,
                w3,
                "com.a.A",
                "W3",
                103,
                rect(30., 30., 400., 300.),
            );

            let calc0 = eng.calculate_workspace_layout(
                s1,
                ws0,
                screen(),
                &GapSettings::default(),
                Default::default(),
            );
            if !calc0.is_empty() {
                failures.push(format!(
                    "ws0 calculate_workspace_layout returned {} tiled frames",
                    calc0.len()
                ));
            }
            let nbrs0 = eng.source_move_neighbors(s1, w1);
            if nbrs0 != [false; 4] {
                failures.push(format!("ws0 source_move_neighbors returned {nbrs0:?}"));
            }
            let rot = eng.handle_command(
                &mut st,
                Some(s1),
                &[s1],
                &frames_map,
                LayoutCommand::RotateMasterStackNext,
            );
            if rot.changed {
                failures.push("ws0 RotateMasterStackNext returned changed=true".into());
            }
            eng.focused_window = None;
            let fs = eng.handle_command(
                &mut st,
                Some(s1),
                &[s1],
                &frames_map,
                LayoutCommand::ToggleFullscreen,
            );
            if !fs.changed
                || eng.active_workspace_for_space_has_fullscreen(s1)
                || !fs.focus_window.is_some_and(|w| eng.floating.fullscreen_kind(w).is_some())
            {
                failures.push(format!(
                    "ws0 unfocused ToggleFullscreen must set floating fullscreen (not tiled) on held selection (changed={}, has_fs={}, focus={:?})",
                    fs.changed,
                    eng.active_workspace_for_space_has_fullscreen(s1),
                    fs.focus_window,
                ));
            }

            // Scrolling config-floating ws1
            let _ = eng.activate_workspace(&mut st, s1, ws1, None);
            if eng.focus_changes_geometry(s1) {
                failures.push("ws1(config-floating Scrolling) focus_changes_geometry=true".into());
            }
            if eng.layout_specific_animate_settings(s1).is_some() {
                failures.push(format!(
                    "ws1(config-floating Scrolling) layout_specific_animate_settings={:?}",
                    eng.layout_specific_animate_settings(s1)
                ));
            }

            // BSP config-floating ws2: drop preview & drop swap
            let _ = eng.activate_workspace(&mut st, s1, ws2, None);
            let (b1, b2) = (WindowId::new(2, 1), WindowId::new(2, 2));
            open_win(
                &mut eng,
                &mut st,
                s1,
                b1,
                "com.b.B",
                "B1",
                201,
                rect(10., 10., 400., 300.),
            );
            open_win(
                &mut eng,
                &mut st,
                s1,
                b2,
                "com.b.B",
                "B2",
                202,
                rect(20., 20., 400., 300.),
            );
            let preview = eng.drop_preview_frame(
                s1,
                b1,
                b2,
                WindowDropAction::Swap,
                screen(),
                None,
                &Default::default(),
            );
            if preview.is_some() {
                failures.push("ws2(config-floating Bsp) drop_preview_frame returned Some".into());
            }
            if eng.apply_window_drop(WindowDropRequest {
                source: b1,
                target: b2,
                space: s1,
                action: WindowDropAction::Swap,
            }) {
                failures
                    .push("ws2(config-floating Bsp) apply_window_drop(Swap) returned true".into());
            }

            // layout.ron keeps the held layouts in a field a build without them ignores, and writes a
            // tiling layout in their place, which such a build reads.
            let ron = eng.serialize_to_string(&st);
            if ron.contains("held((") || !ron.contains("held:Some(") {
                failures.push("saved layout.ron for config-floating workspaces writes no held layout a build without held layouts can read past".into());
            }
            let reloaded = LayoutEngine::deserialize_from_str(&ron).unwrap();
            for (label, ws) in [("ws0", ws0), ("ws1", ws1), ("ws2", ws2)] {
                if !matches!(reloaded.workspaces[ws].layout_system, LayoutSystemKind::Held(_)) {
                    failures.push(format!(
                        "{label}: reloaded as {}",
                        kind_name(&reloaded.workspaces[ws].layout_system)
                    ));
                }
            }

            assert!(
                failures.is_empty(),
                "config-floating workspaces violated HeldLayoutSystem contract:\n  - {}",
                failures.join("\n  - ")
            );
        }

        /// A workspace floating by configuration holds arrivals in the held order, so turning the
        /// flag
        /// off tiles them in that order.
        #[test]
        fn a_workspace_floating_by_configuration_tiles_in_its_held_order() {
            let s1 = SpaceId::new(10);
            let (w1, w2, w3) = (WindowId::new(1, 1), WindowId::new(1, 2), WindowId::new(1, 3));

            // Config-floating MasterStack workspace
            let mut vw = VirtualWorkspaceSettings::default();
            vw.workspace_rules.push(WorkspaceLayoutRule {
                workspace: rift_protocol::WorkspaceSelector::Index(0),
                layout: Some(LayoutMode::MasterStack),
                floating: Some(true),
                display: None,
            });
            let mut eng_cfg = LayoutEngine::new(&vw, &LayoutSettings::default());
            let mut st_cfg = WindowStore::default();
            let _ = eng_cfg.handle_event(&mut st_cfg, LayoutEvent::SpaceExposed(s1, screen().size));
            open_win(
                &mut eng_cfg,
                &mut st_cfg,
                s1,
                w1,
                "com.a.A",
                "W1",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = eng_cfg.handle_event(&mut st_cfg, LayoutEvent::WindowFocused(s1, w1));
            open_win(
                &mut eng_cfg,
                &mut st_cfg,
                s1,
                w2,
                "com.a.A",
                "W2",
                102,
                rect(20., 20., 400., 300.),
            );
            let _ = eng_cfg.handle_event(&mut st_cfg, LayoutEvent::WindowFocused(s1, w2));
            let _ = eng_cfg.handle_event(&mut st_cfg, LayoutEvent::WindowFocused(s1, w1));
            open_win(
                &mut eng_cfg,
                &mut st_cfg,
                s1,
                w3,
                "com.a.A",
                "W3",
                103,
                rect(30., 30., 400., 300.),
            );
            let ws_cfg = eng_cfg.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(eng_cfg.set_workspace_floating(&st_cfg, ws_cfg, false));
            let ord_cfg = eng_cfg.workspaces[ws_cfg].layout_system.windows(
                eng_cfg.workspaces[ws_cfg].active_layout().unwrap(),
                WindowQuery::All,
            );

            // Reference: toggled-floating MasterStack workspace (which uses Held)
            let ls_ms = LayoutSettings {
                mode: LayoutMode::MasterStack,
                ..LayoutSettings::default()
            };
            let mut eng_held = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &ls_ms);
            let mut st_held = WindowStore::default();
            let _ =
                eng_held.handle_event(&mut st_held, LayoutEvent::SpaceExposed(s1, screen().size));
            let ws_held = eng_held.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(eng_held.set_workspace_floating(&st_held, ws_held, true));
            open_win(
                &mut eng_held,
                &mut st_held,
                s1,
                w1,
                "com.a.A",
                "W1",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = eng_held.handle_event(&mut st_held, LayoutEvent::WindowFocused(s1, w1));
            open_win(
                &mut eng_held,
                &mut st_held,
                s1,
                w2,
                "com.a.A",
                "W2",
                102,
                rect(20., 20., 400., 300.),
            );
            let _ = eng_held.handle_event(&mut st_held, LayoutEvent::WindowFocused(s1, w2));
            let _ = eng_held.handle_event(&mut st_held, LayoutEvent::WindowFocused(s1, w1));
            open_win(
                &mut eng_held,
                &mut st_held,
                s1,
                w3,
                "com.a.A",
                "W3",
                103,
                rect(30., 30., 400., 300.),
            );
            assert!(eng_held.set_workspace_floating(&st_held, ws_held, false));
            let ord_held = eng_held.workspaces[ws_held].layout_system.windows(
                eng_held.workspaces[ws_held].active_layout().unwrap(),
                WindowQuery::All,
            );

            assert_eq!(
                ord_cfg, ord_held,
                "config-floating MasterStack unfloat order must match Held order"
            );
        }

        /// A floating workspace restored from a file written before held layouts (startup and
        /// restore_layout) holds its windows untiled.
        #[test]
        fn a_floating_workspace_from_an_older_file_restores_held() {
            let dir = fixtures();
            let s1 = SpaceId::new(10);
            let mut vw = VirtualWorkspaceSettings::default();
            vw.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.rule.Float".into()),
                floating: Some(true),
                ..AppWorkspaceRule::default()
            });
            let ls = LayoutSettings {
                mode: LayoutMode::MasterStack,
                ..LayoutSettings::default()
            };
            let frames_map = [(s1, screen())].into_iter().collect();
            let mut failures = Vec::new();

            for tag in ["d7e244f", "d5c1610", "4e134f8"] {
                let path = dir.join(format!("hist_{tag}.ron"));
                let ron = std::fs::read_to_string(&path).unwrap();

                // Startup restore
                let mut eng = LayoutEngine::deserialize_from_str(&ron).unwrap();
                eng.finish_loading(&vw, &ls).unwrap();
                eng.await_topology();
                let mut st = WindowStore::default();
                let mut inv = crate::common::collections::HashMap::default();
                inv.insert("disp-1".to_string(), vec![s1]);
                eng.resolve_saved_spaces(&mut st, &[(s1, "disp-1".into(), screen().size)], 1, &inv);
                let ws1 = eng.workspaces.workspace_id_at(s1, Some(1)).unwrap();
                open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    WindowId::new(13, 1),
                    "com.b.B",
                    "F1",
                    201,
                    rect(100., 100., 500., 400.),
                );
                open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    WindowId::new(14, 1),
                    "com.rule.Float",
                    "R2",
                    202,
                    rect(200., 150., 500., 400.),
                );
                open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    WindowId::new(13, 2),
                    "com.b.B",
                    "M2",
                    203,
                    rect(300., 200., 500., 400.),
                );

                let calc = eng.calculate_workspace_layout(
                    s1,
                    ws1,
                    screen(),
                    &GapSettings::default(),
                    Default::default(),
                );
                let rot = eng.handle_command(
                    &mut st,
                    Some(s1),
                    &[s1],
                    &frames_map,
                    LayoutCommand::RotateMasterStackNext,
                );
                if !matches!(eng.workspaces[ws1].layout_system, LayoutSystemKind::Held(_))
                    || !calc.is_empty()
                    || rot.changed
                {
                    failures.push(format!(
                        "{tag}/startup: floating=true but kind={}, calc_frames={}, rotate_changed={}",
                        kind_name(&eng.workspaces[ws1].layout_system),
                        calc.len(),
                        rot.changed,
                    ));
                }

                // restore_layout
                let mut live = LayoutEngine::new(&vw, &ls);
                let mut lst = WindowStore::default();
                let _ = live.handle_event(&mut lst, LayoutEvent::SpaceExposed(s1, screen().size));
                live.update_space_display(s1, Some("disp-1"));
                open_win(
                    &mut live,
                    &mut lst,
                    s1,
                    WindowId::new(3, 1),
                    "com.b.B",
                    "F1",
                    201,
                    rect(100., 100., 500., 400.),
                );
                open_win(
                    &mut live,
                    &mut lst,
                    s1,
                    WindowId::new(4, 1),
                    "com.rule.Float",
                    "R2",
                    202,
                    rect(200., 150., 500., 400.),
                );
                open_win(
                    &mut live,
                    &mut lst,
                    s1,
                    WindowId::new(3, 2),
                    "com.b.B",
                    "M2",
                    203,
                    rect(300., 200., 500., 400.),
                );
                let _ = live
                    .restore_layout(
                        path,
                        RestoreRequest {
                            scope: RestoreScope::Displays,
                            active_space: s1,
                            source: RestoreSource::CurrentSpace,
                        },
                        &[s1],
                        &mut lst,
                        &ls,
                    )
                    .unwrap();
                let lws1 = live.workspaces.workspace_id_at(s1, Some(1)).unwrap();
                let lcalc = live.calculate_workspace_layout(
                    s1,
                    lws1,
                    screen(),
                    &GapSettings::default(),
                    Default::default(),
                );
                let lrot = live.handle_command(
                    &mut lst,
                    Some(s1),
                    &[s1],
                    &frames_map,
                    LayoutCommand::RotateMasterStackNext,
                );
                if !matches!(live.workspaces[lws1].layout_system, LayoutSystemKind::Held(_))
                    || !lcalc.is_empty()
                    || lrot.changed
                {
                    failures.push(format!(
                        "{tag}/restore_layout: floating=true but kind={}, calc_frames={}, rotate_changed={}",
                        kind_name(&live.workspaces[lws1].layout_system),
                        lcalc.len(),
                        lrot.changed,
                    ));
                }
            }

            assert!(
                failures.is_empty(),
                "pre-round-12 files restored floating workspaces without Held:\n  - {}",
                failures.join("\n  - ")
            );
        }

        /// Turning the flag off while saved windows still wait tiles them: one never found leaves
        /// no
        /// node, and one found tiles rather than floating by hand.
        #[test]
        fn flag_off_with_saved_windows_pending_tiles_them_and_leaves_no_node() {
            let s1 = SpaceId::new(10);
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, screen().size));
            eng.update_space_display(s1, Some("disp-1"));
            let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));

            let (w1, w2) = (WindowId::new(1, 1), WindowId::new(2, 1));
            open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.a.A",
                "W1",
                101,
                rect(10., 10., 400., 300.),
            );
            open_win(
                &mut eng,
                &mut st,
                s1,
                w2,
                "com.b.B",
                "W2",
                201,
                rect(200., 10., 400., 300.),
            );
            assert!(!eng.floating.floated_by_hand(w2) && !eng.floating.floated_by_rule(w2));
            let ron = eng.serialize_to_string(&st);

            // Restart: w1 and w2 are dormant in Held and pending with saved.frame = Some(...)
            let mut rest = LayoutEngine::deserialize_from_str(&ron).unwrap();
            rest.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
                .unwrap();
            rest.await_topology();
            let mut rst = WindowStore::default();
            let mut inv = crate::common::collections::HashMap::default();
            inv.insert("disp-1".to_string(), vec![s1]);
            rest.resolve_saved_spaces(&mut rst, &[(s1, "disp-1".into(), screen().size)], 1, &inv);
            let rws0 = rest.workspaces.workspace_id_at(s1, Some(0)).unwrap();

            // The flag goes off while w1 and w2 are still pending.
            assert!(rest.set_workspace_floating(&rst, rws0, false));
            let layout = rest.workspaces[rws0].active_layout().unwrap();

            // (a) App A finishes discovery with 0 windows -> w1 is discarded.
            assert_eq!(
                rest.discard_unmatched_candidates_for_app(1, Some("com.a.A"), &[s1]),
                1
            );
            let w1_leaked = rest.workspaces[rws0].layout_system.contains_window(layout, w1);
            let w1_space = rest.space_with_window(&rst, w1);

            // (b) App B launches and w2 matches as live window lw2, which tiles.
            let lw2 = WindowId::new(22, 1);
            open_win(
                &mut rest,
                &mut rst,
                s1,
                lw2,
                "com.b.B",
                "W2",
                201,
                rect(200., 10., 400., 300.),
            );
            let lw2_floating = rest.is_window_floating(lw2);
            let lw2_by_hand = rest.floating.floated_by_hand(lw2);
            let lw2_in_bsp = rest.workspaces[rws0].layout_system.contains_window(layout, lw2);

            assert!(
                !w1_leaked && w1_space.is_none() && !lw2_floating && !lw2_by_hand && lw2_in_bsp,
                "flag-off with dormant pending windows broke: \
                 w1_leaked_in_bsp={w1_leaked} (expected false), w1_space={w1_space:?} (expected None), \
                 lw2_floating={lw2_floating} (expected false), lw2_by_hand={lw2_by_hand} (expected false), \
                 lw2_in_bsp={lw2_in_bsp} (expected true)"
            );
        }

        /// restore_layout leaves the floating focus naming no window a restored floating workspace
        /// holds.
        #[test]
        fn restore_layout_onto_a_floating_workspace_drops_the_floating_focus_it_holds() {
            let s1 = SpaceId::new(10);
            let frames_map = [(s1, screen())].into_iter().collect();
            let tmp = unique_tmp("d1_restore_float_last_focus");

            let mut src =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut sst = WindowStore::default();
            let _ = src.handle_event(&mut sst, LayoutEvent::SpaceExposed(s1, screen().size));
            src.update_space_display(s1, Some("disp-1"));
            let sws0 = src.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(src.set_workspace_floating(&sst, sws0, true));
            src.save_current_layout(tmp.clone(), &sst, Some(s1)).unwrap();

            let mut live =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut lst = WindowStore::default();
            let _ = live.handle_event(&mut lst, LayoutEvent::SpaceExposed(s1, screen().size));
            live.update_space_display(s1, Some("disp-1"));
            let h1 = WindowId::new(1, 1);
            open_win(
                &mut live,
                &mut lst,
                s1,
                h1,
                "com.a.A",
                "H1",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = live.handle_event(&mut lst, LayoutEvent::WindowFocused(s1, h1));
            let _ = live.handle_command(
                &mut lst,
                Some(s1),
                &[s1],
                &frames_map,
                LayoutCommand::ToggleWindowFloating,
            );
            assert_eq!(live.floating.last_focus(), Some(h1));

            let _ = live
                .restore_layout(
                    tmp.clone(),
                    RestoreRequest {
                        scope: RestoreScope::Workspace,
                        active_space: s1,
                        source: RestoreSource::CurrentSpace,
                    },
                    &[s1],
                    &mut lst,
                    &LayoutSettings::default(),
                )
                .unwrap();
            let _ = std::fs::remove_file(&tmp);

            let lws0 = live.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(live.workspaces[lws0].floating);
            assert!(
                live.workspaces[lws0]
                    .layout_system
                    .contains_window(live.workspaces[lws0].active_layout().unwrap(), h1)
            );
            assert_eq!(
                live.floating.last_focus(),
                None,
                "floating.last_focus must not name {h1:?} now held by floating workspace {lws0:?}"
            );
        }

        /// A saved window whose id collides with a pending float over tiles, matched onto a
        /// floating
        /// workspace, takes no floating focus.
        #[test]
        fn a_colliding_saved_id_on_a_floating_workspace_takes_no_floating_focus() {
            let s1 = SpaceId::new(10);
            let frames_map = [(s1, screen())].into_iter().collect();
            let tmp = unique_tmp("d2_collision_float_ws");
            let p = WindowId::new(7, 1);

            // Snapshot A: ws1 has hand float `p` over tiles -> last_floating_focus = Some(p)
            let mut a =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut ast = WindowStore::default();
            let _ = a.handle_event(&mut ast, LayoutEvent::SpaceExposed(s1, screen().size));
            a.update_space_display(s1, Some("disp-1"));
            let aws1 = a.workspaces.workspace_id_at(s1, Some(1)).unwrap();
            let _ = a.activate_workspace(&mut ast, s1, aws1, None);
            open_win(
                &mut a,
                &mut ast,
                s1,
                p,
                "com.a.A",
                "FloatOverTiles",
                701,
                rect(10., 10., 400., 300.),
            );
            let _ = a.handle_event(&mut ast, LayoutEvent::WindowFocused(s1, p));
            let _ = a.handle_command(
                &mut ast,
                Some(s1),
                &[s1],
                &frames_map,
                LayoutCommand::ToggleWindowFloating,
            );
            assert_eq!(a.floating.last_focus(), Some(p));
            let ron_a = a.serialize_to_string(&ast);

            // Snapshot B: ws0 is floating and holds a window with colliding id `p`
            let mut b =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut bst = WindowStore::default();
            let _ = b.handle_event(&mut bst, LayoutEvent::SpaceExposed(s1, screen().size));
            b.update_space_display(s1, Some("disp-1"));
            let bws0 = b.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(b.set_workspace_floating(&bst, bws0, true));
            open_win(
                &mut b,
                &mut bst,
                s1,
                p,
                "com.b.B",
                "HeldOnFloatWs",
                702,
                rect(100., 100., 400., 300.),
            );
            b.save_current_layout(tmp.clone(), &bst, Some(s1)).unwrap();

            let mut eng = LayoutEngine::deserialize_from_str(&ron_a).unwrap();
            eng.finish_loading(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
                .unwrap();
            eng.await_topology();
            let mut st = WindowStore::default();
            let mut inv = crate::common::collections::HashMap::default();
            inv.insert("disp-1".to_string(), vec![s1]);
            eng.resolve_saved_spaces(&mut st, &[(s1, "disp-1".into(), screen().size)], 1, &inv);
            let ews0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            let _ = eng.activate_workspace(&mut st, s1, ews0, None);
            let live_w = WindowId::new(77, 1);
            open_win(
                &mut eng,
                &mut st,
                s1,
                live_w,
                "com.b.B",
                "HeldOnFloatWs",
                702,
                rect(100., 100., 400., 300.),
            );
            assert_eq!(eng.floating.last_focus(), Some(p));

            let rep = eng
                .restore_layout(
                    tmp.clone(),
                    RestoreRequest {
                        scope: RestoreScope::Workspace,
                        active_space: s1,
                        source: RestoreSource::CurrentSpace,
                    },
                    &[s1],
                    &mut st,
                    &LayoutSettings::default(),
                )
                .unwrap();
            let _ = std::fs::remove_file(&tmp);
            assert_eq!(rep.matched, 1);
            assert!(eng.workspaces[ews0].floating);
            assert_eq!(
                eng.floating.last_focus(),
                None,
                "pending ID collision transferred floating.last_focus onto live floating-workspace window {live_w:?}"
            );
        }

        /// A minimised hand float remapped onto a floating workspace, or one relocated onto an
        /// unexposed floating workspace, keeps no floating focus.
        #[test]
        fn a_remap_or_relocation_onto_a_floating_workspace_drops_the_floating_focus() {
            let s1 = SpaceId::new(10);
            let s2 = SpaceId::new(20);
            let mut failures = Vec::new();

            // Case 1: remap_space moves minimised hand-float holding last_focus onto floating ws
            {
                let mut eng = LayoutEngine::new(
                    &VirtualWorkspaceSettings::default(),
                    &LayoutSettings::default(),
                );
                let mut st = WindowStore::default();
                let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, screen().size));
                let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s2, screen().size));
                let ws_s1 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
                assert!(eng.set_workspace_floating(&st, ws_s1, true));

                let h1 = WindowId::new(1, 1);
                open_win(
                    &mut eng,
                    &mut st,
                    s2,
                    h1,
                    "com.a.A",
                    "H1",
                    101,
                    rect(10., 10., 400., 300.),
                );
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s2, h1));
                let _ = eng.handle_command(
                    &mut st,
                    Some(s2),
                    &[s1, s2],
                    &[(s1, screen()), (s2, screen())].into_iter().collect(),
                    LayoutCommand::ToggleWindowFloating,
                );
                assert_eq!(eng.floating.last_focus(), Some(h1));
                st.window_mut(h1).unwrap().info.is_minimized = true;
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowSuspended(h1));

                eng.remap_space(&mut st, s1, s2);
                let owner = st.workspace_for_window(h1).unwrap();
                assert!(eng.workspaces[owner].floating);
                if eng.floating.last_focus().is_some() {
                    failures.push(format!(
                        "remap_space of minimised hand-float onto floating ws left last_focus={:?}",
                        eng.floating.last_focus()
                    ));
                }
            }

            // Case 2: relocate_window_to_active_workspace onto unexposed floating ws (active_layout() == None)
            {
                let mut vw = VirtualWorkspaceSettings::default();
                vw.workspace_rules.push(WorkspaceLayoutRule {
                    workspace: rift_protocol::WorkspaceSelector::Index(0),
                    layout: None,
                    floating: Some(true),
                    display: None,
                });
                let mut eng = LayoutEngine::new(&vw, &LayoutSettings::default());
                let mut st = WindowStore::default();
                let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, screen().size));
                let ws_s1 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
                assert!(eng.set_workspace_floating(&st, ws_s1, false));
                eng.workspaces.ensure_space_initialized(s2);
                let ws_s2 = eng.workspaces.workspace_id_at(s2, Some(0)).unwrap();
                assert!(
                    eng.workspaces[ws_s2].floating
                        && eng.workspaces[ws_s2].active_layout().is_none()
                );

                let h1 = WindowId::new(1, 1);
                open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    h1,
                    "com.a.A",
                    "H1",
                    101,
                    rect(10., 10., 400., 300.),
                );
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, h1));
                let _ = eng.handle_command(
                    &mut st,
                    Some(s1),
                    &[s1],
                    &[(s1, screen())].into_iter().collect(),
                    LayoutCommand::ToggleWindowFloating,
                );
                assert_eq!(eng.floating.last_focus(), Some(h1));
                assert_eq!(
                    eng.relocate_window_to_active_workspace(&mut st, h1, s2),
                    Some(s1)
                );
                if eng.floating.last_focus().is_some() {
                    failures.push(format!(
                        "relocate onto unexposed floating ws left last_focus={:?}",
                        eng.floating.last_focus()
                    ));
                }
            }

            assert!(
                failures.is_empty(),
                "floating.last_focus escaped settlement:\n  - {}",
                failures.join("\n  - ")
            );
        }

        /// An older file whose floating focus names a floating-workspace window gives the live
        /// window
        /// no floating focus.
        #[test]
        fn an_older_file_gives_no_floating_focus_to_a_floating_workspace_window() {
            let dir = fixtures();
            let s1 = SpaceId::new(10);
            let mut vw = VirtualWorkspaceSettings::default();
            vw.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.rule.Float".into()),
                floating: Some(true),
                ..AppWorkspaceRule::default()
            });
            let ls = LayoutSettings {
                mode: LayoutMode::MasterStack,
                ..LayoutSettings::default()
            };
            let mut failures = Vec::new();

            for tag in ["d7e244f", "d5c1610"] {
                let ron = std::fs::read_to_string(dir.join(format!("hist_{tag}.ron"))).unwrap();
                let mut eng = LayoutEngine::deserialize_from_str(&ron).unwrap();
                eng.finish_loading(&vw, &ls).unwrap();
                eng.await_topology();
                let mut st = WindowStore::default();
                let mut inv = crate::common::collections::HashMap::default();
                inv.insert("disp-1".to_string(), vec![s1]);
                eng.resolve_saved_spaces(&mut st, &[(s1, "disp-1".into(), screen().size)], 1, &inv);

                let lf1 = WindowId::new(13, 1);
                open_win(
                    &mut eng,
                    &mut st,
                    s1,
                    lf1,
                    "com.b.B",
                    "F1",
                    201,
                    rect(100., 100., 500., 400.),
                );
                let owner = st.workspace_for_window(lf1).unwrap();
                assert!(eng.workspaces[owner].floating);
                if eng.floating.last_focus() == Some(lf1) {
                    failures.push(format!(
                        "{tag}: floating.last_focus names live floating-workspace window {lf1:?}"
                    ));
                }
            }

            assert!(
                failures.is_empty(),
                "legacy layout.ron leaked floating.last_focus onto floating workspace:\n  - {}",
                failures.join("\n  - ")
            );
        }

        /// A file written before the float reasons were saved restores an app-rule float on a
        /// floating
        /// workspace as floating by its rule, at startup and by restore_layout.
        #[test]
        fn a_file_without_float_reasons_keeps_an_app_rule_float_on_a_floating_workspace() {
            let dir = fixtures();
            let path = dir.join("hist_d7e244f.ron");
            let ron = std::fs::read_to_string(&path).unwrap();
            let s1 = SpaceId::new(10);
            let mut vw = VirtualWorkspaceSettings::default();
            vw.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.rule.Float".into()),
                floating: Some(true),
                ..AppWorkspaceRule::default()
            });
            let ls = LayoutSettings {
                mode: LayoutMode::MasterStack,
                ..LayoutSettings::default()
            };

            // Startup restore
            let mut eng = LayoutEngine::deserialize_from_str(&ron).unwrap();
            eng.finish_loading(&vw, &ls).unwrap();
            eng.await_topology();
            let mut st = WindowStore::default();
            let mut inv = crate::common::collections::HashMap::default();
            inv.insert("disp-1".to_string(), vec![s1]);
            eng.resolve_saved_spaces(&mut st, &[(s1, "disp-1".into(), screen().size)], 1, &inv);
            let lr2 = WindowId::new(14, 1);
            open_win(
                &mut eng,
                &mut st,
                s1,
                lr2,
                "com.rule.Float",
                "R2",
                202,
                rect(200., 150., 500., 400.),
            );
            let startup_by_rule = eng.floating.floated_by_rule(lr2);

            // Moved from floating ws1 to tiled ws0, lr2 keeps floating for its app rule.
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, lr2));
            let _ = eng.handle_virtual_workspace_command(
                &mut st,
                WorkspaceContext { space: s1, visible: &[s1] },
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: rift_protocol::WorkspaceSelector::Index(0),
                    follow: true,
                    window_id: None,
                },
            );
            let floating_after_move = eng.is_window_floating(lr2);

            // restore_layout
            let mut live = LayoutEngine::new(&vw, &ls);
            let mut lst = WindowStore::default();
            let _ = live.handle_event(&mut lst, LayoutEvent::SpaceExposed(s1, screen().size));
            live.update_space_display(s1, Some("disp-1"));
            let r2 = WindowId::new(4, 1);
            open_win(
                &mut live,
                &mut lst,
                s1,
                r2,
                "com.rule.Float",
                "R2",
                202,
                rect(200., 150., 500., 400.),
            );
            assert!(
                live.floating.floated_by_rule(r2),
                "precondition: rule float before restore_layout"
            );
            let _ = live
                .restore_layout(
                    path,
                    RestoreRequest {
                        scope: RestoreScope::Displays,
                        active_space: s1,
                        source: RestoreSource::CurrentSpace,
                    },
                    &[s1],
                    &mut lst,
                    &ls,
                )
                .unwrap();
            let restore_by_rule = live.floating.floated_by_rule(r2);

            assert!(
                startup_by_rule && floating_after_move && restore_by_rule,
                "pre-round-8 layout.ron dropped floated_by_rule on floating workspace: \
                 startup_by_rule={startup_by_rule}, floating_after_move_to_tiled_ws={floating_after_move}, \
                 restore_layout_by_rule={restore_by_rule}"
            );
        }

        /// NextWindow on a floating workspace cycles in its held order.
        #[test]
        fn next_window_on_a_floating_workspace_follows_its_held_order() {
            let s1 = SpaceId::new(10);
            let frames_map = [(s1, screen())].into_iter().collect();
            let mut eng =
                LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
            let mut st = WindowStore::default();
            let _ = eng.handle_event(&mut st, LayoutEvent::SpaceExposed(s1, screen().size));
            let ws0 = eng.workspaces.workspace_id_at(s1, Some(0)).unwrap();
            assert!(eng.set_workspace_floating(&st, ws0, true));

            let (w1, w2, w3) = (WindowId::new(1, 1), WindowId::new(1, 2), WindowId::new(1, 3));
            open_win(
                &mut eng,
                &mut st,
                s1,
                w1,
                "com.a.A",
                "W1",
                101,
                rect(10., 10., 400., 300.),
            );
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
            open_win(
                &mut eng,
                &mut st,
                s1,
                w2,
                "com.a.A",
                "W2",
                102,
                rect(200., 10., 400., 300.),
            );
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w2));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(s1, w1));
            // w3 arrives after the selected w1, so the held order is [w1, w3, w2].
            open_win(
                &mut eng,
                &mut st,
                s1,
                w3,
                "com.a.A",
                "W3",
                103,
                rect(500., 10., 400., 300.),
            );

            let held_order = eng.workspaces[ws0]
                .layout_system
                .windows(eng.workspaces[ws0].active_layout().unwrap(), WindowQuery::All);
            assert_eq!(held_order, vec![w1, w3, w2]);

            let n1 = eng
                .handle_command(&mut st, Some(s1), &[s1], &frames_map, LayoutCommand::NextWindow)
                .focus_window;
            let n2 = eng
                .handle_command(&mut st, Some(s1), &[s1], &frames_map, LayoutCommand::NextWindow)
                .focus_window;
            let n3 = eng
                .handle_command(&mut st, Some(s1), &[s1], &frames_map, LayoutCommand::NextWindow)
                .focus_window;

            // NextWindow steps forward through that order from w1.
            assert_eq!(
                [n1, n2, n3],
                [Some(w3), Some(w2), Some(w1)],
                "NextWindow on floating workspace ignored Held order {held_order:?}"
            );
        }
    }
}
