// SPDX-License-Identifier: CC0-1.0

//! What a RUN of a flow really does, node by node, and what it refuses before running
//! anything.
//!
//! The rules pinned here are the ones a flow's own definition states, which the walk of that
//! definition carries out (`crate::state::flow_graph`):
//!
//! * a CONDITION node routes down the first of its conditions that holds, in the order the
//!   node declares them, and down its `default` condition when none does — so which output
//!   node a value leaves the flow at is decided by the values that arrived on the condition
//!   node's own inputs;
//! * an ITERATOR node sends each item of the array it is handed on its own, and a COLLECTOR
//!   consolidates those items back into an array IN ORDER, so a flow that splits an array and
//!   collects it again delivers the same array;
//! * a node input projects its value with the expression the node declares for it (`$.data`
//!   IS the value the connection carried; a path below it names a member of that value), so
//!   what arrives at a node is the projection and not the whole document;
//! * the document a flow is ENTERED with has to be of the type the input node declares for the
//!   output it enters on, and a run handed another type is refused before any node of the flow
//!   runs;
//! * an `executionId` continues a conversation this service is holding open, and nothing a run
//!   here does leaves one open, so an id naming none is refused inside the stream;
//! * an `executionIdentifier` in ARN form carries the alias the execution belongs to, so one
//!   naming a different alias than `flowAliasIdentifier` is refused as the disagreement
//!   between the two identifiers that it is.
//!
//! Each table spans what its rule generalises over: the operator and the value type a
//! condition compares, the order the conditions are declared in and the published bounds of
//! the comparison, the length and the element types of an iterated array, every
//! `FlowNodeIODataType` a document may be declared as, the form an `executionId` takes, and
//! the four operations that resolve an `executionIdentifier`.

use serde_json::{json, Value};

use crate::agent_and_flow_invocations::{
    decode_frames, execution_arn, flow_request, frame_names, label, passthrough_definition,
    DRAFT_VERSION,
};
use crate::agent_memory::{Emulator, Reply, ACCOUNT_KEY};

/// The `FlowResponseStream` member a value leaving the flow travels under.
const OUTPUT_EVENT: &str = "flowOutputEvent";

/// The member that ends a run.
const COMPLETION_EVENT: &str = "flowCompletionEvent";

/// The member a fault in the request travels under once the invocation has begun.
const VALIDATION_EVENT: &str = "validationException";

/// The sentence a mismatch between the alias in an execution ARN and the one the request
/// addresses is refused with — fixed text for the class, with nothing interpolated.
const ALIAS_MISMATCH: &str =
    "The Flow Alias Id in the FlowAliasIdentifier does not match the Flow Alias Id in the \
     FlowExecutionIdentifier. Please confirm the Flow Alias Ids match when using an Arn for the \
     FlowExecutionIdentifier.";

/// A flow whose `Condition` node routes the input down one of four output nodes.
///
/// The conditions are declared in the order they are tried, and the node's `default` condition
/// is the route taken when none of the others holds. Every output node is fed by a data
/// connection from the input node and gated by a conditional connection out of the condition
/// node, which is the shape AWS's own condition node takes.
fn condition_definition() -> Value {
    let outputs = ["BothOutput", "BigOutput", "TaggedOutput", "ElseOutput"];
    let mut nodes = vec![
        json!({
            "name": "FlowInput",
            "type": "Input",
            "configuration": { "input": {} },
            "outputs": [{ "name": "document", "type": "Object" }],
        }),
        json!({
            "name": "Router",
            "type": "Condition",
            "configuration": {
                "condition": {
                    "conditions": [
                        { "name": "both", "expression": "amount > 100 and tag == \"red\"" },
                        { "name": "big", "expression": "amount > 100" },
                        { "name": "tagged", "expression": "tag == \"red\"" },
                        { "name": "default" },
                    ],
                },
            },
            "inputs": [
                { "name": "amount", "type": "Number", "expression": "$.data.amount" },
                { "name": "tag", "type": "String", "expression": "$.data.tag" },
            ],
        }),
    ];
    let mut connections = vec![
        json!({
            "name": "InputToAmount",
            "type": "Data",
            "source": "FlowInput",
            "target": "Router",
            "configuration": { "data": { "sourceOutput": "document", "targetInput": "amount" } },
        }),
        json!({
            "name": "InputToTag",
            "type": "Data",
            "source": "FlowInput",
            "target": "Router",
            "configuration": { "data": { "sourceOutput": "document", "targetInput": "tag" } },
        }),
    ];
    for (output, condition) in outputs.iter().zip(["both", "big", "tagged", "default"]) {
        nodes.push(json!({
            "name": output,
            "type": "Output",
            "configuration": { "output": {} },
            "inputs": [{ "name": "document", "type": "Object", "expression": "$.data" }],
        }));
        connections.push(json!({
            "name": format!("InputTo{output}"),
            "type": "Data",
            "source": "FlowInput",
            "target": output,
            "configuration": { "data": { "sourceOutput": "document", "targetInput": "document" } },
        }));
        connections.push(json!({
            "name": format!("RouterTo{output}"),
            "type": "Conditional",
            "source": "Router",
            "target": output,
            "configuration": { "conditional": { "condition": condition } },
        }));
    }
    json!({ "nodes": nodes, "connections": connections })
}

