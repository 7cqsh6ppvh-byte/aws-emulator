// SPDX-License-Identifier: CC0-1.0

//! The ORDER `InvokeFlow` judges one request in: what it resolves before it judges anything
//! else the request carries.
//!
//! The rule under test: `InvokeFlow` is modelled `@http(code: 200)` with a `@streaming`
//! `FlowResponseStream` that carries the service's modelled exceptions as event members
//! (`smithy_query(query="operation",operation="InvokeFlow")`), so a failure of an invocation
//! that has begun travels inside the stream. The RESOURCES the call addresses — the flow its
//! `flowIdentifier` names, the alias its `flowAliasIdentifier` names, and the version that
//! alias routes to — are resolved FIRST: a call naming one this plane does not hold has
//! nothing to invoke, so it ends the stream on `resourceNotFoundException` naming the type of
//! resource the lookup failed on, whatever else the request carries. A member of the request
//! that is judged against the flow — the execution whose conversation it asks to carry on,
//! the node its input is addressed to — can only be judged once the flow is known, so no such
//! judgement speaks over an unresolved resource.
//!
//! The rows span what the rule generalises over: which resource of the chain is the missing
//! one (the flow, and the alias of a flow this plane holds), each addressed by a bare
//! identifier and by an ARN, crossed with what else the request carries beside the input it
//! is required to carry (nothing, an `executionId` naming no conversation, `enableTrace`,
//! both, a `modelPerformanceConfiguration`, and an input addressed to a node name no
//! definition declares).
//!
//! The counterpart is the SAME set of extra members on a flow the plane does hold, prepared
//! and aliased: there each one earns its own outcome — the session refusal for an
//! `executionId`, the run's own events otherwise — which is what shows the ordering moved the
//! resolution ahead of those judgements rather than dropping them.

use serde_json::{json, Value};

use crate::agent_and_flow_invocations::{
    decode_frames, flow_request, frame_names, label, passthrough_definition, EVENT_STREAM,
};
use crate::agent_memory::{Emulator, Reply, REGION};

/// The `FlowResponseStream` member an unresolved resource travels under, which the frame
/// carries as its `:exception-type`.
const NOT_FOUND_EVENT: &str = "resourceNotFoundException";

/// See [`NOT_FOUND_EVENT`]: the member a fault in the request travels under.
const VALIDATION_EVENT: &str = "validationException";

/// See [`NOT_FOUND_EVENT`]: the member a failure of something the run DEPENDED on travels
/// under — an input that does not address the flow's own input node leaves that node without
/// the input the run depends on.
const DEPENDENCY_FAILED_EVENT: &str = "dependencyFailedException";

/// See [`NOT_FOUND_EVENT`]: the members a served run travels under.
const OUTPUT_EVENT: &str = "flowOutputEvent";

/// See [`NOT_FOUND_EVENT`]: the member that ends a served run.
const COMPLETION_EVENT: &str = "flowCompletionEvent";

/// The resource types the flow surface names in a not-found, spelled the way the build-time
/// model spells the resources themselves (`GetFlow`, `GetFlowAlias`).
const FLOW: &str = "Flow";

/// See [`FLOW`]: the alias of a flow, which the `flowAliasIdentifier` label addresses.
const FLOW_ALIAS: &str = "FlowAlias";

/// The sentence this plane's flow surface states for a resource a request addressed and
/// nothing resolved. Spelled here rather than read from the crate, so this suite pins the
/// wire text instead of asserting it against itself.
fn flow_resource_not_found(resource_type: &str) -> String {
    format!("Resource not found, type: {resource_type}")
}

/// The sentence an `executionId` naming no conversation this service is holding open is
/// refused with, which names the id the request carried. Spelled here for the same reason.
fn session_context_refusal(execution_id: &str) -> String {
    format!("Error retrieving session context: {execution_id}")
}

/// An `executionId` this service never issued, of the modelled `FlowExecutionId` form
/// (`@length(2, 100)`, `@pattern ^[0-9a-zA-Z._:-]+$`).
const UNISSUED_EXECUTION: &str = "never-issued-execution-01";

