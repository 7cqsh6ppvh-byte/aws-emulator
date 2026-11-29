// SPDX-License-Identifier: CC0-1.0

//! A Bedrock flow whose `LambdaFunction` node's work IS a Lambda function's own run, across
//! the services that own the two halves: the Bedrock Agent build-time plane holds the flow,
//! the Bedrock Agent runtime plane runs it, and Lambda runs the function.
//!
//! RULE: a `LambdaFunction` node "invokes an Lambda function"
//! (`smithy_query(query="shape",shape="LambdaFunctionFlowNodeConfiguration")`), so running one
//! is a REAL invocation of the function its configuration names: what the function returns is
//! the value the node hands on, and a function whose run ends in an error fails the node — the
//! flow reports which node did not produce a value and the execution comes to `Failed`.
//! Nothing is synthesised for a function that did not answer.
//!
//! Two services have to agree for that to hold (the event the node builds, and the response
//! the function's own run produces), so this is the suite that can pin it: the per-node rules
//! of the walk itself are the runtime plane's own, in
//! `services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/tests/all/flow_node_execution.rs`.
//!
//! The two rows span what the rule generalises over: a function that RETURNS (the node's output
//! is its response, member for member) and one that RAISES (the node fails, and the run with
//! it).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here signs for, which is also the one the shared function-creating
/// helper deploys in (`appsync_lambda_data_source_and_authorizer`), so the ARN it answers names
/// a function of this Region.
const REGION: &str = "us-east-1";

/// The long-term key every emulator publishes: the account's own identity, which every
/// operation of these planes allows.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The working version of a flow, which the alias below routes to.
const DRAFT: &str = "DRAFT";

/// An IAM role ARN matching the build-time plane's modelled `FlowExecutionRoleArn`.
const FLOW_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForFlows";

/// How long a wait on something the clock owes keeps looking before giving up, and how often
/// it looks again. Generous: what is waited for is due in well under a second, and the loop
/// ends as soon as it holds.
const BUDGET: Duration = Duration::from_secs(60);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the returning row's node invokes: it reads the node and the inputs out of the
/// event the flow built for it and answers a document of its own.
const RETURNING_HANDLER: &str = r#"
def handler(event, context):
    node = event["node"]
    values = {entry["name"]: entry["value"] for entry in node["inputs"]}
    return {
        "shouted": str(values.get("payload")).upper(),
        "node": node["name"],
        "messageVersion": event["messageVersion"],
    }
"#;

/// The handler the failing row's node invokes: its run RAISES, so the function answers with a
/// function error and the node has no value to hand on.
const FAILING_HANDLER: &str = r#"
def handler(event, context):
    raise RuntimeError("this node's function refused the event")
"#;

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it for the binary:
/// the flow planes, Lambda, IAM and the CloudFormation that archives the handler's inline
/// source into the deployment package the function is created from.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite signs nothing: the `Authorization` header carries only the credential scope,
    // which is where a service reads the caller's access key id and region from.
    router.set_request_authentication(false);
    router
}

/// One restJson1 call to either Bedrock plane, returning `(status, body)`.
async fn bedrock(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(value) => Bytes::from(serde_json::to_vec(&value).expect("the test body serializes")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/bedrock/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(payload)
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same, over the event-stream surface `InvokeFlow` answers on: the frames of the body as
/// text, which is where the names and the payloads of the events it carries are readable.
async fn invoke_flow(router: &MultiServiceRouter, flow: &str, alias: &str, body: Value) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("/flows/{flow}/aliases/{alias}"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/bedrock/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the test body serializes"),
        ))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "InvokeFlow must answer 200, got {:?}",
        String::from_utf8_lossy(response.body())
    );
    String::from_utf8_lossy(&response.into_body()).into_owned()
}

/// A flow whose input node leads into a `LambdaFunction` node naming `function`, and on to the
/// flow's output node: the node's `codeHookInput` carries the document the run was entered
/// with, and its `functionResponse` output carries what the function returned.
fn lambda_node_definition(function: &str) -> Value {
    json!({
        "nodes": [
            {
                "name": "FlowInput",
                "type": "Input",
                "configuration": { "input": {} },
                "outputs": [{ "name": "document", "type": "Object" }],
            },
            {
                "name": "ShoutNode",
                "type": "LambdaFunction",
                "configuration": { "lambdaFunction": { "lambdaArn": function } },
                "inputs": [{ "name": "payload", "type": "String", "expression": "$.data.say" }],
                "outputs": [{ "name": "functionResponse", "type": "Object" }],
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
                "name": "InputToNode",
                "type": "Data",
                "source": "FlowInput",
                "target": "ShoutNode",
                "configuration": {
                    "data": { "sourceOutput": "document", "targetInput": "payload" },
                },
            },
            {
                "name": "NodeToOutput",
                "type": "Data",
                "source": "ShoutNode",
                "target": "FlowOutput",
                "configuration": {
                    "data": { "sourceOutput": "functionResponse", "targetInput": "document" },
                },
            },
        ],
    })
}

