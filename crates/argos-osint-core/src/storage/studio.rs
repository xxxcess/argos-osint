//! Workstation-owned investigations and finding-review dispositions.

use chrono::Utc;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::studio::Case;
use fleetworks_contracts::studio::CaseChange;
use fleetworks_contracts::studio::CasePage;
use fleetworks_contracts::studio::FindingRef;
use fleetworks_contracts::studio::Review;
use fleetworks_contracts::studio::Source;
use fleetworks_contracts::studio::StudioRequest;
use fleetworks_contracts::studio::MAX_MEMBERS;
use fleetworks_contracts::studio::SCHEMA_VERSION;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use surrealdb::types::RecordId;
use surrealdb::types::SurrealValue;

use super::connect_registry;
use super::connect_registry::RegistryAuthority;
use super::jobs;
use super::repo::Repository;
use super::tx::run_tx;
use super::tx::RetryPolicy;
use super::tx::Tx;
use super::tx::TxError;

/// Additive schema for case records, review dispositions and idempotency receipts.
pub const SCHEMA: &str = include_str!("schema/studio.surql");
pub const CONFLICT: &str = "studio_revision_conflict";
pub const MISSING: &str = "studio_record_missing";
pub const SOURCE_UNAVAILABLE: &str = "studio_source_unavailable";
pub const INVALID: &str = "studio_invalid_mutation";
pub const CONTEXT_CHANGED: &str = "studio_context_changed";

/// The registered owner's storage partition. The gateway supplies both inputs.
#[derive(Clone)]
pub struct Owner {
    partition: String,
    authority: RegistryAuthority,
    registration: RegisteredContext,
}

impl Owner {
    /// Bind a server-resolved authority to a registration for Studio storage.
    pub fn new(
        authority: &RegistryAuthority,
        registration: &RegisteredContext,
    ) -> Result<Self, TxError> {
        let partition = digest(&(
            authority.scope_id(),
            &registration.deployment_id,
            &registration.workstation_id,
        ))?;
        Ok(Self {
            partition,
            authority: authority.clone(),
            registration: registration.clone(),
        })
    }

    async fn confirm_in(&self, tx: &Tx) -> Result<(), TxError> {
        let context = connect_registry::validate_registration_in(
            tx,
            &self.authority,
            &self.registration.registration_id,
            self.registration.registration_revision,
        )
        .await
        .map_err(|error| match error {
            TxError::Abort(_) => abort(CONTEXT_CHANGED),
            _ => error,
        })?;
        if !self.registration.same_request_context(&context) {
            return Err(abort(CONTEXT_CHANGED));
        }
        super::native_pairing::check_installation_in(
            tx,
            self.authority.scope_id(),
            self.authority.credential_id(),
            self.authority.access_epoch(),
            None,
        )
        .await
        .map_err(|error| match error {
            TxError::Abort(_) => abort(CONTEXT_CHANGED),
            _ => error,
        })?;
        Ok(())
    }

    fn key(&self, table: &str, identity: &impl Serialize) -> Result<RecordId, TxError> {
        Ok(RecordId::new(table, digest(&(&self.partition, identity))?))
    }
}

/// Stored member contains a source identity only. Titles and payloads come from current sources.
#[derive(Clone, Deserialize, Serialize)]
pub struct StoredMember {
    pub id: String,
    pub source: Source,
}

/// Stored case metadata and ordered source identities.
#[derive(Clone, Deserialize, Serialize)]
pub struct StoredCase {
    pub metadata: Case,
    pub members: Vec<StoredMember>,
}

impl StoredCase {
    fn decode(payload: &str) -> Result<Self, TxError> {
        let case: Self = serde_json::from_str(payload).map_err(corrupt)?;
        if case.metadata.schema_version != SCHEMA_VERSION || case.members.len() > MAX_MEMBERS {
            return Err(abort("unsupported Studio record"));
        }
        Ok(case)
    }

    fn apply(&mut self, change: &CaseChange, member_id: &str) -> Result<(), TxError> {
        if self.metadata.archived != matches!(change, CaseChange::Restore) {
            return Err(abort(CONFLICT));
        }
        match change {
            CaseChange::Rename { title } => self.metadata.title = title.trim().to_owned(),
            CaseChange::Archive => self.metadata.archived = true,
            CaseChange::Restore => self.metadata.archived = false,
            CaseChange::Add { source } => {
                if self.members.len() == MAX_MEMBERS
                    || self.members.iter().any(|member| member.source == *source)
                {
                    return Err(abort(CONFLICT));
                }
                self.members.push(StoredMember {
                    id: member_id.to_owned(),
                    source: source.clone(),
                });
            }
            CaseChange::Remove { member_id } => {
                let index = self.member_index(member_id)?;
                self.members.remove(index);
            }
            CaseChange::Move {
                member_id,
                position,
            } => {
                let index = self.member_index(member_id)?;
                let position = usize::from(*position);
                if position >= self.members.len() {
                    return Err(abort(INVALID));
                }
                let member = self.members.remove(index);
                self.members.insert(position, member);
            }
            _ => return Err(abort(INVALID)),
        }
        Ok(())
    }

