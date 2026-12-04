// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a grant token does to the authorities already in force,
//! driven over the wire through the shared [`super::harness`].
//!
//! The rule under test: a grant token is an ADDITIONAL source of permission and never a
//! restriction of the ones already in force — "use a grant token when your permission to
//! call this operation comes from a new grant that has not yet achieved eventual
//! consistency"
//! (`smithy_query(query="doc",shape="CreateGrantResponse",member="GrantToken")`). The
//! grants a request's tokens name are therefore judged BESIDE the key's own policy, the
//! calling principal's identity-based policies and the grants issued to that principal:
//! a caller one of those already allows is served exactly as it is without the token,
//! whatever the token's grant covers, while a caller none of them reaches is served only
//! when a grant in force does cover the request.
//!
//! The rows span what the rule generalises over: the operation carrying the token (every
//! shape of cryptographic call in this service — sealing, opening, data-key generation,
//! data-key-pair generation, re-wrapping, signing, verifying, MAC generation and MAC
//! verification), WHY the token's grant does not cover the request (it covers another
//! operation, it is on another key, its encryption-context constraint is unmet, it was
//! revoked, it names no grant at all), and how many tokens one request carries.
//!
//! What a value that is not a grant token at all answers is
//! [`super::grant_token_resolution`]'s rule; what a grant carries when it is the ONLY
//! authority is asserted below over the same operations, with an IAM user carrying no
//! policy as the caller.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    b64, call, call_as, create_key, error_code, error_message, iam_user, ok, principal,
    refused_as, router_with_identity_services, text, REGION,
};

/// The keys, the ciphertexts and the material every row below carries a token on.
struct Subjects {
    /// A symmetric encryption key, by key id.
    symmetric: String,
    /// A second symmetric encryption key: the destination of the `ReEncrypt` row, and the
    /// key a grant "on another key" is created on.
    other_symmetric: String,
    /// An HMAC key (`HMAC_256`), by key id.
    hmac: String,
    /// An elliptic-curve signing key (`ECC_NIST_P256`), by key id.
    signing: String,
    /// A ciphertext of [`Subjects::symmetric`].
    ciphertext: String,
    /// A message, as both the signing and the MAC rows carry one.
    message: String,
    /// The MAC of [`Subjects::message`] under [`Subjects::hmac`].
    mac: String,
    /// The signature of [`Subjects::message`] under [`Subjects::signing`].
    signature: String,
}

/// The MAC algorithm the HMAC rows ask for, which `HMAC_256` key material supports.
const MAC_ALGORITHM: &str = "HMAC_SHA_256";

/// The signing algorithm the `ECC_NIST_P256` rows ask for.
const SIGNING_ALGORITHM: &str = "ECDSA_SHA_256";

/// Create the keys and the material the tables run over, as the caller the key policies
/// allow — the account's own credential, which every default key policy reaches.
async fn subjects(router: &MultiServiceRouter) -> Subjects {
    let key_id = |metadata: &Value| text("setup", metadata, "KeyId");
    let symmetric = key_id(&create_key(router, &json!({"Description": "tokens"})).await);
    let other_symmetric = key_id(&create_key(router, &json!({"Description": "other"})).await);
    let hmac = key_id(
        &create_key(
            router,
            &json!({"KeySpec": "HMAC_256", "KeyUsage": "GENERATE_VERIFY_MAC"}),
        )
        .await,
    );
    let signing = key_id(
        &create_key(
            router,
            &json!({"KeySpec": "ECC_NIST_P256", "KeyUsage": "SIGN_VERIFY"}),
        )
        .await,
    );
    let message = b64(b"a message the rows carry");
    let sealed = ok(
        router,
        "Encrypt",
        &json!({"KeyId": &symmetric, "Plaintext": b64(b"a plaintext")}),
    )
    .await;
    let ciphertext = text("setup", &sealed, "CiphertextBlob");
    let generated = ok(
        router,
        "GenerateMac",
        &json!({"KeyId": &hmac, "Message": &message, "MacAlgorithm": MAC_ALGORITHM}),
    )
    .await;
    let mac = text("setup", &generated, "Mac");
    let signed = ok(
        router,
        "Sign",
        &json!({"KeyId": &signing, "Message": &message,
                "SigningAlgorithm": SIGNING_ALGORITHM}),
    )
    .await;
    let signature = text("setup", &signed, "Signature");
    Subjects {
        symmetric,
        other_symmetric,
        hmac,
        signing,
        ciphertext,
        message,
        mac,
        signature,
    }
}

