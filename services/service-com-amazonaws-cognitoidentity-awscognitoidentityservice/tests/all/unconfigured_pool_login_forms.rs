// SPDX-License-Identifier: CC0-1.0

//! What an identity pool does with a `Logins` entry whose provider its configuration does not
//! name, over the FORMS the value presented can take, through the same `MultiServiceRouter`
//! the production router builds.
//!
//! Two rules are under test, and each belongs to the operation that can decide it.
//!
//! * `GetId` RESOLVES OR MINTS the identity from the logins presented, so there is no
//!   identity of this account for an entry to be a login OF and the pool's own configuration
//!   is the whole of what can decide one. A pool configured with NO identity provider of any
//!   kind — nothing in `SupportedLoginProviders`, `CognitoIdentityProviders`,
//!   `OpenIdConnectProviderARNs`, `SamlProviderARNs` or `DeveloperProviderName` — federates
//!   nobody, so every entry presented to it is refused `NotAuthorizedException` with the
//!   sentence that names the pool: `Identity pool - <IdentityPoolId> does not have identity
//!   providers configured.` That holds whatever form the value takes: an opaque provider
//!   credential, an identity token, a developer user identifier or anything else a caller
//!   writes, since no provider could have issued any of them for such a pool.
//! * `GetCredentialsForIdentity` NAMES an identity, and what authorizes it is a login of that
//!   identity or of a provider the pool declares — "at least one valid login for this identity
//!   or identity pool", which is the sentence it is refused with. So a vend for a guest
//!   identity presenting a login no provider of its pool could have issued is refused
//!   `Logins don't match. …` rather than served a session; an entry keyed by a name this
//!   service reads as the "domain" of some back end carries a developer user IDENTIFIER where
//!   the exchange needs a token, so that one keeps the sentence reserved for a value that is
//!   no Cognito token at all.
//!
//! The rows differ along what the rules generalise over: the FORM of the value presented
//! (an opaque credential, a compact JWS of a foreign issuer, a value that is not a token at
//! all, a developer user identifier, a value of this service's own token form) and the
//! PROVIDER NAME it is keyed by (a published public provider, an Amazon Cognito user pool, an
//! arbitrary domain). The controls are a pool that DOES declare the provider, which serves the
//! same logins, and the guest exchange, which needs no login at all.
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the one router.

use serde_json::{json, Map, Value};

use crate::identity_pool_flow::{error_code, Emulator};

/// The wire code every refusal below carries.
const NOT_AUTHORIZED: &str = "NotAuthorizedException";

/// The status a refusal of this service travels with.
const REFUSED_STATUS: u16 = 400;

/// The two sentences the refusals are worded with, spelled out here so the wire-visible text
/// is pinned by the test rather than read back out of the crate. The first one's only variable
/// part is the pool the call addressed; the second has none.
fn no_identity_providers_message(identity_pool_id: &str) -> String {
    format!("Identity pool - {identity_pool_id} does not have identity providers configured.")
}
const UNMATCHED_LOGINS_MESSAGE: &str = "Logins don't match. Please include at least one valid \
                                        login for this identity or identity pool.";

/// The sentence a value presented where a TOKEN has to be is refused with — the value of an
/// entry keyed by the "domain" of some back end, which carries a developer user identifier.
/// Fixed text, pinned here for the same reason.
const NOT_A_COGNITO_TOKEN_MESSAGE: &str = "Invalid login token. Not a Cognito token.";

/// A compact JWS of `issuer`: three base64url segments with a filled signature, as an
/// issuer's identity token carries — nothing here verifies it.
fn foreign_identity_token(issuer: &str) -> String {
    let segment = |bytes: &[u8]| ::service_common::jwt::encode_base64url(bytes);
    let header = json!({"alg": "RS256", "kid": "fixture-key-1", "typ": "JWT"});
    let claims = json!({"iss": format!("https://{issuer}"), "sub": "federated-user-1"});
    format!(
        "{}.{}.{}",
        segment(header.to_string().as_bytes()),
        segment(claims.to_string().as_bytes()),
        segment(b"a-signature-nothing-here-verifies")
    )
}

