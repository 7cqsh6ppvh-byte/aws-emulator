// SPDX-License-Identifier: CC0-1.0

//! A COPY of a token this service vended, altered after the vend, redeemed at
//! `sts:AssumeRoleWithWebIdentity`.
//!
//! RULE: the class a refused exchange reports is what the verification could ESTABLISH about
//! the token, so the key-retrieval sentence belongs to an issuer whose verification key lives
//! at its own endpoint and could not be read at all. This service's token issuer is not such
//! an issuer — it mints the token of every identity pool of this account, signs it with a key
//! this process holds and records the issuance in the registry the exchange reads — so a
//! token naming it that no live issuance vended is refused `InvalidIdentityToken` / HTTP 400
//! as a token the exchange could not VALIDATE, with the fixed text AWS words for that class.
//!
//! This is the classic (basic) flow end to end: `CreateIdentityPool`, `GetId` and
//! `GetOpenIdToken` mint the token through this service's own operations, and the exchange is
//! the unsigned `awsQuery` call a client makes with it. The rows differ along WHICH part of
//! the vended token the presented copy differs in — a byte of its payload, at two offsets
//! inside the identity the token names, and its signature, truncated and replaced. The
//! untouched token is exchanged before and after those rows, because refusing a copy changes
//! nothing about the issuance itself.
//!
//! The harness is `vended_role_session`'s (this service and the token service on ONE shared
//! engine behind the same `MultiServiceRouter` the production router builds, with the IAM role
//! the decision reads seeded into that same engine), the exchange is
//! `redeemed_token_methods`' and the token's own form and signature are asserted by
//! `developer_identity_tokens`' reader — each reused rather than written again.

use serde_json::{json, Value};

use crate::developer_identity_tokens::jws_header_and_claims;
use crate::redeemed_token_methods::assume_role_with_web_identity;
use crate::vended_role_session::{element, trust_policy, Emulator};

/// The Cognito Identity principal: the provider identifier an exchange of a token this
/// service minted reports, and the prefix of the condition keys it publishes.
const COGNITO_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The `RoleSessionName` the client asks for in the classic flow, which it chooses itself.
const SESSION_NAME: &str = "classic-flow";

/// The role the pool's users assume, and the pool the fixture creates.
const ROLE_NAME: &str = "classic-flow-tamper";

/// The error a refused exchange carries (`InvalidIdentityTokenException`'s
/// `awsQueryError {code: InvalidIdentityToken, httpResponseCode: 400}`).
const INVALID_IDENTITY_TOKEN: &str = "InvalidIdentityToken";
const REFUSED_STATUS: u16 = 400;

/// How AWS words the refusal of a token verification material WAS available for that did not
/// establish a trusted issuance. Fixed text: it names neither the token nor the issuer.
const UNVALIDATED_TOKEN_MESSAGE: &str =
    "The web identity token provided could not be validated. See the \
     AssumeRoleWithWebIdentity documentation for requirements.";

/// How AWS words the refusal of a token whose issuer's verification key could not be read at
/// all — the sentence a token of THIS issuer must never carry, since its keys are held here.
const UNVERIFIABLE_TOKEN_MESSAGE: &str =
    "Couldn't retrieve verification key from your identity provider, please reference \
     AssumeRoleWithWebIdentity documentation for requirements";

/// The three segments of a compact JWS, still encoded.
fn segments(token: &str) -> (&str, &str, &str) {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(
        parts.len(),
        3,
        "case the vended token: a compact JWS has three segments, got {token:?}"
    );
    (parts[0], parts[1], parts[2])
}

/// The vended token with the low bit of ONE byte of its payload flipped — the byte `offset`
/// into the identity id the token names — and reassembled with its ORIGINAL header and
/// signature segments, which is what a copy of a token altered in flight carries.
///
/// The flipped byte is a lowercase letter or a digit of an `IdentityId`, so the payload still
/// parses as JSON (asserted here): the refusal the exchange answers can therefore not be a
/// parse-level one.
fn with_payload_byte_flipped(token: &str, identity_id: &str, offset: usize) -> String {
    let (header, payload, signature) = segments(token);
    // The one base64url codec this workspace reads and writes a JOSE segment with.
    let mut bytes = ::service_common::jwt::decode_base64url(payload)
        .unwrap_or_else(|| panic!("case the flipped byte at {offset}: the payload is base64url"));
    let at = bytes
        .windows(identity_id.len())
        .position(|window| window == identity_id.as_bytes())
        .unwrap_or_else(|| {
            panic!("case the flipped byte at {offset}: the payload must name {identity_id:?}")
        })
        + offset;
    bytes[at] ^= 1;
    assert!(
        ::serde_json::from_slice::<Value>(&bytes).is_ok(),
        "case the flipped byte at {offset}: the tampered payload must still parse as JSON, got \
         {:?}",
        String::from_utf8_lossy(&bytes)
    );
    format!(
        "{header}.{}.{signature}",
        ::service_common::jwt::encode_base64url(&bytes)
    )
}

