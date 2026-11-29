// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for how `RetireGrant` refuses a grant TOKEN it cannot resolve,
//! driven over the wire through the shared [`super::harness`].
//!
//! The rule under test: in `RetireGrant` the grant token IS the identifier of the grant
//! to act on ("to identify the grant to retire, use a grant token, or both the grant ID
//! and a key identifier", `smithy_query(query="doc",shape="RetireGrant")`), so a token
//! this endpoint cannot turn into a grant it holds identifies none — and what the request
//! got wrong is then the token itself, which "is not valid"
//! (`InvalidGrantTokenException`, HTTP 400,
//! `smithy_query(query="doc",shape="InvalidGrantTokenException")`). That is a different
//! answer from the authorization failure a `GrantId` and key ARN naming no held grant
//! meet, which discloses nothing about the grant: a caller retiring by token can tell
//! "this token is stale — mint a new grant, or fall back to GrantId and KeyId" from "this
//! principal may not retire grants".
//!
//! The assertions are made over a TABLE whose rows differ along what the rule generalises
//! over: WHY the token names no grant here (never issued by this endpoint, issued for a
//! grant since retired, issued for a grant since revoked, issued in another Region), the
//! FORM of the value (both base64 alphabets, padded and unpadded, from four characters up
//! to the modelled `@length(1..8192)` ceiling, and values outside the alphabet
//! altogether), and whether the request carries `DryRun`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    assert_empty, call, error_code, error_message, ok, ok_in, principal, refused, router, text,
    REGION,
};

/// The operation under test.
const OPERATION: &str = "RetireGrant";

/// The whole of the message KMS words this refusal with
/// (`smithy_query(query="doc",shape="InvalidGrantTokenException")`).
const INVALID_TOKEN_MESSAGE: &str = "The specified grant token is not valid.";

/// The modelled ceiling of a `GrantTokenType`
/// (`smithy_query(query="shape",shape="GrantTokenType")`: `@length(1..8192)`), so a row
/// can carry the longest token the member accepts.
const MAX_GRANT_TOKEN_LEN: usize = 8192;

/// A second Region, so a row can present a token this endpoint never issued because it
/// belongs to another one.
const OTHER_REGION: &str = "us-west-2";

/// A key and a grant on it, in `region`: the key ARN, the grant id and the grant token
/// `CreateGrant` minted.
async fn key_with_grant(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
) -> (String, String, String) {
    let created = ok_in(router, region, "CreateKey", &json!({"Description": case})).await;
    let key_id = text(case, &created["KeyMetadata"], "KeyId");
    let key_arn = text(case, &created["KeyMetadata"], "Arn");
    let grant = ok_in(
        router,
        region,
        "CreateGrant",
        &json!({
            "KeyId": key_id,
            "GranteePrincipal": principal("role/Grantee"),
            "Operations": ["Encrypt", "RetireGrant"],
        }),
    )
    .await;
    (
        key_arn,
        text(case, &grant, "GrantId"),
        text(case, &grant, "GrantToken"),
    )
}

/// Values that are shaped like a grant token — base64, in either alphabet, padded or not
/// — and that this endpoint issued no grant for.
fn tokens_this_endpoint_never_issued() -> Vec<(&'static str, String)> {
    vec![
        ("four standard base64 characters", "7465".to_string()),
        (
            "a padded standard base64 value",
            "AQpAZ3JhbnQvc29tZXdoZXJlLWVsc2U=".to_string(),
        ),
        (
            "a standard base64 value carrying + and /",
            "AQpA+aGraW50/c29tZXdoZXJl=".to_string(),
        ),
        (
            "a URL-safe base64 value carrying - and _",
            "AQpA-aGraW50_c29tZXdoZXJl".to_string(),
        ),
        (
            "the longest token the modelled length allows",
            "A".repeat(MAX_GRANT_TOKEN_LEN),
        ),
        // Values outside the base64 alphabet: not a grant token in form either, and the
        // same answer, because the rule is about the token identifying no grant.
        ("a value carrying a space", "not a token".to_string()),
        ("a value carrying punctuation", "token!".to_string()),
        ("a value that is not ASCII", "tøken".to_string()),
        ("a single character", "x".to_string()),
    ]
}

