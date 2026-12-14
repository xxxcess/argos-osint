//! Bounded independent execution lanes behind one durable queue/relay. A
//! blocked bulk lane cannot hold another lane's execution future or channel.

use argos_osint_core::osint::manual;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::classifier_activation;
use argos_osint_core::storage::setup_jobs;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::Semaphore;

/// Safety bound for broker deliveries and pre-claim work. Analysis execution
/// is governed separately by the host resource ledger.
const MAX_ANALYSIS_DELIVERIES: usize = 32;
const SINGLE_WRITER_DELIVERIES: usize = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane {
    Tools,
    Seed,
    Train,
    Activate,
    Reindex,
    Analysis,
}

impl Lane {
    pub const ALL: [Self; 6] = [
        Self::Tools,
        Self::Seed,
        Self::Train,
        Self::Activate,
        Self::Reindex,
        Self::Analysis,
    ];

    pub fn pool(self) -> &'static str {
        match self {
            Self::Tools => manual::TOOLS_POOL,
            Self::Seed => setup_jobs::SEED_POOL,
            Self::Train => setup_jobs::TRAIN_POOL,
            Self::Activate => classifier_activation::POOL,
            Self::Reindex => setup_jobs::REINDEX_POOL,
            Self::Analysis => analysis::POOL,
        }
    }
}

pub enum RouteError<T> {
    Full(T),
    Unknown(T),
}

pub struct Routes<T> {
    lanes: Vec<(Lane, mpsc::Sender<Routed<T>>, Arc<Semaphore>)>,
}

pub struct Routed<T> {
    value: T,
    permit: OwnedSemaphorePermit,
}
impl<T> Routed<T> {
    pub fn into_parts(self) -> (T, OwnedSemaphorePermit) {
        (self.value, self.permit)
    }
}

/// A resource lane paired with its bounded delivery receiver.
pub type LaneReceiver<T> = (Lane, mpsc::Receiver<Routed<T>>);

#[cfg(test)]
pub fn bounded<T>(reindex: bool) -> (Routes<T>, Vec<LaneReceiver<T>>) {
    bounded_for_capabilities(reindex, true, false)
}

pub fn bounded_for_capabilities<T>(
    reindex: bool,
    classifier: bool,
    analysis: bool,
) -> (Routes<T>, Vec<LaneReceiver<T>>) {
    let mut senders = Vec::new();
    let mut receivers = Vec::new();
    for lane in Lane::ALL {
        if lane == Lane::Reindex && !reindex {
            continue;
        }
        if !classifier && matches!(lane, Lane::Train | Lane::Activate) {
            continue;
        }
        if lane == Lane::Analysis && !analysis {
            continue;
        }
        let delivery_limit = if lane == Lane::Analysis {
            MAX_ANALYSIS_DELIVERIES
        } else {
            SINGLE_WRITER_DELIVERIES
        };
        let (sender, receiver) = mpsc::channel(delivery_limit);
        senders.push((lane, sender, Arc::new(Semaphore::new(delivery_limit))));
        receivers.push((lane, receiver));
    }
    (Routes { lanes: senders }, receivers)
}

impl<T> Routes<T> {
    pub fn try_send(&self, pool: &str, value: T) -> Result<(), RouteError<T>> {
        let Some((_, sender, capacity)) =
            self.lanes.iter().find(|(lane, _, _)| lane.pool() == pool)
        else {
            return Err(RouteError::Unknown(value));
        };
        let Ok(permit) = Arc::clone(capacity).try_acquire_owned() else {
            return Err(RouteError::Full(value));
        };
        sender
            .try_send(Routed { value, permit })
            .map_err(|error| RouteError::Full(error.into_inner().value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blocked_bulk_lane_does_not_block_interactive_or_other_resource_work() {
        let (routes, mut receivers) = bounded::<u8>(true);
        let (_, mut seed) = receivers.remove(1);
        let (_, mut tools) = receivers.remove(0);
        assert!(routes.try_send(setup_jobs::SEED_POOL, 1).is_ok());
        assert!(routes.try_send(setup_jobs::TRAIN_POOL, 4).is_ok());
        assert!(routes.try_send(classifier_activation::POOL, 5).is_ok());
        assert!(matches!(
            routes.try_send(setup_jobs::SEED_POOL, 2),
            Err(RouteError::Full(2))
        ));
        assert!(routes.try_send(manual::TOOLS_POOL, 3).is_ok());
        let (value, tool_slot) = tools.recv().await.expect("interactive route").into_parts();
        assert_eq!(value, 3);
        drop(tool_slot);
        let (value, seed_slot) = seed.recv().await.expect("bulk route").into_parts();
        assert_eq!(value, 1);
        assert!(matches!(
            routes.try_send(setup_jobs::SEED_POOL, 2),
            Err(RouteError::Full(2))
        ));
        drop(seed_slot);
        assert!(routes.try_send(setup_jobs::SEED_POOL, 2).is_ok());
    }

    #[test]
    fn unconfigured_reindex_is_not_routed_or_silently_executed() {
        let (routes, _) = bounded::<u8>(false);
        assert!(matches!(
            routes.try_send(setup_jobs::REINDEX_POOL, 1),
            Err(RouteError::Unknown(1))
        ));
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn unavailable_classifier_preserves_queued_work_without_execution_lanes() {
        let (routes, receivers) = bounded_for_capabilities::<()>(true, false, false);
        assert!(receivers
            .iter()
            .all(|(lane, _)| !matches!(lane, Lane::Train | Lane::Activate)));
        assert!(matches!(
            routes.try_send(Lane::Train.pool(), ()),
            Err(RouteError::Unknown(()))
        ));
        assert!(matches!(
            routes.try_send(Lane::Activate.pool(), ()),
            Err(RouteError::Unknown(()))
        ));
        assert!(routes.try_send(Lane::Seed.pool(), ()).is_ok());
        assert!(routes.try_send(Lane::Tools.pool(), ()).is_ok());
    }

    #[tokio::test]
    async fn embedded_routes_seed_and_multiple_analyses_to_independent_workers() {
        let (distributed, _) = bounded_for_capabilities::<()>(true, false, false);
        assert!(matches!(
            distributed.try_send(Lane::Analysis.pool(), ()),
            Err(RouteError::Unknown(()))
        ));

        let (embedded, mut receivers) = bounded_for_capabilities::<()>(true, false, true);
        assert!(embedded.try_send(Lane::Analysis.pool(), ()).is_ok());
        assert!(embedded.try_send(Lane::Analysis.pool(), ()).is_ok());
        assert!(embedded.try_send(Lane::Seed.pool(), ()).is_ok());
        assert!(embedded.try_send(Lane::Tools.pool(), ()).is_ok());

        let (_, analysis) = receivers
            .iter_mut()
            .find(|(lane, _)| *lane == Lane::Analysis)
            .expect("embedded analysis receiver");
        let (_, first) = analysis.recv().await.expect("first delivery").into_parts();
        let (_, second) = analysis.recv().await.expect("second delivery").into_parts();
        drop((first, second));
    }
}
