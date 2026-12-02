// SPDX-License-Identifier: CC0-1.0

//! The ISSUER a policy store's Amazon Cognito user-pool identity source REPORTS, across the
//! verifiedpermissions / cognito-idp boundary.
//!
//! Two services over one engine, so this is a router suite: the pool and the tokens it mints
//! belong to the Amazon Cognito user pools service (signing name `cognito-idp`), and the
//! identity source that points at that pool belongs to Verified Permissions
//! (`verifiedpermissions`). Only a cross-service suite can see both sides of the one value.
//!
//! The RULE the rows assert, one level above the recorded case:
//!
//! > The OIDC issuer one service reports for ANOTHER service's resource is the issuer that
//! > resource publishes, read from the service that owns it — so the `issuer` a Cognito
//! > user-pool identity source reports, and the discovery URL reported under it, are the
//! > issuer the named pool stamps into the `iss` claim of every token it mints, and the
//! > discovery document is served there. One pool has ONE issuer, whichever side of the
//! > emulator is asked.
//!
//! `CognitoUserPoolConfigurationDetail$issuer` is "the OpenID Connect (OIDC) `issuer` ID of
//! the Amazon Cognito user pool" and `IdentitySourceDetails$discoveryUrl` "the well-known URL
//! that points to this user pool's OIDC discovery endpoint"
//! (`smithy_query(query="shape",shape="CognitoUserPoolConfigurationDetail,IdentitySourceDetails")`,
//! verifiedpermissions model) — both are statements about the POOL. What a pool puts in `iss`
//! is token content no Cognito model describes, and the pool publishes it at an address this
//! emulator answers on, which is what every URL this emulator hands a caller to fetch later
//! carries (`AGENTS.md`).
//!
//! The rows span what the rule generalises over: the DEPLOYMENT the pool lives on (an
//! emulator served on a port, reached at its own endpoint and reached through this service's
//! regional host, and an emulator served on no port at all, where the pool publishes the
//! documented regional form), WHICH of the store's two user-pool sources is read, WHICH read
//! reports it (`GetIdentitySource`'s `configuration` and its deprecated `details`, and
//! `ListIdentitySources`), and WHICH token of the pool the reported issuer is compared
//! against (the identity and the access token of an admin sign-in, and the identity token of
//! a client sign-in). Beside them: a source pointing at an OIDC provider OUTSIDE the emulator
//! keeps the issuer the write named, and a source whose pool is GONE falls back to the form
//! derived from the stored ARN, which is the member the model still requires.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

// The base64url coding of a JOSE segment and the claim set of a compact JWS are this test
// target's own (`crate::cognito_group_role_mapping`), read from there rather than written a
// second time.
use crate::cognito_group_role_mapping::claims_of;

/// The Region every call below is signed for, and so the Region the pools live in.
const REGION: &str = "us-west-2";

/// The base URL the emulator reports as its endpoint on the SERVED deployments
/// (`MultiServiceRouter::set_url_base`), and its `host[:port]`.
const SERVED_BASE: &str = "https://127.0.0.1:9297";
const SERVED_AUTHORITY: &str = "127.0.0.1:9297";

/// A password satisfying a default user pool's password policy.
const PASSWORD: &str = "Str0ng-Passw0rd!";

/// The user every pool of this suite signs in.
const USERNAME: &str = "issuer-user";

/// The Cedar entity type the identity sources generate principals as.
const PRINCIPAL_TYPE: &str = "Ledger::Member";

/// The path under an issuer its OpenID Connect discovery document is published at (RFC 8414
/// §3), which is the locator `discoveryUrl` is that path of.
const OPENID_CONFIGURATION: &str = "/.well-known/openid-configuration";

/// An OIDC provider OUTSIDE this emulator, as a write names one: `issuer` is "the issuer URL
/// of an OIDC identity provider" the store trusts, taken as given.
const FOREIGN_ISSUER: &str = "https://accounts.example.test/realm-7";

/// This service's published endpoint host in [`REGION`] — the address a client that resolves
/// AWS's own hostnames reaches a pool at, and the host a pool with no endpoint of this
/// emulator to publish names in its issuer.
fn published_host() -> String {
    format!("cognito-idp.{REGION}.amazonaws.com")
}

