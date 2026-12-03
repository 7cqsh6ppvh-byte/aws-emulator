// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ARNs this service PROJECTS for a Map Run's child workflow
//! executions — driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: an ARN this API reports for a resource is the HANDLE that resource
//! answers for, so every ARN `ListExecutions(mapRunArn)` names a Map Run's children by
//! resolves — under the resource type of the workflow type the child ran as and the
//! identifier fields that type writes, carrying the `Map` state's label beside the state
//! machine's name — through every read of this API that takes such an ARN, and the state
//! machine the listing names for a child is the labeled ARN of the processor its Map Run
//! executed, which addresses that processor. A value that differs from a child's ARN in
//! its resource type or in HOW MANY identifier fields follow that type is not another
//! spelling of the child: it is the modelled `InvalidArn` when the resource portion is not
//! the path the type it names writes, and the operation's own "does not exist" when it is
//! a well-formed ARN of this service that names no stored execution.
//!
//! The table spans what the rule generalises over: the `ExecutionType` the processor runs
//! its children as (EXPRESS, STANDARD, and none at all, which leaves them to the parent
//! state machine's own type), whether the `Map` state declares a `Label` or the service
//! generates one, and how many items the state fans out over.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `string`, `error_code`,
//! `map_run_label`, `is_generated_label`) is the one `state_machine_lifecycle` builds, the
//! Map Run reader is `map_run_child_state_machine`'s and the refusal's `message` is
//! `identity_policy_authorization`'s; `tests/all/main.rs` picks this file up, so each is
//! reached through `crate::<suite>`.

use serde_json::{json, Value};

use crate::identity_policy_authorization::message;
use crate::map_run_child_state_machine::map_runs_once_settled;
use crate::state_machine_lifecycle::{
    create_machine, error_code, is_generated_label, map_run_label, start_execution, string,
    Emulator, ACCOUNT, REGION,
};

/// The resource type an EXPRESS workflow execution's ARN names, and the one a STANDARD
/// execution's names. Both are the types this service MINTS its execution ARNs under, and
/// each writes its own number of identifier fields ([`identifier_fields`]).
const EXPRESS_RESOURCE: &str = "express";
/// See [`EXPRESS_RESOURCE`].
const EXECUTION_RESOURCE: &str = "execution";

/// The error codes a read answers an ARN with: the modelled `InvalidArn` ("The provided
/// Amazon Resource Name (ARN) is not valid") for a value that is not an ARN of this
/// service, and the modelled `ExecutionDoesNotExist` for a well-formed one that names no
/// stored execution. Both are declared `@error("client")` `@httpError(400)` by every read
/// below (`smithy_query(query="operation",operation="DescribeExecution")`).
const INVALID_ARN: &str = "InvalidArn";
/// See [`INVALID_ARN`].
const EXECUTION_DOES_NOT_EXIST: &str = "ExecutionDoesNotExist";

/// How many identifier fields follow `<stateMachineName>/<label>` in a child's ARN:
/// `express:<machine>/<label>:<name>:<id>` writes the execution's name and the run's own
/// id, and `execution:<machine>/<label>:<name>` writes its name alone.
fn identifier_fields(express: bool) -> usize {
    if express {
        2
    } else {
        1
    }
}

/// Every read of this API that addresses an execution by its ARN and reports on that one
/// execution: each must resolve a child's ARN to the same record and refuse a value that
/// is not one in the same way.
const READS: [&str; 3] = [
    "DescribeExecution",
    "DescribeStateMachineForExecution",
    "ListMapRuns",
];

/// What the modelled `InvalidArn` says about a resource portion that is not the path the
/// resource type it names writes: the diagnosis, then the ARN the request sent, whole.
fn resource_path_not_valid(arn: &str) -> String {
    format!("Invalid Arn: 'Resource path not valid: {arn}'")
}

/// What the modelled `InvalidArn` says about an ARN whose resource type is not one the
/// read accepts: the type the ARN itself names.
fn resource_type_not_valid(resource: &str) -> String {
    format!("Invalid Arn: 'Resource type not valid in this context: {resource}'")
}

