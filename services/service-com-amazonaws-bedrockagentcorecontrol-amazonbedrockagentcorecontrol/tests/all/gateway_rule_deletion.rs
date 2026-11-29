// SPDX-License-Identifier: CC0-1.0

//! `DeleteGatewayRule` end to end over HTTP, against the rules a create stored.
//!
//! Each test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers are all exercised against the one shared engine.
//!
//! The rule under test, read off the Smithy model rather than off any one recorded request
//! (`smithy_query(query="operation",operation="DeleteGatewayRule")`): the operation is
//! `DELETE /gateways/{gatewayIdentifier}/rules/{ruleId}`, it ACCEPTS the removal with HTTP
//! 202 and reports exactly the `ruleId` the path addressed and the rule's `status`, a member
//! of `GatewayRuleStatus` (`ACTIVE | CREATING | DELETING | UPDATING`,
//! `smithy_query(query="shape",shape="GatewayRuleStatus")`). So the accepted rule reports
//! `DELETING` from that instant, keeps reporting it through every read of it, and its record
//! leaves the gateway when the span the clock owes passes — after which `GetGatewayRule` is
//! the modelled `ResourceNotFoundException` (HTTP 404) naming the rule, `ListGatewayRules` no
//! longer reports it, and the priority it held is free for another rule again. Only the rule
//! the path names goes: its siblings on the same gateway, and the rules of other gateways,
//! are untouched. The operation is `@idempotent`, so a repeat while the removal is still owed
//! reports that same rule rather than failing or re-arming the clock.
//!
//! The rows of the lifecycle table differ along what the rule generalises over: how many
//! rules the gateway holds and which of them is deleted, the deleted rule's priority (both
//! published bounds of `GatewayRulePriority`, `@range 1..1000000`), whether it carries
//! conditions and a description at all, and whether the clock had already settled it `ACTIVE`
//! or still owed it its transition out of `CREATING` when the deletion arrived.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GatewayRole";

/// The terminal status the clock owes a gateway
/// (`smithy_query(query="shape",shape="GatewayStatus")`).
const GATEWAY_READY: &str = "READY";

/// The statuses of `GatewayRuleStatus` this test waits for and asserts on
/// (`smithy_query(query="shape",shape="GatewayRuleStatus")`).
const RULE_ACTIVE: &str = "ACTIVE";
const RULE_DELETING: &str = "DELETING";

/// A `gatewayIdentifier` inside `GatewayIdentifier`'s pattern
/// `^([0-9a-z][-]?){1,100}-[0-9a-z]{10}$` that nothing here ever creates.
const ABSENT_GATEWAY_ID: &str = "no-such-gateway-9876543210";

/// The sentence this service answers a `gatewayIdentifier` naming no gateway with, which is
/// the GATEWAY family's and not the rule family's.
const GATEWAY_ABSENT: &str = "Failed to retrieve gateway because it doesn't exist. Retry the \
                              request with a different resource identifier.";

/// How long a poll loop keeps looking for a clock-owed transition before giving up. Generous
/// on purpose: the loop waits for the CONDITION, and the span this service gives the gateway
/// family is far shorter than this on any host.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(20);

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

/// One answer: the HTTP status and the parsed body.
#[derive(Debug)]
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

async fn create_rule(router: &MultiServiceRouter, gateway: &str, body: &Value) -> Answer {
    send(router, "POST", &format!("/gateways/{gateway}/rules"), Some(body)).await
}

async fn get_rule(router: &MultiServiceRouter, gateway: &str, rule: &str) -> Answer {
    send(router, "GET", &format!("/gateways/{gateway}/rules/{rule}"), None).await
}

async fn delete_rule(router: &MultiServiceRouter, gateway: &str, rule: &str) -> Answer {
    send(
        router,
        "DELETE",
        &format!("/gateways/{gateway}/rules/{rule}"),
        None,
    )
    .await
}

async fn list_rules(router: &MultiServiceRouter, gateway: &str) -> Answer {
    send(router, "GET", &format!("/gateways/{gateway}/rules"), None).await
}

