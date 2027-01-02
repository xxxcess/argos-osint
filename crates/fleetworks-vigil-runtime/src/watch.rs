//! Passive collectors and policy checks, independent of the storage engine.
#[cfg(unix)]
mod disk;
pub mod enrich;
pub mod evidence;
pub mod host_memory;
pub mod intelligence;
pub mod model;
pub mod net;

use std::path::Path;

use chrono::Utc;
use fleetworks_contracts::watch::sources::{SourceCatalog, SourceKind, SourceSelection};
use fleetworks_contracts::watch::Observation;

/// Report the local runtime's source support without opening any source.
#[must_use]
pub fn source_catalog(selection: Option<SourceSelection>) -> SourceCatalog {
    use SourceKind::*;
    let supported: &[SourceKind] = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        &[
            FileMetadata,
            FileHashes,
            FileHosts,
            Interfaces,
            TcpSockets,
            RegisteredRequests,
        ]
    } else if cfg!(all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )) {
        &[
            FileMetadata,
            FileHashes,
            FileHosts,
            Interfaces,
            RegisteredRequests,
        ]
    } else {
        &[]
    };
    SourceCatalog::new(supported, selection.unwrap_or_default())
}

fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Lives exclusively on the blocking pool between ticks. The caller must
/// revalidate the original registration before sampling and before committing.
pub struct Sampler {
    #[cfg(unix)]
    files: Option<disk::Collector>,
    network: Option<net::Collector>,
    catalog: SourceCatalog,
}

impl Sampler {
    /// Preserve the explicitly confirmed bundled scope for legacy clients.
    pub fn scoped(events: &net::ToolEvents, owner: &str, files: bool, network: bool) -> Self {
        let sources = SourceSelection {
            file_metadata: files,
            file_hashes: files,
            file_hosts: files,
            interfaces: network,
            tcp_sockets: network && cfg!(target_os = "linux"),
            registered_requests: network,
        };
        Self::new(events, owner, sources, true)
    }

    /// Bind a new sampler only for a nonempty supported selection. The caller
    /// must separately verify registration, broad grants, and fresh consent.
    #[must_use]
    pub fn with_sources(
        events: &net::ToolEvents,
        owner: &str,
        sources: SourceSelection,
    ) -> Option<Self> {
        sources
            .is_valid_for(&source_catalog(None))
            .then(|| Self::new(events, owner, sources, false))
    }

    fn new(events: &net::ToolEvents, owner: &str, sources: SourceSelection, legacy: bool) -> Self {
        let network = sources.interfaces || sources.tcp_sockets || sources.registered_requests;
        Self {
            #[cfg(unix)]
            files: sources
                .file_metadata
                .then(|| disk::Collector::new(sources.file_hashes, sources.file_hosts)),
            network: network.then(|| net::Collector::selected(events, owner, sources, legacy)),
            catalog: source_catalog(Some(sources)),
        }
    }

    /// Receive coverage from the latest sampled sources without collecting again.
    #[must_use]
    pub fn catalog(&self) -> SourceCatalog {
        self.catalog.clone()
    }

    pub fn sample(&mut self, root: &Path) -> Vec<Observation> {
        #[cfg(not(unix))]
        let _ = root;
        let now = now_ms();
        let mut rows = self
            .network
            .as_mut()
            .map(|collector| collector.sample(now, &mut self.catalog))
            .unwrap_or_default();
        #[cfg(unix)]
        if let Some(files) = &mut self.files {
            rows.extend(files.sample(root, now));
            files.record_coverage(&mut self.catalog);
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_scope_means_no_file_access_or_network_subscription() {
        let registry = net::ToolEvents::default();
        let mut sampler = Sampler::scoped(&registry, "test", false, false);
        assert!(sampler.network.is_none());
        assert!(sampler.sample(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn file_scope_does_not_subscribe_to_job_events() {
        let registry = net::ToolEvents::default();
        let sampler = Sampler::scoped(&registry, "test", true, false);
        assert!(sampler.network.is_none());
        let network = Sampler::scoped(&registry, "test", false, true);
        assert!(network.network.is_some());
        #[cfg(unix)]
        assert!(network.files.is_none());
    }

    #[cfg(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    #[tokio::test]
    async fn registered_request_only_sampling_does_not_open_files_or_network_collectors() {
        use fleetworks_contracts::watch::sources::SourceAvailability;
        use fleetworks_contracts::watch::Kind;
        use url::Url;

        let registry = net::ToolEvents::default();
        let selection = SourceSelection {
            registered_requests: true,
            ..SourceSelection::default()
        };
        let mut sampler = Sampler::with_sources(&registry, "owner", selection).unwrap();
        #[cfg(unix)]
        assert!(sampler.files.is_none());
        let url = Url::parse("https://example.invalid/private").unwrap();
        registry
            .scope("owner", "job", async {
                net::attempt("tool", &url);
            })
            .await;
        let rows = sampler.sample(Path::new("/nonexistent"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, Kind::Request);
        assert_eq!(rows[0].source, Some(SourceKind::RegisteredRequests));
        let catalog = sampler.catalog();
        assert_eq!(catalog.selection(), selection);
        assert_eq!(
            catalog.get(SourceKind::Interfaces).availability,
            SourceAvailability::Disabled
        );
        assert_eq!(catalog.get(SourceKind::TcpSockets).sampled_at_ms, None);
        assert_eq!(
            catalog.get(SourceKind::RegisteredRequests).availability,
            SourceAvailability::Present
        );
    }

    #[cfg(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    #[tokio::test]
    async fn enabling_another_network_source_does_not_subscribe_to_jobs() {
        let registry = net::ToolEvents::default();
        let selection = SourceSelection {
            interfaces: true,
            ..SourceSelection::default()
        };
        let sampler = Sampler::with_sources(&registry, "owner", selection).unwrap();
        assert_eq!(sampler.catalog().selection(), selection);
        let url = url::Url::parse("https://example.invalid").unwrap();
        registry
            .scope("owner", "job", async {
                net::attempt("tool", &url);
            })
            .await;
        assert!(!sampler.network.as_ref().unwrap().has_request_subscription());
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    #[test]
    fn unsupported_tcp_scope_cannot_start_a_collector() {
        let selection = SourceSelection {
            tcp_sockets: true,
            ..SourceSelection::default()
        };
        let registry = net::ToolEvents::default();
        assert!(!source_catalog(None)
            .get(SourceKind::TcpSockets)
            .is_supported());
        assert!(Sampler::with_sources(&registry, "owner", selection).is_none());
    }
}
