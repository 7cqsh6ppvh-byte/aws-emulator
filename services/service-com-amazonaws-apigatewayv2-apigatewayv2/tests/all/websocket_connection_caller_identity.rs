// SPDX-License-Identifier: CC0-1.0

//! WHO a WEBSOCKET connection's calls are made as: the principal the credential the OPENING
//! HANDSHAKE presented speaks for, as every call of that connection reports it.
//!
//! The rule these rows assert, one level above the recorded case (one session, one message):
//!
//! > The opening handshake is the only call a client of a WebSocket api SIGNS — a frame carries
//! > no credential of its own — so the gateway resolves the principal that credential speaks
//! > for once, when the connection is admitted, and every call of that connection reports it
//! > under `requestContext.identity`: `userArn` ("the ARN of the effective user identified
//! > after authentication"), `accountId`, `caller` and `user` (the principal's own identifier)
//! > and `accessKey` (the key the request was signed with). WHICH principal that is follows the
//! > credential: the assumed-role session a temporary credential was minted for, the IAM user
//! > that owns a long-term access key, and the account's own published credential for a key
//! > neither holds. A connection admitted with no credential at all has no principal to
//! > report.
//!
//! Every value asserted below is one the gateway RESOLVED out of the stores that hold those
//! identities — the token service's sessions and IAM's access keys, seeded through those
//! services' own state on the shared engine, as `service-com-amazonaws-xray-awsxray`'s
//! identity suite seeds them — and read back through a mapping template the serving route
//! rendered, so what is asserted is what a handler and a template actually see.
//!
//! The rows span what the rule generalises over: WHICH KIND of principal the presented
//! credential speaks for (an assumed-role session, an IAM user's long-term key, a key this
//! account holds no record of), and a handshake presenting NO credential at all, which the
//! `AWS_IAM` `$connect` route refuses outright.
//!
//! Every principal below holds the `execute-api:Invoke` grant the `AWS_IAM` `$connect` route
//! then authorizes it against, because what this suite is about is WHO a credential names and
//! not whether that principal may invoke the route (which is
//! `websocket_connect_iam_credential.rs`'s own question): a handshake is admitted here, so
//! the identity it was admitted as can be read back off a frame.
//!
//! What this suite does NOT own is whether a presented signature VERIFIES — that is
//! `websocket_connect_signed_handshake.rs`, against an emulator whose request authentication
//! is on — nor which credential an `AWS_IAM` route requires at all
//! (`websocket_connect_iam_credential.rs`). This emulator verifies no signature, so every
//! credential below is accepted as presented and what is left to assert is WHO it names. That
//! each of the three calls of a connection reports the same principal is pinned in the unit
//! table of `src/service/websocket/event.rs`, over the event itself.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::call;
use crate::http_api_backend_dispatch::given_function;
use crate::websocket_handshake_data_plane::CLIENT_KEY;
use crate::websocket_transport_data_plane::{
    create_api, create_integration, create_integration_response, create_route, create_stage,
    dial_loopback, exchanged_reply, ClientSocket,
};

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The route a frame selects, and the action that selects it.
const ROUTE_KEY: &str = "whoami";

/// The IAM user, its long-term access key id, and the role whose session the rows present.
///
/// `pub(crate)` where the sibling suite that drives the HTTP plane's own `AWS_IAM` route reads
/// them (`http_api_iam_route_caller_identity`): both planes resolve a presented credential
/// through one reading, so they present the SAME seeded principals rather than seeding a
/// second set.
const USER_NAME: &str = "socket-caller";
pub(crate) const USER_ID: &str = "AIDAEXAMPLESOCKETUSER";
pub(crate) const USER_KEY_ID: &str = "AKIAEXAMPLESOCKETKEY";
const ROLE_NAME: &str = "socket-role";
const SESSION_NAME: &str = "socket-session";
pub(crate) const SESSION_KEY_ID: &str = "ASIAEXAMPLESOCKETKEY";

/// The inline policy each seeded principal carries: `execute-api:Invoke` on every resource,
/// which is the grant an `AWS_IAM` route authorizes its caller against before anything that
/// route fronts. Named for what it grants; no row asserts on it.
const INVOKE_POLICY_NAME: &str = "socket-invoke";
const INVOKE_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"execute-api:Invoke","Resource":"*"}]}"#;

