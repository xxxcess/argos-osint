//! Embedded execution-host resource reservations. The companion's exclusive
//! state lock owns the ledger. A durable Jobs lease still owns side effects.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fleetworks_contracts::resource_admission::{
    CapacitySnapshot, JobResources, ResourceVector, ResourceWait,
};

const MAX_BACKFILLS: u8 = 8;
const MAX_WAIT: Duration = Duration::from_secs(30);
const WAIT_HEARTBEAT: Duration = Duration::from_secs(60);
const MAX_WAITERS: usize = 1024;

/// Identity derived from an eligible durable task, or from a private host operation.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct WorkId {
    pub root: String,
    pub job: String,
    pub task: String,
    pub depth: u32,
}

impl WorkId {
    /// Register a host-owned operation without a durable Jobs hierarchy.
    pub fn private(id: String) -> Self {
        Self {
            root: id.clone(),
            job: id.clone(),
            task: id,
            depth: 0,
        }
    }
}

/// Phase demand version 1. The inclusive memory peak covers retained buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Demand {
    pub minimum: ResourceVector,
    pub preferred: ResourceVector,
    seed_drain: Option<ResourceVector>,
}

impl Demand {
    pub const fn new(minimum: ResourceVector, preferred: ResourceVector) -> Self {
        Self {
            minimum,
            preferred,
            seed_drain: None,
        }
    }

    pub const fn fixed(vector: ResourceVector) -> Self {
        Self::new(vector, vector)
    }

    /// Reserve one bounded downstream drain within the seed family's minimum.
    pub fn with_seed_drain(mut self, drain: ResourceVector) -> Self {
        self.minimum = add(self.minimum, drain);
        self.preferred = add(self.preferred, drain);
        self.seed_drain = Some(drain);
        self
    }
}

/// Distinguish a fresh failed probe from a caller using the configured reference.
#[derive(Clone, Copy, Debug)]
pub enum DiskSpace {
    Reference,
    Measured(Option<u64>),
}

#[derive(Debug)]
struct Active {
    identity: WorkId,
    demand: Demand,
    granted: ResourceVector,
    generation: u64,
    drain_job: Option<String>,
    parent_released: bool,
}

struct Waiting {
    identity: WorkId,
    demand: Demand,
    since: Instant,
    family_turn: Instant,
    last_seen: Instant,
    backfills: u8,
    reason: ResourceWait,
}

struct State {
    snapshot: CapacitySnapshot,
    active: BTreeMap<String, Active>,
    waiting: BTreeMap<String, Waiting>,
}

/// Short, process-local critical section for all three reservation dimensions.
/// No I/O or asynchronous work runs with the lock held.
pub struct Allocator(Mutex<State>);

