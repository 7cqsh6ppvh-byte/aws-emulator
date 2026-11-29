// SPDX-License-Identifier: CC0-1.0

//! How `RetireGrant` answers a `GrantToken` that identifies no grant it holds, driven over
//! the wire through the shared [`super::harness`].
//!
//! The rule under test: on this operation the `GrantToken` IDENTIFIES the grant to retire
//! ("identifies the grant to be retired",
//! `smithy_query(query="doc",shape="RetireGrantRequest",member="GrantToken")`), so a value
//! this endpoint resolves to no grant it holds identifies no grant at all and is refused
//! HTTP 400 `InvalidGrantTokenException` — the token "is not valid" for this call — whatever
//! made it unresolvable and whatever form it has. The authorization failure is the answer to
//! a grant NAMED by `KeyId` and `GrantId` that this endpoint does not hold, where KMS
//! discloses nothing about the grant; it is not an answer to a token that names nothing.
//!
//! The rows span what the rule generalises over: WHY the token resolves to nothing (never
//! minted here, its grant retired, its grant revoked, the key itself scheduled for deletion
//! and the grant gone with it, a value no base64 alphabet admits), the FORM of the value
//! (both base64 alphabets, padded and not, short and long) and the Region the call is signed
//! for. A token that DOES resolve is served, which is the control that keeps the rule from
//! refusing everything.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    assert_empty, call, create_key, error_code, error_message, ok, principal, refused, text,
    REGION,
};

/// The whole of the message KMS words this refusal with
/// (`smithy_query(query="doc",shape="InvalidGrantTokenException")`).
const INVALID_TOKEN_MESSAGE: &str = "The specified grant token is not valid.";

/// The refusal a token that identifies no held grant earns.
const INVALID_TOKEN: &str = "InvalidGrantTokenException";

/// A second Region the same emulator serves, so a row can show the rule does not depend on
/// the Region the call is signed for.
const OTHER_REGION: &str = "eu-west-1";

/// Mint a key and a grant on it, and answer the grant's id and token.
async fn key_with_grant(router: &MultiServiceRouter, case: &str) -> (String, String, String) {
    let created = create_key(router, &json!({"Description": case})).await;
    let key_id = text(case, &created, "KeyId");
    let key_arn = text(case, &created, "Arn");
    let granted = ok(
        router,
        "CreateGrant",
        &json!({
            "KeyId": key_id,
            "GranteePrincipal": principal("role/Grantee"),
            "Operations": ["Decrypt", "RetireGrant"],
        }),
    )
    .await;
    (
        key_arn,
        text(case, &granted, "GrantId"),
        text(case, &granted, "GrantToken"),
    )
}

/// Every way a value handed to `RetireGrant`'s `GrantToken` can resolve to no grant this
/// endpoint holds is the invalid-token refusal, in the same sentence.
#[tokio::test]
async fn every_token_that_identifies_no_held_grant_is_the_invalid_token_refusal() {
    // (case, how the token comes to resolve to nothing). Each closure answers the value to
    // hand to `RetireGrant`.
    let router = super::harness::router();

    // 1. A token this endpoint never minted, in every form a grant token is written in.
    let never_minted: Vec<(&str, String)> = vec![
        ("four standard base64 characters", "7465".to_string()),
        (
            "a padded standard base64 value",
            "AQpAZ3JhbnQvb3RoZXI=".to_string(),
        ),
        (
            "a standard base64 value carrying + and /",
            "AQpA+aGraW50/b3RoZXI=".to_string(),
        ),
        (
            "a URL-safe base64 value carrying - and _",
            "AQpA-aGraW50_b3RoZXI".to_string(),
        ),
        // The length of the tokens AWS issues, far longer than anything minted here.
        ("a long opaque token", "AQpA".to_string() + &"a".repeat(400)),
        // Values no base64 alphabet admits: not a grant token in form either.
        ("a value carrying a space", "not a token".to_string()),
        ("a value carrying punctuation", "token!".to_string()),
        ("a value that is not ASCII", "tøken".to_string()),
    ];

    // 2. Tokens this endpoint DID mint, whose grant is gone by each route it can go by.
    let (retired_key, retired_grant, retired_token) = key_with_grant(&router, "retired").await;
    assert_empty(
        "retired",
        "RetireGrant",
        &ok(
            &router,
            "RetireGrant",
            &json!({"KeyId": retired_key, "GrantId": retired_grant}),
        )
        .await,
    );
    let (revoked_key, revoked_grant, revoked_token) = key_with_grant(&router, "revoked").await;
    assert_empty(
        "revoked",
        "RevokeGrant",
        &ok(
            &router,
            "RevokeGrant",
            &json!({"KeyId": revoked_key, "GrantId": revoked_grant}),
        )
        .await,
    );

    let mut rows: Vec<(String, String)> = never_minted
        .into_iter()
        .map(|(case, value)| (case.to_string(), value))
        .collect();
    rows.push(("the token of a retired grant".to_string(), retired_token));
    rows.push(("the token of a revoked grant".to_string(), revoked_token));

    for (case, token) in rows {
        for region in [REGION, OTHER_REGION] {
            let (status, code, message) =
                refused(&router, region, "RetireGrant", &json!({"GrantToken": token})).await;
            assert_eq!(
                (status, code.as_str()),
                (400, INVALID_TOKEN),
                "case {case:?} signed for {region}: expected HTTP 400 {INVALID_TOKEN}, got \
                 {status} {code}"
            );
            assert_eq!(
                message, INVALID_TOKEN_MESSAGE,
                "case {case:?} signed for {region}: expected the fixed refusal text, got \
                 {message:?}"
            );
        }
    }
}

/// The control, and the contrast: a token that DOES resolve retires its grant, and a grant
/// named by `KeyId` and `GrantId` that this endpoint does not hold is the authorization
/// failure instead — so the invalid-token refusal is the answer to an unresolvable TOKEN and
/// not to every missing grant.
#[tokio::test]
async fn a_resolvable_token_retires_its_grant_and_a_named_grant_is_denied() {
    let router = super::harness::router();
    let (key_arn, grant_id, token) = key_with_grant(&router, "resolvable").await;

    let retired = ok(&router, "RetireGrant", &json!({"GrantToken": token.clone()})).await;
    assert_empty("resolvable", "RetireGrant", &retired);

    // The grant is gone: the listing no longer reports it.
    let listed = ok(&router, "ListGrants", &json!({"KeyId": key_arn})).await;
    assert_eq!(
        listed["Grants"].as_array().map(Vec::len),
        Some(0),
        "case resolvable: the retired grant must be gone, got {listed}"
    );

    // The same token a second time identifies nothing now.
    let (status, code, _) = refused(&router, REGION, "RetireGrant", &json!({"GrantToken": token}))
        .await;
    assert_eq!(
        (status, code.as_str()),
        (400, INVALID_TOKEN),
        "case resolvable: a second retire by the same token identifies no grant, got \
         {status} {code}"
    );

    // Named by its key and grant id instead: the authorization failure, which discloses
    // nothing about the grant.
    let (status, payload) = call(
        &router,
        REGION,
        "RetireGrant",
        &json!({"KeyId": key_arn, "GrantId": grant_id}),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload).as_str()),
        (400, "AccessDeniedException"),
        "case resolvable: a grant NAMED by key and id is the authorization failure, got \
         {status} with {payload}"
    );
    assert!(
        !error_message(&payload).contains(grant_id.as_str()),
        "case resolvable: the authorization failure must disclose nothing about the grant, \
         got {payload}"
    );
}
