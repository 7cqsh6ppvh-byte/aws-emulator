// SPDX-License-Identifier: CC0-1.0

//! Reading this account's data quality results, whichever surface recorded them.
//!
//! `ListDataQualityResults` "lists all data quality execution results for this Glue account",
//! and its filter's `EvaluationRunMode` documents "results that no evaluation run produced"
//! as results of that listing — so the data quality results of one account are ONE namespace,
//! addressed by `ResultId`, holding both what a ruleset evaluation run of this service
//! produced ([`DataQualityResultEntry`]) and what a client published from wherever its
//! evaluation actually ran ([`PublishedDataQualityResultEntry`]).
//!
//! Each family keeps its own record, because the two carry disjoint members, and this module
//! is the ONE place the reads of that namespace — `GetDataQualityResult`,
//! `BatchGetDataQualityResult` and `ListDataQualityResults` — resolve an id across both
//! families and project whichever they found into the shape they answer with. The V2 reads
//! stay narrower on purpose: `GetDataQualityResultV2` serves a result "published from any
//! supported data platform" and reports the `Dimensions` identifying where it ran, which a
//! result this service's own run produced carries none of.

use super::*;

use crate::ops::types::{
    DataQualityResult, DataQualityResultDescription, DataQualityResultFilterCriteria,
};

/// One data quality result of this account, as a read of the namespace found it: either the
/// result a ruleset evaluation run of this service produced, or one a client published.
///
/// Borrowed from the store, so a read projects what is held rather than a copy of it.
#[derive(Debug, Clone, Copy)]
pub enum StoredDataQualityResult<'a> {
    /// What one ruleset's evaluation produced inside a run of this service.
    Evaluated(&'a DataQualityResultEntry),
    /// What one `PublishDataQualityResultV2` handed this service.
    Published(&'a PublishedDataQualityResultEntry),
}

impl StoredDataQualityResult<'_> {
    /// `ResultId`: the id this result is addressed by, whichever family it belongs to — both
    /// draw their ids from the same mint ([`new_data_quality_result_id`]).
    pub fn id(&self) -> &str {
        match self {
            Self::Evaluated(result) => &result.id,
            Self::Published(result) => &result.id,
        }
    }

    /// This result as `GetDataQualityResult` and `BatchGetDataQualityResult` report one
    /// (`DataQualityResult`), projected from the family that holds it.
    ///
    /// A PUBLISHED result reports the members its publish carried and no other: the
    /// `EvaluationContext` and `Score` it is `@required` to state, the ruleset it names, the
    /// instants it states its execution started and completed at, and the per-rule,
    /// per-analyzer, observation and aggregated-metric answers it handed over. `DataSource` is
    /// "the table associated with the data quality result, if any" and a publish names no
    /// table at all; `RulesetEvaluationRunId` is "the unique run ID for the ruleset evaluation
    /// for this data quality result", and no run of this service evaluated it; `JobName`,
    /// `JobRunId` and `ProfileId` are likewise members a publish carries nothing for. None of
    /// them is filled with a value nothing published.
    pub fn to_data_quality_result(&self) -> DataQualityResult {
        match self {
            Self::Evaluated(result) => result.to_data_quality_result(),
            Self::Published(result) => DataQualityResult {
                result_id: Some(result.id.clone()),
                score: Some(result.score),
                ruleset_name: result.ruleset_name.clone(),
                evaluation_context: Some(result.evaluation_context.clone()),
                started_on: result.execution_started_on,
                completed_on: result.execution_completed_on,
                rule_results: Some(result.rule_results.clone()),
                analyzer_results: result.analyzer_results.clone(),
                observations: result.observations.clone(),
                aggregated_metrics: result.aggregated_metrics.clone(),
                data_source: None,
                ruleset_evaluation_run_id: None,
                job_name: None,
                job_run_id: None,
                profile_id: None,
                // A published result was evaluated elsewhere, so no evaluation run of this
                // service started it and no data quality evaluation config configured one.
                evaluation_run_mode: None,
                data_quality_evaluation_config: None,
            },
        }
    }

    /// This result as `ListDataQualityResults` reports one (`DataQualityResultDescription`):
    /// the listing's narrower projection of the same stored record, so a listing cannot report
    /// a result the single-result read reports differently.
    ///
    /// `StartedOn` is "the time that the run started for this data quality result", which for
    /// a published result is the instant its publish stated its execution started at — absent
    /// where the publish stated none, rather than filled with the instant this service learned
    /// of the result.
    pub fn to_result_description(&self) -> DataQualityResultDescription {
        match self {
            Self::Evaluated(result) => result.to_result_description(),
            Self::Published(result) => DataQualityResultDescription {
                result_id: Some(result.id.clone()),
                started_on: result.execution_started_on,
                // See [`Self::to_data_quality_result`]: a published result is associated with
                // no catalog table and came out of no job and no run of this service.
                data_source: None,
                job_name: None,
                job_run_id: None,
                evaluation_run_mode: None,
                data_quality_evaluation_config: None,
            },
        }
    }

    /// The instant this result is ORDERED by in a listing of the namespace, and the one a
    /// filter's instant window is applied to.
    ///
    /// The listing orders by when the run that produced the result started, which an evaluated
    /// result holds directly and a published one states as its `ExecutionStartedOn`. A publish
    /// that stated no such instant still has to sit somewhere in that order, so it is ordered
    /// by when it was published — the one instant every published result has.
    fn ordered_by(&self) -> SystemTime {
        match self {
            Self::Evaluated(result) => result.started_on,
            Self::Published(result) => result
                .execution_started_on
                .as_ref()
                .and_then(date_time_instant)
                .unwrap_or(result.published_on),
        }
    }

    /// This result's place in a listing of the namespace, as that listing's continuation token
    /// renders it: the shared history cursor ([`history_page_cursor`]) over the instant the
    /// listing orders by and the result's own id, exactly as this service's run histories page.
    pub fn page_cursor(&self) -> String {
        history_page_cursor(self.ordered_by(), self.id())
    }

    /// Whether this result satisfies every criterion `filter` names.
    ///
    /// Each family answers the criteria from what it holds: an evaluated result's own reading
    /// ([`DataQualityResultEntry::matches`]), and for a published one the same reading its V2
    /// listing takes of criteria naming a member nothing published — `DataSource` ("filter
    /// results by the specified data source"), `JobName` and `JobRunId` admit no published
    /// result rather than admitting every one, because a published result carries none of them.
    /// The instant pair bounds the window the criteria describe ([`instant_window_admits`], the
    /// one reading this service's filtered listings share), over the instant the listing orders
    /// by ([`Self::ordered_by`]).
    pub fn matches(
        &self,
        filter: &DataQualityResultFilterCriteria,
        wanted: Option<&EvaluatedTable>,
    ) -> bool {
        match self {
            Self::Evaluated(result) => result.matches(filter, wanted),
            Self::Published(_) => {
                if wanted.is_some() || filter.job_name.is_some() || filter.job_run_id.is_some() {
                    return false;
                }
                instant_window_admits(
                    self.ordered_by(),
                    filter.started_before.as_ref(),
                    filter.started_after.as_ref(),
                )
            }
        }
    }
}

