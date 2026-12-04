// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request its own boundary validator rejected, end to
//! end over HTTP.
//!
//! The rule under test: Amazon Managed Grafana validates the request BODY against
//! the operation's schema before any handler runs, and a body that fails it is
//! refused with HTTP 400 and the (unmodelled) error code `BadRequestException`,
//! whose message names the body — while a value the request carries OUTSIDE that
//! body (a `@httpLabel` path segment, a `@httpQuery` parameter, a `@httpHeader`) is
//! not part of what that validator read, so a refusal of one keeps the modelled
//! `ValidationException` with the member's own constraint message.
//!
//! WHICH half a member belongs to is a fact about the OPERATION the request
//! addressed, not about the member's name: `keyName` is a body member of
//! `CreateWorkspaceApiKey` and the path label of `DeleteWorkspaceApiKey`, whose
//! request carries no body at all.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization and the refusal rendering — the same path a client takes. A
//! client branches on the code, so the code is what each row asserts.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service; it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The code and message a body the request validator rejected is refused with.
/// Recorded behaviour: `BadRequestException` with "Invalid request body".
const BAD_REQUEST: &str = "BadRequestException";
const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The code the service itself raises for a value it refused — the one the model
/// declares (HTTP 400).
const VALIDATION: &str = "ValidationException";

/// Published bounds, spelled out here independently of the crate's constants.
/// Source: `smithy_query(query="operation", operation="CreateWorkspaceApiKey,
/// CreateWorkspaceServiceAccountToken,CreateWorkspaceServiceAccount,CreateWorkspace,
/// DeleteWorkspaceApiKey,ListPermissions,UntagResource,AssociateLicense")` and
/// `smithy_query(query="shape", shape="SsoId,TagKeys,GrafanaToken,LicenseType")`.
const SECONDS_TO_LIVE_MIN: i64 = 1;
const SECONDS_TO_LIVE_MAX: i64 = 2_592_000;
const API_KEY_NAME_MAX_LEN: usize = 100;
const SERVICE_ACCOUNT_NAME_MAX_LEN: usize = 128;
const TOKEN_NAME_MAX_LEN: usize = 128;
/// `ListPermissions$userId` / `$groupId` target `SsoId`: `@length(min: 1, max: 47)`.
const SSO_ID_MAX_LEN: usize = 47;
/// `UntagResource$tagKeys` is a list of `TagKey`: `@length(min: 1, max: 128)`.
const TAG_KEY_MAX_LEN: usize = 128;
/// `AssociateLicense$grafanaToken` targets `GrafanaToken`: `@length(min: 1, max: 36)`.
const GRAFANA_TOKEN_MAX_LEN: usize = 36;

/// How long a case waits for a status the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// `AssociateLicense$grafanaToken`'s own header name, and `LicenseType`'s value set.
const GRAFANA_TOKEN_HEADER: &str = "Grafana-Token";
const LICENSE_TYPE: &str = "ENTERPRISE";
/// `ListWorkspaces$maxResults` / `ListVersions$maxResults`: `@range(min: 1, max: 100)`.
const MAX_RESULTS_CEILING: i64 = 100;

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    call_with_headers(router, method, uri, body, &[]).await
}

