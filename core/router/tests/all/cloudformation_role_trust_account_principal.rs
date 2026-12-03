// SPDX-License-Identifier: CC0-1.0

//! The ONE spelling a role's trust policy names an AWS ACCOUNT principal in, over the path a
//! deployment takes: CloudFormation provisions the `AWS::IAM::Role` a template declares, IAM
//! saves the trust document, and every read of the role reports what IAM saved.
//!
//! RULE: when IAM saves a policy document that names an AWS account as a principal by the
//! account's twelve-digit id alone, that principal is stored and reported as the account's
//! root-user ARN — "the ARN for an account uses the following syntax:
//! `arn:aws:iam::AWS-account-ID:root`" — on EVERY statement of the document and whichever
//! writer saved it: IAM's own `CreateRole`/`UpdateAssumeRolePolicy`, or a CloudFormation
//! deployment that creates the role or re-declares it with a changed trust document. Every
//! other principal value — an account's root ARN, a user or role ARN of another account, the
//! `*` wildcard, a service or federated principal — is stored as it was written, and a client
//! that puts back the document it read stores the same text again.
//!
//! Two crates have to agree for that to hold — CloudFormation evaluates the template and makes
//! the IAM calls, IAM renders and stores the document — so the suite lives here: a crate-local
//! test can only ever see one side of it. The rule itself, over IAM's own writers, is asserted
//! in `services/service-com-amazonaws-iam-awsidentitymanagementv20100508/tests/all/
//! role_trust_policy_account_principals.rs`.
//!
//! No single deployment is the specification, so the suite is a TABLE whose rows differ along
//! what the rule generalises over: HOW the template writes the account (the account pseudo
//! parameter through `Ref`, a literal id, an `Fn::Sub` inside a list), WHICH account is named
//! (this emulator's own and another), where the principal sits (alone, in a one-element list,
//! in a list beside a root ARN, a cross-account role ARN and the wildcard, beside principals of
//! other types, under the complement `NotPrincipal`), and the values the rule does not touch (a
//! condition value that is a figure, a service and a federated principal). Every row's document
//! carries TWO statements, so the rewrite is asserted to reach each of them rather than only the
//! first.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The region every request here is signed for. IAM is global; the Region only routes.
const REGION: &str = "us-east-1";

/// An account other than this emulator's own, so a cross-account trust is one of the rows.
const OTHER_ACCOUNT: &str = "210987654321";

/// How long a settled stack is waited for: a generous deadline the poll below gives up at, not
/// a sleep. What a case waits for is the CONDITION — a stack status that is no longer in
/// progress — so a loaded host only makes the wait longer and never changes the answer.
const SETTLED_DEADLINE: Duration = Duration::from_secs(60);

/// How often that poll looks again.
const SETTLED_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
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
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One awsQuery call against the service `signing_name` routes to.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    query(
        router,
        "cloudformation",
        &format!("cloudformation.{REGION}.amazonaws.com"),
        "2010-05-15",
        action,
        members,
    )
    .await
}

/// One IAM operation over its awsQuery wire.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    query(
        router,
        "iam",
        "iam.amazonaws.com",
        "2010-05-08",
        action,
        members,
    )
    .await
}

/// The root-user ARN of the account `id`.
///
/// Source: the `Principal` element's own syntax for an account — "the ARN for an account uses
/// the following syntax: `arn:aws:iam::AWS-account-ID:root`" — in the partition every ARN this
/// emulator mints carries, read off the ARN the tree's own builder produces rather than written
/// here.
fn root_arn(id: &str) -> String {
    let minted = ::engine::emulator_arn("iam", "", "root");
    let partition = minted
        .split(':')
        .nth(1)
        .unwrap_or_else(|| panic!("the minted ARN {minted:?} carries a partition"));
    format!("arn:{partition}:iam::{id}:root")
}

/// One row: the `Principal`/`NotPrincipal` element a template declares and the one IAM must
/// report for it.
struct Row {
    /// What a failing assertion calls this row.
    case: &'static str,
    /// The element the statements name their party under, in either spelling the policy
    /// language admits.
    element: &'static str,
    /// The `Effect` the statements carry.
    effect: &'static str,
    /// The element's value as the TEMPLATE declares it — intrinsics and all.
    declared: Value,
    /// The element's value as IAM must report it once the document is stored.
    reported: Value,
}

