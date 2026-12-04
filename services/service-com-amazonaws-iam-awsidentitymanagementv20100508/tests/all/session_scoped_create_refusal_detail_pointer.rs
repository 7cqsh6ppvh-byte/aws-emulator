// SPDX-License-Identifier: CC0-1.0

//! The whole `AccessDenied` message a role SESSION's refused CREATE is answered with, end to
//! end over the awsQuery wire.
//!
//! The rule under test: a refusal IAM decides by evaluating the policies in force is the
//! sentence naming the decision — the principal that signed the request, the action it asked
//! for, the resource it was decided against and the clause saying why — CLOSED by AWS's
//! pointer at that decision's authorization detail, and which deny reason the clause states
//! moves nothing else about the message. A session policy an `AssumeRole` passed grants
//! nothing of its own (the permissions of a session are the INTERSECTION of the role's and the
//! scope's), so an action only the scope SPELLS is refused for want of an identity-based
//! grant, and that refusal carries the pointer exactly as the refusal of an action only the
//! ROLE allows carries it. For a call that MINTS an entity the resource the sentence names is
//! the ARN that entity would carry, which is the value the decision was made against.
//!
//! No trait of any model governs the text of an `AccessDenied` — iam#CreateUser models
//! `LimitExceededException`, `EntityAlreadyExistsException`, `NoSuchEntityException`,
//! `InvalidInputException`, `ConcurrentModificationException` and `ServiceFailureException`
//! and nothing about this refusal
//! (`smithy_query(query="operation",operation="CreateUser")`) — so the message is recorded
//! behaviour: `tests/all/access_denied_message_wording.rs` is the broader wording table,
//! `tests/all/scope_specificity_refusal_detail_pointer.rs` the table for WHICH grant the
//! decision read decides whether a session's refusal points at its detail, and
//! `tests/all/create_denial_names_the_new_entity_arn.rs` the table for the resource a refused
//! create names. This suite is the one that drives the two together: a session's create,
//! refused on each of the two deny reasons a scope reaches.
//!
//! The rows differ along what the rule generalises over: which create is refused and therefore
//! which entity type the ARN names, whether the entity lives at the default path or at one the
//! request supplied, how the scope names the action (the action alone, among several,
//! case-folded, beside another service's wildcard, scoped to the ARN the create would mint),
//! which form the mint named the scope in (inline, managed), and which document withheld the
//! call — the role's own silence, or the scope's.
//!
//! The awsQuery harness, the session fixture and the entity-ARN speller are the ones the
//! suites beside this file own, so a request is built, signed and read exactly one way.

use crate::access_denied_message_wording::{Scoped, session_scoped_caller};
use crate::create_denial_names_the_new_entity_arn::entity_arn;
use crate::identity_policy_enforcement::statement;
use crate::permissions_boundary_ceiling::statements;
use crate::role_lifecycle::borrowed;
use crate::user_lifecycle::{
    assert_access_denied_message, authorization_details_id, call, call_signed_by, element,
    error_code, router_with_engine,
};

/// A trust policy a `CreateRole` row carries: enough of a document to reach the authorization
/// gate, which decides before anything about the document is resolved.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The clause closing the sentence of a call the identity's own documents did not allow — the
/// reason a scope that grants nothing of its own leaves the decision with.
fn no_identity_allow(iam_action: &str) -> String {
    format!("because no identity-based policy allows the {iam_action} action")
}

/// The clause closing the sentence of a call the identity's documents allowed and the session
/// policies in force did not.
fn no_session_allow(iam_action: &str) -> String {
    format!("because no session policy allows the {iam_action} action")
}

/// One row: the documents in force on the session, the create it makes, and the sentence the
/// refusal must word before its pointer.
struct Row {
    case: &'static str,
    /// The inline document put on the role the session is of.
    role_policy: String,
    /// What the mint scoped the session's credential with.
    scope: Scoped,
    /// The awsQuery `Action` the session calls, and the IAM action it is decided on.
    action: &'static str,
    params: Vec<(String, String)>,
    iam_action: &'static str,
    /// The resource as the refusal NAMES it: the ARN the entity the create would mint would
    /// carry.
    named_as: String,
    /// The clause closing the sentence.
    reason: String,
}

