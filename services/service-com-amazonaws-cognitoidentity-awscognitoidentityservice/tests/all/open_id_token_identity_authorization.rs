// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHO `GetOpenIdToken` mints a token for: the authorization half of
//! the basic (classic) flow's entry point.
//!
//! Every case asserts a RULE over a table of inputs rather than one recorded call:
//!
//! * an identity a login has ever been linked to is reached only THROUGH a login of it, so a
//!   call naming such an identity and presenting no `Logins` at all has proven nothing and is
//!   refused `NotAuthorizedException` stating that access to the identity it named is
//!   forbidden — an identity id is no secret, every read of this service answers one — while
//!   a call presenting logins none of which is that identity's is refused the login mismatch
//!   it is, and a call that does present one of its logins is minted a token for it;
//! * a call presenting no login at all for an identity no login was ever linked to IS the
//!   unauthenticated mint, and only a pool whose `AllowUnauthenticatedIdentities` admits one
//!   serves it.
//!
//! The rows span what the rule generalises over: HOW the identity was authenticated (the
//! pool's own developer provider, a public provider whose login is an opaque access token, an
//! Amazon Cognito user pool whose login is an identity token), what a merge left of it (the
//! surviving identity and the merged-away one), and which login the call presents (none, one
//! of another user's, one of the identity's own).
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the same
//! `MultiServiceRouter` the production router builds.

use serde_json::{json, Map, Value};

use crate::developer_identity_tokens::{jws_header_and_claims, token_request};
use crate::identity_pool_flow::{error_code, Emulator};
use crate::mapped_role_resolution::identity_token;

/// The operation under test, spelled once.
const OPERATION: &str = "GetOpenIdToken";

/// The error class every refusal below carries, and the status this service answers its
/// client errors with (`src/service/modeled_error_status.rs`).
const NOT_AUTHORIZED: &str = "NotAuthorizedException";
const CLIENT_ERROR_STATUS: u16 = 400;

/// The pool's own `DeveloperProviderName`: the provider a backend-authenticated user's login
/// is made under, whose value is a developer user identifier rather than a token.
const DEVELOPER_PROVIDER: &str = "login.example.backend";

/// A PUBLIC provider whose login is an opaque OAuth access token ("Facebook:
/// graph.facebook.com", `smithy_query(query="doc",shape="GetIdInput",member="Logins")`).
const PUBLIC_PROVIDER: &str = "graph.facebook.com";

/// An Amazon Cognito user pool, named `cognito-idp.<region>.amazonaws.com/<UserPoolId>`
/// (`GetIdInput$Logins`), whose login is that user pool's identity token.
const USER_POOL_PROVIDER: &str = "cognito-idp.us-east-1.amazonaws.com/us-east-1_authz001";

/// This service's OWN `Logins` provider name: the name a token this service minted is
/// presented back under ("If the token is for cognito-identity.amazonaws.com, it will be
/// passed through to Security Token Service", `GetCredentialsForIdentity` in this service's
/// model).
const COGNITO_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The method an exchange that presented a login is performed under, which a token minted
/// for a proven identity names among its `amr` claim's values.
const AUTHENTICATED: &str = "authenticated";

/// The method an exchange that presented NO login is performed under.
const UNAUTHENTICATED: &str = "unauthenticated";

/// The fixed sentence AWS words the refusal of a call naming an identity the caller has not
/// proven it may act for, spelled out here so the wire-visible wording is pinned by the test
/// rather than read back out of the code under test. Its one variable part is the
/// `IdentityId` the request itself carried.
fn forbidden_identity_message(identity_id: &str) -> String {
    format!("Access to Identity '{identity_id}' is forbidden.")
}

/// The fixed sentence a call presenting logins none of which is the named identity's is
/// refused with.
const UNMATCHED_LOGINS_MESSAGE: &str = "Logins don't match. Please include at least one \
                                        valid login for this identity or identity pool.";

/// The fixed sentence an UNAUTHENTICATED call to a pool that admits no unauthenticated
/// identity is refused with.
const UNAUTHENTICATED_ACCESS_MESSAGE: &str =
    "Unauthenticated access is not supported for this identity pool.";

/// One `Logins` entry: the provider name and the value presented under it.
type Login = (String, String);

