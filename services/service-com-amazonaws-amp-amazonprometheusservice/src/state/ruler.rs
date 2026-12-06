// SPDX-License-Identifier: CC0-1.0

//! The RULER: what a workspace's rule groups namespaces are EVALUATED by, and the
//! diagnostics the workspace's vended logging delivers for the evaluations that fail.
//!
//! A rules-and-alerting logging configuration is defined by what it DELIVERS: once it is in
//! force, the rule evaluations of that workspace's rule groups namespaces are diagnosed into
//! the CloudWatch Logs group the configuration currently names. This module is that
//! delivery, and it is the only place this crate evaluates a stored rules file.
//!
//! What is delivered, and what is not:
//!
//! * A rule whose evaluation FAILS is diagnosed, once per evaluation, at the severity the
//!   failure carries ([`WARNING_LEVEL`]). An evaluation that succeeds is not: there is
//!   nothing wrong to report about it.
//! * Only the warning and error severities are vended ([`vended`]) — the severities a
//!   diagnostic of a failing evaluation carries — so a group never fills with records about
//!   healthy rules.
//! * An evaluation FAILS when it does not produce the rule's result, which is both a failure
//!   the evaluation itself reports and an expression this emulator's evaluator does not
//!   answer for ([`evaluated_rule`]): the rule is configured and nothing computed its
//!   result, so the diagnostic says which of the two it was rather than reporting the rule
//!   as healthy. Text that is not PromQL at all is neither — there is no evaluation to
//!   report on.
//!
//! ## What a rule evaluation DOES
//!
//! A rule group's rules are evaluated in the order the file lists them, and a RECORDING
//! rule's result is ingested as the series its `record` names ([`recorded_series`]) — so the
//! rules after it in that group evaluate against those series, a query against the workspace
//! reads them, and a rules file that declares its own series needs nothing written into the
//! workspace to be evaluable. That is what a recording rule IS: "saves the result of a
//! frequently needed expression as a new set of time series". An alerting rule ingests
//! nothing.
//!
//! ## How it runs
//!
//! One task per workspace, started by the operation that puts a logging configuration in
//! force ([`deliver_for`]) and ending when the workspace itself is gone. It looks at its
//! workspace every [`RULER_TICK`] and evaluates each rule group whose own evaluation
//! interval has come round ([`DEFAULT_EVALUATION_INTERVAL`] for a group that declares
//! none, never oftener than [`MIN_EVALUATION_INTERVAL`]) — so a group declaring
//! `interval: 1m` is evaluated once a minute, as Prometheus evaluates it.
//!
//! What ONE round costs is bounded whatever a stored rules file declares
//! ([`MAX_EVALUATIONS_PER_ROUND`] and the figures beside it), each rules file is read when it
//! CHANGES rather than once per tick, and the round yields as it goes
//! ([`EVALUATIONS_BETWEEN_YIELDS`]) — so a file nobody vetted cannot size this task's work,
//! hold a runtime worker or outrun its own per-evaluation budget.
//!
//! Nothing here holds the store's lock while it evaluates or delivers: the rules files, the
//! destination group and a snapshot of the samples are read out under the lock, and the
//! evaluation and the write into CloudWatch Logs happen without it. The write goes through
//! that service's own ingest path (`service_common::cloudwatch_logs`), into the group the
//! account created — so an `UpdateLoggingConfiguration` that repoints the configuration
//! retargets the next evaluation's records with no further bookkeeping, and a group nobody
//! created receives none.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::state::promql;
use crate::state::rules_file;

/// How often the ruler looks at its workspace: the resolution the per-group evaluation
/// intervals are served at, not an interval of its own.
///
/// CHOSEN, like every other span this emulator owes a transition at
/// ([`crate::state::TRANSITION_DELAY`]): it is short enough that a group's interval is
/// honoured closely and long enough that looking costs nothing measurable.
const RULER_TICK: Duration = Duration::from_millis(250);

/// How often a rule group that declares no `interval` of its own is evaluated.
///
/// CHOSEN, not documented: Amazon Managed Service for Prometheus publishes no default for a
/// group that states none, and a client waiting for the vended diagnostic of a failing rule
/// waits exactly this long for it — so this is the emulator's own span, in the same spirit
/// as [`crate::state::TRANSITION_DELAY`]: long enough that a group is not re-evaluated
/// while a caller reads its last records, short enough that no workflow waits on it. A
/// group that DECLARES an interval is evaluated on that interval instead, down to
/// [`MIN_EVALUATION_INTERVAL`].
pub const DEFAULT_EVALUATION_INTERVAL: Duration = Duration::from_secs(3);

