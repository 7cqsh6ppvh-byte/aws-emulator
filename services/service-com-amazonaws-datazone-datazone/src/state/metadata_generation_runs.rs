// SPDX-License-Identifier: CC0-1.0

//! Metadata generation runs: the record a run keeps while it generates business metadata
//! for one catalog asset, the statuses the clock owes it, and the rules a request to
//! start or cancel one is admitted by.
//!
//! A run is ASYNCHRONOUS. `StartMetadataGenerationRun` records a run the service has
//! accepted and not yet finished, so the call answers a non-terminal status and the run
//! carries the instant its next status is due; [`settle_metadata_generation_runs`] is
//! what moves it on when that instant has passed, and no handler ever sleeps for it.
//! A run that a caller cancels stops there: `CANCELED` is terminal and owes the clock
//! nothing.
//!
//! What a run is started against is a catalog ASSET: `MetadataGenerationTargetType` has
//! exactly one member (smithy_query shape="MetadataGenerationTargetType"), so a run's
//! target always resolves to an asset of the domain, and the member set a request is
//! checked against is the generated `METADATA_GENERATION_TARGET_TYPE_VALUES` rather than
//! a second copy of it here.

use super::{date_time, Domain};

/// The `MetadataGenerationRunStatus` members this emulator uses (model enum
/// `com.amazonaws.datazone#MetadataGenerationRunStatus`: SUBMITTED | IN_PROGRESS |
/// CANCELED | SUCCEEDED | FAILED | PARTIALLY_SUCCEEDED).
///
/// `SUBMITTED` is the status a run is accepted in and `IN_PROGRESS` the one it is
/// generating in — the two the model calls cancelable ("The run must exist and be in a
/// cancelable status (e.g., SUBMITTED, IN_PROGRESS)", smithy_query query="doc"
/// shape="CancelMetadataGenerationRun"). `SUCCEEDED` is where a run the clock finished
/// lands and `CANCELED` where a canceled one does; both are terminal.
///
/// `FAILED` and `PARTIALLY_SUCCEEDED` report generation that went wrong for some or all
/// of a run's types. Nothing in this emulator makes generation fail, so no run it holds
/// is ever in either, and neither is named here.
pub const METADATA_GENERATION_RUN_STATUS_SUBMITTED: &str = "SUBMITTED";
pub const METADATA_GENERATION_RUN_STATUS_IN_PROGRESS: &str = "IN_PROGRESS";
pub const METADATA_GENERATION_RUN_STATUS_SUCCEEDED: &str = "SUCCEEDED";
pub const METADATA_GENERATION_RUN_STATUS_CANCELED: &str = "CANCELED";

/// The span this emulator gives one step of a metadata generation run: how long after the
/// call that starts a run its next status is due (`SUBMITTED` -> `IN_PROGRESS`, then
/// `IN_PROGRESS` -> `SUCCEEDED`).
///
/// AWS does not document how long generation takes, so this is a CHOSEN span. It is
/// deliberately non-zero: a caller that cancels or reads the run immediately after
/// starting it must still observe the run in the status the real service reports, and the
/// refusals that status carries.
pub const METADATA_GENERATION_RUN_SETTLE_MS: i64 = 3_000;

/// The most metadata generation runs this emulator stores in one domain.
///
/// A CHOSEN ceiling, not a published quota: `StartMetadataGenerationRun` is a
/// caller-driven growth site, so the per-domain run map has to be bounded or a start loop
/// grows the emulator's heap without limit. The refusal past it is the
/// `ServiceQuotaExceededException` the operation already models.
pub const MAX_METADATA_GENERATION_RUNS_PER_DOMAIN: usize = 500;

/// The namespace DataZone reserves for the types the SERVICE defines, rather than the
/// ones a caller creates: the `amazon.datazone.` prefix the model's `FormTypeName`
/// pattern reserves (smithy_query shape="FormTypeName").
pub const SERVICE_TYPE_NAMESPACE: &str = "amazon.datazone.";

