// SPDX-License-Identifier: CC0-1.0

//! Replacing an `AWS::Events::Rule` whose declared `Name` an update changes, under each value
//! `UpdateReplacePolicy` takes.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource INSIDE the update, so every event the stack
//! records for that logical id belongs to the UPDATE family — `UPDATE_IN_PROGRESS` announcing that
//! a new physical resource is being created, `UPDATE_IN_PROGRESS` reporting that create initiated,
//! then `UPDATE_COMPLETE` carrying the NEW physical id — and what becomes of the OLD physical
//! resource in the update's cleanup phase is that resource's own `UpdateReplacePolicy`: `Retain`
//! asks the owning service NOTHING about it and records one `DELETE_SKIPPED` against the old
//! physical id, so the resource outlives both the update and the stack's own deletion, while every
//! other value deletes it and records `DELETE_IN_PROGRESS` then `DELETE_COMPLETE` against it.**
//!
//! Two crates have to agree for that to hold — CloudFormation decides whether the resource is
//! replaced, how the replacement is reported and whether a delete is issued at all, and Amazon
//! EventBridge is the service that holds the rules and answers `DescribeRule` for them — so the
//! suite lives here rather than in either of them.
//!
//! Without it a client that follows `DescribeStackEvents` to decide what an update did cannot tell
//! a replacement from a first create and never sees the one sentence that announces an existing
//! resource is about to be re-created; and a rule declared with `UpdateReplacePolicy` `Retain` —
//! whose whole point is to outlive the replacement — is destroyed while the event stream reports a
//! successful delete rather than a skip.
//!
//! The rows differ along what the rule generalises over rather than restating one template: the
//! `UpdateReplacePolicy` the declaration carries (each of the three values the attribute publishes
//! and a declaration stating none, whose documented default is to delete), and whether the
//! replacing update follows an IN-PLACE update of the same rule, so the attribute and the identity
//! are read off a record an earlier update already rewrote rather than off a freshly created one.
//! That in-place revision is the other side of the same rule: a declaration restating only what
//! the owning put takes is applied to the rule that exists, keeps its physical id and carries no
//! replacement sentence.
//!
//! Every assertion is a client's: the stack is read through `DescribeStacks`,
//! `DescribeStackResource` and `DescribeStackEvents` — the events of one operation picked out by
//! the `ClientRequestToken` that operation was called with — and both rules through EventBridge's
//! own wire, so a rule reported as retained is one that service really still holds.
//!
//! Nothing is waited out: the stack is polled to its terminal status, and a displaced rule is
//! polled until EventBridge no longer holds it.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{form_encode, members_of, opt_element};

/// The Region every call here is signed for and addressed in, and so the Region the rules live
/// in.
const REGION: &str = "us-west-2";

/// The CloudFormation API version an awsQuery body carries.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";

/// The logical id the rule is declared under, and the template parameter its `Name` reads — the
/// parameter is what makes a rename a change of the stack's INPUT rather than of its template,
/// which is how a client renames a resource in practice.
const LOGICAL_ID: &str = "Rule";
const PARAMETER: &str = "RuleNameParam";

/// The bus a rule that names none is on: `PutRule$EventBusName` is "the name or ARN of the event
/// bus to associate with this rule. If you omit this, the default event bus is used".
const DEFAULT_BUS: &str = "default";

/// The three values `UpdateReplacePolicy` publishes: `Delete` ("CloudFormation deletes the
/// resource"), `Retain` ("CloudFormation keeps the resource without deleting the resource or its
/// contents") and `Snapshot` ("for resources that support snapshots, CloudFormation creates a
/// snapshot for the resource before deleting it"). Written out rather than read off a crate
/// constant: these are the words a template author writes, so a literal is what catches the
/// attribute being read under another spelling.
const RETAIN: &str = "Retain";
const DELETE: &str = "Delete";
const SNAPSHOT: &str = "Snapshot";

/// The statuses and reasons a client reads off the wire, spelled out for the reason [`RETAIN`] is.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";
const DELETE_FAILED: &str = "DELETE_FAILED";

/// The sentence CloudFormation records on the `UPDATE_IN_PROGRESS` event that OPENS the creation
/// of a resource an update replaces — entirely fixed text, which is what distinguishes a
/// replacement from a change applied to the resource that was already there.
const REPLACEMENT_REASON: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";