/// The shortest interval a rule group is evaluated on, whatever its own `interval` states.
///
/// THIS EMULATOR's floor, not a published one: the interval comes from a stored rules file,
/// which is caller-supplied, so without it one file declaring `interval: 1ms` would have
/// every rule it holds re-evaluated on every [`RULER_TICK`] for as long as the workspace
/// lives. It bounds how often a round does work; [`MAX_EVALUATIONS_PER_ROUND`] bounds how
/// much work one round is.
pub const MIN_EVALUATION_INTERVAL: Duration = Duration::from_secs(1);

/// The severity a diagnostic of a failing rule evaluation carries: the evaluation did not
/// produce its series, and the rule itself is still configured, which is a warning about
/// that evaluation rather than a failure of the workspace.
pub const WARNING_LEVEL: &str = "warn";

/// The other severity a vended record may carry ([`vended`]).
pub const ERROR_LEVEL: &str = "error";

/// What ONE evaluation round may spend, whatever the stored rules files declare. The rules a
/// file holds, the groups it declares and the namespaces a workspace holds are all
/// caller-chosen, and each is capped on its own by the stores that hold them — so these
/// bound the PRODUCT, which is what one round of this task actually costs: the evaluations
/// it performs, the series it records (never more than the workspace itself may hold,
/// [`crate::state::MAX_ACTIVE_SERIES`]), the records it delivers and the namespaces it
/// considers. All four are this emulator's own figures, far above what a rules file really
/// declares.
const MAX_EVALUATIONS_PER_ROUND: usize = 1 << 10;
/// See [`MAX_EVALUATIONS_PER_ROUND`].
const MAX_RECORDED_SERIES_PER_ROUND: usize = crate::state::MAX_ACTIVE_SERIES;
/// See [`MAX_EVALUATIONS_PER_ROUND`].
const MAX_RECORDS_PER_ROUND: usize = 1 << 10;
/// See [`MAX_EVALUATIONS_PER_ROUND`].
const MAX_NAMESPACES_PER_ROUND: usize = 1 << 8;

/// How many evaluations one round performs between two yields.
///
/// An evaluation is bounded by its own [`promql::Budget`] — a step count and a wall-clock
/// deadline — and yielding between them is what keeps a round from holding a runtime worker
/// for the whole of it: the requests this process is serving, every deadline and this task's
/// own cancellation all land at a yield.
const EVALUATIONS_BETWEEN_YIELDS: usize = 16;

/// Whether a record of this severity is VENDED into the configured log group.
///
/// Only the warning and error severities are: the vended rules log carries what went wrong
/// with an evaluation — an evaluation that ran and failed at [`WARNING_LEVEL`], one nothing
/// evaluated at [`ERROR_LEVEL`] ([`evaluated_rule`]) — so a record of any other severity is
/// not written at all.
#[must_use]
pub fn vended(level: &str) -> bool {
    level == WARNING_LEVEL || level == ERROR_LEVEL
}

/// The log stream one workspace's rules diagnostics are written in — the workspace's own id,
/// so a reader of a group that several workspaces publish into can tell which workspace a
/// record came from by the stream it is in as well as by the record itself.
#[must_use]
pub fn log_stream_of(workspace_id: &str) -> String {
    workspace_id.to_string()
}

/// One diagnostic of one rule evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationDiagnostic {
    /// One of [`WARNING_LEVEL`] / [`ERROR_LEVEL`] — what [`vended`] decides on.
    pub level: String,
    /// The workspace whose ruler evaluated the rule.
    pub workspace_id: String,
    /// The rule groups namespace the rule was declared in.
    pub namespace: String,
    /// The rule group the rule belongs to.
    pub rule_group: String,
    /// The rule's own name (a recording rule's `record`, an alerting rule's `alert`).
    pub rule: String,
    /// Why the evaluation failed, as the evaluation itself reports it.
    pub detail: String,
}

