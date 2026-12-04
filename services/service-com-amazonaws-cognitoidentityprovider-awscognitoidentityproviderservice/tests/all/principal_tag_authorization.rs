// SPDX-License-Identifier: CC0-1.0

//! What the TAGS the calling session carries decide about this service's signed operations.
//!
//! RULE: a statement of an identity-based policy applies to a request only where its
//! `Condition` holds, and `aws:PrincipalTag/<key>` holds the value of the tag the calling
//! session's own mint attached under that key ("`aws:PrincipalTag/tag-key` — the tag attached
//! to the principal making the request", AWS General Reference, *Global condition context
//! keys*). So a tag-conditioned grant serves exactly the sessions whose tags satisfy the
//! clause, and a session it is not satisfied for is refused with the AWS-common
//! `AccessDeniedException` naming the action and the resource the request addressed. The tags
//! of a session this account holds a record of are known in FULL, so a clause over a tag key
//! such a session does NOT carry is decided as absent rather than left undecided; and the same
//! pairs are what the policy variable `${aws:PrincipalTag/<key>}` in a statement's `Resource`
//! is substituted from.
//!
//! The decision is the real one: the role, its inline documents and the record of the session
//! minted of it are written through the sibling suite's harness
//! ([`crate::iam_authorization::Emulator`]) — IAM's own operations over the same engine, and
//! the role-session record the operation that mints a temporary credential leaves in the IAM
//! store beside the tags it attached — so the documents and the tags this gate reads are the
//! ones the account holds.
//!
//! The rows differ along what the rule generalises over: the condition OPERATOR the clause is
//! written with (`StringEquals`, `StringLike`, `StringNotEquals`, `Null`), the value the tag
//! carries (inside and outside ASCII), WHICH tag keys the session carries (the key the clause
//! names, another key beside it, another key instead, none at all), WHERE the key is read (a
//! `Condition` clause, a `Resource` variable), the EFFECT of the statement carrying it (an
//! allow, an explicit deny beside a wildcard allow) and the OPERATION asked for (a pool read,
//! a listing that addresses no single pool, a tag read addressed by ARN).

use serde_json::{json, Value};

use crate::iam_authorization::{action_of, code_of, message_of, Emulator, ACCESS_DENIED};

/// The tag key every clause below is written over, the key a row carries beside it, and the
/// key a `Resource` variable names the addressed pool by.
const TENANT_TAG: &str = "tenant";
const DEPARTMENT_TAG: &str = "department";
const POOL_TAG: &str = "pool";

/// The two tenants the rows span, and one spelled outside ASCII: a tag value is text, so what
/// a clause compares is the text the mint attached whatever script it is written in.
const TENANT_A: &str = "tenant-a";
const TENANT_B: &str = "tenant-b";
const TENANT_UNICODE: &str = "équipe-café";

/// The value the `department` tag carries where a row carries one: a tag the document says
/// nothing about must not change what the document grants.
const DEPARTMENT: &str = "engineering";

/// The path every role below is held under — one that is NOT part of its session's ARN, so the
/// documents can only be found through the role the session is of.
const ROLE_PATH: &str = "/abac/";

/// The condition key one tag key is named in: the family's member after that key.
fn principal_tag_key(tag_key: &str) -> String {
    format!("aws:PrincipalTag/{tag_key}")
}

/// A document allowing `action` on `resource` only where `condition` holds.
fn allow_where(action: &str, resource: &str, condition: Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": action,
            "Resource": resource,
            "Condition": condition,
        }],
    })
    .to_string()
}

/// A document allowing `action` on `resource` with nothing conditioned at all.
fn allow(action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": action, "Resource": resource}],
    })
    .to_string()
}

/// A document allowing every action of this service and explicitly DENYING `action` where
/// `condition` holds: an explicit deny "overrides any allow", so what the caller may do is
/// decided by whether the clause holds for its tags.
fn allow_all_but_where(action: &str, condition: Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {"Effect": "Allow", "Action": "cognito-idp:*", "Resource": "*"},
            {
                "Effect": "Deny",
                "Action": action,
                "Resource": "*",
                "Condition": condition,
            },
        ],
    })
    .to_string()
}

/// One `StringEquals`-style clause over the tag key `tag_key`.
fn clause(operator: &str, tag_key: &str, value: &str) -> Value {
    json!({operator: {principal_tag_key(tag_key): value}})
}