/// The sentence CloudFormation records on the in-progress event that reports the create of the
/// replacement reached the resource's provisioner — fixed text too.
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// Any status of an operation still in flight, as `StackStatus` spells them.
const IN_FLIGHT_SUFFIX: &str = "_IN_PROGRESS";

/// The two families of resource status, as a client branches on their prefixes.
const CREATE_FAMILY: &str = "CREATE_";
const UPDATE_FAMILY: &str = "UPDATE_";

/// How long a poll waits for a stack to settle or for a displaced rule to disappear, and how
/// often it looks. What is waited FOR is the condition appearing, never a length of time: the
/// deadline is far above the span this emulator gives a transition, so a loaded host cannot
/// decide a case.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const SETTLE_POLL: Duration = Duration::from_millis(50);

/// CloudFormation and Amazon EventBridge over ONE shared engine, as `core/router/src/lib.rs`
/// mounts them — so the rules a stack creates are the rules this suite's own EventBridge calls
/// reach.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header scoped to `service` in [`REGION`], which is what routes the
/// request and what each handler reads its Region from. The signature is never checked: this
/// router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={CLOUDFORMATION_VERSION}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// One request member, as the pair [`cloudformation`] takes.
fn member(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// The `Parameters` members a call carries for the one parameter these templates declare, indexed
/// from 1 as an AWS SDK sends them.
fn parameter(value: &str) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", PARAMETER),
        member("Parameters.member.1.ParameterValue", value),
    ]
}