/// One recorded metadata generation run: what the call that started it asked for, and
/// where that run has got to.
#[derive(Debug, Clone)]
pub struct MetadataGenerationRun {
    /// The run's own `MetadataGenerationRunIdentifier`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`].
    pub id: String,
    pub domain_id: String,
    /// "The ID of the project that owns the asset for which the metadata generation was
    /// ran" (smithy_query shape="MetadataGenerationRunItem" member="owningProjectId").
    pub owning_project_id: String,
    /// The target's `MetadataGenerationTargetType` — always
    /// [`METADATA_GENERATION_TARGET_TYPE_ASSET`], the only member the enum has — and the
    /// asset it names, with the asset revision the request pinned (`None` when it pinned
    /// none).
    pub target_type: String,
    pub target_id: String,
    pub target_revision: Option<String>,
    /// The types this run generates, in the order the request named them. Never empty:
    /// a run names at least one type ([`metadata_generation_run_types`]).
    pub types: Vec<String>,
    /// One of the [`METADATA_GENERATION_RUN_STATUS_SUBMITTED`] … constants.
    pub status: String,
    /// When the next status of a non-terminal run is due. `None` for a run that has
    /// reached a terminal status.
    pub status_due_ms: Option<i64>,
    pub created_by: String,
    pub created_at_ms: i64,
    /// The `@idempotencyToken` the request that started this run carried, so a replay of
    /// that request answers with this run instead of starting a second one.
    pub client_token: Option<String>,
}

impl MetadataGenerationRun {
    /// The asset this run generates metadata for, as the modelled
    /// `MetadataGenerationRunTarget`: read off the stored record, so the call that
    /// started the run and every later read report one target.
    #[must_use]
    pub fn target(&self) -> crate::ops::types::MetadataGenerationRunTarget {
        crate::ops::types::MetadataGenerationRunTarget {
            r#type: self.target_type.clone(),
            identifier: self.target_id.clone(),
            revision: self.target_revision.clone(),
        }
    }

    /// The run's type as the DEPRECATED singular `type` member reports it.
    ///
    /// That member names ONE type ("This field is going to be deprecated, please use the
    /// 'types' field to provide the MetadataGenerationRun types", the deprecation the
    /// model records on it), so a run of several types has no single type to name and the
    /// member is omitted for it; `types` reports them all either way.
    #[must_use]
    pub fn reported_type(&self) -> Option<String> {
        match self.types.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        }
    }

    /// How each type of this run stands, as the modelled `MetadataGenerationRunTypeStat`
    /// list: one entry per type the run generates.
    ///
    /// Derived from the run as it stands rather than stored, so a stat can never go stale
    /// against the run's own status. This emulator generates every type of one run
    /// together, so each type is where the run is; no type of a stored run has failed, so
    /// none carries an `errorMessage` ("The error message displayed if the action fails to
    /// run", smithy_query shape="MetadataGenerationRunTypeStat" member="errorMessage").
    #[must_use]
    pub fn type_stats(&self) -> Vec<crate::ops::types::MetadataGenerationRunTypeStat> {
        self.types
            .iter()
            .map(|run_type| crate::ops::types::MetadataGenerationRunTypeStat {
                r#type: run_type.clone(),
                status: self.status.clone(),
                error_message: None,
            })
            .collect()
    }

    /// Whether this run is in a status a cancel is admitted in: one of the two the model
    /// names ("The run must exist and be in a cancelable status (e.g., SUBMITTED,
    /// IN_PROGRESS)", smithy_query query="doc" shape="CancelMetadataGenerationRun").
    #[must_use]
    pub fn cancelable(&self) -> bool {
        self.status == METADATA_GENERATION_RUN_STATUS_SUBMITTED
            || self.status == METADATA_GENERATION_RUN_STATUS_IN_PROGRESS
    }

    /// Whether this run is already canceled, i.e. whether a cancel has nothing left to do.
    #[must_use]
    pub fn canceled(&self) -> bool {
        self.status == METADATA_GENERATION_RUN_STATUS_CANCELED
    }

    /// Stop this run: the status a canceled run reports, and nothing further owed to the
    /// clock.
    pub fn cancel(&mut self) {
        self.status = METADATA_GENERATION_RUN_STATUS_CANCELED.to_string();
        self.status_due_ms = None;
    }

    /// When this run was started, as the modelled `CreatedAt` timestamp.
    #[must_use]
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.created_at_ms)
    }

    /// This run as the modelled `MetadataGenerationRunItem` a listing reports it with.
    ///
    /// Every member is read off the stored record, so a listing and
    /// `GetMetadataGenerationRun` cannot describe one run differently.
    #[must_use]
    pub fn item(&self) -> crate::ops::types::MetadataGenerationRunItem {
        crate::ops::types::MetadataGenerationRunItem {
            domain_id: self.domain_id.clone(),
            id: self.id.clone(),
            target: Some(self.target()),
            status: Some(self.status.clone()),
            r#type: self.reported_type(),
            types: Some(self.types.clone()),
            created_at: Some(self.created_at()),
            created_by: Some(self.created_by.clone()),
            owning_project_id: self.owning_project_id.clone(),
        }
    }
}