/// The tags one row's session was minted carrying.
fn tags(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// Every user pool of this account in the Region the suite signs for, spelled with IAM's own
/// resource wildcard — derived from the ARN of a pool this account holds, so the Region and
/// the account are the ones the service itself reports.
fn any_pool_arn(pool_arn: &str) -> String {
    let (prefix, _id) = pool_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a user pool ARN names the pool after a slash: {pool_arn}"));
    format!("{prefix}/*")
}

/// The ARN of the pool the `pool` tag names, as a statement writes it: the pool's own ARN with
/// the pool id replaced by the policy variable that tag key is read through.
fn pool_arn_from_tag(pool_arn: &str) -> String {
    let (prefix, _id) = pool_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a user pool ARN names the pool after a slash: {pool_arn}"));
    format!("{prefix}/${{aws:PrincipalTag/{POOL_TAG}}}")
}

/// One row of the first table: the case, the document in force on the role the session is of,
/// the tags that session was minted carrying, and what the call must be answered.
type ConditionRow = (&'static str, String, Vec<(String, String)>, Expected);

/// One row of the per-operation table: the case, the tags the session was minted carrying, and
/// what the call must be answered.
type SessionRow = (&'static str, Vec<(String, String)>, Expected);

/// What one row expects: the call served, or refused with this reason clause.
enum Expected {
    Served,
    Refused(String),
}

/// The reason IAM gives for a request no readable statement allows.
fn no_policy_allows(action: &str) -> Expected {
    Expected::Refused(format!(
        "because no identity-based policy allows the {action} action"
    ))
}

/// The reason IAM gives for a request a readable statement explicitly denies.
fn explicitly_denied() -> Expected {
    Expected::Refused("with an explicit deny in an identity-based policy".to_string())
}

/// Assert what one call was answered: served, or refused with the message IAM states for
/// `reason` — the principal, the action, the resource the request addressed and the rule that
/// refused it.
fn assert_answered(
    case: &str,
    expected: &Expected,
    principal_arn: &str,
    action: &str,
    resource: &str,
    answered: (u16, Value),
) {
    let (status, body) = answered;
    let code = code_of(&body);
    match expected {
        Expected::Served => assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected the call to be served, got {status} with {body}"
        ),
        Expected::Refused(reason) => {
            assert_eq!(
                (status, code.as_str()),
                ACCESS_DENIED,
                "case {case:?}: expected {ACCESS_DENIED:?}, got {status} with {body}"
            );
            let expected_message = format!(
                "User: {principal_arn} is not authorized to perform: {action} on resource: \
                 {resource} {reason}"
            );
            let actual = message_of(&body);
            assert_eq!(
                actual, expected_message,
                "case {case:?}: expected {expected_message:?}, got {actual:?}"
            );
        }
    }
}

/// RULE: a tag-conditioned statement decides a request by the tags the calling session was
/// minted carrying, and nothing else — whichever operator the clause is written with, and
/// whether the key is read by a `Condition` or by a `Resource` variable.
#[tokio::test]
async fn a_tag_conditioned_statement_is_decided_against_the_calling_sessions_tags() {
    let emulator = Emulator::new();
    let (user_pool_id, pool_arn) = emulator.pool("principal-tag-pool").await;
    let operation = "DescribeUserPool";
    let action = action_of(operation);
    let request = json!({ "UserPoolId": &user_pool_id });
    let equals_tenant_a = clause("StringEquals", TENANT_TAG, TENANT_A);
    let variable_resource = pool_arn_from_tag(&pool_arn);

    // (case, the document in force on the role, the tags the session was minted with, what the
    // call must be answered)
    let rows: Vec<ConditionRow> = vec![
        (
            "StringEquals the value the session carries",
            allow_where(&action, &pool_arn, equals_tenant_a.clone()),
            tags(&[(TENANT_TAG, TENANT_A)]),
            Expected::Served,
        ),
        (
            "StringEquals a value the session does not carry",
            allow_where(&action, &pool_arn, equals_tenant_a.clone()),
            tags(&[(TENANT_TAG, TENANT_B)]),
            no_policy_allows(&action),
        ),
        (
            "a session carrying no tag at all",
            allow_where(&action, &pool_arn, equals_tenant_a.clone()),
            Vec::new(),
            no_policy_allows(&action),
        ),
        (
            "a session carrying only another tag key",
            allow_where(&action, &pool_arn, equals_tenant_a.clone()),
            tags(&[(DEPARTMENT_TAG, DEPARTMENT)]),
            no_policy_allows(&action),
        ),
        (
            "the named tag beside one the clause says nothing about",
            allow_where(&action, &pool_arn, equals_tenant_a.clone()),
            tags(&[(TENANT_TAG, TENANT_A), (DEPARTMENT_TAG, DEPARTMENT)]),
            Expected::Served,
        ),
        (
            "StringLike over a pattern the value matches",
            allow_where(&action, &pool_arn, clause("StringLike", TENANT_TAG, "tenant-*")),
            tags(&[(TENANT_TAG, TENANT_A)]),
            Expected::Served,
        ),
        (
            "StringLike over a pattern the value does not match",
            allow_where(&action, &pool_arn, clause("StringLike", TENANT_TAG, "other-*")),
            tags(&[(TENANT_TAG, TENANT_A)]),
            no_policy_allows(&action),
        ),
        (
            "StringNotEquals a value the session does not carry",
            allow_where(&action, &pool_arn, clause("StringNotEquals", TENANT_TAG, TENANT_B)),
            tags(&[(TENANT_TAG, TENANT_A)]),
            Expected::Served,
        ),
        (
            "StringNotEquals the value the session carries",
            allow_where(&action, &pool_arn, clause("StringNotEquals", TENANT_TAG, TENANT_A)),
            tags(&[(TENANT_TAG, TENANT_A)]),
            no_policy_allows(&action),
        ),
        (
            "a tag value spelled outside ASCII",
            allow_where(&action, &pool_arn, clause("StringEquals", TENANT_TAG, TENANT_UNICODE)),
            tags(&[(TENANT_TAG, TENANT_UNICODE)]),
            Expected::Served,
        ),
        (
            "Null asking the tag be present, on a session carrying it",
            allow_where(&action, &pool_arn, clause("Null", TENANT_TAG, "false")),
            tags(&[(TENANT_TAG, TENANT_A)]),
            Expected::Served,
        ),
        (
            "Null asking the tag be absent, on a session carrying it",
            allow_where(&action, &pool_arn, clause("Null", TENANT_TAG, "true")),
            tags(&[(TENANT_TAG, TENANT_A)]),
            no_policy_allows(&action),
        ),
        (
            "Null asking the tag be absent, on a session carrying none",
            allow_where(&action, &pool_arn, clause("Null", TENANT_TAG, "true")),
            Vec::new(),
            Expected::Served,
        ),
        (
            "a Resource naming the addressed pool through the tag",
            allow(&action, &variable_resource),
            tags(&[(POOL_TAG, &user_pool_id)]),
            Expected::Served,
        ),
        (
            "a Resource whose tag names another pool",
            allow(&action, &variable_resource),
            tags(&[(POOL_TAG, "us-west-2_0000000000")]),
            no_policy_allows(&action),
        ),
        (
            "a wildcard allow with a deny conditioned on the tag the session carries",
            allow_all_but_where(&action, equals_tenant_a.clone()),
            tags(&[(TENANT_TAG, TENANT_A)]),
            explicitly_denied(),
        ),
        (
            "a wildcard allow with a deny conditioned on a tag the session does not carry",
            allow_all_but_where(&action, equals_tenant_a.clone()),
            tags(&[(TENANT_TAG, TENANT_B)]),
            Expected::Served,
        ),
    ];

    for (index, (case, document, session_tags, expected)) in rows.into_iter().enumerate() {
        let session = emulator
            .tagged_role_session(
                &format!("tag-reader-{index}"),
                ROLE_PATH,
                &format!("tagged-{index}"),
                &[document],
                &session_tags,
            )
            .await;
        let answered = emulator
            .call(&session.access_key_id, operation, &request)
            .await;
        assert_answered(case, &expected, &session.arn, &action, &pool_arn, answered);
    }
}

/// RULE, per operation: the same tag context decides every signed operation of this service,
/// each under its own action and the resource its own request addresses.
#[tokio::test]
async fn the_sessions_tags_decide_every_signed_operation_alike() {
    let emulator = Emulator::new();
    let (user_pool_id, pool_arn) = emulator.pool("principal-tag-operations").await;

    // (the operation, the body it carries, the resource the decision is taken on)
    let calls: Vec<(&str, Value, String)> = vec![
        (
            "DescribeUserPool",
            json!({ "UserPoolId": &user_pool_id }),
            pool_arn.clone(),
        ),
        ("ListUserPools", json!({ "MaxResults": 10 }), any_pool_arn(&pool_arn)),
        (
            "ListTagsForResource",
            json!({ "ResourceArn": &pool_arn }),
            pool_arn.clone(),
        ),
    ];

    for (index, (operation, request, resource)) in calls.into_iter().enumerate() {
        let action = action_of(operation);
        let document = allow_where(
            &action,
            &resource,
            clause("StringEquals", TENANT_TAG, TENANT_A),
        );
        // (case, the tags the session was minted with, what the call must be answered)
        let rows: Vec<SessionRow> = vec![
            (
                "the session the clause holds for",
                tags(&[(TENANT_TAG, TENANT_A)]),
                Expected::Served,
            ),
            (
                "a session carrying another value",
                tags(&[(TENANT_TAG, TENANT_B)]),
                no_policy_allows(&action),
            ),
        ];
        for (row, (case, session_tags, expected)) in rows.into_iter().enumerate() {
            let session = emulator
                .tagged_role_session(
                    &format!("tag-caller-{index}-{row}"),
                    ROLE_PATH,
                    &format!("perop-{index}-{row}"),
                    ::std::slice::from_ref(&document),
                    &session_tags,
                )
                .await;
            let answered = emulator
                .call(&session.access_key_id, operation, &request)
                .await;
            assert_answered(
                &format!("{case} calling {operation}"),
                &expected,
                &session.arn,
                &action,
                &resource,
                answered,
            );
        }
    }
}
