// SPDX-License-Identifier: CC0-1.0

//! What a client that holds nothing but an HTTP api's published `ApiEndpoint` observes of a JWT
//! authorizer configured for a user pool THIS EMULATOR serves — driven over a real connection
//! to the published address, with tokens that pool really minted and a function that really
//! ran.
//!
//! The rule these rows assert, one level above any single deployment:
//!
//! > A route of a deployed HTTP api whose `AuthorizationType` is `JWT` decides each request
//! > made at the api's published `ApiEndpoint` from the api's own records alone: it is SERVED —
//! > the route's integration is performed and that backend's answer returned, with the
//! > admitted token's claims under `requestContext.authorizer.jwt.claims` of the 2.0 event —
//! > when the token presented at the authorizer's identity source names the identity provider
//! > its `JWTConfiguration$Issuer` records (every address a provider this emulator serves
//! > answers at names that one provider), carries an audience its `Audience` lists, is within
//! > its validity window, and claims at least one of the route's `AuthorizationScopes` (or the
//! > route configures none); it is `403` `{"message":"Forbidden"}` when the authorizer accepts
//! > the token and the route requires a scope it does not claim; and it is `401`
//! > `{"message":"Unauthorized"}` when the authorizer cannot accept the token at all — none
//! > presented, one that is no token, one that has expired, one of another provider, or one for
//! > an audience the authorizer does not list. Neither refusal reaches the integration.
//!
//! Why this suite exists beside the ones that already pin those clauses: `http_api_jwt_data_plane`,
//! `http_api_jwt_scope_gate`, `http_api_jwt_issuer_addressing` and
//! `http_api_jwt_claims_reach_the_integration` drive the gate IN PROCESS, and
//! `published_endpoint_jwt_authorizer` drives the published socket with tokens written in the
//! suite. The recorded deployment is BOTH at once: the pool mints its tokens under the address
//! this emulator is served on while a relying party composes `Issuer` the way
//! `JWTConfiguration$Issuer` documents it ("https://cognito-idp.{region}.amazonaws.com/{userPoolId}"),
//! and the client reaches the route only at the address the control plane published. So every
//! row here is sent over a real TCP connection to that published address, holding a token
//! `GetClientToken` minted for an app client of a pool created in this same engine.
//!
//! The rows span what the rule generalises over: which provider minted the presented token
//! (the authorizer's own pool, a SECOND pool of this emulator), which app client of that pool
//! it was minted for (the one the `Audience` lists, one it does not), the scopes it was granted
//! against the scopes the route requires (the route's one scope, that scope among others, a
//! scope the route does not accept, a route requiring none), its validity window (live,
//! expired), how it is presented (RFC 6750 bearer credentials, bare, absent, a value that is no
//! token) and the stage the invoke URL names (the reserved stage that serves the api's root,
//! reached with no stage segment, and a named one).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as user_pools;

use crate::http_api_backend_dispatch::{control, given_function, lambda_integration};
use crate::http_api_jwt_data_plane::{now, signed_with};
use crate::http_api_jwt_scope_gate::{
    claims_of, cognito, cognito_host, granted_token, m2m_client, resource_server_scopes, scope,
    AUDIT, READ, RESOURCE_SERVER,
};
use crate::published_invoke_socket_front_door::{
    announced_parts, member, request, served_emulator, Answered,
};

/// The identity source the authorizer extracts the token from: "for HTTP APIs, use selection
/// expressions prefixed with $, for example, $request.header.Auth" (`Authorizer$IdentitySource`).
const IDENTITY_SOURCE: &str = "$request.header.Authorization";

/// The routes the api carries: the one gated on the scope the presented token holds, the one
/// gated on a scope it does not, and one that configures no scope at all.
const GUARDED: &str = "/guarded";
const AUDITED: &str = "/audited";
const OPEN: &str = "/open";

