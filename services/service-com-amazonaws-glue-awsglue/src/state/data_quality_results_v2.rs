// SPDX-License-Identifier: CC0-1.0

//! The data quality results a client PUBLISHES, and the surfaces that read them back.
//!
//! `PublishDataQualityResultV2` is how a data quality evaluation that ran OUTSIDE this
//! service hands its answer to Glue — "AWS Glue Data Quality uses this operation to publish a
//! data quality result", and the result it publishes is one "published from any supported data
//! platform" (`GetDataQualityResultV2`). Nothing of such a result is computed here: the
//! evaluation already happened wherever it ran, so the publish RECORDS what it was handed —
//! the dimensions identifying where it ran, the evaluation context, the score, the per-rule
//! and per-analyzer answers, the observations, the aggregated metrics, the statistics and the
//! descriptors and tags the caller put on it — under a freshly minted `ResultId`, and every
//! later read serves exactly that.
//!
//! A published result is its OWN record, beside the results a ruleset evaluation run produces
//! ([`DataQualityResultEntry`]): the two carry disjoint members — a published result has the
//! `Dimensions` and `EvaluationContext` its publish is `@required` to carry and no run, while a
//! run's result has the run, the ruleset and the data source that run evaluated — so each
//! family keeps its own record rather than one being stored as the other with invented
//! members. Both draw their ids from the same mint
//! ([`new_data_quality_result_id`]), so an id addresses at most one result of this account
//! whichever family it belongs to, and the reads that address a result by that id alone serve
//! either family ([`super::data_quality_result_reads`] is where that one namespace is read).
//! The V2 reads stay narrower: they report the `Dimensions` identifying where an evaluation
//! ran, which a result this service's own run produced carries none of.
//!
//! A publish is IDEMPOTENT over its `ClientToken` (`@idempotencyToken`): the token stands for
//! one publish, so a repeat carrying it is answered with the id the first one minted and
//! records nothing, and the same token carrying a DIFFERENT result is the one case
//! `IdempotentParameterMismatchException` ("the same unique identifier was associated with two
//! different records") states. What makes two publishes the same is a digest of everything
//! they carry apart from the token itself
//! ([`published_data_quality_result_fingerprint`]).

use super::*;

use crate::ops::types::{
    DataQualityAggregatedMetrics, DataQualityAnalyzerResult, DataQualityConfigurationV2,
    DataQualityObservation, DataQualityResultV2Item, DataQualityResultsV2Description,
    DataQualityResultsV2FilterCriteria, DataQualityTelemetry, PublishDataQualityResultV2Input,
    StatisticSummary,
};

/// Ceiling on the published data quality results this account keeps.
///
/// This emulator's own capacity, NOT an AWS quota, for the reason every other ceiling here is
/// stated: a publish is reachable by any caller and each one records a result. The OLDEST
/// result is dropped first, exactly as the results a run produces are
/// ([`MAX_DATA_QUALITY_RESULTS`]).
pub const MAX_PUBLISHED_DATA_QUALITY_RESULTS: usize = 1_000;