/// What the modelled `ExecutionDoesNotExist` says: the ARN the request addressed.
fn execution_does_not_exist(arn: &str) -> String {
    format!("Execution Does Not Exist: '{arn}'")
}

/// One row: a parent state machine whose Distributed Map state fans out over `items`
/// items and runs its children as `execution_type`.
struct Row {
    case: &'static str,
    /// The `Label` the `Map` state declares, or `None` for a state whose label the
    /// service generates.
    label: Option<&'static str>,
    /// The `ExecutionType` the `ProcessorConfig` names, or `None` to leave the children
    /// to the parent state machine's own type (every parent here is created STANDARD).
    execution_type: Option<&'static str>,
    /// Whether the children therefore run as EXPRESS workflow executions, which is what
    /// the resource type and the field count of their ARNs are read from.
    express_children: bool,
    items: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "EXPRESS children of a Map state declaring a Label",
            label: Some("fanout"),
            execution_type: Some("EXPRESS"),
            express_children: true,
            items: 2,
        },
        Row {
            case: "STANDARD children of a Map state whose label is generated",
            label: None,
            execution_type: Some("STANDARD"),
            express_children: false,
            items: 3,
        },
        Row {
            case: "children of a processor naming no ExecutionType",
            label: Some("plain"),
            execution_type: None,
            express_children: false,
            items: 1,
        },
    ]
}

/// The state list every row's `ItemProcessor` runs, which is the state machine the Map Run
/// executes and what `DescribeStateMachine` reports for the labeled ARN.
fn processor_states() -> Value {
    json!({ "StartAt": "P", "States": { "P": { "Type": "Pass", "End": true } } })
}

/// The state list a definition document declares: where it starts and the states
/// themselves.
///
/// What a labeled ARN's definition is read by here, rather than the whole document: that
/// the state list is the `ItemProcessor`'s own is the rule this suite is about, and WHICH
/// of the processor's other members the report carries beside it is
/// `map_run_child_state_machine`'s.
fn state_list(document: &Value) -> (Option<Value>, Option<Value>) {
    (
        document.get("StartAt").cloned(),
        document.get("States").cloned(),
    )
}

/// `row`'s parent definition: one top-level Distributed Map state over `row.items` literal
/// items, with the `Label` and the `ExecutionType` the row declares.
fn definition(row: &Row) -> String {
    let mut processor = processor_states();
    let mut config = json!({ "Mode": "DISTRIBUTED" });
    if let Some(execution_type) = row.execution_type {
        config["ExecutionType"] = json!(execution_type);
    }
    processor["ProcessorConfig"] = config;
    let mut state = json!({
        "Type": "Map",
        "Items": (1..=row.items).collect::<Vec<usize>>(),
        "ItemProcessor": processor,
        "End": true,
    });
    if let Some(label) = row.label {
        state["Label"] = json!(label);
    }
    json!({ "StartAt": "M", "States": { "M": state } }).to_string()
}

/// One row, fanned out and settled: what the parent is called, the Map Run its execution
/// started, the `Map` state's label and the children `ListExecutions` names for that run.
struct Fanned {
    name: String,
    machine: String,
    map_run_arn: String,
    label: String,
    children: Vec<Value>,
}

impl Fanned {
    /// The opening every child's ARN of `express`-ness carries: this service's ARN of the
    /// labeled resource, up to the identifier fields the resource type writes.
    fn opening(&self, express: bool) -> String {
        let resource = if express {
            EXPRESS_RESOURCE
        } else {
            EXECUTION_RESOURCE
        };
        format!(
            "arn:aws:states:{REGION}:{ACCOUNT}:{resource}:{}/{}:",
            self.name, self.label
        )
    }
}