/// What one request answered.
struct Answer {
    status: u16,
    body: Value,
    text: String,
}

/// The emulator this suite drives: Verified Permissions and the user pools service over ONE
/// shared engine, served at `served_base` — `None` for a deployment served on no port at all,
/// which is what the runtime reports for an emulator with no data port.
fn build_router(served_base: Option<&str>) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification belongs to the emulator, not to this check.
    router.set_request_authentication(false);
    if let Some(base) = served_base {
        router.set_url_base(EndpointUrl::parse(base).expect("the suite's served base parses"));
    }
    router.register_service(
        service_com_amazonaws_verifiedpermissions_verifiedpermissions::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Dispatch one request with the host, path, headers and body given.
async fn dispatch(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    Answer { status, body, text }
}

/// A credential scope naming `signing_name`, which is what routes a call to that service and
/// says which Region it belongs to. The signature itself is never checked here.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 \
         Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One awsJson1_1 call to the user pools service, on the endpoint `host` addresses, which
/// must be served.
async fn cognito(router: &MultiServiceRouter, host: &str, operation: &str, body: &Value) -> Value {
    let target = format!("AWSCognitoIdentityProviderService.{operation}");
    let authorization = credential_scope("cognito-idp");
    let answer = dispatch(
        router,
        host,
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &target),
            ("authorization", &authorization),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "{operation} on {host} must be served, got {} with {:?}",
        answer.status, answer.text
    );
    answer.body
}

/// One awsJson1_0 call to Verified Permissions, which must be served.
async fn avp(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let target = format!("VerifiedPermissions.{operation}");
    let authorization = credential_scope("verifiedpermissions");
    let answer = dispatch(
        router,
        &format!("verifiedpermissions.{REGION}.amazonaws.com"),
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &target),
            ("authorization", &authorization),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "{operation} must be served, got {} with {:?}",
        answer.status, answer.text
    );
    answer.body
}

/// An ANONYMOUS GET of `url`, addressed at the authority the URL itself names — which is what
/// a relying party does with a locator the emulator published for it to fetch.
async fn fetch(router: &MultiServiceRouter, case: &str, url: &str) -> Answer {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url:?} must be an https URL"));
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    dispatch(router, authority, "GET", path, &[], Vec::new()).await
}

/// A required, non-empty string at the JSON pointer `pointer` of `body`.
fn at(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a non-empty string at {pointer:?}, got {body}")
        })
}

/// One pool of this suite: its id, the ARN an identity source names it by, and an app client
/// that both sign-in flows are enabled for.
struct Pool {
    id: String,
    arn: String,
    client: String,
}