/// Exchange `token` and assert it is federated as a session of the role the pool's users
/// assume, reporting the three facts the token itself carries.
async fn assert_federated(
    emulator: &Emulator,
    case: &str,
    role_arn: &str,
    token: &str,
    pool_id: &str,
    identity_id: &str,
) {
    let (status, body) =
        assume_role_with_web_identity(emulator, role_arn, SESSION_NAME, token).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the exchange served, got {status} with {body}"
    );
    for (name, expected) in [
        ("Provider", COGNITO_PROVIDER.to_string()),
        ("Audience", pool_id.to_string()),
        ("SubjectFromWebIdentityToken", identity_id.to_string()),
        (
            "Arn",
            format!(
                "arn:aws:sts::{}:assumed-role/{ROLE_NAME}/{SESSION_NAME}",
                engine::emulator_account_id()
            ),
        ),
    ] {
        let reported = element(&body, name);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {name} {expected:?}, got {reported:?}"
        );
    }
}

/// RULE: a copy of a vended token that no live issuance of this service's issuer vended is
/// refused as a token that could not be VALIDATED, never as a verification key that could not
/// be retrieved — and the token as vended keeps being federated.
#[tokio::test]
async fn an_altered_copy_of_a_vended_token_is_refused_as_unvalidated() {
    let emulator = Emulator::new();
    let pool_id = emulator.pool(ROLE_NAME).await;
    let identity_id = emulator.identity(&pool_id, None).await;
    let role_arn = emulator.seed_role(ROLE_NAME, Some(trust_policy(&pool_id)));

    // The token half of the classic flow, minted by this service's own operation.
    let minted = emulator
        .ok("GetOpenIdToken", &json!({"IdentityId": &identity_id}))
        .await;
    let vended = minted["Token"]
        .as_str()
        .unwrap_or_else(|| panic!("GetOpenIdToken answers a Token: {minted}"))
        .to_string();
    // The token IS signed by the key this issuer publishes, which is what makes the rows
    // below about an alteration of a SIGNED token rather than about an unsigned one.
    let (_, claims) = jws_header_and_claims("the vended token", &vended);
    assert_eq!(
        claims["sub"],
        json!(&identity_id),
        "case the vended token: expected the identity {identity_id:?} as its subject, got \
         {claims}"
    );

    // The positive control: the token as vended is exchanged for a session of the role.
    assert_federated(
        &emulator,
        "the token as vended",
        &role_arn,
        &vended,
        &pool_id,
        &identity_id,
    )
    .await;

    let (header, payload, signature) = segments(&vended);
    // One row: the case, and the copy of the vended token the client presents.
    let rows: Vec<(&str, String)> = vec![
        (
            "one byte of its payload flipped",
            with_payload_byte_flipped(&vended, &identity_id, 0),
        ),
        (
            "a byte at another offset of its payload flipped",
            with_payload_byte_flipped(&vended, &identity_id, 10),
        ),
        (
            "its signature segment truncated",
            format!(
                "{header}.{payload}.{}",
                &signature[..signature.len().saturating_sub(8)]
            ),
        ),
        (
            "its signature segment replaced",
            format!(
                "{header}.{payload}.{}",
                ::service_common::jwt::encode_base64url(b"not-the-bytes-this-issuer-signed")
            ),
        ),
    ];

    for (case, presented) in &rows {
        assert_ne!(
            presented, &vended,
            "case {case:?}: this row must present a copy that differs from the vended token"
        );
        let (status, body) =
            assume_role_with_web_identity(&emulator, &role_arn, SESSION_NAME, presented).await;
        assert_eq!(
            status, REFUSED_STATUS,
            "case {case:?}: expected HTTP {REFUSED_STATUS}, got {status} with {body}"
        );
        assert_eq!(
            element(&body, "Code"),
            INVALID_IDENTITY_TOKEN,
            "case {case:?}: expected the code {INVALID_IDENTITY_TOKEN}, got {body}"
        );
        // The element's text as an awsQuery client reads it: XML requires `&` escaped inside
        // a text node, so a sentence carrying one arrives encoded.
        let reported = element(&body, "Message").replace("&amp;", "&");
        assert_ne!(
            reported, UNVERIFIABLE_TOKEN_MESSAGE,
            "case {case:?}: this issuer's keys are held in this process, so its tokens are \
             never refused for a key that could not be retrieved"
        );
        assert_eq!(
            reported, UNVALIDATED_TOKEN_MESSAGE,
            "case {case:?}: expected the message {UNVALIDATED_TOKEN_MESSAGE:?}, got {reported:?}"
        );
        assert!(
            !body.contains("<Credentials>"),
            "case {case:?}: a refused exchange must vend no credential, got {body}"
        );
    }

    // Refusing those copies changed nothing about the issuance: the token as vended is still
    // exchanged for the same session.
    assert_federated(
        &emulator,
        "the token as vended, after every copy was refused",
        &role_arn,
        &vended,
        &pool_id,
        &identity_id,
    )
    .await;
}
