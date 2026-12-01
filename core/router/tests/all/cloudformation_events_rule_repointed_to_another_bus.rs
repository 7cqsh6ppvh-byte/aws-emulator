// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack whose `AWS::Events::Rule` is re-pointed at ANOTHER event bus, and
//! the one whose declaration only changes what the owning put takes.
//!
//! The rule under test: **a property of a resource type the owning service fixes when it
//! creates the resource is create-only, so a declaration that restates it asks for a
//! DIFFERENT resource — CloudFormation RECREATES the resource under an identifier of its own
//! and removes the one it replaced, while a declaration that only restates properties that
//! service's own update call takes is applied to the resource that exists.** An EventBridge
//! rule lives ON one event bus — `PutRule` creates or updates the rule its `Name` names on
//! the bus its `EventBusName` names, and that service publishes no call that carries a rule
//! across to another bus — so `EventBusName` is such a property, and a template that moves a
//! rule to another bus must leave the rule in EventBridge on the bus now declared and nothing
//! behind on the old one.
//!
//! Two crates have to agree for that to hold (CloudFormation decides the replacement and
//! makes the calls, EventBridge serves them and holds the rules), so the suite lives here
//! rather than in either one.
//!
//! The rows differ along what the rule generalises over rather than restating one template:
//!
//! * WHERE the rule moves — from one bus the stack declares to another, from the account's
//!   `default` bus onto a bus the same update creates, and off a declared bus back onto the
//!   `default` one by dropping the property altogether;
//! * HOW the declaration names the bus — `Ref` of a declared bus, `Fn::GetAtt … Name`, and no
//!   `EventBusName` at all;
//! * how many TARGETS the rule carries over to its replacement — two, one, and none;
//! * and, as the other side of the same rule, a row whose update restates only the properties
//!   `PutRule` and `PutTargets` take (description, state, event pattern, target list), which
//!   is applied to the rule that exists and leaves its identifier where it is.
//!
//! Every row leaves the rule's NAME to CloudFormation, which is the resource whose identity a
//! replacement can move: a rule declared with an explicit `Name` keeps that name as its physical
//! id, so the deployment reads the re-pointed declaration as the same resource and its provider
//! reports the change as one it cannot make in place. That boundary is deliberate and outside
//! this suite — a replacement there would need the identity pass to admit a resource whose name
//! stands still.
//!
//! Nothing is waited out: the stack is polled to its terminal status, and the rule the
//! replacement displaced is polled until EventBridge no longer holds it.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{form_encode, opt_element, outputs_of, physical_ids_of};

/// How long a stack operation is given to leave `*_IN_PROGRESS`, and how long the rule a
/// replacement displaced is given to disappear.
///
/// Both waits are on the CONDITION — each looks again until it holds — so this is only the
/// point at which nothing carried the work out at all. Generous, so a loaded host cannot
/// decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long between two looks at something that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The bus a rule that names none is on: `PutRule$EventBusName` is "the name or ARN of the
/// event bus to associate with this rule. If you omit this, the default event bus is used".
const DEFAULT_BUS: &str = "default";

/// The IAM role a rule's target assumes, as `Target$RoleArn` takes one. IAM is global, so the
/// ARN carries no Region.
const TARGET_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/a-forwarder";

/// The logical id of the rule every row declares, which is what its physical id is read under.
const RULE_LOGICAL_ID: &str = "Rule";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way
/// (the credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one Amazon EventBridge operation (`sigv4Name: events`, service shape `AWSEvents`,
/// which speaks `awsJson1_1`).
async fn events(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events", region))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The error code an awsJson answer carries, as a client branches on it.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit('#').next().unwrap_or(code).to_string())
        .unwrap_or_default()
}

