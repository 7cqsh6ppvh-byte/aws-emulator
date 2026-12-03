// SPDX-License-Identifier: CC0-1.0

//! What a gateway does with the ARGUMENTS of a `tools/call` on a target backed by a built-in
//! connector, BEFORE the connected service is called.
//!
//! THE RULE UNDER TEST, one level above the recorded cases:
//!
//! > A connector tool's `inputSchema` is the contract of the call: the properties it
//! > advertises are exactly the parameters an agent may set, and what each property admits is
//! > exactly what a call may carry in it. So a `tools/call` is bound to the connected
//! > service's request only after the gateway has checked it against that schema, and a call
//! > that fails the check is answered by the GATEWAY — never relayed, so the service is not
//! > called at all:
//! >
//! > * a parameter the target's configuration PINS is no property of the tool, so a call
//! >   naming one is refused `IllegalArgumentException - Invalid request parameters: cannot
//! >   set parameter(s): [<the JSON pointer of each pinned parameter it named>]`;
//! > * a property carrying a value outside what the schema admits — another type, a string
//! >   outside its enumeration — and a required property the call leaves out are refused
//! >   `ValidationException - Parameter validation failed: Invalid request parameters:` and
//! >   one line per failure, each naming the field as a JSON pointer and what the schema
//! >   stated;
//! > * everything the schema admits is then sent WITH the values the configuration pins and
//! >   the connector's own default for a member nothing set, which for the data projection of
//! >   a Step Functions read is the minimising `METADATA_ONLY` rather than the API's own
//! >   `ALL_DATA`.
//! >
//! > A value the schema admits and the SERVICE then refuses is the service's own failure, and
//! > is reported as the dependency failure it is.
//!
//! The rows span what the rule generalises over: which operation the tool is of, which member
//! is pinned and how many, whether the offending value is a pin, an enumeration, a type or a
//! missing member, and — for the projection — whether the call asks for the data, asks for
//! metadata only, or asks for nothing.
//!
//! The connected service is the emulator's own Step Functions, mounted beside this one on the
//! same shared engine, and every assertion is made over the wire of the URL `CreateGateway`
//! published: what is checked is what an MCP client of that gateway sees. The harness is the
//! one `gateway_connector_target.rs` owns.
//!
//! Sources: `smithy_query(query="operation",
//! operation="StartExecution,StartSyncExecution,DescribeExecution,ListExecutions,GetExecutionHistory",
//! model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json")`
//! for the members each tool advertises and the types and value lists they carry, and
//! `smithy_query(query="shape", shape="IncludedData,ExecutionStatus", model_path=...)` for
//! the two enumerations below.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::gateway_connector_target::{
    allow, answered, qualified, string_of, Emulator, CONNECTOR_ID, REGION, TARGET,
};

/// `ExecutionStatus`'s full value list, as the `ListExecutions` tool advertises it for
/// `statusFilter` (`smithy_query(query="shape", shape="ExecutionStatus")`).
const EXECUTION_STATUS_ENUMERATION: &str =
    "[\"RUNNING\", \"SUCCEEDED\", \"FAILED\", \"TIMED_OUT\", \"ABORTED\", \"PENDING_REDRIVE\"]";

/// `IncludedData`'s full value list, as the `DescribeExecution` tool advertises it
/// (`smithy_query(query="shape", shape="IncludedData")`).
const INCLUDED_DATA_ENUMERATION: &str = "[\"ALL_DATA\", \"METADATA_ONLY\"]";

/// The data fields of a `DescribeExecution` answer: the members a `METADATA_ONLY` projection
/// reports none of (`smithy_query(query="operation", operation="DescribeExecution")` — every
/// one of them `@sensitive`).
const EXECUTION_DATA_FIELDS: &[&str] = &["input", "inputDetails", "output", "outputDetails"];

/// How often a wait looks again, and how long it waits at all. The wait is for the CONDITION
/// — the execution leaving `RUNNING` — so the deadline is generous and nothing here measures
/// how fast the host runs.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(60);