    fn member_index(&self, id: &str) -> Result<usize, TxError> {
        self.members
            .iter()
            .position(|member| member.id == id)
            .ok_or_else(|| abort(MISSING))
    }
}

#[derive(SurrealValue)]
struct RequestReceipt {
    body_hash: String,
    target_id: String,
}

fn abort(code: &str) -> TxError {
    TxError::Abort(code.to_owned())
}

fn corrupt(_: serde_json::Error) -> TxError {
    abort("invalid stored Studio record")
}

fn digest(value: &impl Serialize) -> Result<String, TxError> {
    let bytes = serde_json::to_vec(value).map_err(corrupt)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

async fn require_source_in(tx: &Tx, owner: &str, source: &Source) -> Result<(), TxError> {
    let available = match source {
        Source::Dataset { dataset, revision } => {
            match super::analysis::dataset_in(tx, owner, dataset, Some(revision)).await {
                Ok(dataset) => dataset.is_some(),
                Err(TxError::Abort(code)) if code == super::analysis::SOURCE_CHANGED => false,
                Err(error) => return Err(error),
            }
        }
        Source::Run {
            dataset,
            revision,
            job_id,
        } => active_run_in(tx, owner, job_id)
            .await?
            .is_some_and(|run| run.scope.dataset == *dataset && run.scope.revision == *revision),
        Source::Finding(finding) => active_run_in(tx, owner, &finding.job_id)
            .await?
            .is_some_and(|run| {
                run.scope.dataset == finding.dataset
                    && run.scope.revision == finding.revision
                    && run.finding(&finding.finding_id).is_some()
            }),
        Source::Observation { observation_id } => {
            let id = i64::try_from(*observation_id).map_err(|_| abort(INVALID))?;
            super::watch::observation_in(tx, owner, id).await?.is_some()
        }
        Source::Actor { actor_id } => super::actor_dossier::exact_title_in(tx, actor_id)
            .await?
            .is_some(),
        _ => false,
    };
    available
        .then_some(())
        .ok_or_else(|| abort(SOURCE_UNAVAILABLE))
}

async fn active_run_in(tx: &Tx, owner: &str, job_id: &str) -> Result<Option<AnalysisRun>, TxError> {
    // Retirement and analysis completion share this run guard.
    jobs::bump(tx, "job_guard", job_id).await?;
    super::analysis::read_run_in(tx, owner, job_id).await
}

/// List case metadata using the immutable creation order. Cursor is an opaque case ID.
pub async fn list(
    repo: &Repository,
    owner: &Owner,
    after: Option<&str>,
    limit: u16,
) -> Result<CasePage, TxError> {
    let limit = usize::from(limit.min(fleetworks_contracts::studio::MAX_PAGE_SIZE));
    let mut output = repo
        .db()
        .query(
            "SELECT case_id, payload FROM studio_case WHERE owner=$owner AND case_id<$after
         ORDER BY case_id DESC LIMIT $limit",
        )
        .bind(("owner", owner.partition.clone()))
        .bind(("after", after.unwrap_or("~").to_owned()))
        .bind(("limit", limit as i64 + 1))
        .await?
        .check()?;
    #[derive(SurrealValue)]
    struct CaseRow {
        case_id: String,
        payload: String,
    }
    let rows: Vec<CaseRow> = jobs::take(&mut output, 0)?;
    let has_more = rows.len() > limit;
    let cases = rows
        .into_iter()
        .take(limit)
        .map(|row| {
            let record = StoredCase::decode(&row.payload)?;
            if record.metadata.id != row.case_id {
                return Err(abort("invalid stored Studio identity"));
            }
            Ok(record.metadata)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let next = has_more
        .then(|| cases.last().map(|case| case.id.clone()))
        .flatten();
    Ok(CasePage::new(cases, next))
}

/// Read a case by exact owner and case identity.
pub async fn get(repo: &Repository, owner: &Owner, id: &str) -> Result<StoredCase, TxError> {
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        case_in(&tx, owner, id).await
    })
    .await?
    .value)
}

async fn case_in(tx: &Tx, owner: &Owner, id: &str) -> Result<StoredCase, TxError> {
    let mut output = jobs::run(
        tx,
        tx.query("SELECT VALUE payload FROM ONLY $record WHERE owner=$owner")
            .bind(("record", owner.key("studio_case", &id)?))
            .bind(("owner", owner.partition.clone())),
    )
    .await?;
    let payload: Option<String> = jobs::take(&mut output, 0)?;
    StoredCase::decode(&payload.ok_or_else(|| abort(MISSING))?)
}