/// The rows whose refusal is the identity-based one: the ROLE allows nothing about the action
/// while the scope SPELLS it, so the scope — which grants nothing of its own — leaves the
/// call withheld by the role's own documents.
fn scope_spells_the_action() -> Vec<Row> {
    vec![
        // The scope spelling the create alone, at the default path: the recorded shape, a
        // session whose inline `Policy` allows the create its role does not.
        Row {
            case: "a user at the default path, the scope spelling the create alone",
            role_policy: statement("Allow", "iam:ListRoleTags", "*"),
            scope: Scoped::Inline(statement("Allow", "iam:CreateUser", "*")),
            action: "CreateUser",
            params: vec![("UserName".to_string(), "wanteduser".to_string())],
            iam_action: "iam:CreateUser",
            named_as: entity_arn("user", "/", "wanteduser"),
            reason: no_identity_allow("iam:CreateUser"),
        },
        // The same create at a path the request SUPPLIED, the scope spelling it among
        // several: the resource moves with the request and the message's end does not.
        Row {
            case: "a user at a supplied path, the scope spelling the create among several",
            role_policy: statement("Allow", "iam:GetRole", "*"),
            scope: Scoped::Inline(statements(&[
                ("Allow", "iam:CreateUser", "*"),
                ("Allow", "iam:CreateGroup", "*"),
            ])),
            action: "CreateUser",
            params: vec![
                ("UserName".to_string(), "wantedenguser".to_string()),
                ("Path".to_string(), "/eng/".to_string()),
            ],
            iam_action: "iam:CreateUser",
            named_as: entity_arn("user", "/eng/", "wantedenguser"),
            reason: no_identity_allow("iam:CreateUser"),
        },
        // Another entity type, the scope spelling the action CASE-FOLDED: IAM compares an
        // action name without regard to case, so this is the same grant spelled differently.
        Row {
            case: "a role, the scope spelling the create in another case",
            role_policy: statement("Allow", "iam:GetRole", "*"),
            scope: Scoped::Inline(statement("Allow", "iam:createrole", "*")),
            action: "CreateRole",
            params: vec![
                ("RoleName".to_string(), "wantedrole".to_string()),
                (
                    "AssumeRolePolicyDocument".to_string(),
                    TRUST_POLICY.to_string(),
                ),
            ],
            iam_action: "iam:CreateRole",
            named_as: entity_arn("role", "/", "wantedrole"),
            reason: no_identity_allow("iam:CreateRole"),
        },
        // The same withholding reached through a MANAGED session policy, so the form the mint
        // named the scope in moves no character of the message.
        Row {
            case: "a group, a managed session policy spelling the create",
            role_policy: statement("Allow", "iam:ListRoleTags", "*"),
            scope: Scoped::Managed(statement("Allow", "iam:CreateGroup", "*")),
            action: "CreateGroup",
            params: vec![
                ("GroupName".to_string(), "wantedgroup".to_string()),
                ("Path".to_string(), "/eng/".to_string()),
            ],
            iam_action: "iam:CreateGroup",
            named_as: entity_arn("group", "/eng/", "wantedgroup"),
            reason: no_identity_allow("iam:CreateGroup"),
        },
        // The scope spelling the create beside a wildcard over ANOTHER service: the wildcard
        // is about no IAM action, so the grant read about this call is the one spelling it.
        Row {
            case: "an instance profile, the scope spelling the create beside a wildcard",
            role_policy: statement("Allow", "iam:GetRole", "*"),
            scope: Scoped::Inline(statements(&[
                ("Allow", "s3:*", "*"),
                ("Allow", "iam:CreateInstanceProfile", "*"),
            ])),
            action: "CreateInstanceProfile",
            params: vec![(
                "InstanceProfileName".to_string(),
                "wantedprofile".to_string(),
            )],
            iam_action: "iam:CreateInstanceProfile",
            named_as: entity_arn("instance-profile", "/", "wantedprofile"),
            reason: no_identity_allow("iam:CreateInstanceProfile"),
        },
        // The scope spelling the create and scoped to the very ARN the create would mint —
        // the narrowest a scope can be written about this call — which still grants nothing.
        Row {
            case: "a virtual MFA device, the scope spelling the create on the minted ARN",
            role_policy: statement("Allow", "iam:ListRoleTags", "*"),
            scope: Scoped::Inline(statement(
                "Allow",
                "iam:CreateVirtualMFADevice",
                &entity_arn("mfa", "/", "wanteddevice"),
            )),
            action: "CreateVirtualMFADevice",
            params: vec![(
                "VirtualMFADeviceName".to_string(),
                "wanteddevice".to_string(),
            )],
            iam_action: "iam:CreateVirtualMFADevice",
            named_as: entity_arn("mfa", "/", "wanteddevice"),
            reason: no_identity_allow("iam:CreateVirtualMFADevice"),
        },
    ]
}

