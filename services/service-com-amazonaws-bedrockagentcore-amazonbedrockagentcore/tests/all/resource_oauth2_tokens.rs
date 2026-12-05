// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the AgentCore identity plane's `GetResourceOauth2Token`.
//!
//! The rule under test: the call is answered from the OAuth2 credential provider the account
//! holds, the issuance behind the workload access token it presents, and the authorization
//! session this account has open — never from the bytes of the request. Which of the two
//! outputs it carries is decided by the flow it asks for:
//!
//! * a flow that needs no user (`M2M`), and a three-legged flow whose session the user has
//!   already authorized, are answered with the resource's `accessToken`, recorded against the
//!   grant it was issued under so the same grant is answered with the same token while that
//!   token lives;
//! * a three-legged flow whose user has not authorized yet is answered with the
//!   `authorizationUrl` that authorization happens at and the `sessionUri` naming the session
//!   it belongs to, with `sessionStatus` `IN_PROGRESS` — and no access token at all, however
//!   many times it is asked for, until `CompleteResourceTokenAuth` confirms that session;
//! * a `sessionUri` no live session of this account stands behind is reported `FAILED`.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves with,
//! so the wire shape (route, status code, `restJson1` body, modelled error code) is exercised,
//! not just the handler function.

use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::SystemTime;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control;

/// `GetResourceOauth2Token`: `POST /identities/oauth2/token` (source: smithy_query
/// query="operation" operation="GetResourceOauth2Token": `http`).
const TOKEN_ROUTE: &str = "/identities/oauth2/token";

/// `GetWorkloadAccessToken`: the mint of a token for the workload itself, acting for no user.
const WORKLOAD_TOKEN_ROUTE: &str = "/identities/GetWorkloadAccessToken";

/// `GetWorkloadAccessTokenForUserId`: the mint of a token acting for a user.
const USER_TOKEN_ROUTE: &str = "/identities/GetWorkloadAccessTokenForUserId";

/// `CompleteResourceTokenAuth`: the call that confirms a user authorization session.
const COMPLETE_ROUTE: &str = "/identities/CompleteResourceTokenAuth";

/// `CreateWorkloadIdentity`, of the CONTROL plane: where a workload identity's allowed return
/// URLs are configured.
const CREATE_IDENTITY_ROUTE: &str = "/identities/CreateWorkloadIdentity";

/// The region every case signs for.
const REGION: &str = "us-east-1";

/// The workload identity every case's token is obtained from.
const WORKLOAD: &str = "demo.agent";

/// The provider every case obtains a resource token of.
const PROVIDER: &str = "partner-api";

/// The emulator: the identity plane under test, the CONTROL plane that owns the account's
/// token vault and its workload identities, plus the shared engine so a case can seed a
/// provider the way that plane holds one and read back what a handler recorded.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(control::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one request and return its status and parsed JSON body (`Value::Null` for an empty
/// body). The SigV4 credential scope is what routes the request, and its region is the region
/// the request is signed for.
async fn post(router: &MultiServiceRouter, route: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.{REGION}.amazonaws.com{route}"
        ))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/aws4_request, \
                 SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The modelled error code of a refusal, as the `restJson1` envelope carries it.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The redirect URI the plane that owns credential providers publishes for a vendor to send an
/// authorizing user back to, as a seeded provider carries it.
fn callback_url() -> String {
    format!(
        "https://127.0.0.1:9297{}",
        control::state::OAUTH2_AUTHORIZATION_CALLBACK_PATH
    )
}