/// An access key id of the shape AWS mints long-term credentials under that neither store
/// holds a record for, which is the account's own published credential.
pub(crate) const UNHELD_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// How long the seeded session lasts: an hour, the token service's own default. No row
/// asserts on it.
const SESSION_SECONDS: i32 = 3_600;

/// The `$connect` handler the api fronts: it admits every connection request it is handed, so
/// what decides a handshake below is the credential in front of it.
pub(crate) const ADMITS_THE_CONNECTION: &str =
    "def lambda_handler(event, context):\n    return {'statusCode': 200}\n";

/// The response template the serving route renders for the client: the identity members the
/// gateway reports about the call, so the frame read back IS what a reader of the call sees.
const IDENTITY_TEMPLATE: &str = concat!(
    r#"{"userArn":"$context.identity.userArn","#,
    r#""accountId":"$context.identity.accountId","#,
    r#""caller":"$context.identity.caller","#,
    r#""user":"$context.identity.user","#,
    r#""accessKey":"$context.identity.accessKey"}"#
);

/// The status the gateway refuses a connection request whose credential did not admit it with.
const FORBIDDEN: u16 = 403;

/// This service and AWS Lambda over ONE engine, with request authentication off. The token
/// service's and IAM's stores live on that same engine, which is where the principals the rows
/// present are seeded; neither service has to be mounted for its store to hold them.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The ARN the account holds the IAM user under.
pub(crate) fn user_arn() -> String {
    format!(
        "arn:aws:iam::{}:user/{USER_NAME}",
        ::engine::emulator_account_id()
    )
}

/// The ARN the account holds the role under.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/{ROLE_NAME}",
        ::engine::emulator_account_id()
    )
}

/// The principal ARN the seeded session speaks for, which `AssumeRole` reports as its
/// `AssumedRoleUser`.
pub(crate) fn session_arn() -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{ROLE_NAME}/{SESSION_NAME}",
        ::engine::emulator_account_id()
    )
}

/// The session's own principal identifier, "<RoleId>:<RoleSessionName>".
pub(crate) fn session_user_id() -> String {
    format!("{}:{SESSION_NAME}", sts::role_id(&role_arn()))
}

/// Record the IAM user [`USER_KEY_ID`] belongs to, the way `iam:CreateUser` and
/// `iam:CreateAccessKey` record one.
pub(crate) fn given_user_key(engine: &Arc<engine::InMemoryEngine>) {
    let minted = ::aws_smithy_types::DateTime::from_secs(0);
    let store = iam::service_state(&**engine).expect("the IAM store");
    let mut store = store.lock();
    store.users.insert(
        iam::name_key(USER_NAME),
        service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::User {
            path: "/".to_string(),
            user_name: USER_NAME.to_string(),
            user_id: USER_ID.to_string(),
            arn: user_arn(),
            create_date: minted,
            password_last_used: None,
            permissions_boundary: None,
            tags: None,
        },
    );
    store.access_keys.insert(
        USER_KEY_ID.to_string(),
        iam::AccessKeyRecord {
            user_key: iam::name_key(USER_NAME),
            status: iam::ACCESS_KEY_ACTIVE_STATUS.to_string(),
            create_date: minted,
        },
    );
    store.user_inline_policies.insert(
        iam::name_key(USER_NAME),
        [(
            iam::name_key(INVOKE_POLICY_NAME),
            iam::InlinePolicy {
                policy_name: INVOKE_POLICY_NAME.to_string(),
                policy_document: INVOKE_POLICY.to_string(),
            },
        )]
        .into_iter()
        .collect(),
    );
}