/// The role every state machine of this suite records, never the caller's.
const MACHINE_ROLE: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// A one-`Pass` state machine definition whose output is the execution's own input.
fn pass_definition() -> String {
    json!({
        "StartAt": "Done",
        "States": {"Done": {"Type": "Pass", "End": true}},
    })
    .to_string()
}

/// The qualified name the tool `tool` of the target `target` is advertised under.
fn qualified_for(target: &str, tool: &str) -> String {
    format!("{target}___{tool}")
}

/// The gateway's own refusal of a call naming parameters its target pins.
fn cannot_set(pointers: &str) -> String {
    format!(
        "IllegalArgumentException - Invalid request parameters: cannot set parameter(s): \
         [{pointers}]"
    )
}

/// The gateway's own refusal of a call its tool's schema does not admit, carrying `reports`.
fn validation_failed(reports: &[&str]) -> String {
    format!(
        "ValidationException - Parameter validation failed: Invalid request parameters:\n{}",
        reports.join("\n")
    )
}

/// The report of a property whose value is outside the enumeration its schema states.
fn outside_enumeration(property: &str, enumeration: &str) -> String {
    format!(
        "- Field '/{property}' enum validation failed: does not have a value in the \
         enumeration {enumeration}"
    )
}

/// The report of a property carrying another type than its schema states.
fn wrong_type(property: &str, found: &str, expected: &str) -> String {
    format!("- Field '/{property}' type validation failed: {found} found, {expected} expected")
}

/// The property names a tool's `inputSchema` advertises, sorted.
fn properties(case: &str, tools: &Value, name: &str) -> Vec<String> {
    let tool = tools["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|tool| tool["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("case {case:?}: no tool named {name:?} in {tools}"));
    let mut named: Vec<String> = tool["inputSchema"]["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default()
        .keys()
        .cloned()
        .collect();
    named.sort();
    named
}

/// RULE: a connector tool advertises exactly the parameters an agent may set for its
/// operation — the operation's own agent-supplied members, minus every member the target's
/// configuration pins — so a member the connector does not offer for an operation is a
/// property of no tool of it.
#[tokio::test]
async fn each_tool_advertises_exactly_the_parameters_an_agent_may_set() {
    let emulator = Emulator::new();
    let role_arn = emulator.given_role("BindingSchemaRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("bindingschema", &role_arn).await;
    emulator.settle();
    let pinned = format!("arn:aws:states:{REGION}:000000000000:stateMachine:orders");
    // One target pinning the state machine on every tool that takes one, which is the
    // recorded shape of such a target: the workflow is the target's, the data the agent's.
    emulator
        .given_target(
            &gateway_id,
            TARGET,
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "enabled": [
                    "StartExecution", "StartSyncExecution", "DescribeExecution",
                    "DescribeStateMachine", "ListExecutions", "GetExecutionHistory",
                    "SendTaskSuccess", "SendTaskFailure", "StopExecution",
                ],
                "configurations": [
                    {"name": "StartExecution", "parameterValues": {"stateMachineArn": pinned}},
                    {"name": "StartSyncExecution", "parameterValues": {"stateMachineArn": pinned}},
                    {
                        "name": "DescribeStateMachine",
                        "parameterValues": {"stateMachineArn": pinned},
                    },
                    {"name": "ListExecutions", "parameterValues": {"stateMachineArn": pinned}},
                ],
            }),
        )
        .await;
    emulator.settle();

    let case = "the advertised parameters of each configured tool";
    let tools = emulator.tools(case, &url).await;
    // (the tool, the parameters it offers an agent)
    //
    // The rows differ along which operation the tool is of, how many parameters it leaves an
    // agent, and whether the operation models a member the connector's tool does not offer.
    let rows: Vec<(&str, Vec<&str>)> = vec![
        // The execution's DATA and nothing else: the sync start offers no data projection,
        // even though the operation models one.
        ("StartSyncExecution", vec!["input"]),
        ("StartExecution", vec!["input"]),
        // A read of an execution DOES offer the projection, beside the execution it reads.
        ("DescribeExecution", vec!["executionArn", "includedData"]),
        ("DescribeStateMachine", vec!["includedData"]),
        // The pagination window is the API caller's, not the agent's, and so is the map run
        // a listing of a Distributed Map's children is scoped to: a listing of the pinned
        // workflow's executions offers their STATUS alone.
        ("ListExecutions", vec!["statusFilter"]),
        // A read of a history asks for the execution and nothing else: the ordering and
        // inclusion switches of the operation are no parameters of the tool.
        ("GetExecutionHistory", vec!["executionArn"]),
        ("SendTaskSuccess", vec!["output", "taskToken"]),
        // A stop names the execution it stops: the reason members that annotate it are no
        // parameters of the tool. A task reply is the other way round — there the reason is
        // what the worker REPORTS, as the output is for the reply that succeeds.
        ("StopExecution", vec!["executionArn"]),
        ("SendTaskFailure", vec!["taskToken", "error", "cause"]),
    ];
    for (tool, expected) in rows {
        let mut expected: Vec<String> = expected.into_iter().map(ToString::to_string).collect();
        expected.sort();
        let advertised = properties(case, &tools, &qualified(tool));
        assert_eq!(
            advertised, expected,
            "case {case:?}: {tool} advertises {advertised:?}, expected {expected:?}"
        );
    }
}

