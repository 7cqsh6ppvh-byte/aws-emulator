// SPDX-License-Identifier: CC0-1.0

//! `IsAuthorizedWithToken`: the decision for a principal the REQUEST never names.
//!
//! The rule under test: an authorization call decides for the principal a token's
//! VERIFIED claims name — the token is a compact JWS, its issuer is one of the policy
//! store's identity sources, that issuer signed it, it is the kind of token the member it
//! arrived in takes, it was issued to a client the source accepts and the clock has not
//! run out on it — and the principal's id, its groups and its attributes then come from
//! those claims and from nowhere else. A token that fails any of those is refused with
//! `ValidationException`, never answered with a decision.
//!
//! Every token here is minted by the Amazon Cognito user-pool service mounted on the same
//! engine and signed with that pool's own key, so the signature check is the real one:
//! nothing in this suite hands the service a token it made up.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{self, error_code, fault_message};
// The OpenID Connect suite owns this test crate's builder for a token an issuer OUTSIDE
// this emulator minted, and the `exp` claim of a token the clock has not run out on.
use crate::oidc_identity_source_authorization::{live, token};

/// A password satisfying a default user pool's password policy.
const PASSWORD: &str = "Passw0rd!2024";

/// The entity type the identity sources in this suite generate principals as.
pub(crate) const PRINCIPAL_TYPE: &str = "App::User";

/// The entity type they map user-pool groups to.
pub(crate) const GROUP_TYPE: &str = "App::UserGroup";

/// The group a permit policy in this suite is written over.
pub(crate) const PERMITTED_GROUP: &str = "admins";

/// The refusal a presented token whose audience the identity source accepts none of is
/// answered with: ONE fixed sentence with no variable part, so a client can tell an
/// audience failure apart from every other validation failure by matching it, and the
/// rejected token's own audience is not reported back.
const AUDIENCE_NOT_ACCEPTED: &str = "Token audience claim contains no valid audience";

/// `bytes` as one base64url segment, unpadded, as a compact JWS carries it
/// (RFC 7515 §2).
pub(crate) fn base64url(bytes: &[u8]) -> String {
    aws_smithy_types::base64::encode(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// One base64url segment's bytes.
fn decode_base64url(segment: &str) -> Vec<u8> {
    let mut standard = segment.replace('-', "+").replace('_', "/");
    while !standard.len().is_multiple_of(4) {
        standard.push('=');
    }
    aws_smithy_types::base64::decode(&standard)
        .unwrap_or_else(|error| panic!("{segment:?} must be base64url: {error}"))
}

/// The three segments of a compact JWS.
fn segments(token: &str) -> (String, String, String) {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(
        parts.len(),
        3,
        "an issued token is three '.'-separated segments, got {token:?}"
    );
    (
        parts[0].to_string(),
        parts[1].to_string(),
        parts[2].to_string(),
    )
}

/// `token` with `claims` merged into its payload and its ORIGINAL signature kept: the
/// forgery a client makes when it wants claims the issuer never signed.
fn with_forged_claims(token: &str, claims: &Value) -> String {
    let (header, payload, signature) = segments(token);
    let mut forged: Value = serde_json::from_slice(&decode_base64url(&payload))
        .expect("an issued token's payload is JSON");
    for (claim, value) in claims.as_object().expect("the forged claims are an object") {
        forged
            .as_object_mut()
            .expect("the payload is an object")
            .insert(claim.clone(), value.clone());
    }
    format!(
        "{header}.{}.{signature}",
        base64url(forged.to_string().as_bytes())
    )
}

/// `token` with one byte of its signature changed, inside the base64url alphabet.
pub(crate) fn with_tampered_signature(token: &str) -> String {
    let (header, payload, signature) = segments(token);
    let mut characters: Vec<char> = signature.chars().collect();
    let last = characters.len() - 1;
    characters[last] = if characters[last] == 'A' { 'B' } else { 'A' };
    let tampered: String = characters.into_iter().collect();
    format!("{header}.{payload}.{tampered}")
}

/// A user signed in to a user pool: the pool, the app client and the identity the tokens
/// name, plus the tokens themselves.
pub(crate) struct SignedIn {
    pub(crate) user_pool_id: String,
    pub(crate) client_id: String,
    pub(crate) sub: String,
    pub(crate) access_token: String,
    pub(crate) id_token: String,
}

impl SignedIn {
    /// The principal entity id Verified Permissions generates for this identity:
    /// `<user pool id>|<sub>`.
    pub(crate) fn entity_id(&self) -> String {
        format!("{}|{}", self.user_pool_id, self.sub)
    }
}

/// Create an app client of `pool` that admin password sign-in is enabled for.
pub(crate) async fn app_client(router: &MultiServiceRouter, pool: &str, name: &str) -> String {
    harness::cognito(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": pool,
            "ClientName": name,
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
        }),
    )
    .await["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted app client id")
        .to_string()
}

/// Create `username` in `pool` with `attributes`, put it in `groups`, and sign it in
/// through `client`.
pub(crate) async fn sign_in(
    router: &MultiServiceRouter,
    pool: &str,
    client: &str,
    username: &str,
    groups: &[&str],
    attributes: &Value,
) -> SignedIn {
    let created = harness::cognito(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": pool,
            "Username": username,
            "UserAttributes": attributes,
        }),
    )
    .await;
    let sub = created["User"]["Attributes"]
        .as_array()
        .expect("the stored user attributes")
        .iter()
        .find(|attribute| attribute["Name"] == "sub")
        .and_then(|attribute| attribute["Value"].as_str())
        .expect("a generated sub")
        .to_string();
    harness::cognito(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": pool,
            "Username": username,
            "Password": PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    for group in groups {
        harness::cognito(
            router,
            "CreateGroup",
            &json!({ "UserPoolId": pool, "GroupName": group }),
        )
        .await;
        harness::cognito(
            router,
            "AdminAddUserToGroup",
            &json!({ "UserPoolId": pool, "Username": username, "GroupName": group }),
        )
        .await;
    }
    let result = reauthenticate(router, pool, client, username).await;
    SignedIn {
        user_pool_id: pool.to_string(),
        client_id: client.to_string(),
        sub,
        access_token: result.0,
        id_token: result.1,
    }
}

/// Sign `username` in again and return the `(access token, ID token)` the pool issues.
async fn reauthenticate(
    router: &MultiServiceRouter,
    pool: &str,
    client: &str,
    username: &str,
) -> (String, String) {
    let result = harness::cognito(
        router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": pool,
            "ClientId": client,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": PASSWORD },
        }),
    )
    .await;
    let token = |member: &str| {
        result["AuthenticationResult"][member]
            .as_str()
            .unwrap_or_else(|| panic!("a sign-in returns {member}, got {result}"))
            .to_string()
    };
    (token("AccessToken"), token("IdToken"))
}

/// Create an identity source for `pool` in `store`, accepting `client_ids` and mapping
/// groups to `group_entity_type` when one is given, and return its `identitySourceId`.
pub(crate) async fn identity_source(
    router: &MultiServiceRouter,
    store: &str,
    pool: &str,
    client_ids: &[&str],
    group_entity_type: Option<&str>,
) -> String {
    let mut cognito = json!({
        "userPoolArn": harness::user_pool_arn(harness::SIGNING_REGION, pool),
        "clientIds": client_ids,
    });
    if let Some(entity_type) = group_entity_type {
        cognito["groupConfiguration"] = json!({ "groupEntityType": entity_type });
    }
    harness::ok(
        router,
        "CreateIdentitySource",
        &json!({
            "policyStoreId": store,
            "principalEntityType": PRINCIPAL_TYPE,
            "configuration": { "cognitoUserPoolConfiguration": cognito },
        }),
    )
    .await["identitySourceId"]
        .as_str()
        .expect("a minted identitySourceId")
        .to_string()
}

/// The issuer a user pool's tokens claim, in the form the model documents for
/// `CognitoUserPoolConfigurationDetail$issuer`:
/// `https://cognito-idp.<region>.amazonaws.com/<user pool id>`.
pub(crate) fn pool_issuer(pool: &str) -> String {
    format!(
        "https://cognito-idp.{}.amazonaws.com/{pool}",
        harness::SIGNING_REGION
    )
}

/// The refusal a token-based authorization call answers when the policy store it addressed
/// has no identity source for the issuer the token claims.
pub(crate) fn no_identity_source_message(issuer: &str, store: &str) -> String {
    format!("Identity Source does not exist for issuer {issuer} in policy store {store}")
}

