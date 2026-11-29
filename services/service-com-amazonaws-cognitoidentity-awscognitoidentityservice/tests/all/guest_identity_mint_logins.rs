// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH logins authorize `GetOpenIdToken` for an identity NO login
//! has ever been linked to — the unauthenticated (guest) identity `GetId` mints for a call
//! presenting none.
//!
//! RULE: the mint is authorized by "at least one valid login for this identity or identity
//! pool", so for an identity no login reaches, the logins presented with it — the
//! "additional logins" the mint would implicitly link — have to be logins of THAT POOL:
//! credentials of an identity provider the pool's own configuration declares. A map
//! carrying only logins of providers the pool does not declare proves nothing about the
//! identity and has nothing the pool could link, so it is refused
//! `NotAuthorizedException`, the identity keeps its (empty) login list, and no token is
//! minted; a map carrying a declared provider's credential is served and that provider is
//! linked to the identity from then on.
//!
//! The rows span what the rule generalises over: the KIND of provider name presented (a
//! domain of no provider this service knows, a public provider AWS publishes a name for
//! that this pool is not configured with, this service's own provider name carrying a
//! token minted for another identity) and, on the served side, the kind of declared
//! provider and the kind of credential it issues (a public provider's opaque access token,
//! an Amazon Cognito user pool's identity token).
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the same
//! `MultiServiceRouter` the production router builds.

use serde_json::{json, Map, Value};

use crate::identity_pool_flow::{error_code, Emulator};
use crate::mapped_role_resolution::identity_token;

/// The operation under test, spelled once.
const OPERATION: &str = "GetOpenIdToken";

/// The error class every refusal below carries, and the status this service answers its
/// client errors with (`src/service/modeled_error_status.rs`).
const NOT_AUTHORIZED: &str = "NotAuthorizedException";
/// See [`NOT_AUTHORIZED`].
const CLIENT_ERROR_STATUS: u16 = 400;

/// The PUBLIC provider this pool is configured with, whose login is an opaque OAuth access
/// token ("Facebook: `graph.facebook.com`",
/// `smithy_query(query="doc",shape="GetIdInput",member="Logins")`).
const DECLARED_PUBLIC_PROVIDER: &str = "graph.facebook.com";

/// The Amazon Cognito user pool this pool is configured with, named
/// `cognito-idp.<region>.amazonaws.com/<UserPoolId>` (`GetIdInput$Logins`), whose login is
/// that user pool's identity token.
const DECLARED_USER_POOL: &str = "cognito-idp.us-east-1.amazonaws.com/us-east-1_guest001";

/// A provider name no configuration of this pool declares and that names no provider this
/// service knows: a "domain" of some back end rather than an identity provider.
const UNDECLARED_PROVIDER: &str = "login.example.undeclared";

/// A PUBLIC provider AWS publishes a `Logins` name for ("Amazon: `www.amazon.com`",
/// `smithy_query(query="doc",shape="GetIdInput",member="Logins")`) that this pool is NOT
/// configured with — a provider's login, but of a provider this pool federates nobody of.
const UNDECLARED_PUBLIC_PROVIDER: &str = "www.amazon.com";

/// This service's OWN `Logins` provider name: the name a token this service minted is
/// presented back under ("If the token is for cognito-identity.amazonaws.com, it will be
/// passed through to Security Token Service", `GetCredentialsForIdentity` in this service's
/// model).
const COGNITO_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The fixed sentence AWS words the refusal of a call whose `Logins` carry no valid login,
/// spelled out here so the wire-visible wording is pinned by the test rather than read back
/// out of the code under test. It has no variable part.
const UNMATCHED_LOGINS_MESSAGE: &str = "Logins don't match. Please include at least one \
                                        valid login for this identity or identity pool.";

/// The `GetOpenIdToken` request for one case: the identity, and the one login presented.
fn mint_request(identity_id: &str, provider: &str, login: &str) -> Value {
    let mut presented = Map::new();
    presented.insert(provider.to_string(), json!(login));
    json!({ "IdentityId": identity_id, "Logins": Value::Object(presented) })
}

/// The `message` member of a refusal body.
fn error_message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message: {body}"))
        .to_string()
}