/// One published data quality result: what one `PublishDataQualityResultV2` was handed, under
/// the id it minted.
///
/// Every member a read of the result serves is held here, so `GetDataQualityResultV2`,
/// `BatchGetDataQualityResultV2` and `ListDataQualityResultsV2` serve what was published and
/// compute nothing afresh.
#[derive(Debug, Clone)]
pub struct PublishedDataQualityResultEntry {
    /// `ResultId`, minted by the publish ([`new_data_quality_result_id`]), and the id this
    /// result is addressed by.
    pub id: String,
    /// `ResultPublishedOn`: "the date and time when this data quality result was published",
    /// which is when the publish that recorded it was served.
    pub published_on: SystemTime,
    /// The `ClientToken` the publish carried, which is what a repeat of that publish is
    /// recognised by ([`ComAmazonawsGlueAwsglueState::published_data_quality_result_of_client_token`]).
    pub client_token: Option<String>,
    /// The digest of everything the publish carried apart from its token
    /// ([`published_data_quality_result_fingerprint`]), which is what tells a RETRY of this
    /// publish from a second, different result sent under the same token.
    pub request_fingerprint: String,
    /// `Dimensions`: "a map of platform-specific identifiers, such as cluster, application,
    /// workgroup, or project IDs, that identify where the data quality evaluation ran".
    /// `@required` on the publish, so a published result always has them.
    pub dimensions: HashMap<String, String>,
    /// `Tags`: "a map of tags associated with the data quality result".
    pub tags: Option<HashMap<String, String>>,
    /// `Descriptors`: "a map of user-provided descriptors that add contextual metadata and
    /// configuration to the data quality result".
    pub descriptors: Option<HashMap<String, String>>,
    /// `EvaluationContext`: "this value identifies a specific data quality result, or a series
    /// of related results, within a run". `@required` on the publish.
    pub evaluation_context: String,
    /// `RulesetName`: "the name of the ruleset associated with the data quality result", as the
    /// publish named it — a name this service holds no ruleset under is still the name the
    /// evaluation ran against, because the evaluation ran elsewhere.
    pub ruleset_name: Option<String>,
    /// `Score`: the aggregate score the evaluation reported, `@required` on the publish and
    /// served back unchanged — it is the publisher's own measurement, not a ratio recomputed
    /// here.
    pub score: f64,
    /// `ExecutionStartedOn`: "the date and time when this data quality run started", as the
    /// publish stated it.
    pub execution_started_on: Option<::aws_smithy_types::DateTime>,
    /// `ExecutionCompletedOn`: "the date and time when this data quality run completed", as the
    /// publish stated it.
    pub execution_completed_on: Option<::aws_smithy_types::DateTime>,
    /// `RuleResults`: the per-rule answers the publish carried, in the order it listed them.
    pub rule_results: Vec<DataQualityRuleResult>,
    /// `AnalyzerResults`: the per-analyzer answers the publish carried.
    pub analyzer_results: Option<Vec<DataQualityAnalyzerResult>>,
    /// `Observations`: the anomaly-detection observations the publish carried.
    pub observations: Option<Vec<DataQualityObservation>>,
    /// `AggregatedMetrics`: the processed-row and processed-rule totals the publish carried.
    pub aggregated_metrics: Option<DataQualityAggregatedMetrics>,
    /// `Statistics`: the statistic summaries the publish carried, each naming the profile and
    /// the run the publisher measured it in — kept as the published record of this result's
    /// measurements.
    pub statistics: Option<Vec<StatisticSummary>>,
    /// `RunConfiguration`: "the run configuration for a data quality result", as published.
    pub run_configuration: Option<DataQualityConfigurationV2>,
    /// `DataQualitySecurityConfiguration`: "the security configuration for the result", as
    /// published.
    pub data_quality_security_configuration: Option<String>,
    /// `Telemetry`: what the publisher reported about the engine that ran the evaluation.
    pub telemetry: Option<DataQualityTelemetry>,
}

impl PublishedDataQualityResultEntry {
    /// The result one publish hands this service: everything `input` carried, under a freshly
    /// minted result id, published at `published_on`.
    pub fn of(
        input: &PublishDataQualityResultV2Input,
        request_fingerprint: String,
        published_on: SystemTime,
    ) -> Self {
        Self {
            id: new_data_quality_result_id(),
            published_on,
            client_token: input.client_token.clone(),
            request_fingerprint,
            dimensions: input.dimensions.clone(),
            tags: input.tags.clone(),
            descriptors: input.descriptors.clone(),
            evaluation_context: input.evaluation_context.clone(),
            ruleset_name: input.ruleset_name.clone(),
            score: input.score,
            execution_started_on: input.execution_started_on,
            execution_completed_on: input.execution_completed_on,
            rule_results: input.rule_results.clone(),
            analyzer_results: input.analyzer_results.clone(),
            observations: input.observations.clone(),
            aggregated_metrics: input.aggregated_metrics.clone(),
            statistics: input.statistics.clone(),
            run_configuration: input.run_configuration.clone(),
            data_quality_security_configuration: input.data_quality_security_configuration.clone(),
            telemetry: input.telemetry.clone(),
        }
    }