/// Assert `request` is refused as an invalid grant token.
async fn assert_invalid_token(router: &MultiServiceRouter, case: &str, request: &Value) {
    let (status, code, message) = refused(router, REGION, OPERATION, request).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidGrantTokenException"),
        "case {case}: a token identifying no grant must be refused as an invalid grant \
         token, got {status} {code}"
    );
    assert_eq!(
        message, INVALID_TOKEN_MESSAGE,
        "case {case}: expected the fixed refusal text, got {message:?}"
    );
}

/// Rule: a `GrantToken` this endpoint cannot resolve to a grant it holds is refused as an
/// invalid grant token, whatever the value looks like and whatever became of the grant.
#[tokio::test]
async fn a_token_that_resolves_to_no_grant_is_refused_as_an_invalid_token() {
    let router = router();

    // A token this endpoint DID issue, for a grant that has since been retired by its
    // grant id — the token is well formed and was real, and now names nothing.
    let (retired_key_arn, retired_id, retired_token) =
        key_with_grant(&router, "retired", REGION).await;
    let answer = ok(
        &router,
        OPERATION,
        &json!({"KeyId": retired_key_arn, "GrantId": retired_id}),
    )
    .await;
    assert_empty("setup", OPERATION, &answer);

    // The same by another route: a grant the key owner REVOKED.
    let (revoked_key_arn, revoked_id, revoked_token) =
        key_with_grant(&router, "revoked", REGION).await;
    ok(
        &router,
        "RevokeGrant",
        &json!({"KeyId": revoked_key_arn, "GrantId": revoked_id}),
    )
    .await;

    // And a token of a grant that is held — at ANOTHER Region's endpoint, which holds
    // its own keys and its own grants, so this endpoint resolves it to nothing.
    let (_, _, other_region_token) = key_with_grant(&router, "other region", OTHER_REGION).await;

    let mut rows = tokens_this_endpoint_never_issued();
    rows.push(("the token of a grant since retired", retired_token));
    rows.push(("the token of a grant since revoked", revoked_token));
    rows.push((
        "the token of a grant held at another Region's endpoint",
        other_region_token,
    ));

    for (case, token) in rows {
        assert_invalid_token(&router, case, &json!({"GrantToken": token})).await;

        // The token is judged before `DryRun` is answered, so a dry run of the same
        // request reports the same refusal rather than the dry-run one.
        let dry_run = format!("{case}, as a dry run");
        assert_invalid_token(
            &router,
            &dry_run,
            &json!({"GrantToken": token, "DryRun": true}),
        )
        .await;
    }
}

/// Rule, continued: the invalid-token answer is the TOKEN's. A `GrantId` and key ARN that
/// name no held grant are still met with the authorization failure that discloses nothing
/// about the grant, and a token that DOES resolve still retires its grant.
#[tokio::test]
async fn the_invalid_token_answer_belongs_to_the_token_alone() {
    let router = router();
    let (key_arn, grant_id, grant_token) = key_with_grant(&router, "by id", REGION).await;

    // A grant id of the right form that names no grant of this key: an authorization
    // failure, naming the caller and the action and nothing about the grant.
    let (status, payload) = call(
        &router,
        REGION,
        OPERATION,
        &json!({"KeyId": key_arn, "GrantId": "0".repeat(64)}),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload).as_str()),
        (400, "AccessDeniedException"),
        "case a grant id naming no held grant: expected the authorization failure, got \
         {status} with {payload}"
    );
    assert!(
        !error_message(&payload).contains("grant token"),
        "case a grant id naming no held grant: the refusal must not report the token, got \
         {payload}"
    );

    // The token of a grant this endpoint HOLDS retires it, and only then does the same
    // token name nothing.
    let answer = ok(&router, OPERATION, &json!({"GrantToken": grant_token})).await;
    assert_empty("a token naming a held grant", OPERATION, &answer);
    let listed = ok(&router, "ListGrants", &json!({"KeyId": key_arn})).await;
    assert_eq!(
        listed["Grants"].as_array().map(Vec::len),
        Some(0),
        "case a token naming a held grant: the grant must be gone, got {listed}"
    );
    assert_invalid_token(
        &router,
        "the same token once its grant is retired",
        &json!({"GrantToken": grant_token}),
    )
    .await;

    // The grant is gone, so retiring it again BY ITS ID still meets the authorization
    // failure: the two identifiers keep their own answers.
    let (status, payload) = call(
        &router,
        REGION,
        OPERATION,
        &json!({"KeyId": key_arn, "GrantId": grant_id}),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload).as_str()),
        (400, "AccessDeniedException"),
        "case the retired grant by its id: expected the authorization failure, got {status} \
         with {payload}"
    );
}
