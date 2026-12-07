// SPDX-License-Identifier: CC0-1.0

//! RESULT REUSE: whether a submission is answered out of an EARLIER query's results rather
//! than by running its statement again.
//!
//! `ResultReuseByAgeConfiguration` is what asks for it: `Enabled` is "true if previous query
//! results can be reused when the query is run; otherwise, false", and `MaxAgeInMinutes`
//! "specifies, in minutes, the maximum age of a previous query result that Athena should
//! consider for reuse. The default is 60." So a submission that asks for reuse is answered
//! out of a previous result when there IS one of the same query inside that window — and
//! the execution then reports `ResultReuseInformation$ReusedPreviousResult` true, "true if a
//! previous query result was reused; false if the result was generated from a new run of the
//! query".
//!
//! Two questions, and both are answered here so the one rule decides them:
//!
//! * WHICH submissions may be answered that way ([`reuse_window`]): the ones whose
//!   configuration enables reuse, for the age it names;
//! * WHICH earlier execution answers one ([`ComAmazonawsAthenaAmazonathenaState::reusable_result`]):
//!   the most recent execution of the SAME query whose RESULT was produced inside the window.
//!
//! A reused execution SCANNED nothing: its answer came out of results that were already
//! there, which is why its statistics report no data scanned and no rows read rather than
//! the earlier run's. The rows it serves are the earlier run's own — a result reused inside
//! the window is served whether or not the data under the query has changed since, which is
//! exactly what a client that enables reuse is asking for.
//!
//! What the window is measured against is therefore the age of the RESULT — "the maximum age
//! of a previous query result" — and a result is as old as the RUN that produced it: an
//! execution answered out of one computed nothing of its own, so serving those rows again
//! does not make them any younger (`result_produced_at`). A result therefore leaves
//! the window a given age states once that age has passed since the run that produced it,
//! however many submissions were answered out of it in between, and the submission that
//! finds nothing inside the window runs the statement and produces a fresh result of its
//! own.
//!
//! Reuse never widens what a caller may read: what a statement may read is decided per
//! caller — the Data Catalog's permissions and Lake Formation's grants are resolved for the
//! principal that submitted it — so a previous result answers only a submission by the SAME
//! principal, and a submission the catalog refuses is not answered out of one at all (the
//! refusal is what such an execution reports).

use super::*;

/// The `MaxAgeInMinutes` a submission that enables reuse without naming one is considered
/// for: "The default is 60" (`ResultReuseByAgeConfiguration$MaxAgeInMinutes`).
const DEFAULT_MAX_AGE_IN_MINUTES: i64 = 60;

/// How long one minute is, which is the unit that member is stated in.
const ONE_MINUTE: Duration = Duration::from_secs(60);

/// The window a submission asks previous results to be considered inside, or `None` when it
/// asks for no reuse at all — a submission carrying no configuration, and one whose
/// configuration is not enabled.
///
/// A window of zero minutes is a window: it enables reuse and admits no previous result,
/// since no earlier execution completed at this very instant or later.
pub fn reuse_window(configuration: Option<&ResultReuseConfiguration>) -> Option<Duration> {
    let by_age = configuration?.result_reuse_by_age_configuration.as_ref()?;
    if !by_age.enabled {
        return None;
    }
    let minutes = by_age
        .max_age_in_minutes
        .map_or(DEFAULT_MAX_AGE_IN_MINUTES, i64::from)
        .max(0);
    Some(ONE_MINUTE.saturating_mul(u32::try_from(minutes).unwrap_or(u32::MAX)))
}

/// What makes an earlier execution's result THIS submission's answer: the query it would run
/// and where it would run it.
///
/// A previous result answers a submission only where every one of these is the same, because
/// each of them decides what the statement computes or who may read it: the statement itself,
/// the catalog and database an unqualified name in it resolves against, the values bound to
/// its parameters, the workgroup it runs in — a workgroup is the unit a query's settings and
/// history belong to, so one workgroup's results are no answer to another's query — and the
/// PRINCIPAL that submitted it, since what a statement may read is resolved per caller.
#[derive(Debug, Clone, Copy)]
pub struct ReuseRequest<'r> {
    /// The statement submitted, byte for byte.
    pub query_string: &'r str,
    /// The workgroup the query runs in.
    pub work_group: &'r str,
    /// The context it runs under, as the request carried it.
    pub context: &'r QueryExecutionContext,
    /// The values bound to the statement's placeholders, in order.
    pub execution_parameters: &'r [String],
    /// The `StatementType` the submitted statement is of.
    pub statement_type: Option<&'r str>,
    /// The principal this submission speaks for, as the credential it presented names it.
    pub submitted_by: &'r str,
    /// How old a previous result may be and still answer this submission ([`reuse_window`]).
    pub max_age: Duration,
}