/// The record a diagnostic is delivered as: one JSON object per log event, naming the rule
/// it is about and why its evaluation failed.
///
/// The rule, its group and its namespace are all named, because that is what a reader of the
/// group has to act on — a metric filter or an operator looking for the rule that is
/// failing finds it by name in the record.
#[must_use]
pub fn log_record(diagnostic: &EvaluationDiagnostic) -> String {
    ::serde_json::json!({
        "level": diagnostic.level,
        "component": "rule_manager",
        "msg": "Evaluating rule failed",
        "workspace": diagnostic.workspace_id,
        "rule_groups_namespace": diagnostic.namespace,
        "rule_group": diagnostic.rule_group,
        "name": diagnostic.rule,
        "err": diagnostic.detail,
    })
    .to_string()
}

/// Deliver this workspace's rule-evaluation diagnostics into the log group its logging
/// configuration names, from now until the workspace is gone.
///
/// Called by the operations that put a logging configuration IN FORCE
/// (`CreateLoggingConfiguration`, `UpdateLoggingConfiguration`): before there is one there
/// is nowhere to deliver, and after it there is. IDEMPOTENT — a workspace already being
/// evaluated keeps the one ruler it has, whose every round reads the configuration's CURRENT
/// destination out of the same store, so an update needs no second one. An engine that vends
/// no store for this service starts nothing.
///
/// Writes only the bookkeeping that says a ruler is running, and starts no ruler for a
/// workspace this Region does not hold.
pub fn deliver_for<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Arc<Eng>,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    workspace_id: &str,
) {
    let Some(state) = crate::state::service_state(&**engine) else {
        return;
    };
    {
        let mut store = state.lock();
        let Some(regional) = store.held_region_mut(region) else {
            return;
        };
        if !regional.workspaces.contains_key(workspace_id) {
            return;
        }
        // A workspace already has at most one ruler, and it is the one that reads the
        // configuration's current destination: a second would deliver every record twice.
        if !regional.rulers.insert(workspace_id.to_string()) {
            return;
        }
    }
    ::tokio::spawn(evaluating(
        Arc::clone(engine),
        ctx.callback().clone(),
        region.to_string(),
        workspace_id.to_string(),
    ));
}

