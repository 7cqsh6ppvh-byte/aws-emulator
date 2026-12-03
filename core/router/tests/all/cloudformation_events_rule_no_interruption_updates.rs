// SPDX-License-Identifier: CC0-1.0

//! An `AWS::Events::Rule` whose update restates only properties the rule's own puts take, and
//! the sibling resource the same update replaces.
//!
//! The rule under test: **a property of a resource type the owning service's own create-or-update
//! call takes a new value for is applied to the resource that EXISTS — the stack reports that
//! resource `UPDATE_COMPLETE` under the identifier it already had and the stack operation
//! completes, while a sibling resource the same update replaces is governed only by its own
//! `UpdateReplacePolicy`.** For an EventBridge rule the identity is the rule's name and the bus
//! it lives on; every other property reaches it through `PutRule` ("creates or updates the
//! specified rule") or `PutTargets` ("adds the specified targets to the specified rule, or
//! updates the targets if they are already associated with the rule"), so a declaration
//! restating a description, a state, an event pattern, a schedule, a role or a target list is a
//! MUTATION of the live rule rather than a new rule.
//!
//! Three crates have to agree for that to hold — CloudFormation decides the change and makes
//! the calls, EventBridge serves them and holds the rules, and Amazon SQS owns the queues the
//! targets name — so the suite lives here rather than in any one of them.
//!
//! The rows differ along WHICH property the update restates, taken from the members the two
//! puts carry (`smithy_query(operation="PutRule")` — `Description`, `EventBusName`,
//! `EventPattern`, `RoleArn`, `ScheduleExpression`, `State` — and
//! `smithy_query(operation="PutTargets")` — `Targets`), rather than restating one template:
//!
//! * the event pattern narrowed;
//! * the description and the state changed together;
//! * the description DROPPED altogether, which the put clears ("if you omit arguments in
//!   PutRule, the old values for those arguments are not kept");
//! * the target list reconciled — one target added, another removed;
//! * the role the rule carries changed;
//! * a scheduled rule's schedule expression changed, on the account's default bus, which is the
//!   only bus a schedule is supported on;
//! * and, as the other side of the same rule, a row whose update also REPLACES the sibling
//!   event bus — a new `Name`, which no EventBridge call renames — under `UpdateReplacePolicy:
//!   Retain`, so the rule's own in-place update is observed beside a replacement the same
//!   update carries out, and the bus that replacement displaced is still there afterwards.
//!
//! Every row leaves the rule's `Name` to CloudFormation, which is what makes the identifier the
//! stack reports for it evidence that the rule was changed rather than recreated.
//!
//! Nothing is waited out: the stack is polled to its terminal status.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{elements, form_encode, members_of, opt_element, physical_ids_of};

/// How long a stack operation is given to leave `*_IN_PROGRESS`.
///
/// The wait is on the CONDITION — the stack is looked at again until it holds — so this is only
/// the point at which nothing carried the operation out at all. Generous, so a loaded host
/// cannot decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long between two looks at a stack that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The bus a rule that names none is on: `PutRule$EventBusName` is "the name or ARN of the
/// event bus to associate with this rule. If you omit this, the default event bus is used".
const DEFAULT_BUS: &str = "default";

