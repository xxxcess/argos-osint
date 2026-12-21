//! Passive collectors and policy checks, independent of the storage engine.
#[cfg(unix)]
mod disk;
pub mod enrich;
pub mod evidence;
pub mod model;
pub mod net;

use std::path::Path;

use chrono::Utc;
use fleetworks_contracts::watch::Observation;

fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Lives exclusively on the blocking pool between ticks. The caller must
/// revalidate the original registration before sampling and before committing.
pub struct Sampler {
    #[cfg(unix)]
    files: disk::Collector,
    network: Option<net::Collector>,
    include_files: bool,
}

impl Sampler {
    pub fn scoped(events: &net::ToolEvents, owner: &str, files: bool, network: bool) -> Self {
        Self {
            include_files: files,
            #[cfg(unix)]
            files: disk::Collector::default(),
            network: network.then(|| net::Collector::subscribe(events, owner)),
        }
    }

    pub fn sample(&mut self, root: &Path) -> Vec<Observation> {
        let now = now_ms();
        let mut rows = self
            .network
            .as_mut()
            .map(|collector| collector.sample(now))
            .unwrap_or_default();
        #[cfg(unix)]
        if self.include_files {
            rows.extend(self.files.sample(root, now));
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
        assert!(!network.include_files);
    }
}