/// The rows whose refusal is the SESSION-POLICY one: the role allows the create and the scope
/// names another action, so the intersection withholds it — the other deny reason a scope
/// reaches, which the same message closes with the same pointer.
fn the_scope_withholds_the_action() -> Vec<Row> {
    vec![
        Row {
            case: "a user the role allows and the scope names another action than",
            role_policy: statement("Allow", "iam:*", "*"),
            scope: Scoped::Inline(statement("Allow", "iam:CreateGroup", "*")),
            action: "CreateUser",
            params: vec![("UserName".to_string(), "withhelduser".to_string())],
            iam_action: "iam:CreateUser",
            named_as: entity_arn("user", "/", "withhelduser"),
            reason: no_session_allow("iam:CreateUser"),
        },
        Row {
            case: "a role at a supplied path the scope names another action than",
            role_policy: statement("Allow", "iam:*", "*"),
            scope: Scoped::Managed(statement("Allow", "iam:CreateUser", "*")),
            action: "CreateRole",
            params: vec![
                ("RoleName".to_string(), "withheldrole".to_string()),
                ("Path".to_string(), "/eng/".to_string()),
                (
                    "AssumeRolePolicyDocument".to_string(),
                    TRUST_POLICY.to_string(),
                ),
            ],
            iam_action: "iam:CreateRole",
            named_as: entity_arn("role", "/eng/", "withheldrole"),
            reason: no_session_allow("iam:CreateRole"),
        },
    ]
}

/// Drive every row as a session of its own and assert the whole refusal: HTTP 403, the
/// `AccessDenied` code, the sentence naming the principal, the action, the ARN the create
/// would have minted and the row's reason, and the pointer the message ENDS at — answering
/// the authorization id each refusal was pointed at.
async fn assert_refusals(rows: Vec<Row>, role_prefix: &str) -> Vec<String> {
    let (router, engine) = router_with_engine();
    let mut minted: Vec<String> = Vec::new();

    for (index, row) in rows.into_iter().enumerate() {
        let role_name = format!("{role_prefix}{index}");
        let (access_key_id, session_arn) = session_scoped_caller(
            &router,
            &engine,
            row.case,
            &role_name,
            &row.role_policy,
            &row.scope,
        )
        .await;
        let params = row.params.clone();

        let (status, body) =
            call_signed_by(&router, Some(&access_key_id), row.action, &borrowed(&params)).await;
        assert_eq!(
            status, 403,
            "case {:?}: expected HTTP 403, got {status}: {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "AccessDenied",
            "case {:?}: expected the error code AccessDenied, got {:?}",
            row.case,
            error_code(&body)
        );

        let message = element(&body, "Message");
        assert_access_denied_message(
            row.case,
            &message,
            &session_arn,
            row.iam_action,
            &row.named_as,
            &row.reason,
        );
        let authorization_id = authorization_details_id(row.case, &message);
        // The pointer is the LAST thing in the message: the id it hands out closes it, so
        // nothing follows the detail the caller is sent to.
        assert!(
            message.ends_with(&authorization_id),
            "case {:?}: expected the message to end at the authorization id, got {message:?}",
            row.case
        );
        minted.push(authorization_id);
    }

    let distinct: ::std::collections::BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "expected each refusal to be pointed at an authorization detail of its own, got \
         {minted:?}"
    );
    minted
}

