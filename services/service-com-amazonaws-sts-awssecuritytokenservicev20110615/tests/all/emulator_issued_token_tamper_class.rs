// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal class a token of an issuer this emulator ITSELF issues for is refused as,
//! when the token presented is not one of its live issuances.
//!
//! RULE: the class a refused `AssumeRoleWithWebIdentity` reports is what the verification
//! could ESTABLISH about the token, so the key-retrieval sentence belongs to an issuer whose
//! verification key lives at its own endpoint outside this process and could therefore not be
//! read at all. An issuer this emulator issues the tokens of is never such an issuer — every
//! issuance of it is recorded here and the keys it signs them with are held here — so a token
//! naming it that no live issuance vended is refused `InvalidIdentityToken` / HTTP 400 as a
//! token the exchange could not VALIDATE, with the fixed text AWS words for that class.
//!
//! Amazon Cognito Identity's token issuer is that kind of issuer: `GetOpenIdToken` and
//! `GetOpenIdTokenForDeveloperIdentity` mint the OpenID Connect token of an identity pool of
//! this account, sign it and record the issuance in the shared registry the exchange reads
//! (`service_common::web_identity_tokens`). So a COPY of such a token altered after it was
//! vended — the recorded case flips a single byte of its payload, which still parses as JSON
//! — is a token this emulator decided against, not an identity provider it could not reach.
//!
//! The rows differ along what the rule generalises over: WHICH part of the vended token the
//! presented copy differs in (a byte of its payload, at two different offsets; its signature,
//! replaced and truncated; its header's key id), whether any issuance of that issuer vended
//! the bytes at all, how the token spells that one issuer (either URL form, a trailing slash,
//! the bare service principal a trust policy names) — beside the control rows that pin the
//! classes this one must not swallow: the untouched issuance is still federated, a token
//! nothing signed keeps the unsigned refusal, and a token of an issuer outside this emulator
//! keeps the key-retrieval refusal.
//!
//! The emulator, the issuance record, the federated role and the unsigned exchange are the
//! fixtures the suites beside this one own (`sts_sessions`, `web_identity_verification`,
//! `web_identity_federation`, `emulator_issued_token_issuer_registration`), reused rather
//! than written again.

use std::time::SystemTime;

use super::emulator_issued_token_issuer_registration::{provider_name, record_issuance, AUDIENCE};
use super::sts_sessions::{element, emulator_account, emulator_with_iam, member, now_secs};
use super::web_identity_federation::segment;
use super::web_identity_verification::{create_federated_role, exchange};

/// The issuer every Amazon Cognito identity pool's tokens name: the issuer this emulator
/// mints those tokens as, and the one provider an account resolves without registering
/// anything.
const COGNITO_ISSUER: &str = "https://cognito-identity.amazonaws.com";

/// An issuer whose key set lives at its own endpoint outside this emulator, which is the one
/// class the key-retrieval sentence is worded for.
const EXTERNAL_ISSUER: &str = "https://login.example.test/oauth2";

/// The identity the issuance below was made for, spelled as an `IdentityId` is
/// (`REGION:GUID`). Its bytes are what the tamper rows flip, so it is lowercase throughout:
/// the low bit of a lowercase letter is another printable character, which keeps the tampered
/// payload well-formed JSON.
const SUBJECT: &str = "us-east-1:cognito-identity-tamper-subject";

/// The error every refusal below carries (`InvalidIdentityTokenException`'s
/// `awsQueryError {code: InvalidIdentityToken, httpResponseCode: 400}`).
const INVALID_IDENTITY_TOKEN: &str = "InvalidIdentityToken";
const REFUSED_STATUS: u16 = 400;

/// How AWS words the refusal of a token verification material was available for that did not
/// establish a trusted issuance. Fixed text, naming nothing of the token or the issuer.
const UNVALIDATED_TOKEN_MESSAGE: &str =
    "The web identity token provided could not be validated. See the \
     AssumeRoleWithWebIdentity documentation for requirements.";

/// How AWS words the refusal of a token whose issuer's verification key could not be read at
/// all.
const UNVERIFIABLE_TOKEN_MESSAGE: &str =
    "Couldn't retrieve verification key from your identity provider, please reference \
     AssumeRoleWithWebIdentity documentation for requirements";

/// How AWS words the refusal of a token NOTHING signed (RFC 7519 §6's unsecured JWT).
const UNSIGNED_TOKEN_MESSAGE: &str = "We don't accept unsigned JWTs";