/// The stages the api is deployed to: the reserved one "that serves an api's root", reached
/// with no stage segment at all, and a named one, reached with its name appended.
const DEFAULT_STAGE: &str = "$default";
const NAMED_STAGE: &str = "prod";

/// The status a request the route's function answered carries.
const SERVED: u16 = 200;

/// The statuses and sentences the gateway's own refusals carry.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";
const UNAUTHORIZED: u16 = 401;
const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";

/// The handler every route fronts: it reports the path it was invoked at and what the
/// authorizer told it about the caller, so a served row is asserted on what the FUNCTION was
/// handed rather than on the gateway's own word.
const GATE_REPORT: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   decided = event['requestContext']['authorizer']['jwt']\n\
     \x20   return {'statusCode': 200, 'headers': {'content-type': 'application/json'},\n\
     \x20            'body': json.dumps({'path': event['rawPath'],\n\
     \x20                                'iss': decided['claims']['iss'],\n\
     \x20                                'client_id': decided['claims']['client_id'],\n\
     \x20                                'scopes': sorted(decided['scopes'])})}\n";

/// One user pool of this emulator with a resource server of its own and one app client
/// configured for the machine-to-machine grant.
struct Pool {
    id: String,
    client_id: String,
}

impl Pool {
    /// The issuer a relying party composes the way `JWTConfiguration$Issuer` documents it:
    /// "an Amazon Cognito user pool has the following format:
    /// https://cognito-idp.{region}.amazonaws.com/{userPoolId}".
    fn documented_issuer(&self) -> String {
        format!("https://{}/{}", cognito_host(), self.id)
    }
}

/// Create one pool, define [`RESOURCE_SERVER`] on it with every scope this suite's grants ask
/// for, and add one app client of it. `clients` names the extra app clients to add beside the
/// first, each answered in order.
async fn pool_with_clients(
    emulator: &MultiServiceRouter,
    pool_name: &str,
    clients: &[&str],
) -> (Pool, Vec<String>) {
    let created = cognito(
        emulator,
        "CreateUserPool",
        json!({ "PoolName": pool_name }),
    )
    .await;
    let id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an Id, got {created}"))
        .to_string();
    cognito(
        emulator,
        "CreateResourceServer",
        json!({
            "UserPoolId": id,
            "Identifier": RESOURCE_SERVER,
            "Name": "the orders api",
            "Scopes": resource_server_scopes(),
        }),
    )
    .await;
    let client_id = m2m_client(emulator, &id, &format!("{pool_name}-client")).await;
    let mut extra = Vec::new();
    for name in clients {
        extra.push(m2m_client(emulator, &id, name).await);
    }
    (Pool { id, client_id }, extra)
}

/// The `iss` a pool's own tokens carry, read off a token it minted rather than composed here.
fn minted_issuer(token: &str) -> String {
    let claims = claims_of(token);
    claims
        .get("iss")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a minted token must name an issuer, got {claims}"))
        .to_string()
}

/// The same claim set `token` carries, with its validity window moved into the PAST: the
/// expired token of a provider the authorizer records, which every clause but `exp` admits.
fn expired(token: &str) -> String {
    let mut claims = claims_of(token);
    claims["iat"] = json!(now() - 7_200);
    claims["exp"] = json!(now() - 3_600);
    signed_with(
        json!({ "alg": "RS256", "kid": "e3b0c44298fc1c14", "typ": "JWT" }),
        claims,
    )
}

/// One api as a client of its published endpoint holds it: the authority that client dials and
/// the base path the published value carries.
struct Published {
    authority: String,
    base: String,
}

impl Published {
    /// The invoke path a client builds for `route_path` at `stage`: the published base path
    /// with the path within the api appended.
    fn at(&self, stage: &str, route_path: &str) -> String {
        format!("{}{}", self.base, Self::within(stage, route_path))
    }

