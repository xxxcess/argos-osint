//! Shared services for Argos apps: memory recall, providers, and hardware.

#![allow(
    dead_code,
    clippy::nonminimal_bool,
    clippy::too_many_arguments,
    clippy::single_match,
    clippy::if_same_then_else,
    clippy::type_complexity,
    clippy::redundant_closure,
    clippy::bool_comparison,
    clippy::cloned_ref_to_slice_refs,
    clippy::needless_option_as_deref,
    clippy::empty_line_after_doc_comments
)]

#[cfg(not(feature = "surreal"))]
compile_error!(
    "argos-osint-core needs the `embedded` or `server` feature: SurrealDB is its only storage"
);

#[cfg(all(test, feature = "server"))]
extern crate self as argos_osint_core;

#[cfg(all(test, feature = "server"))]
#[path = "../tests/support/mod.rs"]
mod storage_fixture;

pub mod actor_catalog;
pub mod analysis;
mod analysis_decoding;
pub mod async_bridge;
pub mod atlas;
pub mod atlas_actor_index;
pub mod atlas_admission_maintenance;
pub mod atlas_calibration;
pub mod atlas_classify;
#[cfg(test)]
mod atlas_classify_tests;
pub mod atlas_derivative_worker;
pub mod atlas_insights;
pub mod atlas_memory;
pub mod atlas_metadata;
pub mod atlas_recall_tests;
pub mod atlas_store;
pub mod atlas_taxonomy;
pub mod atlas_work;
pub mod brain;
pub mod brain_actor_dedup;
pub mod brain_actors;
pub mod brain_backfill;
pub mod brain_browse;
pub mod brain_graph;
pub mod brain_kinds;
pub mod brain_neighborhood_brief;
pub mod brain_neighborhood_brief_exec;
pub mod brain_query;
pub mod brain_schema;
pub mod brain_scope;
mod brain_source_lifecycle;
pub mod brain_topology;
pub mod cancellation;
pub mod classifier;
pub mod config_commit;
pub mod config_transfer;
#[cfg(test)]
mod config_transfer_tests;
pub mod current_configuration;
pub mod data_paths;
pub mod embed;
pub mod events;
pub mod evidence;
pub mod explore;
pub mod graph_policy;
pub mod hardware;
mod http_client;
pub mod intel_recon;
#[cfg(feature = "surreal")]
pub mod intel_service;
#[cfg(feature = "surreal")]
mod intel_topology;
pub mod intelligence_contracts;
pub mod investigation;
pub mod iso3166;
pub mod job_cleanup;
pub mod job_registry;
pub mod jobs_view;
#[cfg(all(feature = "classifier", feature = "legacy-natural-fixtures"))]
pub(crate) mod js_runtime_budget;
pub mod memory_metadata;
pub mod model_exec;
pub mod nlp;
pub mod osint;
pub mod paths;
pub mod pipeline;
pub mod profile_stats;
pub mod provider;
pub mod provider_adapters;
mod provider_admission;
pub mod provider_attempt;
pub mod provider_capabilities;
pub mod provider_chain;
pub mod provider_diag;
pub mod provider_execution_schema;
pub mod provider_metrics;
mod provider_rate_limit;
pub mod provider_request;
pub mod recon;
pub mod related_articles;
pub mod related_global;
pub mod request_policy;
pub mod scheduler;
pub mod secrets;
#[cfg(feature = "surreal")]
pub mod storage;
pub mod store;
pub mod subscription;
pub mod summarization;
pub mod tasks;
pub mod telemetry;
#[cfg(test)]
pub(crate) mod test_clock;
#[cfg(test)]
pub(crate) mod test_diag;
#[cfg(feature = "surreal")]
pub mod watch;

/// Preserve existing Embedded storage and API imports.
pub use fleetworks_bbk_engine as bbk;