/// The session name `exchange` asks for, as that fixture's own constant spells it.
const SESSION_NAME: &str = "federated";

/// What a row expects of the exchange: the federated session, or the class the token is
/// refused as.
enum Expected {
    Federated,
    Refused(&'static str, &'static str),
}

/// The three segments of a compact JWS, still encoded.
fn segments(token: &str) -> (&str, &str, &str) {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(
        parts.len(),
        3,
        "case the presented token: a compact JWS has three segments, got {token:?}"
    );
    (parts[0], parts[1], parts[2])
}

/// The compact JWS an Amazon Cognito Identity issuance is vended as: the JOSE header that
/// issuer names (its signing algorithm, the `JWS` media type and the key of the Region that
/// signed it), the registered claims of the issuance, and a signature segment.
fn vended_token(issuer: &str, subject: &str, expiry: i64) -> String {
    format!(
        "{}.{}.{}",
        segment(r#"{"alg":"RS512","typ":"JWS","kid":"us-east-1-0000000000000000000000000000"}"#),
        segment(
            &::serde_json::json!({
                "iss": issuer,
                "aud": AUDIENCE,
                "sub": subject,
                "exp": expiry,
            })
            .to_string()
        ),
        segment("the-signature-the-issuance-was-vended-with")
    )
}

/// `token` with the low bit of ONE byte of its payload flipped — the byte `offset` into the
/// subject the issuance was made for — and reassembled with its ORIGINAL header and signature
/// segments, which is the tamper a copy of a token in flight suffers.
///
/// The flipped byte is a lowercase letter, so the payload still parses as JSON (asserted
/// here): the refusal the exchange answers can therefore not be a parse-level one.
fn with_payload_byte_flipped(token: &str, subject: &str, offset: usize) -> String {
    let (header, payload, signature) = segments(token);
    // The one base64url codec this workspace reads and writes a JOSE segment with.
    let mut bytes = ::service_common::jwt::decode_base64url(payload)
        .unwrap_or_else(|| panic!("case the flipped byte at {offset}: the payload is base64url"));
    let at = bytes
        .windows(subject.len())
        .position(|window| window == subject.as_bytes())
        .unwrap_or_else(|| {
            panic!("case the flipped byte at {offset}: the payload must carry {subject:?}")
        })
        + offset;
    bytes[at] ^= 1;
    assert!(
        ::serde_json::from_slice::<::serde_json::Value>(&bytes).is_ok(),
        "case the flipped byte at {offset}: the tampered payload must still parse as JSON, got \
         {:?}",
        String::from_utf8_lossy(&bytes)
    );
    format!(
        "{header}.{}.{signature}",
        ::service_common::jwt::encode_base64url(&bytes)
    )
}

/// RULE: a token naming an issuer this emulator issues for, which no live issuance of that
/// issuer vended, is refused as a token that could not be VALIDATED — never as a verification
/// key that could not be retrieved, which is the class of an issuer whose key set this process
/// cannot read.
#[tokio::test]
async fn an_altered_copy_of_an_issuance_is_refused_as_unvalidated() {
    let (router, engine) = emulator_with_iam();
    let now = SystemTime::now();
    let expiry = now_secs() + 600;

    // The issuance: the token this emulator vended, recorded in the shared registry exactly
    // as the service that mints one records it.
    let vended = vended_token(COGNITO_ISSUER, SUBJECT, expiry);
    record_issuance(&engine, &vended, COGNITO_ISSUER, SUBJECT, now);

    let provider = provider_name(COGNITO_ISSUER);
    let provider_arn = format!(
        "arn:aws:iam::{}:oidc-provider/{provider}",
        emulator_account()
    );
    let role_arn = create_federated_role(
        &router,
        "cognito-issuance-tamper",
        &provider_arn,
        provider,
        AUDIENCE,
    )
    .await;

    let (header, payload, signature) = segments(&vended);
    // One row: the case, the token presented, and what the rule answers for it.
    let rows: Vec<(&str, String, Expected)> = vec![
        (
            "the issuance as this emulator vended it",
            vended.clone(),
            Expected::Federated,
        ),
        (
            "one byte of its payload flipped",
            with_payload_byte_flipped(&vended, SUBJECT, 0),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "a byte at another offset of its payload flipped",
            with_payload_byte_flipped(&vended, SUBJECT, 10),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "its signature segment replaced",
            format!("{header}.{payload}.{}", segment("not-the-issuers-bytes")),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "its signature segment truncated",
            format!(
                "{header}.{payload}.{}",
                &signature[..signature.len().saturating_sub(4)]
            ),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "its header's key id rewritten",
            format!(
                "{}.{payload}.{signature}",
                segment(r#"{"alg":"RS512","typ":"JWS","kid":"a-key-this-issuer-never-published"}"#)
            ),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "a token of that issuer no issuance of this emulator vended",
            vended_token(COGNITO_ISSUER, "us-east-1:never-issued-to-anybody", expiry),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            // The same one issuer, spelled another way a verifier may read it: what decides
            // the class is the issuer, not how its URL is written.
            "the same issuer spelled with a trailing slash",
            vended_token(
                "https://cognito-identity.amazonaws.com/",
                "us-east-1:never-issued-either",
                expiry,
            ),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            "the same issuer spelled as the bare service principal",
            vended_token(
                "cognito-identity.amazonaws.com",
                "us-east-1:never-issued-at-all",
                expiry,
            ),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVALIDATED_TOKEN_MESSAGE),
        ),
        (
            // The form rules are decided before the issuer is: a token nothing signed keeps
            // its own class, whichever issuer it names.
            "a copy of the issuance whose header names the unsecured algorithm",
            format!(
                "{}.{payload}.",
                segment(r#"{"alg":"none","typ":"JWT"}"#)
            ),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNSIGNED_TOKEN_MESSAGE),
        ),
        (
            // The control: an issuer whose key set this process cannot read keeps the
            // key-retrieval class, so the class above did not swallow it.
            "a signed token of an issuer whose key set lives outside this emulator",
            vended_token(EXTERNAL_ISSUER, "an-external-identity", expiry),
            Expected::Refused(INVALID_IDENTITY_TOKEN, UNVERIFIABLE_TOKEN_MESSAGE),
        ),
    ];

    for (case, presented, expected) in rows {
        let (status, body) = exchange(&router, &role_arn, &presented).await;
        match expected {
            Expected::Federated => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the exchange served, got {status} {body}"
                );
                let assumed_role_arn = format!(
                    "arn:aws:sts::{}:assumed-role/cognito-issuance-tamper/{SESSION_NAME}",
                    emulator_account()
                );
                for (name, expected_value) in [
                    ("Provider", provider.to_string()),
                    ("SubjectFromWebIdentityToken", SUBJECT.to_string()),
                    ("Arn", assumed_role_arn),
                ] {
                    let reported = member(case, &body, name);
                    assert_eq!(
                        reported, expected_value,
                        "case {case:?}: expected {name} {expected_value:?}, got {reported:?}"
                    );
                }
                assert!(
                    !member(case, &body, "SessionToken").is_empty(),
                    "case {case:?}: the exchange must vend a session token, got {body}"
                );
            }
            Expected::Refused(code, message) => {
                assert_eq!(
                    status, REFUSED_STATUS,
                    "case {case:?}: expected HTTP {REFUSED_STATUS}, got {status} {body}"
                );
                assert_eq!(
                    element(&body, "Code").as_deref(),
                    Some(code),
                    "case {case:?}: expected <Code>{code}</Code>, got {body}"
                );
                // The element's text as an awsQuery client reads it: XML requires `&` escaped
                // inside a text node, so a sentence carrying one arrives encoded.
                let reported = member(case, &body, "Message").replace("&amp;", "&");
                assert_eq!(
                    reported, message,
                    "case {case:?}: expected the message {message:?}, got {reported:?}"
                );
                assert!(
                    !reported.contains(COGNITO_ISSUER)
                        && !reported.contains(provider)
                        && !reported.contains(SUBJECT),
                    "case {case:?}: the refusal must name neither the issuer nor the identity, \
                     got {reported:?}"
                );
                assert!(
                    element(&body, "Credentials").is_none(),
                    "case {case:?}: a refused exchange must vend no credential, got {body}"
                );
            }
        }
    }

    // Refusing copies of an issuance changes nothing about the issuance itself: the token as
    // vended is still exchanged, as many times as it is presented.
    for attempt in 1..=2 {
        let case = format!("the issuance again, read {attempt} after the refusals");
        let (status, body) = exchange(&router, &role_arn, &vended).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the exchange still served, got {status} {body}"
        );
        let reported = member(&case, &body, "SubjectFromWebIdentityToken");
        assert_eq!(
            reported, SUBJECT,
            "case {case:?}: expected the identity {SUBJECT:?}, got {reported:?}"
        );
    }
}