/// As [`call`], with `headers` added to the request — the only way to reach a member the
/// model binds to a request HEADER.
async fn call_with_headers(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:9297")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A workspace with a service account on it, so a case can address real resources
/// and reach the validator rather than a not-found refusal.
async fn workspace_with_account(router: &MultiServiceRouter) -> (String, String) {
    let created = call(
        router,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "SERVICE_MANAGED",
            "authenticationProviders": ["SAML"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace these cases need must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["workspace"]["id"]
        .as_str()
        .expect("CreateWorkspace answers an id")
        .to_string();
    // The create is ACCEPTED, so the workspace is still in flight and a change to it — a
    // service account on it is one — is refused as a conflict until the clock settles it,
    // exactly as a client acting right after a create has to wait.
    await_active(router, &id).await;

    let account = call(
        router,
        "POST",
        &format!("/workspaces/{id}/serviceaccounts"),
        Some(json!({"name": "automation", "grafanaRole": "ADMIN"})),
    )
    .await;
    assert_eq!(
        account.status, 200,
        "the service account these cases need must be created, got {} with {:?}",
        account.status, account.body
    );
    let account_id = account.body["id"]
        .as_str()
        .expect("CreateWorkspaceServiceAccount answers an id")
        .to_string();
    (id, account_id)
}

/// Look again at the workspace `id` until it reports `ACTIVE`, or the deadline passes: the
/// wait for the status the clock owes a new workspace, with nothing asserted about how long
/// it took.
async fn await_active(router: &MultiServiceRouter, id: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = call(router, "GET", &format!("/workspaces/{id}"), None).await;
        if described.body["workspace"]["status"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "workspace {id} never reached ACTIVE, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A value in the request BODY outside a bound the model declares is refused with
/// `BadRequestException`.
///
/// The rows span the operations that carry a constrained member in their body and
/// the kinds of bound a body member can fail — a `@range` on either side (the
/// recorded case, `secondsToLive` one past its maximum, is one row of five), a
/// `@length` minimum and maximum on four different members, and a `@pattern` —
/// and the member is a different one in nearly every row.
#[tokio::test]
async fn a_body_value_outside_a_modelled_bound_is_refused_as_a_bad_request() {
    let router = emulator();
    let (workspace_id, account_id) = workspace_with_account(&router).await;

    let too_long_key_name = "k".repeat(API_KEY_NAME_MAX_LEN + 1);
    let too_long_account_name = "a".repeat(SERVICE_ACCOUNT_NAME_MAX_LEN + 1);
    let too_long_token_name = "t".repeat(TOKEN_NAME_MAX_LEN + 1);
    let cases: Vec<(&str, &str, String, Value)> = vec![
        (
            "a token lifetime one second past the maximum",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": "ci", "secondsToLive": SECONDS_TO_LIVE_MAX + 1}),
        ),
        (
            "a token lifetime one second below the minimum",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": "ci", "secondsToLive": SECONDS_TO_LIVE_MIN - 1}),
        ),
        (
            "a negative token lifetime",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": "ci", "secondsToLive": -86_400}),
        ),
        (
            "a token name past its length maximum",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": too_long_token_name, "secondsToLive": 600}),
        ),
        (
            "an empty token name",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": "", "secondsToLive": 600}),
        ),
        (
            "an API key lifetime past the maximum",
            "POST",
            format!("/workspaces/{workspace_id}/apikeys"),
            json!({
                "keyName": "too-long-lived",
                "keyRole": "ADMIN",
                "secondsToLive": SECONDS_TO_LIVE_MAX + 1,
            }),
        ),
        (
            "an API key name past its length maximum",
            "POST",
            format!("/workspaces/{workspace_id}/apikeys"),
            json!({
                "keyName": too_long_key_name,
                "keyRole": "ADMIN",
                "secondsToLive": 600,
            }),
        ),
        (
            "an empty service-account name",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts"),
            json!({"name": "", "grafanaRole": "VIEWER"}),
        ),
        (
            "a service-account name past its length maximum",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts"),
            json!({"name": too_long_account_name, "grafanaRole": "VIEWER"}),
        ),
        (
            "a workspace name outside WorkspaceName's pattern",
            "POST",
            "/workspaces".to_string(),
            json!({
                "accountAccessType": "CURRENT_ACCOUNT",
                "permissionType": "SERVICE_MANAGED",
                "authenticationProviders": ["SAML"],
                "workspaceName": "not a legal name",
            }),
        ),
        (
            "a client token outside ClientToken's pattern",
            "POST",
            "/workspaces".to_string(),
            json!({
                "accountAccessType": "CURRENT_ACCOUNT",
                "permissionType": "SERVICE_MANAGED",
                "authenticationProviders": ["SAML"],
                "clientToken": "has a space",
            }),
        ),
        (
            "a configuration document below OverridableConfigurationJson's minimum length",
            "PUT",
            format!("/workspaces/{workspace_id}/configuration"),
            json!({"configuration": "{"}),
        ),
    ];

    for (case, method, uri, body) in cases {
        let refused = call(&router, method, &uri, Some(body)).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, BAD_REQUEST),
            "case {case:?}: a body the request validator rejects must answer a 400 \
             {BAD_REQUEST}, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            INVALID_REQUEST_BODY,
            "case {case:?}: the refusal must state what it validated, got {:?}",
            refused.body
        );
    }

    // And nothing was stored by any of them: the service account still holds no
    // token, and the workspace still holds no API key.
    let tokens = call(
        &router,
        "GET",
        &format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
        None,
    )
    .await;
    assert_eq!(
        tokens.body["serviceAccountTokens"],
        json!([]),
        "a refused create must store nothing, got {:?}",
        tokens.body
    );
    let key_gone = call(
        &router,
        "DELETE",
        &format!("/workspaces/{workspace_id}/apikeys/too-long-lived"),
        None,
    )
    .await;
    assert_eq!(
        (key_gone.status, key_gone.error_code()),
        (404, "ResourceNotFoundException"),
        "a refused API-key create must store nothing, got {} with {:?}",
        key_gone.status,
        key_gone.body
    );
}

/// A value bound to the request URI is not part of the body the validator checks,
/// so its refusal keeps the modelled `ValidationException` and the member's own
/// constraint message.
///
/// The rows span the two URI bindings this service uses — a `@httpLabel` path
/// segment (`workspaceId`, whose `^g-[0-9a-f]{10}$` is failed by a value that is
/// too short, wrongly cased, and not hex at all) and a `@httpQuery` parameter
/// (`maxResults`, on either side of its published `@range`, on two different
/// operations).
#[tokio::test]
async fn a_uri_bound_value_outside_its_bound_keeps_the_modelled_validation_exception() {
    let router = emulator();

    let cases: [(&str, &str, String); 7] = [
        (
            "a workspace id that is not workspace-shaped",
            "GET",
            "/workspaces/not-a-workspace".to_string(),
        ),
        (
            "a workspace id with too few hex digits",
            "GET",
            "/workspaces/g-0123".to_string(),
        ),
        (
            "a workspace id in upper case",
            "GET",
            "/workspaces/g-0123456789A".to_string(),
        ),
        (
            "a malformed workspace id on a sub-resource read",
            "GET",
            "/workspaces/not-a-workspace/serviceaccounts".to_string(),
        ),
        (
            "maxResults below the range minimum on ListWorkspaces",
            "GET",
            "/workspaces?maxResults=0".to_string(),
        ),
        (
            "maxResults past the range maximum on ListWorkspaces",
            "GET",
            format!("/workspaces?maxResults={}", MAX_RESULTS_CEILING + 1),
        ),
        (
            "maxResults past the range maximum on ListVersions",
            "GET",
            format!("/versions?maxResults={}", MAX_RESULTS_CEILING + 1),
        ),
    ];

    for (case, method, uri) in cases {
        let refused = call(&router, method, &uri, None).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, VALIDATION),
            "case {case:?}: a URI-bound value is refused by the service itself, so it must \
             answer a 400 {VALIDATION}, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_ne!(
            refused.message(),
            INVALID_REQUEST_BODY,
            "case {case:?}: the refusal must state the member's own constraint, not the \
             body validator's message, got {:?}",
            refused.body
        );
    }
}

/// A required member the request leaves out is absence, not a value outside a
/// bound: it keeps the modelled `ValidationException` the service's own validator
/// answers.
#[tokio::test]
async fn an_absent_required_member_keeps_the_modelled_validation_exception() {
    let router = emulator();
    let (workspace_id, account_id) = workspace_with_account(&router).await;

    let cases: Vec<(&str, &str, String, Value)> = vec![
        (
            "a token create with no secondsToLive",
            "POST",
            format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
            json!({"name": "ci"}),
        ),
        (
            "an API key create with no keyRole",
            "POST",
            format!("/workspaces/{workspace_id}/apikeys"),
            json!({"keyName": "no-role", "secondsToLive": 600}),
        ),
        (
            "a workspace create with no permissionType",
            "POST",
            "/workspaces".to_string(),
            json!({
                "accountAccessType": "CURRENT_ACCOUNT",
                "authenticationProviders": ["SAML"],
            }),
        ),
    ];

    for (case, method, uri, body) in cases {
        let refused = call(&router, method, &uri, Some(body)).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, VALIDATION),
            "case {case:?}: an absent required member must answer a 400 {VALIDATION}, got \
             {} with {:?}",
            refused.status,
            refused.body
        );
    }
}