/// The rows the rule is asserted over.
fn rows() -> Vec<Row> {
    let own = ::engine::emulator_account_id();
    let own_root = root_arn(own);
    let other_root = root_arn(OTHER_ACCOUNT);
    vec![
        Row {
            case: "the account named by the account pseudo parameter",
            element: "Principal",
            effect: "Allow",
            declared: json!({ "AWS": { "Ref": "AWS::AccountId" } }),
            reported: json!({ "AWS": own_root }),
        },
        Row {
            case: "the account named by its literal id",
            element: "Principal",
            effect: "Allow",
            declared: json!({ "AWS": own }),
            reported: json!({ "AWS": own_root }),
        },
        Row {
            case: "a one-element list of the account id is written as that string",
            element: "Principal",
            effect: "Allow",
            declared: json!({ "AWS": [{ "Fn::Sub": "${AWS::AccountId}" }] }),
            reported: json!({ "AWS": own_root }),
        },
        Row {
            case: "a list mixing another account's id, a root ARN, a role ARN and the wildcard",
            element: "Principal",
            effect: "Allow",
            declared: json!({
                "AWS": [
                    OTHER_ACCOUNT,
                    own_root.clone(),
                    format!("arn:aws:iam::{OTHER_ACCOUNT}:role/deploy"),
                    "*",
                ],
            }),
            reported: json!({
                "AWS": [
                    other_root.clone(),
                    own_root.clone(),
                    format!("arn:aws:iam::{OTHER_ACCOUNT}:role/deploy"),
                    "*",
                ],
            }),
        },
        Row {
            case: "an account id beside a service and a federated principal",
            element: "Principal",
            effect: "Allow",
            declared: json!({
                "AWS": { "Ref": "AWS::AccountId" },
                "Service": "lambda.amazonaws.com",
                "Federated": "accounts.google.com",
            }),
            reported: json!({
                "AWS": own_root,
                "Service": "lambda.amazonaws.com",
                "Federated": "accounts.google.com",
            }),
        },
        Row {
            case: "the complement element names another account's id too",
            element: "NotPrincipal",
            effect: "Deny",
            declared: json!({ "AWS": OTHER_ACCOUNT }),
            reported: json!({ "AWS": other_root }),
        },
        Row {
            case: "a service principal alone is stored as written",
            element: "Principal",
            effect: "Allow",
            declared: json!({ "Service": "ec2.amazonaws.com" }),
            reported: json!({ "Service": "ec2.amazonaws.com" }),
        },
    ]
}

/// One statement of a row's trust document: the row's party element, the `Action` it is about
/// and — for the first statement — a `Condition` whose value is a figure the rule does not
/// touch, so what survives the rendering is asserted beside what it rewrites.
fn statement(row: &Row, principal: &Value, actions: Value, condition: bool) -> Value {
    let mut elements = Map::new();
    elements.insert("Effect".to_string(), json!(row.effect));
    elements.insert("Action".to_string(), actions);
    elements.insert(row.element.to_string(), principal.clone());
    if condition {
        elements.insert(
            "Condition".to_string(),
            json!({ "Null": { "sts:ExternalId": "true" } }),
        );
    }
    Value::Object(elements)
}

/// The two-statement trust document a row declares (`principal` as the template writes it) or
/// the one IAM must report for it (`principal` as IAM stores it).
///
/// The second statement's `Action` is a list of TWO, so the rendering that writes a
/// one-element string-or-array element as its string leaves it a list: the comparison is about
/// the principal rewrite, and what the rule does not touch is carried through unchanged.
fn trust_document(row: &Row, principal: &Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            statement(row, principal, json!("sts:AssumeRole"), true),
            statement(
                row,
                principal,
                json!(["sts:TagSession", "sts:SetSourceIdentity"]),
                false,
            ),
        ],
    })
}

/// The role one row's resource is named by.
fn role_name(index: usize) -> String {
    format!("TrustRow{index}")
}

/// The logical id one row's resource is declared under.
fn logical_id(index: usize) -> String {
    format!("Role{index}")
}

/// A template declaring one named `AWS::IAM::Role` per row, each carrying the trust document
/// `document_of` answers for its row.
fn template(rows: &[Row], document_of: impl Fn(usize, &Row) -> Value) -> String {
    let mut resources = Map::new();
    for (index, row) in rows.iter().enumerate() {
        resources.insert(
            logical_id(index),
            json!({
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": role_name(index),
                    "AssumeRolePolicyDocument": document_of(index, row),
                },
            }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "The roles whose trust documents name an account principal",
        "Resources": Value::Object(resources),
    })
    .to_string()
}

/// One stack operation, waited past the stack's clock-owed transition and asserted to have
/// reached the terminal status `expected`.
async fn deploy_and_settle(
    router: &MultiServiceRouter,
    action: &str,
    stack_name: &str,
    template: &str,
    expected: &str,
) {
    let members = [
        ("StackName", stack_name.to_string()),
        ("TemplateBody", template.to_string()),
        // The template declares an IAM resource it NAMES, which is what this capability
        // acknowledges.
        ("Capabilities.member.1", "CAPABILITY_NAMED_IAM".to_string()),
    ];
    let (status, body) = cloudformation(router, action, &members).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from {action} on {stack_name:?}, got {status} with body {body}"
    );

    // Look again until the stack is no longer in progress, bounded by a generous deadline:
    // the wait is for the condition, never for a span.
    let deadline = ::std::time::Instant::now() + SETTLED_DEADLINE;
    let reported = loop {
        let described = describe(router, stack_name).await;
        let reported = element(&described, "StackStatus");
        if !reported.ends_with("_IN_PROGRESS") {
            break reported;
        }
        assert!(
            ::std::time::Instant::now() < deadline,
            "the stack {stack_name:?} never settled, last status {reported:?}"
        );
        tokio::time::sleep(SETTLED_POLL_INTERVAL).await;
    };
    assert_eq!(
        reported, expected,
        "expected {stack_name:?} to reach {expected}, got {reported}; its events are {}",
        stack_events(router, stack_name).await
    );
}