/// What ONE request carries beside the input it is required to carry: how the row is named,
/// and the members laid over the base body.
struct Extra {
    case: &'static str,
    /// The node the input is addressed to — the flow's own input node, except on the row
    /// that addresses one no definition declares.
    node: &'static str,
    /// Members merged into the request body.
    members: Value,
}

/// The input node every definition this suite uses declares
/// ([`passthrough_definition`]).
const INPUT_NODE: &str = "FlowInput";

/// Every shape of request this suite drives, beside the required input: nothing extra, the
/// members a caller may add, and an input addressed to a node no definition declares — each
/// one a thing the service judges AGAINST the flow, and so a thing that cannot be judged
/// before the flow resolves.
fn extras() -> Vec<Extra> {
    vec![
        Extra {
            case: "nothing beyond the input",
            node: INPUT_NODE,
            members: json!({}),
        },
        Extra {
            case: "an executionId naming no conversation",
            node: INPUT_NODE,
            members: json!({ "executionId": UNISSUED_EXECUTION }),
        },
        Extra {
            case: "a request that asks for the trace",
            node: INPUT_NODE,
            members: json!({ "enableTrace": true }),
        },
        Extra {
            case: "an executionId and the trace together",
            node: INPUT_NODE,
            members: json!({ "executionId": UNISSUED_EXECUTION, "enableTrace": true }),
        },
        Extra {
            case: "a model performance configuration",
            node: INPUT_NODE,
            members: json!({
                "modelPerformanceConfiguration": { "performanceConfig": { "latency": "standard" } },
            }),
        },
        Extra {
            case: "an input addressed to a node no definition declares",
            node: "NoSuchNode",
            members: json!({}),
        },
    ]
}

/// The request body of one row: the input the flow is entered with, plus that row's members.
fn body(extra: &Extra) -> Value {
    let mut body = flow_request(extra.node, json!({ "data": "hello" }));
    let Value::Object(members) = &extra.members else {
        panic!("case {:?}: the extra members are an object", extra.case);
    };
    for (name, value) in members {
        body[name] = value.clone();
    }
    body
}

/// Assert one answer IS an invocation that began: the modelled 200 on an event-stream body.
fn assert_stream(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: an invocation that has begun answers 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        reply.content_type, EVENT_STREAM,
        "case {case:?}: expected an event-stream body, got {:?}",
        reply.content_type
    );
}

/// RULE: the resources an `InvokeFlow` call addresses are resolved before anything else
/// about the request is judged, so a `flowIdentifier` or `flowAliasIdentifier` naming a
/// resource this plane does not hold ends the stream on `resourceNotFoundException` naming
/// that resource type — whatever else the request carries.
#[tokio::test]
async fn an_unresolved_resource_is_reported_whatever_else_the_request_carries() {
    let emulator = Emulator::new();
    let (held_flow, held_arn) = emulator
        .create_flow("order-held-flow", passthrough_definition())
        .await;
    emulator.prepare_flow("setup", &held_flow).await;
    let (held_alias, _) = emulator
        .create_flow_alias("setup", &held_flow, "DRAFT")
        .await;

    // (how the call is addressed, flowIdentifier, flowAliasIdentifier, the resource type the
    // lookup fails on) — every value satisfies its own modelled pattern.
    let addresses: Vec<(&str, String, String, &str)> = vec![
        (
            "a bare flow id the plane never minted",
            "FLOW123456".to_string(),
            held_alias.clone(),
            FLOW,
        ),
        (
            "a flow ARN naming a flow the plane never minted",
            format!("arn:aws:bedrock:{REGION}:000000000000:flow/FLOW123456"),
            held_alias.clone(),
            FLOW,
        ),
        (
            "a flow the plane holds, an alias it does not carry",
            held_flow.clone(),
            "ALIAS12345".to_string(),
            FLOW_ALIAS,
        ),
        (
            "a flow the plane holds, addressed by its ARN, with an unknown alias",
            held_arn.clone(),
            "ALIAS12345".to_string(),
            FLOW_ALIAS,
        ),
    ];

    for (addressed, flow, alias, resource_type) in addresses {
        for extra in extras() {
            let case = format!("{addressed}, carrying {}", extra.case);
            let reply = emulator
                .invoke_flow(&label(&flow), &label(&alias), body(&extra))
                .await;
            assert_stream(&case, &reply);
            let frames = decode_frames(&case, &reply.body);
            assert_eq!(
                frame_names(&frames),
                vec![NOT_FOUND_EVENT],
                "case {case:?}: expected the in-stream not-found event alone"
            );
            assert_eq!(
                frames[0].message_type, "exception",
                "case {case:?}: a modelled exception travels as an exception frame, got {:?}",
                frames[0].message_type
            );
            assert_eq!(
                frames[0].payload["message"].as_str(),
                Some(flow_resource_not_found(resource_type).as_str()),
                "case {case:?}: expected the not-found text naming the {resource_type} the \
                 lookup failed on, got {:?}",
                frames[0].payload
            );
        }
    }
}