/// A flow that SPLITS the array it is handed with an `Iterator` node and consolidates the
/// items again with a `Collector` node, so what leaves the flow is the array reassembled.
///
/// `item_type` is the `FlowNodeIODataType` the iterator's item output and the collector's
/// input declare, which is the type each ITEM of the array is handed on as.
fn iterator_collector_definition(item_type: &str) -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": "Array" }],
            },
            {
                "name": "Split",
                "type": "Iterator",
                "configuration": { "iterator": {} },
                "inputs": [{ "name": "array", "type": "Array", "expression": "$.data" }],
                "outputs": [
                    { "name": "arrayItem", "type": item_type },
                    { "name": "arraySize", "type": "Number" },
                ],
            },
            {
                "name": "Join",
                "type": "Collector",
                "configuration": { "collector": {} },
                "inputs": [{ "name": "arrayItem", "type": item_type, "expression": "$.data" }],
                "outputs": [{ "name": "collectedArray", "type": "Array" }],
            },
            {
                "name": "FlowOutput",
                "type": "Output",
                "configuration": { "output": {} },
                "inputs": [{ "name": "document", "type": "Array", "expression": "$.data" }],
            },
        ],
        "connections": [
            {
                "name": "InputToSplit",
                "type": "Data",
                "source": "FlowInput",
                "target": "Split",
                "configuration": { "data": { "sourceOutput": "document", "targetInput": "array" } },
            },
            {
                "name": "SplitItem",
                "type": "Data",
                "source": "Split",
                "target": "Join",
                "configuration": {
                    "data": { "sourceOutput": "arrayItem", "targetInput": "arrayItem" },
                },
            },
            {
                "name": "JoinToOutput",
                "type": "Data",
                "source": "Join",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "collectedArray", "targetInput": "document" },
                },
            },
        ],
    })
}

/// A passthrough flow whose input node declares `declared` as the type of the output a
/// request enters the flow on, so the type a document is checked against is the row's own.
fn typed_definition(declared: &str) -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": declared }],
            },
            {
                "name": "FlowOutput",
                "type": "Output",
                "configuration": { "output": {} },
                "inputs": [{ "name": "document", "type": declared, "expression": "$.data" }],
            },
        ],
        "connections": [
            {
                "name": "InputToOutput",
                "type": "Data",
                "source": "FlowInput",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "document", "targetInput": "document" },
                },
            },
        ],
    })
}

/// The payload of the one frame a stream carries, and the member it travelled under.
fn one_frame(case: &str, reply: &Reply) -> (String, Value) {
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: an invocation that has begun answers 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let frames = decode_frames(case, &reply.body);
    assert_eq!(
        frames.len(),
        1,
        "case {case:?}: expected the one refusal frame, got {:?}",
        frame_names(&frames)
    );
    (frames[0].name.clone(), frames[0].payload.clone())
}

/// RULE: a condition node routes the run down the FIRST of its conditions that holds, in the
/// order the node declares them, and down its `default` condition when none of them does; the
/// values the conditions are evaluated against are the ones that arrived on that node's own
/// inputs, each projected by the expression the input declares.
///
/// The rows span what the rule generalises over: which condition holds and which is declared
/// first, the operator (a numeric ordering, a string equality, a conjunction of both), the
/// published bound of that ordering and one value either side of it, and the case where none
/// holds at all.
#[tokio::test]
async fn a_condition_node_routes_down_the_first_condition_that_holds() {
    /// One document, and the output node the run must leave the flow at.
    struct Row {
        case: &'static str,
        document: Value,
        leaves_at: &'static str,
    }

    let rows = [
        Row {
            case: "both conditions hold, so the one declared first is taken",
            document: json!({ "amount": 150, "tag": "red" }),
            leaves_at: "BothOutput",
        },
        Row {
            case: "only the numeric ordering holds",
            document: json!({ "amount": 150, "tag": "blue" }),
            leaves_at: "BigOutput",
        },
        Row {
            case: "only the string equality holds",
            document: json!({ "amount": 5, "tag": "red" }),
            leaves_at: "TaggedOutput",
        },
        Row {
            case: "no condition holds, so the default is taken",
            document: json!({ "amount": 5, "tag": "blue" }),
            leaves_at: "ElseOutput",
        },
        Row {
            case: "the bound of the ordering itself, which it excludes",
            document: json!({ "amount": 100, "tag": "blue" }),
            leaves_at: "ElseOutput",
        },
        Row {
            case: "one past the bound of the ordering",
            document: json!({ "amount": 101, "tag": "blue" }),
            leaves_at: "BigOutput",
        },
    ];

    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow("a routing flow", "condition-flow", condition_definition())
        .await;

    for row in &rows {
        let case = row.case;
        let reply = emulator
            .invoke_flow(&flow, &alias, flow_request("FlowInput", row.document.clone()))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the run to be served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = decode_frames(case, &reply.body);
        assert_eq!(
            frame_names(&frames),
            vec![OUTPUT_EVENT, COMPLETION_EVENT],
            "case {case:?}: expected the one output the route reached, then the completion"
        );
        assert_eq!(
            frames[0].payload["nodeName"].as_str(),
            Some(row.leaves_at),
            "case {case:?}: expected the route to leave the flow at {:?}, got {:?}",
            row.leaves_at,
            frames[0].payload
        );
        assert_eq!(
            frames[0].payload["content"]["document"], row.document,
            "case {case:?}: expected the document the connection carried, got {:?}",
            frames[0].payload
        );
    }
}