/// Store a static policy and return its `policyId`.
pub(crate) async fn policy(router: &MultiServiceRouter, store: &str, statement: String) -> String {
    harness::ok(
        router,
        "CreatePolicy",
        &json!({
            "policyStoreId": store,
            "definition": { "static": { "statement": statement } },
        }),
    )
    .await["policyId"]
        .as_str()
        .expect("a minted policyId")
        .to_string()
}

/// The `permit` policy this suite writes over a group: the group's members may read
/// [`DOCUMENT`].
pub(crate) fn group_permit(group_type: &str, pool: &str) -> String {
    format!(
        "permit(principal in {group_type}::\"{pool}|{PERMITTED_GROUP}\", \
         action == App::Action::\"read\", resource == App::Doc::\"{DOCUMENT}\");"
    )
}

/// The resource every request in this suite asks about.
pub(crate) const DOCUMENT: &str = "doc-1";

/// One `IsAuthorizedWithToken` request against `store`, carrying whatever token members
/// `tokens` names.
fn request(store: &str, tokens: Value) -> Value {
    let mut body = json!({
        "policyStoreId": store,
        "action": { "actionType": "App::Action", "actionId": "read" },
        "resource": { "entityType": "App::Doc", "entityId": DOCUMENT },
    });
    for (member, value) in tokens.as_object().expect("the token members are an object") {
        body[member.clone()] = value.clone();
    }
    body
}

/// What a row expects of the call.
enum Expected {
    /// A 200 carrying this decision for this principal entity id, determined by these
    /// policies.
    Decision {
        decision: &'static str,
        entity_id: String,
        determining: Vec<String>,
    },
    /// A 400 `ValidationException` whose message carries this clause.
    Refused(String),
    /// A 400 `ValidationException` whose message is EXACTLY this sentence: a refusal the
    /// service words as fixed text rather than as a reason composed about the token.
    RefusedExactly(&'static str),
    /// A 400 `ValidationException` whose `fieldList` names these request members.
    InvalidInput(Vec<&'static str>),
    /// A 404 `ResourceNotFoundException` for this resource: the call referenced something
    /// the policy store does not hold.
    NotFound {
        resource_type: &'static str,
        resource_id: String,
    },
}

/// A decision is made for the principal a verified token names, and a token that does not
/// verify is refused rather than decided.
#[tokio::test]
async fn a_decision_follows_the_claims_of_a_token_the_issuer_signed() {
    let (router, _engine) = harness::router_with_engine();

    // One pool with two app clients and two users — one in the permitted group, one in no
    // group — plus a SECOND pool nothing in the policy store references.
    let pool = harness::user_pool(&router, "avp-pool").await;
    let client = app_client(&router, &pool, "avp-client").await;
    let unlisted_client = app_client(&router, &pool, "unlisted-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let outsider = sign_in(&router, &pool, &client, "outsider", &[], &json!([])).await;
    let through_unlisted = reauthenticate(&router, &pool, &unlisted_client, "member").await;

    let foreign_pool = harness::user_pool(&router, "foreign-pool").await;
    let foreign_client = app_client(&router, &foreign_pool, "foreign-client").await;
    let foreign = sign_in(
        &router,
        &foreign_pool,
        &foreign_client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;

    let store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &store, &pool, &[&client], Some(GROUP_TYPE)).await;
    let permit = policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

    // The rows differ along what the rule generalises over: which member carried the
    // token, which identity it names, which pool and app client issued it, and what a
    // presenter changed about it after it was issued.
    let rows: Vec<(&str, Value, Expected)> = vec![
        (
            "a group member's identity token",
            request(&store, json!({ "identityToken": member.id_token })),
            Expected::Decision {
                decision: "ALLOW",
                entity_id: member.entity_id(),
                determining: vec![permit.clone()],
            },
        ),
        (
            "the same member's access token",
            request(&store, json!({ "accessToken": member.access_token })),
            Expected::Decision {
                decision: "ALLOW",
                entity_id: member.entity_id(),
                determining: vec![permit.clone()],
            },
        ),
        (
            "both of the member's tokens",
            request(
                &store,
                json!({
                    "accessToken": member.access_token,
                    "identityToken": member.id_token,
                }),
            ),
            Expected::Decision {
                decision: "ALLOW",
                entity_id: member.entity_id(),
                determining: vec![permit.clone()],
            },
        ),
        (
            "a non-member's identity token",
            request(&store, json!({ "identityToken": outsider.id_token })),
            Expected::Decision {
                decision: "DENY",
                entity_id: outsider.entity_id(),
                determining: Vec::new(),
            },
        ),
        (
            "a non-member's identity token with the group claim forged into it",
            request(
                &store,
                json!({
                    "identityToken": with_forged_claims(
                        &outsider.id_token,
                        &json!({ "cognito:groups": [PERMITTED_GROUP] }),
                    ),
                }),
            ),
            Expected::Refused("signature is invalid".to_string()),
        ),
        (
            "a member's identity token with its signature tampered with",
            request(
                &store,
                json!({ "identityToken": with_tampered_signature(&member.id_token) }),
            ),
            Expected::Refused("signature is invalid".to_string()),
        ),
        (
            "a member's access token with its signature tampered with",
            request(
                &store,
                json!({ "accessToken": with_tampered_signature(&member.access_token) }),
            ),
            Expected::Refused("signature is invalid".to_string()),
        ),
        (
            "an identity token from a user pool the policy store does not reference",
            request(&store, json!({ "identityToken": foreign.id_token })),
            Expected::NotFound {
                resource_type: "IDENTITY_SOURCE",
                resource_id: pool_issuer(&foreign_pool),
            },
        ),
        (
            "an identity token issued to an app client the identity source does not list",
            request(&store, json!({ "identityToken": through_unlisted.1 })),
            Expected::RefusedExactly(AUDIENCE_NOT_ACCEPTED),
        ),
        (
            "an access token issued to an app client the identity source does not list",
            request(&store, json!({ "accessToken": through_unlisted.0 })),
            Expected::RefusedExactly(AUDIENCE_NOT_ACCEPTED),
        ),
        (
            "an access token presented as the identity token",
            request(&store, json!({ "identityToken": member.access_token })),
            Expected::RefusedExactly(
                "Expected IdentityToken in the IdentityToken parameter but received AccessToken",
            ),
        ),
        (
            "an identity token presented as the access token",
            request(&store, json!({ "accessToken": member.id_token })),
            Expected::RefusedExactly(
                "Expected AccessToken in the AccessToken parameter but received IdentityToken",
            ),
        ),
        (
            "three segments that are not a token",
            request(&store, json!({ "identityToken": "aaaa.bbbb.cccc" })),
            Expected::Refused("base64url".to_string()),
        ),
        (
            "an unsecured token carrying the member's own claims",
            request(
                &store,
                json!({
                    "identityToken": format!(
                        "{}.{}.{}",
                        base64url(br#"{"alg":"none","typ":"JWT"}"#),
                        segments(&member.id_token).1,
                        base64url(b"signature"),
                    ),
                }),
            ),
            Expected::Refused("unsecured".to_string()),
        ),
        (
            "no token at all",
            request(&store, json!({})),
            Expected::InvalidInput(vec!["/accessToken", "/identityToken"]),
        ),
        (
            "two tokens naming two different principals",
            request(
                &store,
                json!({
                    "accessToken": outsider.access_token,
                    "identityToken": member.id_token,
                }),
            ),
            Expected::InvalidInput(vec!["/accessToken", "/identityToken"]),
        ),
        (
            "a Cedar-JSON entities payload that is no entity store",
            {
                let mut body = request(&store, json!({ "identityToken": member.id_token }));
                body["entities"] = json!({ "cedarJson": "{\"not\":\"a list\"}" });
                body
            },
            Expected::InvalidInput(vec!["/entities/cedarJson"]),
        ),
        (
            "an entity of the group type the identity source maps, for a token naming none",
            {
                let mut body = request(&store, json!({ "identityToken": outsider.id_token }));
                body["entities"] = json!({
                    "entityList": [{
                        "identifier": {
                            "entityType": GROUP_TYPE,
                            "entityId": format!("{pool}|{PERMITTED_GROUP}"),
                        },
                    }],
                });
                body
            },
            Expected::InvalidInput(vec!["/entities"]),
        ),
        (
            "an entity of the type the identity source itself generates",
            {
                let mut body = request(&store, json!({ "identityToken": member.id_token }));
                body["entities"] = json!({
                    "entityList": [{
                        "identifier": {
                            "entityType": PRINCIPAL_TYPE,
                            "entityId": member.entity_id(),
                        },
                    }],
                });
                body
            },
            Expected::InvalidInput(vec!["/entities"]),
        ),
    ];

    for (case, body, expected) in rows {
        let (status, answered) = harness::call(&router, "IsAuthorizedWithToken", &body).await;
        match expected {
            Expected::Decision {
                decision,
                entity_id,
                determining,
            } => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected a decision, got {status} with {answered}"
                );
                assert_eq!(
                    answered["decision"].as_str(),
                    Some(decision),
                    "case {case:?}: expected decision {decision}, got {answered}"
                );
                assert_eq!(
                    answered["principal"],
                    json!({ "entityType": PRINCIPAL_TYPE, "entityId": entity_id }),
                    "case {case:?}: expected the principal the token names, got {answered}"
                );
                let reported: Vec<String> = answered["determiningPolicies"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item["policyId"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(
                    reported, determining,
                    "case {case:?}: expected the determining policies {determining:?}, got \
                     {answered}"
                );
                assert_eq!(
                    answered["errors"],
                    json!([]),
                    "case {case:?}: a clean evaluation reports no errors, got {answered}"
                );
            }
            Expected::Refused(clause) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected a 400 ValidationException, got {status} with \
                     {answered}"
                );
                let message = fault_message(&answered);
                assert!(
                    message.contains(&clause),
                    "case {case:?}: expected a message carrying {clause:?}, got {message:?}"
                );
                assert!(
                    message.starts_with("Failed to verify "),
                    "case {case:?}: a token that does not verify is refused as such, got \
                     {message:?}"
                );
            }
            Expected::RefusedExactly(sentence) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected a 400 ValidationException, got {status} with \
                     {answered}"
                );
                assert_eq!(
                    fault_message(&answered),
                    sentence,
                    "case {case:?}: expected exactly {sentence:?}, got {answered}"
                );
            }
            Expected::InvalidInput(members) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected a 400 ValidationException, got {status} with \
                     {answered}"
                );
                let named: Vec<String> = answered["fieldList"]
                    .as_array()
                    .map(|fields| {
                        fields
                            .iter()
                            .filter_map(|field| field["path"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(
                    named, members,
                    "case {case:?}: expected fieldList to name {members:?}, got {answered}"
                );
            }
            Expected::NotFound {
                resource_type,
                resource_id,
            } => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?}: expected a 404 ResourceNotFoundException, got {status} \
                     with {answered}"
                );
                assert_eq!(
                    (
                        answered["resourceType"].as_str(),
                        answered["resourceId"].as_str()
                    ),
                    (Some(resource_type), Some(resource_id.as_str())),
                    "case {case:?}: expected the missing resource to be reported, got \
                     {answered}"
                );
                assert_eq!(
                    fault_message(&answered),
                    no_identity_source_message(&resource_id, &store),
                    "case {case:?}: a token whose issuer the addressed policy store has no \
                     identity source for is refused naming that issuer and that store"
                );
            }
        }
    }
}