/// Hold one OAuth2 credential provider in the account's token vault, exactly as the CONTROL
/// plane's `CreateOauth2CredentialProvider` persists one. The test reaches into the store the
/// two planes share, because the create itself stores the provider's client secret in Secrets
/// Manager, which is not what is under test here.
fn held_provider(
    engine: &engine::InMemoryEngine,
    name: &str,
    vendor: &str,
    config_output: control::ops::types::Oauth2ProviderConfigOutput,
) {
    let state = control::state::service_state(engine).expect("the control plane's state");
    let now = SystemTime::now();
    state.lock().oauth2_credential_providers.insert(
        name.to_string(),
        control::state::Oauth2CredentialProviderRecord {
            name: name.to_string(),
            credential_provider_arn: control::state::oauth2_credential_provider_arn(
                REGION,
                control::state::DEFAULT_TOKEN_VAULT_ID,
                name,
            ),
            credential_provider_vendor: vendor.to_string(),
            client_secret: control::state::StoredOauth2Secret {
                secret_arn: format!(
                    "arn:aws:secretsmanager:{REGION}:000000000000:secret:{name}-AbCdEf"
                ),
                json_key: None,
                source: "MANAGED".to_string(),
            },
            config_output,
            callback_url: callback_url(),
            tags: BTreeMap::new(),
            created_at: now,
            updated_at: now,
        },
    );
}

/// A provider configured with the whole authorization server, so its issuer is the one its
/// metadata states.
fn metadata_config(client_id: &str) -> control::ops::types::Oauth2ProviderConfigOutput {
    control::ops::types::Oauth2ProviderConfigOutput::includedOauth2ProviderConfig(
        control::ops::types::IncludedOauth2ProviderConfigOutput {
            oauth_discovery: control::ops::types::Oauth2Discovery::authorizationServerMetadata(
                control::ops::types::Oauth2AuthorizationServerMetadata {
                    issuer: "https://auth.partner.example".to_string(),
                    authorization_endpoint: "https://auth.partner.example/authorize".to_string(),
                    token_endpoint: "https://auth.partner.example/token".to_string(),
                    response_types: None,
                    token_endpoint_auth_methods: None,
                },
            ),
            client_id: Some(client_id.to_string()),
        },
    )
}

/// A provider configured by the location of its metadata document alone, so its issuer is the
/// one that document is published under.
fn discovery_config(client_id: &str) -> control::ops::types::Oauth2ProviderConfigOutput {
    control::ops::types::Oauth2ProviderConfigOutput::githubOauth2ProviderConfig(
        control::ops::types::GithubOauth2ProviderConfigOutput {
            oauth_discovery: control::ops::types::Oauth2Discovery::discoveryUrl(
                "https://github.com/.well-known/openid-configuration".to_string(),
            ),
            client_id: Some(client_id.to_string()),
        },
    )
}

/// A workload access token for the workload itself, acting for no user.
async fn workload_token(router: &MultiServiceRouter) -> String {
    let (status, body) = post(router, WORKLOAD_TOKEN_ROUTE, json!({"workloadName": WORKLOAD})).await;
    assert_eq!(status, 200, "the workload token mint answers 200: {body}");
    body["workloadAccessToken"]
        .as_str()
        .expect("the minted token")
        .to_string()
}

/// A workload access token acting for `user`.
async fn user_token(router: &MultiServiceRouter, user: &str) -> String {
    let (status, body) = post(
        router,
        USER_TOKEN_ROUTE,
        json!({"workloadName": WORKLOAD, "userId": user}),
    )
    .await;
    assert_eq!(status, 200, "the user token mint answers 200: {body}");
    body["workloadAccessToken"]
        .as_str()
        .expect("the minted token")
        .to_string()
}

/// The claim set of a token this plane minted, read back out of its compact serialization.
fn claims(token: &str) -> Value {
    let segment = token.split('.').nth(1).expect("a claims segment");
    let bytes = service_common::jwt::decode_base64url(segment).expect("base64url claims");
    serde_json::from_slice(&bytes).expect("a JSON claim set")
}

/// The query fields of a URL, decoded, with every value a field carries.
fn query_fields(url: &str) -> BTreeMap<String, Vec<String>> {
    let mut fields: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let query = url.split_once('?').map(|(_base, query)| query).unwrap_or("");
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let decode = |text: &str| {
            percent_decode_str(&text.replace('+', " "))
                .decode_utf8_lossy()
                .to_string()
        };
        fields.entry(decode(name)).or_default().push(decode(value));
    }
    fields
}