/// Read disposition after the gateway has resolved access to the exact finding.
pub async fn review(
    repo: &Repository,
    owner: &Owner,
    finding: &FindingRef,
) -> Result<Review, TxError> {
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        review_in(&tx, owner, finding).await
    })
    .await?
    .value)
}

/// Stored dispositions and a cursor over their immutable creation order.
pub struct StoredReviewPage {
    pub reviews: Vec<Review>,
    pub next_cursor: Option<String>,
}

/// Read at most one bounded page of the registered owner's reviewed inventory.
/// The API independently authorizes every referenced finding before returning it.
pub async fn list_reviews(
    repo: &Repository,
    owner: &Owner,
    after: Option<&str>,
    limit: u16,
) -> Result<StoredReviewPage, TxError> {
    list_dispositions(repo, owner, after, limit, false).await
}

/// Page recorded dispositions, optionally including explicitly reopened findings.
pub async fn list_dispositions(
    repo: &Repository,
    owner: &Owner,
    after: Option<&str>,
    limit: u16,
    include_reopened: bool,
) -> Result<StoredReviewPage, TxError> {
    #[derive(SurrealValue)]
    struct ReviewRow {
        entry_key: String,
        payload: String,
    }

    let limit = usize::from(limit.min(fleetworks_contracts::studio::MAX_PAGE_SIZE));
    let mut output = repo
        .db()
        .query(
            "SELECT entry_key, payload FROM studio_review
             WHERE owner=$owner AND ($include_reopened OR reviewed=true) AND entry_key<$after
             ORDER BY entry_key DESC LIMIT $limit",
        )
        .bind(("owner", owner.partition.clone()))
        .bind(("include_reopened", include_reopened))
        .bind(("after", after.unwrap_or("~").to_owned()))
        .bind(("limit", limit as i64 + 1))
        .await?
        .check()?;
    let rows: Vec<ReviewRow> = jobs::take(&mut output, 0)?;
    let next_cursor = if rows.len() > limit {
        limit
            .checked_sub(1)
            .and_then(|last| rows.get(last))
            .map(|row| row.entry_key.clone())
    } else {
        None
    };
    let reviews: Vec<Review> = rows
        .into_iter()
        .take(limit)
        .map(|row| serde_json::from_str(&row.payload).map_err(corrupt))
        .collect::<Result<_, _>>()?;
    if !include_reopened && reviews.iter().any(|review| !review.reviewed) {
        return Err(abort("inconsistent stored Studio review"));
    }
    Ok(StoredReviewPage {
        reviews,
        next_cursor,
    })
}

async fn review_in(tx: &Tx, owner: &Owner, finding: &FindingRef) -> Result<Review, TxError> {
    let mut output = jobs::run(
        tx,
        tx.query("SELECT VALUE payload FROM ONLY $record WHERE owner=$owner")
            .bind(("record", owner.key("studio_review", finding)?))
            .bind(("owner", owner.partition.clone())),
    )
    .await?;
    let payload: Option<String> = jobs::take(&mut output, 0)?;
    match payload {
        Some(payload) => serde_json::from_str(&payload).map_err(corrupt),
        None => Ok(Review::new(finding.clone())),
    }
}

async fn prior_target(tx: &Tx, receipt: &RecordId, hash: &str) -> Result<Option<String>, TxError> {
    let mut output = jobs::run(
        tx,
        tx.query("SELECT body_hash, target_id FROM ONLY $receipt")
            .bind(("receipt", receipt.clone())),
    )
    .await?;
    let prior: Option<RequestReceipt> = jobs::take(&mut output, 0)?;
    match prior {
        Some(prior) if prior.body_hash == hash => Ok(Some(prior.target_id)),
        Some(_) => Err(abort(CONFLICT)),
        None => Ok(None),
    }
}

async fn record_request(
    tx: &Tx,
    receipt: RecordId,
    hash: String,
    target_id: String,
) -> Result<(), TxError> {
    jobs::run(
        tx,
        tx.query("CREATE $receipt SET body_hash=$hash, target_id=$target RETURN NONE")
            .bind(("receipt", receipt))
            .bind(("hash", hash))
            .bind(("target", target_id)),
    )
    .await?;
    Ok(())
}

