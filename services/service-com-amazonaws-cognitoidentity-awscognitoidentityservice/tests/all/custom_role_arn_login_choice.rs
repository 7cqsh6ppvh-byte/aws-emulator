// SPDX-License-Identifier: CC0-1.0

//! WHICH login a request that names a `CustomRoleArn` is decided against, and so WHICH
//! refusal it carries when that login offers no choice of role.
//!
//! RULE: `CustomRoleArn` is "the role to be assumed when multiple roles were received in the
//! token from the identity provider"
//! (`smithy_query(query="doc",shape="GetCredentialsForIdentityInput",member="CustomRoleArn")`),
//! so naming one is a CHOICE among the roles ONE login's own provider offered, and the
//! exchange is decided against the login that choice would be read out of:
//!
//! * a value handed over under this service's OWN provider name is no identity provider's
//!   token — it is a token THIS service minted, passed through to the token service for the
//!   role the exchange resolves, and no mint of this service states a role claim in one — so
//!   such a request handed over no Cognito identity-provider token for the choice to be read
//!   from and is refused for the LOGIN it presented: the modelled `NotAuthorizedException`
//!   with AWS's fixed `Invalid login token. Not a Cognito token.`;
//! * a login that IS an identity provider's own credential, of a provider that offered the
//!   exchange no choice of role — neither a SAML provider nor one the pool holds a
//!   `RoleMappings` entry for — had one role to assume and nothing to choose between, so
//!   naming one is the bad input PARAMETER it is: the modelled `InvalidParameterException`
//!   with `Only SAML providers and providers with RoleMappings support custom role ARN.`, the
//!   refusal a request presenting NO login at all carries as well;
//! * a login that DOES offer a choice — a SAML provider's, whose assertion carries the roles
//!   the user may assume — is answered about the ROLE the request named rather than about
//!   naming one: the session is vended for a role that exchange was offered, and a role it was
//!   not is the authorization refusal that names it.
//!
//! Both fixed sentences are AWS's own wording for their error class, with no part taken from
//! the request or from stored state; which of the two an exchange is answered with is recorded
//! behaviour, the model ranking neither check.
//!
//! The rows span what the rule generalises over: how the token handed over was minted
//! (`GetOpenIdToken` for an unauthenticated identity, `GetOpenIdToken` for a federated one,
//! `GetOpenIdTokenForDeveloperIdentity` for a backend-authenticated one), the shape of the
//! `Logins` map (the token alone, the token beside a public-provider login), which role the
//! request names (one the pool itself configured, one the account holds that the pool does not
//! name, one the account does not hold at all) and which kind of login the request presents
//! (this service's own pass-through token, a public provider's credential, none at all, a SAML
//! provider's assertion).
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the same
//! `MultiServiceRouter` the production router builds, with the roles a vend assumes seeded
//! into the IAM store of that same engine.

use serde_json::{json, Map, Value};

use crate::developer_identity_tokens::token_request;
use crate::identity_pool_flow::{cognito_trust_policy, error_code, seeded_role_arn, Emulator};

/// The operation the rule is asserted at.
const OPERATION: &str = "GetCredentialsForIdentity";

/// The `Logins` provider name a token minted by THIS service is handed back under. Spelled as
/// a literal so the wire-visible name is pinned by the test rather than by the code under
/// test.
const COGNITO_IDENTITY_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The pool's own `DeveloperProviderName` — the "domain" its backend logins are made under.
const DEVELOPER_PROVIDER: &str = "login.example.backend";

/// A public login provider the fixture pool is fronted by: one of the names `GetId$Logins`
/// publishes, whose login is an opaque OAuth access token.
const PUBLIC_PROVIDER: &str = "graph.facebook.com";
const PUBLIC_LOGIN: &str = "an-oauth-access-token";

/// The status every refusal of this service travels with, whatever `@httpError` the shape it
/// answers is annotated with (`crate::service` owns that rule).
const REFUSED_STATUS: u16 = 400;

/// AWS's fixed sentences, spelled as literals so the wire-visible text is pinned by the test:
/// each is fixed text, with no part taken from the request or from stored state.
const NOT_A_COGNITO_TOKEN: &str = "Invalid login token. Not a Cognito token.";
const CUSTOM_ROLE_ARN_UNSUPPORTED: &str =
    "Only SAML providers and providers with RoleMappings support custom role ARN.";