/// A flow that needs no user is answered with the resource's access token, whose every claim is
/// computed from the grant and from the provider the account holds; the same grant is answered
/// with the same token while it lives, and `forceAuthentication` obtains another.
///
/// The rows differ along the form the provider's authorization server is configured in (its
/// whole metadata, and the location of its metadata document alone), along the scopes asked for
/// (one, several, and the same several in another order, which is the same grant), and along
/// the recipients the request names (none, `audiences`, `resources`).
#[tokio::test]
async fn a_flow_needing_no_user_is_answered_with_the_resources_token() {
    let (router, engine) = emulator();
    held_provider(&engine, PROVIDER, "GithubOauth2", discovery_config("gh-client"));
    held_provider(&engine, "metadata-api", "CustomOauth2", metadata_config("client-1"));
    // The workload identity the presented token is obtained for, held by the plane that owns
    // workload identities: a mint of a token for a name the account does not hold is refused.
    super::harness::create_workload_identity(&engine, REGION, WORKLOAD);
    let token = workload_token(&router).await;

    // (case, provider, scopes, the recipients the request names, the issuer expected, the
    // `aud` claim expected)
    let cases: Vec<(&str, &str, Value, Value, &str, Value)> = vec![
        (
            "one scope, no recipient named",
            PROVIDER,
            json!(["read"]),
            json!({}),
            "https://github.com",
            json!(control::state::oauth2_credential_provider_arn(
                REGION,
                control::state::DEFAULT_TOKEN_VAULT_ID,
                PROVIDER
            )),
        ),
        (
            "several scopes and one audience",
            PROVIDER,
            json!(["read", "write"]),
            json!({"audiences": ["https://api.partner.example"]}),
            "https://github.com",
            json!("https://api.partner.example"),
        ),
        (
            "two audiences beside a resource",
            PROVIDER,
            json!(["read"]),
            json!({
                "audiences": ["https://one.partner.example", "https://two.partner.example"],
                "resources": ["https://api.partner.example/v1"],
            }),
            "https://github.com",
            json!(["https://one.partner.example", "https://two.partner.example"]),
        ),
        (
            "a resource alone",
            PROVIDER,
            json!(["read"]),
            json!({"resources": ["https://api.partner.example/v2"]}),
            "https://github.com",
            json!("https://api.partner.example/v2"),
        ),
        (
            "a provider whose metadata states its issuer",
            "metadata-api",
            json!(["read"]),
            json!({}),
            "https://auth.partner.example",
            json!(control::state::oauth2_credential_provider_arn(
                REGION,
                control::state::DEFAULT_TOKEN_VAULT_ID,
                "metadata-api"
            )),
        ),
    ];

    for (case, provider, scopes, recipients, issuer, audience) in cases {
        let mut request = json!({
            "workloadIdentityToken": token,
            "resourceCredentialProviderName": provider,
            "oauth2Flow": "M2M",
            "scopes": scopes,
        });
        for (name, value) in recipients.as_object().expect("the recipients named") {
            request[name] = value.clone();
        }
        let (status, body) = post(&router, TOKEN_ROUTE, request).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status} {body}");
        let answered = body["accessToken"].as_str().unwrap_or_default().to_string();
        assert!(
            !answered.is_empty(),
            "case {case:?}: expected the resource's access token, got {body}"
        );
        assert!(
            body.get("authorizationUrl").is_none() && body.get("sessionStatus").is_none(),
            "case {case:?}: expected no authorization of a flow that needs no user, got {body}"
        );
        let read = claims(&answered);
        assert_eq!(
            read["iss"], *issuer,
            "case {case:?}: expected the provider's authorization server as the issuer, got {read}"
        );
        assert_eq!(
            read["sub"], WORKLOAD,
            "case {case:?}: expected the workload identity as the subject, got {read}"
        );
        assert_eq!(
            read["aud"], audience,
            "case {case:?}: expected the recipients the call asks about, got {read}"
        );
        let asked: BTreeSet<String> = scopes
            .as_array()
            .expect("the scopes")
            .iter()
            .map(|scope| scope.as_str().unwrap_or_default().to_string())
            .collect();
        let carried: BTreeSet<String> = read["scope"]
            .as_str()
            .unwrap_or_default()
            .split(' ')
            .map(str::to_string)
            .collect();
        assert_eq!(
            carried, asked,
            "case {case:?}: expected the scopes asked for, got {read}"
        );
    }

    // One grant is one token: the same request is answered with the token already issued,
    // whatever order its scopes are named in, and `forceAuthentication` obtains another.
    let ask = |scopes: Value, forced: bool| {
        let token = token.clone();
        let router = &router;
        async move {
            let mut request = json!({
                "workloadIdentityToken": token,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "M2M",
                "scopes": scopes,
            });
            if forced {
                request["forceAuthentication"] = json!(true);
            }
            let (status, body) = post(router, TOKEN_ROUTE, request).await;
            assert_eq!(status, 200, "asking again answers 200: {body}");
            body["accessToken"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }
    };
    let first = ask(json!(["read", "write"]), false).await;
    let again = ask(json!(["write", "read"]), false).await;
    let forced = ask(json!(["read", "write"]), true).await;
    assert_eq!(
        first, again,
        "case \"the same grant twice\": expected the token already issued"
    );
    assert_ne!(
        first, forced,
        "case \"forceAuthentication\": expected a token obtained afresh"
    );
    let narrower = ask(json!(["read"]), false).await;
    assert_ne!(
        first, narrower,
        "case \"another grant\": expected a token of that grant alone"
    );
}