/// An earlier execution's result, as the submission that REUSES it reports it.
#[derive(Debug, Clone)]
pub struct ReusedResult {
    /// The execution the result came out of.
    pub id: String,
    /// The outcome the reusing execution records: the earlier run's result set and row
    /// count, with no data scanned and no rows read — this execution read nothing, the
    /// result was already there.
    pub outcome: query_engine::Outcome,
}

impl ComAmazonawsAthenaAmazonathenaState {
    /// The previous result that answers `request`, or `None` when no execution this account
    /// holds is one.
    ///
    /// The most recent qualifying execution answers, because the freshest result inside the
    /// window is the one a rerun of the query would have produced most recently. An
    /// execution qualifies when it is the SAME query ([`ReuseRequest`]), it SUCCEEDED, it
    /// produced a result set to serve, and the RESULT it holds was produced no longer than
    /// `max_age` ago (`Self::result_produced_at`).
    ///
    /// Only a statement whose result is a RESULT SET is answered this way: a statement that
    /// defines or changes something — the classes Athena calls DDL and UTILITY — is
    /// performed every time it is submitted, since its effect is the point of running it.
    /// And only the principal the earlier execution was run for is answered out of it: what
    /// a statement may read is decided per caller, so another principal's result is no
    /// answer to this submission.
    pub fn reusable_result(
        &self,
        request: &ReuseRequest<'_>,
        now: SystemTime,
    ) -> Option<ReusedResult> {
        if request.statement_type != Some(query_engine::STATEMENT_TYPE_DML) {
            return None;
        }
        let oldest_completion = now.checked_sub(request.max_age)?;
        self.query_execution_order
            .iter()
            .rev()
            .filter_map(|id| self.query_executions.get(id))
            .filter(|record| self.answers(record, request, now, oldest_completion))
            .find_map(|record| {
                let query_engine::Outcome::Succeeded {
                    result,
                    update_count,
                    ..
                } = record.outcome.as_ref()?
                else {
                    return None;
                };
                Some(ReusedResult {
                    id: record.id.clone(),
                    outcome: query_engine::Outcome::Succeeded {
                        result: result.clone(),
                        update_count: *update_count,
                        // Nothing was scanned and nothing was read: the answer came out of
                        // results that were already there.
                        data_scanned_bytes: 0,
                        input_rows: 0,
                        // Nothing was WRITTEN either: this execution ran no statement, so
                        // it wrote no object and has no data manifest of its own.
                        written_objects: None,
                    },
                })
            })
    }

    /// Whether `record` is a previous result that answers `request` at `now`: the same
    /// query, succeeded, and holding a result produced no earlier than `oldest_completion`.
    fn answers(
        &self,
        record: &QueryExecutionRecord,
        request: &ReuseRequest<'_>,
        now: SystemTime,
        oldest_completion: SystemTime,
    ) -> bool {
        record.query_string == request.query_string
            && record.work_group == request.work_group
            && record.statement_type.as_deref() == request.statement_type
            && record.submitted_by == request.submitted_by
            && record.context.database == request.context.database
            && record.context.catalog == request.context.catalog
            && record.execution_parameters == request.execution_parameters
            && record.state_at(now) == QUERY_STATE_SUCCEEDED
            && self
                .result_produced_at(record, now)
                .is_some_and(|produced| produced >= oldest_completion)
    }