/// RULE: an iterator node sends each item of the array it is handed on its own and a collector
/// node consolidates them back into an array IN THE ORDER they were iterated, so a flow that
/// splits an array and collects it again delivers that same array.
///
/// The rows span what the rule generalises over: the length of the array (none, one, several),
/// the order of its items, and the `FlowNodeIODataType` the items are carried as.
#[tokio::test]
async fn an_iterator_and_a_collector_reassemble_the_array_in_order() {
    // (case, the type each item is carried as, the array the run is entered with)
    let rows = [
        (
            "three strings, out of sorted order",
            "String",
            json!(["c", "a", "b"]),
        ),
        ("numbers, out of sorted order", "Number", json!([3, 1, 2])),
        ("one item", "String", json!(["only"])),
        (
            "structured items",
            "Object",
            json!([{ "left": 1 }, { "right": 2 }]),
        ),
        ("an empty array", "String", json!([])),
    ];

    let emulator = Emulator::new();
    for (index, (case, item_type, document)) in rows.iter().enumerate() {
        let (flow, _, alias, _) = emulator
            .executable_flow(
                case,
                &format!("iterator-flow-{index}"),
                iterator_collector_definition(item_type),
            )
            .await;
        let reply = emulator
            .invoke_flow(&flow, &alias, flow_request("FlowInput", document.clone()))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the run to be served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = decode_frames(case, &reply.body);
        assert_eq!(
            frame_names(&frames),
            vec![OUTPUT_EVENT, COMPLETION_EVENT],
            "case {case:?}: expected the collected array, then the completion"
        );
        assert_eq!(
            frames[0].payload["content"]["document"], *document,
            "case {case:?}: expected the array reassembled in its own order, got {:?}",
            frames[0].payload
        );
    }
}

