//! Capabilities, consent and bounded coverage for local monitoring sources.

use serde::Deserialize;
use serde::Serialize;

/// Enables granular local-source consent and the accompanying coverage catalog.
pub const WATCH_SOURCE_CATALOG_FEATURE: &str = "watch-source-catalog-v1";

/// Source row identities and their fixed catalog wire order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    FileMetadata,
    FileHashes,
    FileHosts,
    Interfaces,
    TcpSockets,
    RegisteredRequests,
    Dns,
    ProcessActivity,
    UrlHistory,
}

impl SourceKind {
    pub const ALL: [Self; 9] = [
        Self::FileMetadata,
        Self::FileHashes,
        Self::FileHosts,
        Self::Interfaces,
        Self::TcpSockets,
        Self::RegisteredRequests,
        Self::Dns,
        Self::ProcessActivity,
        Self::UrlHistory,
    ];

    pub const SAMPLE_INTERVAL_MS: u64 = 5_000;
    pub const TCP_INTERVAL_MS: u64 = 15_000;

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FileMetadata => "File revisions and removals",
            Self::FileHashes => "File hashes",
            Self::FileHosts => "Hosts in files",
            Self::Interfaces => "Interface traffic",
            Self::TcpSockets => "Established TCP snapshots",
            Self::RegisteredRequests => "Registered tool requests",
            Self::Dns => "DNS activity",
            Self::ProcessActivity => "Process activity",
            Self::UrlHistory => "URL history",
        }
    }

    #[must_use]
    pub const fn scope(self) -> &'static str {
        match self {
            Self::FileMetadata => "Private Workstation root and permitted relative entries",
            Self::FileHashes => "Reads entire eligible revisions in bounded slices",
            Self::FileHosts => "Reads up to 64 KiB per eligible revision",
            Self::Interfaces => "Non-loopback interfaces with observable network context",
            Self::TcpSockets => "Current-user connections visible in the Linux network namespace",
            Self::RegisteredRequests => "Send attempts in jobs for this registered workstation",
            Self::Dns | Self::ProcessActivity | Self::UrlHistory => "No collector",
        }
    }

    #[must_use]
    pub const fn retained_fields(self) -> &'static str {
        match self {
            Self::FileMetadata => "Relative path, sample time, revision or removal, size",
            Self::FileHashes => "SHA-256 and local signature or executable-header warning",
            Self::FileHosts => "Up to one HTTP or HTTPS host per revision",
            Self::Interfaces => "Interface, context tag, interval, byte and packet deltas",
            Self::TcpSockets => "Remote IP and port, time, count, application label when known",
            Self::RegisteredRequests => "Time, host, registered tool, job reference",
            Self::Dns | Self::ProcessActivity | Self::UrlHistory => "None",
        }
    }

    #[must_use]
    pub const fn reads_content(self) -> bool {
        matches!(self, Self::FileHashes | Self::FileHosts)
    }

    #[must_use]
    pub const fn sampling_interval_ms(self) -> Option<u64> {
        match self {
            Self::FileMetadata | Self::FileHashes | Self::FileHosts | Self::Interfaces => {
                Some(Self::SAMPLE_INTERVAL_MS)
            }
            Self::TcpSockets => Some(Self::TCP_INTERVAL_MS),
            Self::RegisteredRequests | Self::Dns | Self::ProcessActivity | Self::UrlHistory => None,
        }
    }
}

/// Each source requires a positive choice. Broad group and platform authorization
/// are checked by the broker and backend before a sampler can use a selection.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceSelection {
    pub file_metadata: bool,
    pub file_hashes: bool,
    pub file_hosts: bool,
    pub interfaces: bool,
    pub tcp_sockets: bool,
    pub registered_requests: bool,
}

impl SourceSelection {
    #[must_use]
    pub const fn enabled(self, kind: SourceKind) -> bool {
        match kind {
            SourceKind::FileMetadata => self.file_metadata,
            SourceKind::FileHashes => self.file_hashes,
            SourceKind::FileHosts => self.file_hosts,
            SourceKind::Interfaces => self.interfaces,
            SourceKind::TcpSockets => self.tcp_sockets,
            SourceKind::RegisteredRequests => self.registered_requests,
            SourceKind::Dns | SourceKind::ProcessActivity | SourceKind::UrlHistory => false,
        }
    }

    /// Change a selectable source. Callers validate the completed selection
    /// before starting collection.
    pub fn set(&mut self, kind: SourceKind, enabled: bool) {
        match kind {
            SourceKind::FileMetadata => {
                self.file_metadata = enabled;
                if !enabled {
                    self.file_hashes = false;
                    self.file_hosts = false;
                }
            }
            SourceKind::FileHashes => self.file_hashes = enabled,
            SourceKind::FileHosts => self.file_hosts = enabled,
            SourceKind::Interfaces => self.interfaces = enabled,
            SourceKind::TcpSockets => self.tcp_sockets = enabled,
            SourceKind::RegisteredRequests => self.registered_requests = enabled,
            SourceKind::Dns | SourceKind::ProcessActivity | SourceKind::UrlHistory => {}
        }
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        !SourceKind::ALL.into_iter().any(|kind| self.enabled(kind))
    }

