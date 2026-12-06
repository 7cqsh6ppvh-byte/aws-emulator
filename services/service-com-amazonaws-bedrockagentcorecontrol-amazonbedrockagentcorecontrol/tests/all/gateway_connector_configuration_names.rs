// SPDX-License-Identifier: CC0-1.0

//! What a gateway target backed by a BUILT-IN CONNECTOR may name in its per-tool
//! configurations, judged where the configuration is submitted.
//!
//! Each test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handler are all exercised against one shared engine.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > A per-tool configuration of a connector target is what one tool is provisioned with, so
//! > every entry of `configurations` has to name an operation the named connector PROVIDES: a
//! > write — the create or the update — carrying an entry that names anything else is refused
//! > the operation's modelled `ValidationException` (HTTP 400) whose message states
//! > `Connector target validation failed: Configuration '<name>': not found in connector.`
//! > with the rejected entry's own `name` copied verbatim from the request as its only
//! > variable part, with the entry's own path in the `fieldList`, and nothing of it is
//! > stored. A `connectorId` naming no connector this emulator carries is judged on nothing,
//! > because which operations it provides is not known here.
//!
//! The rows differ along what the rule generalises over: WHICH name is outside the
//! connector's set (another operation of the connected service, one of another service, a
//! tool name of another connector, one differing from a provided operation only in case, one
//! spelling the other characters `ConnectorConfiguration.name`'s pattern admits, one as long
//! as its `length` allows), WHERE in the list the offending entry sits, how many entries the
//! list carries, and whether a pin accompanies it — and, for the served rows, which
//! operations of the connector are named.
//!
//! Sources: `smithy_query(query="shape",
//! shape="ConnectorTargetConfiguration,ConnectorConfiguration,ConnectorSource,ValidationException")`
//! for the configuration and the refusal's own shape, and the operations of the Step
//! Functions model the built-in `states` connector integrates
//! (`smithy_query(query="list_operations",
//! model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json")`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The Region every row signs for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GatewayRole";

/// The `connectorId` of the built-in Step Functions connector.
const CONNECTOR_ID: &str = "states";

/// The terminal status the clock owes a freshly created gateway and target
/// (`smithy_query(query="shape",shape="GatewayStatus,TargetStatus")`).
const READY: &str = "READY";

/// How long a poll loop keeps looking for a clock-owed transition before giving up.
/// Generous on purpose: the loop waits for the CONDITION, and the span this service gives the
/// gateway family is far shorter than this on any host.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// Operations the `states` connector PROVIDES as tools, which a configuration may name.
const PROVIDED: [&str; 3] = ["StartExecution", "DescribeExecution", "SendTaskSuccess"];

/// Why the offending entry is reported, in the `fieldList` entry the refusal carries for it.
const NOT_PROVIDED: &str = "names a tool the connector does not provide";

/// A name as long as `ConnectorConfiguration.name` admits — `length` max 64, pattern
/// `^[a-zA-Z][a-zA-Z0-9_-]*$` (`smithy_query(query="shape",shape="ConnectorConfiguration")`) —
/// so the refusal is seen to state the whole submitted name rather than a clipped one.
const LONGEST_NAME: &str = "Z23456789_123456789-123456789_123456789-123456789_123456789-1234";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        );
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code `restJson1` puts in the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One per-tool configuration of a connector target: the tool it configures, and the pin it
/// carries for one — `None` for an entry that pins nothing.
fn configured(name: &str, pinned: Option<Value>) -> Value {
    let mut entry = json!({ "name": name });
    if let Some(pinned) = pinned {
        entry["parameterValues"] = pinned;
    }
    entry
}

/// A target configuration naming the connector `connector_id`, with these per-tool entries —
/// `None` for a configuration that states none at all.
fn connector_configuration(connector_id: &str, configurations: Option<Vec<Value>>) -> Value {
    let mut connector = json!({"source": {"connectorId": connector_id}});
    if let Some(configurations) = configurations {
        connector["configurations"] = Value::Array(configurations);
    }
    json!({"mcp": {"connector": connector}})
}

/// What a write of a target has to be told to authenticate to the API it calls as, which
/// every MCP target's own write defines (`crate::gateway_target_update_validation` is the
/// suite about that member).
fn credential_providers() -> Value {
    json!([{"credentialProviderType": "CALLER_IAM_CREDENTIALS"}])
}

/// The whole sentence a refusal of the entry submitted under `name` carries: the fixed text
/// of the API's own report that a target configuration failed this check, with the rejected
/// entry's `name` as its only variable part.
fn refusal_message(name: &str) -> String {
    format!("Connector target validation failed: Configuration '{name}': not found in connector.")
}

/// The `fieldList` path the entry at `index` is reported under.
fn field_name(index: usize) -> String {
    format!("targetConfiguration.mcp.connector.configurations[{index}].name")
}