/// A user pool's group claim is a HIERARCHY the principal is `in`, under the entity type
/// the identity source configures — or the service's own default where it configures none.
#[tokio::test]
async fn a_group_claim_maps_to_the_group_entity_type_the_source_configures() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "group-type-pool").await;
    let client = app_client(&router, &pool, "group-type-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;

    // The rows differ along what the source configures: an entity type of the store's own
    // namespace, and none at all — which is the documented `AWS::CognitoGroup` default.
    let rows: Vec<(&str, Option<&str>, &str)> = vec![
        ("a configured group entity type", Some(GROUP_TYPE), GROUP_TYPE),
        ("no group configuration", None, "AWS::CognitoGroup"),
    ];

    for (case, configured, expected_type) in rows {
        let store = harness::store_with_validation_off(&router).await;
        identity_source(&router, &store, &pool, &[&member.client_id], configured).await;
        let permit = policy(&router, &store, group_permit(expected_type, &pool)).await;
        let answered = harness::ok(
            &router,
            "IsAuthorizedWithToken",
            &request(&store, json!({ "identityToken": member.id_token })),
        )
        .await;
        assert_eq!(
            answered["decision"].as_str(),
            Some("ALLOW"),
            "case {case:?}: a policy over {expected_type} must match the token's group, got \
             {answered}"
        );
        assert_eq!(
            answered["determiningPolicies"][0]["policyId"].as_str(),
            Some(permit.as_str()),
            "case {case:?}: the group policy must be the determining one, got {answered}"
        );
    }
}

/// A claim is in force for exactly as long as a token carrying it is: a membership the
/// user pool has since changed applies only from the token it issues NEXT, and the token
/// already in a caller's hands keeps deciding as it did.
#[tokio::test]
async fn a_group_change_applies_only_to_a_reissued_token() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "reissue-pool").await;
    let client = app_client(&router, &pool, "reissue-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &store, &pool, &[&client], Some(GROUP_TYPE)).await;
    policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

    let decision = |token: String| {
        let router = &router;
        let store = store.clone();
        async move {
            harness::ok(
                router,
                "IsAuthorizedWithToken",
                &request(&store, json!({ "identityToken": token })),
            )
            .await["decision"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }
    };

    assert_eq!(
        decision(member.id_token.clone()).await,
        "ALLOW",
        "case the member's own token: a group member is permitted"
    );

    harness::cognito(
        &router,
        "AdminRemoveUserFromGroup",
        &json!({ "UserPoolId": pool, "Username": "member", "GroupName": PERMITTED_GROUP }),
    )
    .await;

    assert_eq!(
        decision(member.id_token.clone()).await,
        "ALLOW",
        "case the token issued before the removal: its claims are what the decision follows"
    );
    let (_, reissued) = reauthenticate(&router, &pool, &client, "member").await;
    assert_ne!(
        reissued, member.id_token,
        "case the reissued token: the pool must issue a new token to carry new claims"
    );
    assert_eq!(
        decision(reissued).await,
        "DENY",
        "case the token issued after the removal: the membership is gone from its claims"
    );
}

/// Every other claim of a verified token is an ATTRIBUTE of the principal it names, so a
/// policy conditioned on one reads it off the principal — and the scope claim, which
/// travels as one space-delimited string, is the set of scopes it lists.
#[tokio::test]
async fn a_policy_over_a_claim_reads_it_from_the_principals_attributes() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "claims-pool").await;
    let client = app_client(&router, &pool, "claims-client").await;
    let listed = sign_in(
        &router,
        &pool,
        &client,
        "listed",
        &[],
        &json!([{ "Name": "email", "Value": "listed@example.test" }]),
    )
    .await;
    let other = sign_in(
        &router,
        &pool,
        &client,
        "other",
        &[],
        &json!([{ "Name": "email", "Value": "other@example.test" }]),
    )
    .await;

    let email_store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &email_store, &pool, &[&client], Some(GROUP_TYPE)).await;
    policy(
        &router,
        &email_store,
        format!(
            "permit(principal, action == App::Action::\"read\", \
             resource == App::Doc::\"{DOCUMENT}\") \
             when {{ principal.email == \"listed@example.test\" }};"
        ),
    )
    .await;
    // A second store, because a policy reading a claim ONE kind of token carries would
    // otherwise report an in-band evaluation error on every request carrying the other.
    let scope_store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &scope_store, &pool, &[&client], Some(GROUP_TYPE)).await;
    policy(
        &router,
        &scope_store,
        format!(
            "permit(principal, action == App::Action::\"read\", \
             resource == App::Doc::\"{DOCUMENT}\") \
             when {{ principal.scope.contains(\"aws.cognito.signin.user.admin\") }};"
        ),
    )
    .await;

    // The rows differ along which claim the decision turns on and which token carries it:
    // an ID token's string attribute, the same token for an identity the policy does not
    // name, and an access token's `scope` SET.
    let rows: Vec<(&str, &String, Value, &str)> = vec![
        (
            "an ID token whose email claim the policy names",
            &email_store,
            json!({ "identityToken": listed.id_token }),
            "ALLOW",
        ),
        (
            "an ID token whose email claim it does not",
            &email_store,
            json!({ "identityToken": other.id_token }),
            "DENY",
        ),
        (
            "an access token whose scope claim the policy reads as a set",
            &scope_store,
            json!({ "accessToken": other.access_token }),
            "ALLOW",
        ),
    ];

    for (case, store, tokens, expected) in rows {
        let answered =
            harness::ok(&router, "IsAuthorizedWithToken", &request(store, tokens)).await;
        assert_eq!(
            answered["decision"].as_str(),
            Some(expected),
            "case {case:?}: expected {expected}, got {answered}"
        );
        assert_eq!(
            answered["errors"],
            json!([]),
            "case {case:?}: the claim the policy reads is an attribute of the principal, so \
             nothing errors: {answered}"
        );
    }
}