/// RULE: a parameter the target's configuration pins is no property of the tool, so a call
/// naming one is refused by the gateway itself — and nothing is performed at the connected
/// service, on the pinned resource or on the one the call named.
#[tokio::test]
async fn a_call_naming_a_pinned_parameter_is_refused_and_performs_nothing() {
    let emulator = Emulator::new();
    let pinned_machine = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "pinned",
                    "definition": pass_definition(),
                    "roleArn": MACHINE_ROLE,
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    let other_machine = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "elsewhere",
                    "definition": pass_definition(),
                    "roleArn": MACHINE_ROLE,
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    let role_arn = emulator.given_role("BindingPinRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("bindingpin", &role_arn).await;
    emulator.settle();
    // Three targets of the same connector, differing only in what each one pins: the member
    // that names the WORKFLOW, the member that names the resource a read addresses, and two
    // members at once.
    emulator
        .given_target(
            &gateway_id,
            "machine",
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "configurations": [{
                    "name": "StartExecution",
                    "parameterValues": {"stateMachineArn": pinned_machine},
                }],
            }),
        )
        .await;
    emulator
        .given_target(
            &gateway_id,
            "both",
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "configurations": [{
                    "name": "StartExecution",
                    "parameterValues": {
                        "stateMachineArn": pinned_machine,
                        "input": json!({"fixed": true}).to_string(),
                    },
                }],
            }),
        )
        .await;
    emulator
        .given_target(
            &gateway_id,
            "read",
            json!({
                "source": {"connectorId": CONNECTOR_ID},
                "configurations": [{
                    "name": "DescribeExecution",
                    "parameterValues": {"executionArn": format!("{pinned_machine}:absent")
                        .replace(":stateMachine:", ":execution:")},
                }],
            }),
        )
        .await;
    emulator.settle();

    // (case, the target, the tool, the arguments, the pointer list the refusal names)
    //
    // The rows differ along which member is pinned, how many of them a call names, and
    // whether it names an unpinned member beside them.
    let rows: Vec<(&str, &str, &str, Value, &str)> = vec![
        (
            "the pinned workflow, named alone",
            "machine",
            "StartExecution",
            json!({"stateMachineArn": other_machine.clone()}),
            "/stateMachineArn",
        ),
        (
            "the pinned workflow, named beside the data the tool does offer",
            "machine",
            "StartExecution",
            json!({"input": "{}", "stateMachineArn": other_machine.clone()}),
            "/stateMachineArn",
        ),
        (
            "two pinned members at once, reported in the order the operation declares them",
            "both",
            "StartExecution",
            json!({"input": "{}", "stateMachineArn": other_machine.clone()}),
            "/stateMachineArn, /input",
        ),
        (
            "one of two pinned members",
            "both",
            "StartExecution",
            json!({"input": "{}"}),
            "/input",
        ),
        (
            "the pinned resource of a read",
            "read",
            "DescribeExecution",
            json!({"executionArn": format!("{pinned_machine}:any")
                .replace(":stateMachine:", ":execution:")}),
            "/executionArn",
        ),
    ];
    for (case, target, tool, arguments, pointers) in rows {
        let (refused, text) = emulator
            .tool_call(case, &url, &qualified_for(target, tool), arguments)
            .await;
        assert!(
            refused,
            "case {case:?}: expected the call to be a tool error, got {text:?}"
        );
        assert_eq!(
            text,
            cannot_set(pointers),
            "case {case:?}: expected the refusal {:?}, got {text:?}",
            cannot_set(pointers)
        );
    }

    // Nothing was started: not on the state machine the calls named, and not on the pinned
    // one either.
    for machine in [&pinned_machine, &other_machine] {
        let listed = emulator
            .workflow(
                "ListExecutions",
                "ListExecutions",
                &json!({"stateMachineArn": machine}),
            )
            .await;
        assert_eq!(
            listed["executions"].as_array().map(Vec::len),
            Some(0),
            "case \"after the refused calls\": expected no execution of {machine}, got {listed}"
        );
    }

    // The call the tool DOES offer is performed, on the pinned workflow.
    let case = "the call the tool offers";
    let (failed, text) = emulator
        .tool_call(
            case,
            &url,
            &qualified_for("machine", "StartExecution"),
            json!({"input": "{}"}),
        )
        .await;
    assert!(
        !failed,
        "case {case:?}: expected the start to be served, got {text}"
    );
    let started = answered(case, &text);
    assert!(
        string_of("StartExecution", &started, "executionArn").starts_with(
            &format!("{pinned_machine}:").replace(":stateMachine:", ":execution:")
        ),
        "case {case:?}: expected an execution of the pinned workflow, got {started}"
    );
}

