// SPDX-License-Identifier: CC0-1.0

//! The role's own QUOTA on the trust policy it may carry, end to end over the awsQuery wire.
//!
//! A trust policy is bounded far below what `policyDocumentType` admits
//! (`@length 1..131072`, `smithy_query(query="shape",shape="policyDocumentType")`): AWS's "IAM
//! and STS character quotas" page gives "Role trust policy length: 2,048 characters", measured
//! the way every policy-size quota of this service is — the document's characters EXCEPT
//! whitespace, because IAM "doesn't count whitespace when calculating the size of a policy
//! against this limitation". A document at the quota is stored; one past it is refused with the
//! modelled `LimitExceededException` (awsQuery code `LimitExceeded`, HTTP 409
//! — `smithy_query(query="operation",operation="CreateRole")`), whose message names the quota
//! that fired and nothing of the role or the document, and nothing is written: the account holds
//! no new role, and a role whose update was refused keeps the document it already had.
//!
//! The rule is about the MEMBER, so it holds for both operations that take a trust policy from a
//! caller — `CreateRole` and `UpdateAssumeRolePolicy`.
//!
//! Each suite is a TABLE whose rows are the published bound, each side of it and one far past
//! it, in documents that differ in how the characters are spent (one long statement id, many
//! statements) and in how much whitespace they carry — the knob the measure is defined to
//! ignore. Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does; the awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns.

use crate::user_lifecycle::{call, document_element, element, error_code, router};

/// The quota the rows are built around: "Role trust policy length: 2,048 characters" (AWS's
/// "IAM and STS character quotas").
const TRUST_POLICY_CHARACTERS: usize = 2_048;

/// The message IAM refuses a trust policy past the quota with: the fixed text and the quota.
fn quota_message() -> String {
    format!("Cannot exceed quota for ACLSizePerRole: {TRUST_POLICY_CHARACTERS}")
}

/// A trust policy whose NON-WHITESPACE character count is exactly `characters`, built by padding
/// a statement id — so a row states the size it is about rather than a document whose size has
/// to be guessed at.
///
/// `spacing` is written after each `:` and `,` outside the padding, which the measure ignores:
/// a row that carries it is the same size as the row that does not.
fn trust_policy_of(characters: usize, spacing: &str) -> String {
    let document = |pad: usize| {
        format!(
            "{{\"Version\":{spacing}\"2012-10-17\",{spacing}\"Statement\":{spacing}\
             [{{\"Sid\":{spacing}\"{}\",{spacing}\"Effect\":{spacing}\"Allow\",{spacing}\
             \"Principal\":{spacing}{{\"Service\":{spacing}\"ec2.amazonaws.com\"}},{spacing}\
             \"Action\":{spacing}\"sts:AssumeRole\"}}]}}",
            "a".repeat(pad)
        )
    };
    let empty = measured(&document(0));
    assert!(
        characters >= empty,
        "a trust policy of {characters} characters is shorter than the shortest this builds \
         ({empty})"
    );
    let built = document(characters - empty);
    let actual = measured(&built);
    assert_eq!(
        actual, characters,
        "the built document must measure {characters} characters, got {actual}"
    );
    built
}

/// What the quota measures: the document's characters except whitespace.
fn measured(document: &str) -> usize {
    document.chars().filter(|c| !c.is_whitespace()).count()
}

/// One row: what a failing assertion calls it, the document, the text the account HOLDS for it
/// when the quota admits it, and whether it does.
///
/// The held text is the document with the whitespace between its JSON tokens dropped — the rows
/// are written with their elements already in the order a held policy states them
/// (`crate::trust_policy_element_order` drives THAT half of the rendering), so the spaced row and
/// the compact one of the same size are held as one text.
fn rows() -> Vec<(String, String, String, bool)> {
    vec![
        (
            "a short document, far inside the quota".to_string(),
            trust_policy_of(200, ""),
            trust_policy_of(200, ""),
            true,
        ),
        (
            "one character under the quota".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS - 1, ""),
            trust_policy_of(TRUST_POLICY_CHARACTERS - 1, ""),
            true,
        ),
        (
            "exactly at the quota".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS, ""),
            trust_policy_of(TRUST_POLICY_CHARACTERS, ""),
            true,
        ),
        (
            "at the quota, with the whitespace the measure ignores".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS, " "),
            trust_policy_of(TRUST_POLICY_CHARACTERS, ""),
            true,
        ),
        (
            "one character past the quota".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS + 1, ""),
            String::new(),
            false,
        ),
        (
            "one character past the quota, spaced".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS + 1, " "),
            String::new(),
            false,
        ),
        (
            "far past the quota".to_string(),
            trust_policy_of(TRUST_POLICY_CHARACTERS * 4, ""),
            String::new(),
            false,
        ),
    ]
}