    /// The path WITHIN the api an invoke of `stage` addresses, which is what the event reports
    /// as `rawPath`: the route path alone for the stage that serves the api's root, and the
    /// stage name ahead of it for a named stage.
    fn within(stage: &str, route_path: &str) -> String {
        if stage == DEFAULT_STAGE {
            route_path.to_string()
        } else {
            format!("/{stage}{route_path}")
        }
    }
}

/// Deploy the api this suite drives: a JWT authorizer recording `issuer` and `audience`, a
/// Lambda proxy integration on the reporting handler, the three routes above, and both stages.
/// Answers the address the control plane PUBLISHED for it.
async fn published_api(
    emulator: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    issuer: &str,
    audience: &str,
) -> Published {
    let function = given_function(emulator, engine, case, "pool-minted-jwt-report", GATE_REPORT)
        .await;

    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "pool-minted-jwt-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = member(case, &api, "apiId");
    let announced = member(case, &api, "apiEndpoint");

    let (status, authorizer) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/authorizers"),
        Some(json!({
            "name": "pool-authorizer",
            "authorizerType": "JWT",
            "identitySource": [IDENTITY_SOURCE],
            "jwtConfiguration": { "issuer": issuer, "audience": [audience] }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateAuthorizer answered {status} {authorizer}"
    );
    let authorizer_id = member(case, &authorizer, "authorizerId");

    let (status, integration) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(lambda_integration(&function, "2.0")),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration answered {status} {integration}"
    );
    let integration_id = member(case, &integration, "integrationId");

    let routes: Vec<(&str, Vec<String>)> = vec![
        (GUARDED, vec![scope(READ)]),
        (AUDITED, vec![scope(AUDIT)]),
        (OPEN, Vec::new()),
    ];
    for (route_path, scopes) in &routes {
        let mut body = json!({
            "routeKey": format!("GET {route_path}"),
            "target": format!("integrations/{integration_id}"),
            "authorizationType": "JWT",
            "authorizerId": authorizer_id
        });
        if !scopes.is_empty() {
            body["authorizationScopes"] = json!(scopes);
        }
        let (status, route) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute(GET {route_path}) answered {status} {route}"
        );
    }

    for stage_name in [DEFAULT_STAGE, NAMED_STAGE] {
        let (status, stage) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/stages"),
            Some(json!({ "stageName": stage_name, "autoDeploy": true })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateStage {stage_name:?} answered {status} {stage}"
        );
    }

    // The split and the shape of a published address are the sibling suite's reading, taken
    // here rather than written a second time.
    let (authority, base) = announced_parts(case, &api_id, &announced);
    Published { authority, base }
}

/// Send one invoke to the api AT ITS PUBLISHED ADDRESS, over a real connection, naming that
/// address in the `Host` — every step a client that holds nothing but `ApiEndpoint` takes.
async fn invoked(
    case: &str,
    api: &Published,
    stage: &str,
    route_path: &str,
    presented: Option<&str>,
) -> Answered {
    let headers: Vec<(&str, &str)> = presented
        .map(|token| vec![("Authorization", token)])
        .unwrap_or_default();
    request(
        case,
        &api.authority,
        "GET",
        &api.at(stage, route_path),
        &api.authority,
        &headers,
    )
    .await
}

/// What the gate owes one row.
enum Expected {
    /// The route was served: the integration ran, having been handed a token of this app client
    /// claiming these scopes (as the event reports them, sorted).
    Served {
        client_id: String,
        scopes: Vec<String>,
    },
    /// The authorizer accepted the token and the route requires a scope it does not claim.
    Forbidden,
    /// The authorizer could not accept the presented token at all.
    Unauthorized,
}

/// One request to the published address: the route it names, the `Authorization` it carries,
/// and what the gate owes it.
struct Row {
    case: &'static str,
    route_path: &'static str,
    /// The header value presented, or `None` to present nothing at all.
    presented: Option<String>,
    expected: Expected,
}