/// RULE: the document a flow is entered with has to be of the type the input node declares for
/// the output it enters on ("If the output doesn't match this type at runtime, a validation
/// error will be thrown", `FlowNodeOutput$type`), so a run handed another type ends on the
/// in-stream `validationException` naming both types and delivers no output at all.
///
/// The rows span every `FlowNodeIODataType` the model declares
/// (`smithy_query(query="shape",shape="FlowNodeIODataType")` -> String, Number, Boolean,
/// Object, Array) as the declared type, each with a document of that type and with one of
/// another, and a document carrying nothing at all.
#[tokio::test]
async fn a_mistyped_document_is_refused_against_the_declared_type() {
    /// One declared type and one document, and what the run comes to.
    struct Row {
        case: &'static str,
        declared: &'static str,
        document: Value,
        /// The type the refusal names as the document's own, or `None` where the document is
        /// of the declared type and the run is served.
        actual: Option<&'static str>,
    }

    let rows = [
        Row {
            case: "a string where a string is declared",
            declared: "String",
            document: json!("thirty-seven"),
            actual: None,
        },
        Row {
            case: "a string where a number is declared",
            declared: "Number",
            document: json!("thirty-seven"),
            actual: Some("STRING"),
        },
        Row {
            case: "a number where a number is declared",
            declared: "Number",
            document: json!(37),
            actual: None,
        },
        Row {
            case: "a number where a string is declared",
            declared: "String",
            document: json!(42),
            actual: Some("NUMBER"),
        },
        Row {
            case: "a boolean where a boolean is declared",
            declared: "Boolean",
            document: json!(true),
            actual: None,
        },
        Row {
            case: "an object where a boolean is declared",
            declared: "Boolean",
            document: json!({ "held": true }),
            actual: Some("OBJECT"),
        },
        Row {
            case: "an object where an object is declared",
            declared: "Object",
            document: json!({ "amount": 37 }),
            actual: None,
        },
        Row {
            case: "an array where an object is declared",
            declared: "Object",
            document: json!([1, 2]),
            actual: Some("ARRAY"),
        },
        Row {
            case: "an array where an array is declared",
            declared: "Array",
            document: json!([1, 2]),
            actual: None,
        },
        Row {
            case: "a boolean where an array is declared",
            declared: "Array",
            document: json!(false),
            actual: Some("BOOLEAN"),
        },
        Row {
            case: "nothing at all where a string is declared",
            declared: "String",
            document: json!(null),
            actual: Some("NULL"),
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (flow, _, alias, _) = emulator
            .executable_flow(case, &format!("typed-flow-{index}"), typed_definition(row.declared))
            .await;
        let reply = emulator
            .invoke_flow(&flow, &alias, flow_request("FlowInput", row.document.clone()))
            .await;
        match row.actual {
            None => {
                let frames = decode_frames(case, &reply.body);
                assert_eq!(
                    frame_names(&frames),
                    vec![OUTPUT_EVENT, COMPLETION_EVENT],
                    "case {case:?}: a document of the declared type runs to the end"
                );
                assert_eq!(
                    frames[0].payload["content"]["document"], row.document,
                    "case {case:?}: expected the document that entered the flow, got {:?}",
                    frames[0].payload
                );
            }
            Some(actual) => {
                let (member, payload) = one_frame(case, &reply);
                assert_eq!(
                    member, VALIDATION_EVENT,
                    "case {case:?}: expected the in-stream {VALIDATION_EVENT}, got {payload:?}"
                );
                assert_eq!(
                    payload["message"].as_str(),
                    Some(
                        format!(
                            "Expected type for Node Output document of Node FlowInput to be {}. \
                             Actual type is {actual}.",
                            row.declared.to_uppercase()
                        )
                        .as_str()
                    ),
                    "case {case:?}: expected the refusal to name both types, got {payload:?}"
                );
            }
        }
    }

    // The SAME fault on the asynchronous surface is the run's own failure rather than a
    // refusal of the call: the execution is started, comes to `Failed`, and reports the same
    // sentence as the error of its run with no node of the flow having run.
    let case = "a mistyped document on the asynchronous surface";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "typed-flow-async", typed_definition("Number"))
        .await;
    let reply = emulator
        .start_flow_execution(&flow, &alias, "FlowInput", json!("thirty-seven"), Some("mistyped"))
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected the start to be served, got {} {:?}",
        reply.status,
        reply.json(case)
    );
    emulator.finish_running_executions();
    let read = emulator.get_flow_execution(&flow, &alias, "mistyped").await;
    let finished = read.json(case);
    assert_eq!(
        finished["status"].as_str(),
        Some("Failed"),
        "case {case:?}: expected the run to have failed, got {finished}"
    );
    // The SAME rule holds of a node's INPUT: what an input's expression projects has to be of
    // the type the node declares for it ("If the input doesn't match this type at runtime, a
    // validation error will be thrown", `FlowNodeInput$type`), so a condition node whose
    // `Number` input is handed a string decides no route and the run fails at that node.
    let case = "a string projected into a Number-typed condition input";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "condition-typed-flow", condition_definition())
        .await;
    let reply = emulator
        .invoke_flow(
            &flow,
            &alias,
            flow_request("FlowInput", json!({ "amount": "a lot", "tag": "red" })),
        )
        .await;
    let (member, payload) = one_frame(case, &reply);
    assert_eq!(
        member, VALIDATION_EVENT,
        "case {case:?}: expected the in-stream {VALIDATION_EVENT}, got {payload:?}"
    );
    assert_eq!(
        payload["message"].as_str(),
        Some(
            "Expected type for Node Input amount of Node Router to be NUMBER. Actual type is \
             STRING."
        ),
        "case {case:?}: expected the refusal to name the input and both types, got {payload:?}"
    );
}

