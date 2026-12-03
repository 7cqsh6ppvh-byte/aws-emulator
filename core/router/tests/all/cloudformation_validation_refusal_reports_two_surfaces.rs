// SPDX-License-Identifier: CC0-1.0

//! A stack operation CloudFormation refuses at a PRE-DEPLOYMENT validation reports that
//! refusal on TWO surfaces, with two different texts.
//!
//! The rule under test: **when a pre-deployment validation stage refuses a stack operation,
//! the stack's own failure event carries the fixed AGGREGATE sentence over the errors the
//! stage collected — their count and the pointer at `DescribeEvents` — beside
//! `DetailedStatus` `VALIDATION_FAILED`, while each error's per-resource diagnosis lives on
//! its own `DescribeEvents` operation event (`EventType` `VALIDATION_ERROR`, with the
//! validation's name, status, failure mode, path and reason). Nothing is provisioned, so the
//! stack lists no resource, no resource of it reports an event of its own, and whatever
//! already held the name is untouched.**
//!
//! The case this suite adds to the existence check's own table (which lives in the
//! CloudFormation crate, over the four owning services whose names a CLIENT can take) is a
//! name the owning service holds that NOBODY created: the account's `default` event bus,
//! which exists in every Region before any call is made. Two crates have to agree for the
//! rule to hold there — CloudFormation puts the existence question, EventBridge answers it —
//! so the suite lives here rather than in either one.
//!
//! The rows differ along what the rule generalises over: WHO holds the name (the owning
//! service itself, with no record anything wrote; the same service in a Region whose records
//! it has written; a client, through that service's own wire; and nobody, as the control),
//! and WHICH Region the stack is deployed in. Two boundaries are their own cases: the
//! pre-existing bus survives the failed create AND the stack's deletion, and a request that
//! turns the validations off reaches EventBridge, whose own refusal is then the FAILED
//! RESOURCE's to report and never the aggregate sentence.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use super::query_wire::{elements, form_encode, members_of, opt_element};

/// The text of one element of an answer, with the entities the XML serializer escaped decoded
/// back — so a reason quoting a resource type and an identifier compares as the service wrote
/// it rather than as its escaping ([`elements`] is the decoding reader; this is its
/// first-element form).
fn text(xml: &str, tag: &str) -> String {
    elements(xml, tag).into_iter().next().unwrap_or_default()
}

/// How long a stack operation is given to leave `*_IN_PROGRESS`.
///
/// The wait below is on the CONDITION — it looks again until the stack has settled — so this
/// is only the point at which nothing settled it at all. Generous, so a loaded host cannot
/// decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long between two looks at a stack that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The account id every ARN this emulator mints carries.
const ACCOUNT_ID: &str = "000000000000";

/// The event bus every account owns in every Region, which no call creates:
/// `DescribeEventBus` reports "the name of the event bus. Currently, this is always
/// default", and `CreateEventBus` refuses the name ("you can't use the name default for a
/// custom event bus").
const DEFAULT_BUS: &str = "default";

/// The resource type the templates below declare.
const EVENT_BUS_TYPE: &str = "AWS::Events::EventBus";

/// The logical id every template declares the resource under test at, and the uncontested
/// sibling beside it — nothing is asked of any owning service once the stage fails, so the
/// sibling is not created either.
const BUS: &str = "Bus";
const SIBLING: &str = "Sibling";

/// The validation CloudFormation names for the check that a resource an operation would
/// create does not already exist. Source:
/// `service-com-amazonaws-cloudformation-cloudformation`'s
/// `state::early_validation::NAME_CONFLICT_VALIDATION`.
const NAME_CONFLICT_VALIDATION: &str = "NAME_CONFLICT_VALIDATION";

/// The `EventType` a validation result is reported under, from the model's `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")`:
/// `[STACK_EVENT, PROGRESS_EVENT, VALIDATION_ERROR, PROVISIONING_ERROR,
/// HOOK_INVOCATION_ERROR]`).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationStatus` for a validation that failed, from the model's
/// `ValidationStatus` enum (`[FAILED, SKIPPED]`).
const VALIDATION_STATUS_FAILED: &str = "FAILED";

