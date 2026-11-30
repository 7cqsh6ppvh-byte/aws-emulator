// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a caller hears when a gateway that cannot take a write of its RULES is
//! asked for one anyway, and in what ORDER that answer is decided.
//!
//! Each row drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers all answer.
//!
//! RULE 1: an operation that writes one of a gateway's rules is decided on the PARENT
//! gateway's lifecycle status BEFORE the `ruleId` the request carries is resolved. While the
//! gateway reports anything other than the status it settles into, the answer is the modelled
//! `ValidationException` (HTTP 400,
//! `smithy_query(query="operation",operation="DeleteGatewayRule,UpdateGatewayRule")`) naming
//! the gateway the path addressed and the status it is in — whatever the `ruleId` beside it
//! names, a rule the gateway holds or one it never minted. The rows differ along what the
//! rule generalises over: the operation asked for, the non-terminal `GatewayStatus` the
//! gateway is in and how it got there (`smithy_query(query="shape",shape="GatewayStatus")`),
//! and whether the rule named is one the gateway holds.
//!
//! RULE 2: the gateway's status is a PRECONDITION and not a lookup failure, so the rule
//! lookup — the modelled `ResourceNotFoundException` (HTTP 404) — is reached only once the
//! gateway reports the status it settles into, where the same requests are answered on the
//! rule they name: the modelled 404 for one the gateway does not hold, acceptance for one it
//! does.
//!
//! The order is the gateway family's and not one operation's, so it is asserted over BOTH
//! families of child a gateway holds — its rules and its targets — each refused in its own
//! family's sentence.
//!
//! Every status under test is held open through the due instant the service itself stores, so
//! no row here depends on how fast this host dispatches a call.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::{
    state, EmulatedService,
};

/// The Region the rows sign for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GatewayRole";

/// A `ruleId` inside `GatewayRuleId`'s published pattern
/// `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$` that nothing here mints.
const ABSENT_RULE_ID: &str = "0a1b2c3d-4e5f-6a7b-8c9d-ef0123456789";

/// The status a gateway settles into, which is the one that admits a write of its rules
/// (`smithy_query(query="shape",shape="GatewayStatus")`).
const READY: &str = "READY";

/// How far into the future a held due instant is pushed, so the status under test is the one
/// the stored instant implies for as long as the row needs it.
const WELL_INTO_THE_FUTURE: Duration = Duration::from_secs(3600);

/// This service's store, as the engine hands it out.
type Store = state::ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState;

fn router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

/// One answer: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        },
    }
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

/// A `CreateGateway` body for `name`.
fn gateway_body(name: &str) -> Value {
    json!({"name": name, "roleArn": ROLE_ARN, "authorizerType": "AWS_IAM"})
}

/// One rule this service will store: the two members `CreateGatewayRule` makes `@required`,
/// at a priority inside `GatewayRulePriority`'s published `@range 1..1000000`.
fn rule_body(priority: i64) -> Value {
    json!({
        "priority": priority,
        "actions": [{"routeToTarget": {"staticRoute": {"targetName": "orders"}}}],
    })
}

/// Create a gateway and hand back its `gatewayId`, while the clock still owes it its
/// transition out of `CREATING`.
async fn create_gateway(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(router, "POST", "/gateways/", Some(&gateway_body(name))).await;
    assert_eq!(
        (created.status, text(&created.body, "status").as_str()),
        (202, "CREATING"),
        "setup {name:?}: CreateGateway must be accepted and leave the gateway in CREATING, got \
         {} {} ({})",
        created.status,
        text(&created.body, "status"),
        created.body
    );
    text(&created.body, "gatewayId")
}

/// Make every clock-owed transition of `id` and of the rules it holds fall due, so the next
/// request materialises the settled status without waiting a span out on the wall clock.
///
/// Writes only the due instants the service itself stores.
fn settle_now(engine: &Arc<engine::InMemoryEngine>, id: &str) {
    let store = engine.state::<Store>();
    let mut store = store.lock();
    let gateway = store
        .gateways
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the gateway {id:?} this test created"));
    let past = SystemTime::now() - Duration::from_millis(1);
    gateway.settles_at = past;
    for rule in gateway.rules.values_mut() {
        rule.settles_at = past;
    }
}

