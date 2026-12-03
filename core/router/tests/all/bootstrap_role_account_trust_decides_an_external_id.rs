// SPDX-License-Identifier: CC0-1.0

//! The trust document IAM SAVES for a role is the one STS decides every assume by — so the
//! spelling IAM saves an account principal in does not change which requests the role admits.
//!
//! RULE: when IAM saves a role's trust policy, an AWS account principal named by the account's
//! twelve-digit id alone is stored and reported as that account's root-user ARN ("the ARN for an
//! account uses the following syntax: `arn:aws:iam::AWS-account-ID:root`"), and that STORED
//! document is what decides an `sts:AssumeRole` request: a principal of the named account is
//! admitted whichever of the two equivalent spellings the document was written in, and a
//! statement's `Condition` decides the request exactly as written — a `Null` clause over
//! `sts:ExternalId` asserting the key is absent admits an assume that supplies no `ExternalId`
//! and refuses one that supplies any, while a `StringEquals` clause over the same key admits
//! only the value it names.
//!
//! THREE crates have to agree for that to hold — CloudFormation evaluates the template and
//! calls IAM, IAM renders and stores the document, STS reads that stored document and decides
//! the request — so the suite lives here: a crate-local suite sees the write or the decision,
//! never that the rewrite leaves the decision alone. The storage rule over IAM's own writers is
//! asserted in the IAM crate's `tests/all/role_trust_policy_account_principals.rs`, and over a
//! deployment in `cloudformation_role_trust_account_principal.rs`; neither reaches the decision
//! the stored document drives, which is what this suite adds.
//!
//! No single deployment is the specification, so each test is a TABLE whose rows differ along
//! what the rule generalises over: HOW the account is named (the bare id, the root ARN, a
//! one-element list of the id, and — through a template — the account pseudo parameter via `Ref`
//! and an `Fn::Sub` root ARN), WHICH guard the statement carries (none, the `Null` clause that
//! requires the key to be absent, the `StringEquals` clause that requires one value), and what
//! the request supplies for it (nothing, the value the clause names, another value).

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::iam_role_id_agrees_with_sts::{iam, member, sts, LONG_TERM_KEY};
use crate::query_wire::{element, form_encode, opt_element};

/// The region every request here is signed for. IAM and STS are global; the Region routes.
const REGION: &str = "us-east-1";

/// The external id a `StringEquals` row agrees on, inside `externalIdType`'s length 2..1224 and
/// its pattern `^[\w+=,.@:\/-]*$`
/// (`smithy_query(query="shape",shape="externalIdType")` on the STS model).
const AGREED_EXTERNAL_ID: &str = "bootstrap-external-id";

/// Another value of the same member, so "the value the clause names" is told apart from "any
/// value at all".
const OTHER_EXTERNAL_ID: &str = "another-external-id";

/// The session name every assume here takes.
const SESSION_NAME: &str = "deploy";

/// How long a settled stack is waited for: a generous deadline the poll below gives up at, not a
/// sleep. What a case waits for is the CONDITION — a stack status that is no longer in progress
/// — so a loaded host only makes the wait longer and never changes the answer.
const SETTLED_DEADLINE: Duration = Duration::from_secs(60);

/// How often that poll looks again.
const SETTLED_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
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
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// One CloudFormation operation over its awsQuery wire. The credential scope names the service,
/// which is what routes the request; the signature is never checked.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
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
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={LONG_TERM_KEY}/20260101/{REGION}/cloudformation/\
                 aws4_request, SignedHeaders=host, Signature=00000000000000000000000000000000000\
                 00000000000000000000000000000"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The root-user ARN of the account `id`, in the partition every ARN this emulator mints
/// carries — read off the ARN the tree's own builder produces rather than written here.
fn root_arn(id: &str) -> String {
    let minted = ::engine::emulator_arn("iam", "", "root");
    let partition = minted
        .split(':')
        .nth(1)
        .unwrap_or_else(|| panic!("the minted ARN {minted:?} carries a partition"));
    format!("arn:{partition}:iam::{id}:root")
}