/// `OperationEvent$ValidationFailureMode` for a validation whose failure stops the
/// operation, from the model's `HookFailureMode` enum (`[FAIL, WARN]`).
const VALIDATION_FAILURE_MODE_FAIL: &str = "FAIL";

/// `StackEvent$DetailedStatus` for an operation a pre-deployment validation failed, from the
/// model's `DetailedStatus` enum (`[CONFIGURATION_COMPLETE, VALIDATION_FAILED]`, whose
/// `VALIDATION_FAILED` is documented as "template validation failed because of invalid
/// properties in the template").
const DETAILED_STATUS_VALIDATION_FAILED: &str = "VALIDATION_FAILED";

/// The statuses a stack reaches in these cases, as `DescribeStacks` and the stack's own
/// events report them.
const CREATE_FAILED: &str = "CREATE_FAILED";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// CloudFormation's own sentence for a resource it cannot create because one already exists
/// under the identifier the declaration asked for: fixed text around the declared type and
/// that identifier, both taken from the template. Source:
/// `state::early_validation::already_exists`.
fn already_exists(resource_type: &str, identifier: &str) -> String {
    format!("Resource of type '{resource_type}' with identifier '{identifier}' already exists.")
}

/// What the STACK reports for a failure of ANY of CloudFormation's pre-deployment
/// validations: the count of errors the stage collected and where each one's detail is read.
/// All fixed text apart from that count. Source:
/// `state::early_validation::validation_failure_summary`.
fn validation_summary(errors: usize) -> String {
    format!(
        "Validation failed with {errors} error(s). Call DescribeEvents to retrieve the full \
         list of issues with resource and property details, resolve each error, then retry \
         the operation."
    )
}

/// The path into the submitted template a validation about ONE RESOURCE was applied at: the
/// `Resources` entry its logical id names. Source: `state::early_validation::resource_path`.
fn resource_path(logical_id: &str) -> String {
    format!("/Resources/{logical_id}")
}

/// The ARN EventBridge mints for the bus `name` in `region`.
fn event_bus_arn(region: &str, name: &str) -> String {
    format!("arn:aws:events:{region}:{ACCOUNT_ID}:event-bus/{name}")
}

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process call CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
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

/// The `DescribeStacks` answer for `stack` once its operation has left `*_IN_PROGRESS`, or a
/// panic when nothing settled it inside [`SETTLE_DEADLINE`].
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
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
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}, so nothing \
             settled it: {described}"
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// One stack event, as a client reads it off `DescribeStackEvents`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StackEvent {
    logical_id: String,
    status: String,
    detailed_status: String,
    reason: String,
}

/// Every event `DescribeStackEvents` reports for `stack`, newest first.
async fn stack_events(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<StackEvent> {
    let (status, body) =
        cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body \
         {body}"
    );
    members_of(&body)
        .into_iter()
        .map(|event| StackEvent {
            logical_id: text(event, "LogicalResourceId"),
            status: text(event, "ResourceStatus"),
            detailed_status: text(event, "DetailedStatus"),
            reason: text(event, "ResourceStatusReason"),
        })
        .collect()
}

/// One validation RESULT, as a client reads it off `DescribeEvents`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ValidationResult {
    logical_id: String,
    resource_type: String,
    event_type: String,
    name: String,
    status: String,
    failure_mode: String,
    reason: String,
    path: String,
}

