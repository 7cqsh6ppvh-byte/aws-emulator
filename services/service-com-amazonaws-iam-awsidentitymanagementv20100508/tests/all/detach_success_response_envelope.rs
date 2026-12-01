// SPDX-License-Identifier: CC0-1.0

//! The awsQuery SUCCESS envelope of a managed-policy detach, end to end over the wire.
//!
//! RULE: detaching a managed policy an identity the account holds CARRIES is a success —
//! HTTP 200 whose awsQuery body is the operation's own response wrapper
//! (`<Detach…PolicyResponse>`) carrying the envelope's `<ResponseMetadata><RequestId>`,
//! and, because the operation's output shape is `Unit`, no output member at all — after
//! which the identity's attached-policy listing no longer reports the detached
//! `(PolicyName, PolicyArn)` pair and still reports every other attachment. The
//! `RequestId` VALUE is minted per call and is not part of the requirement; its presence,
//! its form and its being fresh per call are.
//!
//! That envelope is what an SDK or XML client parsing an awsQuery success reads its
//! response metadata out of: a detach that answers a refusal, or a 200 with no wrapper,
//! leaves a teardown unable to unwind the attachments it made.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: which
//! identity kind the attachment is removed from (role, user, group — the `Detach*Policy`
//! family of `smithy_query(query="digest")`), who owns the policy (AWS's own namespace or
//! this account), and the path its ARN spells (the account root, `/service-role/`,
//! `/job-function/`, a nested account path), so no single recorded request is the
//! specification.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the
//! HTTP behaviour a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns and every suite in this crate shares.

use std::collections::BTreeSet;

use smithy_server_runtime::MultiServiceRouter;

use crate::error_envelope_request_id::is_request_id;
use crate::user_lifecycle::{account_id, call, element, elements, router};

/// A trust policy with a single statement — the fixture roles need one to exist at all.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"sagemaker.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// An identity-based policy document, which is all `CreatePolicy` requires of one.
const POLICY_DOCUMENT: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:GetObject","Resource":"*"}]}"#;

/// ARNs of policies AWS publishes in its own namespace, spanning the paths it files them
/// under: the account root, the `/service-role/` path and the `/job-function/` family.
///
/// Source: the entries of the AWS Managed Policy Reference this crate's published catalog
/// carries (`state::AWS_MANAGED_POLICIES` in
/// `src/state/managed_policy_catalog/published_policies.rs`). The rows include entries no
/// issue cited beside the full-access policy a SageMaker execution role carries, because
/// what the rule generalises over is the ARN's shape rather than one published policy.
const PUBLISHED_POLICY_ARNS: &[&str] = &[
    "arn:aws:iam::aws:policy/AmazonSageMakerFullAccess",
    "arn:aws:iam::aws:policy/AmazonDynamoDBReadOnlyAccess",
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole",
    "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess",
];

/// Policies this ACCOUNT owns, spanning the root and a nested path, so the rule is
/// exercised on both namespaces a `PolicyArn` can name.
const ACCOUNT_POLICIES: &[(&str, &str)] = &[("DetachedByTheSuite", "/"), ("NestedDetach", "/eng/tools/")];

/// One identity kind a managed policy can be attached to, and the operations that create
/// it, attach to it, detach from it and report what it carries.
struct Identity {
    /// What the kind is called in a case label.
    kind: &'static str,
    /// The operation that creates one.
    create_action: &'static str,
    /// The member every one of these operations takes the identity's name under.
    name_member: &'static str,
    /// Members `create_action` requires beyond the name.
    create_extra: &'static [(&'static str, &'static str)],
    attach_action: &'static str,
    detach_action: &'static str,
    list_action: &'static str,
    /// The element a success of `detach_action` must be wrapped in.
    response_wrapper: &'static str,
    /// The awsQuery result element the wrapper holds the operation's output members in —
    /// empty here, because the output shape is `Unit`.
    result_element: &'static str,
}