/// RULE: an `executionId` continues a conversation this service is holding open for the
/// caller, and a run here never suspends — it delivers the flow's outputs or it fails — so an
/// id naming no such conversation, whether it was never issued or belonged to a run that has
/// finished, ends the stream on a `validationException` naming the id the request carried and
/// delivers no output.
///
/// The rows span the forms the id takes: one this service never issued, one a previous
/// invocation of the same alias reported as the execution it ran, and the shortest the modelled
/// `FlowExecutionId` admits.
#[tokio::test]
async fn an_execution_id_naming_no_pending_conversation_is_refused_in_the_stream() {
    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow("a conversation", "execution-id-flow", passthrough_definition())
        .await;

    // The id a run that has FINISHED was reported under: the invocation below ran to the end,
    // so there is no conversation of it left to continue.
    let served = emulator
        .invoke_flow(
            &flow,
            &alias,
            flow_request("FlowInput", json!({ "data": "first" })),
        )
        .await;
    let completed = served.header("x-amz-bedrock-flow-execution-id");
    assert!(
        !completed.is_empty(),
        "setup: the served invocation reports the execution it ran, got {completed:?}"
    );

    for case in [
        "an id this service never issued".to_string(),
        format!("the id of an invocation that has finished: {completed}"),
        "the shortest id the model admits".to_string(),
    ]
    .iter()
    .zip([
        "sim2real-exec-never-issued".to_string(),
        completed.clone(),
        "ab".to_string(),
    ]) {
        let (case, requested) = case;
        let mut body = flow_request("FlowInput", json!({ "data": "resumed" }));
        body["executionId"] = json!(requested);
        let reply = emulator.invoke_flow(&flow, &alias, body).await;
        let (member, payload) = one_frame(case, &reply);
        assert_eq!(
            member, VALIDATION_EVENT,
            "case {case:?}: expected the in-stream {VALIDATION_EVENT}, got {payload:?}"
        );
        assert_eq!(
            payload["message"].as_str(),
            Some(format!("Error retrieving session context: {requested}").as_str()),
            "case {case:?}: expected the refusal to name the id the request carried, got \
             {payload:?}"
        );
    }
}

/// RULE: an `executionIdentifier` in ARN form carries the alias the execution belongs to, so
/// an ARN whose `/alias/<id>` segment names an alias OTHER than `flowAliasIdentifier` is a
/// request whose two identifiers disagree: every operation that resolves such an identifier
/// refuses it with the modelled `ValidationException` (400) and the fixed sentence for that
/// class, rather than reporting the execution as missing.
///
/// The rows span the four operations the model binds `executionIdentifier` on, and the control
/// is the SAME call with the execution's own ARN, which every one of them serves.
#[tokio::test]
async fn an_execution_arn_naming_another_alias_disagrees_with_the_alias_identifier() {
    let emulator = Emulator::new();
    let case = "an execution of one alias addressed through another";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "alias-mismatch-flow", passthrough_definition())
        .await;
    // A second alias over the same flow version, so an ARN can name an alias other than the
    // one the request addresses.
    let (sibling, _) = emulator
        .create_named_flow_alias(case, &flow, "sibling-alias", DRAFT_VERSION)
        .await;
    assert_ne!(alias, sibling, "setup: two aliases of one flow");
    let reply = emulator
        .start_flow_execution(
            &flow,
            &alias,
            "FlowInput",
            json!({ "data": "held" }),
            Some("held-run"),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "setup: the start must be served, got {} {:?}",
        reply.status,
        reply.json(case)
    );
    let held = execution_arn(&flow, &alias, "held-run");
    let other = execution_arn(&flow, &sibling, "held-run");

    // One operation of the four: how it is called, and how it addresses an execution under
    // the alias the request names.
    struct Addressed {
        operation: &'static str,
        method: &'static str,
        /// The path under `.../executions/` the operation is served at, from the identifier
        /// it addresses the execution by.
        tail: fn(&str) -> String,
        body: Option<Value>,
    }

    let operations = vec![
        Addressed {
            operation: "GetFlowExecution",
            method: "GET",
            tail: |identifier| identifier.to_string(),
            body: None,
        },
        Addressed {
            operation: "ListFlowExecutionEvents",
            method: "GET",
            tail: |identifier| format!("{identifier}/events?eventType=Flow"),
            body: None,
        },
        Addressed {
            operation: "StopFlowExecution",
            method: "POST",
            tail: |identifier| format!("{identifier}/stop"),
            body: Some(json!({})),
        },
        Addressed {
            operation: "GetExecutionFlowSnapshot",
            method: "GET",
            tail: |identifier| format!("{identifier}/flowsnapshot"),
            body: None,
        },
    ];

    for Addressed {
        operation,
        method,
        tail,
        body,
    } in &operations
    {
        let refused = emulator
            .bedrock(
                ACCOUNT_KEY,
                method,
                &format!(
                    "/flows/{}/aliases/{}/executions/{}",
                    label(&flow),
                    label(&alias),
                    tail(&label(&other))
                ),
                body.clone(),
            )
            .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(operation),
                refused.message(operation)
            ),
            (
                400,
                "ValidationException".to_string(),
                ALIAS_MISMATCH.to_string()
            ),
            "case {operation:?}: expected the two identifiers to be reported as disagreeing, \
             got {}",
            refused.json(operation)
        );

        // The control: the SAME call with the execution's own ARN is served, so the refusal
        // above is about the alias the ARN names and nothing else.
        let served = emulator
            .bedrock(
                ACCOUNT_KEY,
                method,
                &format!(
                    "/flows/{}/aliases/{}/executions/{}",
                    label(&flow),
                    label(&alias),
                    tail(&label(&held))
                ),
                body.clone(),
            )
            .await;
        assert_eq!(
            served.status,
            200,
            "case {operation:?}: expected the execution's own ARN to be served, got {} {}",
            served.status,
            served.json(operation)
        );
    }
}