/// A token's issuer is matched against the identity sources of the policy store the request
/// ADDRESSED, so a store holding no source for that issuer refuses the call as a missing
/// identity source and names BOTH halves of that reference: the issuer the token claims and
/// the store that was searched. The store itself stays usable — a token from an issuer it
/// does cover decides as it did before the refusal and as it does after.
#[tokio::test]
async fn an_issuer_with_no_identity_source_is_refused_naming_the_issuer_and_the_store() {
    let (router, _engine) = harness::router_with_engine();

    // One pool a store's identity source names, and two pools no store references — so a
    // row below differs from the covered call in the `iss` claim alone.
    let home_pool = harness::user_pool(&router, "home-pool").await;
    let home_client = app_client(&router, &home_pool, "home-client").await;
    let home = sign_in(
        &router,
        &home_pool,
        &home_client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let second_pool = harness::user_pool(&router, "second-pool").await;
    let second_client = app_client(&router, &second_pool, "second-client").await;
    let second = sign_in(
        &router,
        &second_pool,
        &second_client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let third_pool = harness::user_pool(&router, "third-pool").await;
    let third_client = app_client(&router, &third_pool, "third-client").await;
    let third = sign_in(
        &router,
        &third_pool,
        &third_client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;

    // Three stores, each with its own minted id: one covering the home pool, one holding
    // no identity source at all, and one whose source for the home pool was deleted.
    let covered = harness::store_with_validation_off(&router).await;
    identity_source(
        &router,
        &covered,
        &home_pool,
        &[&home_client],
        Some(GROUP_TYPE),
    )
    .await;
    let permit = policy(&router, &covered, group_permit(GROUP_TYPE, &home_pool)).await;
    let sourceless = harness::store_with_validation_off(&router).await;
    let emptied = harness::store_with_validation_off(&router).await;
    let deleted_source = identity_source(
        &router,
        &emptied,
        &home_pool,
        &[&home_client],
        Some(GROUP_TYPE),
    )
    .await;
    harness::ok(
        &router,
        "DeleteIdentitySource",
        &json!({ "policyStoreId": emptied, "identitySourceId": deleted_source }),
    )
    .await;

    let covered_decision = |token: String| {
        let router = &router;
        let store = covered.clone();
        async move {
            harness::ok(
                router,
                "IsAuthorizedWithToken",
                &request(&store, json!({ "identityToken": token })),
            )
            .await
        }
    };

    // The control, before any refusal: the store decides for the issuer it does hold.
    let before = covered_decision(home.id_token.clone()).await;
    assert_eq!(
        (
            before["decision"].as_str(),
            before["determiningPolicies"][0]["policyId"].as_str()
        ),
        (Some("ALLOW"), Some(permit.as_str())),
        "case the covered issuer before the refusals: expected ALLOW on {permit}, got {before}"
    );

    // The rows differ along what the rule generalises over: which member carried the token,
    // which issuer minted it, and WHY the addressed store holds no source for that issuer —
    // it covers another pool, it holds no source at all, or the source it held was deleted.
    let rows: Vec<(&str, &String, Value, String)> = vec![
        (
            "an identity token from a pool the store does not cover",
            &covered,
            json!({ "identityToken": second.id_token }),
            pool_issuer(&second_pool),
        ),
        (
            "the same identity's access token from that pool",
            &covered,
            json!({ "accessToken": second.access_token }),
            pool_issuer(&second_pool),
        ),
        (
            "both tokens from that pool",
            &covered,
            json!({
                "accessToken": second.access_token,
                "identityToken": second.id_token,
            }),
            pool_issuer(&second_pool),
        ),
        (
            "an identity token from a third pool, naming a different issuer",
            &covered,
            json!({ "identityToken": third.id_token }),
            pool_issuer(&third_pool),
        ),
        (
            "the covered pool's own token against a store holding no identity source",
            &sourceless,
            json!({ "identityToken": home.id_token }),
            pool_issuer(&home_pool),
        ),
        (
            "an access token against a store holding no identity source",
            &sourceless,
            json!({ "accessToken": third.access_token }),
            pool_issuer(&third_pool),
        ),
        (
            "a token whose issuer's identity source was deleted from the store",
            &emptied,
            json!({ "identityToken": home.id_token }),
            pool_issuer(&home_pool),
        ),
    ];

    for (case, store, tokens, issuer) in rows {
        let (status, answered) =
            harness::call(&router, "IsAuthorizedWithToken", &request(store, tokens)).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected a 404 ResourceNotFoundException, got {status} with \
             {answered}"
        );
        let message = fault_message(&answered);
        assert_eq!(
            message,
            no_identity_source_message(&issuer, store),
            "case {case:?}: expected the issuer and the addressed store to be named, got \
             {message:?}"
        );
        assert_eq!(
            (
                answered["resourceType"].as_str(),
                answered["resourceId"].as_str()
            ),
            (Some("IDENTITY_SOURCE"), Some(issuer.as_str())),
            "case {case:?}: expected the missing identity source to be reported as the \
             issuer, got {answered}"
        );
    }

    // The control again: a refusal decided nothing and consumed nothing, so the store still
    // decides for the issuer it holds a source for.
    let after = covered_decision(home.id_token.clone()).await;
    assert_eq!(
        (
            after["decision"].as_str(),
            after["determiningPolicies"][0]["policyId"].as_str()
        ),
        (Some("ALLOW"), Some(permit.as_str())),
        "case the covered issuer after the refusals: expected ALLOW on {permit}, got {after}"
    );
}

/// What a row of the entity-kind table expects of the slice it sends.
enum Slice {
    /// The slice is carried into the evaluation, which decides as it does without it.
    Carried,
    /// The call is refused with a 400 `ValidationException` naming `/entities`.
    Refused,
}

/// One `entityList` slice carrying a single entity of `entity_type` named `entity_id`,
/// described by whatever `described` names of `attributes`, `parents` and `tags`.
fn listed_entity(entity_type: &str, entity_id: &str, described: Value) -> Value {
    let mut item = json!({
        "identifier": { "entityType": entity_type, "entityId": entity_id },
    });
    for (member, value) in described
        .as_object()
        .expect("the described members are an object")
    {
        item[member.clone()] = value.clone();
    }
    json!({ "entityList": [item] })
}

/// The same single-entity slice in `entities`' other arm: Cedar's own entity JSON, where
/// the entity is described under Cedar's `attrs`, `parents` and `tags` keys.
fn cedar_json_entity(entity_type: &str, entity_id: &str, described: Value) -> Value {
    let mut entity = json!({
        "uid": { "type": entity_type, "id": entity_id },
        "attrs": {},
        "parents": [],
    });
    for (member, value) in described
        .as_object()
        .expect("the described members are an object")
    {
        entity[member.clone()] = value.clone();
    }
    json!({ "cedarJson": Value::Array(vec![entity]).to_string() })
}

/// Send one `IsAuthorizedWithToken` call carrying `entities` and assert what the row
/// expects of it: either the slice is carried into the evaluation, which decides by
/// `permit` as it does without the slice, or the call is refused naming `/entities`.
async fn assert_slice(
    router: &MultiServiceRouter,
    case: &str,
    store: &str,
    id_token: &str,
    permit: &str,
    entities: Value,
    expected: Slice,
) {
    let mut body = request(store, json!({ "identityToken": id_token }));
    body["entities"] = entities;
    let (status, answered) = harness::call(router, "IsAuthorizedWithToken", &body).await;
    match expected {
        Slice::Carried => {
            assert_eq!(
                status, 200,
                "case {case:?}: the slice carries only resource and action entities, so it is \
                 evaluated, got {status} with {answered}"
            );
            assert_eq!(
                answered["decision"].as_str(),
                Some("ALLOW"),
                "case {case:?}: expected the token's own decision, got {answered}"
            );
            assert_eq!(
                answered["determiningPolicies"][0]["policyId"].as_str(),
                Some(permit),
                "case {case:?}: expected {permit} to determine the decision, got {answered}"
            );
        }
        Slice::Refused => {
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
            );
            let named: Vec<String> = answered["fieldList"]
                .as_array()
                .map(|fields| {
                    fields
                        .iter()
                        .filter_map(|field| field["path"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                named,
                vec!["/entities".to_string()],
                "case {case:?}: expected fieldList to name /entities, got {answered}"
            );
        }
    }
}

/// The `entities` slice of a call that takes its principal from a TOKEN carries only
/// resource and action entities.
///
/// The rule under test: a principal entity is this call's to build out of the token, so an
/// entity whose type the policy store knows as a principal type — the entity type the
/// identity source generates principals as, or the one it maps their groups to — is
/// refused; and an action entity is NAMED rather than described, so one supplying
/// attributes, parent entities or tags is refused, while one carrying its identifier and
/// entity type alone is carried like any resource entity. An action's entity type is the
/// form the model gives it (`ActionType`'s pattern `^Action$|^.+::Action$`), so both the
/// namespaced and the bare spelling are action entities.
///
/// The rows differ along what the rule generalises over: which kind of entity the slice
/// carries, which of `attributes`/`parents`/`tags` describes it, how its type is spelled,
/// and which arm of `EntitiesDefinition` the request sent it in.
#[tokio::test]
async fn an_entities_slice_of_a_token_call_carries_only_resource_and_action_entities() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "entity-kind-pool").await;
    let client = app_client(&router, &pool, "entity-kind-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;

    let store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &store, &pool, &[&client], Some(GROUP_TYPE)).await;
    let permit = policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

    let rows: Vec<(&str, Value, Slice)> = vec![
        (
            "a resource entity carrying attributes",
            listed_entity(
                "App::Doc",
                DOCUMENT,
                json!({ "attributes": { "owner": { "string": "member" } } }),
            ),
            Slice::Carried,
        ),
        (
            "a resource entity carrying parents and tags",
            listed_entity(
                "App::Doc",
                DOCUMENT,
                json!({
                    "parents": [{ "entityType": "App::Folder", "entityId": "shared" }],
                    "tags": { "class": { "string": "public" } },
                }),
            ),
            Slice::Carried,
        ),
        (
            "an entity of a type nothing in the store declares as a principal",
            listed_entity(
                "App::Album",
                "holiday",
                json!({ "attributes": { "public": { "boolean": true } } }),
            ),
            Slice::Carried,
        ),
        (
            "an action entity carrying only its identifier and entity type",
            listed_entity("App::Action", "read", json!({})),
            Slice::Carried,
        ),
        (
            "an action entity carrying attributes",
            listed_entity(
                "App::Action",
                "read",
                json!({ "attributes": { "risk": { "long": 1 } } }),
            ),
            Slice::Refused,
        ),
        (
            "an action entity carrying parent entities",
            listed_entity(
                "App::Action",
                "read",
                json!({ "parents": [{ "entityType": "App::Action", "entityId": "readers" }] }),
            ),
            Slice::Refused,
        ),
        (
            "an action entity carrying tags",
            listed_entity(
                "App::Action",
                "read",
                json!({ "tags": { "class": { "string": "public" } } }),
            ),
            Slice::Refused,
        ),
        (
            "an action entity of the bare Action type carrying attributes",
            listed_entity(
                "Action",
                "read",
                json!({ "attributes": { "risk": { "long": 1 } } }),
            ),
            Slice::Refused,
        ),
        (
            "an entity of the type the identity source generates",
            listed_entity(
                PRINCIPAL_TYPE,
                &member.entity_id(),
                json!({ "attributes": { "admin": { "boolean": true } } }),
            ),
            Slice::Refused,
        ),
        (
            "an entity of the group type the identity source maps",
            listed_entity(GROUP_TYPE, &format!("{pool}|{PERMITTED_GROUP}"), json!({})),
            Slice::Refused,
        ),
        (
            "a resource entity in the Cedar-JSON arm",
            cedar_json_entity("App::Doc", DOCUMENT, json!({ "attrs": { "owner": "member" } })),
            Slice::Carried,
        ),
        (
            "an action entity carrying only its uid in the Cedar-JSON arm",
            cedar_json_entity("App::Action", "read", json!({})),
            Slice::Carried,
        ),
        (
            "an action entity carrying attributes in the Cedar-JSON arm",
            cedar_json_entity("App::Action", "read", json!({ "attrs": { "risk": 1 } })),
            Slice::Refused,
        ),
        (
            "an action entity carrying parents in the Cedar-JSON arm",
            cedar_json_entity(
                "App::Action",
                "read",
                json!({ "parents": [{ "type": "App::Action", "id": "readers" }] }),
            ),
            Slice::Refused,
        ),
        (
            "a principal of the identity source's own type in the Cedar-JSON arm",
            cedar_json_entity(PRINCIPAL_TYPE, &member.entity_id(), json!({})),
            Slice::Refused,
        ),
    ];

    for (case, entities, expected) in rows {
        assert_slice(
            &router,
            case,
            &store,
            &member.id_token,
            &permit,
            entities,
            expected,
        )
        .await;
    }
}

/// A Cedar schema with one namespace whose single action declares, in its `appliesTo`, the
/// entity types that are PRINCIPALS of it and the ones that are its RESOURCES — the place
/// a policy store says which of its entity types name principals.
///
/// `App::Reviewer` is declared on both sides on purpose: a type that is the resource of
/// some action is a legitimate resource entity, whatever else it may be the principal of.
fn kinds_schema() -> String {
    serde_json::to_string(&json!({
        "App": {
            "entityTypes": {
                "User": { "memberOfTypes": ["UserGroup"] },
                "UserGroup": {},
                "Admin": {},
                "Reviewer": {},
                "Doc": {},
            },
            "actions": {
                "read": {
                    "appliesTo": {
                        "principalTypes": ["User", "Admin", "Reviewer"],
                        "resourceTypes": ["Doc", "Reviewer"],
                    },
                },
            },
        },
    }))
    .expect("the schema document serializes")
}

/// The policy store's SCHEMA is the other place it declares which entity types name
/// principals, so the same rule covers a principal type no identity source generates.
///
/// The rule under test: an entity whose type the store's schema declares as an action's
/// principal — and not as any action's resource — is refused, while a type the schema
/// declares as a resource is carried, and an action the schema declares is still carried
/// only when it is named rather than described.
///
/// The rows differ along what the schema says about the type the slice carries: principal
/// only, principal and resource, resource only, the identity source's own type, and the
/// action the schema declares.
#[tokio::test]
async fn a_type_the_stores_schema_declares_only_as_a_principal_cannot_be_supplied() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "schema-kind-pool").await;
    let client = app_client(&router, &pool, "schema-kind-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;

    let store = harness::store_with_validation_off(&router).await;
    harness::ok(
        &router,
        "PutSchema",
        &json!({
            "policyStoreId": store,
            "definition": { "cedarJson": kinds_schema() },
        }),
    )
    .await;
    identity_source(&router, &store, &pool, &[&client], Some(GROUP_TYPE)).await;
    let permit = policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

    let rows: Vec<(&str, Value, Slice)> = vec![
        (
            "a type the schema declares only as a principal",
            listed_entity(
                "App::Admin",
                "root",
                json!({ "attributes": { "admin": { "boolean": true } } }),
            ),
            Slice::Refused,
        ),
        (
            "that same type in the Cedar-JSON arm",
            cedar_json_entity("App::Admin", "root", json!({})),
            Slice::Refused,
        ),
        (
            "a type the schema declares as a principal AND as a resource",
            listed_entity(
                "App::Reviewer",
                "rev-1",
                json!({ "attributes": { "level": { "long": 2 } } }),
            ),
            Slice::Carried,
        ),
        (
            "a type the schema declares only as a resource",
            listed_entity(
                "App::Doc",
                DOCUMENT,
                json!({ "attributes": { "owner": { "string": "member" } } }),
            ),
            Slice::Carried,
        ),
        (
            "the type the identity source generates, which the schema declares too",
            listed_entity(PRINCIPAL_TYPE, &member.entity_id(), json!({})),
            Slice::Refused,
        ),
        (
            "the action the schema declares, carrying only its identifier",
            listed_entity("App::Action", "read", json!({})),
            Slice::Carried,
        ),
        (
            "the action the schema declares, carrying attributes",
            listed_entity(
                "App::Action",
                "read",
                json!({ "attributes": { "risk": { "long": 1 } } }),
            ),
            Slice::Refused,
        ),
    ];

    for (case, entities, expected) in rows {
        assert_slice(
            &router,
            case,
            &store,
            &member.id_token,
            &permit,
            entities,
            expected,
        )
        .await;
    }
}

/// One row of the audience table: the clients the identity source lists, the token the
/// call presents and the member it presents it in.
struct Audience {
    case: &'static str,
    /// The app clients the identity source's `clientIds` names.
    listed: Vec<String>,
    /// The request member the token arrives in — `accessToken` or `identityToken`.
    member: &'static str,
    /// The token itself, issued to one app client of the pool.
    token: String,
    /// Whether the source accepts the client that token was issued to.
    accepted: bool,
}

/// A token whose audience is none the identity source accepts is refused with ONE fixed
/// sentence, and that sentence reports nothing the token claimed.
///
/// The rule under test: a presented token is usable only when the client it was issued to
/// is one the identity source lists, a source listing none accepts any client of its
/// issuer, and the refusal is always the same fixed `ValidationException` message —
/// whichever member carried the token and however many clients the source lists — with no
/// variable part, so neither the rejected audience nor the accepted ones are disclosed.
///
/// The rows differ along what the rule generalises over: how many clients the source lists
/// (none, one, two), which of them the token was issued to (a listed one, the second
/// listed one, none of them) and which member carried it.
#[tokio::test]
async fn an_audience_the_source_does_not_list_is_refused_with_one_fixed_sentence() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "audience-pool").await;
    let first = app_client(&router, &pool, "audience-client-one").await;
    let second = app_client(&router, &pool, "audience-client-two").await;
    let unlisted = app_client(&router, &pool, "audience-client-unlisted").await;

    // One identity in the permitted group, signed in through each of the three app
    // clients: the tokens differ in their audience claim and in nothing else.
    let member = sign_in(
        &router,
        &pool,
        &first,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let through_first = (member.access_token.clone(), member.id_token.clone());
    let through_second = reauthenticate(&router, &pool, &second, "member").await;
    let through_unlisted = reauthenticate(&router, &pool, &unlisted, "member").await;

    let row = |case: &'static str,
               listed: &[&String],
               member: &'static str,
               token: &String,
               accepted: bool| Audience {
        case,
        listed: listed.iter().map(|id| (*id).clone()).collect(),
        member,
        token: token.clone(),
        accepted,
    };
    let rows: Vec<Audience> = vec![
        row(
            "one listed client, its own identity token",
            &[&first],
            "identityToken",
            &through_first.1,
            true,
        ),
        row(
            "one listed client, an identity token from another",
            &[&first],
            "identityToken",
            &through_unlisted.1,
            false,
        ),
        row(
            "one listed client, an access token from another",
            &[&first],
            "accessToken",
            &through_unlisted.0,
            false,
        ),
        row(
            "two listed clients, an identity token from the second of them",
            &[&first, &second],
            "identityToken",
            &through_second.1,
            true,
        ),
        row(
            "two listed clients, an access token from the second of them",
            &[&first, &second],
            "accessToken",
            &through_second.0,
            true,
        ),
        row(
            "two listed clients, an identity token from neither",
            &[&first, &second],
            "identityToken",
            &through_unlisted.1,
            false,
        ),
        row(
            "two listed clients, an access token from neither",
            &[&first, &second],
            "accessToken",
            &through_unlisted.0,
            false,
        ),
        row(
            "a listed client the token was not issued to, the other way round",
            &[&unlisted],
            "identityToken",
            &through_first.1,
            false,
        ),
        // An empty list accepts any client of the issuer, which is what it means on the
        // wire: `CognitoUserPoolConfiguration$clientIds` is an optional member.
        row(
            "a source listing no client at all, an identity token",
            &[],
            "identityToken",
            &through_unlisted.1,
            true,
        ),
        row(
            "a source listing no client at all, an access token",
            &[],
            "accessToken",
            &through_unlisted.0,
            true,
        ),
    ];

    for Audience {
        case,
        listed,
        member: token_member,
        token,
        accepted,
    } in rows
    {
        let store = harness::store_with_validation_off(&router).await;
        let listed_ids: Vec<&str> = listed.iter().map(String::as_str).collect();
        identity_source(&router, &store, &pool, &listed_ids, Some(GROUP_TYPE)).await;
        let permit = policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

        let mut tokens = serde_json::Map::new();
        tokens.insert(token_member.to_string(), json!(token));
        let body = request(&store, Value::Object(tokens));
        let (status, answered) = harness::call(&router, "IsAuthorizedWithToken", &body).await;

        if accepted {
            assert_eq!(
                (status, answered["decision"].as_str()),
                (200, Some("ALLOW")),
                "case {case:?}: a token from a client the source accepts decides, got {status} \
                 with {answered}"
            );
            assert_eq!(
                answered["determiningPolicies"][0]["policyId"].as_str(),
                Some(permit.as_str()),
                "case {case:?}: the group policy must be the determining one, got {answered}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
        );
        let message = fault_message(&answered);
        assert_eq!(
            message, AUDIENCE_NOT_ACCEPTED,
            "case {case:?}: expected exactly {AUDIENCE_NOT_ACCEPTED:?}, got {message:?}"
        );
        let whole = answered.to_string();
        for client in [&first, &second, &unlisted] {
            assert!(
                !whole.contains(client.as_str()),
                "case {case:?}: an audience refusal discloses no app client id, got {answered}"
            );
        }
        let named: Vec<String> = answered["fieldList"]
            .as_array()
            .map(|fields| {
                fields
                    .iter()
                    .filter_map(|field| field["path"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            named,
            vec![format!("/{token_member}")],
            "case {case:?}: expected fieldList to name the member the token arrived in, got \
             {answered}"
        );
    }
}

/// The two request members a token may arrive in, each with the name the API spells it
/// with in a refusal — `IsAuthorizedWithToken$accessToken` ("Must be an access token")
/// and `$identityToken` ("Must be an ID token"), the only two members either token
/// operation reads a token from.
const TOKEN_MEMBERS: [(&str, &str); 2] = [
    ("accessToken", "AccessToken"),
    ("identityToken", "IdentityToken"),
];

/// The sentence a token presented in the member the OTHER kind belongs in is refused
/// with: fixed text whose only variable parts are the member the token arrived in (named
/// as the kind that member takes) and the kind the token's own `token_use` claim says it
/// is. Nothing read off the token — no claim value, no client, no pool — appears in it.
fn wrong_member_sentence(member: &str, received: &str) -> String {
    format!("Expected {member} in the {member} parameter but received {received}")
}

/// One case: the member a token arrives in, the token itself — of the OTHER kind — and
/// the kind that token claims to be.
struct WrongMember<'a> {
    case: &'a str,
    /// The request member the token is presented in.
    member: &'a str,
    /// The token, as the pool really issued it.
    token: &'a str,
    /// The kind its `token_use` claim names, as a refusal spells it.
    received: &'a str,
}

/// A token presented in the member the OTHER kind of token belongs in is refused as the
/// wrong MEMBER — not as a token that failed to verify.
///
/// The two classes share status 400 and `ValidationException`, so the message is the only
/// thing a client can tell them apart by: "move the token to the other member" is a caller
/// mistake that re-sending fixes, where a signature, issuer or expiry failure is not. The
/// rows differ along what the rule generalises over: which member carried the token (both
/// directions), the operation that read it (the single-request call and the batch) and the
/// identity it names (a principal the store's policy would have ALLOWed and one it would
/// have DENIED — both are refused, because the member decides before any policy does).
#[tokio::test]
async fn a_token_in_the_member_of_the_other_kind_is_refused_as_the_wrong_member() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "avp-wrong-member-pool").await;
    let client = app_client(&router, &pool, "avp-wrong-member-client").await;
    let member = sign_in(
        &router,
        &pool,
        &client,
        "member",
        &[PERMITTED_GROUP],
        &json!([]),
    )
    .await;
    let outsider = sign_in(&router, &pool, &client, "outsider", &[], &json!([])).await;

    let store = harness::store_with_validation_off(&router).await;
    identity_source(&router, &store, &pool, &[&client], Some(GROUP_TYPE)).await;
    policy(&router, &store, group_permit(GROUP_TYPE, &pool)).await;

    let rows = [
        WrongMember {
            case: "a group member's ID token in the access-token member",
            member: "accessToken",
            token: &member.id_token,
            received: "IdentityToken",
        },
        WrongMember {
            case: "a group member's access token in the identity-token member",
            member: "identityToken",
            token: &member.access_token,
            received: "AccessToken",
        },
        WrongMember {
            case: "an ID token of a principal in no group, in the access-token member",
            member: "accessToken",
            token: &outsider.id_token,
            received: "IdentityToken",
        },
        WrongMember {
            case: "an access token of a principal in no group, in the identity-token member",
            member: "identityToken",
            token: &outsider.access_token,
            received: "AccessToken",
        },
    ];

    for WrongMember {
        case,
        member: token_member,
        token,
        received,
    } in rows
    {
        let expected_member = TOKEN_MEMBERS
            .iter()
            .find(|(wire, _)| *wire == token_member)
            .map(|(_, reported)| *reported)
            .unwrap_or_else(|| panic!("case {case:?}: {token_member} is a token member"));
        let expected = wrong_member_sentence(expected_member, received);

        let mut tokens = serde_json::Map::new();
        tokens.insert(token_member.to_string(), json!(token));
        let single = request(&store, Value::Object(tokens.clone()));
        let mut batched = json!({
            "policyStoreId": store,
            "requests": [{
                "action": { "actionType": "App::Action", "actionId": "read" },
                "resource": { "entityType": "App::Doc", "entityId": DOCUMENT },
            }],
        });
        for (name, value) in &tokens {
            batched[name.clone()] = value.clone();
        }

        for (operation, body) in [
            ("IsAuthorizedWithToken", &single),
            ("BatchIsAuthorizedWithToken", &batched),
        ] {
            let (status, answered) = harness::call(&router, operation, body).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?} through {operation}: expected a 400 ValidationException, got \
                 {status} with {answered}"
            );
            let message = fault_message(&answered);
            assert_eq!(
                message, expected,
                "case {case:?} through {operation}: expected exactly {expected:?}, got \
                 {message:?}"
            );
            assert!(
                !message.starts_with("Failed to verify "),
                "case {case:?} through {operation}: a token in the wrong member is not a token \
                 that failed to verify, got {message:?}"
            );
            assert_eq!(
                harness::field_list(&answered),
                vec![(format!("/{token_member}"), expected.clone())],
                "case {case:?} through {operation}: expected fieldList to name the member the \
                 token arrived in, got {answered}"
            );
            let whole = answered.to_string();
            for secret in [token, pool.as_str(), client.as_str()] {
                assert!(
                    !whole.contains(secret),
                    "case {case:?} through {operation}: the refusal reports nothing read off \
                     the request, got {answered}"
                );
            }
        }
    }
}