/// The validation results `DescribeEvents` reports for `stack`: one per operation event that
/// carries a `ValidationName`.
async fn validation_results(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<ValidationResult> {
    let (status, body) =
        cloudformation(router, region, "DescribeEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeEvents, got {status} with body {body}"
    );
    members_of(&body)
        .into_iter()
        .filter(|event| opt_element(event, "ValidationName").is_some())
        .map(|event| ValidationResult {
            logical_id: text(event, "LogicalResourceId"),
            resource_type: text(event, "ResourceType"),
            event_type: text(event, "EventType"),
            name: text(event, "ValidationName"),
            status: text(event, "ValidationStatus"),
            failure_mode: text(event, "ValidationFailureMode"),
            reason: text(event, "ValidationStatusReason"),
            path: text(event, "ValidationPath"),
        })
        .collect()
}

/// The logical ids `ListStackResources` reports for `stack`, in the order it reports them.
async fn listed_resources(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<String> {
    let (status, body) =
        cloudformation(router, region, "ListStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListStackResources, got {status} with body \
         {body}"
    );
    elements(&body, "LogicalResourceId")
}

/// The ARN EventBridge reports for the bus `name`, or `None` when that service holds no bus
/// under the name.
async fn reported_bus_arn(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> Option<String> {
    let (status, described) =
        events(router, region, "DescribeEventBus", &json!({ "Name": name })).await;
    if status != 200 {
        return None;
    }
    described
        .get("Arn")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Create a bus through EventBridge's OWN wire, so the name is held outside any stack — the
/// case the pre-deployment existence check is about.
async fn seed_bus(router: &MultiServiceRouter, region: &str, case: &str, name: &str) {
    let (status, created) =
        events(router, region, "CreateEventBus", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the setup CreateEventBus({name}) must answer 200, got {status} with \
         body {created}"
    );
}

/// `CreateStack` with the row's template, and whatever else the row asks for beyond it.
async fn create_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    template: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut members: Vec<(&str, &str)> =
        vec![("StackName", stack), ("TemplateBody", template)];
    members.extend_from_slice(extra);
    cloudformation(router, region, "CreateStack", &members).await
}

/// The template a row deploys: the bus under test, and one uncontested bus beside it.
fn template(declared: &str, sibling: &str) -> String {
    let declaration = |name: &str| {
        json!({
            "Type": EVENT_BUS_TYPE,
            "Properties": { "Name": name }
        })
    };
    let mut resources = serde_json::Map::new();
    resources.insert(BUS.to_string(), declaration(declared));
    resources.insert(SIBLING.to_string(), declaration(sibling));
    json!({ "Resources": Value::Object(resources) }).to_string()
}

/// One row of the table: who holds the name the template declares, and where.
struct Row {
    case: &'static str,
    /// The Region the stack is deployed in, and so the Region the names live in.
    region: &'static str,
    stack: &'static str,
    /// A bus to create through EventBridge's own wire first, where the row has one: the
    /// client-held name of the third row, and the unrelated bus whose create makes the second
    /// row's Region one that service has written records for.
    seeded_bus: Option<&'static str>,
    /// The name the template declares for the resource under test.
    declared: &'static str,
    /// Whether the owning service already holds that name.
    collides: bool,
    /// The uncontested bus declared beside it, which no row's service holds.
    sibling: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the account's default bus, in a Region nothing has written",
        region: "us-east-1",
        stack: "events-default-fresh",
        seeded_bus: None,
        declared: DEFAULT_BUS,
        collides: true,
        sibling: "events-default-fresh-sibling",
    },
    Row {
        case: "the account's default bus, in a Region that already holds a custom bus",
        region: "eu-west-1",
        stack: "events-default-written",
        seeded_bus: Some("events-default-written-held"),
        declared: DEFAULT_BUS,
        collides: true,
        sibling: "events-default-written-sibling",
    },
    Row {
        case: "a custom bus a client created through EventBridge's own wire",
        region: "ap-southeast-2",
        stack: "events-custom-held",
        seeded_bus: Some("events-custom-held-bus"),
        declared: "events-custom-held-bus",
        collides: true,
        sibling: "events-custom-held-sibling",
    },
    Row {
        case: "the control: a bus name nothing holds",
        region: "us-west-2",
        stack: "events-no-conflict",
        seeded_bus: None,
        declared: "events-no-conflict-bus",
        collides: false,
        sibling: "events-no-conflict-sibling",
    },
];

/// Every row: a create whose declared name the owning service already holds is refused before
/// anything is provisioned, with the aggregate sentence on the stack and the detail on
/// `DescribeEvents`; the control row deploys.
#[tokio::test]
async fn a_refused_validation_reports_the_aggregate_reason_and_the_detail_apart() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();
        if let Some(seeded) = row.seeded_bus {
            seed_bus(&router, row.region, case, seeded).await;
        }
        // What the owning service reports for the contested name BEFORE the stack is
        // deployed, read through its own wire: the account's default bus is there without
        // anything having created it, and a name nothing holds is absent.
        let held_before = reported_bus_arn(&router, row.region, row.declared).await;
        assert_eq!(
            held_before.is_some(),
            row.collides,
            "case {case:?}: expected EventBridge to hold {:?} only where the row collides, \
             got {held_before:?}",
            row.declared
        );

        let (status, created) = create_stack(
            &router,
            row.region,
            row.stack,
            &template(row.declared, row.sibling),
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {status} with body {created}"
        );

        let settled = settled_stack(&router, row.region, case, row.stack).await;
        let expected_status = if row.collides {
            ROLLBACK_COMPLETE
        } else {
            CREATE_COMPLETE
        };
        let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reached, expected_status,
            "case {case:?}: expected the stack to settle {expected_status}, got {reached:?} \
             in {settled}"
        );

        let aggregate = validation_summary(1);
        let detail = already_exists(EVENT_BUS_TYPE, row.declared);
        if row.collides {
            let settled_reason = opt_element(&settled, "StackStatusReason").unwrap_or_default();
            assert_eq!(
                settled_reason, aggregate,
                "case {case:?}: expected the stack to report {aggregate:?}, got \
                 {settled_reason:?}"
            );
        }

        // The stack's own failure event is where the aggregate sentence is reported, beside
        // the detailed status the model gives a validation failure.
        let recorded = stack_events(&router, row.region, case, row.stack).await;
        let failed: Vec<&StackEvent> = recorded
            .iter()
            .filter(|event| event.logical_id == row.stack && event.status == CREATE_FAILED)
            .collect();
        assert_eq!(
            failed.len(),
            usize::from(row.collides),
            "case {case:?}: expected one stack-level {CREATE_FAILED} for a failed validation \
             and none otherwise, got {recorded:?}"
        );
        if let Some(event) = failed.first() {
            assert_eq!(
                (event.detailed_status.as_str(), event.reason.as_str()),
                (DETAILED_STATUS_VALIDATION_FAILED, aggregate.as_str()),
                "case {case:?}: expected the stack's failure event to report \
                 {DETAILED_STATUS_VALIDATION_FAILED} and {aggregate:?}, got {event:?}"
            );
            assert_ne!(
                event.reason, detail,
                "case {case:?}: the per-resource diagnosis must not be the stack's reason"
            );
        }

        // Nothing was asked of the owning service: neither the contested resource nor the
        // uncontested one beside it reports an event of its own.
        let about_the_resources: Vec<&StackEvent> = recorded
            .iter()
            .filter(|event| event.logical_id == BUS || event.logical_id == SIBLING)
            .collect();
        assert_eq!(
            about_the_resources.is_empty(),
            row.collides,
            "case {case:?}: expected resource events only where the template was deployed, \
             got {about_the_resources:?}"
        );

        // ...and the detail of the failure is the validation result `DescribeEvents` carries,
        // about the resource nothing was done to.
        let results = validation_results(&router, row.region, case, row.stack).await;
        let expected_results: Vec<ValidationResult> = if row.collides {
            vec![ValidationResult {
                logical_id: BUS.to_string(),
                resource_type: EVENT_BUS_TYPE.to_string(),
                event_type: VALIDATION_ERROR.to_string(),
                name: NAME_CONFLICT_VALIDATION.to_string(),
                status: VALIDATION_STATUS_FAILED.to_string(),
                failure_mode: VALIDATION_FAILURE_MODE_FAIL.to_string(),
                reason: detail.clone(),
                path: resource_path(BUS),
            }]
        } else {
            Vec::new()
        };
        assert_eq!(
            results, expected_results,
            "case {case:?}: expected the validation results {expected_results:?}, got \
             {results:?}"
        );

        // Nothing was provisioned, so the stack holds no resource at all — and the control
        // row's stack holds both the template declared.
        let listed = listed_resources(&router, row.region, case, row.stack).await;
        let expected_listed: Vec<String> = if row.collides {
            Vec::new()
        } else {
            vec![BUS.to_string(), SIBLING.to_string()]
        };
        let mut sorted = listed.clone();
        sorted.sort();
        assert_eq!(
            sorted, expected_listed,
            "case {case:?}: expected the stack to list {expected_listed:?}, got {listed:?}"
        );

        // The bus that was already there is untouched — same ARN, read through the owning
        // service's own wire — and the uncontested sibling was never created.
        let held_after = reported_bus_arn(&router, row.region, row.declared).await;
        let expected_after = if row.collides {
            held_before.clone()
        } else {
            Some(event_bus_arn(row.region, row.declared))
        };
        assert_eq!(
            held_after, expected_after,
            "case {case:?}: expected EventBridge to report {expected_after:?} for {:?} after \
             the operation, got {held_after:?}",
            row.declared
        );
        let sibling_arn = reported_bus_arn(&router, row.region, row.sibling).await;
        let expected_sibling = (!row.collides).then(|| event_bus_arn(row.region, row.sibling));
        assert_eq!(
            sibling_arn, expected_sibling,
            "case {case:?}: expected the uncontested sibling to exist only where the \
             deployment ran, got {sibling_arn:?}"
        );
    }
}