/// Create a pool named `name` through the endpoint `host`, with an app client and one
/// confirmed user, and report what a source and a sign-in need of it.
async fn seed_pool(router: &MultiServiceRouter, host: &str, name: &str) -> Pool {
    let created = cognito(router, host, "CreateUserPool", &json!({ "PoolName": name })).await;
    let id = at(name, &created, "/UserPool/Id");
    let arn = at(name, &created, "/UserPool/Arn");
    let client = cognito(
        router,
        host,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": &id,
            "ClientName": format!("{name}-app"),
            "ExplicitAuthFlows": [
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await;
    let client = at(name, &client, "/UserPoolClient/ClientId");
    cognito(
        router,
        host,
        "AdminCreateUser",
        &json!({ "UserPoolId": &id, "Username": USERNAME, "MessageAction": "SUPPRESS" }),
    )
    .await;
    cognito(
        router,
        host,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": &id,
            "Username": USERNAME,
            "Password": PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    Pool { id, arn, client }
}

/// The `iss` claim of every token a sign-in through `pool` mints, each labelled by the token
/// it was read out of.
async fn minted_issuers(
    router: &MultiServiceRouter,
    host: &str,
    pool: &Pool,
) -> Vec<(&'static str, String)> {
    let admin = cognito(
        router,
        host,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": &pool.id,
            "ClientId": &pool.client,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": PASSWORD },
        }),
    )
    .await;
    let signed_in = cognito(
        router,
        host,
        "InitiateAuth",
        &json!({
            "ClientId": &pool.client,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": PASSWORD },
        }),
    )
    .await;
    vec![
        (
            "the identity token of an admin sign-in",
            issuer_claim(&admin, "IdToken"),
        ),
        (
            "the access token of an admin sign-in",
            issuer_claim(&admin, "AccessToken"),
        ),
        (
            "the identity token of a client sign-in",
            issuer_claim(&signed_in, "IdToken"),
        ),
    ]
}

/// The `iss` claim of the `member` token of one sign-in result.
fn issuer_claim(result: &Value, member: &str) -> String {
    let token = at(member, result, &format!("/AuthenticationResult/{member}"));
    claims_of(&token)["iss"]
        .as_str()
        .unwrap_or_else(|| panic!("{member} must carry a string iss claim"))
        .to_string()
}

/// One DEPLOYMENT the rule is asserted on.
struct Deployment {
    case: &'static str,
    /// The base URL the emulator reports as its endpoint, `None` for one served on no port.
    served_base: Option<&'static str>,
    /// Whether the setup calls address the emulator's own endpoint or this service's
    /// published regional host.
    reached_at_the_endpoint: bool,
}

const DEPLOYMENTS: &[Deployment] = &[
    Deployment {
        case: "served on a port, reached at the emulator's own endpoint",
        served_base: Some(SERVED_BASE),
        reached_at_the_endpoint: true,
    },
    Deployment {
        case: "served on a port, reached through this service's regional host",
        served_base: Some(SERVED_BASE),
        reached_at_the_endpoint: false,
    },
    Deployment {
        case: "served on no port, reached through this service's regional host",
        served_base: None,
        reached_at_the_endpoint: false,
    },
];

/// RULE: the `issuer` a Cognito user-pool identity source reports — and the deprecated
/// `discoveryUrl` under it — is the issuer the pool it names PUBLISHES: the same string that
/// pool stamps into the `iss` claim of every token it mints, serving its discovery document
/// there. Asserted on each deployment, for each of the store's two pools, through both reads
/// and against every token of a sign-in.
#[tokio::test]
async fn an_identity_source_reports_the_issuer_its_user_pool_publishes() {
    for deployment in DEPLOYMENTS {
        let case = deployment.case;
        let router = build_router(deployment.served_base);
        let host = if deployment.reached_at_the_endpoint {
            SERVED_AUTHORITY.to_string()
        } else {
            published_host()
        };
        // A pool created on an emulator that IS served publishes the address that emulator
        // answers on; one created on an emulator served on no port has no endpoint of this
        // emulator to publish and names the documented regional host.
        let authority = match deployment.served_base {
            Some(_) => SERVED_AUTHORITY.to_string(),
            None => published_host(),
        };

        let pools = [
            seed_pool(&router, &host, "ledger-pool-one").await,
            seed_pool(&router, &host, "ledger-pool-two").await,
        ];
        let store = at(
            case,
            &avp(
                &router,
                "CreatePolicyStore",
                &json!({ "validationSettings": { "mode": "OFF" } }),
            )
            .await,
            "/policyStoreId",
        );

        let mut reported = Vec::new();
        for pool in &pools {
            let created = avp(
                &router,
                "CreateIdentitySource",
                &json!({
                    "policyStoreId": &store,
                    "principalEntityType": PRINCIPAL_TYPE,
                    "configuration": { "cognitoUserPoolConfiguration": {
                        "userPoolArn": &pool.arn,
                        "clientIds": [&pool.client],
                    } },
                }),
            )
            .await;
            let source = at(case, &created, "/identitySourceId");
            let expected = format!("https://{authority}/{}", pool.id);

            // ---- what each read reports ----
            let read = avp(
                &router,
                "GetIdentitySource",
                &json!({ "policyStoreId": &store, "identitySourceId": &source }),
            )
            .await;
            let issuer = at(
                case,
                &read,
                "/configuration/cognitoUserPoolConfiguration/issuer",
            );
            assert_eq!(
                issuer, expected,
                "case {case:?}: GetIdentitySource must report the issuer the pool publishes, \
                 expected {expected:?}, got {issuer:?}"
            );
            let discovery_url = at(case, &read, "/details/discoveryUrl");
            let expected_discovery = format!("{expected}{OPENID_CONFIGURATION}");
            assert_eq!(
                discovery_url, expected_discovery,
                "case {case:?}: the discovery URL must be the one under that issuer, expected \
                 {expected_discovery:?}, got {discovery_url:?}"
            );
            let listed = avp(
                &router,
                "ListIdentitySources",
                &json!({ "policyStoreId": &store }),
            )
            .await;
            let items = listed["identitySources"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: ListIdentitySources reports a list"))
                .clone();
            let item = items
                .iter()
                .find(|item| item["identitySourceId"].as_str() == Some(source.as_str()))
                .unwrap_or_else(|| panic!("case {case:?}: the listing holds {source:?}"));
            let item_issuer = at(
                case,
                item,
                "/configuration/cognitoUserPoolConfiguration/issuer",
            );
            assert_eq!(
                item_issuer, expected,
                "case {case:?}: ListIdentitySources must report the same issuer, expected \
                 {expected:?}, got {item_issuer:?}"
            );
            let item_discovery = at(case, item, "/details/discoveryUrl");
            assert_eq!(
                item_discovery, expected_discovery,
                "case {case:?}: ListIdentitySources must report the same discovery URL, \
                 expected {expected_discovery:?}, got {item_discovery:?}"
            );

            // ---- what the pool's own tokens say ----
            for (token, minted) in minted_issuers(&router, &host, pool).await {
                assert_eq!(
                    minted, issuer,
                    "case {case:?}: {token} must carry the issuer the source reports, expected \
                     {issuer:?}, got {minted:?}"
                );
            }

            // ---- and the document that issuer locates ----
            let discovered = fetch(&router, case, &discovery_url).await;
            assert_eq!(
                discovered.status, 200,
                "case {case:?}: the discovery document at {discovery_url:?} must be served, got \
                 {} with {:?}",
                discovered.status, discovered.text
            );
            assert_eq!(
                discovered.body["issuer"].as_str(),
                Some(issuer.as_str()),
                "case {case:?}: the document under the reported issuer must name it, got {:?}",
                discovered.text
            );
            reported.push((source, pool.id.clone(), issuer));
        }

        // One issuer per POOL, not one per emulator: the two sources of the one store report
        // issuers that differ, each naming its own pool.
        assert_ne!(
            reported[0].2, reported[1].2,
            "case {case:?}: two pools must report two issuers, got {:?} twice",
            reported[0].2
        );

        // A source pointing at a provider OUTSIDE the emulator keeps the issuer the write
        // named: nothing in this process publishes it, and the value is the caller's.
        let foreign = at(
            case,
            &avp(
                &router,
                "CreateIdentitySource",
                &json!({
                    "policyStoreId": &store,
                    "principalEntityType": PRINCIPAL_TYPE,
                    "configuration": { "openIdConnectConfiguration": {
                        "issuer": FOREIGN_ISSUER,
                        "tokenSelection": { "identityTokenOnly": {
                            "principalIdClaim": "sub",
                            "clientIds": ["ledger-ui"],
                        } },
                    } },
                }),
            )
            .await,
            "/identitySourceId",
        );
        let foreign_read = avp(
            &router,
            "GetIdentitySource",
            &json!({ "policyStoreId": &store, "identitySourceId": &foreign }),
        )
        .await;
        let foreign_issuer = at(
            case,
            &foreign_read,
            "/configuration/openIdConnectConfiguration/issuer",
        );
        assert_eq!(
            foreign_issuer, FOREIGN_ISSUER,
            "case {case:?}: an OIDC source must report the issuer the write named, expected \
             {FOREIGN_ISSUER:?}, got {foreign_issuer:?}"
        );

        // A pool that is GONE publishes nothing, and the source still reports the member the
        // model requires: the issuer derived from the ARN it stored, which is the form the
        // model documents for it.
        let (source, pool_id, _) = &reported[1];
        cognito(
            &router,
            &host,
            "DeleteUserPool",
            &json!({ "UserPoolId": pool_id }),
        )
        .await;
        let orphaned = at(
            case,
            &avp(
                &router,
                "GetIdentitySource",
                &json!({ "policyStoreId": &store, "identitySourceId": source }),
            )
            .await,
            "/configuration/cognitoUserPoolConfiguration/issuer",
        );
        let derived = format!("https://{}/{pool_id}", published_host());
        assert_eq!(
            orphaned, derived,
            "case {case:?}: a source whose pool is gone must report the issuer its stored ARN \
             derives, expected {derived:?}, got {orphaned:?}"
        );
    }
}