/// A three-legged flow hands out the session its user authorizes at, answers no token until
/// `CompleteResourceTokenAuth` confirms that session, and answers the resource's token
/// afterwards. A session this account never handed out is reported `FAILED`.
#[tokio::test]
async fn a_three_legged_flow_is_answered_with_its_token_only_once_the_user_authorized() {
    let (router, engine) = emulator();
    held_provider(&engine, PROVIDER, "GithubOauth2", discovery_config("gh-client"));
    super::harness::create_workload_identity(&engine, REGION, WORKLOAD);
    let token = user_token(&router, "user-1").await;
    let ask = |session: Option<String>, forced: bool| {
        let token = token.clone();
        let router = &router;
        async move {
            let mut request = json!({
                "workloadIdentityToken": token,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "USER_FEDERATION",
                "scopes": ["read", "write"],
                "customParameters": {"prompt": "consent", "scope": "ignored"},
                "resources": ["https://api.partner.example/v1"],
            });
            if let Some(session_uri) = session {
                request["sessionUri"] = json!(session_uri);
            }
            if forced {
                request["forceAuthentication"] = json!(true);
            }
            post(router, TOKEN_ROUTE, request).await
        }
    };

    // The call that STARTS the authorization: the address the user authorizes at, the session
    // it belongs to, and that session's status — and no token.
    let (status, started) = ask(None, false).await;
    assert_eq!(status, 200, "starting the flow answers 200: {started}");
    let session_uri = started["sessionUri"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let authorization_url = started["authorizationUrl"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        started.get("accessToken").is_none(),
        "case \"the flow just started\": expected no token before the user authorized, got \
         {started}"
    );
    assert_eq!(
        started["sessionStatus"], json!("IN_PROGRESS"),
        "case \"the flow just started\": expected the session in progress, got {started}"
    );
    // The pattern `RequestUri` publishes (source: smithy_query query="shape"
    // shape="RequestUri"), run against the value handed out rather than restated by hand.
    let modelled = regex::Regex::new("^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$")
        .expect("the modelled pattern compiles");
    assert!(
        modelled.is_match(&session_uri),
        "case \"the session handed out\": expected a URI inside the modelled shape, got \
         {session_uri:?}"
    );
    // The address leads back to THIS emulator and is addressed by the pushed authorization
    // request the session stands for, and by nothing else.
    assert!(
        !authorization_url.contains("amazonaws.com"),
        "case \"the authorization address\": expected an address of this emulator, got \
         {authorization_url:?}"
    );
    let fields = query_fields(&authorization_url);
    assert_eq!(
        fields,
        BTreeMap::from([("request_uri".to_string(), vec![session_uri.clone()])]),
        "case \"the authorization address\": expected exactly the session's own pushed request \
         to address it, got {authorization_url:?}"
    );
    let path = authorization_url
        .split_once("://")
        .and_then(|(_scheme, rest)| rest.split_once('/'))
        .map(|(_authority, rest)| format!("/{}", rest.split('?').next().unwrap_or_default()));
    assert_eq!(
        path.as_deref(),
        Some("/identities/oauth2/authorize"),
        "case \"the authorization address\": expected the page this plane serves that \
         authorization at, got {authorization_url:?}"
    );
    assert!(
        authorization_url.starts_with("https://"),
        "case \"the authorization address\": expected an https address, got \
         {authorization_url:?}"
    );

    // Asking again with that session, before the user has authorized: still no token.
    let (status, pending) = ask(Some(session_uri.clone()), false).await;
    assert_eq!(status, 200, "asking again answers 200: {pending}");
    assert!(
        pending.get("accessToken").is_none()
            && pending["sessionStatus"] == json!("IN_PROGRESS")
            && pending["sessionUri"] == json!(session_uri.clone()),
        "case \"an unconsented session\": expected the session still in progress and no token, \
         got {pending}"
    );
    assert_eq!(
        pending["authorizationUrl"], json!(authorization_url.clone()),
        "case \"an unconsented session\": expected the same address to authorize at, got \
         {pending}"
    );

    // A session URI no live authorization of this account stands behind.
    let (status, failed) = ask(
        Some(agentcore::state::mint_resource_token_session_uri(
            SystemTime::now(),
            999_999,
        )),
        false,
    )
    .await;
    assert_eq!(status, 200, "an unknown session answers 200: {failed}");
    assert!(
        failed.get("accessToken").is_none()
            && failed.get("authorizationUrl").is_none()
            && failed["sessionStatus"] == json!("FAILED"),
        "case \"a session this account never handed out\": expected it reported failed, got \
         {failed}"
    );

    // The user authorizes it, through the other half of the flow.
    let (status, confirmed) = post(
        &router,
        COMPLETE_ROUTE,
        json!({"sessionUri": session_uri, "userIdentifier": {"userId": "user-1"}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "confirming the session answers 200: {confirmed}"
    );

    // And now the token the flow was started for, for the user it was started for.
    let (status, issued) = ask(Some(session_uri.clone()), false).await;
    assert_eq!(status, 200, "the authorized flow answers 200: {issued}");
    let answered = issued["accessToken"].as_str().unwrap_or_default().to_string();
    assert!(
        !answered.is_empty() && issued["sessionUri"] == json!(session_uri.clone()),
        "case \"an authorized session\": expected the resource's token under the session it was \
         authorized through, got {issued}"
    );
    assert!(
        issued.get("sessionStatus").is_none() && issued.get("authorizationUrl").is_none(),
        "case \"an authorized session\": expected nothing left to authorize, got {issued}"
    );
    let read = claims(&answered);
    assert_eq!(
        read["sub"], json!("user-1"),
        "case \"an authorized session\": expected the user the flow acts for, got {read}"
    );
    assert_eq!(
        read["aud"], json!("https://api.partner.example/v1"),
        "case \"an authorized session\": expected the resource the call named, got {read}"
    );

    // `forceAuthentication` starts a new authorization regardless of the session already
    // authorized.
    let (status, restarted) = ask(Some(session_uri.clone()), true).await;
    assert_eq!(status, 200, "a forced flow answers 200: {restarted}");
    let restarted_uri = restarted["sessionUri"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        restarted.get("accessToken").is_none()
            && restarted["sessionStatus"] == json!("IN_PROGRESS")
            && restarted_uri != session_uri,
        "case \"forceAuthentication\": expected a new authorization to be started, got \
         {restarted}"
    );
    // The session the forced call handed out is a session of this plane's own making, which
    // the other half of the flow confirms.
    let (status, confirmed) = post(
        &router,
        COMPLETE_ROUTE,
        json!({"sessionUri": restarted_uri, "userIdentifier": {"userId": "user-1"}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "confirming the session the forced call handed out answers 200: {confirmed}"
    );
}

/// What the call refuses, and with which modelled error: the workload access token it presents,
/// the provider it names, the flow it asks for against the token it presents, and the return
/// URL it names against the workload identity's own allowed list.
#[tokio::test]
async fn each_refusal_names_what_the_request_got_wrong() {
    let (router, engine) = emulator();
    held_provider(&engine, PROVIDER, "GithubOauth2", discovery_config("gh-client"));
    let (status, created) = post(
        &router,
        CREATE_IDENTITY_ROUTE,
        json!({
            "name": WORKLOAD,
            "allowedResourceOauth2ReturnUrls": ["https://app.example/return"],
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "creating the workload identity answers 201: {created}"
    );
    let for_the_user = user_token(&router, "user-1").await;
    let for_the_workload = workload_token(&router).await;
    let never_issued = agentcore::state::mint_workload_access_token(
        REGION,
        WORKLOAD,
        Some("user-1"),
        SystemTime::now(),
        SystemTime::now() + agentcore::state::WORKLOAD_ACCESS_TOKEN_TTL,
        9_999,
    );

    let cases: Vec<(&str, Value, u16, &str, Option<&str>)> = vec![
        (
            "a workload access token this service never issued",
            json!({
                "workloadIdentityToken": never_issued,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "M2M",
                "scopes": ["read"],
            }),
            403,
            "AccessDeniedException",
            Some("Invalid workload access token"),
        ),
        (
            "a provider the account does not hold",
            json!({
                "workloadIdentityToken": for_the_workload,
                "resourceCredentialProviderName": "not-held",
                "oauth2Flow": "M2M",
                "scopes": ["read"],
            }),            404,
            "ResourceNotFoundException",
            Some("Resource Credential Provider not found"),
        ),
        (
            "a user flow carried on a token issued for no user",
            json!({
                "workloadIdentityToken": for_the_workload,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "USER_FEDERATION",
                "scopes": ["read"],
            }),
            400,
            "ValidationException",
            None,
        ),
        (
            "an exchange carried on a token issued for no user",
            json!({
                "workloadIdentityToken": for_the_workload,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "ON_BEHALF_OF_TOKEN_EXCHANGE",
                "scopes": ["read"],
            }),
            400,
            "ValidationException",
            None,
        ),
        (
            "a return URL the workload identity does not allow",
            json!({
                "workloadIdentityToken": for_the_user,
                "resourceCredentialProviderName": PROVIDER,
                "oauth2Flow": "USER_FEDERATION",
                "scopes": ["read"],
                "resourceOauth2ReturnUrl": "https://elsewhere.example/return",
            }),
            400,
            "ValidationException",
            None,
        ),
    ];

    for (case, request, expected_status, expected_code, sentence) in cases {
        let (status, body) = post(&router, TOKEN_ROUTE, request).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected {expected_code}, got {body}"
        );
        if let Some(expected) = sentence {
            assert_eq!(
                body["message"].as_str(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {body}"
            );
        }
        assert!(
            body.get("accessToken").is_none(),
            "case {case:?}: expected no token to be answered, got {body}"
        );
    }

    // The return URL the identity DOES allow is admitted, and the flow it belongs to starts.
    let (status, started) = post(
        &router,
        TOKEN_ROUTE,
        json!({
            "workloadIdentityToken": for_the_user,
            "resourceCredentialProviderName": PROVIDER,
            "oauth2Flow": "USER_FEDERATION",
            "scopes": ["read"],
            "resourceOauth2ReturnUrl": "https://app.example/return",
        }),
    )
    .await;
    assert_eq!(status, 200, "an allowed return URL answers 200: {started}");
    assert_eq!(
        started["sessionStatus"], json!("IN_PROGRESS"),
        "case \"a return URL the identity allows\": expected the flow to start, got {started}"
    );
}