/// Record the role the seeded session speaks for, with the invoke grant in force on it — the
/// way `iam:CreateRole` and `iam:PutRolePolicy` record one. An assumed-role session's
/// permissions are the ROLE's, so this is where the session's own grant lives.
fn given_role(engine: &Arc<engine::InMemoryEngine>) {
    let store = iam::service_state(&**engine).expect("the IAM store");
    let mut store = store.lock();
    store.roles.insert(
        iam::name_key(ROLE_NAME),
        service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::Role {
            path: "/".to_string(),
            role_name: ROLE_NAME.to_string(),
            role_id: sts::role_id(&role_arn()),
            arn: role_arn(),
            create_date: ::aws_smithy_types::DateTime::from_secs(0),
            assume_role_policy_document: None,
            description: None,
            max_session_duration: None,
            max_signin_session_duration: None,
            permissions_boundary: None,
            tags: None,
            role_last_used: None,
            source_role_template: None,
        },
    );
    store.role_inline_policies.insert(
        iam::name_key(ROLE_NAME),
        [(
            iam::name_key(INVOKE_POLICY_NAME),
            iam::InlinePolicy {
                policy_name: INVOKE_POLICY_NAME.to_string(),
                policy_document: INVOKE_POLICY.to_string(),
            },
        )]
        .into_iter()
        .collect(),
    );
}

/// Record the assumed-role session [`SESSION_KEY_ID`] was minted for, the way `sts:AssumeRole`
/// records one — with the ROLE it speaks for beside it ([`given_role`]).
///
/// The two go together: an assumed-role session's permissions are the ROLE's, and an `AWS_IAM`
/// route authorizes `execute-api:Invoke` for that principal before anything the route fronts
/// is reached, so the record its grant lives on is planted with the session itself. Every suite
/// that reuses this session therefore presents a credential the route admits.
pub(crate) fn given_session(engine: &Arc<engine::InMemoryEngine>) {
    given_role(engine);
    let vend = sts::NewSession {
        role_arn: Some(role_arn()),
        ..sts::NewSession::new(
            sts::Identity {
                user_id: session_user_id(),
                account: ::engine::emulator_account_id().to_string(),
                arn: session_arn(),
            },
            sts::SessionKind::AssumedRole,
            SESSION_SECONDS,
        )
    };
    let store = sts::service_state(&**engine).expect("the token service's store");
    store
        .lock()
        .insert(vend.into_session(SESSION_KEY_ID, SystemTime::now()))
        .expect("the session is recorded");
}

/// A SigV4 `Authorization` field presenting `access_key_id`, scoped to the signing name an
/// invoke of a deployed stage is signed under. The signature is not checked on this emulator.
pub(crate) fn presenting(access_key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20261021/us-east-1/execute-api/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Open a connection to the api's `stage`, presenting `credential` in the handshake's
/// `Authorization` field when it carries one: the established socket, or the status the
/// handshake was refused with.
pub(crate) async fn connected(
    case: &str,
    authority: &str,
    stage: &str,
    credential: Option<String>,
) -> Result<ClientSocket, u16> {
    let stream = dial_loopback(case, authority).await.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the announced socket {authority:?} must accept a connection, got \
             {error}"
        )
    });
    let mut request = http::Request::builder()
        .method("GET")
        .uri(format!("ws://{authority}/{stage}"))
        // The RFC 6455 §4.1 fields of an opening handshake, stated here because the client
        // library is handed a whole request rather than a URI: this suite's rows differ only
        // in the credential they add beside them.
        .header("host", authority)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", CLIENT_KEY);
    if let Some(credential) = credential {
        request = request.header("authorization", credential);
    }
    let request = request.body(()).expect("the handshake request builds");
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((socket, _response)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(error) => panic!("case {case:?}: the handshake failed before any answer: {error}"),
    }
}

/// One row: the credential the handshake presents, and the principal the call must then be
/// reported as.
struct Row {
    case: &'static str,
    access_key_id: &'static str,
    /// What `identity.userArn` and `identity.caller` must carry for it.
    user_arn: fn() -> String,
    principal_id: fn() -> String,
}