/// The logical ids every row declares: the rule under test and the event bus beside it.
const RULE_LOGICAL_ID: &str = "Rule";
const BUS_LOGICAL_ID: &str = "Bus";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process calls CloudFormation makes are signed either way (the credential scope
/// is what routes them).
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
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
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

/// Call one Amazon EventBridge operation (`sigv4Name: events`, service shape `AWSEvents`, which
/// speaks `awsJson1_1`).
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

/// The `DescribeStacks` answer for `stack_name` once its operation has left `*_IN_PROGRESS`, or
/// a panic when nothing settled it inside [`SETTLE_DEADLINE`].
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

/// One event of a stack, as a client reads it: the resource it is about, the status that
/// resource reached and the reason the stack carries for it.
#[derive(Debug)]
struct StackEvent {
    logical_id: String,
    status: String,
    reason: String,
}

/// Every event `DescribeStackEvents` reports for one stack, each member read INSIDE its own
/// block.
async fn stack_events(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack_name: &str,
) -> Vec<StackEvent> {
    let (status, body) = cloudformation(
        router,
        region,
        "DescribeStackEvents",
        &[("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body {body}"
    );
    members_of(&body)
        .into_iter()
        .map(|event| StackEvent {
            logical_id: first_text(event, "LogicalResourceId"),
            status: first_text(event, "ResourceStatus"),
            reason: first_text(event, "ResourceStatusReason"),
        })
        .collect()
}

/// The first `<name>` element of one event block, decoded — an event that carries none reads as
/// the empty string, which is what an event with no reason is.
fn first_text(block: &str, name: &str) -> String {
    elements(block, name).into_iter().next().unwrap_or_default()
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

/// The target ids the rule `name` carries on `bus`, as `ListTargetsByRule` reports them, sorted
/// so a row states one SET rather than an order EventBridge never documents.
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

/// The template every row deploys: the event bus the row names, two Amazon SQS queues a target
/// can point at, and the rule whose declaration the row changes.
///
/// The bus carries `UpdateReplacePolicy: Retain`, so the row that renames it can observe what
/// becomes of the bus the replacement displaced.
fn template(stack: &str, bus_name: &str, rule: Value) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            BUS_LOGICAL_ID: {
                "Type": "AWS::Events::EventBus",
                "UpdateReplacePolicy": "Retain",
                "Properties": { "Name": bus_name }
            },
            "Queue": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": format!("{stack}-queue") }
            },
            "Mirror": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": format!("{stack}-mirror") }
            },
            RULE_LOGICAL_ID: { "Type": "AWS::Events::Rule", "Properties": rule }
        }
    })
    .to_string()
}

/// One target of a rule: the id the declaration gives it and the queue it delivers to, named by
/// that queue's own `Fn::GetAtt … Arn`.
fn queue_target(id: &str, queue_logical_id: &str) -> Value {
    json!({ "Id": id, "Arn": { "Fn::GetAtt": [queue_logical_id, "Arn"] } })
}

/// The bus the rule is bound to, as a declaration on the stack's own bus names it.
fn on_the_declared_bus() -> Value {
    json!({ "Ref": BUS_LOGICAL_ID })
}

/// What the rule must be in EventBridge after the update: every member `DescribeRule` reports
/// for it, so a row states the WHOLE configuration rather than the part it changed.
struct Expected {
    description: Option<&'static str>,
    state: &'static str,
    pattern: Option<fn() -> Value>,
    schedule: Option<&'static str>,
    role_arn: Option<&'static str>,
    /// The target ids the rule must carry, sorted.
    target_ids: &'static [&'static str],
}

/// One row: the two revisions of one stack, and what the rule says must then be true of it.
struct Row {
    case: &'static str,
    /// The Region the stack is deployed in, and so the Region its rule and bus live in.
    region: &'static str,
    /// The stack's name, unique across this suite, and the prefix its queues are named with.
    stack: &'static str,
    /// The bus `Name` the first revision declares, and the one the second does — the same name
    /// for every row but the one whose bus is replaced.
    bus_before: &'static str,
    bus_after: &'static str,
    /// Whether the rule is bound to that declared bus; a row that is not declares no
    /// `EventBusName` at all, so its rule is on the account's default bus.
    rule_on_declared_bus: bool,
    /// The rule's properties before the update, and after it.
    rule_before: fn() -> Value,
    rule_after: fn() -> Value,
    expected: Expected,
}

// --- Row 1: the event pattern narrowed -------------------------------------------------------