/// The `DescribeStacks` body for one stack.
async fn describe(router: &MultiServiceRouter, stack_name: &str) -> String {
    let (status, body) = cloudformation(
        router,
        "DescribeStacks",
        &[("StackName", stack_name.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DescribeStacks on {stack_name:?}, got {status} with body {body}"
    );
    body
}

/// The stack's events, quoted by a failing assertion so the reason a resource was refused is
/// in the failure rather than in another run.
async fn stack_events(router: &MultiServiceRouter, stack_name: &str) -> String {
    let (_, body) = cloudformation(
        router,
        "DescribeStackEvents",
        &[("StackName", stack_name.to_string())],
    )
    .await;
    body
}

/// The trust document `GetRole` reports for one role, percent-decoded back to plain JSON text
/// as IAM's contract tells a caller to read a policy document.
async fn reported_trust_policy(router: &MultiServiceRouter, case: &str, role: &str) -> String {
    let (status, body) = iam(router, "GetRole", &[("RoleName", role.to_string())]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetRole on {role:?}, got {status} with body {body}"
    );
    ::smithy_server_runtime::percent_decode(&element(&body, "AssumeRolePolicyDocument"))
}

/// That reported document, parsed.
async fn reported_trust_value(router: &MultiServiceRouter, case: &str, role: &str) -> Value {
    let text = reported_trust_policy(router, case, role).await;
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: the reported trust policy must be JSON ({error}): {text:?}")
    })
}

/// RULE: a role CloudFormation creates from a template that names an account as a trust
/// principal by the account's id alone is a role IAM reports that principal on as the
/// account's root-user ARN, on every statement of the document.
#[tokio::test]
async fn a_deployed_role_trusts_the_account_by_its_root_arn() {
    let router = build_router();
    let rows = rows();
    let created = template(&rows, |_, row| trust_document(row, &row.declared));
    deploy_and_settle(
        &router,
        "CreateStack",
        "role-trust-create",
        &created,
        "CREATE_COMPLETE",
    )
    .await;

    for (index, row) in rows.iter().enumerate() {
        let role = role_name(index);
        let reported = reported_trust_value(&router, row.case, &role).await;
        let expected = trust_document(row, &row.reported);
        assert_eq!(
            reported, expected,
            "case {:?}: expected IAM to report {expected} for {role:?}, got {reported}",
            row.case
        );
    }
}

/// RULE: the same spelling is what a CloudFormation UPDATE stores — the stack re-declares the
/// role's trust document and IAM saves it the one way it saves a trust document — and the
/// stored text is a fixed point, so a deployment that puts back the document IAM reported
/// stores the same text again.
#[tokio::test]
async fn an_updated_role_trust_keeps_the_root_arn_spelling() {
    let router = build_router();
    let rows = rows();
    let stack = "role-trust-update";

    // Every role starts out trusting a service, so the trust document each row installs is a
    // CHANGED declaration rather than the one the create already made.
    let service_trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "sts:AssumeRole",
            "Principal": { "Service": "dlm.amazonaws.com" },
        }],
    });
    let created = template(&rows, |_, _| service_trust.clone());
    deploy_and_settle(&router, "CreateStack", stack, &created, "CREATE_COMPLETE").await;

    let updated = template(&rows, |_, row| trust_document(row, &row.declared));
    deploy_and_settle(&router, "UpdateStack", stack, &updated, "UPDATE_COMPLETE").await;

    let mut stored: Vec<String> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let role = role_name(index);
        let reported = reported_trust_value(&router, row.case, &role).await;
        let expected = trust_document(row, &row.reported);
        assert_eq!(
            reported, expected,
            "case {:?}: expected the update to store {expected} for {role:?}, got {reported}",
            row.case
        );
        stored.push(reported_trust_policy(&router, row.case, &role).await);
    }

    // Putting back the TEXT IAM reported — a string-valued property, the other form the
    // resource type takes the document in — stores the same text again.
    let put_back = template(&rows, |index, _| Value::String(stored[index].clone()));
    deploy_and_settle(&router, "UpdateStack", stack, &put_back, "UPDATE_COMPLETE").await;

    for (index, row) in rows.iter().enumerate() {
        let role = role_name(index);
        let again = reported_trust_policy(&router, row.case, &role).await;
        assert_eq!(
            again, stored[index],
            "case {:?}: expected the stored document of {role:?} to be a fixed point, got \
             {again:?}",
            row.case
        );
    }
}
