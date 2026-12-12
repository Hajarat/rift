// Modified in the Hajarat/rift fork, December 2026: looks up its SkyLight functions at run time
// instead of linking them.
//! Dims every window in each active Rift workspace except the focused window.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::{CStr, c_char, c_float, c_int, c_void};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use rift_client::{EventKind, RiftEvent, RiftMachClient};

type ConnID = i32;
type WinID = u32;
type CGError = i32;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

// -1.0 = fully dimmed, 0.0 = normal, 1.0 = full brightness.
const DIMMED: f32 = -0.45;
const NORMAL: f32 = 0.0;

type DimmedBySpace = HashMap<u64, HashSet<WinID>>;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// SkyLight's private functions, looked up by name when the example starts, so that a
/// macOS without them gets an error instead of a binary that cannot launch.
struct SkyLight {
    main_connection_id: unsafe extern "C" fn() -> ConnID,
    set_window_list_brightness: unsafe extern "C" fn(
        cid: ConnID,
        window_list: *const WinID,
        brightness_levels: *const c_float,
        count: isize,
    ) -> CGError,
}

static SKYLIGHT: OnceLock<SkyLight> = OnceLock::new();

impl SkyLight {
    fn load() -> Result<&'static Self> {
        const PATH: &CStr = c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";
        const RTLD_LAZY: c_int = 0x1;
        // SAFETY: the path is a NUL-terminated constant.
        let handle = unsafe { dlopen(PATH.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return Err("could not load SkyLight".into());
        }
        let lookup = |name: &CStr| {
            // SAFETY: the handle came from dlopen and the name is NUL-terminated.
            let address = unsafe { dlsym(handle, name.as_ptr()) };
            if address.is_null() {
                Err(format!("this macOS lacks {}", name.to_string_lossy()))
            } else {
                Ok(address)
            }
        };
        let main_connection_id = lookup(c"SLSMainConnectionID")?;
        let set_window_list_brightness = lookup(c"SLSSetWindowListBrightness")?;
        // Each address was looked up by its function's name, and each pointer type is the
        // signature macOS gives it.
        let skylight = SkyLight {
            // SAFETY: see above.
            main_connection_id: unsafe {
                std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> ConnID>(
                    main_connection_id,
                )
            },
            // SAFETY: see above.
            set_window_list_brightness: unsafe {
                std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(ConnID, *const WinID, *const c_float, isize) -> CGError,
                >(set_window_list_brightness)
            },
        };
        Ok(SKYLIGHT.get_or_init(|| skylight))
    }
}

struct Dimmer {
    client: RiftMachClient,
    cid: ConnID,
    dimmed: Arc<Mutex<DimmedBySpace>>,
    space_by_display: HashMap<String, u64>,
}

impl Dimmer {
    fn new(client: RiftMachClient) -> Self {
        Self {
            client,
            // SAFETY: SLSMainConnectionID takes no arguments.
            cid: SKYLIGHT.get().map_or(0, |skylight| unsafe { (skylight.main_connection_id)() }),
            dimmed: Arc::default(),
            space_by_display: HashMap::new(),
        }
    }

    fn initialize(&mut self) -> Result<()> {
        let displays = self.client.get_displays()?;

        for display in displays {
            let Some(space_id) = display.space else {
                continue;
            };

            self.space_by_display.insert(display.uuid, space_id);

            if display.is_active_space {
                self.refresh(space_id)?;
            }
        }

        Ok(())
    }

    fn handle_event(&mut self, event: &RiftEvent) -> Result<()> {
        let Some(space_id) = event.space_id_opt() else {
            return Ok(());
        };

        match event {
            RiftEvent::WorkspaceChanged { display_uuid, .. } => {
                if let Some(display) = display_uuid.as_deref()
                    && let Some(old_space) = self.space_by_display.insert(display.into(), space_id)
                    && old_space != space_id
                {
                    self.reset(old_space)?;
                }

                self.refresh(space_id)?;
            }

            RiftEvent::FocusedWindowChanged { .. } | RiftEvent::WindowsChanged { .. } => {
                self.refresh(space_id)?;
            }

            _ => {}
        }

        Ok(())
    }

    fn refresh(&self, space_id: u64) -> Result<()> {
        let workspaces = self.client.get_workspaces(Some(space_id))?;

        let desired: HashSet<WinID> = workspaces
            .into_iter()
            .find(|workspace| workspace.is_active)
            .into_iter()
            .flat_map(|workspace| workspace.windows)
            .filter(|window| !window.is_focused)
            .filter_map(|window| window.window_server_id.and_then(|id| id.try_into().ok()))
            .collect();

        let mut dimmed = lock(&self.dimmed);
        let empty = HashSet::new();
        let current = dimmed.get(&space_id).unwrap_or(&empty);

        let changes = current
            .difference(&desired)
            .copied()
            .map(|id| (id, NORMAL))
            .chain(desired.difference(current).copied().map(|id| (id, DIMMED)));

        set_brightness(self.cid, changes)?;

        if desired.is_empty() {
            dimmed.remove(&space_id);
        } else {
            dimmed.insert(space_id, desired);
        }

        Ok(())
    }

    fn reset(&self, space_id: u64) -> Result<()> {
        let mut dimmed = lock(&self.dimmed);

        let Some(windows) = dimmed.remove(&space_id) else {
            return Ok(());
        };

        set_brightness(self.cid, windows.into_iter().map(|id| (id, NORMAL)))
    }
}

impl Drop for Dimmer {
    fn drop(&mut self) { restore_all(self.cid, &self.dimmed); }
}

fn lock(state: &Mutex<DimmedBySpace>) -> MutexGuard<'_, DimmedBySpace> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn restore_all(cid: ConnID, state: &Mutex<DimmedBySpace>) {
    let mut state = lock(state);

    let windows: HashSet<_> = state.drain().flat_map(|(_, windows)| windows).collect();

    let _ = set_brightness(cid, windows.into_iter().map(|id| (id, NORMAL)));
}

fn set_brightness(cid: ConnID, changes: impl IntoIterator<Item = (WinID, f32)>) -> Result<()> {
    let (windows, levels): (Vec<_>, Vec<_>) = changes.into_iter().unzip();

    if windows.is_empty() {
        return Ok(());
    }

    let skylight = SKYLIGHT.get().ok_or("SkyLight is not loaded")?;
    // SAFETY: both lists hold `windows.len()` items and outlive the call.
    let result = unsafe {
        (skylight.set_window_list_brightness)(
            cid,
            windows.as_ptr(),
            levels.as_ptr(),
            windows.len() as isize,
        )
    };

    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("SLSSetWindowListBrightness failed: {result}")).into())
    }
}

fn main() -> Result<()> {
    SkyLight::load()?;
    let client = RiftMachClient::connect()?;
    let events = client.subscribe(EventKind::All)?;
    let mut dimmer = Dimmer::new(client);

    let cid = dimmer.cid;
    let dimmed = Arc::clone(&dimmer.dimmed);

    ctrlc::set_handler(move || {
        restore_all(cid, &dimmed);
        std::process::exit(130);
    })?;

    dimmer.initialize()?;

    loop {
        dimmer.handle_event(&events.recv_event()?)?;
    }
}
