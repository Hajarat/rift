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
        },
        frame_monotonic: frame,
        is_manageable: true,
        manage_override: None,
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
        && engine.reconcile_saved_window(store, window, live, MatchScope::Space(space))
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
        r#""floating":(floating_windows:[],last_floating_focus:None),"floating_positions":(positions:{})"#,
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
            floating: true,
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
        ));
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowAdded(left, reused_id));

        // Park Calculator on floating `right` and return to tiled `left`: it was NEVER floated by hand
        // and no longer has an app rule, so it must not carry Notes' by_hand record.
        let ws_l = eng3.workspaces.active_workspace(left).unwrap();
        let ws_r = eng3.workspaces.active_workspace(right).unwrap();
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowRemovedPreserveFloating(reused_id));
        eng3.workspaces.assign_window_to_workspace(&mut st3, right, reused_id, ws_r);
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowRemovedPreserveFloating(reused_id));
        eng3.workspaces.assign_window_to_workspace(&mut st3, left, reused_id, ws_l);
        let _ = eng3.handle_event(&mut st3, LayoutEvent::WindowAdded(left, reused_id));
        assert!(
            !eng3.is_window_floating(reused_id) && !eng.floating.floated_by_hand(reused_id),
            "Calculator (app-rule float reusing saved Notes' WindowId) inherited by_hand={} and persisted it into Session 3 (floating={})",
            eng.floating.floated_by_hand(reused_id),
            eng3.is_window_floating(reused_id)
        );
    }

    #[test]
    fn a_window_dropped_with_its_space_at_startup_leaves_no_hand_record() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, s1, w_gone, "com.apple.Calculator");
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
            floating: true,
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

        let _ = open_with_app_rule(&mut eng, &mut st, space, w_pending, "com.apple.Calculator");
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

        // Move left's active workspace onto right -> ws_right_active becomes hidden on right!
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

        // Move active workspace ws_left_active off left -> ws_left_hidden becomes active on left!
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
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, space, w0, "com.apple.Calculator");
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
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, space, w_calc, "com.apple.Calculator");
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

        // Unrelated config reload or app rediscovery re-evaluates rules with NO rule change.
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
            floating: true,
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
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, left, w_calc, "com.apple.Calculator");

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
    fn an_app_rule_float_moved_off_a_floating_workspace_tiles_on_a_native_move() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, left, w_calc, "com.apple.Calculator");

        // Move w_calc from floating ws_l[0] to tiled ws_l[1] (tiles w_calc).
        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            left,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(1),
                follow: true,
                window_id: Some(w_calc.idx.get()),
            },
        );
        assert!(!eng.is_window_floating(w_calc));

        assert!(eng.set_workspace_floating(&st, ws_l[1], true));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_calc));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_calc, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_calc));
        assert!(
            !eng.is_window_floating(w_calc),
            "app-rule float tiled by MoveWindowToWorkspace off floating workspace still floats (floated_by_rule={})",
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
            floating: true,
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
        let _ = open_with_app_rule(&mut eng, &mut st, left, calculator, "com.apple.Calculator");
        assert!(eng.floating.floated_by_rule(calculator));
        let saved = eng.serialize_to_string(&st);
        let legacy = saved.replace(
            &format!("by_rule:[{}]", ron::to_string(&calculator).unwrap()),
            "",
        );
        assert_ne!(legacy, saved, "the saved file records the rule reason: {saved}");

        for (name, text) in [("this round's file", &saved), ("an older file", &legacy)] {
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
        let _ = open_with_app_rule(&mut eng, &mut st, left, calculator, "com.apple.Calculator");
        assert!(eng.is_window_floating(calculator) && !eng.floating.floated_by_rule(calculator));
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
                    floating: true,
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
                match rng.below(16) {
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
                            self.st.remove_window(window);
                            let _ = self
                                .eng
                                .handle_event(&mut self.st, LayoutEvent::WindowRemoved(window));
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
                            self.minimized.push(window);
                            self.st.window_mut(window).unwrap().info.is_minimized = true;
                            let _ = self
                                .eng
                                .handle_event(&mut self.st, LayoutEvent::WindowSuspended(window));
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
                        let before: Vec<_> = self
                            .alive
                            .iter()
                            .map(|&w| {
                                (
                                    w,
                                    self.eng.is_window_floating(w),
                                    self.eng.floating.floated_by_hand(w),
                                    self.eng.floating.floated_by_rule(w),
                                )
                            })
                            .collect();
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
                        for (w, floating, by_hand, by_rule) in before {
                            let now = (
                                self.eng.is_window_floating(w),
                                self.eng.floating.floated_by_hand(w),
                                self.eng.floating.floated_by_rule(w),
                            );
                            if now != (floating, by_hand, by_rule) {
                                self.fail(
                                    seed,
                                    format!(
                                        "restoring the layout just saved changed window {} from \
                                         (floating, by hand, by rule) {:?} to {now:?}",
                                        w.idx,
                                        (floating, by_hand, by_rule)
                                    ),
                                );
                            }
                        }
                    }
                    13 => {
                        if let Some(window) = self.pick(rng, true) {
                            let direction = [
                                Direction::Left,
                                Direction::Right,
                                Direction::Up,
                                Direction::Down,
                            ][rng.below(4)];
                            self.steps.push(format!("move {} {direction:?}", window.idx));
                            let space = self.focus(window);
                            let _ = self.command(space, LayoutCommand::MoveNode(direction));
                        }
                    }
                    _ => {
                        if let Some(window) = self.pick(rng, true) {
                            let direction = [
                                Direction::Left,
                                Direction::Right,
                                Direction::Up,
                                Direction::Down,
                            ][rng.below(4)];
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
                let back = match direction {
                    Direction::Left => Direction::Right,
                    Direction::Right => Direction::Left,
                    Direction::Up => Direction::Down,
                    Direction::Down => Direction::Up,
                };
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

            fn check(&self, seed: u64, rule_marks: &[(WindowId, bool)], rules_ran: bool) {
                for &window in &self.alive {
                    let floating = self.eng.is_window_floating(window);
                    let by_hand = self.eng.floating.floated_by_hand(window);
                    let by_rule = self.eng.floating.floated_by_rule(window);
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
                    if floating
                        && self.workspaces().into_iter().any(|id| {
                            let entry = &self.eng.workspaces[id];
                            entry.layout_state.all_layouts().any(|layout| {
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