/// One Amazon EventBridge operation (`sigv4Name: events`, service shape `AWSEvents`, which speaks
/// `awsJson1_1`).
async fn events(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events"))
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

/// What `DescribeRule` answers for the rule `name` on the account's default bus.
async fn describe_rule(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    events(router, "DescribeRule", &json!({ "Name": name })).await
}

/// The `Description` EventBridge reports for the rule `name`, or `None` when that service no
/// longer holds it.
async fn held_description(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (status, described) = describe_rule(router, name).await;
    if status != 200 {
        return None;
    }
    Some(
        described
            .get("Description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// `DescribeRule` for `name` once EventBridge no longer holds it, or the last answer read when
/// nothing removed it inside [`SETTLE_DEADLINE`].
///
/// The cleanup phase of a replacement walks the resources the deployment displaced, so the rule is
/// gone once that walk has reached it: what is waited for is the CONDITION, looked at again until
/// it holds.
async fn rule_gone(case: &str, router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let answered = describe_rule(router, name).await;
        if answered.0 != 200 {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EventBridge still held the rule {name:?}, so nothing deleted the rule \
             the replacement displaced: {:?}",
            answered.1
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// Poll `DescribeStacks` the way a client's waiter does and answer the `StackStatus` the stack
/// SETTLED on — the first status that is not an operation in flight.
async fn settled_status(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let (code, body) =
            cloudformation(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with(IN_FLIGHT_SUFFIX) {
            return reported;
        }
        if seen.last().map(String::as_str) != Some(reported.as_str()) {
            seen.push(reported);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack} to settle, saw {seen:?}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// The `PhysicalResourceId` the stack records for the rule right now.
async fn recorded_physical_id(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = cloudformation(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", LOGICAL_ID),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the rule's record must be readable, got {code} {body}"
    );
    opt_element(&body, "PhysicalResourceId").unwrap_or_default()
}

/// One stack event, reduced to the members this suite reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    logical_id: String,
    physical_id: String,
    status: String,
    reason: String,
    token: String,
}

/// Every event the stack has recorded for `LOGICAL_ID` under the `ClientRequestToken` `token`,
/// OLDEST FIRST, read across EVERY page — the events of exactly one operation, which is what that
/// member is for: "all events triggered by a given stack operation are assigned the same client
/// request token, which you can use to track operations".
///
/// `DescribeStackEvents` answers "events … with the most recently added events first" and is
/// `@paginated`, so the pages are followed through their `NextToken` and the whole stream is
/// reversed — exactly what a client's paginator hands its caller.
async fn operation_events(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
    token: &str,
) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut page: Option<String> = None;
    loop {
        let mut request = vec![member("StackName", stack)];
        if let Some(page) = &page {
            request.push(member("NextToken", page));
        }
        let (code, body) = cloudformation(router, "DescribeStackEvents", &request).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
        );
        events.extend(
            members_of(&body)
                .into_iter()
                .map(|event| Event {
                    logical_id: opt_element(event, "LogicalResourceId").unwrap_or_default(),
                    physical_id: opt_element(event, "PhysicalResourceId").unwrap_or_default(),
                    status: opt_element(event, "ResourceStatus").unwrap_or_default(),
                    reason: opt_element(event, "ResourceStatusReason").unwrap_or_default(),
                    token: opt_element(event, "ClientRequestToken").unwrap_or_default(),
                })
                .filter(|event| event.logical_id == LOGICAL_ID && event.token == token),
        );
        page = opt_element(&body, "NextToken").filter(|page| !page.is_empty());
        if page.is_none() {
            break;
        }
    }
    events.reverse();
    events
}

/// The template one revision deploys: the rule named by the parameter, carrying `description` as
/// the one property an in-place revision changes and `policy` as its `UpdateReplacePolicy` when
/// the row declares one.
///
/// `Name` is create-only — EventBridge identifies a rule by its name on its bus and publishes no
/// call that renames one — so a revision asking for another name asks for a resource the rule that
/// exists cannot become. `Description`, `State` and `EventPattern` are what `PutRule` itself
/// takes, so a revision restating one of them is applied to the rule that exists.
fn template(policy: Option<&str>, description: &str) -> String {
    let mut declaration = json!({
        "Type": "AWS::Events::Rule",
        "Properties": {
            "Name": {"Ref": PARAMETER},
            "Description": description,
            "State": "ENABLED",
            "EventPattern": {"source": ["app.orders"]},
        },
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {PARAMETER: {"Type": "String"}},
        "Resources": {LOGICAL_ID: declaration},
    })
    .to_string()
}

/// The description the create states, and the one an in-place revision restates.
const FIRST_DESCRIPTION: &str = "the orders rule";
const REVISED_DESCRIPTION: &str = "the orders rule, revised in place";

/// One row: the declaration's `UpdateReplacePolicy`, whether an in-place update of the same rule
/// runs before the replacing one, and whether the replaced rule must survive.
struct Row {
    case: &'static str,
    /// The segment this row's stack and rule names are built from, so no two rows collide.
    slug: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    /// Whether the row first updates the rule IN PLACE — restating only what `PutRule` takes — so
    /// the replacement is decided against a record an update already rewrote.
    in_place_first: bool,
    /// Whether the OLD rule must outlive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes, and `Retain` reached both straight from the
/// create and through an in-place update of the same rule.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a rule replaced under UpdateReplacePolicy Retain",
            slug: "retain",
            policy: Some(RETAIN),
            in_place_first: false,
            retains_the_old: true,
        },
        Row {
            case: "a rule replaced under UpdateReplacePolicy Retain after an in-place update of \
                   the same rule",
            slug: "retain-after-in-place",
            policy: Some(RETAIN),
            in_place_first: true,
            retains_the_old: true,
        },
        Row {
            case: "a rule replaced under UpdateReplacePolicy Delete",
            slug: "delete",
            policy: Some(DELETE),
            in_place_first: false,
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for the
            // resource before deleting it" — EventBridge takes no snapshot of a rule, so there is
            // none to take and the old rule is deleted.
            case: "a rule replaced under UpdateReplacePolicy Snapshot, a type its service takes \
                   no snapshot of",
            slug: "snapshot",
            policy: Some(SNAPSHOT),
            in_place_first: false,
            retains_the_old: false,
        },
        Row {
            case: "a rule replaced with no UpdateReplacePolicy declared",
            slug: "default",
            policy: None,
            in_place_first: false,
            retains_the_old: false,
        },
    ]
}

/// RULE: see the module header — a replacement is reported as the UPDATE's own, announced with
/// CloudFormation's replacement sentence, and the old physical resource's fate is its own
/// `UpdateReplacePolicy`.
#[tokio::test]
async fn a_replaced_events_rule_is_reported_as_an_update_and_retained_when_asked() {
    for row in rows() {
        let Row {
            case,
            slug,
            policy,
            in_place_first,
            retains_the_old,
        } = row;
        let router = emulator();
        let stack = format!("events-rule-replacement-{slug}");
        let first = format!("events-rule-replacement-{slug}-first");
        let second = format!("events-rule-replacement-{slug}-second");
        let created_token = format!("{slug}-create");
        let in_place_token = format!("{slug}-in-place");
        let replacing_token = format!("{slug}-replace");
        let deleting_token = format!("{slug}-delete");

        // The revision that CREATES the rule, under the first name.
        let mut members = vec![
            member("StackName", &stack),
            member("TemplateBody", &template(policy, FIRST_DESCRIPTION)),
            member("ClientRequestToken", &created_token),
        ];
        members.extend(parameter(&first));
        let (code, answer) = cloudformation(&router, "CreateStack", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {answer}"
        );
        let stack_id = opt_element(&answer, "StackId").unwrap_or_default();
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to report a StackId, got {answer}"
        );
        let created = settled_status(case, &router, &stack).await;
        assert_eq!(
            created, CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );
        assert_eq!(
            held_description(&router, &first).await.as_deref(),
            Some(FIRST_DESCRIPTION),
            "case {case:?}: expected EventBridge to hold {first:?} after the create"
        );

        // The IN-PLACE revision a row asks for first: it restates only what `PutRule` takes, so
        // the rule that exists is reconfigured — its physical id stands still, its events carry no
        // replacement sentence, and nothing is deleted.
        if in_place_first {
            let mut in_place = vec![
                member("StackName", &stack),
                member("TemplateBody", &template(policy, REVISED_DESCRIPTION)),
                member("ClientRequestToken", &in_place_token),
            ];
            in_place.extend(parameter(&first));
            let (code, answer) = cloudformation(&router, "UpdateStack", &in_place).await;
            assert_eq!(
                code, 200,
                "case {case:?}: the in-place update must be accepted, got {code} {answer}"
            );
            let updated = settled_status(case, &router, &stack).await;
            assert_eq!(
                updated, UPDATE_COMPLETE,
                "case {case:?}: expected the in-place update to complete, got {updated:?}"
            );
            let recorded = recorded_physical_id(case, &router, &stack).await;
            assert_eq!(
                recorded, first,
                "case {case:?}: expected the in-place update to keep {first:?} as the rule's \
                 physical id, got {recorded:?}"
            );
            let reported = operation_events(case, &router, &stack, &in_place_token).await;
            let announced: Vec<&Event> = reported
                .iter()
                .filter(|event| event.reason == REPLACEMENT_REASON)
                .collect();
            assert!(
                announced.is_empty(),
                "case {case:?}: expected the in-place update to announce no replacement, got \
                 {announced:?}"
            );
            assert_eq!(
                reported
                    .iter()
                    .map(|event| event.status.as_str())
                    .collect::<Vec<&str>>(),
                vec![UPDATE_IN_PROGRESS, UPDATE_COMPLETE],
                "case {case:?}: expected the in-place update to report the rule once in progress \
                 and once complete, got {reported:?}"
            );
            assert_eq!(
                held_description(&router, &first).await.as_deref(),
                Some(REVISED_DESCRIPTION),
                "case {case:?}: expected EventBridge to hold the revised configuration of \
                 {first:?}"
            );
        }
        let description_in_force = if in_place_first {
            REVISED_DESCRIPTION
        } else {
            FIRST_DESCRIPTION
        };

        // The REPLACING revision: another name, which is a value the rule that exists cannot take,
        // so CloudFormation creates a new rule for the same logical id and the old one's fate is
        // its own attribute.
        let mut replacing = vec![
            member("StackName", &stack),
            member("UsePreviousTemplate", "true"),
            member("ClientRequestToken", &replacing_token),
        ];
        replacing.extend(parameter(&second));
        let (code, answer) = cloudformation(&router, "UpdateStack", &replacing).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the replacement must be accepted, got {code} {answer}"
        );
        let updated = settled_status(case, &router, &stack).await;
        assert_eq!(
            updated, UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );

        // The stack publishes the rule that replaced the old one, and EventBridge holds it with
        // the configuration in force.
        let recorded = recorded_physical_id(case, &router, &stack).await;
        assert_eq!(
            recorded, second,
            "case {case:?}: expected the stack to record the replacement {second:?}, got \
             {recorded:?}"
        );
        assert_eq!(
            held_description(&router, &second).await.as_deref(),
            Some(description_in_force),
            "case {case:?}: expected EventBridge to hold the replacement {second:?} with the \
             configuration in force"
        );

        // The replacement is reported as the UPDATE's own: announced with the replacement
        // sentence, concluded `UPDATE_COMPLETE` under the NEW physical id, and nothing about this
        // logical id is reported as a CREATE.
        let reported = operation_events(case, &router, &stack, &replacing_token).await;
        let created_family: Vec<&Event> = reported
            .iter()
            .filter(|event| event.status.starts_with(CREATE_FAMILY))
            .collect();
        assert!(
            created_family.is_empty(),
            "case {case:?}: expected no CREATE_* event for a resource the update replaced, got \
             {created_family:?}"
        );
        let announced: Vec<(&str, &str, &str)> = vec![
            (UPDATE_IN_PROGRESS, REPLACEMENT_REASON, ""),
            (UPDATE_IN_PROGRESS, CREATION_INITIATED, second.as_str()),
            (UPDATE_COMPLETE, "", second.as_str()),
        ];
        assert_eq!(
            reported
                .iter()
                .filter(|event| event.status.starts_with(UPDATE_FAMILY))
                .map(|event| (
                    event.status.as_str(),
                    event.reason.as_str(),
                    event.physical_id.as_str()
                ))
                .collect::<Vec<(&str, &str, &str)>>(),
            announced,
            "case {case:?}: expected the replacement to be announced, initiated and completed as \
             {announced:?}, got {reported:?}"
        );

        // What the cleanup phase did with the OLD physical resource, as the event stream reports
        // it: the statuses the policy owes against the old name, in order, and nothing else.
        let about_the_old: Vec<&Event> = reported
            .iter()
            .filter(|event| event.physical_id == first)
            .collect();
        let owed: Vec<&str> = if retains_the_old {
            vec![DELETE_SKIPPED]
        } else {
            vec![DELETE_IN_PROGRESS, DELETE_COMPLETE]
        };
        assert_eq!(
            about_the_old
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            owed,
            "case {case:?}: expected the cleanup of {first:?} to report {owed:?} and nothing else, \
             got {reported:?}"
        );
        let concluded_cleanup = about_the_old
            .last()
            .expect("the cleanup reports a conclusion");
        assert_eq!(
            concluded_cleanup.reason, "",
            "case {case:?}: expected {} on {first:?} to carry no reason, got \
             {concluded_cleanup:?}",
            concluded_cleanup.status
        );
        let failures: Vec<&Event> = reported
            .iter()
            .filter(|event| event.status == DELETE_FAILED)
            .collect();
        assert!(
            failures.is_empty(),
            "case {case:?}: expected no failed deletion in the replacing update, got {failures:?}"
        );

        // ...and as EventBridge itself answers: the rule the update replaced is exactly where its
        // attribute leaves it.
        if retains_the_old {
            assert_eq!(
                held_description(&router, &first).await.as_deref(),
                Some(description_in_force),
                "case {case:?}: expected EventBridge to still hold the retained rule {first:?} as \
                 the update left it"
            );
        } else {
            let (status, gone) = rule_gone(case, &router, &first).await;
            assert_eq!(
                (status, error_code(&gone).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case:?}: expected DescribeRule on the replaced rule {first:?} to answer \
                 400 ResourceNotFoundException, got {status} with body {gone}"
            );
        }

        // A retained resource outlives the STACK as well: the stack released it, so its own
        // deletion owes no call about it, while the replacement it still manages is deleted.
        let (code, answer) = cloudformation(
            &router,
            "DeleteStack",
            &[
                member("StackName", &stack),
                member("ClientRequestToken", &deleting_token),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the deletion must be accepted, got {code} {answer}"
        );
        let deleted = settled_status(case, &router, &stack_id).await;
        assert_eq!(
            deleted, DELETE_COMPLETE,
            "case {case:?}: expected the stack's deletion to complete, got {deleted:?}"
        );
        let (status, gone) = rule_gone(case, &router, &second).await;
        assert_eq!(
            (status, error_code(&gone).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: expected the stack's own deletion to delete {second:?}, got {status} \
             with body {gone}"
        );
        assert_eq!(
            held_description(&router, &first).await.is_some(),
            retains_the_old,
            "case {case:?}: expected the replaced rule {first:?} to {} the stack's deletion",
            if retains_the_old {
                "outlive"
            } else {
                "have been gone before"
            }
        );

        // The bus the rules live on is the account's default one, which is what the declaration
        // names by stating no `EventBusName`: a rule read above by its name alone is a rule on
        // that bus.
        if retains_the_old {
            let (status, described) = describe_rule(&router, &first).await;
            assert_eq!(
                (
                    status,
                    described.get("EventBusName").and_then(Value::as_str)
                ),
                (200, Some(DEFAULT_BUS)),
                "case {case:?}: expected the retained rule on the default bus, got {status} with \
                 body {described}"
            );
        }
    }
}