/// How this service names the refusal of a role the exchange's own provider did not offer it:
/// fixed text around the ONE role ARN the request asked for
/// (`crate::state::custom_role_arn_not_in_token_message`).
fn not_in_token_message(role_arn: &str) -> String {
    format!("CustomRoleARN: {role_arn} is not present in the token in the cognito:roles claim")
}

/// A pool that mints tokens and vends credentials: it names the developer provider its backend
/// logins are made under and the public provider its federated logins are made under, and its
/// two roles are seeded into the IAM store of the same engine and configured on it. It holds
/// NO SAML provider and NO `RoleMappings` entry, so no login of it offers a choice of role.
/// Answers its `IdentityPoolId`.
async fn vending_pool(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .ok(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": true,
                "DeveloperProviderName": DEVELOPER_PROVIDER,
                "SupportedLoginProviders": {PUBLIC_PROVIDER: "0123456789"},
            }),
        )
        .await;
    let pool_id = created["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool answers an IdentityPoolId")
        .to_string();
    let authenticated =
        emulator.seed_role(&seeded_role_arn(name, "auth"), cognito_trust_policy(&pool_id));
    let unauthenticated = emulator.seed_role(
        &seeded_role_arn(name, "unauth"),
        cognito_trust_policy(&pool_id),
    );
    emulator
        .ok(
            "SetIdentityPoolRoles",
            &json!({
                "IdentityPoolId": &pool_id,
                "Roles": {
                    "authenticated": authenticated,
                    "unauthenticated": unauthenticated,
                },
            }),
        )
        .await;
    pool_id
}

/// How the identity a row presents a token of was authenticated, and so which mint handed that
/// token out.
#[derive(Clone, Copy)]
enum Mint {
    /// No login at all: an unauthenticated (guest) identity, whose token `GetOpenIdToken`
    /// mints.
    Guest,
    /// A login of the pool's public provider, whose token `GetOpenIdToken` mints.
    Federated,
    /// A developer user of the pool's own back end, whose token
    /// `GetOpenIdTokenForDeveloperIdentity` mints.
    Developer(&'static str),
}

/// The identity of `pool_id` a row is about, minted the way the row names.
async fn identity_of(emulator: &Emulator, pool_id: &str, how: Mint) -> String {
    match how {
        Mint::Guest => emulator.identity(pool_id, None).await,
        Mint::Federated => {
            emulator
                .identity(pool_id, Some(json!({PUBLIC_PROVIDER: PUBLIC_LOGIN})))
                .await
        }
        Mint::Developer(user) => {
            let minted = emulator
                .ok(
                    "GetOpenIdTokenForDeveloperIdentity",
                    &token_request(pool_id, &[(DEVELOPER_PROVIDER, user)], None, None),
                )
                .await;
            minted["IdentityId"]
                .as_str()
                .unwrap_or_else(|| panic!("the mint answers an IdentityId: {minted}"))
                .to_string()
        }
    }
}

/// A token of `identity_id`, minted the way the row names.
async fn mint(emulator: &Emulator, pool_id: &str, identity_id: &str, how: Mint) -> String {
    let minted = match how {
        Mint::Guest => {
            emulator
                .ok("GetOpenIdToken", &json!({"IdentityId": identity_id}))
                .await
        }
        Mint::Federated => {
            emulator
                .ok(
                    "GetOpenIdToken",
                    &json!({
                        "IdentityId": identity_id,
                        "Logins": {PUBLIC_PROVIDER: PUBLIC_LOGIN},
                    }),
                )
                .await
        }
        Mint::Developer(user) => {
            emulator
                .ok(
                    "GetOpenIdTokenForDeveloperIdentity",
                    &token_request(
                        pool_id,
                        &[(DEVELOPER_PROVIDER, user)],
                        Some(identity_id),
                        None,
                    ),
                )
                .await
        }
    };
    minted["Token"]
        .as_str()
        .unwrap_or_else(|| panic!("a mint answers a Token: {minted}"))
        .to_string()
}

/// The exchange itself: `GetCredentialsForIdentity` for `identity_id`, presenting `logins`
/// (absent when the row presents none) and the `CustomRoleArn` the row names.
async fn exchange(
    emulator: &Emulator,
    identity_id: &str,
    logins: Option<&Value>,
    custom_role_arn: Option<&str>,
) -> (u16, Value) {
    let mut request = Map::new();
    request.insert("IdentityId".to_string(), json!(identity_id));
    if let Some(logins) = logins {
        request.insert("Logins".to_string(), logins.clone());
    }
    if let Some(custom_role_arn) = custom_role_arn {
        request.insert("CustomRoleArn".to_string(), json!(custom_role_arn));
    }
    emulator.call(OPERATION, &Value::Object(request)).await
}

/// Assert that the exchange was refused with `code` and the sentence `message`, and vended
/// nothing.
fn assert_refused(case: &str, status: u16, body: &Value, code: &str, message: &str) {
    assert_eq!(
        status, REFUSED_STATUS,
        "case {case:?}: expected HTTP {REFUSED_STATUS} for a refused exchange, got {status} \
         with {body}"
    );
    let answered = error_code(body);
    assert!(
        answered.ends_with(code),
        "case {case:?}: expected {code}, got {answered:?} in {body}"
    );
    let actual = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        actual, message,
        "case {case:?}: expected the sentence {message:?}, got {actual:?} in {body}"
    );
    assert!(
        body.get("Credentials").is_none(),
        "case {case:?}: a refused exchange vends nothing, got {body}"
    );
}

