// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a flow's `InlineCode` node: the one node kind whose work is the
//! program its own configuration carries.
//!
//! THE RULE UNDER TEST: an `InlineCode` node's `code` is EVALUATED in the configured
//! `language`, with the values that arrived at the node bound under the names its own inputs
//! declare, and the value of that program's LAST EXPRESSION is what the node hands on — so a
//! flow `Input -> InlineCode -> Output` whose code evaluates delivers the value the code
//! computed, whatever the code and the input are. The value is held to the type the node
//! declares for the output it leaves by, the same check the document entering the flow is held
//! to. Code that comes to NO value — it raises, or one of the bounds its run is held to stops
//! it — fails the run at that node, which an execution reports in the pair of failures AWS
//! words for that class: the FLOW's own failure names the node whose execution failed, and the
//! NODE's names the code that did.
//!
//! The tables span what the rule generalises over: the type of the value entering the flow
//! (object, number, string, array), the shape of the code (one expression, several statements
//! ending in one, an expression over several lines, one importing a module of the standard
//! library), the type of the value it computes (number, string, boolean, object, array), and
//! what a code that computes nothing comes to (a raise, a value of another type than the node
//! declares, and a program that does not stop).

use serde_json::{json, Value};

use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::ops::types::FlowNodeConfiguration;
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state as agent_state;

use crate::agent_and_flow_invocations::{
    decode_frames, flow_request, frame_names, label, passthrough_definition,
};
use crate::agent_memory::{Emulator, Reply, ACCOUNT_KEY};

/// The `SupportedLanguages` value an inline-code node is configured with, and the only one the
/// build-time model declares (`smithy_query(query="shape",shape="SupportedLanguages")` ->
/// Python_3).
const PYTHON_3: &str = "Python_3";

/// The member one value leaving the flow travels under in an `InvokeFlow` stream
/// (`smithy_query(query="shape",shape="FlowResponseStream")`).
const OUTPUT_EVENT: &str = "flowOutputEvent";

/// See [`OUTPUT_EVENT`]: the member that ends a served run.
const COMPLETION_EVENT: &str = "flowCompletionEvent";

/// See [`OUTPUT_EVENT`]: the member a fault in the request travels under.
const VALIDATION_EVENT: &str = "validationException";

/// The `NodeErrorCode` and `FlowErrorCode` a failure of something the run DEPENDED on carries
/// (`smithy_query(query="shape",shape="NodeErrorCode")` -> VALIDATION, DEPENDENCY_FAILED,
/// BAD_GATEWAY, INTERNAL_SERVER).
const DEPENDENCY_FAILED: &str = "DEPENDENCY_FAILED";

/// The fixed sentence the NODE-level failure of a node whose own code came to no value states.
/// Spelled here, so this suite pins the wire text instead of asserting it against itself.
const CODE_EXECUTION_FAILED: &str = "Code execution failed due to runtime failure.";

/// The fixed sentence the FLOW-level failure of a run that never got past the flow's own input
/// states, by the same rule.
const INPUT_RESOLUTION_FAILED: &str = "Error resolving flow input parameters";

/// The sentence the FLOW-level failure of a run that failed AT A NODE states, naming that
/// node.
fn node_execution_failed(node_name: &str) -> String {
    format!("Node {node_name} execution failed")
}

/// A flow `Input -> InlineCode -> Output`: the document enters typed `input_type`, the node's
/// code reads it under `bound_name`, and the value it computes leaves the flow typed
/// `output_type`.
///
/// The node names, the IO data types and the union keys are the build-time model's own
/// (`smithy_query(query="shape",shape="FlowNodeType")`,
/// `smithy_query(query="shape",shape="InlineCodeFlowNodeConfiguration")`).
fn inline_code_definition(
    input_type: &str,
    bound_name: &str,
    code: &str,
    output_type: &str,
) -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": input_type }],
            },
            {
                "name": "Compute",
                "type": "InlineCode",
                "configuration": {
                    "inlineCode": { "code": code, "language": PYTHON_3 },
                },
                "inputs": [{ "name": bound_name, "type": input_type, "expression": "$.data" }],
                "outputs": [{ "name": "response", "type": output_type }],
            },
            {
                "name": "FlowOutput",
                "type": "Output",
                "configuration": { "output": {} },
                "inputs": [{ "name": "document", "type": output_type, "expression": "$.data" }],
            },
        ],
        "connections": [
            {
                "name": "InputToCode",
                "type": "Data",
                "source": "FlowInput",
                "target": "Compute",
                "configuration": {
                    "data": { "sourceOutput": "document", "targetInput": bound_name },
                },
            },
            {
                "name": "CodeToOutput",
                "type": "Data",
                "source": "Compute",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "response", "targetInput": "document" },
                },
            },
        ],
    })
}