impl Allocator {
    pub fn new(snapshot: CapacitySnapshot) -> Self {
        Self(Mutex::new(State {
            snapshot,
            active: BTreeMap::new(),
            waiting: BTreeMap::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("resource admission ledger poisoned")
    }

    /// Adopt a newly observed generation. Active reservations remain accounted
    /// even if their sum now exceeds the desired capacity.
    pub fn apply(&self, snapshot: CapacitySnapshot) -> bool {
        let mut state = self.lock();
        if snapshot.host_id != state.snapshot.host_id
            || snapshot.generation <= state.snapshot.generation
        {
            return state.snapshot == snapshot;
        }
        state.snapshot = snapshot;
        true
    }

    pub fn snapshot(&self) -> CapacitySnapshot {
        self.lock().snapshot.clone()
    }

    pub fn committed(&self) -> ResourceVector {
        self.lock().committed()
    }

    pub fn accounting(&self) -> (CapacitySnapshot, ResourceVector) {
        let state = self.lock();
        (state.snapshot.clone(), state.committed())
    }

    pub fn status(&self, job_id: &str) -> Option<JobResources> {
        let state = self.lock();
        let draining = !state.committed().fits_within(state.snapshot.capacity);
        if let Some(active) = state
            .active
            .values()
            .find(|work| !work.parent_released && work.identity.job == job_id)
        {
            return Some(JobResources {
                requested: subtract(
                    active.demand.minimum,
                    active.demand.seed_drain.unwrap_or_default(),
                ),
                granted: Some(subtract(
                    active.granted,
                    active.demand.seed_drain.unwrap_or_default(),
                )),
                waiting: None,
                generation: active.generation,
                draining,
            });
        }
        if let Some(active) = state
            .active
            .values()
            .find(|work| work.drain_job.as_deref() == Some(job_id))
        {
            let grant = active.demand.seed_drain.expect("active actor index drain");
            return Some(JobResources {
                requested: grant,
                granted: Some(grant),
                waiting: None,
                generation: active.generation,
                draining: true,
            });
        }
        let wait = state
            .waiting
            .values()
            .find(|work| work.identity.job == job_id)?;
        Some(JobResources {
            requested: wait.demand.minimum,
            granted: None,
            waiting: Some(wait.reason),
            generation: state.snapshot.generation,
            draining: false,
        })
    }

    pub fn forget(&self, task: &str) {
        self.lock().waiting.remove(task);
    }

    /// Reserve the full vector before a delivery claim. An unsuccessful claim
    /// simply drops this short-lived admission token. A grant is never reclaimed
    /// by a wall-clock expiry while an executing worker still owns it.
    pub fn reserve(
        self: &Arc<Self>,
        identity: WorkId,
        demand: Demand,
        now: Instant,
    ) -> Result<Grant, ResourceWait> {
        self.reserve_observed(identity, demand, now, DiskSpace::Reference)
    }

    /// Use a fresh volume reading as an extra bound without changing the
    /// generation's reference. Unattributed active growth stays reserved.
    pub fn reserve_observed(
        self: &Arc<Self>,
        identity: WorkId,
        demand: Demand,
        now: Instant,
        available_disk: DiskSpace,
    ) -> Result<Grant, ResourceWait> {
        let mut state = self.lock();
        state
            .waiting
            .retain(|_, work| now.saturating_duration_since(work.last_seen) < WAIT_HEARTBEAT);
        if state.active.contains_key(&identity.task) {
            return Err(ResourceWait::FairTurn);
        }
        let task = identity.task.clone();
        if state.waiting.len() == MAX_WAITERS && !state.waiting.contains_key(&task) {
            return Err(ResourceWait::FairTurn);
        }
        let family_turn = state
            .waiting
            .values()
            .filter(|work| work.identity.root == identity.root)
            .map(|work| work.family_turn)
            .min()
            .unwrap_or(now);
        let previous = state
            .waiting
            .entry(task.clone())
            .or_insert_with(|| Waiting {
                identity: identity.clone(),
                demand,
                since: now,
                family_turn,
                last_seen: now,
                backfills: 0,
                reason: ResourceWait::FairTurn,
            });
        previous.last_seen = now;
        previous.demand = demand;
        match state.select(&identity, demand, now, available_disk) {
            Ok(granted) => {
                let generation = state.snapshot.generation;
                state.waiting.remove(&task);
                for remaining in state.waiting.values_mut() {
                    if remaining.identity.root == identity.root {
                        remaining.family_turn = now;
                        remaining.backfills = 0;
                    }
                }
                state.active.insert(
                    task.clone(),
                    Active {
                        identity,
                        demand,
                        granted,
                        generation,
                        drain_job: None,
                        parent_released: false,
                    },
                );
                Ok(Grant {
                    allocator: Arc::clone(self),
                    task,
                })
            }
            Err(reason) => {
                if let Some(wait) = state.waiting.get_mut(&task) {
                    wait.reason = reason;
                }
                Err(reason)
            }
        }
    }

    /// Transfer the already-reserved drain slice to a child with a committed
    /// source event. This does not acquire new capacity or another family turn.
    pub fn borrow_seed_drain(
        self: &Arc<Self>,
        root: &str,
        seed_job: &str,
        index_job: &str,
    ) -> Option<SeedDrain> {
        let mut state = self.lock();
        let (task, active) = state.active.iter_mut().find(|(_, active)| {
            active.identity.root == root
                && active.identity.job == seed_job
                && !active.parent_released
                && active.demand.seed_drain.is_some()
                && active.drain_job.is_none()
        })?;
        active.drain_job = Some(index_job.to_owned());
        Some(SeedDrain {
            allocator: Arc::clone(self),
            seed_task: task.clone(),
        })
    }
}

impl State {
    fn committed(&self) -> ResourceVector {
        self.active
            .values()
            .fold(ResourceVector::default(), |total, work| {
                add(total, work.granted)
            })
    }

    fn select(
        &mut self,
        identity: &WorkId,
        demand: Demand,
        now: Instant,
        available_disk: DiskSpace,
    ) -> Result<ResourceVector, ResourceWait> {
        if (!self.snapshot.memory_measured && demand.minimum.memory_bytes != 0)
            || (!self.snapshot.disk_measured && demand.minimum.disk_bytes != 0)
        {
            return Err(ResourceWait::TelemetryUnavailable);
        }
        let capacity = self.snapshot.capacity;
        if !demand.minimum.fits_within(capacity) {
            return Err(ResourceWait::NeedsSmallerPlan);
        }
        let committed = self.committed();
        let mut remaining = subtract(capacity, committed);
        if demand.minimum.disk_bytes != 0 {
            if let DiskSpace::Measured(available) = available_disk {
                let available = available.ok_or(ResourceWait::TelemetryUnavailable)?;
                let observed_growth = available.saturating_sub(self.snapshot.disk_reserve_bytes);
                remaining.disk_bytes = remaining
                    .disk_bytes
                    .min(observed_growth.saturating_sub(committed.disk_bytes));
            }
        }
        if let Some(wait) = limiting(demand.minimum, remaining) {
            return Err(wait);
        }
        if let Some(wait) = limiting(committed, capacity) {
            return Err(wait);
        }
        if self
            .active
            .values()
            .any(|work| work.identity.root == identity.root && work.identity.depth < identity.depth)
        {
            return Err(ResourceWait::ParentInput);
        }
        let candidate = &self.waiting[&identity.task];
        let older: Vec<_> = self
            .waiting
            .values()
            .filter(|work| {
                work.identity.task != identity.task
                    && work.demand.minimum.fits_within(capacity)
                    && (if work.identity.root == identity.root {
                        (work.identity.depth, work.since, &work.identity.task)
                            < (identity.depth, candidate.since, &identity.task)
                    } else {
                        (work.family_turn, &work.identity.root)
                            < (candidate.family_turn, &identity.root)
                    })
            })
            .map(|work| work.identity.task.clone())
            .collect();
        for task in &older {
            let work = &self.waiting[task];
            let remains_after_grant = subtract(remaining, demand.minimum);
            let was_ready = work.demand.minimum.fits_within(remaining);
            let can_share_turn = work.demand.minimum.fits_within(remains_after_grant);
            let aged = work.backfills >= MAX_BACKFILLS
                || now.saturating_duration_since(work.since) >= MAX_WAIT;
            if work.identity.root == identity.root
                || (!can_share_turn
                    && (was_ready || aged && conflicts(work.demand.minimum, demand.minimum)))
            {
                return Err(ResourceWait::FairTurn);
            }
        }
        for task in older {
            let work = self.waiting.get_mut(&task).expect("selected pending work");
            if !work
                .demand
                .minimum
                .fits_within(subtract(remaining, demand.minimum))
                && conflicts(work.demand.minimum, demand.minimum)
            {
                work.backfills = work.backfills.saturating_add(1);
            }
        }
        // Preferred capacity is elastic. Preserve every minimum grant when
        // another root is queued, so acceleration cannot keep it waiting.
        let no_other_root = self
            .waiting
            .values()
            .all(|work| work.identity.root == identity.root);
        Ok(
            if no_other_root
                && demand.minimum.fits_within(demand.preferred)
                && demand.preferred.fits_within(remaining)
            {
                demand.preferred
            } else {
                demand.minimum
            },
        )
    }
}

/// Private execution reservation, retained until the future and its blocking
/// tasks have stopped. Consumers can read the vector to bound their work.
pub struct Grant {
    allocator: Arc<Allocator>,
    task: String,
}

impl Grant {
    pub fn limits(&self) -> ResourceVector {
        let state = self.allocator.lock();
        let active = &state.active[&self.task];
        subtract(active.granted, active.demand.seed_drain.unwrap_or_default())
    }

    pub fn disk_reserve_bytes(&self) -> u64 {
        self.allocator.lock().snapshot.disk_reserve_bytes
    }

    /// Return idle CPU acceleration when another family is waiting or the
    /// configured capacity has shrunk. Retained memory and disk stay charged.
    pub fn checkpoint_cpu(&self) -> u64 {
        let mut state = self.allocator.lock();
        let owner = &state.active[&self.task].identity.root;
        let give_back = state.waiting.values().any(|work| {
            work.identity.root != *owner && work.demand.minimum.fits_within(state.snapshot.capacity)
        }) || state.committed().cpu_millicores
            > state.snapshot.capacity.cpu_millicores;
        let active = state
            .active
            .get_mut(&self.task)
            .expect("live resource grant");
        if give_back {
            active.granted.cpu_millicores = active.demand.minimum.cpu_millicores;
        }
        active
            .granted
            .cpu_millicores
            .saturating_sub(active.demand.seed_drain.unwrap_or_default().cpu_millicores)
    }
}

/// Cooperative fractional CPU pacing for a single blocking worker. The work
/// between checkpoints still runs at full speed. Keep slices bounded.
pub struct CpuSlice {
    started: Instant,
    cpu_started: Option<Duration>,
    millicores: u64,
}

impl CpuSlice {
    pub fn start(millicores: u64) -> Self {
        Self {
            started: Instant::now(),
            cpu_started: (millicores < 1_000).then(thread_cpu).flatten(),
            millicores,
        }
    }

    fn delay(&self) -> Duration {
        if !(1..1_000).contains(&self.millicores) {
            return Duration::ZERO;
        }
        let elapsed = self.started.elapsed();
        let cpu = self
            .cpu_started
            .and_then(|start| thread_cpu().map(|now| now.saturating_sub(start)))
            .unwrap_or(elapsed);
        let target_nanos = cpu
            .as_nanos()
            .saturating_mul(1_000)
            .div_ceil(u128::from(self.millicores));
        Duration::from_nanos(u64::try_from(target_nanos).unwrap_or(u64::MAX))
            .saturating_sub(elapsed)
    }

    /// Run only on the blocking worker between its bounded units of work.
    pub fn checkpoint(&mut self, cancel: &AtomicBool, next_millicores: u64) {
        let delay = self.delay();
        let start = Instant::now();
        while !cancel.load(Ordering::Acquire) && start.elapsed() < delay {
            std::thread::park_timeout(
                delay
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(20)),
            );
        }
        *self = Self::start(next_millicores);
    }

    /// End an async task's synchronous slice before its next await.
    pub async fn pace(self, cancel: &AtomicBool) {
        let delay = self.delay();
        let start = Instant::now();
        while !cancel.load(Ordering::Acquire) && start.elapsed() < delay {
            tokio::time::sleep(
                delay
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(20)),
            )
            .await;
        }
    }
}

fn thread_cpu() -> Option<Duration> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut reading = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: reading is a valid timespec and the OS writes only that value.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut reading) } == 0 {
            return Some(Duration::new(
                u64::try_from(reading.tv_sec).ok()?,
                u32::try_from(reading.tv_nsec).ok()?,
            ));
        }
    }
    None
}