/// The `GetOpenIdToken` request for one case. `Logins` is sent only when the case presents
/// an entry, so a case with none exercises the member's ABSENCE.
fn open_id_token_request(identity_id: &str, logins: &[Login]) -> Value {
    let mut request = Map::new();
    request.insert("IdentityId".to_string(), json!(identity_id));
    if !logins.is_empty() {
        let presented: Map<String, Value> = logins
            .iter()
            .map(|(provider, login)| (provider.clone(), json!(login)))
            .collect();
        request.insert("Logins".to_string(), Value::Object(presented));
    }
    Value::Object(request)
}

/// The `message` member of a refusal body.
fn error_message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message: {body}"))
        .to_string()
}

/// The identity token `provider` issues for `subject`: the value a `Logins` entry whose
/// provider's logins ARE identity tokens has to carry, naming that provider as its issuer.
fn id_token_of(provider: &str, subject: &str) -> String {
    identity_token(&json!({
        "iss": format!("https://{provider}"),
        "sub": subject,
        "token_use": "id",
        "exp": 4_102_444_800u64,
    }))
}

/// A pool configured with the three providers the rows present a login of, whose
/// `AllowUnauthenticatedIdentities` is `allow_unauthenticated`. Answers its minted id.
async fn pool(emulator: &Emulator, name: &str, allow_unauthenticated: bool) -> String {
    let created = emulator
        .ok(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": allow_unauthenticated,
                "DeveloperProviderName": DEVELOPER_PROVIDER,
                "SupportedLoginProviders": {PUBLIC_PROVIDER: "0123456789"},
                "CognitoIdentityProviders": [
                    {"ProviderName": USER_POOL_PROVIDER, "ClientId": "authzclient1"},
                ],
            }),
        )
        .await;
    created["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool returns an IdentityPoolId")
        .to_string()
}

/// Mint (or resolve) the identity of the backend-authenticated user `user`, answering its
/// `IdentityId` and the token the mint handed back — which is a login OF that identity,
/// presented back under this service's own provider name.
async fn developer_identity(emulator: &Emulator, pool_id: &str, user: &str) -> (String, String) {
    let minted = emulator
        .ok(
            "GetOpenIdTokenForDeveloperIdentity",
            &token_request(pool_id, &[(DEVELOPER_PROVIDER, user)], None, None),
        )
        .await;
    (
        minted["IdentityId"]
            .as_str()
            .expect("the developer mint answers an IdentityId")
            .to_string(),
        minted["Token"]
            .as_str()
            .expect("the developer mint answers a Token")
            .to_string(),
    )
}

/// One row of the authorization table: how the identity was reached, the identity itself, and
/// the login that PROVES it (absent for an identity no login reaches any more).
struct AuthorizationCase {
    case: &'static str,
    identity_id: String,
    proof: Option<Login>,
}

