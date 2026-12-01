// SPDX-License-Identifier: CC0-1.0

//! WHEN a finished configuration check run's rules were evaluated, driven over the wire.
//!
//! RULE under test: a record the clock brings to its terminal status reports what was
//! computed at ITS OWN due instant — the instant it stamps as its `EndTime` — so a
//! configuration check run's rule results, their `RuleStatusCounts` and the
//! `SubCheckResult`/`RuleResult` records the two listings page over are the evaluation of
//! the application as it stood when the run ended, and a change to that application that
//! only fell due AFTERWARDS never reaches them, however much later the first call that
//! observes the run is made. The same sequence of calls therefore yields the same stored
//! results whenever the caller first polls.
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint validation, the handler and the
//! response serialization all run exactly as they do in the emulator binary. Nothing
//! reaches into `crate::state` to place a record: every rule result under test is one a
//! `StartConfigurationChecks` call actually produced, and the configuration it judges is
//! one `RegisterApplication` and `UpdateApplicationSettings` actually left behind.
//!
//! The rows span what the rule generalises over — what the late change rewrites and which
//! of the catalogue's rules reads it: a credential naming one more tenant database (a
//! result whose metadata counts the databases), a credential naming the system database (a
//! result that flips from a warning to a pass), and a `DatabaseArn` naming a database the
//! application holds no credentials for (one that flips from a pass to a warning). Each row
//! is driven twice, once with the run first observed at its own instant and once with it
//! first observed only after the later change was due as well, and the two must agree.
//!
//! Nothing here waits for a fixed time: every wait looks again for the CONDITION until it
//! holds or a generous deadline passes.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    ConfigurationRule, CONFIGURATION_CHECK_CATALOGUE, RULE_RESULT_STATUS_FAILED,
    RULE_RESULT_STATUS_INFO, RULE_RESULT_STATUS_PASSED, RULE_RESULT_STATUS_UNKNOWN,
    RULE_RESULT_STATUS_WARNING,
};

use crate::application_lifecycle::{valid_registration, Emulator, REGION};
use crate::configuration_checks::{field, read_record, started, string_field};
use crate::resource_tags::database_arn;

/// How long a poll for a change the clock owes may go on before the case fails. Generous
/// on purpose: nothing in the emulator sleeps, so every wait below looks again for the
/// CONDITION and this only stops a broken build polling forever. It pins nothing about how
/// fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The `ApplicationStatus` a registration whose discovery succeeded settles in.
const ACTIVATED: &str = "ACTIVATED";

/// `OperationStatus$INPROGRESS` and `OperationStatus$SUCCESS`, as the model spells them.
const INPROGRESS: &str = "INPROGRESS";
const SUCCESS: &str = "SUCCESS";

/// The `RuleStatusCounts` member each `RuleResultStatus` is counted in, which is what the
/// model documents the structure's members as
/// (`smithy_query(query="shape", shape="RuleStatusCounts")`).
const COUNT_MEMBERS: &[(&str, &str)] = &[
    ("Passed", RULE_RESULT_STATUS_PASSED),
    ("Failed", RULE_RESULT_STATUS_FAILED),
    ("Warning", RULE_RESULT_STATUS_WARNING),
    ("Info", RULE_RESULT_STATUS_INFO),
    ("Unknown", RULE_RESULT_STATUS_UNKNOWN),
];

/// What one rule reported: the `RuleResultStatus` and the `RuleResultMetadata` of its
/// `RuleResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    status: String,
    metadata: BTreeMap<String, String>,
}

/// What one rule must report: the status, and the metadata entries that name what it
/// judged. Other entries of the same result are left to the rule's own suite
/// (`tests/all/configuration_check_rules.rs`); this row is about WHICH configuration was
/// judged.
struct Expected {
    status: &'static str,
    metadata: &'static [(&'static str, &'static str)],
}

/// One row: a change filed against the application INSIDE the span of a run that has not
/// finished yet, and the outcome the row's rule has for the configuration before and
/// after that change.
struct Case {
    label: &'static str,
    application_id: &'static str,
    /// The `UpdateApplicationSettings` members besides `ApplicationId`.
    update: Value,
    /// The rule whose outcome the change rewrites, which also decides the check the row
    /// runs ([`check_evaluating`]).
    rule: ConfigurationRule,
    /// What the rule reports for the configuration as it stood when the run was due to
    /// finish — the registration alone.
    frozen: Expected,
    /// What the same rule reports once the change has settled, proved by a SECOND run of
    /// the same check started afterwards: that is what makes the frozen outcome a frozen
    /// one rather than a configuration that never moved.
    updated: Expected,
}