/// Apply a case change and store its admission receipt in the same transaction.
/// `source_available` is derived by the registered gateway from current capability and sources.
pub async fn write_case(
    repo: &Repository,
    owner: &Owner,
    request: &StudioRequest,
    source_available: bool,
) -> Result<StoredCase, TxError> {
    if !request.is_valid() {
        return Err(abort(INVALID));
    }
    let request_id = match request {
        StudioRequest::Create { request_id, .. } | StudioRequest::Update { request_id, .. } => {
            request_id
        }
        _ => return Err(abort(INVALID)),
    };
    let now = Utc::now();
    let receipt = owner.key("studio_request", request_id)?;
    let hash = digest(request)?;
    // Stable over transaction retries. The target itself is assigned by the server.
    let entropy = tokio::task::spawn_blocking(super::home::random_secret)
        .await
        .map_err(|_| abort("Studio ID unavailable"))?
        .map_err(|_| abort("Studio ID unavailable"))?;
    let id = format!("{:016}-{}", now.timestamp_millis(), entropy);
    let now = now.to_rfc3339();
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let (receipt, hash, id, now) = (&receipt, &hash, &id, &now);
        async move {
            owner.confirm_in(&tx).await?;
            if let Some(prior) = prior_target(&tx, receipt, hash).await? {
                return case_in(&tx, owner, &prior).await;
            }
            if !source_available {
                return Err(abort(SOURCE_UNAVAILABLE));
            }
            let case = match request {
                StudioRequest::Create { title, source, .. } => {
                    require_source_in(&tx, &owner.registration.workstation_id, source).await?;
                    StoredCase {
                        metadata: Case::new(id.clone(), title.trim().to_owned(), now.clone()),
                        members: vec![StoredMember {
                            id: id.clone(),
                            source: source.clone(),
                        }],
                    }
                }
                StudioRequest::Update {
                    case_id,
                    expected_revision,
                    change,
                    ..
                } => {
                    let mut case = case_in(&tx, owner, case_id).await?;
                    if case.metadata.revision != *expected_revision {
                        return Err(abort(CONFLICT));
                    }
                    if let CaseChange::Add { source } = change {
                        require_source_in(&tx, &owner.registration.workstation_id, source).await?;
                    }
                    case.apply(change, id)?;
                    case.metadata.revision += 1;
                    case.metadata.updated_at.clone_from(now);
                    case
                }
                _ => return Err(abort(INVALID)),
            };
            let record = owner.key("studio_case", &case.metadata.id)?;
            let payload = serde_json::to_string(&case).map_err(corrupt)?;
            jobs::run(&tx, tx.query(
                "UPSERT $record SET owner=$owner, case_id=$case_id, payload=$payload RETURN NONE",
            ).bind(("record", record)).bind(("owner", owner.partition.clone()))
                .bind(("case_id", case.metadata.id.clone())).bind(("payload", payload))).await?;
            record_request(&tx, receipt.clone(), hash.clone(), case.metadata.id.clone()).await?;
            Ok(case)
        }
    })
    .await?
    .value)
}

/// Persist one finding disposition with expected-revision and request identity checks.
pub async fn write_review(
    repo: &Repository,
    owner: &Owner,
    request: &StudioRequest,
) -> Result<Review, TxError> {
    let StudioRequest::SetReview {
        request_id,
        finding,
        expected_revision,
        reviewed,
    } = request
    else {
        return Err(abort(INVALID));
    };
    if !request.is_valid() {
        return Err(abort(INVALID));
    }
    let receipt = owner.key("studio_request", request_id)?;
    let hash = digest(request)?;
    let now = Utc::now();
    let entry_key = format!(
        "{:016}-{}",
        now.timestamp_millis(),
        digest(&(&owner.partition, finding))?,
    );
    let now = now.to_rfc3339();
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let (receipt, hash, entry_key, now) = (&receipt, &hash, &entry_key, &now);
        async move {
            owner.confirm_in(&tx).await?;
            if prior_target(&tx, receipt, hash).await?.is_some() {
                return review_in(&tx, owner, finding).await;
            }
            let mut review = review_in(&tx, owner, finding).await?;
            if review.revision != *expected_revision {
                return Err(abort(CONFLICT));
            }
            let source = Source::Finding(finding.clone());
            require_source_in(&tx, &owner.registration.workstation_id, &source).await?;
            review.reviewed = *reviewed;
            review.revision += 1;
            review.updated_at = Some(now.clone());
            review.reviewer = Some(owner.registration.workstation_id.clone());
            jobs::run(
                &tx,
                tx.query(
                    "UPSERT $record SET owner=$owner, entry_key=(entry_key ?? $entry),
                     reviewed=$reviewed, payload=$payload RETURN NONE",
                )
                .bind(("record", owner.key("studio_review", finding)?))
                .bind(("owner", owner.partition.clone()))
                .bind(("entry", entry_key.clone()))
                .bind(("reviewed", *reviewed))
                .bind(("payload", serde_json::to_string(&review).map_err(corrupt)?)),
            )
            .await?;
            record_request(&tx, receipt.clone(), hash.clone(), finding.job_id.clone()).await?;
            Ok(review)
        }
    })
    .await?
    .value)
}