/// Every operation of this service that removes a managed policy's attachment from an
/// identity (`smithy_query(query="digest")`, the `Detach*Policy` operations): one rule
/// about the success envelope serves all three, so a wrapper one of them composes for
/// itself cannot drift unnoticed.
const IDENTITIES: &[Identity] = &[
    Identity {
        kind: "role",
        create_action: "CreateRole",
        name_member: "RoleName",
        create_extra: &[("AssumeRolePolicyDocument", TRUST_POLICY)],
        attach_action: "AttachRolePolicy",
        detach_action: "DetachRolePolicy",
        list_action: "ListAttachedRolePolicies",
        response_wrapper: "DetachRolePolicyResponse",
        result_element: "DetachRolePolicyResult",
    },
    Identity {
        kind: "user",
        create_action: "CreateUser",
        name_member: "UserName",
        create_extra: &[],
        attach_action: "AttachUserPolicy",
        detach_action: "DetachUserPolicy",
        list_action: "ListAttachedUserPolicies",
        response_wrapper: "DetachUserPolicyResponse",
        result_element: "DetachUserPolicyResult",
    },
    Identity {
        kind: "group",
        create_action: "CreateGroup",
        name_member: "GroupName",
        create_extra: &[],
        attach_action: "AttachGroupPolicy",
        detach_action: "DetachGroupPolicy",
        list_action: "ListAttachedGroupPolicies",
        response_wrapper: "DetachGroupPolicyResponse",
        result_element: "DetachGroupPolicyResult",
    },
];

/// Create the identity `name` of this kind, which every row needs before it can attach.
async fn create_identity(router: &MultiServiceRouter, identity: &Identity, name: &str) {
    let mut params = vec![(identity.name_member, name)];
    params.extend_from_slice(identity.create_extra);
    let (status, body) = call(router, identity.create_action, &params).await;
    assert_eq!(
        status, 200,
        "case {} {name:?}: the fixture {} must succeed, got {status}: {body}",
        identity.kind, identity.create_action
    );
}