/// RULE: a request whose resources DO resolve is judged on everything else it carries, so the
/// ordering above moved those judgements behind the resolution rather than dropping them: an
/// `executionId` naming no conversation this service holds open still ends the stream on
/// `validationException` naming that id, an input addressed to a node the flow does not
/// declare is still refused, and a request carrying neither is served the run's own events.
#[tokio::test]
async fn a_resolved_call_is_still_judged_on_what_the_request_carries() {
    let emulator = Emulator::new();
    let (flow, _, alias, _) = emulator
        .executable_flow(
            "a resolved call",
            "order-ready-flow",
            passthrough_definition(),
        )
        .await;

    for extra in extras() {
        let case = format!("a flow the plane holds, carrying {}", extra.case);
        let reply = emulator.invoke_flow(&flow, &alias, body(&extra)).await;
        assert_stream(&case, &reply);
        let frames = decode_frames(&case, &reply.body);
        let names = frame_names(&frames);

        // An `executionId` is the one extra of this table that refuses the call: it names a
        // conversation this service is not holding open, and nothing of the flow is run.
        let carries_execution = extra.members.get("executionId").is_some();
        let addresses_no_node = extra.node != INPUT_NODE;
        if carries_execution {
            assert_eq!(
                names,
                vec![VALIDATION_EVENT],
                "case {case:?}: expected the session refusal alone, got {names:?}"
            );
            assert_eq!(
                frames[0].payload["message"].as_str(),
                Some(session_context_refusal(UNISSUED_EXECUTION).as_str()),
                "case {case:?}: expected the refusal to name the id the request carried, got \
                 {:?}",
                frames[0].payload
            );
            continue;
        }
        if addresses_no_node {
            // The input names no node of this flow, so the flow's own input node is left
            // without the input the run depends on: one refusal event of that class, and no
            // output.
            assert_eq!(
                names,
                vec![DEPENDENCY_FAILED_EVENT],
                "case {case:?}: expected the input-node refusal alone, got {names:?}"
            );
            assert_eq!(
                frames[0].payload["resourceName"].as_str(),
                Some(INPUT_NODE),
                "case {case:?}: expected the refusal to name the dependency, got {:?}",
                frames[0].payload
            );
            assert_eq!(
                frames[0].message_type, "exception",
                "case {case:?}: a modelled exception travels as an exception frame, got {:?}",
                frames[0].message_type
            );
            continue;
        }
        // Everything else is a served run: the value leaves the flow and the run ends.
        assert!(
            names.contains(&OUTPUT_EVENT) && names.last() == Some(&COMPLETION_EVENT),
            "case {case:?}: expected the run's own events, got {names:?}"
        );
        assert!(
            frames.iter().all(|frame| frame.message_type == "event"),
            "case {case:?}: a served run carries no exception frame, got {names:?}"
        );
    }
}