/// The `DescribeStacks` answer for `stack_name` once its operation has left
/// `*_IN_PROGRESS`, or a panic when nothing settled it inside [`SETTLE_DEADLINE`].
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack_name: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
             {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {stack_name} was still {reached:?} after {SETTLE_DEADLINE:?}, so \
             nothing settled it: {described}"
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// The physical id the stack reports for the resource `logical_id`.
async fn physical_id(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack_name: &str,
    logical_id: &str,
) -> String {
    let (status, described) = cloudformation(
        router,
        region,
        "DescribeStackResources",
        &[("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with body \
         {described}"
    );
    let reported = physical_ids_of(&described);
    reported
        .get(logical_id)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack reported no {logical_id}: {described}"))
}

/// `DescribeRule`'s request for the rule `name` on `bus` — a rule on the account's default bus
/// is addressed by its name alone, which is the member's own documented default.
fn addressed(name: &str, bus: Option<&str>) -> Value {
    match bus {
        Some(bus) => json!({ "Name": name, "EventBusName": bus }),
        None => json!({ "Name": name }),
    }
}

/// `DescribeRule` for one rule, asserting the read succeeds.
async fn describe_rule(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
    bus: Option<&str>,
) -> Value {
    let (status, described) = events(router, region, "DescribeRule", &addressed(name, bus)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeRule on the name the stack reported \
         ({name:?} on the bus {bus:?}), got {status} with body {described}"
    );
    described
}

/// The target ids the rule `name` carries on `bus`, as `ListTargetsByRule` reports them,
/// sorted so a row states one set rather than an order EventBridge never documents.
async fn installed_target_ids(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
    bus: Option<&str>,
) -> Vec<String> {
    let mut request = match bus {
        Some(bus) => json!({ "Rule": name, "EventBusName": bus }),
        None => json!({ "Rule": name }),
    };
    request["Limit"] = json!(100);
    let (status, listed) = events(router, region, "ListTargetsByRule", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListTargetsByRule, got {status} with body {listed}"
    );
    let mut ids: Vec<String> = listed
        .get("Targets")
        .and_then(Value::as_array)
        .map(|targets| {
            targets
                .iter()
                .filter_map(|target| target.get("Id").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// `DescribeRule` for the rule `name` once EventBridge no longer holds it on `bus`, or the
/// last answer read when nothing removed it inside [`SETTLE_DEADLINE`].
///
/// A replacement's cleanup walks the resources the deployment displaced, so the rule is gone
/// once that walk has reached it: what is waited for is the CONDITION, looked at again until
/// it holds, and the deadline is only the point at which nothing performed the delete at all.
async fn rule_gone(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
    bus: Option<&str>,
) -> (u16, Value) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let answered = events(router, region, "DescribeRule", &addressed(name, bus)).await;
        if answered.0 != 200 {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EventBridge still held the rule {name:?} on the bus {bus:?} after \
             {SETTLE_DEADLINE:?}, so the replacement never removed the rule it displaced: {:?}",
            answered.1
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// A template declaring one `AWS::Events::EventBus` per `(logical id, name)` pair and one
/// `AWS::Events::Rule` carrying `rule` as its properties, publishing what the stack reports
/// for that rule — its `Ref`, which is the rule name, and its `Arn`.
fn template(buses: &[(&str, &str)], rule: Value) -> String {
    let mut resources = Map::new();
    for (logical_id, name) in buses {
        resources.insert(
            (*logical_id).to_string(),
            json!({
                "Type": "AWS::Events::EventBus",
                "Properties": { "Name": name }
            }),
        );
    }
    resources.insert(
        RULE_LOGICAL_ID.to_string(),
        json!({ "Type": "AWS::Events::Rule", "Properties": rule }),
    );
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
        "Outputs": {
            "RuleRef": { "Value": { "Ref": RULE_LOGICAL_ID } },
            "RuleArn": { "Value": { "Fn::GetAtt": [RULE_LOGICAL_ID, "Arn"] } }
        }
    })
    .to_string()
}

/// One target of a rule: the id the declaration gives it and the bus it forwards to, named by
/// that bus's own `Fn::GetAtt … Arn`.
fn forwarding_target(id: &str, destination_logical_id: &str) -> Value {
    json!({
        "Id": id,
        "Arn": { "Fn::GetAtt": [destination_logical_id, "Arn"] },
        "RoleArn": TARGET_ROLE_ARN
    })
}

/// One row: the two revisions of a template, and what the rule says the stack's rule must
/// then be in EventBridge.
struct Row {
    case: &'static str,
    /// The Region the stack is deployed in, and so the Region the rule and its buses live in.
    region: &'static str,
    /// The stack's name, unique across this suite.
    stack_name: &'static str,
    /// The template the stack is created with, and the one it is updated to.
    before: fn() -> String,
    after: fn() -> String,
    /// The bus the rule is on before the update, and after it — `None` for the account's
    /// default bus.
    bus_before: Option<&'static str>,
    bus_after: Option<&'static str>,
    /// Whether the change recreates the rule, so the stack reports a new physical id for it
    /// and EventBridge no longer holds the one it replaced.
    replaced: bool,
    /// The target ids the rule must carry after the update, sorted.
    targets_after: &'static [&'static str],
    /// What `DescribeRule` must report for the rule's description and state afterwards.
    description_after: &'static str,
    state_after: &'static str,
    /// The event pattern it must report, compared as the document it is rather than as text.
    pattern_after: fn() -> Value,
}

/// Row 1 — a rule re-pointed from one declared bus to another, carrying two targets over.
fn two_buses_before() -> String {
    template(
        &[
            ("Alpha", "events-rule-moved-alpha"),
            ("Beta", "events-rule-moved-beta"),
            ("Sink", "events-rule-moved-sink"),
            ("Mirror", "events-rule-moved-mirror"),
        ],
        json!({
            "EventBusName": { "Ref": "Alpha" },
            "Description": "the orders rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.orders"] },
            "Targets": [
                forwarding_target("forward", "Sink"),
                forwarding_target("mirror", "Mirror")
            ]
        }),
    )
}

fn two_buses_after() -> String {
    template(
        &[
            ("Alpha", "events-rule-moved-alpha"),
            ("Beta", "events-rule-moved-beta"),
            ("Sink", "events-rule-moved-sink"),
            ("Mirror", "events-rule-moved-mirror"),
        ],
        json!({
            "EventBusName": { "Ref": "Beta" },
            "Description": "the orders rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.orders"] },
            "Targets": [
                forwarding_target("forward", "Sink"),
                forwarding_target("mirror", "Mirror")
            ]
        }),
    )
}

fn orders_pattern() -> Value {
    json!({ "source": ["app.orders"] })
}

/// Row 2 — a rule moved off the account's default bus onto a bus the same update creates.
fn onto_a_custom_bus_before() -> String {
    template(
        &[],
        json!({
            "Description": "the audit rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.audit"] }
        }),
    )
}