/// A flow created and PREPARED through the build-time plane's own operations, with an alias
/// routing to the version it prepared: `(flowId, aliasId)`.
///
/// The preparation is owed by that plane's clock, so this LOOKS until the flow reports a
/// terminal status rather than sleeping a span on its behalf.
async fn prepared_flow(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    definition: Value,
) -> (String, String) {
    let (status, created) = bedrock(
        router,
        "POST",
        "/flows/",
        Some(json!({
            "name": name,
            "executionRoleArn": FLOW_ROLE,
            "definition": definition,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: setup CreateFlow must answer 201, got {status} with {created}"
    );
    let flow_id = created["id"].as_str().expect("a minted flowId").to_string();

    let (status, prepared) =
        bedrock(router, "POST", &format!("/flows/{flow_id}/"), Some(json!({}))).await;
    assert_eq!(
        status, 202,
        "case {case:?}: setup PrepareFlow must answer 202, got {status} with {prepared}"
    );
    let deadline = Instant::now() + BUDGET;
    let read = loop {
        let (_, read) = bedrock(router, "GET", &format!("/flows/{flow_id}"), None).await;
        if read["status"].as_str() != Some("Preparing") || Instant::now() >= deadline {
            break read;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        read["status"].as_str(),
        Some("Prepared"),
        "case {case:?}: setup PrepareFlow must bring the flow to Prepared, got {read}"
    );

    let (status, alias) = bedrock(
        router,
        "POST",
        &format!("/flows/{flow_id}/aliases/"),
        Some(json!({
            "name": "deployed",
            "routingConfiguration": [{ "flowVersion": DRAFT }],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: setup CreateFlowAlias must answer 201, got {status} with {alias}"
    );
    (
        flow_id,
        alias["id"].as_str().expect("a minted aliasId").to_string(),
    )
}

/// A `LambdaFunction` node's output IS what the function it names returned, and the event the
/// node invoked it with carries the node and the inputs that reached it.
#[tokio::test]
async fn a_lambda_node_hands_on_what_its_function_returned() {
    let case = "a function that returns";
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "flow-shout-handler",
        RETURNING_HANDLER,
    )
    .await;
    let (flow, alias) =
        prepared_flow(&router, case, "lambda-node-flow", lambda_node_definition(&function)).await;

    let frames = invoke_flow(
        &router,
        &flow,
        &alias,
        json!({
            "inputs": [{
                "nodeName": "FlowInput",
                "nodeOutputName": "document",
                "content": { "document": { "say": "hello" } },
            }],
        }),
    )
    .await;
    // The frames of an event stream carry their `:event-type` header and their payload as
    // plain bytes, so what the flow delivered is readable in the body.
    assert!(
        frames.contains("flowOutputEvent") && frames.contains("flowCompletionEvent"),
        "case {case:?}: expected the output the run delivered and the completion, got {frames:?}"
    );
    assert!(
        frames.contains("\"shouted\":\"HELLO\""),
        "case {case:?}: expected the node's output to be the function's own response, got \
         {frames:?}"
    );
    assert!(
        frames.contains("\"node\":\"ShoutNode\"") && frames.contains("\"messageVersion\":\"1.0\""),
        "case {case:?}: expected the function to have read the node and the message version \
         out of the event the flow built, got {frames:?}"
    );
}

/// A `LambdaFunction` node whose function's run ENDS IN AN ERROR fails: the execution comes to
/// `Failed`, its error names that node, and the flow's own failure event says the node's
/// execution failed.
#[tokio::test]
async fn a_lambda_node_whose_function_raises_fails_the_run() {
    let case = "a function that raises";
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "flow-refusing-handler",
        FAILING_HANDLER,
    )
    .await;
    let (flow, alias) = prepared_flow(
        &router,
        case,
        "lambda-failing-flow",
        lambda_node_definition(&function),
    )
    .await;

    let (status, started) = bedrock(
        &router,
        "POST",
        &format!("/flows/{flow}/aliases/{alias}/executions"),
        Some(json!({
            "flowExecutionName": "refused-run",
            "inputs": [{
                "nodeName": "FlowInput",
                "nodeOutputName": "document",
                "content": { "document": { "say": "hello" } },
            }],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the start to be served, got {status} with {started}"
    );

    // The end of the run is owed by the runtime plane's clock, so this looks until the
    // execution reports a terminal status.
    let deadline = Instant::now() + BUDGET;
    let read = loop {
        let (_, read) = bedrock(
            &router,
            "GET",
            &format!("/flows/{flow}/aliases/{alias}/executions/refused-run"),
            None,
        )
        .await;
        if read["status"].as_str() != Some("Running") || Instant::now() >= deadline {
            break read;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        (read["status"].as_str(), read["errors"][0]["nodeName"].as_str()),
        (Some("Failed"), Some("ShoutNode")),
        "case {case:?}: expected the run to have failed at the node whose function raised, \
         got {read}"
    );
    assert!(
        read["errors"][0]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("function error"),
        "case {case:?}: expected the error to say the function's run ended in an error, got \
         {read}"
    );

    let (status, events) = bedrock(
        &router,
        "GET",
        &format!("/flows/{flow}/aliases/{alias}/executions/refused-run/events?eventType=Flow"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the events of the run to be listed, got {status} with {events}"
    );
    let failure = events["flowExecutionEvents"]
        .as_array()
        .and_then(|listed| {
            listed
                .iter()
                .find_map(|event| event.get("flowFailureEvent"))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected a flow failure event, got {events}"));
    assert_eq!(
        (
            failure["errorCode"].as_str(),
            failure["errorMessage"].as_str()
        ),
        (Some("DEPENDENCY_FAILED"), Some("Node ShoutNode execution failed")),
        "case {case:?}: expected the flow's failure to name the node whose execution failed, \
         got {failure}"
    );
}