/// The `ruleId`s one page of `ListGatewayRules` reports.
fn listed_rule_ids(body: &Value) -> Vec<String> {
    body.get("gatewayRules")
        .and_then(Value::as_array)
        .map(|rules| rules.iter().map(|rule| text(rule, "ruleId")).collect())
        .unwrap_or_default()
}

/// A rule body: the two members `CreateGatewayRule` requires, plus the optional ones only
/// when the row asks for them.
fn rule_body(priority: i64, conditions: Option<Value>, description: Option<&str>) -> Value {
    let mut body = json!({
        "priority": priority,
        "actions": [{"routeToTarget": {"staticRoute": {"targetName": "orders"}}}],
    });
    if let Some(conditions) = conditions {
        body["conditions"] = conditions;
    }
    if let Some(description) = description {
        body["description"] = json!(description);
    }
    body
}

/// Create a gateway and hand back its `gatewayId` once it reports `READY` — a rule write is
/// refused until the gateway is routable, so every row waits for that condition first.
async fn ready_gateway(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(
        router,
        "POST",
        "/gateways/",
        Some(&json!({"name": name, "roleArn": ROLE_ARN, "authorizerType": "AWS_IAM"})),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup {name:?}: expected HTTP 202 from CreateGateway, got {} ({})",
        created.status, created.body
    );
    let gateway_id = text(&created.body, "gatewayId");
    let started = Instant::now();
    loop {
        let answer = send(router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
        if text(&answer.body, "status") == GATEWAY_READY || started.elapsed() > POLL_DEADLINE {
            return gateway_id;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Create one rule on `gateway_id` and hand back the `ruleId` the service minted for it.
async fn stored_rule(
    router: &MultiServiceRouter,
    case: &str,
    gateway_id: &str,
    body: &Value,
) -> String {
    let created = create_rule(router, gateway_id, body).await;
    assert_eq!(
        created.status, 202,
        "setup {case:?}: expected HTTP 202 from CreateGatewayRule, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "ruleId")
}

/// Read the rule again until it reports `wanted`, or the deadline passes — the transition is
/// the clock's, so the loop looks for the CONDITION rather than waiting a fixed time.
async fn rule_reporting(
    router: &MultiServiceRouter,
    gateway_id: &str,
    rule_id: &str,
    wanted: &str,
) -> Answer {
    let started = Instant::now();
    loop {
        let answer = get_rule(router, gateway_id, rule_id).await;
        if text(&answer.body, "status") == wanted || started.elapsed() > POLL_DEADLINE {
            return answer;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Read the rule again until the read is no longer served, or the deadline passes — the
/// removal is the clock's, so the loop looks for the CONDITION rather than waiting.
async fn rule_gone(router: &MultiServiceRouter, gateway_id: &str, rule_id: &str) -> Answer {
    let started = Instant::now();
    loop {
        let answer = get_rule(router, gateway_id, rule_id).await;
        if answer.status != 200 || started.elapsed() > POLL_DEADLINE {
            return answer;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// One row of the lifecycle table.
struct Row {
    case: &'static str,
    /// The gateway name the row creates (`GatewayName` is `^([0-9a-zA-Z][-]?){1,48}$`).
    gateway: &'static str,
    /// The rule the row deletes.
    deleted: Value,
    /// The rules the row leaves on the same gateway, which the deletion must not touch.
    siblings: Vec<Value>,
    /// Whether the row waits for the clock to settle the rule `ACTIVE` before deleting it,
    /// or deletes it while the clock still owes it its transition out of `CREATING`.
    settle_first: bool,
}

/// The rows. Each `conditions` and `actions` value is built from the union members the model
/// declares — `Condition` is `matchPrincipals | matchPaths` and `Action` is
/// `routeToTarget | configurationBundle`
/// (`smithy_query(query="closure",operation="CreateGatewayRule")`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the only rule the gateway holds, settled ACTIVE, at the lowest published \
                   priority",
            gateway: "deleteonlyrule",
            deleted: rule_body(1, None, None),
            siblings: Vec::new(),
            settle_first: true,
        },
        Row {
            case: "the middle rule of three, settled ACTIVE, with conditions and a description",
            gateway: "deletemiddlerule",
            deleted: rule_body(
                500,
                Some(json!([{"matchPaths": {"anyOf": ["/orders/*"]}}])),
                Some("the rule under deletion"),
            ),
            siblings: vec![rule_body(100, None, None), rule_body(900, None, None)],
            settle_first: true,
        },
        Row {
            case: "a rule at the highest published priority, beside a sibling, settled ACTIVE",
            gateway: "deletehighestrule",
            deleted: rule_body(
                1_000_000,
                Some(json!([
                    {"matchPrincipals": {"anyOf": [
                        {"iamPrincipal": {"arn": "arn:aws:iam::000000000000:role/Caller"}},
                    ]}},
                    {"matchPaths": {"anyOf": ["/orders/*", "/reports/*"]}},
                ])),
                None,
            ),
            siblings: vec![rule_body(7, None, None)],
            settle_first: true,
        },
        Row {
            case: "a rule the clock still owes its transition out of CREATING",
            gateway: "deletecreatingrule",
            deleted: rule_body(250, None, Some("deleted before it settled")),
            siblings: vec![rule_body(251, None, None)],
            settle_first: false,
        },
    ]
}

/// RULE: a delete accepts the rule's removal, the rule reports `DELETING` from that instant,
/// and the record leaves the gateway when the span the clock owes passes — after which the
/// read is the modelled 404 naming the rule, the listing no longer reports it, and the
/// priority it held is free again. Its siblings are untouched throughout.
#[tokio::test]
async fn a_deleted_rule_reports_deleting_and_then_leaves_the_gateway() {
    for Row {
        case,
        gateway,
        deleted,
        siblings,
        settle_first,
    } in rows()
    {
        let router = router();
        let gateway_id = ready_gateway(&router, gateway).await;

        let mut sibling_ids = Vec::new();
        for sibling in &siblings {
            sibling_ids.push(stored_rule(&router, case, &gateway_id, sibling).await);
        }
        let rule_id = stored_rule(&router, case, &gateway_id, &deleted).await;
        // A row that settles first waits for the CONDITION; a row that does not deletes
        // straight away, so its delete arrives while the clock still owes the rule its
        // transition out of `CREATING` and the removal supersedes it.
        if settle_first {
            let settled = rule_reporting(&router, &gateway_id, &rule_id, RULE_ACTIVE).await;
            assert_eq!(
                (settled.status, text(&settled.body, "status")),
                (200, RULE_ACTIVE.to_string()),
                "case {case:?}: the created rule must settle {RULE_ACTIVE} before the row \
                 deletes it, got {} ({})",
                settled.status,
                settled.body
            );
        }

        let accepted = delete_rule(&router, &gateway_id, &rule_id).await;
        assert_eq!(
            (
                accepted.status,
                text(&accepted.body, "ruleId"),
                text(&accepted.body, "status"),
            ),
            (202, rule_id.clone(), RULE_DELETING.to_string()),
            "case {case:?}: expected HTTP 202 reporting the deleted rule {RULE_DELETING}, got \
             {} ({})",
            accepted.status,
            accepted.body
        );

        // Every read between the accepted delete and the clock-owed removal reports the rule
        // `DELETING`, and every read after it is the modelled 404: those are the only two
        // answers, whichever side of that instant a read of it falls on.
        let deleting = get_rule(&router, &gateway_id, &rule_id).await;
        assert!(
            matches!(
                (deleting.status, text(&deleting.body, "status").as_str()),
                (200, RULE_DELETING) | (404, _)
            ),
            "case {case:?}: a read of the accepted rule reports {RULE_DELETING} until the \
             removal comes due and the modelled 404 after it, got {} ({})",
            deleting.status,
            deleting.body
        );

        // And then it is gone, in the one sentence the rule family reports a missing rule in.
        let gone = rule_gone(&router, &gateway_id, &rule_id).await;
        assert_eq!(
            (gone.status, error_code(&gone.body)),
            (404, "ResourceNotFoundException".to_string()),
            "case {case:?}: once the removal comes due the read is the modelled 404, got {} \
             {} ({})",
            gone.status,
            error_code(&gone.body),
            gone.body
        );
        assert_eq!(
            text(&gone.body, "message"),
            format!("GatewayRule {rule_id} not found"),
            "case {case:?}: the refusal names the rule the request asked for, got {}",
            gone.body
        );

        // Only the rule the path named went: its siblings are still listed and still read.
        let listed = list_rules(&router, &gateway_id).await;
        let reported = listed_rule_ids(&listed.body);
        assert!(
            !reported.contains(&rule_id),
            "case {case:?}: the listing must not report the removed rule {rule_id}, got \
             {reported:?}"
        );
        for sibling_id in &sibling_ids {
            assert!(
                reported.contains(sibling_id),
                "case {case:?}: the listing must still report the sibling {sibling_id}, got \
                 {reported:?}"
            );
            let held = get_rule(&router, &gateway_id, sibling_id).await;
            assert_eq!(
                held.status, 200,
                "case {case:?}: the sibling {sibling_id} must still be served, got {} ({})",
                held.status, held.body
            );
        }

        // The priority the removed rule held is the gateway's evaluation key, so once the
        // rule is gone that priority is free for another rule.
        let reused = create_rule(&router, &gateway_id, &deleted).await;
        assert_eq!(
            reused.status, 202,
            "case {case:?}: the priority the removed rule held must be free again, got {} ({})",
            reused.status, reused.body
        );
        assert_ne!(
            text(&reused.body, "ruleId"),
            rule_id,
            "case {case:?}: the rule created after the removal is a NEW rule, got {}",
            reused.body
        );
    }
}

/// The deletion is `@idempotent`: a repeat while the removal is still owed reports the same
/// rule in the same status, and the rule is removed once — not re-armed by every repeat.
#[tokio::test]
async fn repeating_the_delete_reports_the_same_rule_and_removes_it_once() {
    let router = router();
    let gateway_id = ready_gateway(&router, "deleteruleidempotent").await;
    let rule_id = stored_rule(
        &router,
        "repeat",
        &gateway_id,
        &rule_body(11, None, Some("the rule deleted twice")),
    )
    .await;
    rule_reporting(&router, &gateway_id, &rule_id, RULE_ACTIVE).await;

    let first = delete_rule(&router, &gateway_id, &rule_id).await;
    let repeat = delete_rule(&router, &gateway_id, &rule_id).await;
    for (case, answer) in [("the first delete", &first), ("the repeat", &repeat)] {
        assert_eq!(
            (
                answer.status,
                text(&answer.body, "ruleId"),
                text(&answer.body, "status"),
            ),
            (202, rule_id.clone(), RULE_DELETING.to_string()),
            "case {case:?}: expected HTTP 202 reporting the same rule {RULE_DELETING}, got {} \
             ({})",
            answer.status,
            answer.body
        );
    }

    // The repeat did not re-arm the clock: the rule leaves the gateway, and a delete of it
    // afterwards is the modelled 404 for a rule the gateway no longer holds.
    let gone = rule_gone(&router, &gateway_id, &rule_id).await;
    assert_eq!(
        gone.status, 404,
        "the repeated delete must not keep the rule alive, got {} ({})",
        gone.status, gone.body
    );
    let after = delete_rule(&router, &gateway_id, &rule_id).await;
    assert_eq!(
        (after.status, error_code(&after.body), text(&after.body, "message")),
        (
            404,
            "ResourceNotFoundException".to_string(),
            format!("GatewayRule {rule_id} not found"),
        ),
        "a delete of a rule the gateway no longer holds is the modelled 404 naming it, got {} \
         ({})",
        after.status,
        after.body
    );
}

/// One row of the not-found table.
struct MissingRow {
    case: &'static str,
    /// The gateway the delete addresses, `None` meaning the gateway this test created.
    gateway: Option<&'static str>,
    rule_id: String,
    /// The sentence the refusal must carry.
    message: String,
}

/// A delete addressed to a gateway or a rule nothing holds writes nothing and is refused the
/// modelled 404: the gateway is resolved first, in the gateway family's own sentence, and a
/// `ruleId` naming no rule OF THAT GATEWAY in the rule family's, which names the id asked for.
#[tokio::test]
async fn a_delete_of_a_rule_nothing_holds_is_the_modelled_not_found() {
    let router = router();
    let gateway_id = ready_gateway(&router, "deleterulemissing").await;

    // A rule this service DOES hold, on another gateway: the delete is scoped to the gateway
    // the path names, so that id is just as missing here as one nothing ever minted.
    let other_gateway_id = ready_gateway(&router, "deleteruleelsewhere").await;
    let elsewhere_id = stored_rule(
        &router,
        "the other gateway's rule",
        &other_gateway_id,
        &rule_body(31, None, None),
    )
    .await;

    // Every id below is 36 characters inside `GatewayRuleId`'s pattern
    // `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`.
    let rows = [
        MissingRow {
            case: "a gateway nothing holds",
            gateway: Some(ABSENT_GATEWAY_ID),
            rule_id: "00000000-0000-0000-0000-000000000000".to_string(),
            message: GATEWAY_ABSENT.to_string(),
        },
        MissingRow {
            case: "every digit at its minimum",
            gateway: None,
            rule_id: "00000000-0000-0000-0000-000000000000".to_string(),
            message: "GatewayRule 00000000-0000-0000-0000-000000000000 not found".to_string(),
        },
        MissingRow {
            case: "every digit at its maximum",
            gateway: None,
            rule_id: "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
            message: "GatewayRule ffffffff-ffff-ffff-ffff-ffffffffffff not found".to_string(),
        },
        MissingRow {
            case: "digits and letters mixed through every group",
            gateway: None,
            rule_id: "0a1b2c3d-4e5f-6a7b-8c9d-ef0123456789".to_string(),
            message: "GatewayRule 0a1b2c3d-4e5f-6a7b-8c9d-ef0123456789 not found".to_string(),
        },
        MissingRow {
            case: "a rule this service holds, on another gateway",
            gateway: None,
            rule_id: elsewhere_id.clone(),
            message: format!("GatewayRule {elsewhere_id} not found"),
        },
    ];

    for MissingRow {
        case,
        gateway,
        rule_id,
        message,
    } in rows
    {
        let addressed = gateway.unwrap_or(&gateway_id);
        let refused = delete_rule(&router, addressed, &rule_id).await;
        assert_eq!(
            (refused.status, error_code(&refused.body), text(&refused.body, "message")),
            (404, "ResourceNotFoundException".to_string(), message.clone()),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException {message:?}, got {} {} \
             ({})",
            refused.status,
            error_code(&refused.body),
            refused.body
        );
    }

    // The refusals wrote nothing: the rule the OTHER gateway holds is still served.
    let still_held = get_rule(&router, &other_gateway_id, &elsewhere_id).await;
    assert_eq!(
        (still_held.status, text(&still_held.body, "ruleId")),
        (200, elsewhere_id.clone()),
        "the other gateway's rule is untouched by the refusals, got {} ({})",
        still_held.status,
        still_held.body
    );
}

/// A `ruleId` outside the label's published pattern never reaches the lookup: the protocol
/// boundary refuses it with the modelled 400 before the handler runs.
#[tokio::test]
async fn a_rule_id_outside_the_published_pattern_is_refused_at_the_boundary() {
    let router = router();
    let gateway_id = ready_gateway(&router, "deleterulebounds").await;

    for (case, rule_id) in [
        (
            "a group one digit short of the published length",
            "0000000-0000-0000-0000-000000000000",
        ),
        (
            "a group one digit over the published length",
            "000000000-0000-0000-0000-000000000000",
        ),
        (
            "an upper-case digit, outside the published alphabet",
            "AAAAAAAA-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        ),
    ] {
        let refused = delete_rule(&router, &gateway_id, rule_id).await;
        assert_eq!(
            (refused.status, error_code(&refused.body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: an id outside the published pattern is refused at the boundary, got \
             {} {} ({})",
            refused.status,
            error_code(&refused.body),
            refused.body
        );
    }
}