    #[must_use]
    pub fn is_valid_for(self, catalog: &SourceCatalog) -> bool {
        !self.is_empty()
            && (self.file_metadata || (!self.file_hashes && !self.file_hosts))
            && SourceKind::ALL
                .into_iter()
                .all(|kind| !self.enabled(kind) || catalog.get(kind).is_supported())
    }
}

/// Recent coverage of an explicitly selected source.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceAvailability {
    Disabled,
    Unsupported,
    Starting,
    Present,
    Partial,
    Denied,
    Interrupted,
}

impl SourceAvailability {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Off",
            Self::Unsupported => "Unavailable on this platform",
            Self::Starting => "Waiting for comparable samples",
            Self::Present => "Observed",
            Self::Partial => "Partial coverage",
            Self::Denied => "Permission denied",
            Self::Interrupted => "Observation interrupted",
        }
    }
}

/// Only the last attempted sample updates these fields. Sparse sources can
/// have valid coverage with no new observation rows in a broker pulse.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCoverage {
    pub availability: SourceAvailability,
    pub sampled_at_ms: Option<u64>,
    /// Number of gaps affecting the latest reported coverage.
    pub gap_count: u64,
}

impl SourceCoverage {
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        !matches!(self.availability, SourceAvailability::Unsupported)
    }

    #[must_use]
    pub const fn is_selected(&self) -> bool {
        !matches!(
            self.availability,
            SourceAvailability::Disabled | SourceAvailability::Unsupported
        )
    }
}

/// Current support and consent in catalog order, with fixed wire bounds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCatalog {
    sources: [SourceCoverage; SourceKind::ALL.len()],
}

impl SourceCatalog {
    #[must_use]
    pub fn new(supported: &[SourceKind], selection: SourceSelection) -> Self {
        let sources = SourceKind::ALL.map(|kind| SourceCoverage {
            availability: if !supported.contains(&kind) {
                SourceAvailability::Unsupported
            } else if selection.enabled(kind) {
                SourceAvailability::Starting
            } else {
                SourceAvailability::Disabled
            },
            sampled_at_ms: None,
            gap_count: 0,
        });
        Self { sources }
    }

    #[must_use]
    pub const fn get(&self, kind: SourceKind) -> &SourceCoverage {
        &self.sources[kind as usize]
    }

    pub fn entries(&self) -> impl Iterator<Item = (SourceKind, &SourceCoverage)> {
        SourceKind::ALL.into_iter().zip(self.sources.iter())
    }

    #[must_use]
    pub fn selection(&self) -> SourceSelection {
        let mut selection = SourceSelection::default();
        for (kind, coverage) in self.entries() {
            selection.set(kind, coverage.is_selected());
        }
        selection
    }

    /// Update a collector's enabled source. An unselected source stays unobserved.
    pub fn record(
        &mut self,
        kind: SourceKind,
        availability: SourceAvailability,
        sampled_at_ms: u64,
        gap_count: u64,
    ) {
        let coverage = &mut self.sources[kind as usize];
        if coverage.is_selected()
            && !matches!(
                availability,
                SourceAvailability::Disabled | SourceAvailability::Unsupported
            )
        {
            *coverage = SourceCoverage {
                availability,
                sampled_at_ms: Some(sampled_at_ms),
                gap_count,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_supported_sources_are_admitted() {
        let catalog = SourceCatalog::new(
            &[
                SourceKind::FileMetadata,
                SourceKind::FileHosts,
                SourceKind::Interfaces,
            ],
            SourceSelection::default(),
        );
        let mut choice = SourceSelection::default();
        assert!(!choice.is_valid_for(&catalog));
        choice.file_hosts = true;
        assert!(!choice.is_valid_for(&catalog));
        choice.file_metadata = true;
        assert!(choice.is_valid_for(&catalog));
        choice.tcp_sockets = true;
        assert!(!choice.is_valid_for(&catalog));
        assert!(serde_json::from_str::<SourceSelection>(r#"{"dns":true}"#).is_err());
    }

    #[test]
    fn a_disabled_source_does_not_turn_into_a_measured_zero() {
        let mut catalog = SourceCatalog::new(
            &[SourceKind::RegisteredRequests, SourceKind::Interfaces],
            SourceSelection {
                registered_requests: true,
                ..SourceSelection::default()
            },
        );
        catalog.record(SourceKind::Interfaces, SourceAvailability::Present, 123, 0);
        assert_eq!(
            catalog.get(SourceKind::Interfaces).availability,
            SourceAvailability::Disabled
        );
        assert_eq!(catalog.get(SourceKind::Interfaces).sampled_at_ms, None);
        assert_eq!(
            catalog.get(SourceKind::RegisteredRequests).availability,
            SourceAvailability::Starting
        );
        catalog.record(
            SourceKind::RegisteredRequests,
            SourceAvailability::Present,
            123,
            0,
        );
        assert_eq!(
            catalog.get(SourceKind::RegisteredRequests).sampled_at_ms,
            Some(123)
        );
    }
}