/// RULE: a value a tool's advertised property does not admit, and a required property a call
/// leaves out, are refused by the gateway against its own schema — every failure of one call
/// reported together — while a value the schema DOES admit is sent, so a refusal of it is the
/// connected service's own.
#[tokio::test]
async fn a_call_outside_the_advertised_schema_is_refused_against_that_schema() {
    let emulator = Emulator::new();
    let machine = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "validated",
                    "definition": pass_definition(),
                    "roleArn": MACHINE_ROLE,
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    let execution = string_of(
        "StartExecution",
        &emulator
            .workflow(
                "StartExecution",
                "StartExecution",
                &json!({"stateMachineArn": machine, "input": json!({"n": 1}).to_string()}),
            )
            .await,
        "executionArn",
    );
    let role_arn = emulator.given_role("BindingSchemaCallRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("bindingcall", &role_arn).await;
    emulator.settle();
    emulator
        .given_target(
            &gateway_id,
            TARGET,
            json!({"source": {"connectorId": CONNECTOR_ID}}),
        )
        .await;
    emulator.settle();

    /// What the gateway must answer a row with.
    enum Answered {
        /// The gateway refuses the call itself, with this text.
        Refused(String),
        /// The schema admits the arguments, so the connected service answers: it serves the
        /// call, or refuses it as the failed dependency it then is.
        Served,
        /// See [`Answered::Served`].
        Dependency,
    }

    // (case, the tool, the arguments, what the gateway answers)
    //
    // The rows differ along which constraint the value misses — an enumeration, a type, a
    // required member, several at once — which operation states it, and whether the value is
    // one the schema admits and the service then refuses.
    let rows: Vec<(&str, &str, Value, Answered)> = vec![
        (
            "a status outside the enumeration",
            "ListExecutions",
            json!({"stateMachineArn": machine.clone(), "statusFilter": "COMPLETED"}),
            Answered::Refused(validation_failed(&[&outside_enumeration(
                "statusFilter",
                EXECUTION_STATUS_ENUMERATION,
            )])),
        ),
        (
            "a status of the enumeration in the wrong case",
            "ListExecutions",
            json!({"stateMachineArn": machine.clone(), "statusFilter": "succeeded"}),
            Answered::Refused(validation_failed(&[&outside_enumeration(
                "statusFilter",
                EXECUTION_STATUS_ENUMERATION,
            )])),
        ),
        (
            "a projection outside its own enumeration",
            "DescribeExecution",
            json!({"executionArn": execution.clone(), "includedData": "all_data"}),
            Answered::Refused(validation_failed(&[&outside_enumeration(
                "includedData",
                INCLUDED_DATA_ENUMERATION,
            )])),
        ),
        (
            "a projection carried as a list",
            "DescribeExecution",
            json!({"executionArn": execution.clone(), "includedData": ["ALL_DATA"]}),
            Answered::Refused(validation_failed(&[&wrong_type(
                "includedData",
                "array",
                "string",
            )])),
        ),
        (
            "a status carried as a null",
            "ListExecutions",
            json!({"stateMachineArn": machine.clone(), "statusFilter": Value::Null}),
            Answered::Refused(validation_failed(&[&wrong_type(
                "statusFilter",
                "null",
                "string",
            )])),
        ),
        (
            "an execution arn carried as a number",
            "DescribeExecution",
            json!({"executionArn": 7}),
            Answered::Refused(validation_failed(&[&wrong_type(
                "executionArn",
                "integer",
                "string",
            )])),
        ),
        (
            "a missing required member and a mistyped one, reported together",
            "DescribeExecution",
            json!({"includedData": 7}),
            Answered::Refused(validation_failed(&[
                "- Missing required field(s): 'executionArn'",
                &wrong_type("includedData", "integer", "string"),
            ])),
        ),
        (
            "a status the enumeration admits",
            "ListExecutions",
            json!({"stateMachineArn": machine.clone(), "statusFilter": "SUCCEEDED"}),
            Answered::Served,
        ),
        (
            "a read of a history the schema admits",
            "GetExecutionHistory",
            json!({"executionArn": execution.clone()}),
            Answered::Served,
        ),
        (
            // The one the schema admits and the API itself refuses: the status of a child
            // workflow, which ListExecutions takes only with a map run.
            "a status the enumeration admits and the service refuses",
            "ListExecutions",
            json!({"stateMachineArn": machine.clone(), "statusFilter": "PENDING_REDRIVE"}),
            Answered::Dependency,
        ),
    ];
    for (case, tool, arguments, expected) in rows {
        let (failed, text) = emulator
            .tool_call(case, &url, &qualified(tool), arguments)
            .await;
        match expected {
            Answered::Refused(refusal) => {
                assert!(
                    failed,
                    "case {case:?}: expected a tool error, got {text:?}"
                );
                assert_eq!(
                    text, refusal,
                    "case {case:?}: expected the refusal {refusal:?}, got {text:?}"
                );
            }
            Answered::Served => {
                assert!(
                    !failed,
                    "case {case:?}: expected the call to be served, got {text:?}"
                );
                assert!(
                    answered(case, &text).is_object(),
                    "case {case:?}: expected the service's own answer, got {text:?}"
                );
            }
            Answered::Dependency => {
                assert!(
                    failed,
                    "case {case:?}: expected a tool error, got {text:?}"
                );
                assert!(
                    text.starts_with("DependencyFailedException - "),
                    "case {case:?}: expected the service's own failure to be relayed, got \
                     {text:?}"
                );
            }
        }
    }
}

/// RULE: the data projection of a connector read defaults to the MINIMISING value: a call
/// that asks for nothing is answered the same field set as one asking for `METADATA_ONLY` —
/// no data field at all — and the data is reported only for a call that asked for `ALL_DATA`.
#[tokio::test]
async fn a_read_through_the_connector_withholds_the_data_unless_the_call_asks_for_it() {
    let emulator = Emulator::new();
    let machine = string_of(
        "CreateStateMachine",
        &emulator
            .workflow(
                "CreateStateMachine",
                "CreateStateMachine",
                &json!({
                    "name": "projected",
                    "definition": pass_definition(),
                    "roleArn": MACHINE_ROLE,
                    "type": "STANDARD",
                }),
            )
            .await,
        "stateMachineArn",
    );
    let input = json!({"secret": "payload"}).to_string();
    let execution = string_of(
        "StartExecution",
        &emulator
            .workflow(
                "StartExecution",
                "StartExecution",
                &json!({"stateMachineArn": machine, "input": input}),
            )
            .await,
        "executionArn",
    );
    let role_arn = emulator.given_role("BindingProjectionRole", Some(&allow(&["states:*"])));
    let (gateway_id, url) = emulator.given_gateway("bindingread", &role_arn).await;
    emulator.settle();
    emulator
        .given_target(
            &gateway_id,
            TARGET,
            json!({"source": {"connectorId": CONNECTOR_ID}}),
        )
        .await;
    emulator.settle();

    // Wait for the CONDITION the read is about: the execution having finished, so a data
    // field exists to be withheld or reported.
    let began = Instant::now();
    let finished = loop {
        let described = emulator
            .workflow(
                "DescribeExecution",
                "DescribeExecution",
                &json!({"executionArn": execution, "includedData": "ALL_DATA"}),
            )
            .await;
        if described["status"].as_str() != Some("RUNNING") {
            break described;
        }
        assert!(
            began.elapsed() < DEADLINE,
            "setup: the execution was still RUNNING after the deadline, last seen as {described}"
        );
        ::tokio::time::sleep(POLL).await;
    };
    assert_eq!(
        finished["status"],
        json!("SUCCEEDED"),
        "setup: expected the execution to have succeeded, got {finished}"
    );

    // What the API ITSELF answers a METADATA-ONLY read: the field set the connector's own
    // default has to agree with, read off the service rather than written out here.
    let metadata_only = emulator
        .workflow(
            "DescribeExecution",
            "DescribeExecution",
            &json!({"executionArn": execution, "includedData": "METADATA_ONLY"}),
        )
        .await;
    let mut api_fields: Vec<String> = metadata_only
        .as_object()
        .cloned()
        .unwrap_or_default()
        .keys()
        .cloned()
        .collect();
    api_fields.sort();

    // (case, the arguments, whether the answer carries the data)
    //
    // The rows differ along what the call says about the projection: nothing, the minimising
    // value, and the value that asks for the data.
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "no projection at all, which the connector minimises",
            json!({"executionArn": execution.clone()}),
            false,
        ),
        (
            "the minimising projection asked for",
            json!({"executionArn": execution.clone(), "includedData": "METADATA_ONLY"}),
            false,
        ),
        (
            "the data asked for",
            json!({"executionArn": execution.clone(), "includedData": "ALL_DATA"}),
            true,
        ),
    ];
    for (case, arguments, carries_data) in rows {
        let (failed, text) = emulator
            .tool_call(case, &url, &qualified("DescribeExecution"), arguments)
            .await;
        assert!(
            !failed,
            "case {case:?}: expected the read to be served, got {text:?}"
        );
        let read = answered(case, &text);
        let carried: Vec<&str> = EXECUTION_DATA_FIELDS
            .iter()
            .copied()
            .filter(|field| read.get(*field).is_some())
            .collect();
        assert_eq!(
            !carried.is_empty(),
            carries_data,
            "case {case:?}: expected the data fields to be carried: {carries_data}, got \
             {carried:?} in {read}"
        );
        // Whatever the projection, the metadata of the execution is reported.
        assert_eq!(
            (&read["executionArn"], &read["status"]),
            (&json!(execution), &json!("SUCCEEDED")),
            "case {case:?}: expected the execution's own metadata, got {read}"
        );
        if carries_data {
            assert_eq!(
                read.get("input").and_then(Value::as_str),
                Some(input.as_str()),
                "case {case:?}: expected the execution's own input, got {read}"
            );
        } else {
            let mut fields: Vec<String> = read
                .as_object()
                .cloned()
                .unwrap_or_default()
                .keys()
                .cloned()
                .collect();
            fields.sort();
            assert_eq!(
                fields, api_fields,
                "case {case:?}: expected the field set of a METADATA_ONLY read {api_fields:?}, \
                 got {fields:?}"
            );
        }
    }
}
