// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH state machine a Map Run and its child workflow executions
//! are reported under, driven over this service's own wire protocol.
//!
//! The rule under test: the state machine ARN a report names for a MAP RUN is the state
//! machine it EXECUTED — the `ItemProcessor` of the `Map` state the run came from, which the
//! state machine's own ARN with that state's label after it addresses — so `ListMapRuns`'
//! `mapRuns[].stateMachineArn` carries the label, and `DescribeStateMachine` on it describes
//! that processor. The state machine ARN a report names for a CHILD WORKFLOW EXECUTION the
//! run dispatched is the UNQUALIFIED ARN of the state machine whose execution entered the
//! `Map` state — the one value the children themselves read through `$$.StateMachine.Id` — so
//! `ListExecutions`' and `DescribeExecution`'s `stateMachineArn` and the children's own
//! context object all carry that one, and the label is reported elsewhere: in `mapRunArn`, in
//! the child executions' own ARNs and in the `label` member
//! (`tests/all/map_run_child_state_machine.rs` is the suite for what the label addresses).
//!
//! The table below spans what the rule generalises over: whether the Map state declares
//! a `Label`, which `ExecutionType` its processor runs children as, how many items it
//! fans out over, and where the state sits in the definition — at the top level, inside
//! a `Parallel` branch, and nested inside another Distributed Map (two Map Runs of one
//! execution, both of the same state machine).

use serde_json::{json, Value};

use crate::map_run_child_state_machine::map_runs_once_settled;
use crate::state_machine_lifecycle::{
    create_machine, is_generated_label, map_run_label, start_execution, string, Emulator, ACCOUNT,
    REGION,
};

/// The member every processor below writes `$$.StateMachine.Id` into, so each child
/// workflow execution's own output says which state machine it ran under.
const OBSERVED: &str = "machineId";

/// An `ItemProcessor` running DISTRIBUTED children that each record
/// `$$.StateMachine.Id`, as the `ExecutionType` named (`None` for a processor that names
/// none).
fn processor(execution_type: Option<&str>) -> String {
    let config = match execution_type {
        Some(execution_type) => {
            format!(r#"{{"Mode":"DISTRIBUTED","ExecutionType":"{execution_type}"}}"#)
        }
        None => r#"{"Mode":"DISTRIBUTED"}"#.to_string(),
    };
    format!(
        r#"{{"ProcessorConfig":{config},"StartAt":"P","States":{{"P":{{"Type":"Pass","Parameters":{{"{OBSERVED}.$":"$$.StateMachine.Id"}},"End":true}}}}}}"#
    )
}

/// The definition `DescribeStateMachine` reports for the processor every row below runs its
/// items on: [`processor`]'s own state list, with the `ProcessorConfig` that says how the
/// PARENT runs it dropped, and the insignificant whitespace between its tokens removed. One
/// constant serves every row, because the rows differ only in that dropped member.
const EXECUTED_DEFINITION: &str = r#"{"StartAt":"P","States":{"P":{"Type":"Pass","Parameters":{"machineId.$":"$$.StateMachine.Id"},"End":true}}}"#;

/// A top-level Distributed Map state over `items` literal items, with the `Label` it
/// declares (if any) and the `ExecutionType` its processor names (if any).
fn top_level(label: Option<&str>, execution_type: Option<&str>, items: usize) -> String {
    let declared = match label {
        Some(label) => format!(r#","Label":"{label}""#),
        None => String::new(),
    };
    let items: Vec<usize> = (1..=items).collect();
    format!(
        r#"{{"StartAt":"M","States":{{"M":{{"Type":"Map","Items":{},"ItemProcessor":{},"End":true{declared}}}}}}}"#,
        serde_json::to_string(&items).expect("the item list serializes"),
        processor(execution_type)
    )
}

/// One row: a parent definition, the labels its Distributed Map states carry in the
/// order they are entered, and how many items each run fans out over.
struct Row {
    case: &'static str,
    definition: String,
    /// The `Label` of each Map state that starts a Map Run, in entry order; `None` for a
    /// state that declares none, whose label the service generates.
    labels: &'static [Option<&'static str>],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a declared Label, EXPRESS children, two items",
            definition: top_level(Some("fanout"), Some("EXPRESS"), 2),
            labels: &[Some("fanout")],
        },
        Row {
            case: "no declared Label, STANDARD children, three items",
            definition: top_level(None, Some("STANDARD"), 3),
            labels: &[None],
        },
        Row {
            case: "a processor that names no ExecutionType, one item",
            definition: top_level(Some("plain"), None, 1),
            labels: &[Some("plain")],
        },
        Row {
            case: "a Distributed Map inside a Parallel branch",
            definition: format!(
                r#"{{"StartAt":"Fan","States":{{"Fan":{{"Type":"Parallel","Branches":[{{"StartAt":"InBranch","States":{{"InBranch":{{"Type":"Map","Items":[1,2],"Label":"in-branch","ItemProcessor":{},"End":true}}}}}}],"End":true}}}}}}"#,
                processor(Some("EXPRESS"))
            ),
            labels: &[Some("in-branch")],
        },
        Row {
            case: "a Distributed Map nested inside a Distributed Map",
            definition: format!(
                r#"{{"StartAt":"Outer","States":{{"Outer":{{"Type":"Map","Items":[1,2],"Label":"outer","ItemProcessor":{{"ProcessorConfig":{{"Mode":"DISTRIBUTED","ExecutionType":"STANDARD"}},"StartAt":"Inner","States":{{"Inner":{{"Type":"Map","Items":[1],"ItemProcessor":{},"End":true}}}}}},"End":true}}}}}}"#,
                processor(Some("EXPRESS"))
            ),
            labels: &[Some("outer"), None],
        },
    ]
}

