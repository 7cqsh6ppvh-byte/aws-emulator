// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SESSION POLICIES a temporary credential was minted with, which
//! cap what a call to this service signed with it may do.
//!
//! RULE: a request signed with a temporary credential is decided against the INTERSECTION of
//! the identity's own policies and the session policies the mint of that credential passed —
//! "the resulting session's permissions are the intersection of the role's identity-based
//! policy and the session policies" (`AssumeRoleRequest$Policy`) — so a session policy takes
//! permissions away and grants none of its own: an action the scope does not allow is refused
//! even where the identity's documents allow it, an action only the scope allows is refused as
//! if the scope had allowed nothing, and an explicit `Deny` in the scope refuses whatever any
//! grant says. The refusal is the authorization layer's `AccessDeniedException` naming the
//! principal, the action `logs:<OperationName>`, the resource the request addresses and the
//! document that withheld the grant; the handler is never reached, so a refused write stores
//! nothing. A credential NO mint scoped is capped by nothing.
//!
//! The rows span what the rule generalises over: the FORM of the scope (an `Allow` over the
//! verb an action name begins with, as a credential vended with read-only permissions carries;
//! an `Allow` of one action on one resource ARN; an `Allow` plus an explicit `Deny`; a scope
//! wider than the role's own policies; no scope at all), WHICH operation is called (reads,
//! writes, a listing that names no resource and a tagging call addressed by this service's own
//! ARN), and WHICH resource the call addresses (the log group the scope names and another
//! one).
//!
//! The principals are made with IAM's and STS's OWN operations over the same engine, so the
//! documents and the scope this service reads are the ones those services wrote, and every
//! case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>`.

use serde_json::{json, Value};

use crate::delivery_identity_authorization::{
    assumed_role, assumed_role_scoped, statement, Emulator, Principal, ACCOUNT_KEY,
};
use crate::harness::{now_ms, REGION};

/// The wire error code of an authorization refusal, as the AWS "Common Errors" table names
/// it. Stated here rather than read off the crate under test.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The log group the rows below address, and a second one the scope of one row does not name.
const GROUP: &str = "/session/scoped";
const OTHER_GROUP: &str = "/session/elsewhere";

/// The log stream every event here is written to.
const STREAM: &str = "stream-1";

/// The timestamp of the one event the fixture stores, so a refused write is visible as the
/// stream holding only it afterwards: wall-clock milliseconds, which is the ingestion window
/// this service accepts an event within.
fn seeded_at() -> i64 {
    now_ms()
}

/// A document allowing every action of this service on every resource — the role's own
/// policies in most rows, so what withholds a call is the scope and nothing else.
fn allow_everything() -> String {
    statement("Allow", "logs:*", "*")
}

/// The scope a credential vended with READ-ONLY permissions carries: an `Allow` of the verbs
/// an AWS action name begins with when it only reads, on every resource.
///
/// IAM publishes no cross-service read-only wildcard, so such a cap is written over the action
/// NAME — which is what makes `logs:GetLogEvents` admitted and `logs:PutLogEvents` not.
fn read_only_scope() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["*:Get*", "*:List*", "*:Describe*", "*:Filter*"],
            "Resource": "*",
        }],
    })
    .to_string()
}

/// One document carrying several statements, in the order given.
fn document(statements: Vec<Value>) -> String {
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// One statement, as a value a multi-statement document is built from.
fn clause(effect: &str, action: &str, resource: &str) -> Value {
    json!({"Effect": effect, "Action": action, "Resource": resource})
}

/// The ARN CloudWatch Logs names a call on the log STREAM `stream` of the log group `name` by
/// — and, with both segments empty, a call that addresses no single resource of this service.
/// Spelled here independently of the crate under test.
fn stream_resource(name: &str, stream: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{name}:log-stream:{stream}",
        engine::emulator_account_id()
    )
}

/// The ARN CloudWatch Logs names a call on the log GROUP `name` by: the group's own ARN,
/// carrying no `log-stream:` segment at all.
fn group_resource(name: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{name}",
        engine::emulator_account_id()
    )
}

/// The ARN a policy statement names the STREAMS UNDER the log group `name` of this account by:
/// CloudWatch Logs' log-group ARN with the trailing `:*`.
fn group_arn(name: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{name}:*",
        engine::emulator_account_id()
    )
}