/// RULE: the JWT authorizer of a deployed HTTP api decides every request made at the api's
/// published `ApiEndpoint` from the api's own records — a token of the recorded provider and
/// audience, unexpired and claiming one of the route's scopes, is served by the integration
/// with its claims in the event; a token it accepts whose scopes meet none of the route's is
/// `403`; and a token it cannot accept at all is `401`, neither refusal reaching the
/// integration.
#[tokio::test(flavor = "multi_thread")]
async fn the_published_route_serves_a_pool_minted_token_and_tells_its_refusals_apart() {
    // This service, AWS Lambda and Amazon Cognito user pools on ONE engine, with this emulator
    // taken to be served on a port — which is what makes the api publish a dialable address of
    // its own, and the pool mint its tokens under an address a holder can reach.
    let (mut emulator, engine) = served_emulator();
    emulator.register_service(user_pools::EmulatedService::new(Arc::clone(&engine)));

    // 1. The provider the api records, a second provider of this same emulator, and the tokens
    //    their machine-to-machine grants mint.
    let (home, extra) =
        pool_with_clients(&emulator, "published-jwt-home", &["unlisted-client"]).await;
    let unlisted_client = extra
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the second app client of the home pool must exist"));
    let (foreign, _) = pool_with_clients(&emulator, "published-jwt-foreign", &[]).await;

    let one_scope = vec![scope(READ)];
    let many_scopes = vec![scope(READ), scope(AUDIT)];
    let read_token = granted_token(&emulator, &home.client_id, &one_scope).await;
    let read_and_audit_token = granted_token(&emulator, &home.client_id, &many_scopes).await;
    // The route's scope, minted for an app client the authorizer's `Audience` does not list, and
    // for a provider it does not record: tokens whose scopes WOULD meet the route's.
    let unlisted_audience_token = granted_token(&emulator, &unlisted_client, &one_scope).await;
    let foreign_issuer_token = granted_token(&emulator, &foreign.client_id, &one_scope).await;

    // The condition every row is about: the pool mints under the address this emulator is served
    // on, which is NOT the documented form the api's authorizer is configured from — so a gate
    // that compared the two values as strings could never serve this deployment at all.
    let issued_by_home = minted_issuer(&read_token);
    assert_ne!(
        issued_by_home,
        home.documented_issuer(),
        "a pool created on a served emulator publishes its issuer at that address, got \
         {issued_by_home:?}"
    );
    assert_ne!(
        minted_issuer(&foreign_issuer_token),
        issued_by_home,
        "the second pool must mint under its own issuer, got {issued_by_home:?} for both"
    );

    // 2. The api, whose authorizer records the DOCUMENTED name of the home pool.
    let case = "an api fronted by a user pool of this emulator";
    let api = published_api(
        &emulator,
        &engine,
        case,
        &home.documented_issuer(),
        &home.client_id,
    )
    .await;

    // 3. The table. A served row's scopes are the token's own, as the event reports them.
    let bearer = |token: &str| Some(format!("Bearer {token}"));
    let mut claimed_many = many_scopes.clone();
    claimed_many.sort();
    let rows = vec![
        Row {
            case: "the recorded case: a token of the pool and client the authorizer records, \
                   claiming the route's scope",
            route_path: GUARDED,
            presented: bearer(&read_token),
            expected: Expected::Served {
                client_id: home.client_id.clone(),
                scopes: one_scope.clone(),
            },
        },
        Row {
            case: "that same token presented bare, with no bearer scheme",
            route_path: GUARDED,
            presented: Some(read_token.clone()),
            expected: Expected::Served {
                client_id: home.client_id.clone(),
                scopes: one_scope.clone(),
            },
        },
        Row {
            case: "a token holding the route's scope among others",
            route_path: GUARDED,
            presented: bearer(&read_and_audit_token),
            expected: Expected::Served {
                client_id: home.client_id.clone(),
                scopes: claimed_many.clone(),
            },
        },
        Row {
            case: "a route that configures no scope at all",
            route_path: OPEN,
            presented: bearer(&read_token),
            expected: Expected::Served {
                client_id: home.client_id.clone(),
                scopes: one_scope.clone(),
            },
        },
        Row {
            case: "a token claiming none of the route's scopes",
            route_path: AUDITED,
            presented: bearer(&read_token),
            expected: Expected::Forbidden,
        },
        Row {
            case: "a token whose scopes meet the route's, expired",
            route_path: GUARDED,
            presented: bearer(&expired(&read_token)),
            expected: Expected::Unauthorized,
        },
        Row {
            case: "a token minted for an app client the authorizer's Audience does not list",
            route_path: GUARDED,
            presented: bearer(&unlisted_audience_token),
            expected: Expected::Unauthorized,
        },
        Row {
            case: "a token minted by another provider of this emulator",
            route_path: GUARDED,
            presented: bearer(&foreign_issuer_token),
            expected: Expected::Unauthorized,
        },
        Row {
            case: "a presented value that is no token",
            route_path: GUARDED,
            presented: bearer("not-a-token-at-all"),
            expected: Expected::Unauthorized,
        },
        Row {
            case: "nothing presented at the authorizer's identity source",
            route_path: GUARDED,
            presented: None,
            expected: Expected::Unauthorized,
        },
    ];

    for row in &rows {
        for stage in [DEFAULT_STAGE, NAMED_STAGE] {
            let case = row.case;
            let answered = invoked(
                case,
                &api,
                stage,
                row.route_path,
                row.presented.as_deref(),
            )
            .await;
            match &row.expected {
                Expected::Served { client_id, scopes } => {
                    assert_eq!(
                        answered.status, SERVED,
                        "case {case:?} at stage {stage:?}: an admitted request must be answered \
                         by the route's own function, expected {SERVED}, got {answered:?}"
                    );
                    let reported = answered.json();
                    assert_eq!(
                        reported.get("path").and_then(Value::as_str),
                        Some(Published::within(stage, row.route_path).as_str()),
                        "case {case:?} at stage {stage:?}: the function must have been invoked \
                         for the path within the api the client addressed, got {reported}"
                    );
                    assert_eq!(
                        reported.get("iss").and_then(Value::as_str),
                        Some(issued_by_home.as_str()),
                        "case {case:?} at stage {stage:?}: the event must carry the admitted \
                         token's own issuer {issued_by_home:?}, got {reported}"
                    );
                    assert_eq!(
                        reported.get("client_id").and_then(Value::as_str),
                        Some(client_id.as_str()),
                        "case {case:?} at stage {stage:?}: the event must carry the admitted \
                         token's own app client {client_id:?}, got {reported}"
                    );
                    assert_eq!(
                        reported
                            .get("scopes")
                            .and_then(Value::as_array)
                            .map(|claimed| claimed
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<String>>())
                            .unwrap_or_default(),
                        *scopes,
                        "case {case:?} at stage {stage:?}: the event must carry the scopes the \
                         token claimed, got {reported}"
                    );
                }
                Expected::Forbidden => assert_refused(
                    case,
                    stage,
                    &answered,
                    FORBIDDEN,
                    FORBIDDEN_MESSAGE,
                ),
                Expected::Unauthorized => assert_refused(
                    case,
                    stage,
                    &answered,
                    UNAUTHORIZED,
                    UNAUTHORIZED_MESSAGE,
                ),
            }
        }
    }
}

/// Assert that `answered` is the gateway's OWN refusal — the status and the fixed sentence it
/// words, with nothing the route's function reports anywhere in it, so the integration was
/// never reached.
fn assert_refused(case: &str, stage: &str, answered: &Answered, status: u16, message: &str) {
    assert_eq!(
        (answered.status, answered.message().as_str()),
        (status, message),
        "case {case:?} at stage {stage:?}: expected ({status}, {message:?}), got {answered:?}"
    );
    assert!(
        answered.json().get("path").is_none(),
        "case {case:?} at stage {stage:?}: a refused request must never reach the integration, \
         got {answered:?}"
    );
}