/// The instant a modelled timestamp names, as the clock states one — `None` for a timestamp
/// before the epoch or beyond what this clock can state, neither of which an instant this
/// service orders by can be. The addition is CHECKED, because the instant comes from a
/// request: a timestamp a caller can choose must not be able to overflow the clock.
fn date_time_instant(at: &::aws_smithy_types::DateTime) -> Option<SystemTime> {
    let seconds = u64::try_from(at.secs()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, at.subsec_nanos()))
}

/// The ONE data quality result namespace of this account, as every read of it resolves an id.
impl ComAmazonawsGlueAwsglueState {
    /// The data quality result with this id, in whichever family holds it, or `None` when this
    /// account holds no result under it.
    ///
    /// An id addresses at most one result, because both families draw their ids from the same
    /// mint ([`new_data_quality_result_id`]), so the order the two are consulted in cannot
    /// change which result an id resolves to.
    pub fn any_data_quality_result(&self, id: &str) -> Option<StoredDataQualityResult<'_>> {
        self.data_quality_result(id)
            .map(StoredDataQualityResult::Evaluated)
            .or_else(|| {
                self.published_data_quality_result(id)
                    .map(StoredDataQualityResult::Published)
            })
    }

    /// Every data quality result this account holds, of both families — what a listing of the
    /// namespace walks. The order is each family's own insertion order; a listing imposes its
    /// own order on them.
    pub fn all_data_quality_results(
        &self,
    ) -> impl Iterator<Item = StoredDataQualityResult<'_>> + '_ {
        self.data_quality_results
            .iter()
            .map(StoredDataQualityResult::Evaluated)
            .chain(
                self.published_data_quality_results
                    .iter()
                    .map(StoredDataQualityResult::Published),
            )
    }
}