/// The URI a tagging call goes to: the tagging operations bind `resourceArn` to a single,
/// NON-greedy `{resourceArn}` path segment, so a client percent-encodes the ARN's `:` and
/// `/` before putting it in the path — exactly as an AWS SDK does.
fn tags_uri(arn: &str) -> String {
    let encoded: String = arn
        .chars()
        .map(|c| match c {
            ':' => "%3A".to_string(),
            '/' => "%2F".to_string(),
            other => other.to_string(),
        })
        .collect();
    format!("/tags/{encoded}")
}

/// The ARN of a workspace in this account and the region the test's credential scope names:
/// `arn:aws:grafana:<region>:<account>:/workspaces/<workspaceId>`.
fn workspace_arn(id: &str) -> String {
    format!(
        "arn:aws:grafana:eu-west-1:{}:/workspaces/{id}",
        ::engine::emulator_account_id()
    )
}

/// One case of the outside-the-body table: its name, the method, the URI, and the headers
/// the request carries beside the ones every call sends.
type OutsideTheBodyCase = (&'static str, &'static str, String, Vec<(&'static str, String)>);

/// THE RULE, over every place a request carries a value that is NOT its body: a value the
/// body validator did not read keeps the modelled `ValidationException` and the member's own
/// constraint, whichever operation carried it and whichever bound it broke.
///
/// The rows span the three bindings this model uses outside the body — a `@httpLabel` path
/// segment, a `@httpQuery` parameter (including one element of a query LIST) and a
/// `@httpHeader` — across seven operations and four HTTP methods, and the constraint classes
/// such a value can break: a `@length` maximum, a `@range` on either side, a `@pattern` and
/// an enumerated value set. `keyName`, the path label of `DeleteWorkspaceApiKey`, is one row
/// of eleven.
#[tokio::test]
async fn a_value_the_request_carries_outside_its_body_keeps_the_modelled_validation_exception() {
    let router = emulator();
    let (workspace_id, account_id) = workspace_with_account(&router).await;
    let arn = workspace_arn(&workspace_id);

    // (case, method, uri, headers) — every row carries no request body at all, or a body the
    // operation would otherwise accept, so what each refusal is about is the value outside it.
    let too_long_key_name = "k".repeat(API_KEY_NAME_MAX_LEN + 1);
    let far_too_long_key_name = "k".repeat(API_KEY_NAME_MAX_LEN * 2);
    let too_long_sso_id = "u".repeat(SSO_ID_MAX_LEN + 1);
    let too_long_tag_key = "t".repeat(TAG_KEY_MAX_LEN + 1);
    let too_long_token = "g".repeat(GRAFANA_TOKEN_MAX_LEN + 1);
    let cases: Vec<OutsideTheBodyCase> = vec![
        (
            "a key-name path segment one character past its length maximum",
            "DELETE",
            format!("/workspaces/{workspace_id}/apikeys/{too_long_key_name}"),
            vec![],
        ),
        (
            "a key-name path segment far past its length maximum",
            "DELETE",
            format!("/workspaces/{workspace_id}/apikeys/{far_too_long_key_name}"),
            vec![],
        ),
        (
            "a workspace-id path segment outside its pattern on a sub-resource delete",
            "DELETE",
            format!("/workspaces/not-a-workspace/apikeys/{too_long_key_name}"),
            vec![],
        ),
        (
            "a service-account path segment beside a page size past its range maximum",
            "GET",
            format!(
                "/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens?maxResults={}",
                MAX_RESULTS_CEILING + 1
            ),
            vec![],
        ),
        (
            "a user-id query parameter past its length maximum",
            "GET",
            format!("/workspaces/{workspace_id}/permissions?userId={too_long_sso_id}"),
            vec![],
        ),
        (
            "a group-id query parameter past its length maximum",
            "GET",
            format!("/workspaces/{workspace_id}/permissions?groupId={too_long_sso_id}"),
            vec![],
        ),
        (
            "a user-type query parameter outside its value set",
            "GET",
            format!("/workspaces/{workspace_id}/permissions?userType=SSO_ROBOT"),
            vec![],
        ),
        (
            "a page size below the range minimum on a permissions listing",
            "GET",
            format!("/workspaces/{workspace_id}/permissions?maxResults=0"),
            vec![],
        ),
        (
            "one element of the tag-keys query list past its length maximum",
            "DELETE",
            format!("{}?tagKeys=owner&tagKeys={too_long_tag_key}", tags_uri(&arn)),
            vec![],
        ),
        (
            "a workspace-id query parameter outside its pattern on a versions listing",
            "GET",
            "/versions?workspace-id=not-a-workspace".to_string(),
            vec![],
        ),
        (
            "a Grafana-Token header past its length maximum",
            "POST",
            format!("/workspaces/{workspace_id}/licenses/{LICENSE_TYPE}"),
            vec![(GRAFANA_TOKEN_HEADER, too_long_token)],
        ),
    ];

    for (case, method, uri, headers) in cases {
        let headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let refused = call_with_headers(&router, method, &uri, None, &headers).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, VALIDATION),
            "case {case:?}: a value the body validator never read is refused by the service \
             itself, so it must answer a 400 {VALIDATION}, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_ne!(
            refused.message(),
            INVALID_REQUEST_BODY,
            "case {case:?}: the refusal must state the member's own constraint, not the \
             body validator's message, got {:?}",
            refused.body
        );
    }
}