fn onto_a_custom_bus_after() -> String {
    template(
        &[("Bus", "events-rule-onto-custom-bus")],
        json!({
            "EventBusName": { "Ref": "Bus" },
            "Description": "the audit rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.audit"] }
        }),
    )
}

fn audit_pattern() -> Value {
    json!({ "source": ["app.audit"] })
}

/// Row 3 — a rule moved off a declared bus back onto the default one, the property dropped.
fn back_onto_default_before() -> String {
    template(
        &[
            ("Bus", "events-rule-back-onto-default-bus"),
            ("Sink", "events-rule-back-onto-default-sink"),
        ],
        json!({
            "EventBusName": { "Fn::GetAtt": ["Bus", "Name"] },
            "Description": "the shipments rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.shipments"] },
            "Targets": [forwarding_target("forward", "Sink")]
        }),
    )
}

fn back_onto_default_after() -> String {
    template(
        &[
            ("Bus", "events-rule-back-onto-default-bus"),
            ("Sink", "events-rule-back-onto-default-sink"),
        ],
        json!({
            "Description": "the shipments rule",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.shipments"] },
            "Targets": [forwarding_target("forward", "Sink")]
        }),
    )
}

fn shipments_pattern() -> Value {
    json!({ "source": ["app.shipments"] })
}