/// The rows. Every row registers the harness's smallest HANA registration, which names ONE
/// credential for the tenant database `HDB`
/// (`crate::application_lifecycle::conditional_value`), so the configuration a run started
/// before the change judges is that one database.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "a credential for a second tenant database is added",
            application_id: "FROZEN-TENANT",
            update: json!({
                "CredentialsToAddOrUpdate": [{
                    "DatabaseName": "TNT1",
                    "CredentialType": "ADMIN",
                    "SecretId": "sap/tnt1/admin",
                }],
            }),
            rule: ConfigurationRule::HanaDatabaseRegistered,
            frozen: Expected {
                status: RULE_RESULT_STATUS_PASSED,
                metadata: &[("DatabaseCount", "1"), ("DatabaseNames", "HDB")],
            },
            updated: Expected {
                status: RULE_RESULT_STATUS_PASSED,
                metadata: &[("DatabaseCount", "2"), ("DatabaseNames", "HDB,TNT1")],
            },
        },
        Case {
            label: "a credential for the system database is added",
            application_id: "FROZEN-SYSTEMDB",
            update: json!({
                "CredentialsToAddOrUpdate": [{
                    "DatabaseName": "SYSTEMDB",
                    "CredentialType": "ADMIN",
                    "SecretId": "sap/systemdb/admin",
                }],
            }),
            rule: ConfigurationRule::SystemDatabaseRegistered,
            frozen: Expected {
                status: RULE_RESULT_STATUS_WARNING,
                metadata: &[("DatabaseCount", "1")],
            },
            updated: Expected {
                status: RULE_RESULT_STATUS_PASSED,
                metadata: &[("SystemDatabases", "SYSTEMDB")],
            },
        },
        Case {
            label: "the SAP HANA connection is replaced by a database with no credentials",
            application_id: "FROZEN-CONNECTION",
            update: json!({
                "DatabaseArn": database_arn(REGION, "FROZEN-CONNECTION-SOURCE", "TNT9"),
            }),
            rule: ConfigurationRule::DatabaseCredentialsPresent,
            frozen: Expected {
                status: RULE_RESULT_STATUS_PASSED,
                metadata: &[("DatabaseCount", "1")],
            },
            updated: Expected {
                status: RULE_RESULT_STATUS_WARNING,
                metadata: &[("DatabaseCount", "2"), ("DatabasesWithoutCredentials", "TNT9")],
            },
        },
    ]
}

/// When the case first OBSERVES the run it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstPoll {
    /// As soon as the run is due to finish, before the later change is filed at all.
    AtItsOwnInstant,
    /// Only once the later change has fallen due too, so nothing observed the run in
    /// between. This is the ordering the record has to be independent of.
    OnceTheLaterChangeIsDue,
}

/// The check whose catalogue entry evaluates `rule`, read off
/// `state::CONFIGURATION_CHECK_CATALOGUE` rather than named here, so a catalogue that
/// moves a rule to another check keeps these rows exercising it.
fn check_evaluating(rule: ConfigurationRule) -> &'static str {
    CONFIGURATION_CHECK_CATALOGUE
        .iter()
        .find(|entry| {
            entry
                .sub_checks
                .iter()
                .any(|sub_check| sub_check.rules.contains(&rule))
        })
        .map(|entry| entry.id)
        .unwrap_or_else(|| panic!("the catalogue evaluates {rule:?} in some check"))
}