impl Emulator {
    /// One `ListFlowExecutionEvents` call over the modelled URI, for the plane `event_type`
    /// names.
    async fn flow_execution_events(
        &self,
        flow: &str,
        alias: &str,
        execution: &str,
        event_type: &str,
    ) -> Reply {
        self.bedrock(
            ACCOUNT_KEY,
            "GET",
            &format!(
                "/flows/{}/aliases/{}/executions/{}/events?eventType={event_type}",
                label(flow),
                label(alias),
                label(execution)
            ),
            None,
        )
        .await
    }
}

/// The events one listing answered, each as `(member, payload)`: a `FlowExecutionEvent` is a
/// union, so every event travels as an object under the single key naming the member it
/// carries.
fn listed_events(case: &str, body: &Value) -> Vec<(String, Value)> {
    body["flowExecutionEvents"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: flowExecutionEvents must be a list, got {body:?}"))
        .iter()
        .map(|event| {
            let object = event.as_object().unwrap_or_else(|| {
                panic!("case {case:?}: an event must be an object, got {event:?}")
            });
            let member = object
                .keys()
                .next()
                .unwrap_or_else(|| panic!("case {case:?}: an event carries one member"))
                .to_string();
            let payload = event[member.as_str()].clone();
            (member, payload)
        })
        .collect()
}

/// RULE: the value an inline-code node's LAST EXPRESSION computes is what the node hands on,
/// with the values that arrived bound under the node's own input names.
#[tokio::test]
async fn the_value_an_inline_code_nodes_last_expression_computes_leaves_the_flow() {
    /// One flow whose inline code computes a value, and the value it must deliver.
    struct Row {
        case: &'static str,
        /// The `FlowNodeIODataType` the document enters as, and the name the node's own input
        /// binds it under.
        input_type: &'static str,
        bound_name: &'static str,
        /// The code the node carries.
        code: &'static str,
        /// The type the node declares for the value its code computes.
        output_type: &'static str,
        /// The document the flow is entered with.
        document: Value,
        /// What the flow must deliver.
        delivered: Value,
    }

    let rows = [
        Row {
            case: "one expression reaching into the object that arrived",
            input_type: "Object",
            bound_name: "ticket",
            code: "ticket['quantity'] * 2\n",
            output_type: "Number",
            document: json!({ "quantity": 21 }),
            delivered: json!(42),
        },
        Row {
            case: "one expression over the number that arrived",
            input_type: "Number",
            bound_name: "count",
            code: "count * 3\n",
            output_type: "Number",
            document: json!(14),
            delivered: json!(42),
        },
        Row {
            case: "a call on the string that arrived",
            input_type: "String",
            bound_name: "greeting",
            code: "greeting.upper()\n",
            output_type: "String",
            document: json!("hello flows"),
            delivered: json!("HELLO FLOWS"),
        },
        Row {
            case: "several statements ending in an expression",
            input_type: "Number",
            bound_name: "amount",
            code: "total = 0\nfor index in range(int(amount)):\n    total += index\ntotal\n",
            output_type: "Number",
            document: json!(5),
            delivered: json!(10),
        },
        Row {
            case: "an expression spanning several lines",
            input_type: "Array",
            bound_name: "items",
            code: "(\n    sorted(items)\n)\n",
            output_type: "Array",
            document: json!(["pear", "apple", "fig"]),
            delivered: json!(["apple", "fig", "pear"]),
        },
        Row {
            case: "a module of the standard library, imported by the code itself",
            input_type: "String",
            bound_name: "payload",
            code: "import json\n\njson.loads(payload)['name']\n",
            output_type: "String",
            document: json!("{\"name\": \"the pump\"}"),
            delivered: json!("the pump"),
        },
        Row {
            case: "a comparison, which computes a boolean",
            input_type: "Number",
            bound_name: "amount",
            code: "amount > 10\n",
            output_type: "Boolean",
            document: json!(11),
            delivered: json!(true),
        },
        Row {
            case: "an object the code builds out of what arrived",
            input_type: "String",
            bound_name: "name",
            code: "{'label': name, 'length': len(name)}\n",
            output_type: "Object",
            document: json!("rig"),
            delivered: json!({ "label": "rig", "length": 3 }),
        },
        Row {
            // The code reaches no file of the host: the engine the node's code runs in takes
            // every host opener away before a line of it is read, so a path of this host
            // resolves to nothing a node can read.
            case: "a path of the host, which the code cannot read",
            input_type: "String",
            bound_name: "path",
            code: "reached = 'read'\ntry:\n    open(path).read()\nexcept Exception:\n    reached = 'refused'\nreached\n",
            output_type: "String",
            document: json!("/etc/hostname"),
            delivered: json!("refused"),
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (flow, _, alias, _) = emulator
            .executable_flow(
                case,
                &format!("inline-code-flow-{index}"),
                inline_code_definition(
                    row.input_type,
                    row.bound_name,
                    row.code,
                    row.output_type,
                ),
            )
            .await;
        let reply = emulator
            .invoke_flow(&flow, &alias, flow_request("FlowInput", row.document.clone()))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: an invocation that has begun answers 200, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = decode_frames(case, &reply.body);
        assert_eq!(
            frame_names(&frames),
            vec![OUTPUT_EVENT, COMPLETION_EVENT],
            "case {case:?}: expected the value the code computed to leave the flow and the \
             run to end, got {:?}",
            frames
                .iter()
                .map(|frame| (frame.name.clone(), frame.payload.clone()))
                .collect::<Vec<(String, Value)>>()
        );
        assert_eq!(
            (
                frames[0].payload["nodeName"].as_str(),
                &frames[0].payload["content"]["document"],
            ),
            (Some("FlowOutput"), &row.delivered),
            "case {case:?}: expected the value the code computed, got {:?}",
            frames[0].payload
        );
    }
}

/// RULE: an EXECUTION of such a flow comes to `Succeeded` carrying no error, its flow-level
/// events report the value the code computed, and its node-level events report the inline-code
/// node the run went through.
#[tokio::test]
async fn an_execution_through_an_inline_code_node_succeeds_and_reports_what_it_computed() {
    let case = "an execution through an inline-code node";
    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow(
            case,
            "inline-code-execution",
            inline_code_definition("Object", "ticket", "ticket['quantity'] * 2\n", "Number"),
        )
        .await;
    let reply = emulator
        .start_flow_execution(
            &flow,
            &alias,
            "FlowInput",
            json!({ "quantity": 21 }),
            Some("inline-code-run"),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected the start to be served, got {} {:?}",
        reply.status,
        reply.json(case)
    );

    // The clock, driven rather than waited for: the run is now due to have finished.
    emulator.finish_running_executions();
    let read = emulator
        .get_flow_execution(&flow, &alias, "inline-code-run")
        .await;
    let finished = read.json(case);
    assert_eq!(
        finished["status"].as_str(),
        Some("Succeeded"),
        "case {case:?}: expected the run to have succeeded, got {finished}"
    );
    assert!(
        finished.get("errors").is_none_or(Value::is_null),
        "case {case:?}: a run that succeeded reports no error, got {finished}"
    );

    let flow_plane = emulator
        .flow_execution_events(&flow, &alias, "inline-code-run", "Flow")
        .await;
    let body = flow_plane.json(case);
    let events = listed_events(case, &body);
    let outputs: Vec<&(String, Value)> = events
        .iter()
        .filter(|(member, _)| member == "flowOutputEvent")
        .collect();
    assert_eq!(
        outputs.len(),
        1,
        "case {case:?}: expected one output of the flow, got {events:?}"
    );
    assert_eq!(
        outputs[0].1["fields"],
        json!([{ "name": "document", "content": { "document": 42 } }]),
        "case {case:?}: expected the field the code's value left in, got {:?}",
        outputs[0].1
    );
    assert!(
        !events
            .iter()
            .any(|(member, _)| member == "flowFailureEvent"),
        "case {case:?}: a run that succeeded reports no failure, got {events:?}"
    );

    let node_plane = emulator
        .flow_execution_events(&flow, &alias, "inline-code-run", "Node")
        .await;
    let body = node_plane.json(case);
    let events = listed_events(case, &body);
    assert!(
        events.iter().any(|(member, payload)| member
            == "nodeOutputEvent"
            && payload["nodeName"] == json!("Compute")
            && payload["fields"][0]["content"]["document"] == json!(42)),
        "case {case:?}: expected the node's own output event to carry what its code \
         computed, got {events:?}"
    );
    assert!(
        !events.iter().any(|(member, _)| member == "nodeFailureEvent"),
        "case {case:?}: no node of a run that succeeded failed, got {events:?}"
    );
}

/// RULE: a run that comes to no value fails in the pair of failures AWS words for its class —
/// the flow's own failure naming the node whose execution failed, the node's own naming what
/// about it failed — and a document that does not match the type the flow's input node
/// declares fails before any node of the flow runs.
#[tokio::test]
async fn a_run_that_computes_no_value_reports_the_failure_of_its_class() {
    /// One run that comes to no value, and the failures it must report.
    struct Row {
        case: &'static str,
        /// The code the node carries.
        code: &'static str,
        /// The type the node declares for the value its code computes.
        output_type: &'static str,
        /// The document the flow is entered with.
        document: Value,
        /// The node the FLOW-level failure names, and `None` for a run that failed before any
        /// node of the flow ran — whose flow-level failure is the fixed sentence for input
        /// parameters that did not resolve and which reports no node event at all.
        failed_node: Option<&'static str>,
        /// The sentence the NODE-level failure states, for a run that failed at a node.
        node_failure: Option<&'static str>,
    }

    let rows = [
        Row {
            case: "code that raises",
            code: "raise ValueError('no value here')\n",
            output_type: "Number",
            document: json!({ "quantity": 21 }),
            failed_node: Some("Compute"),
            node_failure: Some(CODE_EXECUTION_FAILED),
        },
        Row {
            case: "code whose last statement is not an expression, so it computes no value",
            code: "def double(value):\n    return value * 2\n",
            output_type: "Number",
            document: json!({ "quantity": 21 }),
            failed_node: Some("Compute"),
            node_failure: None,
        },
        Row {
            case: "code whose value is not of the type the node declares",
            code: "'forty two'\n",
            output_type: "Number",
            document: json!({ "quantity": 21 }),
            failed_node: Some("Compute"),
            node_failure: None,
        },
        Row {
            case: "a document that is not of the type the flow's input node declares",
            code: "ticket['quantity'] * 2\n",
            output_type: "Number",
            document: json!("twenty one"),
            failed_node: None,
            node_failure: None,
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (flow, _, alias, _) = emulator
            .executable_flow(
                case,
                &format!("inline-code-failure-{index}"),
                inline_code_definition("Object", "ticket", row.code, row.output_type),
            )
            .await;
        let reply = emulator
            .start_flow_execution(
                &flow,
                &alias,
                "FlowInput",
                row.document.clone(),
                Some("failing-run"),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the start to be served, got {} {:?}",
            reply.status,
            reply.json(case)
        );
        emulator.finish_running_executions();
        let read = emulator
            .get_flow_execution(&flow, &alias, "failing-run")
            .await;
        let finished = read.json(case);
        assert_eq!(
            finished["status"].as_str(),
            Some("Failed"),
            "case {case:?}: expected the run to have failed, got {finished}"
        );

        let flow_plane = emulator
            .flow_execution_events(&flow, &alias, "failing-run", "Flow")
            .await;
        let body = flow_plane.json(case);
        let events = listed_events(case, &body);
        let failures: Vec<&(String, Value)> = events
            .iter()
            .filter(|(member, _)| member == "flowFailureEvent")
            .collect();
        assert_eq!(
            failures.len(),
            1,
            "case {case:?}: expected exactly one failure of the flow, got {events:?}"
        );
        let stated = match row.failed_node {
            Some(node) => node_execution_failed(node),
            None => INPUT_RESOLUTION_FAILED.to_string(),
        };
        assert_eq!(
            (
                failures[0].1["errorCode"].as_str(),
                failures[0].1["errorMessage"].as_str(),
            ),
            (Some(DEPENDENCY_FAILED), Some(stated.as_str())),
            "case {case:?}: expected the failure of this class, got {:?}",
            failures[0].1
        );
        assert!(
            !events.iter().any(|(member, _)| member == "flowOutputEvent"),
            "case {case:?}: a run that computed no value delivers none, got {events:?}"
        );

        let node_plane = emulator
            .flow_execution_events(&flow, &alias, "failing-run", "Node")
            .await;
        let body = node_plane.json(case);
        let events = listed_events(case, &body);
        let failures: Vec<&(String, Value)> = events
            .iter()
            .filter(|(member, _)| member == "nodeFailureEvent")
            .collect();
        match row.failed_node {
            None => assert!(
                events.is_empty(),
                "case {case:?}: a run that failed before any node ran reports no node event, \
                 got {events:?}"
            ),
            Some(node) => {
                assert_eq!(
                    failures.len(),
                    1,
                    "case {case:?}: expected exactly one failure of a node, got {events:?}"
                );
                assert_eq!(
                    (
                        failures[0].1["nodeName"].as_str(),
                        failures[0].1["errorCode"].as_str(),
                    ),
                    (Some(node), Some(DEPENDENCY_FAILED)),
                    "case {case:?}: expected the node's own failure of this class, got {:?}",
                    failures[0].1
                );
                if let Some(message) = row.node_failure {
                    assert_eq!(
                        failures[0].1["errorMessage"].as_str(),
                        Some(message),
                        "case {case:?}: expected the fixed text of this class, got {:?}",
                        failures[0].1
                    );
                }
            }
        }
    }
}

/// RULE: a node's code that does not stop is stopped by a bound of its run, which is a run
/// that came to no value: the execution fails at that node, and the next execution of the same
/// flow is served — the bound ends one run rather than the service.
#[tokio::test]
async fn code_that_does_not_stop_is_stopped_and_fails_only_its_own_run() {
    let case = "code that does not stop";
    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow(
            case,
            "inline-code-unbounded",
            inline_code_definition(
                "Object",
                "ticket",
                "total = 0\nwhile True:\n    total += 1\ntotal\n",
                "Number",
            ),
        )
        .await;
    let reply = emulator
        .start_flow_execution(
            &flow,
            &alias,
            "FlowInput",
            json!({ "quantity": 1 }),
            Some("unbounded-run"),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected the start to be served, got {} {:?}",
        reply.status,
        reply.json(case)
    );
    emulator.finish_running_executions();
    let read = emulator
        .get_flow_execution(&flow, &alias, "unbounded-run")
        .await;
    let finished = read.json(case);
    assert_eq!(
        finished["status"].as_str(),
        Some("Failed"),
        "case {case:?}: expected the stopped run to have failed, got {finished}"
    );
    assert_eq!(
        finished["errors"][0]["message"].as_str(),
        Some(CODE_EXECUTION_FAILED),
        "case {case:?}: expected the error of a node whose code came to no value, got \
         {finished}"
    );

    // The service is still serving: a flow of its own runs to the end after the stop above.
    let case = "the run after a stopped one";
    let (served, _, served_alias, _) = emulator
        .executable_flow(case, "inline-code-after-stop", passthrough_definition())
        .await;
    let reply = emulator
        .invoke_flow(
            &served,
            &served_alias,
            flow_request("FlowInput", json!({ "data": "still serving" })),
        )
        .await;
    let frames = decode_frames(case, &reply.body);
    assert_eq!(
        frame_names(&frames),
        vec![OUTPUT_EVENT, COMPLETION_EVENT],
        "case {case:?}: expected the next run to be served, got {:?}",
        frame_names(&frames)
    );
}

/// RULE: a node configured for a language no interpreter of this process runs computes
/// nothing, so the run fails at that node rather than carrying a value nothing computed.
///
/// `SupportedLanguages` declares one value, and the build-time plane refuses a definition
/// naming any other, so the language is moved on the STORED definition the run walks — which
/// is where this arm guards.
#[tokio::test]
async fn a_node_configured_for_another_language_fails_the_run_at_that_node() {
    let case = "a language no interpreter of this process runs";
    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow(
            case,
            "inline-code-other-language",
            inline_code_definition("Object", "ticket", "ticket['quantity'] * 2\n", "Number"),
        )
        .await;
    {
        let state = agent_state::service_state(&*emulator.engine)
            .expect("the Bedrock Agent store is on this engine");
        let mut store = state.lock();
        let stored = store.flows.get_mut(&flow).expect("the stored flow");
        let nodes = stored
            .definition
            .as_mut()
            .and_then(|definition| definition.nodes.as_mut())
            .expect("the stored definition's nodes");
        for node in nodes {
            if let Some(FlowNodeConfiguration::inlineCode(configuration)) =
                node.configuration.as_mut()
            {
                configuration.language = "Ruby_3".to_string();
            }
        }
    }
    let reply = emulator
        .invoke_flow(
            &flow,
            &alias,
            flow_request("FlowInput", json!({ "quantity": 21 })),
        )
        .await;
    let frames = decode_frames(case, &reply.body);
    assert_eq!(
        frame_names(&frames),
        vec![VALIDATION_EVENT],
        "case {case:?}: expected the run to fail at that node, got {:?}",
        frame_names(&frames)
    );
    let stated = frames[0].payload["message"].as_str().unwrap_or_default();
    assert!(
        stated.contains("Compute") && stated.contains("Ruby_3"),
        "case {case:?}: expected the failure to name the node and the language it is \
         configured for, got {stated:?}"
    );
}