/// Every `machineId` any item of `value` recorded, however deeply the Map states nested
/// their results.
fn observed_machine_ids(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                match member.as_str() {
                    Some(observed) if name == OBSERVED => found.push(observed.to_string()),
                    _ => observed_machine_ids(member, found),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                observed_machine_ids(item, found);
            }
        }
        _ => {}
    }
}

/// The child workflow executions of `map_run_arn`, which fit in one page for every row
/// here.
async fn children(emulator: &Emulator, case: &str, map_run_arn: &str) -> Vec<Value> {
    let listed = emulator
        .ok("ListExecutions", &json!({ "mapRunArn": map_run_arn }))
        .await;
    let children = listed
        .get("executions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an executions array in {listed:?}"));
    assert!(
        !children.is_empty(),
        "case {case:?}: expected the Map Run {map_run_arn} to have started children, got \
         {listed:?}"
    );
    children
}

/// A Map Run names the state machine it executed — its `Map` state's processor, addressed by
/// the labeled ARN — and the child workflow executions it dispatched name the state machine
/// whose execution entered that state, through the listing, through the describe and through
/// the `$$.StateMachine.Id` each child itself recorded.
#[tokio::test]
async fn a_map_run_names_the_processor_it_executed_and_its_children_the_state_machine() {
    let emulator = Emulator::new();
    let rows = rows();

    // Every row is started first and read afterwards, so each row's own wait finds the
    // outcomes the clock owed all of them.
    let mut started = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = format!("executed-machine-{index}");
        let machine = create_machine(&emulator, &name, &row.definition).await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;
        started.push((name, machine, execution));
    }

    for (row, (name, machine, execution)) in rows.iter().zip(&started) {
        let case = row.case;
        let listed = map_runs_once_settled(&emulator, case, execution, row.labels.len()).await;

        // The ARN every child workflow execution of this execution names is the state
        // machine's own, which is the ARN `CreateStateMachine` answered and the ARN whose
        // resource field is the state machine's name alone.
        let expected = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}");
        assert_eq!(
            machine, &expected,
            "case {case:?}: the created state machine's own ARN, got {machine:?}"
        );
        let mut labels: Vec<String> = Vec::new();
        for map_run in &listed {
            assert_eq!(
                string(map_run, "executionArn"),
                *execution,
                "case {case:?}: a Map Run names the execution that started it, got \
                 {map_run:?}"
            );
            // The label the children's reports do NOT carry is carried by the Map Run's
            // own ARN, after the state machine's name...
            let map_run_arn = string(map_run, "mapRunArn");
            let label = map_run_label(case, &map_run_arn);
            assert!(
                map_run_arn
                    .starts_with(&format!(
                        "arn:aws:states:{REGION}:{ACCOUNT}:mapRun:{name}/{label}:"
                    )),
                "case {case:?}: expected the label inside the Map Run ARN, got \
                 {map_run_arn:?}"
            );
            // ... and by the state machine the Map Run reports having EXECUTED, which is
            // that processor.
            assert_eq!(
                string(map_run, "stateMachineArn"),
                format!("{expected}/{label}"),
                "case {case:?}: a Map Run names the processor it executed, got {map_run:?}"
            );
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        assert_eq!(
            labels.len(),
            row.labels.len(),
            "case {case:?}: expected {} labelled Map state(s), got {labels:?}",
            row.labels.len()
        );
        for (declared, label) in row.labels.iter().zip(&labels) {
            match declared {
                Some(declared) => assert_eq!(
                    label, declared,
                    "case {case:?}: the label of a state that declares one is that \
                     Label, got {label:?}"
                ),
                None => assert!(
                    is_generated_label(label),
                    "case {case:?}: expected a generated label for a state that declares \
                     none, got {label:?}"
                ),
            }
        }

        // The children of every Map Run agree with it, through both reads and through
        // what each of them recorded for itself.
        let mut recorded: Vec<String> = Vec::new();
        for map_run in &listed {
            let map_run_arn = string(map_run, "mapRunArn");
            for child in &children(&emulator, case, &map_run_arn).await {
                assert_eq!(
                    string(child, "stateMachineArn"),
                    expected,
                    "case {case:?}: a listed child names the state machine it ran under, \
                     got {child:?}"
                );
                let child_arn = string(child, "executionArn");
                let described = emulator
                    .ok("DescribeExecution", &json!({ "executionArn": &child_arn }))
                    .await;
                assert_eq!(
                    (
                        described.get("stateMachineArn").and_then(Value::as_str),
                        described.get("mapRunArn").and_then(Value::as_str),
                    ),
                    (Some(expected.as_str()), Some(map_run_arn.as_str())),
                    "case {case:?}: the describe of a child names the state machine it \
                     ran under and the Map Run that dispatched it, got {described:?}"
                );
                // The child's ARN is where the label lives for an execution, so the one
                // value that is NOT a plain state machine ARN is not this report.
                assert!(
                    child_arn.contains(&format!(":execution:{name}/")),
                    "case {case:?}: expected a child execution ARN under the labelled \
                     resource, got {child_arn:?}"
                );
                if let Some(output) = described.get("output").and_then(Value::as_str) {
                    let parsed: Value = serde_json::from_str(output).unwrap_or_else(|error| {
                        panic!("case {case:?}: expected JSON output, got {error} for {output:?}")
                    });
                    observed_machine_ids(&parsed, &mut recorded);
                }
            }
        }
        recorded.sort();
        recorded.dedup();
        assert_eq!(
            recorded,
            vec![expected.clone()],
            "case {case:?}: the children ran under the state machine the Map Runs name, \
             which is what each of them read through $$.StateMachine.Id"
        );
    }
}