/// One request per cryptographic operation that takes `GrantTokens`, each carrying
/// `tokens`, with the response member its success must answer.
fn requests(subjects: &Subjects, tokens: &[String]) -> Vec<(&'static str, Value, &'static str)> {
    let tokens = json!(tokens);
    vec![
        (
            "Encrypt",
            json!({"KeyId": &subjects.symmetric, "Plaintext": b64(b"a plaintext"),
                   "GrantTokens": &tokens}),
            "CiphertextBlob",
        ),
        (
            "Decrypt",
            json!({"CiphertextBlob": &subjects.ciphertext, "GrantTokens": &tokens}),
            "Plaintext",
        ),
        (
            "GenerateDataKey",
            json!({"KeyId": &subjects.symmetric, "KeySpec": "AES_256",
                   "GrantTokens": &tokens}),
            "CiphertextBlob",
        ),
        (
            "GenerateDataKeyWithoutPlaintext",
            json!({"KeyId": &subjects.symmetric, "KeySpec": "AES_256",
                   "GrantTokens": &tokens}),
            "CiphertextBlob",
        ),
        (
            "GenerateDataKeyPair",
            json!({"KeyId": &subjects.symmetric, "KeyPairSpec": "ECC_NIST_P256",
                   "GrantTokens": &tokens}),
            "PrivateKeyCiphertextBlob",
        ),
        (
            "ReEncrypt",
            json!({"CiphertextBlob": &subjects.ciphertext,
                   "DestinationKeyId": &subjects.other_symmetric, "GrantTokens": &tokens}),
            "CiphertextBlob",
        ),
        (
            "GenerateMac",
            json!({"KeyId": &subjects.hmac, "Message": &subjects.message,
                   "MacAlgorithm": MAC_ALGORITHM, "GrantTokens": &tokens}),
            "Mac",
        ),
        (
            "VerifyMac",
            json!({"KeyId": &subjects.hmac, "Message": &subjects.message,
                   "MacAlgorithm": MAC_ALGORITHM, "Mac": &subjects.mac,
                   "GrantTokens": &tokens}),
            "MacValid",
        ),
        (
            "Sign",
            json!({"KeyId": &subjects.signing, "Message": &subjects.message,
                   "SigningAlgorithm": SIGNING_ALGORITHM, "GrantTokens": &tokens}),
            "Signature",
        ),
        (
            "Verify",
            json!({"KeyId": &subjects.signing, "Message": &subjects.message,
                   "SigningAlgorithm": SIGNING_ALGORITHM, "Signature": &subjects.signature,
                   "GrantTokens": &tokens}),
            "SignatureValid",
        ),
    ]
}

/// Create a grant and answer its `(GrantId, GrantToken)`.
async fn grant(router: &MultiServiceRouter, request: &Value) -> (String, String) {
    let answer = ok(router, "CreateGrant", request).await;
    (
        text("setup", &answer, "GrantId"),
        text("setup", &answer, "GrantToken"),
    )
}