/// RULE: a token is minted only for a call that has proven the identity it names — a login
/// of that identity — so a call presenting none at all is refused as forbidden access to it
/// and one presenting another user's login as the mismatch it is, however the identity was
/// authenticated and whatever a merge left of it.
#[tokio::test]
async fn an_identity_a_login_reaches_is_not_minted_a_token_by_its_id_alone() {
    let emulator = Emulator::new();
    // The pool admits NO unauthenticated identity, which is the shape a pool serving only
    // backend- and provider-authenticated users is in; the unauthenticated path is its own
    // rule below.
    let pool_id = pool(&emulator, "open-id-token-authz", false).await;

    // The identity of a backend-authenticated user, and the token its own mint handed back.
    let (developer_identity_id, developer_token) =
        developer_identity(&emulator, &pool_id, "the-backend-user").await;

    // An identity reached through a public provider's opaque access token, and one reached
    // through a user pool's identity token.
    let public_login = "the-public-providers-access-token".to_string();
    let public_identity_id = emulator
        .identity(&pool_id, Some(json!({PUBLIC_PROVIDER: &public_login})))
        .await;
    let user_pool_login = id_token_of(USER_POOL_PROVIDER, "the-user-pool-user");
    let user_pool_identity_id = emulator
        .identity(&pool_id, Some(json!({USER_POOL_PROVIDER: &user_pool_login})))
        .await;

    // Two more backend-authenticated users, merged into one account: the merge leaves the
    // destination identity reached by no login of its own, while the survivor keeps both
    // users' logins. Neither is reachable by its id alone.
    let (_, _) = developer_identity(&emulator, &pool_id, "the-merge-source-user").await;
    let (merged_away, _) =
        developer_identity(&emulator, &pool_id, "the-merge-destination-user").await;
    let merged = emulator
        .ok(
            "MergeDeveloperIdentities",
            &json!({
                "IdentityPoolId": &pool_id,
                "DeveloperProviderName": DEVELOPER_PROVIDER,
                "SourceUserIdentifier": "the-merge-source-user",
                "DestinationUserIdentifier": "the-merge-destination-user",
            }),
        )
        .await;
    let survivor = merged["IdentityId"]
        .as_str()
        .expect("the merge answers the surviving IdentityId")
        .to_string();
    assert_ne!(
        survivor, merged_away,
        "the merge leaves two distinct records, got {survivor} for both"
    );
    // The survivor's own proof, minted after the merge for one of the two users it now is.
    let (_, survivor_token) =
        developer_identity(&emulator, &pool_id, "the-merge-destination-user").await;

    let rows = vec![
        AuthorizationCase {
            case: "an identity of the pool's own developer provider",
            identity_id: developer_identity_id,
            proof: Some((COGNITO_PROVIDER.to_string(), developer_token)),
        },
        AuthorizationCase {
            case: "an identity of a public provider",
            identity_id: public_identity_id,
            proof: Some((PUBLIC_PROVIDER.to_string(), public_login.clone())),
        },
        AuthorizationCase {
            case: "an identity of an Amazon Cognito user pool",
            identity_id: user_pool_identity_id,
            proof: Some((USER_POOL_PROVIDER.to_string(), user_pool_login.clone())),
        },
        AuthorizationCase {
            case: "the identity a merge left surviving",
            identity_id: survivor,
            proof: Some((COGNITO_PROVIDER.to_string(), survivor_token)),
        },
        AuthorizationCase {
            case: "the identity a merge merged away",
            identity_id: merged_away,
            proof: None,
        },
    ];

    // A login of NO user of this pool, and one of another user of it: neither names the
    // identity a row asks for a token for.
    let unknown_login: Login = (
        PUBLIC_PROVIDER.to_string(),
        "a-login-of-nobody-in-this-pool".to_string(),
    );

    for row in &rows {
        // (1) No `Logins` at all: nothing about the identity has been proven, and its id is
        // no secret, so no token is minted for it.
        let (status, refused) = emulator
            .call(OPERATION, &open_id_token_request(&row.identity_id, &[]))
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (CLIENT_ERROR_STATUS, NOT_AUTHORIZED),
            "case {:?}: a mint presenting no login must be refused, got {status} with {refused}",
            row.case
        );
        assert_eq!(
            error_message(row.case, &refused),
            forbidden_identity_message(&row.identity_id),
            "case {:?}: expected the forbidden-identity message, got {refused}",
            row.case
        );

        // (2) Logins that are not this identity's prove only that the caller holds some
        // other user's login, or none of this pool's at all.
        for presented in [
            unknown_login.clone(),
            (PUBLIC_PROVIDER.to_string(), public_login.clone()),
        ] {
            if row.proof.as_ref() == Some(&presented) {
                continue;
            }
            let (status, mismatched) = emulator
                .call(
                    OPERATION,
                    &open_id_token_request(&row.identity_id, std::slice::from_ref(&presented)),
                )
                .await;
            assert_eq!(
                (status, error_code(&mismatched).as_str()),
                (CLIENT_ERROR_STATUS, NOT_AUTHORIZED),
                "case {:?} presenting {:?}: a mint must be refused, got {status} with \
                 {mismatched}",
                row.case,
                presented.0
            );
            assert_eq!(
                error_message(row.case, &mismatched),
                UNMATCHED_LOGINS_MESSAGE,
                "case {:?} presenting {:?}: expected the login-mismatch message, got \
                 {mismatched}",
                row.case,
                presented.0
            );
        }

        // (3) The identity's OWN login is what the mint asks for, so the same call carrying
        // it is served — which is what makes the refusals above about the proof rather than
        // about the operation or the pool.
        let Some(proof) = row.proof.clone() else {
            continue;
        };
        let answered = emulator
            .ok(
                OPERATION,
                &open_id_token_request(&row.identity_id, std::slice::from_ref(&proof)),
            )
            .await;
        assert_eq!(
            answered["IdentityId"],
            json!(row.identity_id),
            "case {:?}: the served mint names the identity it was asked for, got {answered}",
            row.case
        );
        let token = answered["Token"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: a served mint answers a Token: {answered}", row.case))
            .to_string();
        let (_, claims) = jws_header_and_claims(row.case, &token);
        assert_eq!(
            claims["sub"],
            json!(row.identity_id),
            "case {:?}: the minted token names the identity as its subject, got {claims}",
            row.case
        );
        let methods: Vec<String> = claims["amr"]
            .as_array()
            .unwrap_or_else(|| panic!("case {:?}: amr is a list: {claims}", row.case))
            .iter()
            .map(|method| method.as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            methods.contains(&AUTHENTICATED.to_string())
                && !methods.contains(&UNAUTHENTICATED.to_string()),
            "case {:?}: a mint that presented a login is an authenticated one, got {methods:?}",
            row.case
        );
    }
}