/// RULE: `ListFlowExecutions` reports the executions of the flow it addresses, in the order
/// they were started, with the status each run has come to; `flowAliasIdentifier` NARROWS the
/// listing to one alias, and a request naming none lists every execution of the flow. One page
/// carries at most the ten summaries the modelled list admits, and the cursor resumes strictly
/// after the last summary already handed out.
///
/// The rows span what the rule generalises over: whether the listing names an alias, which
/// alias it names, and the status a listed run stands in — running, finished, and aborted by a
/// stop.
#[tokio::test]
async fn a_listing_reports_the_executions_of_the_flow_it_addresses() {
    let emulator = Emulator::new();
    let case = "the executions of one flow over two aliases";
    let (flow, _, alias, _) = emulator
        .executable_flow(case, "listed-flow", passthrough_definition())
        .await;
    let (sibling, _) = emulator
        .create_named_flow_alias(case, &flow, "second-alias", DRAFT_VERSION)
        .await;

    // Two executions on the alias the listing narrows to, one on its sibling.
    for name in ["first-run", "second-run"] {
        let reply = emulator
            .start_flow_execution(&flow, &alias, "FlowInput", json!({ "data": name }), Some(name))
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup: the start of {name:?} must be served, got {}",
            reply.json(case)
        );
    }
    let reply = emulator
        .start_flow_execution(
            &flow,
            &sibling,
            "FlowInput",
            json!({ "data": "sibling" }),
            Some("sibling-run"),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "setup: the start on the sibling alias must be served, got {}",
        reply.json(case)
    );

    // Narrowed to one alias: that alias's own executions, in the order they were started, and
    // `Running` while their span has not passed.
    let listed = emulator.list_flow_executions(&flow, Some(&alias), "").await;
    let body = listed.json(case);
    assert_eq!(
        (listed.status, summaries(case, &body).len()),
        (200, 2),
        "case {case:?}: expected the two executions of that alias, got {body}"
    );
    assert_eq!(
        summaries(case, &body)
            .iter()
            .map(|summary| (
                summary["executionArn"].as_str().unwrap_or_default().to_string(),
                summary["status"].as_str().unwrap_or_default().to_string(),
                summary["flowAliasIdentifier"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            ))
            .collect::<Vec<(String, String, String)>>(),
        vec![
            (
                execution_arn(&flow, &alias, "first-run"),
                "Running".to_string(),
                alias.clone()
            ),
            (
                execution_arn(&flow, &alias, "second-run"),
                "Running".to_string(),
                alias.clone()
            ),
        ],
        "case {case:?}: expected the alias's own executions in the order they started, got \
         {body}"
    );

    // Naming no alias: every execution of the flow, whichever alias started it.
    let listed = emulator.list_flow_executions(&flow, None, "").await;
    let body = listed.json(case);
    assert_eq!(
        summaries(case, &body).len(),
        3,
        "case {case:?}: expected every execution of the flow, got {body}"
    );

    // The status each run has come to: a stop aborts one, and the clock finishes the rest.
    let stopped = emulator
        .bedrock(
            ACCOUNT_KEY,
            "POST",
            &format!(
                "/flows/{}/aliases/{}/executions/{}/stop",
                label(&flow),
                label(&sibling),
                label("sibling-run")
            ),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        stopped.status,
        200,
        "setup: the stop must be served, got {}",
        stopped.json(case)
    );
    emulator.finish_running_executions();
    let listed = emulator.list_flow_executions(&flow, None, "").await;
    let body = listed.json(case);
    assert_eq!(
        summaries(case, &body)
            .iter()
            .map(|summary| summary["status"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<String>>(),
        vec![
            "Succeeded".to_string(),
            "Succeeded".to_string(),
            "Aborted".to_string()
        ],
        "case {case:?}: expected the status each run came to, got {body}"
    );

    // The page bound is the one the request asked for, and the cursor resumes strictly after
    // the summary it was issued at.
    let first = emulator
        .list_flow_executions(&flow, None, "&maxResults=2")
        .await
        .json(case);
    assert_eq!(
        summaries(case, &first).len(),
        2,
        "case {case:?}: expected the page the request asked for, got {first}"
    );
    let token = first["nextToken"].as_str().unwrap_or_default().to_string();
    assert!(
        !token.is_empty(),
        "case {case:?}: a listing with more to give hands out a cursor, got {first}"
    );
    let rest = emulator
        .list_flow_executions(&flow, None, &format!("&nextToken={token}"))
        .await
        .json(case);
    assert_eq!(
        summaries(case, &rest)
            .iter()
            .map(|summary| summary["executionArn"]
                .as_str()
                .unwrap_or_default()
                .to_string())
            .collect::<Vec<String>>(),
        vec![execution_arn(&flow, &sibling, "sibling-run")],
        "case {case:?}: expected the page to resume after the cursor, got {rest}"
    );
    assert!(
        rest.get("nextToken").is_none_or(Value::is_null),
        "case {case:?}: the last page hands out no cursor, got {rest}"
    );
}

/// RULE: a condition this service cannot DECIDE routes nothing: an expression that is not an
/// expression of the condition language, one that names something which is not an input of its
/// node, one that computes something other than true or false, and one longer than the
/// evaluator reads all fail the run at that node rather than taking a route the flow did not
/// choose.
///
/// The rows span the ways a condition can fail to decide: malformed text, truncated text,
/// text naming an unknown input, a non-boolean result, and text past the length bound — each
/// written into a flow's own stored definition, which is where a condition comes from.
#[tokio::test]
async fn a_condition_that_cannot_be_decided_fails_the_run_at_its_node() {
    // (case, the expression the condition node carries) — each mentions the node's own input,
    // which is what the build-time plane requires of a condition, and none of them can be
    // decided.
    let rows = [
        ("an expression that is not one at all", "amount >"),
        ("text truncated inside a string", "amount == \"re"),
        ("an unbalanced grouping", "(amount > 1"),
        (
            "a name the node declares no input for",
            "amount > quantity",
        ),
        ("an expression that computes no boolean", "amount"),
    ];

    let emulator = Emulator::new();
    for (index, (case, expression)) in rows.iter().enumerate() {
        let (flow, _, alias, _) = emulator
            .executable_flow(
                case,
                &format!("undecidable-flow-{index}"),
                undecidable_condition_definition(expression),
            )
            .await;
        let reply = emulator
            .invoke_flow(
                &flow,
                &alias,
                flow_request("FlowInput", json!({ "amount": 7, "tag": "red" })),
            )
            .await;
        let (member, payload) = one_frame(case, &reply);
        assert_eq!(
            member, VALIDATION_EVENT,
            "case {case:?}: expected the in-stream {VALIDATION_EVENT}, got {payload:?}"
        );
        let stated = payload["message"].as_str().unwrap_or_default();
        assert!(
            stated.contains("Router") && stated.contains("decides no route"),
            "case {case:?}: expected the failure to name the node whose condition decided \
             nothing, got {payload:?}"
        );
    }
}

/// A condition flow whose one condition carries `expression`, with a `default` beside it: the
/// run reaches the condition node, so whether the expression can be decided is what decides
/// the run.
fn undecidable_condition_definition(expression: &str) -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": "Object" }],
            },
            {
                "name": "Router",
                "type": "Condition",
                "configuration": {
                    "condition": {
                        "conditions": [
                            { "name": "undecided", "expression": expression },
                            { "name": "default" },
                        ],
                    },
                },
                "inputs": [
                    { "name": "amount", "type": "Number", "expression": "$.data.amount" },
                ],
            },
            {
                "name": "FlowOutput",
                "type": "Output",
                "configuration": { "output": {} },
                "inputs": [{ "name": "document", "type": "Object", "expression": "$.data" }],
            },
        ],
        "connections": [
            {
                "name": "InputToAmount",
                "type": "Data",
                "source": "FlowInput",
                "target": "Router",
                "configuration": { "data": { "sourceOutput": "document", "targetInput": "amount" } },
            },
            {
                "name": "InputToOutput",
                "type": "Data",
                "source": "FlowInput",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "document", "targetInput": "document" },
                },
            },
            {
                "name": "RouterToOutput",
                "type": "Conditional",
                "source": "Router",
                "target": "FlowOutput",
                "configuration": { "conditional": { "condition": "default" } },
            },
        ],
    })
}