/// Read the gateway again until it reports `READY`, or the deadline passes: the transition is
/// the clock's, so the loop looks for the CONDITION rather than waiting a fixed time.
async fn gateway_ready(router: &MultiServiceRouter, gateway_id: &str) {
    let started = Instant::now();
    loop {
        let (_, read) = send(router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
        if text(&read, "status") == READY || started.elapsed() > POLL_DEADLINE {
            return;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The same loop for a target.
async fn target_ready(router: &MultiServiceRouter, gateway_id: &str, target_id: &str) -> Value {
    let started = Instant::now();
    loop {
        let (_, read) = send(
            router,
            "GET",
            &format!("/gateways/{gateway_id}/targets/{target_id}/"),
            None,
        )
        .await;
        if text(&read, "status") == READY || started.elapsed() > POLL_DEADLINE {
            return read;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Create a gateway, wait for the clock-owed `CREATING` -> `READY` transition, and answer its
/// `gatewayId`.
async fn settled_gateway(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "POST",
        "/gateways/",
        Some(&json!({
            "name": name,
            "roleArn": ROLE_ARN,
            "protocolType": "MCP",
            "authorizerType": "AWS_IAM",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup {name:?}: CreateGateway must succeed, got {status} ({created})"
    );
    let gateway_id = text(&created, "gatewayId");
    gateway_ready(router, &gateway_id).await;
    gateway_id
}

/// The `targetId`s the gateway holds.
async fn target_ids(router: &MultiServiceRouter, gateway_id: &str) -> Vec<String> {
    let (status, listed) = send(
        router,
        "GET",
        &format!("/gateways/{gateway_id}/targets/?maxResults=50"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup ListGatewayTargets: expected HTTP 200, got {status} ({listed})"
    );
    listed
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|target| target.get("targetId").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect()
}

/// One row of the refused table: the configuration entries, the name the refusal must state
/// and the position it must report it at.
struct Refused {
    case: &'static str,
    configurations: Vec<Value>,
    tool: &'static str,
    index: usize,
}

/// The configurations a write is refused for, spanning which name is outside the connector's
/// set, where in the list it sits, how long the list is and whether a pin accompanies it.
fn refused_rows() -> Vec<Refused> {
    vec![
        Refused {
            case: "another operation of the connected service, pinned",
            configurations: vec![configured(
                "UpdateStateMachine",
                Some(json!({"stateMachineArn":
                    "arn:aws:states:us-west-2:000000000000:stateMachine:pinned"})),
            )],
            tool: "UpdateStateMachine",
            index: 0,
        },
        Refused {
            case: "an operation of the connected service the connector leaves out",
            configurations: vec![configured("CreateActivity", None)],
            tool: "CreateActivity",
            index: 0,
        },
        Refused {
            case: "a tool name of another connector entirely",
            configurations: vec![configured("webSearch", None)],
            tool: "webSearch",
            index: 0,
        },
        Refused {
            case: "the second entry of a list whose first entry is provided",
            configurations: vec![
                configured(PROVIDED[0], None),
                configured("DeleteStateMachine", None),
            ],
            tool: "DeleteStateMachine",
            index: 1,
        },
        Refused {
            case: "the third entry of a longer list, the others provided",
            configurations: vec![
                configured(PROVIDED[0], None),
                configured(PROVIDED[1], None),
                configured("TagResource", None),
            ],
            tool: "TagResource",
            index: 2,
        },
        Refused {
            case: "the first of two entries outside the set, which is the one reported",
            configurations: vec![
                configured("ListActivities", None),
                configured("DeleteActivity", None),
            ],
            tool: "ListActivities",
            index: 0,
        },
        Refused {
            case: "a name differing from a provided operation only in case",
            configurations: vec![configured("startexecution", None)],
            tool: "startexecution",
            index: 0,
        },
        Refused {
            case: "a name spelled with the other characters the member's pattern admits",
            configurations: vec![configured("Start_Execution-2", None)],
            tool: "Start_Execution-2",
            index: 0,
        },
        Refused {
            case: "a name as long as the member's length admits",
            configurations: vec![configured(LONGEST_NAME, None)],
            tool: LONGEST_NAME,
            index: 0,
        },
    ]
}

/// RULE: `CreateGatewayTarget` refuses a connector configuration naming an operation the
/// connector does not provide, and stores nothing for it.
#[tokio::test]
async fn a_create_naming_an_operation_outside_the_connector_is_refused() {
    let router = router();
    let gateway_id = settled_gateway(&router, "connectorcreate").await;

    for (index, row) in refused_rows().into_iter().enumerate() {
        let case = row.case;
        let (status, refused) = send(
            &router,
            "POST",
            &format!("/gateways/{gateway_id}/targets/"),
            Some(&json!({
                "name": format!("outside{index}"),
                "targetConfiguration":
                    connector_configuration(CONNECTOR_ID, Some(row.configurations)),
            })),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected HTTP 400 ValidationException, got {status} {} ({refused})",
            error_code(&refused)
        );
        assert_eq!(
            text(&refused, "message"),
            refusal_message(row.tool),
            "case {case:?}: expected the refusal to state the submitted configuration name as \
             not found in the connector, got {refused}"
        );
        assert_eq!(
            refused.get("fieldList"),
            Some(&json!([{"name": field_name(row.index), "message": NOT_PROVIDED}])),
            "case {case:?}: expected the offending entry's own path in the fieldList, got \
             {refused}"
        );
    }

    // Nothing a refused create carried was stored: the gateway holds no target at all.
    let held = target_ids(&router, &gateway_id).await;
    assert!(
        held.is_empty(),
        "case \"after every refused create\": expected the gateway to hold no target, got \
         {held:?}"
    );
}

/// RULE: `UpdateGatewayTarget` makes the same judgement, and leaves the stored configuration
/// as it was.
#[tokio::test]
async fn an_update_naming_an_operation_outside_the_connector_is_refused() {
    let router = router();
    let gateway_id = settled_gateway(&router, "connectorupdate").await;
    let stored = connector_configuration(
        CONNECTOR_ID,
        Some(PROVIDED.iter().map(|name| configured(name, None)).collect()),
    );
    let (status, created) = send(
        &router,
        "POST",
        &format!("/gateways/{gateway_id}/targets/"),
        Some(&json!({
            "name": "wf",
            "targetConfiguration": stored,
            "credentialProviderConfigurations": credential_providers(),
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup CreateGatewayTarget: expected HTTP 202, got {status} ({created})"
    );
    let target_id = text(&created, "targetId");
    let settled = target_ready(&router, &gateway_id, &target_id).await;
    let before = settled.get("targetConfiguration").cloned();

    for row in refused_rows() {
        let case = row.case;
        let (status, refused) = send(
            &router,
            "PUT",
            &format!("/gateways/{gateway_id}/targets/{target_id}/"),
            Some(&json!({
                "name": "wf",
                "targetConfiguration":
                    connector_configuration(CONNECTOR_ID, Some(row.configurations)),
                "credentialProviderConfigurations": credential_providers(),
            })),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected HTTP 400 ValidationException from the update, got {status} \
             {} ({refused})",
            error_code(&refused)
        );
        assert_eq!(
            text(&refused, "message"),
            refusal_message(row.tool),
            "case {case:?}: expected the update's refusal to state the submitted configuration \
             name as not found in the connector, got {refused}"
        );
    }

    let (_, read) = send(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/targets/{target_id}/"),
        None,
    )
    .await;
    assert_eq!(
        read.get("targetConfiguration").cloned(),
        before,
        "case \"after every refused update\": expected the stored configuration to be \
         unchanged, got {read}"
    );
}

/// RULE: a configuration whose every entry names an operation the connector PROVIDES is
/// served and stored — and so is one naming a connector this emulator does not carry, which
/// is judged on nothing.
#[tokio::test]
async fn a_configuration_the_connector_provides_is_served_and_read_back() {
    let router = router();
    let gateway_id = settled_gateway(&router, "connectorserved").await;

    // (case, the connectorId, the entries)
    let rows: Vec<(&str, &str, Option<Vec<Value>>)> = vec![
        (
            "one provided operation",
            CONNECTOR_ID,
            Some(vec![configured(PROVIDED[0], None)]),
        ),
        (
            "every provided operation named above, one of them pinned",
            CONNECTOR_ID,
            Some(vec![
                configured(
                    PROVIDED[0],
                    Some(json!({"stateMachineArn":
                        "arn:aws:states:us-west-2:000000000000:stateMachine:pinned"})),
                ),
                configured(PROVIDED[1], None),
                configured(PROVIDED[2], None),
            ]),
        ),
        (
            "no per-tool configuration at all, so nothing to judge",
            CONNECTOR_ID,
            None,
        ),
        (
            "a connector this emulator does not carry, whose tools are not known here",
            "bedrock-knowledge-bases",
            Some(vec![configured("retrieve", None)]),
        ),
    ];

    for (index, (case, connector_id, configurations)) in rows.into_iter().enumerate() {
        let configuration = connector_configuration(connector_id, configurations);
        let (status, created) = send(
            &router,
            "POST",
            &format!("/gateways/{gateway_id}/targets/"),
            Some(&json!({
                "name": format!("served{index}"),
                "targetConfiguration": configuration.clone(),
            })),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202, got {status} ({created})"
        );
        let target_id = text(&created, "targetId");
        let settled = target_ready(&router, &gateway_id, &target_id).await;
        assert_eq!(
            (
                text(&settled, "status").as_str(),
                settled.get("targetConfiguration")
            ),
            (READY, Some(&configuration)),
            "case {case:?}: expected the stored target to report the configuration it was \
             created with, got {settled}"
        );
    }
}