/// The three sources one issuer gets below, each as `(principalEntityType,
/// groupConfiguration.groupEntityType)`: a token is judged by the source that accepts the
/// client it was issued to, so the pair the answer reports — the principal's entity type
/// and the group type the determining policy is written over — is what says WHICH source
/// governed the call.
const SOURCE_TYPES: [(&str, &str); 3] = [
    (PRINCIPAL_TYPE, GROUP_TYPE),
    ("App::Admin", "App::AdminGroup"),
    ("App::Service", "App::ServiceGroup"),
];

/// Create an identity source for `pool` in `store` that accepts `client_ids`, generates
/// principals of `principal_type` and maps the pool's groups to `group_type`; prove the
/// store persisted it by reading it back, and return its id.
async fn typed_source(
    router: &MultiServiceRouter,
    store: &str,
    pool: &str,
    client_ids: &[&str],
    (principal_type, group_type): (&str, &str),
) -> String {
    let created = harness::ok(
        router,
        "CreateIdentitySource",
        &json!({
            "policyStoreId": store,
            "principalEntityType": principal_type,
            "configuration": {
                "cognitoUserPoolConfiguration": {
                    "userPoolArn": harness::user_pool_arn(harness::SIGNING_REGION, pool),
                    "clientIds": client_ids,
                    "groupConfiguration": { "groupEntityType": group_type },
                }
            },
        }),
    )
    .await;
    let identity_source_id = created["identitySourceId"]
        .as_str()
        .expect("a minted identitySourceId")
        .to_string();
    let read_back = harness::ok(
        router,
        "GetIdentitySource",
        &json!({ "policyStoreId": store, "identitySourceId": identity_source_id }),
    )
    .await;
    assert_eq!(
        (
            read_back["principalEntityType"].as_str(),
            read_back["configuration"]["cognitoUserPoolConfiguration"]["groupConfiguration"]
                ["groupEntityType"]
                .as_str(),
        ),
        (Some(principal_type), Some(group_type)),
        "the source a decision is read under must be the persisted one, got {read_back}"
    );
    identity_source_id
}