#[tokio::test]
async fn every_call_of_a_connection_reports_the_principal_the_handshake_presented() {
    let rows: &[Row] = &[
        Row {
            case: "an assumed-role session's temporary credential",
            access_key_id: SESSION_KEY_ID,
            user_arn: session_arn,
            principal_id: session_user_id,
        },
        Row {
            case: "an IAM user's long-term access key",
            access_key_id: USER_KEY_ID,
            user_arn,
            principal_id: || USER_ID.to_string(),
        },
        Row {
            case: "an access key id neither store holds, which is the account's own credential",
            access_key_id: UNHELD_KEY_ID,
            user_arn: || sts::ambient_identity().arn,
            principal_id: || sts::ambient_identity().user_id,
        },
    ];

    let case = "a signed WebSocket connection";
    let (emulator, engine) = emulator();
    given_user_key(&engine);
    given_session(&engine);

    let api = create_api(&emulator, case, "connection-identity").await;
    // `$connect` requires a credential of its caller — "AWS_IAM for using AWS IAM
    // permissions" — and the function behind it admits every connection request, so what
    // decides a handshake here is the credential it presents.
    let admits = given_function(
        &emulator,
        &engine,
        case,
        "websocket-admits-the-connection",
        ADMITS_THE_CONNECTION,
    )
    .await;
    let connect = create_integration(
        &emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": admits,
            "integrationMethod": "POST"
        }),
    )
    .await;
    let (status, route) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{}/routes", api.api_id),
        Some(json!({
            "routeKey": "$connect",
            "authorizationType": "AWS_IAM",
            "target": format!("integrations/{connect}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute for $connect must answer 201, got {route}"
    );

    // The route each frame selects answers with the identity the gateway reports for the
    // call, rendered from the call's own context.
    let reporter = create_integration(
        &emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "MOCK",
            "requestTemplates": { "$default": "{\"statusCode\": 200}" }
        }),
    )
    .await;
    create_integration_response(
        &emulator,
        case,
        &api.api_id,
        &reporter,
        json!({
            "integrationResponseKey": "$default",
            "responseTemplates": { "$default": IDENTITY_TEMPLATE }
        }),
    )
    .await;
    create_route(&emulator, case, &api.api_id, ROUTE_KEY, &reporter, true).await;
    create_stage(&emulator, case, &api.api_id, STAGE, true).await;

    for row in rows {
        let mut socket = connected(
            row.case,
            &api.authority,
            STAGE,
            Some(presenting(row.access_key_id)),
        )
        .await
        .unwrap_or_else(|status| {
            panic!(
                "case {:?}: the signed handshake must be admitted, got {status}",
                row.case
            )
        });
        let frame = exchanged_reply(
            row.case,
            &mut socket,
            &json!({ "action": ROUTE_KEY }).to_string(),
        )
        .await;
        let reported: Value = serde_json::from_str(&frame).unwrap_or_else(|error| {
            panic!(
                "case {:?}: expected the rendered identity, got {frame:?} ({error})",
                row.case
            )
        });
        let principal = (row.principal_id)();
        assert_eq!(
            reported,
            json!({
                "userArn": (row.user_arn)(),
                "accountId": ::engine::emulator_account_id(),
                "caller": principal,
                "user": principal,
                "accessKey": row.access_key_id,
            }),
            "case {:?}: expected the call reported as the principal the presented credential \
             speaks for, got {reported}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_handshake_presenting_no_credential_establishes_no_connection_to_report() {
    // The other half of the rule: an `AWS_IAM` `$connect` route admits nobody unsigned, so a
    // handshake presenting no credential never becomes a connection whose calls could report
    // a principal.
    let case = "an unsigned handshake to an AWS_IAM $connect route";
    let (emulator, engine) = emulator();
    let api = create_api(&emulator, case, "connection-identity-unsigned").await;
    let admits = given_function(
        &emulator,
        &engine,
        case,
        "websocket-admits-the-unsigned-connection",
        ADMITS_THE_CONNECTION,
    )
    .await;
    let connect = create_integration(
        &emulator,
        case,
        &api.api_id,
        json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": admits,
            "integrationMethod": "POST"
        }),
    )
    .await;
    let (status, route) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{}/routes", api.api_id),
        Some(json!({
            "routeKey": "$connect",
            "authorizationType": "AWS_IAM",
            "target": format!("integrations/{connect}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute for $connect must answer 201, got {route}"
    );
    create_stage(&emulator, case, &api.api_id, STAGE, true).await;

    let refused = connected(case, &api.authority, STAGE, None).await;
    match refused {
        Err(status) => assert_eq!(
            status, FORBIDDEN,
            "case {case:?}: expected the unsigned handshake refused {FORBIDDEN}, got {status}"
        ),
        Ok(_socket) => panic!(
            "case {case:?}: an AWS_IAM $connect route must not admit an unsigned handshake"
        ),
    }
}