/// The ruler itself: one round every [`RULER_TICK`] until the workspace is gone.
///
/// The task ends itself when the workspace it evaluates is gone — the one state that could
/// have anything left to deliver — and holds the store's lock across no await.
async fn evaluating<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: Arc<Eng>,
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    region: String,
    workspace_id: String,
) {
    // When each rule group was last evaluated, so a group is evaluated on ITS interval
    // rather than on this task's tick. Keyed by namespace and group, and pruned to the
    // groups the workspace still declares, so it cannot outgrow them.
    let mut evaluated: BTreeMap<(String, String), SystemTime> = BTreeMap::new();
    // Each namespace's rules file as it was last READ, with the blob it was read from: a
    // file is parsed when the namespace is created or its rules change and not once per
    // tick, so one stored blob cannot be re-parsed on a timer. Pruned to the namespaces the
    // workspace still holds, so it cannot outgrow them.
    let mut read: BTreeMap<String, (Vec<u8>, Vec<rules_file::RuleGroup>)> = BTreeMap::new();
    loop {
        ::tokio::time::sleep(RULER_TICK).await;
        let now = SystemTime::now();
        let Some(state) = crate::state::service_state(&*engine) else {
            return;
        };
        // Everything the round needs is read out under the lock, and nothing it then does
        // holds it.
        let round = {
            let mut store = state.lock();
            // The transitions the clock already owes are what decide whether the
            // configuration is in force and which namespaces are active, so they are
            // applied first — exactly as every handler applies them.
            store.materialize_due(now);
            let Some(workspace) = store
                .held_region_mut(&region)
                .and_then(|regional| regional.workspaces.get(&workspace_id))
            else {
                // The workspace is gone, and with it every rule and every configuration
                // this ruler delivered for.
                return;
            };
            // Where the records go RIGHT NOW: the group the configuration names while it is
            // in force. A configuration that has been deleted, or has not settled yet,
            // names nowhere — so this round evaluates nothing and delivers nothing.
            let destination = workspace
                .logging_configuration
                .as_ref()
                .filter(|logging| logging.status_code == crate::state::LOGGING_STATUS_ACTIVE)
                .map(|logging| logging.log_group_arn.clone());
            destination.map(|destination| {
                // The blob of a namespace whose rules file is already read is NOT copied
                // out: only a file this round has to read travels, so the work of a round
                // is sized by what CHANGED rather than by what is stored.
                let namespaces: Vec<(String, Option<Vec<u8>>)> = workspace
                    .rule_groups_namespaces
                    .values()
                    .filter(|namespace| {
                        namespace.status_code == crate::state::NAMESPACE_STATUS_ACTIVE
                    })
                    .take(MAX_NAMESPACES_PER_ROUND)
                    .map(|namespace| {
                        let unread = read
                            .get(&namespace.name)
                            .is_none_or(|(held, _)| held != &namespace.data);
                        (
                            namespace.name.clone(),
                            unread.then(|| namespace.data.clone()),
                        )
                    })
                    .collect();
                let snapshot = workspace
                    .metrics
                    .instant_snapshot(now, &workspace.configuration);
                (
                    destination,
                    namespaces,
                    snapshot,
                    workspace.configuration.clone(),
                )
            })
        };
        let Some((destination, namespaces, mut snapshot, configuration)) = round else {
            continue;
        };
        // A namespace the workspace no longer holds leaves nothing behind.
        read.retain(|name, _| namespaces.iter().any(|(held, _)| held == name));

        let mut records: Vec<String> = Vec::new();
        let mut recorded: Vec<crate::state::TimeSeries> = Vec::new();
        let mut seen: BTreeMap<(String, String), SystemTime> = BTreeMap::new();
        // Where the snapshot holds each series, so a recorded series replaces the one its
        // own label set carried in one lookup rather than in a scan of the snapshot.
        let mut held: BTreeMap<String, usize> = snapshot
            .iter()
            .enumerate()
            .map(|(at, (labels, _))| (crate::state::series_key(labels), at))
            .collect();
        // What ONE round may spend, whatever the stored rules files declare: the
        // evaluations it performs and the series it records are both capped, and the task
        // yields as it goes so neither the runtime nor a per-evaluation deadline waits for
        // the whole round.
        let mut evaluations = 0usize;
        // Counted DOWN to the next yield, so the round yields as it goes without a modulo
        // on the evaluation count.
        let mut until_yield = EVALUATIONS_BETWEEN_YIELDS;
        'round: for (namespace, unread) in namespaces {
            if let Some(data) = unread {
                let groups = rules_file::rule_groups(&data);
                read.insert(namespace.clone(), (data, groups));
            }
            let Some((_, groups)) = read.get(&namespace) else {
                continue;
            };
            for group in groups {
                let key = (namespace.clone(), group.name.clone());
                // The group's own interval decides how often its rules are evaluated, held
                // to a floor this emulator sets: an interval below it would have one stored
                // file re-evaluated on every tick.
                let interval = group
                    .interval
                    .unwrap_or(DEFAULT_EVALUATION_INTERVAL)
                    .max(MIN_EVALUATION_INTERVAL);
                let last = evaluated.get(&key).copied();
                // A group not evaluated yet is evaluated on this round: the ruler starts
                // evaluating as soon as there is somewhere to deliver.
                let due = last.is_none_or(|last| {
                    now.duration_since(last).unwrap_or(interval) >= interval
                });
                seen.insert(key.clone(), last.unwrap_or(now));
                if !due {
                    continue;
                }
                seen.insert(key, now);
                // The rules of ONE group are evaluated in the order the file lists them,
                // and what a recording rule records is part of what the rules after it
                // read — which is how Prometheus evaluates a group.
                for rule in &group.rules {
                    if evaluations >= MAX_EVALUATIONS_PER_ROUND
                        || records.len() >= MAX_RECORDS_PER_ROUND
                    {
                        break 'round;
                    }
                    evaluations += 1;
                    until_yield = until_yield.saturating_sub(1);
                    if until_yield == 0 {
                        until_yield = EVALUATIONS_BETWEEN_YIELDS;
                        // One evaluation is bounded by its own budget
                        // ([`promql::Budget`]); yielding between them is what lets a
                        // runtime that is serving requests — and this task's own
                        // cancellation — land inside a round rather than after it.
                        ::tokio::task::yield_now().await;
                    }
                    let failure = match evaluated_rule(&rule.expression, &snapshot, now) {
                        Evaluated::NotPromQl => continue,
                        Evaluated::Failed(level, detail) => Some((level, detail)),
                        Evaluated::Value(value) => match recorded_series(rule, &value, now) {
                            Ok(series) => {
                                for recording in series {
                                    if recorded.len() >= MAX_RECORDED_SERIES_PER_ROUND {
                                        break;
                                    }
                                    remember(&mut snapshot, &mut held, &recording);
                                    recorded.push(recording);
                                }
                                None
                            }
                            // The evaluation itself succeeded and what it would record is
                            // not a series set: that is a failure OF the rule, reported at
                            // the severity its own evaluation failure would carry.
                            Err(detail) => Some((WARNING_LEVEL, detail)),
                        },
                    };
                    let Some((level, detail)) = failure else {
                        continue;
                    };
                    let diagnostic = EvaluationDiagnostic {
                        level: level.to_string(),
                        workspace_id: workspace_id.clone(),
                        namespace: namespace.clone(),
                        rule_group: group.name.clone(),
                        rule: rule.name.clone(),
                        detail,
                    };
                    // The severity filter is applied HERE, so what reaches the group is
                    // only ever what the vended rules log carries.
                    if vended(&diagnostic.level) {
                        records.push(log_record(&diagnostic));
                    }
                }
            }
        }
        evaluated = seen;

        // What the recording rules recorded is INGESTED into the workspace, as it is in
        // Prometheus: those series are the workspace's own from here on, so a query reads
        // them and the next round evaluates against them.
        if !recorded.is_empty() {
            let mut store = state.lock();
            if let Some(workspace) = store
                .held_region_mut(&region)
                .and_then(|regional| regional.workspaces.get_mut(&workspace_id))
            {
                if let Err(refusal) = workspace.metrics.accept(&recorded, &configuration, now) {
                    ::tracing::warn!(
                        series = recorded.len(),
                        detail = %refusal.message(),
                        "the series this workspace's recording rules recorded could not be \
                         ingested"
                    );
                }
            }
        }

        if records.is_empty() {
            continue;
        }
        // The destination is a group of the ACCOUNT's — the configuration had to name one
        // that exists — so the delivery writes into the group CloudWatch Logs holds and
        // creates none: a group that has since been deleted loses the records, which is
        // what every vended-logs delivery does.
        let log_group = ::service_common::cloudwatch_logs::log_group_of_arn(&destination)
            .unwrap_or_default()
            .to_string();
        if log_group.is_empty() {
            continue;
        }
        if !::service_common::cloudwatch_logs::delivered_into_held_group_over(
            &callback,
            &region,
            &log_group,
            &log_stream_of(&workspace_id),
            &records,
        )
        .await
        {
            ::tracing::warn!(
                log_group = %log_group,
                records = records.len(),
                "these rule-evaluation diagnostics could not be delivered to CloudWatch Logs"
            );
        }
    }
}