/// How one row names the account the role trusts: what the document is WRITTEN with, and what
/// IAM must report once it is stored.
struct Spelling {
    case: &'static str,
    written: Value,
    reported: Value,
}

/// The spellings a caller writes an account principal in, for a document IAM's own writers take.
fn spellings() -> Vec<Spelling> {
    let own = ::engine::emulator_account_id();
    let own_root = root_arn(own);
    vec![
        Spelling {
            case: "the account named by its id alone",
            written: json!(own),
            reported: json!(own_root),
        },
        Spelling {
            case: "the account named by its root ARN",
            written: json!(own_root),
            reported: json!(own_root),
        },
        Spelling {
            case: "a one-element list holding the account id",
            written: json!([own]),
            reported: json!(own_root),
        },
    ]
}

/// One guard a trust statement carries over `sts:ExternalId`, with which requests it admits.
struct Guard {
    case: &'static str,
    /// The statement's `Condition`, or none at all.
    condition: Option<Value>,
    /// Whether an assume that supplies NO `ExternalId` is admitted.
    admits_absent: bool,
    /// Whether an assume supplying [`AGREED_EXTERNAL_ID`] is admitted.
    admits_agreed: bool,
    /// Whether an assume supplying [`OTHER_EXTERNAL_ID`] is admitted.
    admits_other: bool,
}

/// The guards the rule is asserted over: no clause at all, the existence clause that requires
/// the key to be ABSENT, and the equality clause that requires one value.
///
/// Source: the `Condition` operators the policy language publishes for a key — `Null` "check if
/// a condition key is present at the time of authorization", where `true` means the key must be
/// absent, and `StringEquals` for exact matching.
fn guards() -> Vec<Guard> {
    vec![
        Guard {
            case: "no guard at all",
            condition: None,
            admits_absent: true,
            admits_agreed: true,
            admits_other: true,
        },
        Guard {
            case: "the external id must be absent",
            condition: Some(json!({ "Null": { "sts:ExternalId": "true" } })),
            admits_absent: true,
            admits_agreed: false,
            admits_other: false,
        },
        Guard {
            case: "the external id must be the agreed value",
            condition: Some(json!({ "StringEquals": { "sts:ExternalId": AGREED_EXTERNAL_ID } })),
            admits_absent: false,
            admits_agreed: true,
            admits_other: false,
        },
    ]
}

/// A trust document whose two statements name `principal` under the account-principal type: the
/// assume statement, carrying `condition` when the row has one, and the companion session-tagging
/// statement.
///
/// Each statement's `Action` is a list of TWO, so the document differs from the one IAM stores for
/// it in the PRINCIPAL alone: the rendering that writes a one-element string-or-array element as
/// the string it holds leaves a longer list as it was written, and this suite's rule is the
/// principal rewrite and the decision it drives, not that collapse.
fn trust_document(principal: &Value, condition: Option<&Value>) -> Value {
    let mut assume = Map::new();
    assume.insert("Effect".to_string(), json!("Allow"));
    assume.insert(
        "Action".to_string(),
        json!(["sts:AssumeRole", "sts:SetSourceIdentity"]),
    );
    assume.insert("Principal".to_string(), json!({ "AWS": principal.clone() }));
    if let Some(condition) = condition {
        assume.insert("Condition".to_string(), condition.clone());
    }
    json!({
        "Version": "2012-10-17",
        "Statement": [
            Value::Object(assume),
            {
                "Effect": "Allow",
                "Action": ["sts:TagSession", "sts:SetSourceIdentity"],
                "Principal": { "AWS": principal.clone() },
            },
        ],
    })
}

/// The trust document `GetRole` reports for one role, percent-decoded back to plain JSON text as
/// IAM's contract tells a caller to read a policy document, and parsed.
async fn reported_trust_value(router: &MultiServiceRouter, case: &str, role: &str) -> Value {
    let (status, body) = iam(router, "GetRole", &[("RoleName", role.to_string())]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetRole on {role:?}, got {status} with body {body}"
    );
    let text = ::smithy_server_runtime::percent_decode(&element(&body, "AssumeRolePolicyDocument"));
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: the reported trust policy must be JSON ({error}): {text:?}")
    })
}