/// The IAM action one operation of this service is performed under.
fn action_of(operation: &str) -> String {
    format!("logs:{operation}")
}

/// The whole sentence an authorization refusal carries, stated here independently of the crate
/// under test: who was refused, which action, on which resource, and which document withheld
/// the grant.
fn not_authorized(principal: &str, action: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {reason}"
    )
}

/// The reason clause of a call the SESSION POLICIES do not allow.
fn no_scope_allows(action: &str) -> String {
    format!("because no session policy allows the {action} action")
}

/// The reason clause of a call no readable identity-based document allows.
fn no_grant_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// The reason clause of a call an explicit `Deny` in a session policy refuses.
const SCOPE_EXPLICIT_DENY: &str = "with an explicit deny in a session policy";

/// The wire error code an answer reports, or `None` for an answer that is no error body.
fn reported_code(body: &Value) -> Option<String> {
    let raw = body.get("__type").and_then(Value::as_str)?;
    Some(raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string())
}

/// One call under test: the operation, the body a client calls it with, and the resource the
/// request addresses.
struct Called {
    operation: &'static str,
    body: Value,
    resource: String,
}

/// A call on the log group `group` and the log stream `STREAM` of it.
fn put_events(group: &str) -> Called {
    Called {
        operation: "PutLogEvents",
        body: json!({
            "logGroupName": group,
            "logStreamName": STREAM,
            "logEvents": [{"timestamp": now_ms() + 1, "message": "forged"}],
        }),
        resource: stream_resource(group, STREAM),
    }
}

/// A read of the events of the log group `group`'s stream.
fn get_events(group: &str) -> Called {
    Called {
        operation: "GetLogEvents",
        body: json!({"logGroupName": group, "logStreamName": STREAM}),
        resource: stream_resource(group, STREAM),
    }
}

/// Assert `call` made as `principal` was refused as unauthorized, with the whole sentence the
/// authorization layer states for `reason`.
async fn refused(aws: &Emulator, principal: &Principal, call: &Called, case: &str, reason: &str) {
    let (status, parsed) = aws
        .call_as(&principal.access_key_id, call.operation, &call.body)
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {} to be refused with HTTP 400, got {status} {parsed}",
        call.operation
    );
    assert_eq!(
        reported_code(&parsed).as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected the error code {ACCESS_DENIED}, got {parsed}"
    );
    let expected = not_authorized(
        &principal.arn,
        &action_of(call.operation),
        &call.resource,
        reason,
    );
    let stated = parsed
        .get("message")
        .or_else(|| parsed.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message, got {parsed}"));
    assert_eq!(
        stated, expected,
        "case {case:?}: expected the refusal {expected:?}, got {stated:?}"
    );
}

/// Assert `call` made as `principal` was NOT refused as unauthorized: a call the documents in
/// force admit reaches the handler, and whatever the handler then answers is not this rule's
/// business.
async fn served(aws: &Emulator, principal: &Principal, call: &Called, case: &str) {
    let (status, parsed) = aws
        .call_as(&principal.access_key_id, call.operation, &call.body)
        .await;
    assert_ne!(
        reported_code(&parsed).as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected {} to reach its handler, got {status} {parsed}",
        call.operation
    );
}

/// The messages the log group `group`'s stream holds, read with the account's own credential —
/// which holds no IAM policies and is scoped by nothing, so it reports what the store really
/// holds.
async fn stored(aws: &Emulator, group: &str) -> Vec<String> {
    let page = aws
        .ok(
            "GetLogEvents",
            &json!({"logGroupName": group, "logStreamName": STREAM}),
        )
        .await;
    page["events"]
        .as_array()
        .unwrap_or_else(|| panic!("GetLogEvents reports an events list, got {page}"))
        .iter()
        .map(|event| {
            event["message"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries a message, got {event}"))
                .to_string()
        })
        .collect()
}

/// A log group holding one stream with one event, created with the account's own credential.
async fn seeded(aws: &Emulator, group: &str) {
    aws.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    aws.ok(
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": STREAM}),
    )
    .await;
    aws.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": STREAM,
            "logEvents": [{"timestamp": seeded_at(), "message": "seeded"}],
        }),
    )
    .await;
}

