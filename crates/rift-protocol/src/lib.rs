// Modified in the Hajarat/rift fork, December 2026: exports the product constants and the request decoder.
//! Shared, platform-neutral protocol types for Rift.
//!
//! The server owns the runtime model and the client owns the Mach transport,
//! but both use these types at the wire boundary. JSON encoding remains an
//! implementation detail of the transport crates.

extern crate self as rift_protocol;

mod commands;
mod events;
mod layout;
mod product;
mod queries;
mod selectors;
mod transport;

pub use commands::{
    AnimationEasing, CommandArgument, ConfigCommand, FloatingWindowSize, FloatingWindowSizePreset,
    LayoutCommand, MetricsCommand, ReactorCommand, RiftCommand, ToggleWindowFloatingOptions,
};
pub use events::{EventKind, RiftEvent, StackInfo, WorkspaceId};
pub use layout::{
    Direction, DirectionalDistance, LayoutKind, LayoutMode, Orientation, ResizeOrientation,
};
pub use product::{BUNDLE_ID, PRODUCT_NAME};
pub use queries::{
    ApplicationData, ContainerNodeType, ContainerTreeNode, DisplayData, LayoutStateData, Point,
    Rect, Size, WindowData, WindowId, WindowLayoutPosition, WorkspaceData, WorkspaceLayoutData,
};
pub use selectors::{DisplaySelector, RestoreScope, RestoreSource, WorkspaceSelector};
pub use transport::{
    JsonRiftResponse, RequestDecodeError, RiftRequest, RiftResponse, WindowClaimFlags,
    decode_request,
};