/// The ARN and the `RoleId` IAM holds for one role.
async fn held_identity(router: &MultiServiceRouter, case: &str, role: &str) -> (String, String) {
    let (status, body) = iam(router, "GetRole", &[("RoleName", role.to_string())]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetRole on {role:?}, got {status} with body {body}"
    );
    (member(case, &body, "Arn"), member(case, &body, "RoleId"))
}

/// Assume `role_arn`, supplying `external_id` when the row has one, and assert the verdict
/// `admitted` — a minted session carrying the role's own id, or the authorization refusal that
/// mints nothing.
async fn assert_assume(
    router: &MultiServiceRouter,
    case: &str,
    role_arn: &str,
    role_id: &str,
    external_id: Option<&str>,
    admitted: bool,
) {
    let mut parameters = vec![
        ("RoleArn", role_arn.to_string()),
        ("RoleSessionName", SESSION_NAME.to_string()),
    ];
    if let Some(external_id) = external_id {
        parameters.push(("ExternalId", external_id.to_string()));
    }
    let (status, body) = sts(router, LONG_TERM_KEY, "AssumeRole", &parameters).await;
    if admitted {
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from AssumeRole with ExternalId {external_id:?}, \
             got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "AssumedRoleId"),
            format!("{role_id}:{SESSION_NAME}"),
            "case {case:?}: the minted session must carry the role id IAM holds, got {body}"
        );
    } else {
        assert_eq!(
            status, 403,
            "case {case:?}: expected HTTP 403 from AssumeRole with ExternalId {external_id:?}, \
             got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "Code"),
            "AccessDenied",
            "case {case:?}: expected AccessDenied with ExternalId {external_id:?}, got {body}"
        );
        for minted in ["AccessKeyId", "SessionToken", "AssumedRoleId"] {
            assert!(
                opt_element(&body, minted).is_none(),
                "case {case:?}: a refused assume must mint nothing, but the answer carries \
                 <{minted}>: {body}"
            );
        }
    }
}

/// Every verdict one row's guard decides, over the three things a request supplies for the key.
async fn assert_every_verdict(
    router: &MultiServiceRouter,
    case: &str,
    role_arn: &str,
    role_id: &str,
    guard: &Guard,
) {
    assert_assume(router, case, role_arn, role_id, None, guard.admits_absent).await;
    assert_assume(
        router,
        case,
        role_arn,
        role_id,
        Some(AGREED_EXTERNAL_ID),
        guard.admits_agreed,
    )
    .await;
    assert_assume(
        router,
        case,
        role_arn,
        role_id,
        Some(OTHER_EXTERNAL_ID),
        guard.admits_other,
    )
    .await;
}