/// Start one execution of every row, wait for each row's Map Run, and read the children it
/// started.
///
/// Every row is started before any is read, so each row's own wait finds the outcomes the
/// clock owed all of them.
async fn fan_out(emulator: &Emulator, prefix: &str, rows: &[Row]) -> Vec<Fanned> {
    let mut started = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = format!("{prefix}-{index}");
        let machine = create_machine(emulator, &name, &definition(row)).await;
        let execution = start_execution(emulator, &machine, "only", "{}").await;
        started.push((name, machine, execution));
    }

    let mut fanned = Vec::with_capacity(rows.len());
    for (row, (name, machine, execution)) in rows.iter().zip(&started) {
        let case = row.case;
        let runs = map_runs_once_settled(emulator, case, execution, 1).await;
        let map_run_arn = string(&runs[0], "mapRunArn");
        let label = map_run_label(case, &map_run_arn);
        // The label is the `Map` state's own identity: the `Label` it declared, and the
        // generated identifier for a state that declared none.
        match row.label {
            Some(declared) => assert_eq!(
                label, declared,
                "case {case:?}: the label of a state declaring a Label is that Label, got \
                 {label:?}"
            ),
            None => assert!(
                is_generated_label(&label),
                "case {case:?}: expected a generated label for a state declaring none, got \
                 {label:?}"
            ),
        }
        let listed = emulator
            .ok("ListExecutions", &json!({ "mapRunArn": &map_run_arn }))
            .await;
        let children = listed
            .get("executions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected an executions array in {listed:?}"));
        assert_eq!(
            children.len(),
            row.items,
            "case {case:?}: expected one child workflow execution per item, got {listed:?}"
        );
        fanned.push(Fanned {
            name: name.clone(),
            machine: machine.clone(),
            map_run_arn,
            label,
            children,
        });
    }
    fanned
}

/// The identifier fields `child_arn` writes after `opening`.
fn identifiers(case: &str, child_arn: &str, opening: &str) -> Vec<String> {
    child_arn
        .strip_prefix(opening)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a child ARN under {opening:?}, got {child_arn:?}")
        })
        .split(':')
        .map(str::to_string)
        .collect()
}

/// This service's ARN of the resource `resource` whose path is `path` followed by
/// `identifiers`, which is how every ARN below is written from parts rather than by
/// editing text.
fn arn_of(resource: &str, path: &str, identifiers: &[String]) -> String {
    let mut written = format!("arn:aws:states:{REGION}:{ACCOUNT}:{resource}:{path}");
    for identifier in identifiers {
        written.push(':');
        written.push_str(identifier);
    }
    written
}

// ---------------------------------------------------------------------------
// The ARN the listing names is the handle the child answers for
// ---------------------------------------------------------------------------

