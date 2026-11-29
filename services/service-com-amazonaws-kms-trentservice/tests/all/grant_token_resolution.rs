// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `GrantTokens` entry does to a request, driven over the
//! wire through the shared [`super::harness`].
//!
//! The rule under test: a grant token is an ADDITIONAL source of permission — "use a
//! grant token when your permission to call this operation comes from a new grant that
//! has not yet achieved eventual consistency"
//! (`smithy_query(query="doc",shape="CreateGrantResponse",member="GrantToken")`) — so a
//! token this endpoint can resolve to no grant it holds (one minted elsewhere, or one
//! whose grant has been retired or revoked) carries no permission and takes none away:
//! the request is judged by the authorities already in force, exactly as a request
//! carrying no token at all is. What `InvalidGrantTokenException` reports is a value that
//! is not a grant token at all — one outside the base64 alphabet a grant token is written
//! in.
//!
//! The rows span what the rule generalises over: the FORM of the value (both base64
//! alphabets, padded and not, short and long), how many of them one request carries (up
//! to the modelled `@length(0..10)` ceiling), whether the token ever named a grant, and
//! the operation that carries it — one of each shape in this service: sealing,
//! opening, data-key generation, signing, a public-key report and a grant management
//! call.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    b64, call, create_key, error_code, error_message, ok, principal, refused, router, text, REGION,
};

/// The whole of the message KMS words this refusal with
/// (`smithy_query(query="doc",shape="InvalidGrantTokenException")`).
const INVALID_TOKEN_MESSAGE: &str = "The specified grant token is not valid.";

/// Values that HAVE the form of a grant token — a base64-encoded string, in either the
/// standard or the URL-safe alphabet, padded or not — and that this endpoint minted no
/// grant for. Every one of them is a grant token as far as a reader can tell; none of
/// them names a grant here.
fn tokens_naming_no_grant() -> Vec<(&'static str, String)> {
    vec![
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
        // A token the length of the ones AWS issues, which is far longer than anything
        // this endpoint mints.
        ("a long opaque token", "AQpA".to_string() + &"a".repeat(400)),
    ]
}

/// Values that are NOT grant tokens: each carries a character no base64 encoding has.
fn values_that_are_not_tokens() -> Vec<(&'static str, String)> {
    vec![
        ("a value carrying a space", "not a token".to_string()),
        (
            "a value carrying a hyphenated phrase and spaces",
            "not a grant token".to_string(),
        ),
        ("a value carrying punctuation", "token!".to_string()),
        ("a value carrying braces", "{token}".to_string()),
        ("a value that is not ASCII", "tøken".to_string()),
    ]
}

/// A symmetric encryption key, an asymmetric signing key, a ciphertext of the first and
/// a message for the second — everything the rows below carry a token on.
struct Subjects {
    symmetric_key_id: String,
    symmetric_key_arn: String,
    signing_key_id: String,
    ciphertext: String,
    message: String,
}

/// Create the keys and the ciphertext the tables run over.
async fn subjects(router: &MultiServiceRouter) -> Subjects {
    let symmetric = create_key(router, &json!({"Description": "grant tokens"})).await;
    let symmetric_key_id = text("setup", &symmetric, "KeyId");
    let symmetric_key_arn = text("setup", &symmetric, "Arn");
    let signing = create_key(
        router,
        &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
    )
    .await;
    let signing_key_id = text("setup", &signing, "KeyId");
    let message = b64(b"a message to sign");
    let sealed = ok(
        router,
        "Encrypt",
        &json!({"KeyId": symmetric_key_id, "Plaintext": b64(b"a plaintext")}),
    )
    .await;
    let ciphertext = text("setup", &sealed, "CiphertextBlob");
    Subjects {
        symmetric_key_id,
        symmetric_key_arn,
        signing_key_id,
        ciphertext,
        message,
    }
}

/// One request per shape of operation that takes `GrantTokens`, carrying `tokens`.
fn requests(subjects: &Subjects, tokens: &[String]) -> Vec<(&'static str, Value)> {
    let tokens = json!(tokens);
    vec![
        (
            "Encrypt",
            json!({"KeyId": subjects.symmetric_key_id, "Plaintext": b64(b"a plaintext"),
                   "GrantTokens": tokens}),
        ),
        (
            "Decrypt",
            json!({"CiphertextBlob": subjects.ciphertext, "KeyId": subjects.symmetric_key_id,
                   "GrantTokens": tokens}),
        ),
        (
            "GenerateDataKey",
            json!({"KeyId": subjects.symmetric_key_id, "KeySpec": "AES_256",
                   "GrantTokens": tokens}),
        ),
        (
            "Sign",
            json!({"KeyId": subjects.signing_key_id, "Message": subjects.message,
                   "SigningAlgorithm": "ECDSA_SHA_256", "GrantTokens": tokens}),
        ),
        (
            "GetPublicKey",
            json!({"KeyId": subjects.signing_key_id, "GrantTokens": tokens}),
        ),
        (
            "CreateGrant",
            json!({"KeyId": subjects.symmetric_key_id,
                   "GranteePrincipal": principal("role/Tokens"),
                   "Operations": ["Decrypt"], "GrantTokens": tokens}),
        ),
    ]
}