/// Which of AWS's two refusal sentences a vend presenting one row's login is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VendRefusal {
    /// The value IS an identity token of an issuer, and whether the pool federates that
    /// issuer is the pool's own configuration to decide: a pool configured with no provider
    /// at all is refused on the pool.
    OnThePool,
    /// The value carries a credential only the provider that issued it could check, so what
    /// decides it is whether it is a login of the identity named or of a provider the pool
    /// declares — and it is neither.
    LoginsDontMatch,
    /// The entry is keyed by a name this service reads as the "domain" of some back end
    /// rather than as an identity provider, so the value it carries is a developer user
    /// IDENTIFIER where the exchange needs a token: no Cognito token at all.
    NotACognitoToken,
}

/// One row: the provider name a login is presented under, the value presented for it, and
/// which sentence a VEND of a guest identity presenting it is refused with.
struct Row {
    case: &'static str,
    provider: &'static str,
    login: fn() -> String,
    vend_refusal: VendRefusal,
}

/// A published public provider, an Amazon Cognito user pool and a domain of nobody's — the
/// provider names a caller keys a `Logins` entry by.
const PUBLIC_PROVIDER: &str = "graph.facebook.com";
const USER_POOL_PROVIDER: &str = "cognito-idp.us-east-1.amazonaws.com/us-east-1_abcdefghi";
const SOME_DOMAIN: &str = "login.example.tenant";

/// Every form of value a `Logins` entry can carry, each under a provider name of the kind
/// that really issues it.
const ROWS: &[Row] = &[
    Row {
        case: "an opaque access token of a public provider",
        provider: PUBLIC_PROVIDER,
        login: || "a-facebook-access-token".to_string(),
        vend_refusal: VendRefusal::LoginsDontMatch,
    },
    Row {
        case: "a forged, unvalidatable public-provider token",
        provider: PUBLIC_PROVIDER,
        login: || "totally-bogus-provider-token".to_string(),
        vend_refusal: VendRefusal::LoginsDontMatch,
    },
    Row {
        case: "an identity token of an Amazon Cognito user pool",
        provider: USER_POOL_PROVIDER,
        login: || foreign_identity_token(USER_POOL_PROVIDER),
        vend_refusal: VendRefusal::OnThePool,
    },
    Row {
        case: "an identity token of some other issuer, under a domain of nobody's",
        provider: SOME_DOMAIN,
        login: || foreign_identity_token(SOME_DOMAIN),
        vend_refusal: VendRefusal::OnThePool,
    },
    Row {
        case: "a value that is no token at all, under a domain of nobody's",
        provider: SOME_DOMAIN,
        login: || "not.a.token".to_string(),
        vend_refusal: VendRefusal::NotACognitoToken,
    },
    Row {
        case: "a developer user identifier, under a domain of nobody's",
        provider: SOME_DOMAIN,
        login: || "backend-user-1".to_string(),
        vend_refusal: VendRefusal::NotACognitoToken,
    },
];

/// The `Logins` map one row presents.
fn logins_of(row: &Row) -> Value {
    let mut presented = Map::new();
    presented.insert(row.provider.to_string(), json!((row.login)()));
    Value::Object(presented)
}

/// The `message` member of a refusal body.
fn refusal_message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message: {body}"))
        .to_string()
}

/// RULE: a pool configured with no identity provider at all refuses EVERY login presented to
/// `GetId`, naming the pool — whatever form the value takes — and mints no identity for it.
#[tokio::test]
async fn a_pool_with_no_provider_refuses_every_form_of_login_at_get_id() {
    let emulator = Emulator::new();
    let pool_id = emulator.pool("unconfigured-forms", true).await;
    let expected = no_identity_providers_message(&pool_id);

    for row in ROWS {
        let logins = logins_of(row);
        let (status, body) = emulator
            .call(
                "GetId",
                &json!({"IdentityPoolId": &pool_id, "Logins": &logins}),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (REFUSED_STATUS, NOT_AUTHORIZED),
            "case {:?}: expected ({REFUSED_STATUS}, {NOT_AUTHORIZED}) for {logins}, got {status} \
             with {body}",
            row.case
        );
        assert_eq!(
            refusal_message(row.case, &body),
            expected,
            "case {:?}: expected the sentence naming the pool, got {body}",
            row.case
        );
    }

    // Nothing was minted by any of them: the pool holds only the identities its own guest
    // calls created, which is none at all so far.
    let listed = emulator
        .ok(
            "ListIdentities",
            &json!({"IdentityPoolId": &pool_id, "MaxResults": 60}),
        )
        .await;
    assert_eq!(
        listed["Identities"].as_array().map(Vec::len),
        Some(0),
        "a refused GetId mints no identity, got {listed}"
    );

    // The control: the same pool still serves the UNAUTHENTICATED exchange, which presents no
    // login at all — so the rows above were refused for the login they presented.
    let guest = emulator
        .ok("GetId", &json!({"IdentityPoolId": &pool_id}))
        .await;
    assert!(
        guest["IdentityId"].is_string(),
        "a guest GetId is still served by an unconfigured pool, got {guest}"
    );
}