/// Grant tokens that carry NO permission for the rows below, each for its own reason,
/// beside the reason itself: a grant covering another operation, a grant on another key, a
/// grant whose encryption-context constraint the rows do not satisfy, the token of a grant
/// that has been revoked, and a well-formed token this endpoint minted no grant for.
async fn tokens_that_carry_nothing(
    router: &MultiServiceRouter,
    subjects: &Subjects,
) -> Vec<(&'static str, String)> {
    let grantee = principal("role/Bearer");
    let (_, another_operation) = grant(
        router,
        &json!({"KeyId": &subjects.symmetric, "GranteePrincipal": &grantee,
                "Operations": ["DescribeKey"]}),
    )
    .await;
    let (_, another_key) = grant(
        router,
        &json!({"KeyId": &subjects.other_symmetric, "GranteePrincipal": &grantee,
                "Operations": ["Encrypt", "Decrypt", "GenerateDataKey"]}),
    )
    .await;
    let (_, constrained) = grant(
        router,
        &json!({"KeyId": &subjects.symmetric, "GranteePrincipal": &grantee,
                "Operations": ["Encrypt", "Decrypt", "GenerateDataKey"],
                "Constraints": {"EncryptionContextEquals": {"purpose": "none of the rows"}}}),
    )
    .await;
    let (revoked_id, revoked) = grant(
        router,
        &json!({"KeyId": &subjects.symmetric, "GranteePrincipal": &grantee,
                "Operations": ["Encrypt", "Decrypt", "GenerateDataKey"]}),
    )
    .await;
    ok(
        router,
        "RevokeGrant",
        &json!({"KeyId": &subjects.symmetric, "GrantId": revoked_id}),
    )
    .await;
    vec![
        ("a grant covering another operation", another_operation),
        ("a grant on another key", another_key),
        ("a grant whose encryption context is unmet", constrained),
        ("the token of a revoked grant", revoked),
        // A well-formed grant token this endpoint minted no grant for.
        ("a token naming no grant", "AQpAdG9rZW4=".to_string()),
    ]
}

/// Rule: a grant token adds to the permission already in force and takes none away, so
/// every cryptographic operation a caller the key policy allows may make is served
/// exactly as it is without the token — whatever the grant the token names covers, and
/// however many such tokens the request carries.
#[tokio::test]
async fn a_token_that_carries_nothing_leaves_an_authorized_request_served() {
    let router = router_with_identity_services();
    let subjects = subjects(&router).await;
    let carrying_nothing = tokens_that_carry_nothing(&router, &subjects).await;

    for (described, token) in &carrying_nothing {
        for (operation, request, member) in requests(&subjects, std::slice::from_ref(token)) {
            let case = format!("{operation} carrying {described}");
            let (status, payload) = call(&router, REGION, operation, &request).await;
            assert_eq!(
                status, 200,
                "case {case}: expected the request to be served, got {status} with {payload}"
            );
            assert!(
                !payload[member].is_null(),
                "case {case}: expected {member} in the answer, got {payload}"
            );
        }
    }

    // Every one of them at once: a request carrying five tokens that each carry nothing
    // is five times nothing, not a refusal.
    let all: Vec<String> = carrying_nothing
        .iter()
        .map(|(_, token)| token.clone())
        .collect();
    for (operation, request, member) in requests(&subjects, &all) {
        let case = format!("{operation} carrying every token that carries nothing");
        let (status, payload) = call(&router, REGION, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the request to be served, got {status} with {payload}"
        );
        assert!(
            !payload[member].is_null(),
            "case {case}: expected {member} in the answer, got {payload}"
        );
    }
}

/// Rule, continued: the token adds nothing to a caller no other authority reaches, so
/// such a caller is refused exactly as it is without the token — the same refusal class,
/// for every operation and for every reason the token's grant does not cover the request.
#[tokio::test]
async fn a_token_that_carries_nothing_adds_nothing_for_an_unauthorized_caller() {
    let router = router_with_identity_services();
    let subjects = subjects(&router).await;
    let carrying_nothing = tokens_that_carry_nothing(&router, &subjects).await;
    // A caller carrying no identity policy at all: the keys' default policies delegate the
    // decision to this account's identity policies, which say nothing about it.
    let (bare, _) = iam_user(&router, "TokenBearerWithNoPolicy", None).await;

    // Without any token at all, nothing authorizes this caller.
    for (operation, request, _) in requests(&subjects, &[]) {
        let (status, code, _) = refused_as(&router, &bare, operation, &request).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "AccessDeniedException"),
            "case {operation} with no token: expected the authorization refusal, got \
             {status} {code}"
        );
    }

    for (described, token) in &carrying_nothing {
        for (operation, request, _) in requests(&subjects, std::slice::from_ref(token)) {
            let case = format!("{operation} carrying {described}");
            let (status, code, _) = refused_as(&router, &bare, operation, &request).await;
            assert_eq!(
                (status, code.as_str()),
                (400, "AccessDeniedException"),
                "case {case}: expected the authorization refusal, got {status} {code}"
            );
        }
    }
}