/// RULE: a scope written over the verb an action name begins with admits every call of this
/// service that READS and withholds every call that writes, whatever the role's own policies
/// allow — and a withheld write never reaches the handler, so the stream holds no event it
/// carried.
#[tokio::test]
async fn a_read_only_scope_admits_reads_and_withholds_writes() {
    let aws = Emulator::new();
    seeded(&aws, GROUP).await;
    let principal = assumed_role_scoped(
        &aws,
        "logs-read-only",
        &[allow_everything()],
        Some(&read_only_scope()),
    )
    .await;

    // The reads the scope admits: one addressed by group and stream, one addressed by the
    // group alone, one addressing no single resource at all, and a tagging call addressed by
    // this service's own resource ARN.
    let reads = vec![
        get_events(GROUP),
        Called {
            operation: "DescribeLogStreams",
            body: json!({"logGroupName": GROUP}),
            resource: group_resource(GROUP),
        },
        Called {
            operation: "DescribeLogGroups",
            body: json!({}),
            resource: stream_resource("", ""),
        },
        Called {
            operation: "FilterLogEvents",
            body: json!({"logGroupName": GROUP}),
            resource: group_resource(GROUP),
        },
        Called {
            operation: "ListTagsForResource",
            body: json!({"resourceArn": group_arn(GROUP)}),
            resource: group_arn(GROUP),
        },
    ];
    for call in &reads {
        let case = format!("a read the scope admits: {}", call.operation);
        served(&aws, &principal, call, &case).await;
    }

    // The writes the scope withholds: an ingest, a create of a stream and of a group, a
    // configuration write, a delete and a tagging write.
    let writes = vec![
        put_events(GROUP),
        Called {
            operation: "CreateLogStream",
            body: json!({"logGroupName": GROUP, "logStreamName": "stream-2"}),
            resource: stream_resource(GROUP, "stream-2"),
        },
        Called {
            operation: "CreateLogGroup",
            body: json!({"logGroupName": "/session/minted"}),
            resource: group_resource("/session/minted"),
        },
        Called {
            operation: "PutRetentionPolicy",
            body: json!({"logGroupName": GROUP, "retentionInDays": 7}),
            resource: group_resource(GROUP),
        },
        Called {
            operation: "DeleteLogStream",
            body: json!({"logGroupName": GROUP, "logStreamName": STREAM}),
            resource: stream_resource(GROUP, STREAM),
        },
        Called {
            operation: "TagResource",
            body: json!({"resourceArn": group_arn(GROUP), "tags": {"owner": "scope"}}),
            resource: group_arn(GROUP),
        },
    ];
    for call in &writes {
        let case = format!("a write the scope withholds: {}", call.operation);
        let reason = no_scope_allows(&action_of(call.operation));
        refused(&aws, &principal, call, &case, &reason).await;
    }

    // Each refused write reached no handler: the stream holds the one event the fixture
    // stored, and the group the refused create would have minted does not exist.
    let held = stored(&aws, GROUP).await;
    assert_eq!(
        held,
        vec!["seeded".to_string()],
        "case \"a withheld ingest\": expected the stream to hold only the seeded event, got \
         {held:?}"
    );
    let page = aws
        .ok(
            "DescribeLogGroups",
            &json!({"logGroupNamePrefix": "/session/minted"}),
        )
        .await;
    let minted = page["logGroups"]
        .as_array()
        .unwrap_or_else(|| panic!("DescribeLogGroups reports a logGroups list, got {page}"))
        .clone();
    assert!(
        minted.is_empty(),
        "case \"a withheld create\": expected the account to hold no such log group, got \
         {minted:?}"
    );
}

/// RULE: an explicit `Deny` in a session policy refuses the call whatever any grant says, and
/// the refusal names THAT document rather than the identity's own.
#[tokio::test]
async fn an_explicit_deny_in_the_scope_refuses_what_the_role_allows() {
    let aws = Emulator::new();
    seeded(&aws, GROUP).await;
    let scope = document(vec![
        clause("Allow", "logs:*", "*"),
        clause("Deny", "logs:PutLogEvents", "*"),
    ]);
    let principal =
        assumed_role_scoped(&aws, "logs-denied-write", &[allow_everything()], Some(&scope)).await;

    refused(
        &aws,
        &principal,
        &put_events(GROUP),
        "the action the scope denies",
        SCOPE_EXPLICIT_DENY,
    )
    .await;
    served(
        &aws,
        &principal,
        &get_events(GROUP),
        "an action the deny does not name",
    )
    .await;
    let held = stored(&aws, GROUP).await;
    assert_eq!(
        held,
        vec!["seeded".to_string()],
        "case \"a denied ingest\": expected the stream to hold only the seeded event, got {held:?}"
    );
}