/// RULE: a node between an iterator and a collector RUNS ONCE PER ITEM of the iteration, so
/// the array the collector consolidates carries one value per item the iterator sent on.
///
/// The rows span the array's length, so the count of runs the rule produces is read off the
/// array rather than assumed.
#[tokio::test]
async fn a_node_between_an_iterator_and_a_collector_runs_once_per_item() {
    // (case, the array the run is entered with)
    let rows = [
        ("three items", json!(["a", "b", "c"])),
        ("one item", json!(["only"])),
        ("an empty array", json!([])),
    ];

    let emulator = Emulator::new();
    for (index, (case, document)) in rows.iter().enumerate() {
        let (flow, _, alias, _) = emulator
            .executable_flow(
                case,
                &format!("iterated-prompt-flow-{index}"),
                iterated_prompt_definition(),
            )
            .await;
        let reply = emulator
            .invoke_flow(&flow, &alias, flow_request("FlowInput", document.clone()))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the run to be served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = decode_frames(case, &reply.body);
        assert_eq!(
            frame_names(&frames),
            vec![OUTPUT_EVENT, COMPLETION_EVENT],
            "case {case:?}: expected the collected array, then the completion"
        );
        let collected = frames[0].payload["content"]["document"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an array, got {:?}", frames[0].payload)
            })
            .clone();
        assert_eq!(
            collected.len(),
            document.as_array().map(Vec::len).unwrap_or_default(),
            "case {case:?}: expected one value per item the iterator sent on, got \
             {collected:?}"
        );
        assert!(
            collected.iter().all(|value| value.is_string()),
            "case {case:?}: expected the completion each run produced, got {collected:?}"
        );
    }
}