/// Create an account-owned managed policy at `path`, answering the ARN it reports.
async fn create_policy(router: &MultiServiceRouter, policy_name: &str, path: &str) -> String {
    let (status, body) = call(
        router,
        "CreatePolicy",
        &[
            ("PolicyName", policy_name),
            ("Path", path),
            ("PolicyDocument", POLICY_DOCUMENT),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {policy_name:?} at {path:?}: the fixture CreatePolicy must succeed, got \
         {status}: {body}"
    );
    let reported = element(&body, "Arn");
    assert_eq!(
        reported,
        format!("arn:aws:iam::{}:policy{path}{policy_name}", account_id()),
        "case {policy_name:?} at {path:?}: CreatePolicy must report the policy's own ARN"
    );
    reported
}

/// Attach `policy_arn` to the identity `name`, which is the state every row then removes.
async fn attach(router: &MultiServiceRouter, identity: &Identity, name: &str, policy_arn: &str) {
    let (status, body) = call(
        router,
        identity.attach_action,
        &[(identity.name_member, name), ("PolicyArn", policy_arn)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {} {name:?} <- {policy_arn:?}: the fixture {} must succeed, got {status}: \
         {body}",
        identity.kind, identity.attach_action
    );
}

/// The `(PolicyName, PolicyArn)` pairs the identity's attached-policy listing reports.
async fn attached(
    router: &MultiServiceRouter,
    identity: &Identity,
    name: &str,
) -> Vec<(String, String)> {
    let (status, body) = call(
        router,
        identity.list_action,
        &[(identity.name_member, name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {} {name:?}: {} must answer for a held identity, got {status}: {body}",
        identity.kind, identity.list_action
    );
    let names = elements(&body, "PolicyName");
    let arns = elements(&body, "PolicyArn");
    assert_eq!(
        names.len(),
        arns.len(),
        "case {} {name:?}: every AttachedPolicy must carry both members: {body}",
        identity.kind
    );
    names.into_iter().zip(arns).collect()
}

/// The content the single `<wrapper>` element of the body holds, with the wrapper's own
/// attributes (the protocol's XML namespace) left out.
fn wrapper_content<'a>(body: &'a str, wrapper: &str, case: &str) -> &'a str {
    let open = format!("<{wrapper}");
    let close = format!("</{wrapper}>");
    let start = body
        .find(&open)
        .unwrap_or_else(|| panic!("case {case:?}: no <{wrapper}> element in {body}"));
    let after_name = &body[start + open.len()..];
    let attributes_end = after_name
        .find('>')
        .unwrap_or_else(|| panic!("case {case:?}: <{wrapper}> is never opened in {body}"));
    let inner = &after_name[attributes_end + 1..];
    let end = inner
        .find(&close)
        .unwrap_or_else(|| panic!("case {case:?}: <{wrapper}> is never closed in {body}"));
    &inner[..end]
}

/// Whether `rest` — the content of a detach's response wrapper with the envelope's
/// `<ResponseMetadata>` taken out — reports no output member.
///
/// The operation's output shape is `Unit`
/// (`smithy_query(query="operation", operation="DetachRolePolicy")`), so there is no
/// member to report: what may be left beside the metadata is the protocol's own result
/// element, carrying nothing, in either of the two spellings an empty element has.
fn reports_no_output_member(rest: &str, result_element: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty()
        || rest == format!("<{result_element}></{result_element}>")
        || rest == format!("<{result_element}/>")
}

/// RULE: a detach of a managed policy the named identity carries answers HTTP 200 whose
/// body is the operation's response wrapper, carrying the envelope's
/// `ResponseMetadata.RequestId` and no output member, and the detached pair is gone from
/// the identity's attached-policy listing while its other attachment stays.
#[tokio::test]
async fn a_detach_answers_the_operations_response_wrapper_naming_the_request() {
    let router = router();

    // The attachment no row removes: proof that what a detach takes away is the ONE
    // attachment it names.
    let kept = create_policy(&router, "KeptThroughoutTheSuite", "/app/").await;

    let mut detached_arns: Vec<String> = PUBLISHED_POLICY_ARNS
        .iter()
        .map(|arn| (*arn).to_string())
        .collect();
    for (policy_name, path) in ACCOUNT_POLICIES {
        detached_arns.push(create_policy(&router, policy_name, path).await);
    }

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for identity in IDENTITIES {
        for (index, policy_arn) in detached_arns.iter().enumerate() {
            let name = format!("{}-detach-{index}", identity.kind);
            create_identity(&router, identity, &name).await;
            attach(&router, identity, &name, policy_arn).await;
            attach(&router, identity, &name, &kept).await;

            let case = format!("{} {name} -> {policy_arn}", identity.detach_action);
            let (status, body) = call(
                &router,
                identity.detach_action,
                &[(identity.name_member, name.as_str()), ("PolicyArn", policy_arn)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 for an attachment the identity carries, \
                 got {status}: {body}"
            );
            assert!(
                !body.contains("<Error"),
                "case {case:?}: expected a success envelope, got {body}"
            );
            let request_id = element(&body, "RequestId");
            assert!(
                is_request_id(&request_id),
                "case {case:?}: expected the envelope to name the request, got \
                 {request_id:?} in {body}"
            );
            // The operation's output shape is `Unit`
            // (`smithy_query(query="operation", operation="DetachRolePolicy")`), so the
            // wrapper carries the envelope's metadata and no output member at all.
            let content = wrapper_content(&body, identity.response_wrapper, &case);
            let metadata =
                format!("<ResponseMetadata><RequestId>{request_id}</RequestId></ResponseMetadata>");
            assert!(
                content.contains(&metadata),
                "case {case:?}: expected the wrapper to carry the envelope's \
                 ResponseMetadata.RequestId, got {body}"
            );
            assert!(
                reports_no_output_member(
                    &content.replace(&metadata, ""),
                    identity.result_element
                ),
                "case {case:?}: expected the wrapper of a Unit-output operation to report no \
                 member, got {body}"
            );
            assert!(
                minted.insert(request_id.clone()),
                "case {case:?}: expected an id minted per call, got {request_id:?} again"
            );

            let reported = attached(&router, identity, &name).await;
            assert!(
                !reported.iter().any(|(_, arn)| arn == policy_arn),
                "case {case:?}: expected the detached pair to be gone, got {reported:?}"
            );
            assert!(
                reported.iter().any(|(_, arn)| arn == &kept),
                "case {case:?}: expected the attachment the detach did not name to stay, got \
                 {reported:?}"
            );
        }
    }
}

/// RULE: the attachment is what a detach removes, so a second detach of the same pair
/// refers to no attachment that exists — 404 `NoSuchEntity`, the operation's only modelled
/// 404 — while the first one still answers the success wrapper.
#[tokio::test]
async fn the_success_wrapper_is_answered_once_and_the_pair_is_then_absent() {
    let router = router();
    for identity in IDENTITIES {
        let name = format!("{}-once", identity.kind);
        create_identity(&router, identity, &name).await;
        for policy_arn in PUBLISHED_POLICY_ARNS {
            let case = format!("{} {name} -> {policy_arn}", identity.detach_action);
            attach(&router, identity, &name, policy_arn).await;

            let params = [
                (identity.name_member, name.as_str()),
                ("PolicyArn", policy_arn),
            ];
            let (status, body) = call(&router, identity.detach_action, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 for the attachment, got {status}: {body}"
            );
            assert!(
                body.contains(identity.response_wrapper),
                "case {case:?}: expected the {} element, got {body}",
                identity.response_wrapper
            );

            let (status, body) = call(&router, identity.detach_action, &params).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404 once the pair is gone, got {status}: {body}"
            );
            assert_eq!(
                crate::user_lifecycle::error_code(&body),
                "NoSuchEntity",
                "case {case:?}: expected the operation's only modelled 404, got {body}"
            );
            assert!(
                !body.contains(identity.response_wrapper),
                "case {case:?}: expected no success wrapper on a refusal, got {body}"
            );
        }
    }
}
