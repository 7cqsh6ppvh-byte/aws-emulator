// SPDX-License-Identifier: CC0-1.0

//! What `ListExecutions` reports when the `stateMachineArn` it is scoped by is QUALIFIED
//! — a version ARN or an alias ARN — driven over this service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`) through the
//! production `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. a listing scoped to a qualified ARN reports the executions ATTRIBUTED to that
//!    reference — the ones started through it — and the attribution is the execution's
//!    own, so it outlives the version or alias: deleting the version or the alias leaves
//!    its executions listed under its ARN, and a reference nothing was ever started
//!    through answers an empty page (HTTP 200) rather than a refusal;
//! 2. "If you provide a stateMachineArn and a PENDING_REDRIVE statusFilter, the API
//!    returns a validation exception": that status belongs to a Map Run's child workflow
//!    executions, so it cannot be asked for beside a state machine ARN — whatever form
//!    that ARN takes.
//!
//! The rows differ along what the rules generalise over: the KIND of reference (a
//! version, an alias routing to it), whether it still exists, whether anything was
//! started through it, and — for rule 2 — the form of the state machine ARN the filter
//! was asked for beside.
//!
//! The harness (`Emulator`, `create_machine`, `string`, `error_code`) is the one
//! `state_machine_lifecycle` builds; `tests/all/main.rs` is this binary's crate root, so
//! it is reached through `crate::state_machine_lifecycle`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, HELLO_DEFINITION,
};

/// How long a poll below waits for an outcome the clock owes: generous beside the span
/// this service settles an execution in, because what the poll waits for is the
/// CONDITION and not an elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll waits between two looks.
const INTERVAL: Duration = Duration::from_millis(250);

/// Poll `DescribeExecution` until `execution` leaves `RUNNING`, answering the status it
/// settled on — a status the clock can no longer move, which is what a filter can be
/// compared against.
async fn settled_status(emulator: &Emulator, case: &str, execution: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emulator
            .ok("DescribeExecution", &json!({ "executionArn": execution }))
            .await;
        let status = string(&described, "status");
        if status != "RUNNING" {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the execution to reach a terminal status, got {described:?}"
        );
        std::thread::sleep(INTERVAL);
    }
}

/// The names of the executions `ListExecutions` reports for `arn`, with the status it
/// reports each under.
async fn listed(emulator: &Emulator, case: &str, arn: &str) -> Vec<String> {
    let answered = emulator
        .ok("ListExecutions", &json!({ "stateMachineArn": arn }))
        .await;
    let executions = answered
        .get("executions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: executions is a required member, got {answered:?}"));
    executions
        .iter()
        .filter_map(|execution| execution.get("name").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Start an execution of `arn` named `name`, answering its ARN.
async fn start(emulator: &Emulator, arn: &str, name: &str) -> String {
    let started = emulator
        .ok(
            "StartExecution",
            &json!({ "stateMachineArn": arn, "name": name, "input": "{}" }),
        )
        .await;
    string(&started, "executionArn")
}

/// An execution started through a version or an alias stays listed under that ARN after
/// the version or the alias is deleted: the attribution belongs to the execution.
#[tokio::test]
async fn executions_stay_listed_by_the_reference_they_were_started_through() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "listed-by-reference", HELLO_DEFINITION).await;
    let published = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": &machine }),
        )
        .await;
    let version = string(&published, "stateMachineVersionArn");
    let created = emulator
        .ok(
            "CreateStateMachineAlias",
            &json!({
                "name": "live",
                "routingConfiguration": [
                    { "stateMachineVersionArn": &version, "weight": 100 },
                ],
            }),
        )
        .await;
    let alias = string(&created, "stateMachineAliasArn");

    // One execution through each reference, so each listing has its own row to report —
    // and one through the state machine itself, which neither reference may claim.
    start(&emulator, &machine, "through-the-machine").await;
    start(&emulator, &version, "through-the-version").await;
    start(&emulator, &alias, "through-the-alias").await;

    // (case, the ARN the listing is scoped by, the executions it must report)
    let before: Vec<(&str, &String, Vec<&str>)> = vec![
        (
            "the state machine itself",
            &machine,
            vec![
                "through-the-alias",
                "through-the-version",
                "through-the-machine",
            ],
        ),
        ("the version", &version, vec!["through-the-alias", "through-the-version"]),
        ("the alias", &alias, vec!["through-the-alias"]),
    ];
    for (case, arn, expected) in &before {
        let mut names = listed(&emulator, case, arn).await;
        names.sort();
        let mut want: Vec<String> = expected.iter().map(|name| (*name).to_string()).collect();
        want.sort();
        assert_eq!(
            names, want,
            "case {case:?}: expected the executions attributed to it, got {names:?}"
        );
    }

    // The references are deleted, and what each listed is still listed under its ARN:
    // "Deleting a state machine version won't terminate its in-progress executions", and
    // the executions it ran are attributed to it whether or not it is still there.
    emulator
        .ok(
            "DeleteStateMachineAlias",
            &json!({ "stateMachineAliasArn": &alias }),
        )
        .await;
    emulator
        .ok(
            "DeleteStateMachineVersion",
            &json!({ "stateMachineVersionArn": &version }),
        )
        .await;
    for (case, arn, expected) in &before {
        let label = format!("{case} after the delete");
        let mut names = listed(&emulator, &label, arn).await;
        names.sort();
        let mut want: Vec<String> = expected.iter().map(|name| (*name).to_string()).collect();
        want.sort();
        assert_eq!(
            names, want,
            "case {label:?}: expected the same executions after the delete, got {names:?}"
        );
    }
}