/// Row 4 — the other side of the rule: an update that restates only what `PutRule` and
/// `PutTargets` take is applied to the rule that exists.
fn in_place_before() -> String {
    template(
        &[
            ("Bus", "events-rule-in-place-bus"),
            ("Sink", "events-rule-in-place-sink"),
            ("Mirror", "events-rule-in-place-mirror"),
        ],
        json!({
            "EventBusName": { "Ref": "Bus" },
            "Description": "before the update",
            "State": "ENABLED",
            "EventPattern": { "source": ["app.orders"] },
            "Targets": [forwarding_target("forward", "Sink")]
        }),
    )
}

fn in_place_after() -> String {
    template(
        &[
            ("Bus", "events-rule-in-place-bus"),
            ("Sink", "events-rule-in-place-sink"),
            ("Mirror", "events-rule-in-place-mirror"),
        ],
        json!({
            "EventBusName": { "Ref": "Bus" },
            "Description": "after the update",
            "State": "DISABLED",
            "EventPattern": { "source": ["app.orders"], "detail-type": ["order.created"] },
            "Targets": [
                forwarding_target("forward", "Sink"),
                forwarding_target("mirror", "Mirror")
            ]
        }),
    )
}

fn narrowed_orders_pattern() -> Value {
    json!({ "source": ["app.orders"], "detail-type": ["order.created"] })
}

const ROWS: &[Row] = &[
    Row {
        case: "a rule re-pointed from one declared bus to another, with two targets",
        region: "us-west-2",
        stack_name: "events-rule-moved-between-buses",
        before: two_buses_before,
        after: two_buses_after,
        bus_before: Some("events-rule-moved-alpha"),
        bus_after: Some("events-rule-moved-beta"),
        replaced: true,
        targets_after: &["forward", "mirror"],
        description_after: "the orders rule",
        state_after: "ENABLED",
        pattern_after: orders_pattern,
    },
    Row {
        case: "a rule moved off the default bus onto a bus the same update creates",
        region: "eu-west-1",
        stack_name: "events-rule-onto-a-custom-bus",
        before: onto_a_custom_bus_before,
        after: onto_a_custom_bus_after,
        bus_before: None,
        bus_after: Some("events-rule-onto-custom-bus"),
        replaced: true,
        targets_after: &[],
        description_after: "the audit rule",
        state_after: "ENABLED",
        pattern_after: audit_pattern,
    },
    Row {
        case: "a rule moved back onto the default bus by dropping the property",
        region: "ap-northeast-1",
        stack_name: "events-rule-back-onto-default",
        before: back_onto_default_before,
        after: back_onto_default_after,
        bus_before: Some("events-rule-back-onto-default-bus"),
        bus_after: None,
        replaced: true,
        targets_after: &["forward"],
        description_after: "the shipments rule",
        state_after: "ENABLED",
        pattern_after: shipments_pattern,
    },
    Row {
        case: "a rule whose update restates only what the put takes stays the rule it was",
        region: "us-east-2",
        stack_name: "events-rule-changed-in-place",
        before: in_place_before,
        after: in_place_after,
        bus_before: Some("events-rule-in-place-bus"),
        bus_after: Some("events-rule-in-place-bus"),
        replaced: false,
        targets_after: &["forward", "mirror"],
        description_after: "after the update",
        state_after: "DISABLED",
        pattern_after: narrowed_orders_pattern,
    },
];