/// Rule: a grant token this endpoint resolves to no grant it holds leaves the request to
/// the authorities already in force, so a caller the key policy allows is served exactly
/// as it is without the token.
#[tokio::test]
async fn a_token_naming_no_grant_takes_no_permission_away() {
    let router = router();
    let subjects = subjects(&router).await;

    for (described, token) in tokens_naming_no_grant() {
        for (operation, request) in requests(&subjects, std::slice::from_ref(&token)) {
            let case = format!("{operation} carrying {described}");
            let (status, payload) = call(&router, REGION, operation, &request).await;
            assert_eq!(
                status, 200,
                "case {case}: expected the request to be served, got {status} with {payload}"
            );
        }
    }

    // The modelled ceiling of the list (`GrantTokenList`, `@length(0..10)`): ten tokens
    // naming no grant are ten times nothing, not a refusal.
    let ten: Vec<String> = tokens_naming_no_grant()
        .into_iter()
        .map(|(_, token)| token)
        .cycle()
        .take(10)
        .collect();
    for (operation, request) in requests(&subjects, &ten) {
        let case = format!("{operation} carrying ten tokens naming no grant");
        let (status, payload) = call(&router, REGION, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the request to be served, got {status} with {payload}"
        );
    }
}

/// Rule, continued: a value that is not a grant token at all is refused as the invalid
/// token it is, by every operation that takes one, with the one sentence KMS words that
/// refusal with.
#[tokio::test]
async fn a_value_that_is_not_a_grant_token_is_refused_as_one() {
    let router = router();
    let subjects = subjects(&router).await;

    for (described, value) in values_that_are_not_tokens() {
        for (operation, request) in requests(&subjects, std::slice::from_ref(&value)) {
            let case = format!("{operation} carrying {described}");
            let (status, payload) = call(&router, REGION, operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case}: expected HTTP 400, got {status} with {payload}"
            );
            assert_eq!(
                error_code(&payload),
                "InvalidGrantTokenException",
                "case {case}: expected the invalid-token refusal, got {payload}"
            );
            assert_eq!(
                error_message(&payload),
                INVALID_TOKEN_MESSAGE,
                "case {case}: expected the fixed refusal text, got {payload}"
            );
        }
    }

    // One value that is not a token refuses the request whatever it travels beside: the
    // list is judged entry by entry.
    let beside = vec!["7465".to_string(), "not a token".to_string()];
    let (status, payload) = call(
        &router,
        REGION,
        "Encrypt",
        &json!({"KeyId": subjects.symmetric_key_arn, "Plaintext": b64(b"a plaintext"),
                "GrantTokens": beside}),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload).as_str()),
        (400, "InvalidGrantTokenException"),
        "case a token beside a value that is not one: expected the invalid-token refusal, \
         got {status} with {payload}"
    );
}

/// Rule, continued: a token whose grant this endpoint DOES hold is resolved to that
/// grant, so it is a source of permission while the grant lives — and once the grant is
/// gone the same token names nothing and the request is served by the key policy alone.
#[tokio::test]
async fn a_token_is_resolved_to_its_grant_while_the_grant_is_held() {
    let router = router();
    let subjects = subjects(&router).await;

    let created = ok(
        &router,
        "CreateGrant",
        &json!({
            "KeyId": subjects.symmetric_key_id,
            "GranteePrincipal": principal("role/Tokens"),
            "Operations": ["Encrypt"],
        }),
    )
    .await;
    let grant_id = text("setup", &created, "GrantId");
    let token = text("setup", &created, "GrantToken");

    let request = json!({"KeyId": subjects.symmetric_key_id, "Plaintext": b64(b"a plaintext"),
                         "GrantTokens": [token]});
    let sealed = ok(&router, "Encrypt", &request).await;
    assert!(
        sealed["CiphertextBlob"].is_string(),
        "case a token naming a held grant: expected the request to be served, got {sealed}"
    );

    // Revoking the grant leaves the token naming nothing: it carries no permission, and
    // it withholds none either.
    ok(
        &router,
        "RevokeGrant",
        &json!({"KeyId": subjects.symmetric_key_id, "GrantId": grant_id}),
    )
    .await;
    let after = ok(&router, "Encrypt", &request).await;
    assert!(
        after["CiphertextBlob"].is_string(),
        "case a token whose grant was revoked: expected the request to be served, got {after}"
    );
}

/// Rule, continued: `RetireGrant` identifies the grant to retire BY the token, so a
/// token naming no grant carries no permission to retire one — an authorization failure
/// — while a value that is not a token at all is the invalid token the refusal names.
#[tokio::test]
async fn retire_grant_tells_an_unresolvable_token_from_a_value_that_is_not_one() {
    let router = router();

    for (described, token) in tokens_naming_no_grant() {
        let (status, code, _message) = refused(
            &router,
            REGION,
            "RetireGrant",
            &json!({"GrantToken": token}),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "AccessDeniedException"),
            "case RetireGrant carrying {described}: a token naming no grant carries no \
             permission to retire one, got {status} {code}"
        );
    }

    for (described, value) in values_that_are_not_tokens() {
        let (status, code, message) = refused(
            &router,
            REGION,
            "RetireGrant",
            &json!({"GrantToken": value}),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidGrantTokenException"),
            "case RetireGrant carrying {described}: expected the invalid-token refusal, got \
             {status} {code}"
        );
        assert_eq!(
            message, INVALID_TOKEN_MESSAGE,
            "case RetireGrant carrying {described}: expected the fixed refusal text"
        );
    }
}