/// Assert that the exchange was SERVED and carries the credential of a session.
fn assert_served(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 200,
        "case {case:?}: expected the HTTP 200 of a served exchange, got {status} with {body}"
    );
    for member in ["AccessKeyId", "SecretKey", "SessionToken", "Expiration"] {
        assert!(
            !body["Credentials"][member].is_null(),
            "case {case:?}: a served exchange carries Credentials.{member}, got {body}"
        );
    }
}

/// RULE: a request that names a `CustomRoleArn` while handing over a token of THIS service's
/// own mint presented no identity provider's token for the choice to be read from, so it is
/// refused for that login — whichever mint handed the token out, whatever else the map carries
/// and whichever role the request names.
#[tokio::test]
async fn naming_a_role_beside_a_pass_through_token_is_refused_for_the_login() {
    let emulator = Emulator::new();
    let pool_id = vending_pool(&emulator, "role-choice-login").await;

    // Which role the request names: one this pool itself configured, one the account holds
    // that the pool does not name, and one the account does not hold at all. None of them is a
    // role an identity provider of this pool offered, so the row is decided by the login
    // rather than by which of the three it is.
    let unnamed = emulator.seed_role(
        &seeded_role_arn("role-choice-login", "unnamed"),
        cognito_trust_policy(&pool_id),
    );
    let named_roles: Vec<(&str, String)> = vec![
        (
            "the pool's own authenticated role",
            seeded_role_arn("role-choice-login", "auth"),
        ),
        ("a seeded role the pool does not name", unnamed),
        (
            "a role the account does not hold",
            seeded_role_arn("role-choice-login", "absent"),
        ),
    ];

    // (case, how the identity was authenticated and so which mint handed out its token)
    let mints: Vec<(&str, Mint)> = vec![
        ("an unauthenticated identity's token", Mint::Guest),
        ("a federated identity's token", Mint::Federated),
        (
            "a developer-authenticated identity's token",
            Mint::Developer("backend-user"),
        ),
    ];

    for (mint_case, how) in &mints {
        let identity_id = identity_of(&emulator, &pool_id, *how).await;
        let token = mint(&emulator, &pool_id, &identity_id, *how).await;
        // The shapes the map takes: the pass-through token alone, and beside a login of the
        // public provider — which is itself a credential that offers no choice of role, so the
        // map carrying both is still decided for the pass-through token.
        let shapes: Vec<(&str, Value)> = vec![
            ("alone", json!({COGNITO_IDENTITY_PROVIDER: &token})),
            (
                "beside a public-provider login",
                json!({
                    COGNITO_IDENTITY_PROVIDER: &token,
                    PUBLIC_PROVIDER: PUBLIC_LOGIN,
                }),
            ),
        ];
        for (shape, logins) in &shapes {
            for (role_case, role_arn) in &named_roles {
                let case = format!("{mint_case}, {shape}, naming {role_case}");
                let (status, body) =
                    exchange(&emulator, &identity_id, Some(logins), Some(role_arn)).await;
                assert_refused(
                    &case,
                    status,
                    &body,
                    "NotAuthorizedException",
                    NOT_A_COGNITO_TOKEN,
                );
            }
            // The control: the SAME request without the member is served, so each row above
            // was refused for the choice it asked for and not for the login, the identity or
            // the pool's roles — and the refusals cost the token nothing.
            let case = format!("{mint_case}, {shape}, naming no role");
            let (status, body) = exchange(&emulator, &identity_id, Some(logins), None).await;
            assert_served(&case, status, &body);
        }
    }
}