/// Push the gateway's clock-owed transition, and the removal an accepted deletion owes it,
/// well into the future — so the transient status under test is the one the STORED instant
/// implies rather than one the row outran.
fn hold_transient(engine: &Arc<engine::InMemoryEngine>, id: &str) {
    let store = engine.state::<Store>();
    let mut store = store.lock();
    let gateway = store
        .gateways
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the gateway {id:?} this test created"));
    let later = SystemTime::now() + WELL_INTO_THE_FUTURE;
    gateway.settles_at = later;
    if gateway.removal_due_at.is_some() {
        gateway.removal_due_at = Some(later);
    }
}

/// Create one rule on a gateway that admits one, and hand back its `ruleId`.
async fn create_rule(
    router: &MultiServiceRouter,
    gateway_id: &str,
    priority: i64,
    case: &str,
) -> String {
    let created = send(
        router,
        "POST",
        &format!("/gateways/{gateway_id}/rules"),
        Some(&rule_body(priority)),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup {case:?}: a gateway that admits a rule must take it, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "ruleId")
}

/// One operation that WRITES a gateway's rules and names one of them in its request.
struct Mutation {
    /// The operation's name, which names the row.
    operation: &'static str,
    method: &'static str,
    /// The request this operation makes of `gateway` for `rule`.
    request: fn(&str, &str) -> (String, Option<Value>),
}

/// Every operation of this service that carries a `ruleId` and CHANGES the rule it names.
fn mutations() -> [Mutation; 2] {
    [
        Mutation {
            operation: "DeleteGatewayRule",
            method: "DELETE",
            request: |gateway, rule| (format!("/gateways/{gateway}/rules/{rule}"), None),
        },
        Mutation {
            operation: "UpdateGatewayRule",
            method: "PATCH",
            request: |gateway, rule| {
                (
                    format!("/gateways/{gateway}/rules/{rule}"),
                    Some(json!({"description": "rerouted by the row"})),
                )
            },
        },
    ]
}

/// How a row's gateway left the status that admits a write of its rules, and what it reports
/// once it has: every non-terminal `GatewayStatus` a caller of this emulator can drive it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifecycle {
    /// A gateway the clock has not finished creating.
    JustCreated,
    /// A gateway with an update in flight.
    UpdateInFlight,
    /// A gateway whose own deletion has been accepted.
    DeletionAccepted,
}

impl Lifecycle {
    /// The `GatewayStatus` token the gateway reports.
    fn status(self) -> &'static str {
        match self {
            Lifecycle::JustCreated => "CREATING",
            Lifecycle::UpdateInFlight => "UPDATING",
            Lifecycle::DeletionAccepted => "DELETING",
        }
    }

    /// That token as this service spells it in the sentence that talks ABOUT the status.
    fn in_prose(self) -> &'static str {
        match self {
            Lifecycle::JustCreated => "Creating",
            Lifecycle::UpdateInFlight => "Updating",
            Lifecycle::DeletionAccepted => "Deleting",
        }
    }
}

/// Bring a gateway into `lifecycle`, with one rule on it when `with_rule`, and hand back
/// `(gatewayId, the ruleId the row addresses)`.
///
/// A rule can only be minted while the gateway admits one, so a row that wants the gateway to
/// HOLD the rule mints it first and moves the gateway afterwards; a row that does not
/// addresses an id the gateway never minted.
async fn gateway_in(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    lifecycle: Lifecycle,
    with_rule: bool,
    case: &str,
) -> (String, String) {
    let gateway_id = create_gateway(router, name).await;
    if lifecycle != Lifecycle::JustCreated {
        settle_now(engine, &gateway_id);
    }

    let rule_id = if with_rule {
        let rule_id = create_rule(router, &gateway_id, 5, case).await;
        settle_now(engine, &gateway_id);
        rule_id
    } else {
        ABSENT_RULE_ID.to_string()
    };

    match lifecycle {
        Lifecycle::JustCreated => {}
        Lifecycle::UpdateInFlight => {
            let updated = send(
                router,
                "PUT",
                &format!("/gateways/{gateway_id}/"),
                Some(&gateway_body(name)),
            )
            .await;
            assert_eq!(
                (updated.status, text(&updated.body, "status").as_str()),
                (202, lifecycle.status()),
                "setup {case:?}: UpdateGateway must leave the gateway in {}, got {} {} ({})",
                lifecycle.status(),
                updated.status,
                text(&updated.body, "status"),
                updated.body
            );
        }
        Lifecycle::DeletionAccepted => {
            let deleted = send(router, "DELETE", &format!("/gateways/{gateway_id}/"), None).await;
            assert_eq!(
                (deleted.status, text(&deleted.body, "status").as_str()),
                (202, lifecycle.status()),
                "setup {case:?}: DeleteGateway must leave the gateway in {}, got {} {} ({})",
                lifecycle.status(),
                deleted.status,
                text(&deleted.body, "status"),
                deleted.body
            );
        }
    }
    hold_transient(engine, &gateway_id);

    (gateway_id, rule_id)
}