/// RULE: a create only the SESSION POLICY spells is refused for want of an identity-based
/// grant — a scope grants nothing of its own — and that refusal is the sentence naming the
/// ARN the entity would have carried, closed by the pointer at the detail of its decision.
#[tokio::test]
async fn a_create_only_the_scope_spells_is_refused_with_the_sentence_and_the_pointer() {
    assert_refusals(scope_spells_the_action(), "scopespells").await;
}

/// RULE: the same message closes the OTHER deny reason a scope reaches — a create the role's
/// own documents allow and the session policies in force do not — so the reason clause is all
/// the two refusals differ in.
#[tokio::test]
async fn a_create_the_scope_withholds_is_refused_with_the_sentence_and_the_pointer() {
    assert_refusals(the_scope_withholds_the_action(), "scopewithholds").await;
}

/// RULE: the wording turns on the DECISION and not on the fixture — the create both the
/// role's documents and the scope allow is served and the entity it minted reads back, while
/// the one only the scope spells is refused, mints nothing, and is pointed at a fresh
/// authorization detail on every attempt.
#[tokio::test]
async fn the_create_the_intersection_allows_is_served_beside_the_one_only_the_scope_spells() {
    let (router, engine) = router_with_engine();
    let case = "a scope spelling two creates, the role allowing one of them";
    let (access_key_id, session_arn) = session_scoped_caller(
        &router,
        &engine,
        case,
        "intersectedcreate",
        &statements(&[("Allow", "iam:CreateUser", "*"), ("Allow", "iam:GetUser", "*")]),
        &Scoped::Inline(statements(&[
            ("Allow", "iam:CreateUser", "*"),
            ("Allow", "iam:GetUser", "*"),
            ("Allow", "iam:CreateGroup", "*"),
        ])),
    )
    .await;

    // The create both documents allow is served, and the entity it minted reads back.
    let (status, created) = call_signed_by(
        &router,
        Some(&access_key_id),
        "CreateUser",
        &[("UserName", "allowedbyboth")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the create the intersection allows must be served, got {status}: \
         {created}"
    );
    assert_eq!(
        element(&created, "Arn"),
        entity_arn("user", "/", "allowedbyboth"),
        "case {case:?}: expected the create to mint the user at the ARN its refusal would \
         have named, got {created}"
    );
    let (status, read) = call_signed_by(
        &router,
        Some(&access_key_id),
        "GetUser",
        &[("UserName", "allowedbyboth")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the minted user must read back, got {status}: {read}"
    );
    assert_eq!(
        element(&read, "Arn"),
        entity_arn("user", "/", "allowedbyboth"),
        "case {case:?}: expected the read to answer the user the create minted, got {read}"
    );

    // The create only the scope spells is refused, every attempt pointed at its own detail.
    let mut minted: Vec<String> = Vec::new();
    for attempt in 0..3 {
        let (status, body) = call_signed_by(
            &router,
            Some(&access_key_id),
            "CreateGroup",
            &[("GroupName", "onlyscoped")],
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?} attempt {attempt}: the create only the scope spells must be \
             refused, got {status}: {body}"
        );
        let message = element(&body, "Message");
        assert_access_denied_message(
            case,
            &message,
            &session_arn,
            "iam:CreateGroup",
            &entity_arn("group", "/", "onlyscoped"),
            &no_identity_allow("iam:CreateGroup"),
        );
        minted.push(authorization_details_id(case, &message));
    }
    let distinct: ::std::collections::BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "case {case:?}: expected every refusal of the same create to be pointed at an \
         authorization detail of its own, got {minted:?}"
    );

    // A refused create performs nothing: the group it asked for is held by nobody.
    let (status, absent) = call(&router, "GetGroup", &[("GroupName", "onlyscoped")]).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the refused create to have minted nothing, got {status}: \
         {absent}"
    );
    assert_eq!(
        error_code(&absent),
        "NoSuchEntity",
        "case {case:?}: expected the modelled code for an entity the account does not hold, \
         got {absent}"
    );
}