/// RULE, the other side: a login that IS an identity provider's own credential, of a provider
/// that offered no choice of role, and a request presenting no login at all, are answered for
/// the bad input PARAMETER rather than for a login — nothing is wrong with what they
/// presented.
#[tokio::test]
async fn naming_a_role_with_no_provider_choice_is_refused_for_the_parameter() {
    let emulator = Emulator::new();
    let pool_id = vending_pool(&emulator, "role-choice-parameter").await;
    let role_arn = seeded_role_arn("role-choice-parameter", "auth");

    let federated = identity_of(&emulator, &pool_id, Mint::Federated).await;
    let guest = identity_of(&emulator, &pool_id, Mint::Guest).await;

    // (case, the identity, the logins presented)
    let rows: Vec<(&str, &str, Option<Value>)> = vec![
        (
            "a public-provider login",
            federated.as_str(),
            Some(json!({PUBLIC_PROVIDER: PUBLIC_LOGIN})),
        ),
        ("an empty Logins map", guest.as_str(), Some(json!({}))),
        ("no Logins member at all", guest.as_str(), None),
    ];

    for (case, identity_id, logins) in &rows {
        let (status, body) =
            exchange(&emulator, identity_id, logins.as_ref(), Some(&role_arn)).await;
        assert_refused(
            case,
            status,
            &body,
            "InvalidParameterException",
            CUSTOM_ROLE_ARN_UNSUPPORTED,
        );
        // The control: the same request without the member is served, so the row was refused
        // for the role it named rather than for what it presented.
        let (status, body) = exchange(&emulator, identity_id, logins.as_ref(), None).await;
        assert_served(&format!("{case}, naming no role"), status, &body);
    }
}

/// RULE, the positive side: a login that DOES carry a choice of roles — a SAML provider's,
/// whose assertion carries the roles the user may assume — is answered about the ROLE the
/// request named: a role that exchange was offered vends the session, and one it was not is
/// the authorization refusal that names the role asked for.
#[tokio::test]
async fn a_login_that_offers_a_choice_is_answered_about_the_role_it_named() {
    let emulator = Emulator::new();
    let name = "role-choice-saml";
    let saml_provider = format!(
        "arn:aws:iam::{}:saml-provider/role-choice",
        engine::emulator_account_id()
    );
    let pool_id = emulator
        .pool_with_roles_declaring(name, true, &[saml_provider.as_str()])
        .await;
    let logins = json!({&saml_provider: "a-saml-assertion"});
    let identity_id = emulator.identity(&pool_id, Some(logins.clone())).await;

    // A role this pool's configuration names, which is what the SAML exchange was offered
    // where its assertion states none of its own.
    let offered = seeded_role_arn(name, "auth");
    let (status, body) = exchange(&emulator, &identity_id, Some(&logins), Some(&offered)).await;
    assert_served("a SAML login naming a role it was offered", status, &body);

    // ...and a role that exchange was NOT offered is refused as the role it is, named in the
    // refusal — not as a member the request may not send and not as an invalid login.
    let withheld = emulator.seed_role(
        &seeded_role_arn(name, "withheld"),
        cognito_trust_policy(&pool_id),
    );
    let (status, body) = exchange(&emulator, &identity_id, Some(&logins), Some(&withheld)).await;
    assert_refused(
        "a SAML login naming a role it was not offered",
        status,
        &body,
        "NotAuthorizedException",
        &not_in_token_message(&withheld),
    );
}