    /// This result as `BatchGetDataQualityResultV2` reports one
    /// (`DataQualityResultV2Item`): every member the batch read serves, read off what was
    /// published.
    ///
    /// `DataSource` is "the table associated with the data quality result, IF ANY": a publish
    /// names no data source at all — the request has no such member — so a published result is
    /// associated with no catalog table and the member is left unset rather than filled with a
    /// table nothing published.
    pub fn to_result_v2_item(&self) -> DataQualityResultV2Item {
        DataQualityResultV2Item {
            result_id: self.id.clone(),
            data_source: None,
            dimensions: Some(self.dimensions.clone()),
            tags: self.tags.clone(),
            execution_started_on: self.execution_started_on,
            execution_completed_on: self.execution_completed_on,
            result_published_on: Some(to_date_time(self.published_on)),
            score: Some(self.score),
            rule_results: Some(self.rule_results.clone()),
            analyzer_results: self.analyzer_results.clone(),
            observations: self.observations.clone(),
            evaluation_context: Some(self.evaluation_context.clone()),
            descriptors: self.descriptors.clone(),
            aggregated_metrics: self.aggregated_metrics.clone(),
            ruleset_name: self.ruleset_name.clone(),
            // Nothing of this service configured the evaluation a published result came out
            // of, so neither the data quality evaluation config a configured run names nor
            // the mode it ran in is reported (see `to_results_v2_description`).
            evaluation_run_mode: None,
            data_quality_evaluation_config: None,
        }
    }

    /// This result as `ListDataQualityResultsV2` reports one
    /// (`DataQualityResultsV2Description`): the listing's narrower projection of the same
    /// stored record, so a listing cannot report a result the single-result read reports
    /// differently.
    pub fn to_results_v2_description(&self) -> DataQualityResultsV2Description {
        DataQualityResultsV2Description {
            result_id: Some(self.id.clone()),
            // See [`Self::to_result_v2_item`]: a published result is associated with no
            // catalog table.
            data_source: None,
            result_published_on: Some(to_date_time(self.published_on)),
            dimensions: Some(self.dimensions.clone()),
            evaluation_context: Some(self.evaluation_context.clone()),
            descriptors: self.descriptors.clone(),
            // A published result was evaluated elsewhere: the data quality evaluation configs
            // are the resource `CreateDataQualityEvaluationConfig` writes, which this
            // emulator does not serve yet, so no published result was configured by one.
            evaluation_run_mode: None,
            data_quality_evaluation_config: None,
        }
    }

    /// This result's place in a listing of published results, as that listing's continuation
    /// token renders it: the shared history cursor ([`history_page_cursor`]) over the instant
    /// it was published and its own id, exactly as this service's other histories page.
    pub fn page_cursor(&self) -> String {
        history_page_cursor(self.published_on, &self.id)
    }