/// The boundary the refusal is only correct at if the resource it was about really survives:
/// the account's default bus is the same bus before the create, after the refused create, and
/// after the stack is deleted — the stack never managed it, so its deletion takes nothing of
/// EventBridge's away.
#[tokio::test]
async fn the_bus_the_refusal_was_about_outlives_the_failed_stack() {
    let case = "the account's default bus, through a refused create and a DeleteStack";
    let region = "eu-central-1";
    let stack = "events-default-survives";
    let router = build_router();

    let before = reported_bus_arn(&router, region, DEFAULT_BUS).await;
    assert_eq!(
        before,
        Some(event_bus_arn(region, DEFAULT_BUS)),
        "case {case:?}: the account's default bus must be there before anything is deployed, \
         got {before:?}"
    );

    let (status, created) = create_stack(
        &router,
        region,
        stack,
        &template(DEFAULT_BUS, "events-default-survives-sibling"),
        &[],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must answer 200, got {status} with body {created}"
    );
    // The stack is read back by its own id from here on: a stack that has been DELETED is no
    // longer addressable by name ("deleted stacks … you must specify the unique stack ID"),
    // and the deletion below is what this case ends with.
    let stack_id = text(&created, "StackId");
    let settled = settled_stack(&router, region, case, &stack_id).await;
    let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reached, ROLLBACK_COMPLETE,
        "case {case:?}: expected the refused create to settle {ROLLBACK_COMPLETE}, got \
         {reached:?} in {settled}"
    );
    let after_create = reported_bus_arn(&router, region, DEFAULT_BUS).await;
    assert_eq!(
        after_create, before,
        "case {case:?}: expected the default bus to be untouched by the refused create, got \
         {after_create:?}"
    );

    let (status, deleted) =
        cloudformation(&router, region, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack must answer 200, got {status} with body {deleted}"
    );
    let settled = settled_stack(&router, region, case, &stack_id).await;
    let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reached, DELETE_COMPLETE,
        "case {case:?}: expected the deletion to settle {DELETE_COMPLETE}, got {reached:?} \
         in {settled}"
    );
    let after_delete = reported_bus_arn(&router, region, DEFAULT_BUS).await;
    assert_eq!(
        after_delete, before,
        "case {case:?}: expected the default bus to outlive the deleted stack, got \
         {after_delete:?}"
    );
}

