// SPDX-License-Identifier: CC0-1.0

//! The managed-policy attachment the account's OWN administrator carries, read end to end
//! over the awsQuery wire.
//!
//! RULE: the IAM user this emulator's long-term credential belongs to administers the
//! account — every call that credential signs is served, whatever it asks for — and what
//! permits that is account state like any other principal's: the AWS-managed administrator
//! policy, attached to that user from the moment the account exists. So every read of the
//! account's attachments reports it (the user's own listing, the account-wide
//! authorization snapshot, the identities a policy is related to, the number of entities
//! attached to that policy), and it behaves like any other attachment — a detach takes it
//! away and an attach puts it back, which is what makes the reports above change with the
//! state rather than restate a constant.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the case
//! the user's name is spelled in, the path prefix the listing narrows to, which reader the
//! attachment is read through, and whether the attachment is in place or has been removed.
//! The awsQuery harness (router, call, element, elements) is the one
//! `tests/all/user_lifecycle.rs` owns, so every suite in this crate builds and reads a
//! request the same way.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, router};

/// The name the account holds its own administrator user under: the IAM user the published
/// long-term credential belongs to, stated by the one contract this emulator's services
/// read it from.
pub(crate) fn administrator_user_name() -> &'static str {
    ::service_common::caller_principal::AMBIENT_USER_NAME
}

/// The ARN of the AWS-managed policy that user carries.
///
/// SOURCE: `state::AWS_MANAGED_POLICIES`, resolved by the friendly name AWS publishes the
/// full-administrative-access policy under, so the expectation is the catalog's own entry
/// rather than an ARN written out here — and the suites that enumerate what the account
/// USES name the same attachment (`tests/all/account_authorization_details.rs`,
/// `tests/all/policy_listing.rs`, `tests/all/aws_managed_policy_catalog.rs`).
pub(crate) fn administrator_policy_arn() -> String {
    state::aws_managed_policy_named(state::ADMINISTRATOR_ACCESS_POLICY_NAME)
        .expect("the catalog carries the administrator policy")
        .arn()
}

/// One `ListAttachedUserPolicies` call, with any filtering members a row exercises.
async fn list(
    router: &MultiServiceRouter,
    user_name: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut params = vec![("UserName", user_name)];
    params.extend_from_slice(extra);
    call(router, "ListAttachedUserPolicies", &params).await
}

/// The `(PolicyName, PolicyArn)` pairs a listing reports, in document order.
fn reported(body: &str) -> Vec<(String, String)> {
    let names = elements(body, "PolicyName");
    let arns = elements(body, "PolicyArn");
    assert_eq!(
        names.len(),
        arns.len(),
        "every AttachedPolicy must carry both members: {body}"
    );
    names.into_iter().zip(arns).collect()
}

/// The one attachment the account's administrator starts out carrying, as a listing must
/// report it: the friendly name the ARN ends in, beside that ARN.
fn expected_attachment() -> Vec<(String, String)> {
    let arn = administrator_policy_arn();
    vec![(
        state::ADMINISTRATOR_ACCESS_POLICY_NAME.to_string(),
        arn,
    )]
}