    /// Whether this result satisfies every criterion `filter` names.
    ///
    /// A `DataQualityResultsV2FilterCriteria` is "the criteria used to filter the data quality
    /// results returned by ListDataQualityResultsV2": a conjunction in which each member it
    /// carries narrows the listing and a member it leaves out narrows nothing. `Dimensions` are
    /// "the platform dimensions to filter results by", so a result is admitted when it carries
    /// every named dimension with the named value — the criteria name where the evaluation ran,
    /// which a result identifying MORE than that still ran at. `EvaluationContext` is matched as
    /// the member it filters is stored, and the instant pair bounds the window the criteria
    /// describe ([`instant_window_admits`], the one reading this service's filtered listings
    /// share), over the instant the result was PUBLISHED — the instant this filter's own
    /// `PublishedAfter`/`PublishedBefore` name.
    ///
    /// `DataSource` filters by "the data source used to filter the results. For example, you
    /// can retrieve all results for an Glue table": a published result is associated with no
    /// catalog table ([`Self::to_result_v2_item`] says why), so criteria naming a data source
    /// admit no published result rather than admitting every one.
    pub fn matches(&self, filter: &DataQualityResultsV2FilterCriteria) -> bool {
        if filter.data_source.is_some() {
            return false;
        }
        if let Some(context) = filter.evaluation_context.as_deref() {
            if self.evaluation_context != context {
                return false;
            }
        }
        if let Some(dimensions) = filter.dimensions.as_ref() {
            let named_as_published = dimensions.iter().all(|(dimension, value)| {
                self.dimensions.get(dimension).map(String::as_str) == Some(value.as_str())
            });
            if !named_as_published {
                return false;
            }
        }
        instant_window_admits(
            self.published_on,
            filter.published_before.as_ref(),
            filter.published_after.as_ref(),
        )
    }
}

/// The digest two publishes are told apart by: everything `input` carries APART FROM its
/// `ClientToken`, rendered as a canonical sequence of fields.
///
/// A token stands for one publish, so the service has to answer whether a second request
/// carrying it is a retry of that publish or a different result sent under the same identifier.
/// That question is about the VALUE of the request, so the digest is a function of that value
/// and of nothing else: every map the request carries is rendered in SORTED KEY order, because
/// a map arrives as a [`HashMap`] whose own iteration order differs between two
/// deserializations of the same bytes, and every list leads with its length, so one member's
/// fields can never be read as another's. The mixing itself is the shared stable digest
/// ([`::service_common::stable_hex_id`]) — nothing is hand-rolled here — and it is OPAQUE, not
/// unguessable: nothing authenticates on it.
#[must_use]
pub fn published_data_quality_result_fingerprint(
    input: &PublishDataQualityResultV2Input,
) -> String {
    let mut fields: Vec<String> = Vec::new();
    fields.push(format!("dimensions={:?}", sorted_by_key(&input.dimensions)));
    fields.push(format!(
        "tags={:?}",
        input.tags.as_ref().map(sorted_by_key)
    ));
    fields.push(format!(
        "descriptors={:?}",
        input.descriptors.as_ref().map(sorted_by_key)
    ));
    fields.push(format!(
        "context={:?}",
        (
            &input.evaluation_context,
            &input.ruleset_name,
            &input.data_quality_security_configuration,
        )
    ));
    fields.push(format!("score={:?}", input.score));
    fields.push(format!(
        "execution={:?}",
        (&input.execution_started_on, &input.execution_completed_on)
    ));
    // Neither the aggregated metrics, the run configuration nor the observations carry a map of
    // their own, so each is rendered by its own derived `Debug`, which is a function of its
    // value alone.
    fields.push(format!("aggregated-metrics={:?}", input.aggregated_metrics));
    fields.push(format!("run-configuration={:?}", input.run_configuration));
    fields.push(format!("observations={:?}", input.observations));
    fields.push(format!(
        "telemetry={:?}",
        input.telemetry.as_ref().map(|telemetry| (
            telemetry.vcpu_hours,
            &telemetry.library_version,
            &telemetry.spark_version,
            &telemetry.host_runtime_version,
            &telemetry.engine,
        ))
    ));
    fields.push(format!(
        "telemetry-flags={:?}",
        input
            .telemetry
            .as_ref()
            .and_then(|telemetry| telemetry.flags_enabled.as_ref())
            .map(sorted_by_key)
    ));

    fields.push(format!("rule-results={}", input.rule_results.len()));
    for rule in &input.rule_results {
        fields.push(format!(
            "rule={:?}",
            (
                &rule.name,
                &rule.description,
                &rule.evaluation_message,
                &rule.result,
                &rule.evaluated_rule,
            )
        ));
        fields.push(format!(
            "rule-evaluated-metrics={:?}",
            rule.evaluated_metrics.as_ref().map(sorted_by_key)
        ));
        fields.push(format!(
            "rule-metrics={:?}",
            rule.rule_metrics.as_ref().map(sorted_by_key)
        ));
        fields.push(format!(
            "rule-labels={:?}",
            rule.labels.as_ref().map(sorted_by_key)
        ));
    }

    let analyzers = input.analyzer_results.as_deref().unwrap_or_default();
    fields.push(format!("analyzer-results={}", analyzers.len()));
    for analyzer in analyzers {
        fields.push(format!(
            "analyzer={:?}",
            (
                &analyzer.name,
                &analyzer.description,
                &analyzer.evaluation_message,
            )
        ));
        fields.push(format!(
            "analyzer-evaluated-metrics={:?}",
            analyzer.evaluated_metrics.as_ref().map(sorted_by_key)
        ));
        fields.push(format!(
            "analyzer-distributions={:?}",
            analyzer.evaluated_distributions.as_ref().map(sorted_by_key)
        ));
    }

    let statistics = input.statistics.as_deref().unwrap_or_default();
    fields.push(format!("statistics={}", statistics.len()));
    for statistic in statistics {
        fields.push(format!(
            "statistic={:?}",
            (
                &statistic.statistic_id,
                &statistic.profile_id,
                &statistic.run_identifier,
                &statistic.statistic_name,
                statistic.double_value,
                &statistic.distribution_value,
                &statistic.evaluation_level,
                &statistic.columns_referenced,
                &statistic.referenced_datasets,
                &statistic.recorded_on,
                &statistic.inclusion_annotation,
            )
        ));
        fields.push(format!(
            "statistic-properties={:?}",
            statistic.statistic_properties.as_ref().map(sorted_by_key)
        ));
    }

    let borrowed: Vec<&str> = fields.iter().map(String::as_str).collect();
    ::service_common::stable_hex_id(&borrowed)
}