/// Put `username` in [`PERMITTED_GROUP`] and return the tokens the pool issues it through
/// `client` afterwards, so the token carries the group claim.
async fn in_group_through(
    router: &MultiServiceRouter,
    pool: &str,
    client: &str,
    username: &str,
) -> (String, String) {
    harness::cognito(
        router,
        "AdminAddUserToGroup",
        &json!({ "UserPoolId": pool, "Username": username, "GroupName": PERMITTED_GROUP }),
    )
    .await;
    reauthenticate(router, pool, client, username).await
}

/// What one presented token must be judged as, when the store holds several identity
/// sources for its issuer.
enum Judged {
    /// By the source generating this principal entity type, which the token's identity
    /// carries this entity id under, and whose group mapping makes this policy the
    /// determining one.
    By {
        principal_type: &'static str,
        entity_id: String,
        determining: String,
    },
    /// By none of them: no source for the issuer accepts the client the token was issued
    /// to, so the call is refused rather than decided.
    AudienceRefused,
}

/// A presented token is judged by the identity source of its issuer that ACCEPTS the
/// client the token was issued to — not by whichever source for that issuer the store
/// happens to hold first.
///
/// A policy store may hold several identity sources naming one issuer, and they may differ
/// in the clients they accept, the principal entity type they generate and the entity type
/// they map the issuer's groups to. The source that processes a token is the one that takes
/// it in the member it arrived in and accepts its client, and everything the decision takes
/// from a source — the principal's type, the type its groups map to, and the entity types
/// the request's own `entities` may not supply — is THAT source's.
///
/// The rows differ along what the rule generalises over: which of three sources for one
/// issuer accepts the token's client (the one holding the first, the middle and the last
/// position of the store's own ordering), which member carried the token, the operation
/// that read it (the single-request call and the batch), and a client no source accepts.
/// Each table runs against two stores whose sources were created in OPPOSITE orders, so a
/// judgement that followed the store's ordering rather than the token's client shows up as
/// two different answers to one row.
#[tokio::test]
async fn a_token_is_judged_by_the_source_for_its_issuer_that_accepts_its_client() {
    let (router, _engine) = harness::router_with_engine();
    let pool = harness::user_pool(&router, "avp-shared-issuer-pool").await;

    // One app client per source, plus one no source lists at all.
    let mut clients: Vec<String> = Vec::new();
    for name in ["first", "middle", "last", "unlisted"] {
        clients.push(app_client(&router, &pool, &format!("avp-{name}-client")).await);
    }

    // One user per app client, each in the permitted group, so the client a token was
    // issued to is the only thing that differs between the rows. The first sign-in creates
    // the group; the rest join it and are issued their tokens afterwards.
    let mut callers: Vec<SignedIn> = Vec::new();
    for (index, client) in clients.iter().enumerate() {
        let username = format!("user-{index}");
        let groups: &[&str] = if index == 0 { &[PERMITTED_GROUP] } else { &[] };
        let signed = sign_in(&router, &pool, client, &username, groups, &json!([])).await;
        let signed = if index == 0 {
            signed
        } else {
            let (access_token, id_token) =
                in_group_through(&router, &pool, client, &username).await;
            SignedIn {
                access_token,
                id_token,
                ..signed
            }
        };
        callers.push(signed);
    }

    // Two stores holding the SAME three sources for this one pool, created in opposite
    // orders. Each store also holds one policy per source's group type, so which policy
    // determines a decision says which source the token was read under.
    let mut stores: Vec<(&str, String, Vec<String>)> = Vec::new();
    for (creation_order, order) in [("ascending", [0_usize, 1, 2]), ("descending", [2, 1, 0])] {
        let store = harness::store_with_validation_off(&router).await;
        for index in order {
            typed_source(
                &router,
                &store,
                &pool,
                &[clients[index].as_str()],
                SOURCE_TYPES[index],
            )
            .await;
        }
        let mut permits = Vec::new();
        for (_, group_type) in SOURCE_TYPES {
            permits.push(policy(&router, &store, group_permit(group_type, &pool)).await);
        }
        stores.push((creation_order, store, permits));
    }

    for (creation_order, store, permits) in &stores {
        let mut rows: Vec<(String, &str, &str, Judged)> = Vec::new();
        for (index, (principal_type, _)) in SOURCE_TYPES.into_iter().enumerate() {
            for (member, token) in [
                ("identityToken", &callers[index].id_token),
                ("accessToken", &callers[index].access_token),
            ] {
                rows.push((
                    format!("a token in {member} issued to the client only source {index} lists"),
                    member,
                    token.as_str(),
                    Judged::By {
                        principal_type,
                        entity_id: callers[index].entity_id(),
                        determining: permits[index].clone(),
                    },
                ));
            }
        }
        for (member, token) in [
            ("identityToken", &callers[3].id_token),
            ("accessToken", &callers[3].access_token),
        ] {
            rows.push((
                format!("a token in {member} issued to a client no source of the issuer lists"),
                member,
                token.as_str(),
                Judged::AudienceRefused,
            ));
        }

        for (row, member, token, judged) in rows {
            let mut tokens = serde_json::Map::new();
            tokens.insert(member.to_string(), json!(token));
            let single = request(store, Value::Object(tokens.clone()));
            let mut batched = json!({
                "policyStoreId": store,
                "requests": [{
                    "action": { "actionType": "App::Action", "actionId": "read" },
                    "resource": { "entityType": "App::Doc", "entityId": DOCUMENT },
                }],
            });
            for (name, value) in &tokens {
                batched[name.clone()] = value.clone();
            }

            for (operation, body) in [
                ("IsAuthorizedWithToken", &single),
                ("BatchIsAuthorizedWithToken", &batched),
            ] {
                let case =
                    format!("{row}, in a store whose sources were created in {creation_order} \
                             order, through {operation}");
                let (status, answered) = harness::call(&router, operation, body).await;
                match &judged {
                    Judged::By {
                        principal_type,
                        entity_id,
                        determining,
                    } => {
                        assert_eq!(
                            status, 200,
                            "case {case:?}: expected a decision, got {status} with {answered}"
                        );
                        assert_eq!(
                            answered["principal"],
                            json!({ "entityType": principal_type, "entityId": entity_id }),
                            "case {case:?}: expected the principal the accepting source \
                             generates, got {answered}"
                        );
                        let result = if operation == "IsAuthorizedWithToken" {
                            answered.clone()
                        } else {
                            answered["results"][0].clone()
                        };
                        assert_eq!(
                            result["decision"].as_str(),
                            Some("ALLOW"),
                            "case {case:?}: the policy over the accepting source's group type \
                             must permit, got {answered}"
                        );
                        let reported: Vec<String> = result["determiningPolicies"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| {
                                        item["policyId"].as_str().map(str::to_string)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        assert_eq!(
                            reported,
                            vec![determining.clone()],
                            "case {case:?}: expected the policy over the accepting source's \
                             group type to be the determining one, got {answered}"
                        );
                    }
                    Judged::AudienceRefused => {
                        assert_eq!(
                            (status, error_code(&answered).as_str()),
                            (400, "ValidationException"),
                            "case {case:?}: expected a 400 ValidationException, got {status} \
                             with {answered}"
                        );
                        assert_eq!(
                            fault_message(&answered),
                            AUDIENCE_NOT_ACCEPTED,
                            "case {case:?}: expected exactly {AUDIENCE_NOT_ACCEPTED:?}, got \
                             {answered}"
                        );
                    }
                }
            }
        }

        // The entity types an `entities` payload may not supply are the GOVERNING source's
        // own: a call presenting the middle source's token may supply neither that source's
        // principal type nor the type it maps the pool's groups to.
        for entity_type in [SOURCE_TYPES[1].0, SOURCE_TYPES[1].1] {
            let mut body = request(store, json!({ "identityToken": callers[1].id_token }));
            body["entities"] = json!({
                "entityList": [{
                    "identifier": {
                        "entityType": entity_type,
                        "entityId": callers[1].entity_id(),
                    },
                }],
            });
            let (status, answered) = harness::call(&router, "IsAuthorizedWithToken", &body).await;
            let case = format!(
                "an entity of {entity_type}, the type the accepting source owns, in a store \
                 whose sources were created in {creation_order} order"
            );
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
            );
            let named: Vec<String> = harness::field_list(&answered)
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            assert_eq!(
                named,
                vec!["/entities".to_string()],
                "case {case:?}: expected fieldList to name the entities member, got {answered}"
            );
        }
    }
}

/// The issuer two OpenID Connect sources of one store below both name.
const SHARED_OIDC_ISSUER: &str = "https://oidc.example.net/shared-tenant";

/// One OpenID Connect source of [`SHARED_OIDC_ISSUER`]: the principal entity type it
/// generates, the prefix its entity ids carry, the claim it reads its principal out of and
/// the one client whose ID tokens it accepts.
struct OidcSource {
    principal_type: &'static str,
    prefix: &'static str,
    principal_claim: &'static str,
    client_id: &'static str,
}

/// The two sources, differing in every dimension a source decides about a token it
/// trusts the issuer of.
const SHARED_ISSUER_SOURCES: [OidcSource; 2] = [
    OidcSource {
        principal_type: "Ext::User",
        prefix: "ProviderOne",
        principal_claim: "sub",
        client_id: "client-one",
    },
    OidcSource {
        principal_type: "Ext::Admin",
        prefix: "ProviderTwo",
        principal_claim: "preferred_username",
        client_id: "client-two",
    },
];

/// The same rule for an OpenID Connect issuer: a store may hold several sources naming one
/// `issuer` and processing the same token member, and the client the token was issued to is
/// what picks the one it is read under — so the claim that names its principal, the prefix
/// its entity id carries and its entity type are all that source's.
///
/// The rows differ along what the rule generalises over: which of the two sources accepts
/// the token's audience, a client neither accepts, and a member neither source processes.
#[tokio::test]
async fn an_oidc_token_is_judged_by_the_source_for_its_issuer_that_accepts_its_audience() {
    let router = harness::router();
    let store = harness::store_with_validation_off(&router).await;

    // The subject and the preferred username of ONE identity, so what differs between the
    // rows is which source reads the token rather than who presented it.
    let subject = "carlos";
    let preferred_username = "carlos.p";

    let mut permits: Vec<String> = Vec::new();
    for source in &SHARED_ISSUER_SOURCES {
        harness::ok(
            &router,
            "CreateIdentitySource",
            &json!({
                "policyStoreId": store,
                "principalEntityType": source.principal_type,
                "configuration": {
                    "openIdConnectConfiguration": {
                        "issuer": SHARED_OIDC_ISSUER,
                        "entityIdPrefix": source.prefix,
                        "tokenSelection": {
                            "identityTokenOnly": {
                                "principalIdClaim": source.principal_claim,
                                "clientIds": [source.client_id],
                            }
                        },
                    }
                },
            }),
        )
        .await;
        let claimed = if source.principal_claim == "sub" {
            subject
        } else {
            preferred_username
        };
        permits.push(
            policy(
                &router,
                &store,
                format!(
                    "permit(principal == {}::\"{}|{claimed}\", \
                     action == App::Action::\"read\", \
                     resource == App::Doc::\"{DOCUMENT}\");",
                    source.principal_type, source.prefix
                ),
            )
            .await,
        );
    }

    let claims = |audience: &str| {
        json!({
            "iss": SHARED_OIDC_ISSUER,
            "aud": audience,
            "sub": subject,
            "preferred_username": preferred_username,
            "exp": live(),
        })
    };

    for (index, source) in SHARED_ISSUER_SOURCES.iter().enumerate() {
        let case = format!("an ID token issued to {}", source.client_id);
        let claimed = if source.principal_claim == "sub" {
            subject
        } else {
            preferred_username
        };
        let answered = harness::ok(
            &router,
            "IsAuthorizedWithToken",
            &request(
                &store,
                json!({ "identityToken": token(&claims(source.client_id)) }),
            ),
        )
        .await;
        assert_eq!(
            answered["principal"],
            json!({
                "entityType": source.principal_type,
                "entityId": format!("{}|{claimed}", source.prefix),
            }),
            "case {case:?}: expected the principal the accepting source's own claim and \
             prefix name, got {answered}"
        );
        assert_eq!(
            answered["decision"].as_str(),
            Some("ALLOW"),
            "case {case:?}: the policy over that principal must permit, got {answered}"
        );
        assert_eq!(
            answered["determiningPolicies"][0]["policyId"].as_str(),
            Some(permits[index].as_str()),
            "case {case:?}: expected the accepting source's own policy to determine, got \
             {answered}"
        );
    }

    let (status, answered) = harness::call(
        &router,
        "IsAuthorizedWithToken",
        &request(
            &store,
            json!({ "identityToken": token(&claims("client-three")) }),
        ),
    )
    .await;
    let case = "an ID token issued to a client neither source accepts";
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
    );
    assert_eq!(
        fault_message(&answered),
        AUDIENCE_NOT_ACCEPTED,
        "case {case:?}: expected exactly {AUDIENCE_NOT_ACCEPTED:?}, got {answered}"
    );

    // The member still discriminates: neither source processes an access token, so the
    // store holds no identity source for the issuer of one presented as such.
    let (status, answered) = harness::call(
        &router,
        "IsAuthorizedWithToken",
        &request(
            &store,
            json!({ "accessToken": token(&claims(SHARED_ISSUER_SOURCES[0].client_id)) }),
        ),
    )
    .await;
    let case = "an access token of an issuer both sources process ID tokens of";
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected a 404 ResourceNotFoundException, got {status} with {answered}"
    );
    assert_eq!(
        fault_message(&answered),
        no_identity_source_message(SHARED_OIDC_ISSUER, &store),
        "case {case:?}: expected the sentence naming the issuer and the store, got {answered}"
    );
}