/// Rule, continued: what a grant token DOES carry is the permission of the grant it
/// names, so the caller no other authority reaches is served exactly the operations that
/// grant lists — the addition the rule is about.
#[tokio::test]
async fn a_token_carries_the_permission_of_the_grant_it_names() {
    let router = router_with_identity_services();
    let subjects = subjects(&router).await;
    let (bare, _) = iam_user(&router, "TokenBearerDrawingOnAGrant", None).await;
    let grantee = principal("role/Bearer");

    // One grant per key the rows below ask something of, covering exactly the operations
    // those rows make, so the presented token is the whole of the caller's permission.
    let mut tokens = Vec::new();
    for (key_id, operations) in [
        (
            &subjects.symmetric,
            json!([
                "Encrypt",
                "Decrypt",
                "GenerateDataKey",
                "GenerateDataKeyWithoutPlaintext",
                "GenerateDataKeyPair",
                "ReEncryptFrom"
            ]),
        ),
        (
            &subjects.other_symmetric,
            json!(["Encrypt", "ReEncryptTo"]),
        ),
        (
            &subjects.hmac,
            json!(["GenerateMac", "VerifyMac"]),
        ),
        (&subjects.signing, json!(["Sign", "Verify"])),
    ] {
        let (_, token) = grant(
            &router,
            &json!({"KeyId": key_id, "GranteePrincipal": &grantee,
                    "Operations": operations}),
        )
        .await;
        tokens.push(token);
    }

    for (operation, request, member) in requests(&subjects, &tokens) {
        let (status, payload) = call_as(&router, REGION, &bare, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {operation} carrying the grants that cover it: expected the request to be \
             served, got {status} with {payload}"
        );
        assert!(
            !payload[member].is_null(),
            "case {operation} carrying the grants that cover it: expected {member} in the \
             answer, got {payload}"
        );
    }
}

/// Rule, continued: because the token no longer refuses an authorized request, what that
/// request is answered with is the operation's OWN refusal — an algorithm the key spec
/// does not support is `InvalidKeyUsageException`, named with the algorithm the request
/// asked for and the key spec it conflicts with, whether or not a token travels beside it.
///
/// The rows span the MAC algorithms `MacAlgorithmSpec` declares
/// (`smithy_query(query="shape",shape="MacAlgorithmSpec")`) against each HMAC key spec
/// that does not support them.
#[tokio::test]
async fn an_unsupported_algorithm_is_refused_as_one_beside_a_token_that_carries_nothing() {
    let router = router_with_identity_services();
    let subjects = subjects(&router).await;
    let carrying_nothing = tokens_that_carry_nothing(&router, &subjects).await;
    let unrelated = carrying_nothing[0].1.clone();

    // (key spec, an algorithm that key spec does not support).
    let rows = [
        ("HMAC_256", "HMAC_SHA_384"),
        ("HMAC_256", "HMAC_SHA_512"),
        ("HMAC_384", "HMAC_SHA_256"),
        ("HMAC_512", "HMAC_SHA_224"),
    ];
    for (key_spec, algorithm) in rows {
        let key_id = text(
            "setup",
            &create_key(
                &router,
                &json!({"KeySpec": key_spec, "KeyUsage": "GENERATE_VERIFY_MAC"}),
            )
            .await,
            "KeyId",
        );
        let expected = format!("Algorithm {algorithm} is incompatible with key spec {key_spec}.");
        for operation in ["GenerateMac", "VerifyMac"] {
            let mut request = json!({"KeyId": &key_id, "Message": &subjects.message,
                                     "MacAlgorithm": algorithm, "GrantTokens": [&unrelated]});
            if operation == "VerifyMac" {
                request["Mac"] = json!(&subjects.mac);
            }
            let case = format!("{operation} asking {algorithm} of a {key_spec} key");
            let (status, payload) = call(&router, REGION, operation, &request).await;
            assert_eq!(
                (status, error_code(&payload).as_str()),
                (400, "InvalidKeyUsageException"),
                "case {case}: expected the algorithm refusal, got {status} with {payload}"
            );
            assert_eq!(
                error_message(&payload),
                expected,
                "case {case}: expected {expected:?}, got {payload}"
            );
        }
    }
}