/// The providers `DescribeIdentity` reports for `identity_id` — the identity's linked
/// logins, which is what a link added and a refusal left alone.
async fn linked_providers(emulator: &Emulator, identity_id: &str) -> Vec<String> {
    let described = emulator
        .ok("DescribeIdentity", &json!({ "IdentityId": identity_id }))
        .await;
    described["Logins"]
        .as_array()
        .map(|logins| {
            logins
                .iter()
                .map(|login| login.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The pool every case runs against: it admits unauthenticated identities (so a guest can
/// be minted at all) and declares two identity providers, so a login's provider being
/// declared is the one thing the rows differ in rather than the pool having no providers.
async fn pool(emulator: &Emulator) -> String {
    emulator
        .pool_with_providers(
            "guest-mint-logins",
            true,
            &[DECLARED_PUBLIC_PROVIDER, DECLARED_USER_POOL],
        )
        .await
}

/// RULE: a mint for an identity no login has ever been linked to is refused
/// `NotAuthorizedException` with AWS's login-mismatch sentence when every login it presents
/// is of a provider the pool does not declare, and the identity is left exactly as it was.
#[tokio::test]
async fn a_guest_identity_is_not_minted_a_token_by_a_login_its_pool_cannot_link() {
    let emulator = Emulator::new();
    let pool_id = pool(&emulator).await;

    // A token this service minted for ANOTHER identity of the same pool: a value presented
    // under this service's own provider name is a login of the identity its issuance names
    // and of nobody else.
    let other_guest = emulator.identity(&pool_id, None).await;
    let other_token = emulator
        .ok(OPERATION, &json!({ "IdentityId": &other_guest }))
        .await["Token"]
        .as_str()
        .expect("the guest mint answers a Token")
        .to_string();

    // (case, provider name, the value presented under it)
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "a domain naming no provider this pool declares",
            UNDECLARED_PROVIDER,
            "an-opaque-credential".to_string(),
        ),
        (
            "a public provider the pool is not configured with",
            UNDECLARED_PUBLIC_PROVIDER,
            "a-public-providers-access-token".to_string(),
        ),
        (
            "this service's own token, minted for another identity",
            COGNITO_PROVIDER,
            other_token,
        ),
    ];

    for (case, provider, login) in rows {
        // A FRESH guest per row: a served mint links a provider to the identity, after
        // which it is no longer an identity no login reaches.
        let guest = emulator.identity(&pool_id, None).await;
        let (status, refused) = emulator
            .call(OPERATION, &mint_request(&guest, provider, &login))
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (CLIENT_ERROR_STATUS, NOT_AUTHORIZED),
            "case {case:?}: a mint presenting a login this pool cannot link must be refused, \
             got {status} with {refused}"
        );
        assert_eq!(
            error_message(case, &refused),
            UNMATCHED_LOGINS_MESSAGE,
            "case {case:?}: expected the login-mismatch message, got {refused}"
        );
        assert_eq!(
            linked_providers(&emulator, &guest).await,
            Vec::<String>::new(),
            "case {case:?}: the refusal links nothing to the identity"
        );
    }
}

/// RULE: the same mint carrying a login of a provider the pool DOES declare is served — the
/// implicit link the operation documents ("Supplying multiple logins creates an implicit
/// link") — so the identity afterwards carries that provider and the same login proves it
/// from then on.
#[tokio::test]
async fn a_guest_identity_is_minted_a_token_by_a_login_its_pool_declares() {
    let emulator = Emulator::new();
    let pool_id = pool(&emulator).await;

    // (case, provider name, the credential that provider issues)
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "a declared public provider's opaque access token",
            DECLARED_PUBLIC_PROVIDER,
            "the-public-providers-access-token".to_string(),
        ),
        (
            "a declared user pool's identity token",
            DECLARED_USER_POOL,
            identity_token(&json!({
                "iss": format!("https://{DECLARED_USER_POOL}"),
                "sub": "the-user-pool-user",
                "token_use": "id",
                "exp": 4_102_444_800u64,
            })),
        ),
    ];

    for (case, provider, login) in rows {
        let guest = emulator.identity(&pool_id, None).await;
        let served = emulator
            .ok(OPERATION, &mint_request(&guest, provider, &login))
            .await;
        assert_eq!(
            served["IdentityId"],
            json!(guest),
            "case {case:?}: the served mint names the identity it was asked for, got {served}"
        );
        assert!(
            served["Token"].as_str().is_some_and(|token| !token.is_empty()),
            "case {case:?}: a served mint answers a Token, got {served}"
        );
        assert_eq!(
            linked_providers(&emulator, &guest).await,
            vec![provider.to_string()],
            "case {case:?}: the mint links the provider it was presented"
        );

        // The same login presented again now proves the identity itself, which is what the
        // link made of it: the mint is served a second time.
        let again = emulator
            .ok(OPERATION, &mint_request(&guest, provider, &login))
            .await;
        assert_eq!(
            again["IdentityId"],
            json!(guest),
            "case {case:?}: the linked login mints for the same identity again, got {again}"
        );
    }
}