/// One map as a canonical, ORDERED view of itself: the same entries, keyed in sorted key
/// order, so rendering it is a function of its value and not of the iteration order one
/// [`HashMap`] instance happens to have.
fn sorted_by_key<V>(map: &HashMap<String, V>) -> BTreeMap<&str, &V> {
    map.iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect()
}

/// The data quality results a client published, and how one is addressed.
impl ComAmazonawsGlueAwsglueState {
    /// The published result with this id, or `None` when this account holds no such published
    /// result.
    ///
    /// A published result is ADDRESSED by the id its publish minted
    /// (`GetDataQualityResultV2` takes that id and nothing else), so the lookup is a walk over
    /// the published results this account holds, bounded by
    /// [`MAX_PUBLISHED_DATA_QUALITY_RESULTS`].
    pub fn published_data_quality_result(
        &self,
        id: &str,
    ) -> Option<&PublishedDataQualityResultEntry> {
        self.published_data_quality_results
            .iter()
            .find(|result| result.id == id)
    }

    /// The published result a publish carrying `client_token` recorded, or `None` while no
    /// publish of this account has carried that token — which is what makes a repeat publish a
    /// retry rather than a second result.
    pub fn published_data_quality_result_of_client_token(
        &self,
        client_token: &str,
    ) -> Option<&PublishedDataQualityResultEntry> {
        self.published_data_quality_results
            .iter()
            .find(|result| result.client_token.as_deref() == Some(client_token))
    }

    /// Keep the published result `result`, in publish order, dropping the OLDEST once this
    /// account holds more than [`MAX_PUBLISHED_DATA_QUALITY_RESULTS`].
    pub fn record_published_data_quality_result(
        &mut self,
        result: PublishedDataQualityResultEntry,
    ) {
        self.published_data_quality_results.push(result);
        if self.published_data_quality_results.len() > MAX_PUBLISHED_DATA_QUALITY_RESULTS {
            let overflow =
                self.published_data_quality_results.len() - MAX_PUBLISHED_DATA_QUALITY_RESULTS;
            self.published_data_quality_results.drain(..overflow);
        }
    }
}
