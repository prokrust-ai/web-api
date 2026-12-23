pub use connect_sdk as connect;
pub use proto_sdk as proto;

mod activity;
mod artifact_identity;
mod artifacts;
mod auth;
mod connectors;
mod deletion;
mod kubernetes;
mod licensing;
mod performance;
mod placement;
mod playground;
mod query_deletion;
mod query_inventory;
mod query_list;
mod services;
mod session;
mod setup;
mod snapshot_build;
mod snapshot_history;
mod snapshot_preparation;
mod study_deletion;
mod title;
mod ui;
mod workspace_placement;

pub use placement::WorkloadPlacementProfile;
pub use services::{router, router_with_placement};
pub use ui::with_ui;

#[cfg(test)]
mod live_snapshot_tests;