/// THE RULE from the side that no list of member names can answer: ONE member name is
/// placed by the operation that carried it, so `keyName` outside its `@length` is the body
/// validator's refusal on the create that carries it in the body and the service's own
/// modelled refusal on the delete that carries it as a path segment — and the refused delete
/// leaves the key it did not name in place.
#[tokio::test]
async fn one_member_name_is_placed_by_the_operation_that_carried_it() {
    let router = emulator();
    let (workspace_id, _) = workspace_with_account(&router).await;

    let created = call(
        &router,
        "POST",
        &format!("/workspaces/{workspace_id}/apikeys"),
        Some(json!({"keyName": "dashboards", "keyRole": "ADMIN", "secondsToLive": 600})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the key this case deletes must be created, got {} with {:?}",
        created.status, created.body
    );

    let too_long = "k".repeat(API_KEY_NAME_MAX_LEN + 1);
    let in_the_body = call(
        &router,
        "POST",
        &format!("/workspaces/{workspace_id}/apikeys"),
        Some(json!({"keyName": too_long, "keyRole": "ADMIN", "secondsToLive": 600})),
    )
    .await;
    assert_eq!(
        (in_the_body.status, in_the_body.error_code(), in_the_body.message()),
        (400, BAD_REQUEST, INVALID_REQUEST_BODY),
        "the create carries keyName in its BODY, so the body validator must refuse it, got \
         {} with {:?}",
        in_the_body.status,
        in_the_body.body
    );

    let in_the_path = call(
        &router,
        "DELETE",
        &format!("/workspaces/{workspace_id}/apikeys/{too_long}"),
        None,
    )
    .await;
    assert_eq!(
        (in_the_path.status, in_the_path.error_code()),
        (400, VALIDATION),
        "the delete carries keyName as a path segment and sends no body at all, so the \
         service's own modelled refusal must answer it, got {} with {:?}",
        in_the_path.status,
        in_the_path.body
    );
    assert!(
        in_the_path.message().contains("keyName")
            && in_the_path
                .message()
                .contains(&API_KEY_NAME_MAX_LEN.to_string()),
        "the refusal must state the member and the bound it broke, got {:?}",
        in_the_path.message()
    );

    // And the refusal touched nothing: the key the workspace does hold is still there.
    let deleted = call(
        &router,
        "DELETE",
        &format!("/workspaces/{workspace_id}/apikeys/dashboards"),
        None,
    )
    .await;
    assert_eq!(
        (deleted.status, deleted.body["keyName"].as_str()),
        (200, Some("dashboards")),
        "a refused delete must leave the stored key in place, got {} with {:?}",
        deleted.status,
        deleted.body
    );
}