/// A reference nothing was ever started through answers an EMPTY page: a version number
/// never published and an alias name nothing was created under each report no execution
/// rather than refusing the call.
#[tokio::test]
async fn a_reference_nothing_ran_through_answers_an_empty_page() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "empty-reference", HELLO_DEFINITION).await;
    // An execution of the state machine itself, so an empty page is the SCOPE answering
    // for nothing rather than the state machine having nothing to report.
    start(&emulator, &machine, "through-the-machine").await;

    // The rows differ along the kind of qualifier and along how far it is from one that
    // exists: a version number nothing published, a much larger one, and alias names
    // nothing was created under.
    for (case, qualifier) in [
        ("a version number never published", "999"),
        ("a far larger version number", "4294967295"),
        ("an alias name nothing was created under", "live"),
        ("another alias name", "blue-green"),
    ] {
        let arn = format!("{machine}:{qualifier}");
        let names = listed(&emulator, case, &arn).await;
        assert!(
            names.is_empty(),
            "case {case:?}: expected an empty page, got {names:?}"
        );
    }
}

/// `PENDING_REDRIVE` cannot be asked for beside a state machine ARN, whatever form that
/// ARN takes — and the other statuses still filter the listing.
#[tokio::test]
async fn pending_redrive_cannot_be_asked_for_beside_a_state_machine_arn() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "pending-redrive-filter", HELLO_DEFINITION).await;
    let published = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": &machine }),
        )
        .await;
    let version = string(&published, "stateMachineVersionArn");
    let execution = start(&emulator, &machine, "filtered").await;

    // RECORDED text, spelled out here rather than imported from the handler, so a
    // reworded constant fails as well as a varying one.
    let expected = "StatusFilter of PENDING_REDRIVE cannot be applied to ListExecutions call with \
                    StateMachine ARN";
    // The rows differ along the FORM of the state machine ARN: the refusal is about the
    // pair of members, so it holds for an unqualified ARN, a version ARN, and one that
    // resolves to nothing at all.
    for (case, arn) in [
        ("the state machine itself", machine.clone()),
        ("a version of it", version.clone()),
        ("a version number never published", format!("{machine}:999")),
    ] {
        let (status, body) = emulator
            .call(
                "ListExecutions",
                &json!({ "stateMachineArn": &arn, "statusFilter": "PENDING_REDRIVE" }),
            )
            .await;
        let code = error_code(&body);
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "ValidationException", Some(expected)),
            "case {case:?}: expected 400 ValidationException {expected:?}, got {status} {code} \
             with {body:?}"
        );
    }

    // The control: every other status is a filter the same listing SERVES, and it
    // selects by the status — the one the execution reports selects it, one it is not in
    // selects nothing. The status is read once the execution has settled, so the filter
    // is compared against a status the clock can no longer move.
    let settled = settled_status(&emulator, "the filtered execution", &execution).await;
    for (case, status_filter, rows) in [
        ("the status the execution reports", settled.as_str(), 1),
        ("a status nothing is in", "ABORTED", 0),
    ] {
        let answered = emulator
            .ok(
                "ListExecutions",
                &json!({ "stateMachineArn": &machine, "statusFilter": status_filter }),
            )
            .await;
        let found = answered
            .get("executions")
            .and_then(Value::as_array)
            .map(Vec::len);
        assert_eq!(
            found,
            Some(rows),
            "case {case:?}: expected {rows} execution(s) under {status_filter}, got {answered:?}"
        );
    }
}