impl Drop for Grant {
    fn drop(&mut self) {
        let mut state = self.allocator.lock();
        let active = state
            .active
            .get_mut(&self.task)
            .expect("active job resource grant");
        if active.drain_job.is_some() {
            active.parent_released = true;
            active.granted = active.demand.seed_drain.expect("active actor index drain");
        } else {
            state.active.remove(&self.task);
        }
    }
}

/// In-flight committed-input work within a seed family's existing grant.
pub struct SeedDrain {
    allocator: Arc<Allocator>,
    seed_task: String,
}

impl Drop for SeedDrain {
    fn drop(&mut self) {
        let mut state = self.allocator.lock();
        let active = state
            .active
            .get_mut(&self.seed_task)
            .expect("actor index drain is charged");
        if active.parent_released {
            state.active.remove(&self.seed_task);
        } else {
            active.drain_job = None;
        }
    }
}

fn add(a: ResourceVector, b: ResourceVector) -> ResourceVector {
    ResourceVector {
        cpu_millicores: a.cpu_millicores.saturating_add(b.cpu_millicores),
        memory_bytes: a.memory_bytes.saturating_add(b.memory_bytes),
        disk_bytes: a.disk_bytes.saturating_add(b.disk_bytes),
    }
}

fn subtract(a: ResourceVector, b: ResourceVector) -> ResourceVector {
    ResourceVector {
        cpu_millicores: a.cpu_millicores.saturating_sub(b.cpu_millicores),
        memory_bytes: a.memory_bytes.saturating_sub(b.memory_bytes),
        disk_bytes: a.disk_bytes.saturating_sub(b.disk_bytes),
    }
}