/// RULE 1: the gateway's status decides the answer before the rule the request names is
/// resolved, for every operation that writes one of a gateway's rules.
#[tokio::test]
async fn the_gateway_status_is_decided_before_the_rule_the_request_names() {
    // (lifecycle, whether the gateway HOLDS the rule the row addresses). A gateway the clock
    // has not finished creating holds no rule at all — it admits none — so its row addresses
    // an id it never minted, which is exactly the shape of the refusal under test.
    let lifecycles: [(Lifecycle, bool); 5] = [
        (Lifecycle::JustCreated, false),
        (Lifecycle::UpdateInFlight, true),
        (Lifecycle::UpdateInFlight, false),
        (Lifecycle::DeletionAccepted, true),
        (Lifecycle::DeletionAccepted, false),
    ];

    for (index, (lifecycle, with_rule)) in lifecycles.into_iter().enumerate() {
        for mutation in mutations() {
            let held = if with_rule {
                "a rule the gateway holds"
            } else {
                "a rule id the gateway never minted"
            };
            let case = format!("{} on {lifecycle:?} naming {held}", mutation.operation);
            let (router, engine) = router();
            let (gateway_id, rule_id) = gateway_in(
                &router,
                &engine,
                &format!("rulestatefirst{index}"),
                lifecycle,
                with_rule,
                &case,
            )
            .await;

            let (uri, body) = (mutation.request)(&gateway_id, &rule_id);
            let refused = send(&router, mutation.method, &uri, body.as_ref()).await;
            assert_eq!(
                (refused.status, error_code(&refused.body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: a gateway that cannot take the write must answer HTTP 400 \
                 ValidationException rather than a lookup failure, got {} {} ({})",
                refused.status,
                error_code(&refused.body),
                refused.body
            );
            assert_eq!(
                text(&refused.body, "message"),
                format!(
                    "Gateway {gateway_id} is not in {READY} state. Current status: {}",
                    lifecycle.in_prose()
                ),
                "case {case:?}: the refusal names the gateway the path addressed and the status \
                 it is in, got {}",
                text(&refused.body, "message")
            );
            assert_eq!(
                text(&refused.body, "reason"),
                "ResourceConflict",
                "case {case:?}: nothing is wrong with the request's members, so what refuses it \
                 is the gateway's state, got {}",
                refused.body
            );
            assert!(
                !text(&refused.body, "message").contains(&rule_id),
                "case {case:?}: the precondition is the gateway's, so it says nothing of the \
                 rule id, got {}",
                text(&refused.body, "message")
            );
        }
    }
}

/// RULE 1 across BOTH families of child the gateway holds: the order is the gateway family's
/// and not one operation's, so an operation on a gateway's targets decides on the same
/// precondition, in that family's own wording
/// (`smithy_query(query="operation",operation="DeleteGatewayTarget,UpdateGatewayTarget")`),
/// before the `targetId` the path carries is resolved.
#[tokio::test]
async fn the_same_order_decides_every_child_of_the_gateway() {
    /// A `targetId` inside `TargetId`'s published pattern `^[0-9a-zA-Z]{10}$` that nothing
    /// here mints.
    const ABSENT_TARGET_ID: &str = "Zz99QqAa00";

    // (case, method, the path the request addresses, its body, the sentence the family
    // refusing it words). Each row names a child the gateway never minted, so only the
    // gateway's own status can decide it.
    let rows: [(&str, &str, String, Option<Value>, String); 4] = [
        (
            "DeleteGatewayRule",
            "DELETE",
            format!("rules/{ABSENT_RULE_ID}"),
            None,
            String::new(),
        ),
        (
            "UpdateGatewayRule",
            "PATCH",
            format!("rules/{ABSENT_RULE_ID}"),
            Some(json!({"description": "rerouted by the row"})),
            String::new(),
        ),
        (
            "DeleteGatewayTarget",
            "DELETE",
            format!("targets/{ABSENT_TARGET_ID}/"),
            None,
            "Cannot perform operation DeleteGatewayTarget when gateway is in CREATING status"
                .to_string(),
        ),
        (
            "UpdateGatewayTarget",
            "PUT",
            format!("targets/{ABSENT_TARGET_ID}/"),
            Some(json!({
                "name": "retargeted",
                "targetConfiguration": {
                    "mcp": {"openApiSchema": {"inlinePayload": "{\"openapi\":\"3.0.0\"}"}}
                },
                "credentialProviderConfigurations": [
                    {"credentialProviderType": "GATEWAY_IAM_ROLE"}
                ],
            })),
            "Cannot perform operation UpdateGatewayTarget when gateway is in CREATING status"
                .to_string(),
        ),
    ];

    for (index, (case, method, child_path, body, family_sentence)) in rows.into_iter().enumerate() {
        let (router, engine) = router();
        let gateway_id = create_gateway(&router, &format!("childorder{index}")).await;
        hold_transient(&engine, &gateway_id);

        let refused = send(
            &router,
            method,
            &format!("/gateways/{gateway_id}/{child_path}"),
            body.as_ref(),
        )
        .await;
        assert_eq!(
            (refused.status, error_code(&refused.body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: the parent gateway's status decides the answer before the child the \
             path names is resolved, got {} {} ({})",
            refused.status,
            error_code(&refused.body),
            refused.body
        );
        // The rule family and the target family word the one precondition in their own
        // sentences, and each names the status the gateway is in.
        let expected = if family_sentence.is_empty() {
            format!("Gateway {gateway_id} is not in {READY} state. Current status: Creating")
        } else {
            family_sentence
        };
        assert_eq!(
            text(&refused.body, "message"),
            expected,
            "case {case:?}: the refusal is the one its family words for a gateway that cannot \
             take the change, got {}",
            text(&refused.body, "message")
        );
    }
}

/// RULE 2: once the gateway reports the status it settles into, the SAME requests are
/// answered on the rule they name — the absent one with the modelled 404 naming it, the
/// stored one with acceptance.
#[tokio::test]
async fn a_settled_gateway_answers_on_the_rule_the_request_names() {
    for (index, mutation) in mutations().into_iter().enumerate() {
        let (router, engine) = router();
        let gateway_id = create_gateway(&router, &format!("rulelookupnext{index}")).await;
        settle_now(&engine, &gateway_id);

        let case_absent = format!(
            "{} naming a rule id the gateway never minted",
            mutation.operation
        );
        let (uri, body) = (mutation.request)(&gateway_id, ABSENT_RULE_ID);
        let refused = send(&router, mutation.method, &uri, body.as_ref()).await;
        assert_eq!(
            (refused.status, error_code(&refused.body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case_absent:?}: a settled gateway reaches the rule lookup, got {} {} ({})",
            refused.status,
            error_code(&refused.body),
            refused.body
        );
        assert_eq!(
            text(&refused.body, "message"),
            format!("GatewayRule {ABSENT_RULE_ID} not found"),
            "case {case_absent:?}: the lookup failure names the rule the request asked for, got \
             {}",
            text(&refused.body, "message")
        );

        let case_present = format!("{} naming a rule the gateway holds", mutation.operation);
        let rule_id = create_rule(&router, &gateway_id, 7, &case_present).await;
        settle_now(&engine, &gateway_id);
        let (uri, body) = (mutation.request)(&gateway_id, &rule_id);
        let served = send(&router, mutation.method, &uri, body.as_ref()).await;
        assert_eq!(
            (served.status, text(&served.body, "ruleId")),
            (202, rule_id.clone()),
            "case {case_present:?}: a settled gateway serves the write on the rule it holds, got \
             {} ({})",
            served.status,
            served.body
        );
    }
}