/// The run `StartMetadataGenerationRun` records: accepted, and with its first status
/// change already due at `due_ms`.
///
/// The one place a run is created, so no later path can shape the record differently.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn accepted_run(
    id: String,
    domain_id: String,
    owning_project_id: String,
    target: &crate::ops::types::MetadataGenerationRunTarget,
    types: Vec<String>,
    created_by: String,
    client_token: Option<String>,
    now: i64,
    due_ms: i64,
) -> MetadataGenerationRun {
    MetadataGenerationRun {
        id,
        domain_id,
        owning_project_id,
        target_type: target.r#type.clone(),
        target_id: target.identifier.clone(),
        target_revision: target.revision.clone(),
        types,
        status: METADATA_GENERATION_RUN_STATUS_SUBMITTED.to_string(),
        status_due_ms: Some(due_ms),
        created_by,
        created_at_ms: now,
        client_token,
    }
}

/// Move every metadata generation run of `domain` to the status the clock already owes it
/// at `now`: an accepted run starts generating, and a generating one succeeds.
///
/// Writes exactly what was already owed at this instant whether or not anybody called,
/// which is what lets a reporting operation reach it. A run several spans behind catches
/// up in one pass, one status at a time, so the run a late reader sees is the run a
/// punctual one would have seen.
pub fn settle_metadata_generation_runs(domain: &mut Domain, now: i64) {
    for run in domain.metadata_generation_runs.values_mut() {
        while let Some(due_at) = run.status_due_ms.filter(|due| *due <= now) {
            match run.status.as_str() {
                METADATA_GENERATION_RUN_STATUS_SUBMITTED => {
                    run.status = METADATA_GENERATION_RUN_STATUS_IN_PROGRESS.to_string();
                    run.status_due_ms = Some(due_at + METADATA_GENERATION_RUN_SETTLE_MS);
                }
                METADATA_GENERATION_RUN_STATUS_IN_PROGRESS => {
                    run.status = METADATA_GENERATION_RUN_STATUS_SUCCEEDED.to_string();
                    run.status_due_ms = None;
                }
                // No terminal status owes the clock anything.
                _ => run.status_due_ms = None,
            }
        }
    }
}

/// Whether DataZone generates metadata for an asset of type `type_identifier`.
///
/// "Asset type must be supported for metadata generation (e.g., Amazon Web Services Glue
/// table)" and "Asset must have a structured schema with valid rows and columns"
/// (smithy_query query="doc" shape="StartMetadataGenerationRun"): what a generation run
/// reads is the schema of a TABULAR entity, so the types it supports are the table and
/// view types the SERVICE defines — those in its reserved [`SERVICE_TYPE_NAMESPACE`],
/// whose entity name is a table or a view, with or without the `AssetType` suffix the
/// service's own type names carry. An asset of a type the caller defined, or of a
/// service-defined type that is not a table or a view, is not one.
#[must_use]
pub fn generates_metadata_for(type_identifier: &str) -> bool {
    let Some(name) = type_identifier.strip_prefix(SERVICE_TYPE_NAMESPACE) else {
        return false;
    };
    let entity = name.strip_suffix("AssetType").unwrap_or(name);
    entity.ends_with("Table") || entity.ends_with("View")
}