/// What one rule evaluation came to.
#[derive(Debug)]
enum Evaluated {
    /// The expression is not PromQL at all, so there was no evaluation to report on: a
    /// rules file the service would have refused when it was stored.
    NotPromQl,
    /// The evaluation did not produce the rule's result, at the severity that failure
    /// carries and with the sentence saying why: the failure the evaluation itself reports
    /// ([`WARNING_LEVEL`] — the rule is configured and its evaluation ran), or this
    /// evaluator stating that it does not answer for an expression of that kind
    /// ([`ERROR_LEVEL`] — nothing evaluated the rule at all).
    Failed(&'static str, String),
    /// What the evaluation computed.
    Value(promql::QueryValue),
}

/// Evaluate `expression` against `snapshot`, as one rule evaluation.
///
/// An evaluation FAILS when it does not produce the rule's result, and both ways that
/// happens are reported as what they are:
///
/// * the evaluation itself failed ([`promql::QueryError::Evaluation`]) — a match group that
///   selects more than one series, which leaves a one-to-one vector match ambiguous. The
///   rule ran, so the diagnostic is a warning about that evaluation;
/// * this emulator's evaluator does not answer for the expression — a kind it does not
///   evaluate, one past the complexity it plans, or a budget it spent. NOTHING evaluated the
///   rule, so the diagnostic is an error: reporting it as a success would say the rule is
///   healthy when its result was never computed.
///
/// Text that is not PromQL is neither: there is no evaluation to report on.
fn evaluated_rule(
    expression: &str,
    snapshot: &[(BTreeMap<String, String>, crate::state::Sample)],
    at: SystemTime,
) -> Evaluated {
    let plan = match promql::plan(expression) {
        Ok(plan) => plan,
        Err(promql::QueryError::Parse(_)) => return Evaluated::NotPromQl,
        Err(refusal) => return Evaluated::Failed(ERROR_LEVEL, not_evaluated(&refusal)),
    };
    match promql::evaluate(&plan, snapshot, at, &mut promql::Budget::for_one_query()) {
        Ok(value) => Evaluated::Value(value),
        Err(promql::QueryError::Evaluation(detail)) => {
            Evaluated::Failed(WARNING_LEVEL, detail)
        }
        Err(refusal) => Evaluated::Failed(ERROR_LEVEL, not_evaluated(&refusal)),
    }
}

/// What a rule's diagnostic says when this emulator's evaluator did not answer for the
/// expression: what was not evaluated, and that it is this emulator that does not evaluate
/// it — never a reason the rule's own author could act on, because there is none.
fn not_evaluated(refusal: &promql::QueryError) -> String {
    let detail = match refusal {
        promql::QueryError::Unsupported(kind) => {
            format!("this emulator does not evaluate {kind} expressions")
        }
        promql::QueryError::TooComplex(reason) => reason.to_string(),
        promql::QueryError::Exhausted => {
            "the evaluation spent the budget one query may spend".to_string()
        }
        // The two cases the caller answers itself.
        promql::QueryError::Parse(reason) | promql::QueryError::Evaluation(reason) => {
            reason.clone()
        }
    };
    format!("the rule was not evaluated: {detail}")
}

/// The series one rule evaluation RECORDS — what a recording rule's result is ingested as.
///
/// A recording rule "saves the result of a frequently needed expression as a new set of time
/// series": each element of the result becomes a series named by the rule's `record`,
/// carrying that element's own labels with the rule's own `labels` applied over them. A
/// SCALAR result records one series with no labels of its own, which is how Prometheus
/// converts a scalar rule result. An ALERTING rule records nothing: what it produces is
/// alerts.
///
/// `Err` is the failure OF the rule: two elements that would be recorded as the same series
/// leave the result ambiguous, so nothing of it is recorded — the sentence is the one
/// Prometheus states for it.
fn recorded_series(
    rule: &rules_file::Rule,
    value: &promql::QueryValue,
    at: SystemTime,
) -> Result<Vec<crate::state::TimeSeries>, String> {
    if rule.kind != rules_file::RuleKind::Recording {
        return Ok(Vec::new());
    }
    // The name a series is recorded under has to be a metric name; a rule stating none
    // records nothing.
    if !crate::state::is_metric_name(&rule.name) {
        return Ok(Vec::new());
    }
    let elements: Vec<(BTreeMap<String, String>, crate::state::Sample)> = match value {
        promql::QueryValue::Vector(elements) => elements
            .iter()
            .map(|element| (element.labels.clone(), element.sample))
            .collect(),
        promql::QueryValue::Scalar(sample) => vec![(BTreeMap::new(), *sample)],
    };
    let at_ms = crate::state::unix_millis(at);
    let mut recorded: Vec<crate::state::TimeSeries> = Vec::new();
    for (labels, sample) in elements {
        let mut labels: BTreeMap<String, String> = labels
            .into_iter()
            .filter(|(label, _)| label != crate::state::METRIC_NAME_LABEL)
            .collect();
        for (label, value) in &rule.labels {
            labels.insert(label.clone(), value.clone());
        }
        labels.insert(
            crate::state::METRIC_NAME_LABEL.to_string(),
            rule.name.clone(),
        );
        if recorded.iter().any(|held| held.labels == labels) {
            return Err(DUPLICATE_RECORDED_SERIES.to_string());
        }
        recorded.push(crate::state::TimeSeries {
            labels,
            samples: vec![crate::state::Sample {
                timestamp_ms: at_ms,
                value: sample.value,
            }],
        });
    }
    Ok(recorded)
}

/// The sentence Prometheus reports for a rule whose result would record one series twice.
const DUPLICATE_RECORDED_SERIES: &str =
    "vector contains metrics with the same labelset after applying rule labels";

/// Make `recording` part of what the rules AFTER it in the same round evaluate against: the
/// sample of the series it names, replacing the one that series carried.
///
/// `held` is where the snapshot holds each series, so the replacement is one lookup rather
/// than a scan — the snapshot grows as a round records, and a scan would make the round's
/// cost the product of the two.
fn remember(
    snapshot: &mut Vec<(BTreeMap<String, String>, crate::state::Sample)>,
    held: &mut BTreeMap<String, usize>,
    recording: &crate::state::TimeSeries,
) {
    let Some(sample) = recording.samples.last().copied() else {
        return;
    };
    let key = crate::state::series_key(&recording.labels);
    match held.get(&key).and_then(|at| snapshot.get_mut(*at)) {
        Some((_, carried)) => *carried = sample,
        None => {
            held.insert(key, snapshot.len());
            snapshot.push((recording.labels.clone(), sample));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: only the warning and error severities are vended into the configured group.
    /// The rows span the severities a log record carries.
    #[test]
    fn only_warning_and_error_records_are_vended() {
        for (level, expected) in [
            (WARNING_LEVEL, true),
            (ERROR_LEVEL, true),
            ("info", false),
            ("debug", false),
            ("", false),
        ] {
            let got = vended(level);
            assert_eq!(
                got, expected,
                "case {level:?}: expected vended {expected}, got {got}"
            );
        }
    }

    /// RULE: a diagnostic names the rule it is about — its name, its group, its namespace
    /// and the workspace — and says why the evaluation failed, so a reader of the group
    /// finds the failing rule by name.
    #[test]
    fn a_diagnostic_names_the_rule_and_the_failure() {
        let diagnostic = EvaluationDiagnostic {
            level: WARNING_LEVEL.to_string(),
            workspace_id: "ws-0123".to_string(),
            namespace: "rules".to_string(),
            rule_group: "one-to-one".to_string(),
            rule: "ambiguous:ratio".to_string(),
            detail: "found duplicate series for the match group".to_string(),
        };
        let record: ::serde_json::Value = ::serde_json::from_str(&log_record(&diagnostic))
            .expect("the record is a JSON document");
        for (member, expected) in [
            ("level", WARNING_LEVEL),
            ("workspace", "ws-0123"),
            ("rule_groups_namespace", "rules"),
            ("rule_group", "one-to-one"),
            ("name", "ambiguous:ratio"),
        ] {
            assert_eq!(
                record.get(member).and_then(::serde_json::Value::as_str),
                Some(expected),
                "case {member:?}: expected {expected:?}, got {record}"
            );
        }
        assert!(
            record
                .get("err")
                .and_then(::serde_json::Value::as_str)
                .is_some_and(|detail| detail.contains("duplicate series")),
            "the record states why the evaluation failed, got {record}"
        );
    }

    /// RULE: a rule evaluation fails whenever it does not produce the rule's result — the
    /// evaluation's own failure over the samples held (an ambiguous one-to-one vector match)
    /// and an expression this evaluator does not answer for alike — while an expression it
    /// evaluates reports a value and text that is not PromQL reports nothing at all. The
    /// rows span all three outcomes.
    #[test]
    fn only_an_evaluation_that_produces_no_result_is_diagnosed() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let sample = crate::state::Sample {
            timestamp_ms: crate::state::unix_millis(at),
            value: 2.0,
        };
        // Two series of one metric, differing in one label: a match group of no labels at
        // all (`on ()`) selects both of them, on each side of the operation.
        let snapshot: Vec<(BTreeMap<String, String>, crate::state::Sample)> = ["a", "b"]
            .into_iter()
            .map(|instance| {
                let mut labels = BTreeMap::new();
                labels.insert(crate::state::METRIC_NAME_LABEL.to_string(), "up".to_string());
                labels.insert("instance".to_string(), instance.to_string());
                (labels, sample)
            })
            .collect();
        // (case, expression, the severity the diagnostic carries, when there is one)
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a one-to-one match whose group selects two series on each side",
                "up / on () up",
                Some(WARNING_LEVEL),
            ),
            (
                "the same match on the labels that distinguish the series",
                "up / up",
                None,
            ),
            ("a selector", "up", None),
            ("a scalar", "1", None),
            ("an aggregation", "sum(up)", None),
            ("a constant vector", "vector(3)", None),
            // PromQL this evaluator does not answer for: nothing evaluated the rule, which
            // is the error its diagnostic reports.
            ("a function call", "rate(up[5m])", Some(ERROR_LEVEL)),
            ("a range selector", "up[5m]", Some(ERROR_LEVEL)),
            (
                "a many-to-one match",
                "up / on (job) group_left () up",
                Some(ERROR_LEVEL),
            ),
        ];
        for (case, expression, expected) in rows {
            let evaluation = evaluated_rule(expression, &snapshot, at);
            let level = match &evaluation {
                Evaluated::Failed(level, _) => Some(*level),
                _ => None,
            };
            assert_eq!(
                level, *expected,
                "case {case:?}: expected the diagnostic {expected:?}, got {evaluation:?}"
            );
        }

        // Text that is not PromQL is no evaluation at all, so nothing is reported for it.
        let unparsed = evaluated_rule("up /", &snapshot, at);
        assert!(
            matches!(unparsed, Evaluated::NotPromQl),
            "case \"an expression that does not parse\": expected no evaluation, got {unparsed:?}"
        );
    }