/// Register the harness's smallest HANA application and look at `GetApplication` until it
/// reports `ACTIVATED`, so the run is started against a registration that has settled.
async fn register_and_activate(emulator: &Emulator, case: &str, application_id: &str) {
    let reply = emulator
        .send(
            "/register-application",
            valid_registration(application_id, "HANA"),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from RegisterApplication, got {reply:?}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = emulator
            .send(
                "/get-application",
                json!({"ApplicationId": application_id}),
            )
            .await;
        let status = read
            .member("Application")
            .and_then(|application| application.get("Status"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status == ACTIVATED {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {application_id} to reach {ACTIVATED}, last read {read:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Start ONE check against `application_id` and answer the `OperationId` of the run.
async fn start_one_check(
    emulator: &Emulator,
    case: &str,
    application_id: &str,
    check: &str,
) -> String {
    let reply = emulator
        .start_checks(json!({
            "ApplicationId": application_id,
            "ConfigurationCheckIds": [check],
        }))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from StartConfigurationChecks, got {reply:?}"
    );
    let operations = started(&reply);
    assert_eq!(
        operations.len(),
        1,
        "case {case:?}: expected exactly one started check, got {operations:?}"
    );
    let id = string_field(&operations[0], "Id");
    assert_eq!(
        string_field(&operations[0], "Status"),
        INPROGRESS,
        "case {case:?}: a started run is {INPROGRESS}, got {:?}",
        operations[0]
    );
    id
}

/// File the row's settings update and answer the `OperationId` of the record it filed.
async fn file_update(emulator: &Emulator, case: &Case) -> String {
    let mut body = case.update.clone();
    body.as_object_mut()
        .unwrap_or_else(|| panic!("case {:?}: the row's update is a JSON object", case.label))
        .insert("ApplicationId".to_string(), json!(case.application_id));
    let reply = emulator.send("/update-application-settings", body).await;
    assert_eq!(
        reply.status, 200,
        "case {:?}: expected 200 from UpdateApplicationSettings, got {reply:?}",
        case.label
    );
    let ids = reply
        .member("OperationIds")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        ids.len(),
        1,
        "case {:?}: an update files one operation record, got {ids:?}",
        case.label
    );
    ids[0].as_str().unwrap_or_default().to_string()
}

/// Look at `GetOperation` until the record `operation_id` names has left `INPROGRESS`,
/// which is the instant the settings it filed became the application's — and answer the
/// record it then reports.
async fn wait_until_operation_ends(emulator: &Emulator, case: &str, operation_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = emulator
            .send("/get-operation", json!({"OperationId": operation_id}))
            .await;
        let record = reply.member("Operation").cloned().unwrap_or(Value::Null);
        if string_field(&record, "Status") == SUCCESS {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected operation {operation_id} to reach {SUCCESS}, last read \
             {reply:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The instant a record reports in `member`, as the epoch seconds the wire carries.
fn ended_at(case: &str, record: &Value, member: &str) -> f64 {
    field(record, member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} on {record:?}"))
}

/// Look at `GetConfigurationCheckOperation` until the run `operation_id` names has left
/// `INPROGRESS`, and answer the record it then reports.
async fn wait_until_run_ends(emulator: &Emulator, case: &str, operation_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let record = read_record(&emulator.get_check(operation_id).await);
        if string_field(&record, "Status") != INPROGRESS {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected run {operation_id} to end, last read {record:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Let the span of a change already filed against the emulator under test pass WITHOUT
/// calling that emulator.
///
/// Every operation of this service materialises what the clock owes the WHOLE store, so a
/// call made to wait for one change materialises every other change that is due as well —
/// and this case is about what a run reports when nothing observed it until both changes
/// were due. The wait therefore polls a SECOND emulator, which has its own engine and its
/// own store but shares the host's clock: its registration is filed AFTER the change under
/// test and takes the same span to settle, so a registration that has settled there means
/// the change filed earlier is due here. Nothing sleeps for a fixed time; the loop looks
/// again until the condition holds.
async fn wait_out_the_span_elsewhere(case: &str) {
    let elsewhere = Emulator::new();
    register_and_activate(&elsewhere, case, "FROZEN-CLOCK").await;
}

/// Every `RuleResult` the run `operation_id` produced, keyed by the `Description` of the
/// rule that produced it — which is how a caller tells one rule's result from another's
/// ([`ConfigurationRule::description`]) — as the status and metadata this suite compares.
///
/// Read through the ONE reader the suites of this target share
/// (`crate::configuration_check_rules`), so this case and the rules' own case read a run's
/// results the same way: `ListSubCheckResults` for the run, then `ListSubCheckRuleResults`
/// for each sub-check result it reported.
async fn rule_outcomes(emulator: &Emulator, operation_id: &str) -> BTreeMap<String, Outcome> {
    emulator
        .rule_results_by_description(operation_id)
        .await
        .iter()
        .map(|(description, rule)| {
            let metadata = field(rule, "Metadata")
                .and_then(Value::as_object)
                .map(|entries| {
                    entries
                        .iter()
                        .map(|(key, value)| {
                            (key.clone(), value.as_str().unwrap_or_default().to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                description.clone(),
                Outcome {
                    status: string_field(rule, "Status"),
                    metadata,
                },
            )
        })
        .collect()
}

/// Assert `outcome` is what `expected` says: the status, and every metadata entry the row
/// names.
fn assert_outcome(case: &str, rule: ConfigurationRule, outcome: &Outcome, expected: &Expected) {
    assert_eq!(
        outcome.status, expected.status,
        "case {case:?}: expected {rule:?} to report {}, got {outcome:?}",
        expected.status
    );
    for (key, value) in expected.metadata {
        assert_eq!(
            outcome.metadata.get(*key).map(String::as_str),
            Some(*value),
            "case {case:?}: expected {rule:?} metadata {key}={value}, got {outcome:?}"
        );
    }
}

/// Assert the `RuleStatusCounts` of `record` are the tally of `outcomes`, per
/// `RuleResultStatus`.
fn assert_counts(case: &str, record: &Value, outcomes: &BTreeMap<String, Outcome>) {
    let counts = record
        .get("RuleStatusCounts")
        .cloned()
        .unwrap_or(Value::Null);
    for (member, status) in COUNT_MEMBERS {
        let expected = outcomes
            .values()
            .filter(|outcome| outcome.status == *status)
            .count() as i64;
        let reported = counts.get(member).and_then(Value::as_i64).unwrap_or(0);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected RuleStatusCounts${member} to count the {status} results \
             ({expected}), got {counts:?}"
        );
    }
}

/// Drive one row with one first-poll ordering, and answer what the run reported.
async fn drive(case: &Case, poll: FirstPoll) -> (Value, BTreeMap<String, Outcome>) {
    let label = format!("{} ({poll:?})", case.label);
    let emulator = Emulator::new();
    register_and_activate(&emulator, &label, case.application_id).await;
    let check = check_evaluating(case.rule);
    let run = start_one_check(&emulator, &label, case.application_id, check).await;

    let update = match poll {
        FirstPoll::AtItsOwnInstant => {
            // The run is observed as soon as it is due, and the change is filed only
            // afterwards.
            wait_until_run_ends(&emulator, &label, &run).await;
            let update = file_update(&emulator, case).await;
            wait_until_operation_ends(&emulator, &label, &update).await;
            update
        }
        FirstPoll::OnceTheLaterChangeIsDue => {
            // The change is filed while the run is still INPROGRESS, so it falls due
            // AFTER the run was due to finish — and nothing observes the run until both
            // instants have passed.
            let update = file_update(&emulator, case).await;
            wait_out_the_span_elsewhere(&label).await;
            update
        }
    };

    let record = read_record(&emulator.get_check(&run).await);
    assert_eq!(
        string_field(&record, "Status"),
        SUCCESS,
        "case {label:?}: a run whose rules ran ends in {SUCCESS}, got {record:?}"
    );
    assert!(
        record.get("EndTime").is_some_and(|end| !end.is_null()),
        "case {label:?}: a finished run reports the instant it ended, got {record:?}"
    );
    // The window this rule is about really existed: the change fell due STRICTLY LATER
    // than the run was due to finish, which the two records' own end instants state —
    // `Operation$EndTime` is the instant the work the update filed fell due. Asserted on
    // what the service recorded, so a slow host makes the case prove its premise or fail,
    // never pass while exercising nothing.
    if poll == FirstPoll::OnceTheLaterChangeIsDue {
        let ended = wait_until_operation_ends(&emulator, &label, &update).await;
        let update_ended = ended_at(&label, &ended, "EndTime");
        let run_ended = ended_at(&label, &record, "EndTime");
        assert!(
            update_ended > run_ended,
            "case {label:?}: the change must fall due after the run ended, got the update at \
             {update_ended} and the run at {run_ended}"
        );
    }
    let outcomes = rule_outcomes(&emulator, &run).await;
    assert_outcome(
        &label,
        case.rule,
        outcomes
            .get(case.rule.description())
            .unwrap_or_else(|| panic!("case {label:?}: the run reports {:?}", case.rule)),
        &case.frozen,
    );
    assert_counts(&label, &record, &outcomes);

    // The change really did reach the configuration: a SECOND run of the same check,
    // started once the change had settled, reports the UPDATED outcome for the same rule.
    // So the first run's results are the configuration of its own `EndTime` and not a
    // configuration that never moved.
    let later = start_one_check(&emulator, &label, case.application_id, check).await;
    wait_until_run_ends(&emulator, &label, &later).await;
    let later_outcomes = rule_outcomes(&emulator, &later).await;
    assert_outcome(
        &label,
        case.rule,
        later_outcomes
            .get(case.rule.description())
            .unwrap_or_else(|| panic!("case {label:?}: the later run reports {:?}", case.rule)),
        &case.updated,
    );

    (record, outcomes)
}

/// RULE: a finished configuration check run reports the evaluation of its rules against
/// the application as it stood at the instant the run was due to finish — the `EndTime` it
/// reports — so a change to that application falling due afterwards reaches neither its
/// rule results nor its `RuleStatusCounts`, and the same sequence of calls leaves the same
/// results whether the run was first observed at its own instant or only once the later
/// change was due as well.
#[tokio::test]
async fn a_run_reports_the_configuration_of_the_instant_it_ended() {
    for case in cases() {
        let (early_record, early) = drive(&case, FirstPoll::AtItsOwnInstant).await;
        let (late_record, late) = drive(&case, FirstPoll::OnceTheLaterChangeIsDue).await;
        assert_eq!(
            late, early,
            "case {:?}: the stored results of the same sequence of calls must not depend on \
             when the run was first polled, got {late:?} when first polled late and {early:?} \
             when first polled at its own instant",
            case.label
        );
        assert_eq!(
            late_record.get("RuleStatusCounts"),
            early_record.get("RuleStatusCounts"),
            "case {:?}: the counts of the same run must not depend on when it was first \
             polled, got {late_record:?} and {early_record:?}",
            case.label
        );
    }
}