/// The types a `StartMetadataGenerationRun` request asks for, or the message a request
/// that names them unusably is refused with.
///
/// `types` is how a request names them ("please use the 'types' field to provide the
/// MetadataGenerationRun types", the deprecation the model records on the singular
/// `type`), and the deprecated `type` names one of them; a run generates at least one
/// type, each type at most once, and a request carrying both members has to agree with
/// itself. Both members target the `MetadataGenerationRunType` enum, whose member set the
/// request walk does not check, so a value outside it is refused here.
pub fn metadata_generation_run_types(
    single: Option<&str>,
    types: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let known = crate::ops::types::METADATA_GENERATION_RUN_TYPE_VALUES;
    if let Some(named) = single {
        if !known.contains(&named) {
            return Err(format!("type must be one of {}", known.join(", ")));
        }
    }
    let Some(named_types) = types else {
        return single
            .map(|named| vec![named.to_string()])
            .ok_or_else(|| "types must name at least one metadata generation run type".to_string());
    };
    let mut resolved: Vec<String> = Vec::with_capacity(named_types.len());
    for named in named_types {
        if !known.contains(&named.as_str()) {
            return Err(format!("types must name only {}", known.join(", ")));
        }
        if resolved.iter().any(|kept| kept == named) {
            return Err(format!(
                "types names {named} more than once; a type is unique within types"
            ));
        }
        resolved.push(named.clone());
    }
    if resolved.is_empty() {
        return Err("types must name at least one metadata generation run type".to_string());
    }
    if let Some(named) = single {
        if !resolved.iter().any(|kept| kept == named) {
            return Err(format!("type {named} is not one of the types named in types"));
        }
    }
    Ok(resolved)
}

/// The `ValidationException` message a run against an asset whose type DataZone does not
/// generate metadata for is refused with.
///
/// RECORDED behaviour, verbatim: the service names the generation that is unsupported and
/// the input member at fault, and nothing the caller sent appears in it — so the answer is
/// the same text for every asset type it refuses. [`generates_metadata_for`] is the rule
/// that decides which those are.
pub const UNSUPPORTED_METADATA_GENERATION_TYPE_MESSAGE: &str =
    "Metadata Descriptions Generation is not supported for input asset type";

/// The `ValidationException` message a run whose target asset is owned by another project
/// is refused with: "Asset must be created and belong to the specified domain and
/// project" (smithy_query query="doc" shape="StartMetadataGenerationRun").
///
/// Fixed text around the two values read from the request and the store — the asset
/// addressed and the project the request named.
#[must_use]
pub fn metadata_generation_target_not_owned_message(asset_id: &str, project_id: &str) -> String {
    format!("Asset {asset_id} is not owned by project {project_id}")
}

/// The `ValidationException` message a run pinning an asset revision the asset has no
/// record of is refused with.
///
/// Fixed text around the revision and the asset the request named.
#[must_use]
pub fn metadata_generation_target_revision_message(revision: &str, asset_id: &str) -> String {
    format!("revision {revision} is not a revision of asset {asset_id}")
}

/// The `ValidationException` message a cancel of a run that is not in a cancelable status
/// is refused with: "Runs in SUCCEEDED status cannot be cancelled" (smithy_query
/// query="doc" shape="CancelMetadataGenerationRun").
///
/// RECORDED behaviour: fixed text around the ONE value read from the store — the status
/// the run is in, which is what makes the cancel unservable. The run's own identifier does
/// not appear in it. The refusal is a 400 `ValidationException` rather than the
/// `ConflictException` the operation also models: that is what the service answers for a
/// run whose status admits no cancel.
#[must_use]
pub fn metadata_generation_run_not_cancelable_message(status: &str) -> String {
    format!("The MetadataGenerationRun in {status} status cannot be canceled.")
}