/// Every child workflow execution a Map Run started answers for itself under exactly the
/// `executionArn` the listing named it by, through every read that takes one, and the
/// `stateMachineArn` the listing names for it addresses the processor the run executed.
#[tokio::test]
async fn a_listed_child_answers_under_the_arn_the_listing_named() {
    let emulator = Emulator::new();
    let rows = rows();
    let fanned = fan_out(&emulator, "child-handle", &rows).await;

    for (row, run) in rows.iter().zip(&fanned) {
        let case = row.case;
        // The state machine a child RAN is the `ItemProcessor` of the `Map` state, which
        // the state machine's own ARN with that state's label after it addresses.
        let executed = format!("{}/{}", run.machine, run.label);
        let opening = run.opening(row.express_children);
        let expected_fields = identifier_fields(row.express_children);

        for child in &run.children {
            assert_eq!(
                string(child, "stateMachineArn"),
                executed,
                "case {case:?}: a listed child names the state machine its Map Run \
                 executed, got {child:?}"
            );
            let arn = string(child, "executionArn");
            let written = identifiers(case, &arn, &opening);
            assert_eq!(
                written.len(),
                expected_fields,
                "case {case:?}: expected {expected_fields} identifier field(s) after \
                 {opening:?}, got {arn:?}"
            );
            assert!(
                written.iter().all(|field| !field.is_empty()),
                "case {case:?}: every identifier field of a child's ARN names something, \
                 got {arn:?}"
            );
            // The first of them is the execution's own name, which the listing reports
            // beside the ARN.
            assert_eq!(
                written[0],
                string(child, "name"),
                "case {case:?}: a child's ARN carries its own name, got {child:?}"
            );

            // Every read that takes an execution ARN resolves THAT ARN to THIS child:
            // "executions of an EXPRESS state machine aren't supported by
            // DescribeExecution unless a Map Run dispatched them", and each of these was.
            let described = emulator
                .ok("DescribeExecution", &json!({ "executionArn": &arn }))
                .await;
            assert_eq!(
                (
                    string(&described, "executionArn"),
                    described.get("stateMachineArn").and_then(Value::as_str),
                    described.get("mapRunArn").and_then(Value::as_str),
                ),
                (
                    arn.clone(),
                    Some(executed.as_str()),
                    Some(run.map_run_arn.as_str()),
                ),
                "case {case:?}: the describe of a child answers for the ARN it was listed \
                 as, got {described:?}"
            );
            // The configuration read reports the state machine the record belongs to
            // UNQUALIFIED and carries the `Map` state's identity in `label` beside it:
            // "mapRunArn [and label are] returned only if the executionArn is a child
            // workflow execution that was started by a Distributed Map state".
            let for_execution = emulator
                .ok(
                    "DescribeStateMachineForExecution",
                    &json!({ "executionArn": &arn }),
                )
                .await;
            assert_eq!(
                (
                    for_execution.get("stateMachineArn").and_then(Value::as_str),
                    for_execution.get("label").and_then(Value::as_str),
                    for_execution.get("mapRunArn").and_then(Value::as_str),
                    for_execution.get("name").and_then(Value::as_str),
                ),
                (
                    Some(run.machine.as_str()),
                    Some(run.label.as_str()),
                    Some(run.map_run_arn.as_str()),
                    Some(run.name.as_str()),
                ),
                "case {case:?}: the configuration read of a child names its state machine \
                 and the label of the Map state that started it, got {for_execution:?}"
            );
            // And the ARN is a handle the Map Run listing takes too: a child of these
            // rows started no Distributed Map of its own, so the answer is an empty page
            // rather than a refusal about the ARN.
            let runs = emulator
                .ok("ListMapRuns", &json!({ "executionArn": &arn }))
                .await;
            assert_eq!(
                runs.get("mapRuns").and_then(Value::as_array).map(Vec::len),
                Some(0),
                "case {case:?}: a child that started no Map Run of its own answers an \
                 empty page, got {runs:?}"
            );
        }

        // The state machine the listing named for every child is the processor the Map
        // Run executed: it addresses that processor's own state list, reports the label
        // the ARN carried, and reports the workflow type its children ran as — which is
        // the type their ARNs are minted under.
        let described = emulator
            .ok(
                "DescribeStateMachine",
                &json!({ "stateMachineArn": &executed }),
            )
            .await;
        let reported: Value = serde_json::from_str(&string(&described, "definition"))
            .unwrap_or_else(|error| {
                panic!("case {case:?}: expected a JSON definition, got {error} for {described:?}")
            });
        let expected_type = if row.express_children {
            "EXPRESS"
        } else {
            "STANDARD"
        };
        assert_eq!(
            (
                string(&described, "stateMachineArn"),
                described.get("label").and_then(Value::as_str),
                described.get("type").and_then(Value::as_str),
                state_list(&reported),
            ),
            (
                executed.clone(),
                Some(run.label.as_str()),
                Some(expected_type),
                state_list(&processor_states()),
            ),
            "case {case:?}: the ARN a child was listed under addresses the processor its \
             Map Run executed, got {described:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A value that is not that ARN is not that child
// ---------------------------------------------------------------------------

/// An ARN differing from a child's in its resource type or in how many identifier fields
/// follow that type resolves to no execution: the modelled `InvalidArn` when the resource
/// portion is not the path the type it names writes, and the operation's own
/// `ExecutionDoesNotExist` when it is well formed and names nothing.
///
/// Every value is built from the ARN the listing actually named, so each row differs from
/// a resolvable handle in exactly one way.
#[tokio::test]
async fn an_arn_that_is_not_a_child_s_resolves_to_no_execution() {
    let emulator = Emulator::new();
    let rows = rows();
    let fanned = fan_out(&emulator, "child-mutated", &rows).await;

    for (row, run) in rows.iter().zip(&fanned) {
        let case = row.case;
        let express = row.express_children;
        let (resource, other) = if express {
            (EXPRESS_RESOURCE, EXECUTION_RESOURCE)
        } else {
            (EXECUTION_RESOURCE, EXPRESS_RESOURCE)
        };
        let opening = run.opening(express);
        // One child of this row is enough to derive the values from: what the rows below
        // vary is the ARN, not which child it was derived from.
        let child = string(&run.children[0], "executionArn");
        let written = identifiers(case, &child, &opening);
        let labeled = format!("{}/{}", run.name, run.label);

        let mut shorter = written.clone();
        shorter.pop();
        let mut longer = written.clone();
        longer.push("one-field-too-many".to_string());
        let mut renamed = written.clone();
        let last = renamed.len() - 1;
        renamed[last] = format!("{}-not-this-one", written[last]);

        // (what the value differs from the child's ARN in, the value, the expected code,
        // the expected message where the row states one of its own)
        let mut cases: Vec<(&str, String, &str, Option<String>)> = vec![
            (
                // The resource types write different numbers of identifier fields, so the
                // other type's ARN over these fields is not a path that type writes.
                "the other workflow type's resource type",
                arn_of(other, &labeled, &written),
                INVALID_ARN,
                None,
            ),
            (
                "one identifier field too few",
                arn_of(resource, &labeled, &shorter),
                INVALID_ARN,
                None,
            ),
            (
                "one identifier field too many",
                arn_of(resource, &labeled, &longer),
                INVALID_ARN,
                None,
            ),
            (
                // A well-formed ARN of the same form naming no stored execution: the last
                // identifier field is part of the child's identity, not decoration.
                "another value in the last identifier field",
                arn_of(resource, &labeled, &renamed),
                EXECUTION_DOES_NOT_EXIST,
                None,
            ),
        ];
        // The label segment dropped: an `express` ARN carrying no label names a run of
        // the state machine itself, which no execution read of this API serves, so its
        // resource TYPE is what is wrong with it; an `execution` ARN naming the state
        // machine itself is a well-formed ARN that answers for no stored execution.
        let unlabeled = arn_of(resource, &run.name, &written);
        cases.push(if express {
            (
                "the Map state's label dropped",
                unlabeled,
                INVALID_ARN,
                Some(resource_type_not_valid(EXPRESS_RESOURCE)),
            )
        } else {
            (
                "the Map state's label dropped",
                unlabeled,
                EXECUTION_DOES_NOT_EXIST,
                None,
            )
        });

        for (differs, value, code, stated_by_the_row) in &cases {
            // A row that states no message of its own expects the one its CODE words for
            // the value submitted.
            let expected = stated_by_the_row.clone().unwrap_or_else(|| match *code {
                INVALID_ARN => resource_path_not_valid(value),
                _ => execution_does_not_exist(value),
            });
            for operation in READS {
                let (status, body) = emulator
                    .call(operation, &json!({ "executionArn": value }))
                    .await;
                let answered = error_code(&body);
                let stated = message(&body);
                assert_eq!(
                    (status, answered.as_str(), stated.as_str()),
                    (400, *code, expected.as_str()),
                    "case {case:?} with {differs:?} on {operation}: expected 400 {code} \
                     {expected:?}, got {status} {answered} with body {body:?}"
                );
            }
        }

        // The control: the child's own ARN, which every value above differs from in one
        // way, still resolves — to the child THIS Map Run dispatched.
        for operation in READS {
            let answered = emulator
                .ok(operation, &json!({ "executionArn": &child }))
                .await;
            let names_the_run = match operation {
                // The Map Run listing answers a page FOR the execution rather than a
                // record of it, and a child of these rows started no Map Run of its own.
                "ListMapRuns" => answered
                    .get("mapRuns")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty),
                // Both record reads name the Map Run that dispatched the child.
                _ => {
                    answered.get("mapRunArn").and_then(Value::as_str)
                        == Some(run.map_run_arn.as_str())
                }
            };
            assert!(
                names_the_run,
                "case {case:?} on {operation}: the child's own ARN still resolves to the \
                 child its Map Run dispatched, got {answered:?}"
            );
        }
    }
}