    /// When the result `record` holds was PRODUCED, which is the age a window is measured
    /// against, or `None` while there is no produced result to serve.
    ///
    /// For an execution that RAN its statement that is its own completion: the rows came
    /// into being when the run ended. For one that was itself answered out of an earlier
    /// result (`QueryExecutionRecord::reused_from`) it is the completion of the execution
    /// that produced those rows, because such an execution computed nothing — it served
    /// rows that were already there, and serving them again does not make them any younger.
    /// So a window is measured from the one run that produced the rows however many
    /// submissions have since been answered out of them, and a result leaves every window
    /// of that length once it has.
    ///
    /// The walk is bounded by the number of executions the account holds
    /// ([`MAX_QUERY_EXECUTIONS`]) because each step moves to an execution submitted earlier
    /// than the last; a chain whose producing execution is no longer held has no age to
    /// measure, and a result whose age cannot be grounded answers no submission.
    fn result_produced_at(
        &self,
        record: &QueryExecutionRecord,
        now: SystemTime,
    ) -> Option<SystemTime> {
        let mut held = record;
        for _ in 0..MAX_QUERY_EXECUTIONS {
            let Some(produced_by) = held.reused_from.as_deref() else {
                return held.completion_at(now);
            };
            held = self.query_executions.get(produced_by)?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the window a submission asks previous results to be considered inside is the
    /// age its configuration names, in minutes, and reuse is asked for only where the
    /// configuration enables it.
    ///
    /// The rows span what the rule generalises over: no configuration at all, one with no
    /// age of its own (the documented default), reuse turned off, the two published bounds
    /// of the age and a value between them, and the age zero.
    #[test]
    fn the_reuse_window_is_the_age_the_configuration_names() {
        let by_age = |enabled: bool, minutes: Option<i32>| {
            Some(ResultReuseConfiguration {
                result_reuse_by_age_configuration: Some(
                    crate::ops::types::ResultReuseByAgeConfiguration {
                        enabled,
                        max_age_in_minutes: minutes,
                    },
                ),
            })
        };
        // (case, the configuration the submission carried, the window it asks for)
        let cases: Vec<(&str, Option<ResultReuseConfiguration>, Option<Duration>)> = vec![
            ("no configuration at all", None, None),
            (
                "a configuration naming no age, which is the documented default",
                by_age(true, None),
                Some(ONE_MINUTE * 60),
            ),
            ("reuse turned off", by_age(false, Some(60)), None),
            (
                "reuse turned off with no age either",
                by_age(false, None),
                None,
            ),
            ("the smallest age the model admits", by_age(true, Some(0)), Some(Duration::ZERO)),
            ("an age inside the published range", by_age(true, Some(5)), Some(ONE_MINUTE * 5)),
            (
                "the largest age the model admits",
                by_age(true, Some(10_080)),
                Some(ONE_MINUTE * 10_080),
            ),
            (
                "a configuration carrying no age structure",
                Some(ResultReuseConfiguration {
                    result_reuse_by_age_configuration: None,
                }),
                None,
            ),
        ];

        for (case, configuration, expected) in &cases {
            let actual = reuse_window(configuration.as_ref());
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected the reuse window {expected:?}, got {actual:?}"
            );
        }
    }

    /// The statement every record below ran, and the principal and workgroup it ran for:
    /// the identity a previous result has to share with the submission to answer it.
    const REUSED_SQL: &str = "SELECT id FROM shop.sales ORDER BY id";

    /// The principal every submission here speaks for.
    const PRINCIPAL: &str = "AKIDEXAMPLE";

    /// One query execution of [`REUSED_SQL`] that SUCCEEDED `at`, answered out of
    /// `produced_by` where it reused an earlier result rather than running the statement.
    fn succeeded_at(
        id: &str,
        at: SystemTime,
        produced_by: Option<&str>,
    ) -> QueryExecutionRecord {
        QueryExecutionRecord {
            id: id.to_string(),
            query_string: REUSED_SQL.to_string(),
            statement_type: Some(query_engine::STATEMENT_TYPE_DML.to_string()),
            substatement_type: None,
            work_group: DEFAULT_WORK_GROUP.to_string(),
            context: QueryExecutionContext::default(),
            result_configuration: ResultConfiguration::default(),
            managed_query_results: None,
            result_reuse_configuration: None,
            execution_parameters: Vec::new(),
            engine_version: EngineVersion::default(),
            submitted_at: at,
            completion_due_at: at,
            outcome: Some(query_engine::Outcome::Succeeded {
                result: query_engine::StoredResultSet::default(),
                update_count: None,
                data_scanned_bytes: 0,
                input_rows: 0,
                written_objects: None,
            }),
            engine_time: Duration::ZERO,
            planning_time: Duration::ZERO,
            engine_reported_at: Some(at),
            cancelled_at: None,
            reused_from: produced_by.map(str::to_string),
            submitted_by: PRINCIPAL.to_string(),
            published_state: None,
            published_events: 0,
            publishes_metrics: false,
            metrics_published: false,
        }
    }

    /// RULE: the window is measured against the age of the RESULT, and a result is as old as
    /// the run that produced it — an execution answered out of one produced nothing, so
    /// serving those rows again does not make them younger.
    ///
    /// The rows span what the rule generalises over: how long ago the run that produced the
    /// result ended, how many submissions were answered out of it since, how recently the
    /// last of those was answered, and the window the submission asks for (including the two
    /// ends of it).
    #[test]
    fn the_window_is_measured_against_the_age_of_the_result() {
        let epoch = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let now = epoch + ONE_MINUTE * 10;
        // (case, when the run that produced the result ended, when each later submission was
        // answered out of it, the window asked for, whether a previous result answers)
        let cases: Vec<(&str, Duration, Vec<Duration>, Duration, bool)> = vec![
            (
                "a result produced inside the window, reused by nothing",
                ONE_MINUTE * 9,
                vec![],
                ONE_MINUTE * 5,
                true,
            ),
            (
                "a result produced before the window, reused by nothing",
                ONE_MINUTE * 3,
                vec![],
                ONE_MINUTE * 5,
                false,
            ),
            (
                "a result produced before the window, served again inside it",
                ONE_MINUTE * 3,
                vec![ONE_MINUTE * 9],
                ONE_MINUTE * 5,
                false,
            ),
            (
                "a result produced before the window, served again and again inside it",
                ONE_MINUTE * 2,
                vec![ONE_MINUTE * 4, ONE_MINUTE * 6, ONE_MINUTE * 8, ONE_MINUTE * 9],
                ONE_MINUTE * 5,
                false,
            ),
            (
                "a result produced inside the window and served again since",
                ONE_MINUTE * 8,
                vec![ONE_MINUTE * 9],
                ONE_MINUTE * 5,
                true,
            ),
            (
                "a result produced at the very edge of the window",
                ONE_MINUTE * 5,
                vec![],
                ONE_MINUTE * 5,
                true,
            ),
            (
                "a result produced one second past the window",
                ONE_MINUTE * 5 - Duration::from_secs(1),
                vec![],
                ONE_MINUTE * 5,
                false,
            ),
            (
                "a window of no length at all, which no earlier result is inside",
                ONE_MINUTE * 10,
                vec![],
                Duration::ZERO,
                false,
            ),
            (
                "a window long enough for an old result, served again since",
                ONE_MINUTE,
                vec![ONE_MINUTE * 9],
                ONE_MINUTE * 60,
                true,
            ),
        ];

        for (case, produced, served_again, max_age, expected) in &cases {
            let mut store = ComAmazonawsAthenaAmazonathenaState::default();
            store.record_query_execution(succeeded_at("ran", epoch + *produced, None), None);
            // Each later submission is answered out of the answer before it, which is the
            // chain a poll of the same query builds.
            let mut answered_out_of = "ran".to_string();
            for (index, at) in served_again.iter().enumerate() {
                let id = format!("served-{index}");
                store.record_query_execution(
                    succeeded_at(&id, epoch + *at, Some(&answered_out_of)),
                    None,
                );
                answered_out_of = id;
            }
            let context = QueryExecutionContext::default();
            let answered = store.reusable_result(
                &ReuseRequest {
                    query_string: REUSED_SQL,
                    work_group: DEFAULT_WORK_GROUP,
                    context: &context,
                    execution_parameters: &[],
                    statement_type: Some(query_engine::STATEMENT_TYPE_DML),
                    submitted_by: PRINCIPAL,
                    max_age: *max_age,
                },
                now,
            );
            assert_eq!(
                answered.is_some(),
                *expected,
                "case {case:?}: expected a previous result to answer: {expected}, got \
                 {:?}",
                answered.map(|reused| reused.id)
            );
        }
    }
}