fn limiting(demand: ResourceVector, space: ResourceVector) -> Option<ResourceWait> {
    if demand.cpu_millicores > space.cpu_millicores {
        Some(ResourceWait::Cpu)
    } else if demand.memory_bytes > space.memory_bytes {
        Some(ResourceWait::Memory)
    } else if demand.disk_bytes > space.disk_bytes {
        Some(ResourceWait::Disk)
    } else {
        None
    }
}

fn conflicts(a: ResourceVector, b: ResourceVector) -> bool {
    (a.cpu_millicores != 0 && b.cpu_millicores != 0)
        || (a.memory_bytes != 0 && b.memory_bytes != 0)
        || (a.disk_bytes != 0 && b.disk_bytes != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector(cpu: u64, memory: u64, disk: u64) -> ResourceVector {
        ResourceVector {
            cpu_millicores: cpu,
            memory_bytes: memory,
            disk_bytes: disk,
        }
    }

    fn allocator(capacity: ResourceVector) -> Arc<Allocator> {
        Arc::new(Allocator::new(CapacitySnapshot {
            generation: 1,
            capacity,
            memory_measured: true,
            disk_measured: true,
            ..Default::default()
        }))
    }

    #[test]
    fn unrelated_roots_fit_until_the_first_exhausted_dimension() {
        let ledger = allocator(vector(1000, 100, 40));
        let now = Instant::now();
        let seed = ledger
            .reserve(
                WorkId::private("seed".into()),
                Demand::fixed(vector(400, 40, 20)),
                now,
            )
            .unwrap();
        let analysis = ledger
            .reserve(
                WorkId::private("analysis".into()),
                Demand::fixed(vector(300, 30, 4)),
                now,
            )
            .unwrap();
        let second = ledger
            .reserve(
                WorkId::private("analysis-2".into()),
                Demand::fixed(vector(300, 30, 4)),
                now,
            )
            .unwrap();
        assert_eq!(ledger.committed(), vector(1000, 100, 28));
        assert!(matches!(
            ledger.reserve(
                WorkId::private("other".into()),
                Demand::fixed(vector(1, 0, 0)),
                now
            ),
            Err(ResourceWait::Cpu)
        ));
        drop((seed, analysis, second));
        assert_eq!(ledger.committed(), ResourceVector::default());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn simultaneous_deliveries_cannot_both_take_the_last_vector() {
        let ledger = allocator(vector(300, 20, 10));
        let ready = Arc::new(tokio::sync::Barrier::new(2));
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let contender = |task: &'static str| {
            let (ledger, ready, release) = (ledger.clone(), ready.clone(), release.clone());
            tokio::spawn(async move {
                ready.wait().await;
                let grant = ledger.reserve(
                    WorkId::private(task.into()),
                    Demand::fixed(vector(300, 20, 10)),
                    Instant::now(),
                );
                release.wait().await;
                grant.is_ok()
            })
        };
        let (left, right) = tokio::join!(contender("left"), contender("right"));
        assert_ne!(
            left.unwrap(),
            right.unwrap(),
            "one atomic multidimensional grant"
        );
        assert_eq!(ledger.committed(), ResourceVector::default());
    }

    #[test]
    fn fresh_free_space_caps_admission_after_persistent_growth() {
        let ledger = allocator(vector(600, 100, 60));
        let now = Instant::now();
        let snapshot = CapacitySnapshot {
            generation: 2,
            disk_reserve_bytes: 40,
            ..ledger.snapshot()
        };
        assert!(ledger.apply(snapshot));
        let demand = Demand::fixed(vector(300, 20, 20));
        let granted = ledger
            .reserve_observed(
                WorkId::private("first".into()),
                demand,
                now,
                DiskSpace::Measured(Some(70)),
            )
            .unwrap();
        assert!(matches!(
            ledger.reserve_observed(
                WorkId::private("waiting".into()),
                demand,
                now,
                DiskSpace::Measured(Some(70))
            ),
            Err(ResourceWait::Disk)
        ));
        drop(granted);
        assert!(matches!(
            ledger.reserve_observed(
                WorkId::private("waiting".into()),
                demand,
                now,
                DiskSpace::Measured(Some(55))
            ),
            Err(ResourceWait::Disk)
        ));
        assert_eq!(
            ledger.snapshot().capacity.disk_bytes,
            60,
            "the preference reference stays stable"
        );
    }

    #[test]
    fn waiting_does_not_hold_a_resource_and_shrink_retains_live_grants() {
        let ledger = allocator(vector(1000, 100, 20));
        let now = Instant::now();
        let seed = ledger
            .reserve(
                WorkId::private("seed".into()),
                Demand::fixed(vector(700, 60, 15)),
                now,
            )
            .unwrap();
        assert!(matches!(
            ledger.reserve(
                WorkId::private("next".into()),
                Demand::fixed(vector(200, 20, 6)),
                now
            ),
            Err(ResourceWait::Disk)
        ));
        assert!(ledger.apply(CapacitySnapshot {
            generation: 2,
            capacity: vector(400, 60, 20),
            ..ledger.snapshot()
        }));
        assert!(ledger.status("seed").unwrap().draining);
        assert_eq!(ledger.committed(), seed.limits());
        drop(seed);
        assert!(ledger
            .reserve(
                WorkId::private("next".into()),
                Demand::fixed(vector(200, 20, 6)),
                now
            )
            .is_ok());
    }

    #[test]
    fn causal_index_drain_uses_existing_seed_share_even_during_a_shrink() {
        let ledger = allocator(vector(600, 100, 70));
        let now = Instant::now();
        let seed_work = WorkId::private("seed".into());
        let drain_demand = vector(100, 10, 10);
        let seed = ledger
            .reserve(
                seed_work.clone(),
                Demand::fixed(vector(200, 40, 20)).with_seed_drain(drain_demand),
                now,
            )
            .unwrap();
        let independent = ledger
            .reserve(
                WorkId::private("analysis".into()),
                Demand::fixed(vector(300, 50, 30)),
                now,
            )
            .unwrap();
        assert_eq!(ledger.committed(), vector(600, 100, 60));
        assert_eq!(seed.limits(), vector(200, 40, 20));
        assert!(ledger
            .borrow_seed_drain("unrelated", "seed", "index-child")
            .is_none());
        assert!(ledger.apply(CapacitySnapshot {
            generation: 2,
            capacity: vector(300, 50, 30),
            ..ledger.snapshot()
        }));
        let drain = ledger
            .borrow_seed_drain(&seed_work.root, &seed_work.job, "index-child")
            .expect("reserved drain keeps the producer family moving");
        assert_eq!(
            ledger.status("index-child").unwrap().granted,
            Some(drain_demand)
        );
        assert!(ledger
            .borrow_seed_drain(&seed_work.root, &seed_work.job, "second-child")
            .is_none());
        assert_eq!(
            ledger.committed(),
            vector(600, 100, 60),
            "child added no extra capacity"
        );
        drop((seed, independent));
        assert_eq!(
            ledger.committed(),
            drain_demand,
            "an in-flight child remains charged after the parent exits"
        );
        drop(drain);
        assert_eq!(ledger.committed(), ResourceVector::default());
    }

    #[test]
    fn an_aged_root_controls_backfill_without_overcommit() {
        let ledger = allocator(vector(1000, 100, 30));
        let now = Instant::now();
        let active = ledger
            .reserve(
                WorkId::private("active".into()),
                Demand::fixed(vector(500, 50, 1)),
                now,
            )
            .unwrap();
        let old = WorkId::private("large".into());
        let demand = Demand::fixed(vector(800, 60, 1));
        assert!(matches!(
            ledger.reserve(old.clone(), demand, now),
            Err(ResourceWait::Cpu)
        ));
        for index in 0..MAX_BACKFILLS {
            let job = WorkId::private(format!("small-{index}"));
            assert!(ledger
                .reserve(
                    job,
                    Demand::fixed(vector(250, 20, 1)),
                    now + Duration::from_secs(1)
                )
                .is_ok());
        }
        assert!(matches!(
            ledger.reserve(
                WorkId::private("last".into()),
                Demand::fixed(vector(250, 20, 1)),
                now + Duration::from_secs(2)
            ),
            Err(ResourceWait::FairTurn)
        ));
        drop(active);
        assert!(ledger
            .reserve(old, demand, now + Duration::from_secs(2))
            .is_ok());
    }
}