/// RULE: `CreateRole` stores a trust policy up to the role's trust-policy quota and refuses one
/// past it with `LimitExceeded`, naming the quota — and the refused role is not created.
#[tokio::test]
async fn a_create_takes_a_trust_policy_up_to_the_quota_and_refuses_one_past_it() {
    let router = router();
    for (index, (case, document, held, admitted)) in rows().iter().enumerate() {
        let role = format!("QuotaCreate{index}");
        let (status, body) = call(
            &router,
            "CreateRole",
            &[
                ("RoleName", &role),
                ("AssumeRolePolicyDocument", document),
            ],
        )
        .await;
        if *admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the role to be created, got {status}: {body}"
            );
            let created = document_element(&body, "AssumeRolePolicyDocument");
            assert_eq!(
                &created, document,
                "case {case:?}: expected the create to restate the submitted document, got \
                 {created:?}"
            );
            let (status, read) = call(&router, "GetRole", &[("RoleName", &role)]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the role to be reported, got {status}: {read}"
            );
            let reported = document_element(&read, "AssumeRolePolicyDocument");
            assert_eq!(
                &reported, held,
                "case {case:?}: expected the held document {held:?}, got {reported:?}"
            );
            continue;
        }

        assert_eq!(
            status, 409,
            "case {case:?}: expected the quota refusal, got {status}: {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "LimitExceeded",
            "case {case:?}: expected the LimitExceeded code, got {code:?}: {body}"
        );
        let message = element(&body, "Message");
        assert_eq!(
            message,
            quota_message(),
            "case {case:?}: expected {:?}, got {message:?}",
            quota_message()
        );

        // Nothing was created: the name the refused request used names no role.
        let (status, read) = call(&router, "GetRole", &[("RoleName", &role)]).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the refused role to be absent, got {status}: {read}"
        );
    }
}

/// RULE: the other writer of the member is bounded by the same quota, and a refused update
/// leaves the role carrying the document it already held.
#[tokio::test]
async fn an_update_takes_a_trust_policy_up_to_the_quota_and_refuses_one_past_it() {
    let router = router();
    let role = "QuotaUpdate";
    let fixture = trust_policy_of(200, "");
    let (status, body) = call(
        &router,
        "CreateRole",
        &[("RoleName", role), ("AssumeRolePolicyDocument", &fixture)],
    )
    .await;
    assert_eq!(status, 200, "the fixture create must succeed: {body}");
    let (_, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
    let before = document_element(&read, "AssumeRolePolicyDocument");

    for (case, document, held, admitted) in rows() {
        let (status, body) = call(
            &router,
            "UpdateAssumeRolePolicy",
            &[("RoleName", role), ("PolicyDocument", &document)],
        )
        .await;
        if admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to succeed, got {status}: {body}"
            );
            let (_, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
            let reported = document_element(&read, "AssumeRolePolicyDocument");
            assert_eq!(
                reported, held,
                "case {case:?}: expected the held document {held:?}, got {reported:?}"
            );
            // Put the fixture document back, so the refused rows below are taken against it.
            let (status, body) = call(
                &router,
                "UpdateAssumeRolePolicy",
                &[("RoleName", role), ("PolicyDocument", &fixture)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: restoring the fixture document must succeed, got {status}: {body}"
            );
            continue;
        }

        assert_eq!(
            status, 409,
            "case {case:?}: expected the quota refusal, got {status}: {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "LimitExceeded",
            "case {case:?}: expected the LimitExceeded code, got {code:?}: {body}"
        );
        let message = element(&body, "Message");
        assert_eq!(
            message,
            quota_message(),
            "case {case:?}: expected {:?}, got {message:?}",
            quota_message()
        );

        let (_, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
        let after = document_element(&read, "AssumeRolePolicyDocument");
        assert_eq!(
            after, before,
            "case {case:?}: a refused update must leave the held document, got {after:?}"
        );
    }
}