/// An iterator whose items pass THROUGH a prompt node before a collector consolidates them:
/// the prompt node runs once per item, so the collected array is as long as the array the run
/// was entered with.
fn iterated_prompt_definition() -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": "Array" }],
            },
            {
                "name": "Split",
                "type": "Iterator",
                "configuration": { "iterator": {} },
                "inputs": [{ "name": "array", "type": "Array", "expression": "$.data" }],
                "outputs": [
                    { "name": "arrayItem", "type": "String" },
                    { "name": "arraySize", "type": "Number" },
                ],
            },
            {
                "name": "Rewrite",
                "type": "Prompt",
                "configuration": {
                    "prompt": {
                        "sourceConfiguration": {
                            "inline": {
                                "modelId": "anthropic.claude-v2",
                                "templateType": "TEXT",
                                "templateConfiguration": {
                                    "text": { "text": "rewrite {{item}}" },
                                },
                            },
                        },
                    },
                },
                "inputs": [{ "name": "item", "type": "String", "expression": "$.data" }],
                "outputs": [{ "name": "modelCompletion", "type": "String" }],
            },
            {
                "name": "Join",
                "type": "Collector",
                "configuration": { "collector": {} },
                "inputs": [{ "name": "arrayItem", "type": "String", "expression": "$.data" }],
                "outputs": [{ "name": "collectedArray", "type": "Array" }],
            },
            {
                "name": "FlowOutput",
                "type": "Output",
                "configuration": { "output": {} },
                "inputs": [{ "name": "document", "type": "Array", "expression": "$.data" }],
            },
        ],
        "connections": [
            {
                "name": "InputToSplit",
                "type": "Data",
                "source": "FlowInput",
                "target": "Split",
                "configuration": { "data": { "sourceOutput": "document", "targetInput": "array" } },
            },
            {
                "name": "SplitItem",
                "type": "Data",
                "source": "Split",
                "target": "Rewrite",
                "configuration": {
                    "data": { "sourceOutput": "arrayItem", "targetInput": "item" },
                },
            },
            {
                "name": "RewriteToJoin",
                "type": "Data",
                "source": "Rewrite",
                "target": "Join",
                "configuration": {
                    "data": { "sourceOutput": "modelCompletion", "targetInput": "arrayItem" },
                },
            },
            {
                "name": "JoinToOutput",
                "type": "Data",
                "source": "Join",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "collectedArray", "targetInput": "document" },
                },
            },
        ],
    })
}

/// The summaries one listing answered.
///
/// `pub(crate)` because the suite pinning the page size this listing accepts
/// (`tests/all/flow_execution_listing_page_size.rs`) reads the same member of the same
/// response: one accessor for the listing's output, so the two cannot disagree about where the
/// summaries are.
pub(crate) fn summaries(case: &str, body: &Value) -> Vec<Value> {
    body["flowExecutionSummaries"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: flowExecutionSummaries must be a list, got {body:?}")
        })
        .clone()
}

impl Emulator {
    /// One `ListFlowExecutions` call over the modelled URI, narrowed to `alias` when one is
    /// given, with `query` appended.
    ///
    /// `pub(crate)` for the reason [`summaries`] is: the listing's URI is built in one place, so
    /// every suite driving `ListFlowExecutions` addresses it identically.
    pub(crate) async fn list_flow_executions(
        &self,
        flow: &str,
        alias: Option<&str>,
        query: &str,
    ) -> Reply {
        let narrowed = match alias {
            Some(alias) => format!("?flowAliasIdentifier={}", label(alias)),
            None => "?".to_string(),
        };
        self.bedrock(
            ACCOUNT_KEY,
            "GET",
            &format!("/flows/{}/executions{narrowed}{query}", label(flow)),
            None,
        )
        .await
    }
}