/// RULE: the refusal is read from the pool's CONFIGURATION at the instant of the call — a pool
/// that declares the provider a row presents serves that very login, and the identity it mints
/// is reached through it again.
#[tokio::test]
async fn a_pool_that_declares_the_provider_serves_the_same_logins() {
    let emulator = Emulator::new();
    let pool_id = emulator
        .pool_with_providers(
            "declared-forms",
            true,
            &[PUBLIC_PROVIDER, USER_POOL_PROVIDER, SOME_DOMAIN],
        )
        .await;

    for row in ROWS {
        // The user-pool row's value is an identity token of that very pool, and the rows
        // keyed by a declared domain carry whatever their provider issues: each is a login of
        // a provider this pool declares, so each is admitted.
        let logins = logins_of(row);
        let minted = emulator
            .ok(
                "GetId",
                &json!({"IdentityPoolId": &pool_id, "Logins": &logins}),
            )
            .await;
        let identity_id = minted["IdentityId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: expected an IdentityId, got {minted}", row.case))
            .to_string();
        let again = emulator
            .ok(
                "GetId",
                &json!({"IdentityPoolId": &pool_id, "Logins": &logins}),
            )
            .await;
        assert_eq!(
            again["IdentityId"].as_str(),
            Some(identity_id.as_str()),
            "case {:?}: the same login must resolve to {identity_id}, got {again}",
            row.case
        );
    }
}

/// RULE: a vend NAMES an identity, so what authorizes it is a login of that identity or of a
/// provider its pool declares; a guest identity presented a login no provider of its pool
/// could have issued is refused the login mismatch it is, whatever form that value takes.
#[tokio::test]
async fn a_vend_presenting_a_login_of_no_provider_of_the_pool_is_a_login_mismatch() {
    let emulator = Emulator::new();
    let pool_id = emulator.pool_with_roles("unconfigured-vend", true).await;
    let guest = emulator
        .ok("GetId", &json!({"IdentityPoolId": &pool_id}))
        .await["IdentityId"]
        .as_str()
        .expect("a guest GetId answers an IdentityId")
        .to_string();

    for row in ROWS {
        let logins = logins_of(row);
        let (status, body) = emulator
            .call(
                "GetCredentialsForIdentity",
                &json!({"IdentityId": &guest, "Logins": &logins}),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (REFUSED_STATUS, NOT_AUTHORIZED),
            "case {:?}: expected ({REFUSED_STATUS}, {NOT_AUTHORIZED}) for {logins}, got {status} \
             with {body}",
            row.case
        );
        // A value this service can see is an identity token of an issuer the pool does not
        // trust is refused on the pool's providers; everything else proves nothing about the
        // identity the call named, which is the login mismatch.
        let expected = match row.vend_refusal {
            VendRefusal::OnThePool => no_identity_providers_message(&pool_id),
            VendRefusal::LoginsDontMatch => UNMATCHED_LOGINS_MESSAGE.to_string(),
            VendRefusal::NotACognitoToken => NOT_A_COGNITO_TOKEN_MESSAGE.to_string(),
        };
        assert_eq!(
            refusal_message(row.case, &body),
            expected,
            "case {:?}: expected {:?}, got {body}",
            row.case,
            row.vend_refusal
        );
        assert!(
            body.get("Credentials").is_none(),
            "case {:?}: a refused vend hands out no credential, got {body}",
            row.case
        );
    }

    // The control: the guest exchange itself — the one the identity was minted by — is served,
    // so every row above was refused for the login it presented and not for the identity or
    // the pool's roles.
    let vended = emulator
        .ok(
            "GetCredentialsForIdentity",
            &json!({"IdentityId": &guest}),
        )
        .await;
    assert!(
        vended["Credentials"]["AccessKeyId"].is_string(),
        "the guest exchange is served, got {vended}"
    );
}
