//! API-only Fleetworks native presentation and boundary effects.
//!
//! Production and development fixtures share this shell, state, views and handlers.

#![cfg(any(target_os = "macos", target_os = "linux"))]

pub mod accessibility;
mod activity_triage;
mod analysis;
mod analysis_views;
pub mod app;
pub mod assistant;
pub mod backend;
mod backend_views;
mod bbk;
mod bbk_migration;
mod bbk_narration;
mod bbk_timeline;
mod bbk_views;
pub mod brain;
mod bundled_datasets;
mod catalog;
mod chat_ui;
pub mod command_panel;
pub mod configuration;
mod configuration_views;
pub mod connection;
pub mod connection_profiles;
mod data_catalog;
mod presentation;
pub(crate) use presentation::{evidence_inspector, visual_primitives};
mod github_dataset;
mod guided;
pub use fleetworks_ui::icons;
pub mod inbox;
mod inbox_qa;
pub mod job_actions;
mod jobs_effects;
pub mod jobs_query;
pub mod launch;
pub mod local_backend;
mod log_effects;
pub mod logs;
pub mod maintenance;
pub mod maintenance_result;
mod material;
mod orbit;
pub mod pairing;
mod platform;
mod platform_trash;
mod readiness_cards;
pub mod rebind;
pub mod registration;
mod resource_settings;
mod rock;
mod search_catalog;
mod seed_wizard;
mod settings_window;
pub mod startup;
mod startup_checks;
mod studio_workspace;
pub mod submission;
pub use fleetworks_ui::theme;
pub mod transfer;
pub mod ui_components;
mod venture;
mod views;

mod watch;
mod workspace_lifecycle;
mod workspace_navigation;
pub mod workspaces;
mod workstation_activity;
pub mod workstation_dashboard;
mod workstation_folder_size;
mod workstation_settings;
mod workstation_status;

pub use app::Page;
pub use app::State;

#[cfg(test)]
mod appearance_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod tests;