    /// RULE: a RECORDING rule's result is recorded as the series its `record` names — one
    /// per element, carrying that element's labels with the rule's own `labels` over them —
    /// while an alerting rule records nothing, and a result that would record one series
    /// twice is the rule's own failure. The rows span the shapes a result takes and both
    /// kinds of rule.
    #[test]
    fn a_recording_rule_records_the_series_it_names() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let sample = crate::state::Sample {
            timestamp_ms: crate::state::unix_millis(at),
            value: 7.0,
        };
        let element = |instance: &str| {
            let mut labels = BTreeMap::new();
            labels.insert(
                crate::state::METRIC_NAME_LABEL.to_string(),
                "up".to_string(),
            );
            labels.insert("instance".to_string(), instance.to_string());
            promql::VectorSample { labels, sample }
        };
        let recording = |name: &str, labels: &[(&str, &str)]| rules_file::Rule {
            name: name.to_string(),
            kind: rules_file::RuleKind::Recording,
            expression: "up".to_string(),
            labels: labels
                .iter()
                .map(|(label, value)| ((*label).to_string(), (*value).to_string()))
                .collect(),
        };

        // A vector result records one series per element, renamed and relabelled.
        let recorded = recorded_series(
            &recording("job:up", &[("tier", "one")]),
            &promql::QueryValue::Vector(vec![element("a"), element("b")]),
            at,
        )
        .expect("the two elements record two distinct series");
        assert_eq!(
            recorded
                .iter()
                .map(|series| series.labels.clone())
                .collect::<Vec<_>>(),
            vec![
                BTreeMap::from([
                    (
                        crate::state::METRIC_NAME_LABEL.to_string(),
                        "job:up".to_string()
                    ),
                    ("instance".to_string(), "a".to_string()),
                    ("tier".to_string(), "one".to_string()),
                ]),
                BTreeMap::from([
                    (
                        crate::state::METRIC_NAME_LABEL.to_string(),
                        "job:up".to_string()
                    ),
                    ("instance".to_string(), "b".to_string()),
                    ("tier".to_string(), "one".to_string()),
                ]),
            ],
            "each element records the rule's series with its own labels, got {recorded:?}"
        );