/// RULE: a role IAM created from a trust document naming the account by its id alone reports that
/// principal as the account's root-user ARN, and the stored document decides each assume exactly
/// as the submitted one states it — the same verdicts the root-ARN spelling of the very same
/// document gives.
#[tokio::test]
async fn a_stored_account_principal_decides_the_same_assume_requests() {
    let router = build_router();
    for (spelling_index, spelling) in spellings().iter().enumerate() {
        for (guard_index, guard) in guards().iter().enumerate() {
            let case = format!("{} with {}", spelling.case, guard.case);
            let role = format!("Bootstrap{spelling_index}Guard{guard_index}");
            let submitted = trust_document(&spelling.written, guard.condition.as_ref());
            let (status, body) = iam(
                &router,
                "CreateRole",
                &[
                    ("RoleName", role.clone()),
                    ("AssumeRolePolicyDocument", submitted.to_string()),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from CreateRole, got {status} with body {body}"
            );

            // What the account HOLDS for the role: the account principal in the one spelling IAM
            // saves it in, and everything else the document stated untouched.
            let reported = reported_trust_value(&router, &case, &role).await;
            let expected = trust_document(&spelling.reported, guard.condition.as_ref());
            assert_eq!(
                reported, expected,
                "case {case:?}: expected IAM to report {expected} for {role:?}, got {reported}"
            );

            let (arn, role_id) = held_identity(&router, &case, &role).await;
            assert_every_verdict(&router, &case, &arn, &role_id, guard).await;
        }
    }
}

/// The logical id one deployed row's role is declared under — deliberately not the name the role
/// carries, so the read below is shown to resolve the role by its NAME.
fn logical_id(index: usize) -> String {
    format!("DeclaredRole{index}")
}

/// The name one deployed row's role is declared with.
fn deployed_role_name(index: usize) -> String {
    format!("DeployRole{index}")
}

/// RULE: the same holds over a DEPLOYMENT — CloudFormation evaluates the template's intrinsics
/// and hands IAM the trust document, IAM saves the account principal as the account's root-user
/// ARN, and the role the stack reports created admits an assume that supplies no `ExternalId`
/// while refusing one that supplies any, because that is what the statement's guard says.
#[tokio::test]
async fn a_deployed_role_guarded_on_an_absent_external_id_refuses_one() {
    let router = build_router();
    let own = ::engine::emulator_account_id();
    let own_root = root_arn(own);

    // The rows differ in HOW the template names the account: the account pseudo parameter
    // through `Ref`, the literal id, and an `Fn::Sub` that spells the root ARN itself.
    let written: Vec<(&str, Value)> = vec![
        (
            "the account pseudo parameter",
            json!({ "Ref": "AWS::AccountId" }),
        ),
        ("the literal account id", json!(own)),
        (
            "an Fn::Sub root ARN",
            json!({ "Fn::Sub": "arn:${AWS::Partition}:iam::${AWS::AccountId}:root" }),
        ),
    ];
    // Every row carries the guard a deployment's own bootstrap roles carry: the assume is
    // admitted only while the request names no external id.
    let guard = Guard {
        case: "the external id must be absent",
        condition: Some(json!({ "Null": { "sts:ExternalId": "true" } })),
        admits_absent: true,
        admits_agreed: false,
        admits_other: false,
    };

    let mut resources = Map::new();
    for (index, (_, principal)) in written.iter().enumerate() {
        resources.insert(
            logical_id(index),
            json!({
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": deployed_role_name(index),
                    "AssumeRolePolicyDocument": trust_document(principal, guard.condition.as_ref()),
                },
            }),
        );
    }
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "The roles a deployment's own toolkit stack installs",
        "Resources": Value::Object(resources),
    })
    .to_string();

    let stack = "bootstrap-roles";
    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack.to_string()),
            ("TemplateBody", template),
            // The template declares IAM resources it NAMES, which is what this acknowledges.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    // Look again until the stack is no longer in progress, bounded by a generous deadline: the
    // wait is for the condition, never for a span.
    let deadline = ::std::time::Instant::now() + SETTLED_DEADLINE;
    let settled = loop {
        let (status, described) = cloudformation(
            &router,
            "DescribeStacks",
            &[("StackName", stack.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "expected HTTP 200 from DescribeStacks, got {status} with body {described}"
        );
        let reported = element(&described, "StackStatus");
        if !reported.ends_with("_IN_PROGRESS") {
            break reported;
        }
        assert!(
            ::std::time::Instant::now() < deadline,
            "the stack never settled, last status {reported:?}"
        );
        tokio::time::sleep(SETTLED_POLL_INTERVAL).await;
    };
    let (_, events) = cloudformation(
        &router,
        "DescribeStackEvents",
        &[("StackName", stack.to_string())],
    )
    .await;
    assert_eq!(
        settled, "CREATE_COMPLETE",
        "expected the stack to reach CREATE_COMPLETE, got {settled}; its events are {events}"
    );

    for (index, (case, _)) in written.iter().enumerate() {
        let role = deployed_role_name(index);
        let reported = reported_trust_value(&router, case, &role).await;
        let expected = trust_document(&json!(own_root), guard.condition.as_ref());
        assert_eq!(
            reported, expected,
            "case {case:?}: expected IAM to report {expected} for {role:?}, got {reported}"
        );

        let (arn, role_id) = held_identity(&router, case, &role).await;
        assert_every_verdict(&router, case, &arn, &role_id, &guard).await;
    }
}