/// RULE: a session policy grants nothing of its own, so a call only the scope allows is
/// refused exactly as if the scope had allowed nothing — and the refusal names the identity's
/// own documents, which are what is missing.
#[tokio::test]
async fn a_scope_cannot_grant_past_the_identitys_own_policies() {
    let aws = Emulator::new();
    seeded(&aws, GROUP).await;
    let principal = assumed_role_scoped(
        &aws,
        "logs-narrow-role",
        // The role itself may only READ this group's streams.
        &[statement("Allow", "logs:GetLogEvents", &group_arn(GROUP))],
        // The scope is wider than the role: it allows every action of this service.
        Some(&statement("Allow", "logs:*", "*")),
    )
    .await;

    let write = put_events(GROUP);
    let reason = no_grant_allows(&action_of(write.operation));
    refused(
        &aws,
        &principal,
        &write,
        "an action only the scope allows",
        &reason,
    )
    .await;
    served(
        &aws,
        &principal,
        &get_events(GROUP),
        "the action both the role and the scope allow",
    )
    .await;
}

/// RULE: the scope is read for the ACTION and the RESOURCE the request addresses, so a scope
/// naming one log group's streams withholds the same action on another group.
#[tokio::test]
async fn the_scope_decides_on_the_resource_the_call_addresses() {
    let aws = Emulator::new();
    seeded(&aws, GROUP).await;
    seeded(&aws, OTHER_GROUP).await;
    let principal = assumed_role_scoped(
        &aws,
        "logs-one-group",
        &[allow_everything()],
        Some(&statement("Allow", "logs:PutLogEvents", &group_arn(GROUP))),
    )
    .await;

    served(
        &aws,
        &principal,
        &put_events(GROUP),
        "the group the scope names",
    )
    .await;
    let write = put_events(OTHER_GROUP);
    let reason = no_scope_allows(&action_of(write.operation));
    refused(
        &aws,
        &principal,
        &write,
        "a group the scope does not name",
        &reason,
    )
    .await;

    let named = stored(&aws, GROUP).await;
    assert_eq!(
        named,
        vec!["seeded".to_string(), "forged".to_string()],
        "case \"the group the scope names\": expected the admitted write to be stored, got \
         {named:?}"
    );
    let other = stored(&aws, OTHER_GROUP).await;
    assert_eq!(
        other,
        vec!["seeded".to_string()],
        "case \"a group the scope does not name\": expected the withheld write to store \
         nothing, got {other:?}"
    );
}

/// RULE: a credential NO mint scoped is capped by nothing, so the role's own policies decide
/// the call alone — the control that tells a missing scope from a broken write path.
#[tokio::test]
async fn a_credential_no_mint_scoped_is_capped_by_nothing() {
    let aws = Emulator::new();
    seeded(&aws, GROUP).await;
    let principal = assumed_role(&aws, "logs-unscoped", &[allow_everything()]).await;

    served(
        &aws,
        &principal,
        &put_events(GROUP),
        "a write under an unscoped session",
    )
    .await;
    let held = stored(&aws, GROUP).await;
    assert_eq!(
        held,
        vec!["seeded".to_string(), "forged".to_string()],
        "case \"a write under an unscoped session\": expected the event to be stored, got \
         {held:?}"
    );
    // The account's own published credential is scoped by nothing either, which is what keeps
    // an emulated service's in-process call to this one from being capped.
    let (status, parsed) = aws
        .call_as(ACCOUNT_KEY, "PutLogEvents", &put_events(GROUP).body)
        .await;
    assert_ne!(
        reported_code(&parsed).as_deref(),
        Some(ACCESS_DENIED),
        "case \"the account's own credential\": expected it to be served, got {status} {parsed}"
    );
}