        // A scalar result records ONE series carrying only the rule's labels.
        let scalar = recorded_series(
            &recording("constant", &[("side", "left")]),
            &promql::QueryValue::Scalar(sample),
            at,
        )
        .expect("a scalar records one series");
        assert_eq!(
            scalar.first().map(|series| series.labels.clone()),
            Some(BTreeMap::from([
                (
                    crate::state::METRIC_NAME_LABEL.to_string(),
                    "constant".to_string()
                ),
                ("side".to_string(), "left".to_string()),
            ])),
            "a scalar records the rule's own series, got {scalar:?}"
        );

        // An alerting rule records nothing at all.
        let mut alerting = recording("Down", &[]);
        alerting.kind = rules_file::RuleKind::Alerting;
        let alerts = recorded_series(
            &alerting,
            &promql::QueryValue::Vector(vec![element("a")]),
            at,
        )
        .expect("an alerting rule records nothing");
        assert!(
            alerts.is_empty(),
            "an alerting rule records no series, got {alerts:?}"
        );

        // Two elements that differ only in the label the rule's own labels overwrite would
        // record one series twice, which is the rule's failure.
        let ambiguous = recorded_series(
            &recording("job:up", &[("instance", "fixed")]),
            &promql::QueryValue::Vector(vec![element("a"), element("b")]),
            at,
        );
        assert_eq!(
            ambiguous.as_ref().err(),
            Some(&DUPLICATE_RECORDED_SERIES.to_string()),
            "a result that records one series twice is a failure, got {ambiguous:?}"
        );
    }
}