fn pattern_before() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "Description": "the orders rule",
        "State": "ENABLED",
        "EventPattern": { "source": ["app.orders"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn pattern_after() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "Description": "the orders rule",
        "State": "ENABLED",
        "EventPattern": { "source": ["app.orders"], "detail-type": ["order.created"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn narrowed_orders_pattern() -> Value {
    json!({ "source": ["app.orders"], "detail-type": ["order.created"] })
}

// --- Row 2: the description and the state changed together -----------------------------------

fn description_and_state_before() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "Description": "before the update",
        "State": "ENABLED",
        "EventPattern": { "source": ["app.payments"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn description_and_state_after() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "Description": "after the update",
        "State": "DISABLED",
        "EventPattern": { "source": ["app.payments"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn payments_pattern() -> Value {
    json!({ "source": ["app.payments"] })
}

// --- Row 3: the description dropped altogether -----------------------------------------------

fn dropped_description_before() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "Description": "a description the next revision drops",
        "State": "ENABLED",
        "EventPattern": { "source": ["app.audit"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn dropped_description_after() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "State": "ENABLED",
        "EventPattern": { "source": ["app.audit"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn audit_pattern() -> Value {
    json!({ "source": ["app.audit"] })
}

// --- Row 4: the target list reconciled -------------------------------------------------------

fn targets_before() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "State": "ENABLED",
        "EventPattern": { "source": ["app.shipments"] },
        "Targets": [
            queue_target("forward", "Queue"),
            queue_target("mirror", "Mirror")
        ]
    })
}

fn targets_after() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "State": "ENABLED",
        "EventPattern": { "source": ["app.shipments"] },
        "Targets": [
            queue_target("mirror", "Mirror"),
            queue_target("archive", "Queue")
        ]
    })
}

fn shipments_pattern() -> Value {
    json!({ "source": ["app.shipments"] })
}

// --- Row 5: the role the rule carries changed ------------------------------------------------

/// The two roles the rule is declared with. IAM is global, so neither ARN carries a Region.
const FIRST_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/a-forwarder";
const SECOND_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/another-forwarder";

fn role_before() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "State": "ENABLED",
        "RoleArn": FIRST_ROLE_ARN,
        "EventPattern": { "source": ["app.invoices"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn role_after() -> Value {
    json!({
        "EventBusName": on_the_declared_bus(),
        "State": "ENABLED",
        "RoleArn": SECOND_ROLE_ARN,
        "EventPattern": { "source": ["app.invoices"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn invoices_pattern() -> Value {
    json!({ "source": ["app.invoices"] })
}

// --- Row 6: a scheduled rule's schedule expression changed -----------------------------------

/// The two schedules the rule is declared with, in the two forms
/// `PutRule$ScheduleExpression` documents ("rate(value unit)" and "cron(fields)").
const FIRST_SCHEDULE: &str = "rate(5 minutes)";
const SECOND_SCHEDULE: &str = "cron(0 12 * * ? *)";

fn schedule_before() -> Value {
    json!({
        "State": "DISABLED",
        "ScheduleExpression": FIRST_SCHEDULE,
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn schedule_after() -> Value {
    json!({
        "State": "DISABLED",
        "ScheduleExpression": SECOND_SCHEDULE,
        "Targets": [queue_target("forward", "Queue")]
    })
}

// --- Row 7: the rule changed in place beside a RETAINED replacement of the bus ---------------

fn beside_a_replacement_before() -> Value {
    json!({
        "State": "ENABLED",
        "EventPattern": { "source": ["app.returns"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn beside_a_replacement_after() -> Value {
    json!({
        "State": "ENABLED",
        "EventPattern": { "source": ["app.returns"], "detail-type": ["return.opened"] },
        "Targets": [queue_target("forward", "Queue")]
    })
}

fn narrowed_returns_pattern() -> Value {
    json!({ "source": ["app.returns"], "detail-type": ["return.opened"] })
}

const ROWS: &[Row] = &[
    Row {
        case: "only the event pattern changes",
        region: "us-west-2",
        stack: "events-rule-pattern-in-place",
        bus_before: "events-rule-pattern-bus",
        bus_after: "events-rule-pattern-bus",
        rule_on_declared_bus: true,
        rule_before: pattern_before,
        rule_after: pattern_after,
        expected: Expected {
            description: Some("the orders rule"),
            state: "ENABLED",
            pattern: Some(narrowed_orders_pattern),
            schedule: None,
            role_arn: None,
            target_ids: &["forward"],
        },
    },
    Row {
        case: "the description and the state change together",
        region: "eu-west-1",
        stack: "events-rule-description-in-place",
        bus_before: "events-rule-description-bus",
        bus_after: "events-rule-description-bus",
        rule_on_declared_bus: true,
        rule_before: description_and_state_before,
        rule_after: description_and_state_after,
        expected: Expected {
            description: Some("after the update"),
            state: "DISABLED",
            pattern: Some(payments_pattern),
            schedule: None,
            role_arn: None,
            target_ids: &["forward"],
        },
    },
    Row {
        case: "the description is dropped altogether",
        region: "ap-northeast-1",
        stack: "events-rule-dropped-description",
        bus_before: "events-rule-dropped-description-bus",
        bus_after: "events-rule-dropped-description-bus",
        rule_on_declared_bus: true,
        rule_before: dropped_description_before,
        rule_after: dropped_description_after,
        expected: Expected {
            description: None,
            state: "ENABLED",
            pattern: Some(audit_pattern),
            schedule: None,
            role_arn: None,
            target_ids: &["forward"],
        },
    },
    Row {
        case: "one target is added and another removed",
        region: "us-east-2",
        stack: "events-rule-targets-in-place",
        bus_before: "events-rule-targets-bus",
        bus_after: "events-rule-targets-bus",
        rule_on_declared_bus: true,
        rule_before: targets_before,
        rule_after: targets_after,
        expected: Expected {
            description: None,
            state: "ENABLED",
            pattern: Some(shipments_pattern),
            schedule: None,
            role_arn: None,
            target_ids: &["archive", "mirror"],
        },
    },
    Row {
        case: "the role the rule carries changes",
        region: "us-west-2",
        stack: "events-rule-role-in-place",
        bus_before: "events-rule-role-bus",
        bus_after: "events-rule-role-bus",
        rule_on_declared_bus: true,
        rule_before: role_before,
        rule_after: role_after,
        expected: Expected {
            description: None,
            state: "ENABLED",
            pattern: Some(invoices_pattern),
            schedule: None,
            role_arn: Some(SECOND_ROLE_ARN),
            target_ids: &["forward"],
        },
    },
    Row {
        case: "a scheduled rule's schedule expression changes on the default bus",
        region: "eu-west-1",
        stack: "events-rule-schedule-in-place",
        bus_before: "events-rule-schedule-bus",
        bus_after: "events-rule-schedule-bus",
        rule_on_declared_bus: false,
        rule_before: schedule_before,
        rule_after: schedule_after,
        expected: Expected {
            description: None,
            state: "DISABLED",
            pattern: None,
            schedule: Some(SECOND_SCHEDULE),
            role_arn: None,
            target_ids: &["forward"],
        },
    },
    Row {
        case: "the rule changes in place while the same update replaces the retained bus",
        region: "ap-northeast-1",
        stack: "events-rule-beside-a-replacement",
        bus_before: "events-rule-beside-a-replacement-bus-one",
        bus_after: "events-rule-beside-a-replacement-bus-two",
        rule_on_declared_bus: false,
        rule_before: beside_a_replacement_before,
        rule_after: beside_a_replacement_after,
        expected: Expected {
            description: None,
            state: "ENABLED",
            pattern: Some(narrowed_returns_pattern),
            schedule: None,
            role_arn: None,
            target_ids: &["forward"],
        },
    },
];

#[tokio::test]
async fn an_update_restating_only_what_the_rules_puts_take_is_applied_to_the_rule_that_exists() {
    let router = build_router();
    for row in ROWS {
        let Row {
            case,
            region,
            stack,
            ..
        } = *row;
        let bus_before = row.rule_on_declared_bus.then_some(row.bus_before);
        let bus_after = row.rule_on_declared_bus.then_some(row.bus_after);

        // The stack is created with the first revision, and the rule it declares is in
        // EventBridge on the bus that revision binds it to.
        let created = template(stack, row.bus_before, (row.rule_before)());
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", stack), ("TemplateBody", &created)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(&router, region, case, stack).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
        );
        let before_id = physical_id(&router, region, case, stack, RULE_LOGICAL_ID).await;
        let before_rule = describe_rule(&router, region, case, &before_id, bus_before).await;
        assert_eq!(
            before_rule.get("EventBusName").and_then(Value::as_str),
            Some(bus_before.unwrap_or(DEFAULT_BUS)),
            "case {case:?}: expected the created rule on the bus the template named, got \
             {before_rule}"
        );

        // ...and then updated to the second one, which restates only properties the rule's own
        // puts take.
        let updated = template(stack, row.bus_after, (row.rule_after)());
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[("StackName", stack), ("TemplateBody", &updated)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        let described = settled_stack(&router, region, case, stack).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: expected the update to complete, got {described}"
        );

        // The rule the owning service's own update applies to keeps the identifier it has.
        let after_id = physical_id(&router, region, case, stack, RULE_LOGICAL_ID).await;
        assert_eq!(
            after_id, before_id,
            "case {case:?}: expected the rule to keep its physical id across an update that \
             restates only what the puts take, got {before_id:?} then {after_id:?}"
        );

        // The change is reported as one the deployment carried out, with nothing to explain.
        let happened = stack_events(&router, region, case, stack).await;
        let rule_rows: Vec<&StackEvent> = happened
            .iter()
            .filter(|event| event.logical_id == RULE_LOGICAL_ID)
            .collect();
        let completed: Vec<&StackEvent> = rule_rows
            .iter()
            .copied()
            .filter(|event| event.status == "UPDATE_COMPLETE")
            .collect();
        assert_eq!(
            completed.len(),
            1,
            "case {case:?}: expected exactly one UPDATE_COMPLETE event for the rule, got \
             {rule_rows:?}"
        );
        assert_eq!(
            completed[0].reason, "",
            "case {case:?}: expected no reason on the rule's UPDATE_COMPLETE event, got {:?}",
            completed[0].reason
        );
        let failed: Vec<&StackEvent> = rule_rows
            .iter()
            .copied()
            .filter(|event| event.status.ends_with("_FAILED"))
            .collect();
        assert!(
            failed.is_empty(),
            "case {case:?}: expected no failed event for the rule, got {failed:?}"
        );

        // The rule in EventBridge carries the configuration the second revision states — every
        // member of it, so a put that dropped one is caught as well as one that ignored a change.
        let after_rule = describe_rule(&router, region, case, &after_id, bus_after).await;
        assert_eq!(
            after_rule.get("Description").and_then(Value::as_str),
            row.expected.description,
            "case {case:?}: expected the declared description {:?}, got {after_rule}",
            row.expected.description
        );
        assert_eq!(
            after_rule.get("State").and_then(Value::as_str),
            Some(row.expected.state),
            "case {case:?}: expected the declared state {:?}, got {after_rule}",
            row.expected.state
        );
        let held_pattern: Option<Value> = after_rule
            .get("EventPattern")
            .and_then(Value::as_str)
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null));
        assert_eq!(
            held_pattern,
            row.expected.pattern.map(|pattern| pattern()),
            "case {case:?}: expected the declared event pattern {:?}, got {after_rule}",
            row.expected.pattern.map(|pattern| pattern())
        );
        assert_eq!(
            after_rule.get("ScheduleExpression").and_then(Value::as_str),
            row.expected.schedule,
            "case {case:?}: expected the declared schedule {:?}, got {after_rule}",
            row.expected.schedule
        );
        assert_eq!(
            after_rule.get("RoleArn").and_then(Value::as_str),
            row.expected.role_arn,
            "case {case:?}: expected the declared role {:?}, got {after_rule}",
            row.expected.role_arn
        );
        let installed = installed_target_ids(&router, region, case, &after_id, bus_after).await;
        assert_eq!(
            installed, row.expected.target_ids,
            "case {case:?}: expected the declared targets {:?} on the rule the stack reports, \
             got {installed:?}",
            row.expected.target_ids
        );

        // A sibling the same update REPLACED is reported under the identifier the new revision
        // asks for, and the one it displaced is still there: its `UpdateReplacePolicy` says to
        // keep it.
        let reported_bus = physical_id(&router, region, case, stack, BUS_LOGICAL_ID).await;
        assert_eq!(
            reported_bus, row.bus_after,
            "case {case:?}: expected the stack to report the bus the update declares, got \
             {reported_bus:?}"
        );
        if row.bus_after != row.bus_before {
            let (status, retained) = events(
                &router,
                region,
                "DescribeEventBus",
                &json!({ "Name": row.bus_before }),
            )
            .await;
            assert_eq!(
                (status, retained.get("Name").and_then(Value::as_str)),
                (200, Some(row.bus_before)),
                "case {case:?}: expected the bus the replacement displaced to be retained, got \
                 {status} with body {retained}"
            );
        }
        let (status, declared_bus) = events(
            &router,
            region,
            "DescribeEventBus",
            &json!({ "Name": row.bus_after }),
        )
        .await;
        assert_eq!(
            (status, declared_bus.get("Name").and_then(Value::as_str)),
            (200, Some(row.bus_after)),
            "case {case:?}: expected the bus the update declares to be in EventBridge, got \
             {status} with body {declared_bus}"
        );
    }
}