/// The other boundary: `DisableValidation` turns the pre-deployment stage off, so the same
/// declaration reaches EventBridge. The failure is then the RESOURCE's — its own event
/// carries the owning service's refusal, the stack reports the summary over the resources
/// that failed, and no validation result is recorded at all.
#[tokio::test]
async fn disabling_the_validations_defers_the_conflict_to_the_owning_service() {
    let case = "the account's default bus, with the pre-deployment validations disabled";
    let region = "ca-central-1";
    let stack = "events-default-unvalidated";
    let router = build_router();

    let before = reported_bus_arn(&router, region, DEFAULT_BUS).await;
    assert_eq!(
        before,
        Some(event_bus_arn(region, DEFAULT_BUS)),
        "case {case:?}: the account's default bus must be there before anything is deployed, \
         got {before:?}"
    );

    let (status, created) = create_stack(
        &router,
        region,
        stack,
        &template(DEFAULT_BUS, "events-default-unvalidated-sibling"),
        &[("DisableValidation", "true")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must answer 200, got {status} with body {created}"
    );
    let settled = settled_stack(&router, region, case, stack).await;
    let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reached, ROLLBACK_COMPLETE,
        "case {case:?}: expected the failed create to settle {ROLLBACK_COMPLETE}, got \
         {reached:?} in {settled}"
    );

    // The resource was really asked for, so the refusal is on ITS event...
    let recorded = stack_events(&router, region, case, stack).await;
    let on_the_resource: Vec<&StackEvent> = recorded
        .iter()
        .filter(|event| event.logical_id == BUS && event.status == CREATE_FAILED)
        .collect();
    assert_eq!(
        on_the_resource.len(),
        1,
        "case {case:?}: expected one {CREATE_FAILED} event about {BUS}, got {recorded:?}"
    );
    let on_the_resource = on_the_resource[0];
    // The refusal quoted is the OWNING service's own sentence for the name it already holds,
    // which is what a resource handler's message carries.
    let owning_services_refusal = format!("Event bus {DEFAULT_BUS} already exists.");
    assert!(
        on_the_resource.reason.contains(&owning_services_refusal),
        "case {case:?}: expected the resource's event to quote {owning_services_refusal:?}, \
         got {on_the_resource:?}"
    );

    // ...and what the STACK reports is the summary over the resources that failed, never any
    // validation stage's aggregate sentence. The resources this create DID make are being
    // removed again at the same instant, so that summary is on the event of the rollback the
    // failure owes rather than on a CREATE_FAILED the stack never rests in.
    let stack_level: Vec<&StackEvent> = recorded
        .iter()
        .filter(|event| event.logical_id == stack)
        .collect();
    let expected_prefix = format!("The following resource(s) failed to create: [{BUS}].");
    let reporting: Vec<&&StackEvent> = stack_level
        .iter()
        .filter(|event| event.reason.starts_with(&expected_prefix))
        .collect();
    assert_eq!(
        reporting.len(),
        1,
        "case {case:?}: expected one stack-level event reporting {expected_prefix:?}, got \
         {stack_level:?}"
    );
    let aggregate = validation_summary(1);
    assert!(
        stack_level.iter().all(|event| event.reason != aggregate),
        "case {case:?}: a provisioning failure must report no validation summary, got \
         {stack_level:?}"
    );

    // No validation ran, so `DescribeEvents` carries no validation result...
    let results = validation_results(&router, region, case, stack).await;
    assert!(
        results.is_empty(),
        "case {case:?}: expected no validation result for an operation that disabled the \
         validations, got {results:?}"
    );
    // ...and the bus the create could not take is still the account's own.
    let after = reported_bus_arn(&router, region, DEFAULT_BUS).await;
    assert_eq!(
        after, before,
        "case {case:?}: expected the default bus to be untouched by the failed create, got \
         {after:?}"
    );
}
