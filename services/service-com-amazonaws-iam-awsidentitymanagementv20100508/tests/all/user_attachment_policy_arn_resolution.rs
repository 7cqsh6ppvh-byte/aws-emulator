// SPDX-License-Identifier: CC0-1.0

//! `AttachUserPolicy` resolves its `PolicyArn` before it records anything, end to end
//! over the awsQuery wire.
//!
//! The rule being asserted: an attach of a managed policy resolves the `PolicyArn` it
//! was addressed by through the ONE resolution every `PolicyArn` goes through — AWS's
//! published catalog for the namespace AWS owns (path AND friendly name both part of the
//! published identifier), this account's own store for a policy it created — and an ARN
//! that resolves to no policy is refused as the missing entity (HTTP 404, awsQuery code
//! `NoSuchEntity`, `Policy <PolicyArn> does not exist or is not attachable.`) with
//! nothing written, so a following `ListAttachedUserPolicies` does not report it.
//!
//! The sibling refusal is a SEPARATE class and must not be collapsed into it: a policy
//! that EXISTS but that AWS reserves for the service-linked role it was written for is
//! the modelled `PolicyNotAttachable` (HTTP 400), so existence is answered first and the
//! two answers carry different codes, statuses and sentences.
//!
//! Every test drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is asserted is the
//! HTTP behaviour (status, awsQuery error code, message, XML members) a client on the
//! socket sees. The tables span what the rule generalises over: the namespace the ARN
//! names (AWS's own and this account's), the published path the ARN spells, the catalog
//! entry it misspells (one per path the catalog files policies under, read off the
//! catalog rather than named by a fixture), a friendly name the namespace carries no
//! entry for, and whether the policy resolves at all.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{account_id, call, element, elements, error_code, router};

/// A managed policy document with a single statement — the shape `CreatePolicy` takes,
/// for the rows that exercise this account's OWN policy namespace.
const POLICY_DOCUMENT: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:GetObject","Resource":"*"}]}"#;

/// A friendly name AWS's catalog carries no entry for: the rows where the ARN's name
/// resolves to nothing. Asserted to be uncarried before it is used.
const UNCARRIED_NAME: &str = "SimparityNeverPublishedUserPolicy";

/// A policy name this account never creates: the row where an ARN in the ACCOUNT's own
/// namespace resolves to nothing.
const UNCREATED_NAME: &str = "NeverCreatedByThisAccount";

/// Create a user at the account root.
async fn create_user(router: &MultiServiceRouter, user_name: &str) {
    let (status, body) = call(router, "CreateUser", &[("UserName", user_name)]).await;
    assert_eq!(
        status, 200,
        "case {user_name:?}: CreateUser must succeed, got {status}: {body}"
    );
}

/// One `AttachUserPolicy`.
async fn attach_user_policy(
    router: &MultiServiceRouter,
    user_name: &str,
    policy_arn: &str,
) -> (u16, String) {
    call(
        router,
        "AttachUserPolicy",
        &[("UserName", user_name), ("PolicyArn", policy_arn)],
    )
    .await
}