/// RULE (the listing): the account's own administrator user carries the AWS-managed
/// administrator policy before any request is made, reported under the friendly name its
/// ARN ends in — whatever case the request spells the user's name in, since IAM entity
/// names "are not distinguished by case".
#[tokio::test]
async fn the_accounts_administrator_user_carries_the_administrator_policy() {
    let router = router();
    let held = administrator_user_name();

    // Rows: the name as the account holds it, upper-cased and lower-cased — the three
    // spellings a client can address one IAM name by.
    for case in [
        held.to_string(),
        held.to_ascii_uppercase(),
        held.to_ascii_lowercase(),
    ] {
        let (status, body) = list(&router, &case, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        let expected = expected_attachment();
        assert_eq!(
            reported(&body),
            expected,
            "case {case:?}: expected exactly the administrator attachment {expected:?}, got \
             {:?}",
            reported(&body)
        );
        assert_eq!(
            element(&body, "IsTruncated"),
            "false",
            "case {case:?}: one attachment fits one page: {body}"
        );
    }
}

/// RULE (the listing's path filter): the attachment is reported only while the prefix the
/// request names is a prefix of the attached policy's own path — "if there are no policies
/// attached … (or none that match the specified path prefix), the operation returns an
/// empty list".
#[tokio::test]
async fn the_administrator_attachment_answers_the_path_prefix_it_is_filed_under() {
    let router = router();
    let held = administrator_user_name();
    let arn = administrator_policy_arn();
    let path = arn
        .split_once(":policy/")
        .map(|(_, resource)| resource)
        .expect("a managed policy ARN carries a policy resource");
    assert!(
        !path.contains('/'),
        "the administrator policy is published at the account root, got {arn:?}"
    );

    // Rows: the prefix every policy matches, and two the catalog files OTHER policies
    // under, so a row that must report nothing differs from a row that must report the
    // attachment by the prefix alone.
    for (case, prefix, expected) in [
        ("the account root", "/", expected_attachment()),
        ("a service-role prefix", "/service-role/", Vec::new()),
        ("a job-function prefix", "/job-function/", Vec::new()),
    ] {
        let (status, body) = list(&router, held, &[("PathPrefix", prefix)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        assert_eq!(
            reported(&body),
            expected,
            "case {case:?}: expected {expected:?} under {prefix:?}, got {:?}",
            reported(&body)
        );
    }
}

/// RULE (every reader): the attachment is ACCOUNT STATE, so each reader of the account's
/// attachments answers from it — the user's own listing, the account-wide authorization
/// snapshot, the identities related to that policy, and the number of entities attached to
/// it.
#[tokio::test]
async fn every_reader_of_the_accounts_attachments_reports_the_administrator_attachment() {
    let router = router();
    let held = administrator_user_name();
    let arn = administrator_policy_arn();

    let (status, body) = call(
        &router,
        "GetAccountAuthorizationDetails",
        &[("Filter.member.1", "User")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"GetAccountAuthorizationDetails\": expected 200, got {status}: {body}"
    );
    assert!(
        elements(&body, "PolicyArn").contains(&arn),
        "case \"GetAccountAuthorizationDetails\": expected the administrator attachment \
         {arn:?} among the reported attachments, got {:?}",
        elements(&body, "PolicyArn")
    );

    let (status, body) = call(
        &router,
        "ListEntitiesForPolicy",
        &[("PolicyArn", arn.as_str()), ("EntityFilter", "User")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"ListEntitiesForPolicy\": expected 200, got {status}: {body}"
    );
    assert_eq!(
        elements(&body, "UserName"),
        vec![held.to_string()],
        "case \"ListEntitiesForPolicy\": expected exactly the account's administrator user \
         to carry {arn:?}, got {body}"
    );

    let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
    assert_eq!(
        status, 200,
        "case \"GetPolicy\": expected 200, got {status}: {body}"
    );
    assert_eq!(
        element(&body, "AttachmentCount"),
        "1",
        "case \"GetPolicy\": expected the one entity that carries {arn:?}, got {body}"
    );
}

/// RULE (it is state, not a constant): the attachment is one `DetachUserPolicy` takes away
/// and `AttachUserPolicy` puts back, and every reader of it follows the state — so a
/// listing reports an empty list exactly while the attachment is gone, and the policy's
/// attachment count falls to none and rises again with it.
#[tokio::test]
async fn detaching_the_administrator_policy_is_reported_by_every_reader() {
    let router = router();
    let held = administrator_user_name();
    let arn = administrator_policy_arn();

    // Rows: the three states the attachment passes through, each read through both the
    // user's listing and the policy's own count.
    let (status, body) = call(
        &router,
        "DetachUserPolicy",
        &[("UserName", held), ("PolicyArn", arn.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"detached\": DetachUserPolicy must succeed, got {status}: {body}"
    );

    let (status, body) = list(&router, held, &[]).await;
    assert_eq!(
        status, 200,
        "case \"detached\": expected 200, got {status}: {body}"
    );
    assert_eq!(
        reported(&body),
        Vec::new(),
        "case \"detached\": a user carrying nothing lists an empty set, got {body}"
    );
    let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
    assert_eq!(
        status, 200,
        "case \"detached\": GetPolicy must succeed, got {status}: {body}"
    );
    assert_eq!(
        element(&body, "AttachmentCount"),
        "0",
        "case \"detached\": nothing carries {arn:?} any more, got {body}"
    );

    let (status, body) = call(
        &router,
        "AttachUserPolicy",
        &[("UserName", held), ("PolicyArn", arn.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"re-attached\": AttachUserPolicy must succeed, got {status}: {body}"
    );
    let (status, body) = list(&router, held, &[]).await;
    assert_eq!(
        status, 200,
        "case \"re-attached\": expected 200, got {status}: {body}"
    );
    let expected = expected_attachment();
    assert_eq!(
        reported(&body),
        expected,
        "case \"re-attached\": expected {expected:?}, got {:?}",
        reported(&body)
    );
    let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
    assert_eq!(
        status, 200,
        "case \"re-attached\": GetPolicy must succeed, got {status}: {body}"
    );
    assert_eq!(
        element(&body, "AttachmentCount"),
        "1",
        "case \"re-attached\": the user carries {arn:?} again, got {body}"
    );
}

/// RULE (the policy itself): what the account's administrator carries is the policy AWS
/// publishes for FULL administrative access — its document allows every action on every
/// resource — so the attachment the reads above report is the grant that matches what the
/// credential may do.
#[tokio::test]
async fn the_attached_policy_is_the_published_full_access_grant() {
    let router = router();
    let arn = administrator_policy_arn();

    let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
    assert_eq!(
        status, 200,
        "case \"GetPolicy\": expected 200, got {status}: {body}"
    );
    let version = element(&body, "DefaultVersionId");
    assert!(
        !version.is_empty(),
        "case \"GetPolicy\": the policy must report a default version: {body}"
    );

    let (status, body) = call(
        &router,
        "GetPolicyVersion",
        &[("PolicyArn", arn.as_str()), ("VersionId", version.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"GetPolicyVersion\": expected 200, got {status}: {body}"
    );
    // The document is reported URL-encoded, as every IAM policy document is, so the
    // assertion is made on the decoded text.
    let document = crate::user_lifecycle::document_element(&body, "Document");
    for required in ["\"Effect\":\"Allow\"", "\"Action\":\"*\"", "\"Resource\":\"*\""] {
        assert!(
            document.contains(required),
            "case {required:?}: the administrator policy must allow every action on every \
             resource, got {document}"
        );
    }
}