#[tokio::test]
async fn an_update_that_moves_a_rule_to_another_bus_recreates_it_there() {
    let router = build_router();
    for row in ROWS {
        let Row {
            case,
            region,
            stack_name,
            ..
        } = *row;

        // The stack is created with the first revision, and the rule it declares is on the
        // bus that revision names.
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", stack_name), ("TemplateBody", &(row.before)())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(&router, region, case, stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
        );
        let before_id = physical_id(&router, region, case, stack_name, RULE_LOGICAL_ID).await;
        let before_rule =
            describe_rule(&router, region, case, &before_id, row.bus_before).await;
        assert_eq!(
            before_rule.get("EventBusName").and_then(Value::as_str),
            Some(row.bus_before.unwrap_or(DEFAULT_BUS)),
            "case {case:?}: expected the created rule on the bus the template named, got \
             {before_rule}"
        );

        // ...and then updated to the second one.
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[("StackName", stack_name), ("TemplateBody", &(row.after)())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        let described = settled_stack(&router, region, case, stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: expected the update to complete, got {described}"
        );

        // A recreated resource is reported under an identifier of its own; one the owning
        // service's own update applies to keeps the identifier it has.
        let after_id = physical_id(&router, region, case, stack_name, RULE_LOGICAL_ID).await;
        assert_eq!(
            after_id != before_id,
            row.replaced,
            "case {case:?}: expected the rule's physical id to {} the update, got {before_id:?} \
             then {after_id:?}",
            if row.replaced {
                "MOVE across"
            } else {
                "survive"
            }
        );

        // The rule the stack now reports is in EventBridge, on the bus the update declares,
        // carrying the configuration that revision states.
        let after_rule = describe_rule(&router, region, case, &after_id, row.bus_after).await;
        assert_eq!(
            after_rule.get("EventBusName").and_then(Value::as_str),
            Some(row.bus_after.unwrap_or(DEFAULT_BUS)),
            "case {case:?}: expected the rule on the bus the update named, got {after_rule}"
        );
        assert_eq!(
            after_rule.get("Description").and_then(Value::as_str),
            Some(row.description_after),
            "case {case:?}: expected the declared description {:?}, got {after_rule}",
            row.description_after
        );
        assert_eq!(
            after_rule.get("State").and_then(Value::as_str),
            Some(row.state_after),
            "case {case:?}: expected the declared state {:?}, got {after_rule}",
            row.state_after
        );
        let held_pattern: Value = after_rule
            .get("EventPattern")
            .and_then(Value::as_str)
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        assert_eq!(
            held_pattern,
            (row.pattern_after)(),
            "case {case:?}: expected the declared event pattern {}, got {after_rule}",
            (row.pattern_after)()
        );
        let installed =
            installed_target_ids(&router, region, case, &after_id, row.bus_after).await;
        assert_eq!(
            installed, row.targets_after,
            "case {case:?}: expected the declared targets {:?} on the rule the stack now \
             reports, got {installed:?}",
            row.targets_after
        );

        // The ARN the stack publishes for the rule is the one EventBridge minted for it, so
        // what a client reads out of the stack addresses the rule that exists.
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get("RuleArn").map(String::as_str),
            after_rule.get("Arn").and_then(Value::as_str),
            "case {case:?}: expected the stack's published rule ARN to be EventBridge's own, \
             got {outputs:?} against {after_rule}"
        );
        assert_eq!(
            outputs.get("RuleRef").map(String::as_str),
            Some(after_id.as_str()),
            "case {case:?}: expected Ref of the rule to be the name the stack reports for it, \
             got {outputs:?}"
        );

        // Nothing is left behind on the bus the rule was moved off: a replacement removes the
        // resource it replaced.
        if row.replaced {
            let (status, gone) =
                rule_gone(&router, region, case, &before_id, row.bus_before).await;
            assert_eq!(
                (status, error_code(&gone).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case:?}: expected DescribeRule to answer 400 ResourceNotFoundException \
                 for the rule the replacement displaced, got {status} with body {gone}"
            );
        }
    }
}