/// The `PolicyArn`s `ListAttachedUserPolicies` reports for `user_name`, in the order it
/// reports them.
async fn attached_user_policies(router: &MultiServiceRouter, user_name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListAttachedUserPolicies",
        &[("UserName", user_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {user_name:?}: ListAttachedUserPolicies must succeed, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// IAM's `NoSuchEntityException` sentence for an attachment addressed by an ARN it
/// resolves no policy under: the fixed text `Policy ` and ` does not exist or is not
/// attachable.` around the `PolicyArn` the request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// IAM's `PolicyNotAttachableException` sentence for a policy that EXISTS but that AWS
/// reserves for a service-linked role, naming the kind of identity the attach addressed.
fn reserved_for_service_linked_role() -> String {
    "Cannot attach AWS reserved policy to an IAM user.".to_string()
}

/// Every path AWS's catalog files a policy under, read off the catalog itself (the
/// source of the published set is
/// `state::AWS_MANAGED_POLICIES`), deduplicated and in ascending order, so a row's
/// misspelled path comes from the published set rather than from a fixture's guess.
fn published_paths() -> Vec<&'static str> {
    let mut paths: Vec<&'static str> = state::AWS_MANAGED_POLICIES
        .iter()
        .map(|entry| entry.path)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// One catalog entry per published path — the first the catalog carries at that path —
/// so the tables below span the paths AWS publishes under without walking the whole
/// catalog, and none of the rows is an entry the recorded fixture cited.
fn one_entry_per_published_path() -> Vec<&'static state::AwsManagedPolicy> {
    published_paths()
        .into_iter()
        .filter_map(|path| {
            state::AWS_MANAGED_POLICIES
                .iter()
                .find(|entry| entry.path == path)
        })
        .collect()
}

/// RULE: an ARN in AWS's own managed-policy namespace that resolves to no published
/// policy — a friendly name the catalog carries no entry for, or a carried name spelled
/// under a path AWS does not publish it at (dropping or inventing a path segment) — is
/// refused by `AttachUserPolicy` as the missing entity, and the user carries nothing
/// afterwards.
#[tokio::test]
async fn an_unresolvable_aws_managed_policy_arn_is_refused_for_a_user() {
    let router = router();
    // ONE user: every row is refused, so no row can leave an attachment behind.
    let user = "ArnResolutionUser";
    create_user(&router, user).await;

    assert!(
        state::aws_managed_policy_named(UNCARRIED_NAME).is_none(),
        "the uncarried row's name must be one AWS's catalog carries no entry for, so what \
         it asserts is the resolution of an unpublished name"
    );

    let paths = published_paths();
    assert!(
        paths.len() >= 2,
        "the catalog must publish policies under more than one path for the path rows to \
         mean anything, got {paths:?}"
    );

    let mut rows: Vec<String> = Vec::new();
    // A name the namespace carries no entry for, under every path it publishes under.
    for path in &paths {
        rows.push(format!("arn:aws:iam::aws:policy{path}{UNCARRIED_NAME}"));
    }
    // A carried name under every OTHER published path: the path is part of the published
    // identifier, so a real policy named without its own path segment names nothing.
    for entry in one_entry_per_published_path() {
        for path in &paths {
            if *path == entry.path {
                continue;
            }
            rows.push(format!("arn:aws:iam::aws:policy{path}{}", entry.policy_name));
        }
    }

    for arn in &rows {
        let case = arn.clone();
        let (status, body) = attach_user_policy(&router, user, arn).await;
        assert_eq!(
            status, 404,
            "case {case:?}: an ARN of AWS's namespace that names no published policy must \
             be refused as the missing entity, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            not_attachable(arn),
            "case {case:?}: expected the attachment family's sentence, got {:?}",
            element(&body, "Message")
        );
    }

    let attached = attached_user_policies(&router, user).await;
    assert!(
        attached.is_empty(),
        "a refused attach writes nothing, so the user must carry nothing, got {attached:?}"
    );
}

/// RULE (the other half of the same resolution): the ARN AWS publishes a policy at DOES
/// resolve, so an attach of it answers 200 and `ListAttachedUserPolicies` reports exactly
/// that ARN — asserted over one entry per published path AWS does not reserve for
/// service-linked roles, so the refusals above are the resolution's doing and not a
/// blanket refusal of the namespace.
#[tokio::test]
async fn a_published_aws_managed_policy_arn_attaches_to_a_user() {
    let router = router();

    let entries: Vec<&state::AwsManagedPolicy> = one_entry_per_published_path()
        .into_iter()
        .filter(|entry| !entry.is_reserved_for_service_linked_role())
        .collect();
    assert!(
        !entries.is_empty(),
        "the catalog must carry an attachable published policy for this table"
    );

    for (index, entry) in entries.iter().enumerate() {
        // A user of its own per row, so one row's attachment is never read as another's.
        let user = format!("published-{index}");
        create_user(&router, &user).await;
        let arn = entry.arn();
        let case = arn.clone();

        let (status, body) = attach_user_policy(&router, &user, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the ARN AWS publishes the policy at must attach, got {status}: \
             {body}"
        );

        let attached = attached_user_policies(&router, &user).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the user must carry exactly the ARN it was attached with, got \
             {attached:?}"
        );
    }
}

/// RULE: existence is answered BEFORE attachability, and the two refusals are separate
/// classes — a policy AWS publishes under the path it reserves for service-linked roles
/// EXISTS, so the attach is refused as `PolicyNotAttachable` (HTTP 400) with the
/// reservation's own sentence, while the same name under any other published path names
/// no policy at all and is refused as `NoSuchEntity` (HTTP 404).
#[tokio::test]
async fn a_reserved_policy_and_an_unresolvable_arn_are_different_refusals() {
    let router = router();
    let user = "RefusalClassUser";
    create_user(&router, user).await;

    let reserved = state::AWS_MANAGED_POLICIES
        .iter()
        .find(|entry| entry.is_reserved_for_service_linked_role())
        .expect("the catalog must carry a policy AWS reserves for a service-linked role");

    let arn = reserved.arn();
    let case = arn.clone();
    let (status, body) = attach_user_policy(&router, user, &arn).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a policy that exists but is reserved is the 400 refusal, got \
         {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "PolicyNotAttachable",
        "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
        error_code(&body)
    );
    assert_eq!(
        element(&body, "Message"),
        reserved_for_service_linked_role(),
        "case {case:?}: expected the reservation's sentence, got {:?}",
        element(&body, "Message")
    );

    for path in published_paths() {
        if path == reserved.path {
            continue;
        }
        let misspelled = format!("arn:aws:iam::aws:policy{path}{}", reserved.policy_name);
        let case = misspelled.clone();
        let (status, body) = attach_user_policy(&router, user, &misspelled).await;
        assert_eq!(
            status, 404,
            "case {case:?}: the same name under another path names no policy, so it is the \
             404 refusal rather than the reservation's, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            not_attachable(&misspelled),
            "case {case:?}: expected the attachment family's sentence, got {:?}",
            element(&body, "Message")
        );
    }

    let attached = attached_user_policies(&router, user).await;
    assert!(
        attached.is_empty(),
        "every row here is refused, so the user must carry nothing, got {attached:?}"
    );
}

/// RULE: it is ONE resolution across namespaces — an ARN in THIS account's own policy
/// namespace resolves against the account's store, so a name the account never created
/// is the same missing-entity refusal with the same sentence, while the ARN
/// `CreatePolicy` answered attaches and is reported back.
#[tokio::test]
async fn an_account_owned_policy_arn_resolves_against_the_account_store() {
    let router = router();
    let user = "AccountNamespaceUser";
    create_user(&router, user).await;

    // The paths this account's own policies can sit under: the root and a nested path,
    // so the rule is exercised at more than one depth.
    for path in ["/", "/eng/tools/"] {
        let arn = format!(
            "arn:aws:iam::{}:policy{path}{UNCREATED_NAME}",
            account_id()
        );
        let case = arn.clone();
        let (status, body) = attach_user_policy(&router, user, &arn).await;
        assert_eq!(
            status, 404,
            "case {case:?}: the account holds no policy under that ARN, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            not_attachable(&arn),
            "case {case:?}: expected the attachment family's sentence, got {:?}",
            element(&body, "Message")
        );
    }

    let (status, created) = call(
        &router,
        "CreatePolicy",
        &[
            ("PolicyName", "AttachableAccountPolicy"),
            ("PolicyDocument", POLICY_DOCUMENT),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreatePolicy must succeed for the success row, got {status}: {created}"
    );
    let created_arn = element(&created, "Arn");
    assert!(
        !created_arn.is_empty(),
        "CreatePolicy must answer the policy's ARN, got {created}"
    );

    let (status, body) = attach_user_policy(&router, user, &created_arn).await;
    assert_eq!(
        status, 200,
        "case {created_arn:?}: a policy the account created must attach, got {status}: {body}"
    );
    let attached = attached_user_policies(&router, user).await;
    assert_eq!(
        attached,
        vec![created_arn.clone()],
        "case {created_arn:?}: the user must carry exactly the created policy's ARN and \
         none of the refused rows, got {attached:?}"
    );
}