/// RULE: a call presenting no login at all for an identity no login was ever linked to is
/// the UNAUTHENTICATED mint, which only a pool whose `AllowUnauthenticatedIdentities` admits
/// one serves — "identities from this identity pool and the associated IAM roles can only be
/// used with authenticated identity providers" otherwise
/// (`smithy_query(query="doc",shape="CreateIdentityPoolInput",member="AllowUnauthenticatedIdentities")`).
#[tokio::test]
async fn the_unauthenticated_mint_is_served_only_by_a_pool_that_admits_one() {
    let emulator = Emulator::new();
    let pool_name = "open-id-token-guests";
    let pool_id = emulator.pool(pool_name, true).await;
    // A guest identity: one `GetId` minted for a call presenting no login, so no login has
    // ever been linked to it and its id is the whole of what names it.
    let guest = emulator.identity(&pool_id, None).await;

    let served = emulator
        .ok(OPERATION, &open_id_token_request(&guest, &[]))
        .await;
    assert_eq!(
        served["IdentityId"],
        json!(guest),
        "a pool that admits unauthenticated identities mints for its guest, got {served}"
    );
    let token = served["Token"]
        .as_str()
        .expect("the served guest mint answers a Token")
        .to_string();
    let (_, claims) = jws_header_and_claims("a pool that admits guests", &token);
    assert_eq!(
        claims["amr"],
        json!([UNAUTHENTICATED]),
        "the guest's token is an unauthenticated one, got {claims}"
    );

    // The SAME identity in the SAME pool, once the pool stops admitting unauthenticated
    // identities: `UpdateIdentityPool` replaces the pool's configuration, so the only thing
    // the rows differ in is the flag the mint is decided against.
    emulator
        .ok(
            "UpdateIdentityPool",
            &json!({
                "IdentityPoolId": &pool_id,
                "IdentityPoolName": pool_name,
                "AllowUnauthenticatedIdentities": false,
            }),
        )
        .await;
    let (status, refused) = emulator
        .call(OPERATION, &open_id_token_request(&guest, &[]))
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (CLIENT_ERROR_STATUS, NOT_AUTHORIZED),
        "a pool admitting no unauthenticated identity mints no guest token, got {status} with \
         {refused}"
    );
    assert_eq!(
        error_message("a pool admitting no unauthenticated identity", &refused),
        UNAUTHENTICATED_ACCESS_MESSAGE,
        "expected the unauthenticated-access message, got {refused}"
    );

    // Admitted again, the same call is served again: what decided it is the pool's stored
    // flag and nothing the call carried.
    emulator
        .ok(
            "UpdateIdentityPool",
            &json!({
                "IdentityPoolId": &pool_id,
                "IdentityPoolName": pool_name,
                "AllowUnauthenticatedIdentities": true,
            }),
        )
        .await;
    let again = emulator
        .ok(OPERATION, &open_id_token_request(&guest, &[]))
        .await;
    assert_eq!(
        again["IdentityId"],
        json!(guest),
        "the readmitted pool mints for its guest again, got {again}"
    );
}