/// The ARN a Map Run names is the state machine's own ARN with its `Map` state's label
/// after it: `DescribeStateMachine` on it describes the processor the run executed and
/// reports that label, while the same ARN with the label removed describes the state
/// machine itself, whose own listing holds the execution that started the Map Run and
/// none of the children it dispatched. An API that takes a state machine's own ARN refuses
/// the labeled one with the modelled reason, which is what makes the two ARNs distinct.
#[tokio::test]
async fn the_arn_a_map_run_names_addresses_the_processor_it_executed() {
    let emulator = Emulator::new();
    // Two definitions, so the rule is read off a declared label and a generated one.
    let cases = [
        (
            "a declared Label",
            "accepted-declared",
            top_level(Some("declared"), Some("STANDARD"), 2),
        ),
        (
            "a generated label",
            "accepted-generated",
            top_level(None, Some("EXPRESS"), 2),
        ),
    ];

    for (case, name, definition) in &cases {
        let machine = create_machine(&emulator, name, definition).await;
        let execution = start_execution(&emulator, &machine, "parent", "{}").await;
        let listed = map_runs_once_settled(&emulator, case, &execution, 1).await;
        let named = string(&listed[0], "stateMachineArn");
        let label = map_run_label(case, &string(&listed[0], "mapRunArn"));
        assert_eq!(
            named,
            format!("{machine}/{label}"),
            "case {case:?}: expected the state machine's ARN carrying the Map state's \
             label, got {named:?}"
        );

        // What that ARN addresses is the `ItemProcessor` the Map Run ran its items on:
        // the processor's own definition and the label the ARN carried.
        let described = emulator
            .ok("DescribeStateMachine", &json!({ "stateMachineArn": &named }))
            .await;
        assert_eq!(
            (
                described.get("stateMachineArn").and_then(Value::as_str),
                described.get("name").and_then(Value::as_str),
                described.get("definition").and_then(Value::as_str),
                described.get("label").and_then(Value::as_str),
            ),
            (
                Some(named.as_str()),
                Some(*name),
                Some(EXECUTED_DEFINITION),
                Some(label.as_str()),
            ),
            "case {case:?}: the ARN a Map Run names describes the processor it executed, \
             got {described:?}"
        );

        // The same ARN with the label removed is the state machine itself, as the create
        // answered it.
        let described = emulator
            .ok("DescribeStateMachine", &json!({ "stateMachineArn": &machine }))
            .await;
        assert_eq!(
            (
                described.get("stateMachineArn").and_then(Value::as_str),
                described.get("name").and_then(Value::as_str),
                described.get("definition").and_then(Value::as_str),
                described.get("label").and_then(Value::as_str),
            ),
            (
                Some(machine.as_str()),
                Some(*name),
                Some(definition.as_str()),
                None,
            ),
            "case {case:?}: the unqualified ARN describes the state machine itself, got \
             {described:?}"
        );

        // An API that takes a state machine's own ARN refuses a labeled one with the
        // modelled reason — which is what makes this value a qualified ARN rather than
        // another spelling of the parent's.
        for operation in ["StartExecution"] {
            let (status, body) = emulator
                .call(
                    operation,
                    &json!({ "stateMachineArn": &named, "name": "fed-back" }),
                )
                .await;
            assert_eq!(
                (
                    status,
                    body.get("__type").and_then(Value::as_str),
                    body.get("reason").and_then(Value::as_str),
                ),
                (
                    400,
                    Some("ValidationException"),
                    Some("API_DOES_NOT_SUPPORT_LABELED_ARNS"),
                ),
                "case {case:?}: {operation} must refuse a labeled ARN, got {status} {body:?}"
            );
        }

        // The state machine's OWN listing still holds the execution that started the Map
        // Run and none of the children it dispatched.
        let executions = emulator
            .ok("ListExecutions", &json!({ "stateMachineArn": &machine }))
            .await;
        let arns: Vec<String> = executions
            .get("executions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|listed| string(listed, "executionArn"))
            .collect();
        assert_eq!(
            arns,
            vec![execution.clone()],
            "case {case:?}: the state machine's own listing holds the execution that \
             started the Map Run, got {executions:?}"
        );

        // And it starts an execution, which is what an ARN that is not a state machine
        // ARN is refused for.
        let started = emulator
            .ok(
                "StartExecution",
                &json!({ "stateMachineArn": &machine, "name": "fed-back" }),
            )
            .await;
        assert!(
            string(&started, "executionArn").ends_with(":fed-back"),
            "case {case:?}: the state machine's own ARN starts an execution, got {started:?}"
        );
    }
}
