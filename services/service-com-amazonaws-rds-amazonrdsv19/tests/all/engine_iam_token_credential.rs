// SPDX-License-Identifier: CC0-1.0

//! What CREDENTIAL an IAM authentication token presented to a DB instance's engine endpoint has
//! to be signed with.
//!
//! The rule under test: a token is a SigV4-presigned `connect` request, and the signature is
//! what binds its claims — the DB user, the endpoint, the Region and the window — to whoever
//! holds the credential that signed it. This emulator can recompute that signature only for the
//! credential it PUBLISHES, so for every other one the demand it makes instead is that the
//! credential the token's scope names be one THIS ACCOUNT HAS ISSUED: a live session the token
//! service minted, or an access key IAM holds for one of its users. A string composed by a
//! caller holding no credential of the account — the endpoint address, a Region and a database
//! user name are all public — names no such credential and admits nobody.
//!
//! The rows span what the rule generalises over: which kind of credential signed the token (an
//! IAM user's long-term key, a role session the token service minted, an expired one, and a key
//! id no store accounts for), with the claims held constant so that the credential is the only
//! thing each row varies.
//!
//! Nothing here waits out a span: the instance is brought to `available` by polling a reporting
//! call, through the helper the engine-endpoint suites share.

use std::sync::Arc;
use std::time::SystemTime;

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, Transport, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{expect_ok, REGION};
use crate::engine_role_grants::auth_token;

/// The database user every login below is made as, and the role grant that enables it for token
/// authentication.
const IAM_USER: &str = "iamuser";

/// The API versions the two credential services' own front doors take.
const IAM_API_VERSION: &str = "2010-05-08";
const STS_API_VERSION: &str = "2011-06-15";

/// The lifetime a token states, which is the one `generate_db_auth_token` states.
const TOKEN_LIFETIME: u64 = 900;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The emulator the rows drive: this service beside the IAM and token services on ONE shared
/// engine, exactly as the assembled router mounts them, so the credentials a row mints are the
/// ones the instance's endpoint reads.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Verifying signatures is the emulator's concern, not this service's; these calls sign
    // nothing, so the scope header is read for the key id and the Region alone.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_rds_amazonrdsv19::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// One query-protocol call to the credential service `service`.
async fn credential_call(
    router: &MultiServiceRouter,
    case: &str,
    service: &str,
    api_version: &str,
    action: &str,
    params: &[(&str, String)],
) -> String {
    let mut body = format!("Action={action}&Version={api_version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&encoded(name));
        body.push('=');
        body.push_str(&encoded(value));
    }
    let host = match service {
        "iam" => "iam.amazonaws.com".to_string(),
        other => format!("{other}.{REGION}.amazonaws.com"),
    };
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host.clone())
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=EMULATORACCOUNT/20260101/{REGION}/{service}/\
                 aws4_request, SignedHeaders=host, Signature=unverified"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed query request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    expect_ok(&format!("{case}: {action}"), (status, body))
}

/// One value as a client puts it in an `application/x-www-form-urlencoded` body.
fn encoded(value: &str) -> String {
    let mut written = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                written.push(char::from(byte));
            }
            other => written.push_str(&format!("%{other:02X}")),
        }
    }
    written
}

/// The one value the element `name` carries in an awsQuery response.
fn text(envelope: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let at = match envelope.find(&open) {
        Some(at) => at + open.len(),
        None => return String::new(),
    };
    let end = envelope[at..].find(&close).map_or(envelope.len(), |end| at + end);
    envelope[at..end].to_string()
}

#[tokio::test]
async fn a_token_signed_with_a_credential_this_account_never_issued_admits_nobody() {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        "emu-pg-token-credential",
        "postgres",
        &params![
            "EngineVersion" => "16.4",
            "EnableIAMDatabaseAuthentication" => "true",
        ],
    )
    .await;
    // The engine-side half: the role, and the grant that enables it for token authentication.
    let mut master = postgres_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    for statement in [
        format!("CREATE USER {IAM_USER}"),
        format!("GRANT rds_iam TO {IAM_USER}"),
    ] {
        master
            .query(&statement)
            .await
            .unwrap_or_else(|refusal| panic!("{statement:?} must run, got {refusal:?}"));
    }

    // An IAM user's long-term key, and a role session the token service minted: two credentials
    // this account HAS issued.
    credential_call(
        &router,
        "the IAM user",
        "iam",
        IAM_API_VERSION,
        "CreateUser",
        &params!["UserName" => "emu-token-user"],
    )
    .await;
    let minted = credential_call(
        &router,
        "the IAM user's key",
        "iam",
        IAM_API_VERSION,
        "CreateAccessKey",
        &params!["UserName" => "emu-token-user"],
    )
    .await;
    let user_key = text(&minted, "AccessKeyId");
    assert!(
        !user_key.is_empty(),
        "setup: the access key must be minted, got {minted}"
    );
    let trust = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"AWS":"arn:aws:iam::{}:root"}},"Action":"sts:AssumeRole"}}]}}"#,
        engine::emulator_account_id()
    );
    credential_call(
        &router,
        "the role",
        "iam",
        IAM_API_VERSION,
        "CreateRole",
        &params![
            "RoleName" => "emu-token-role",
            "AssumeRolePolicyDocument" => trust,
        ],
    )
    .await;
    let assumed = credential_call(
        &router,
        "the role session",
        "sts",
        STS_API_VERSION,
        "AssumeRole",
        &params![
            "RoleArn" => format!(
                "arn:aws:iam::{}:role/emu-token-role",
                engine::emulator_account_id()
            ),
            "RoleSessionName" => "emu-token-session",
        ],
    )
    .await;
    let session_key = text(&assumed, "AccessKeyId");
    assert!(
        !session_key.is_empty(),
        "setup: the role session must be minted, got {assumed}"
    );

    let now = SystemTime::now();
    // (case, the access key id the token's scope names, whether the login is admitted)
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "a token signed with an IAM user's own access key",
            user_key.clone(),
            true,
        ),
        (
            "a token signed with a role session the token service minted",
            session_key.clone(),
            true,
        ),
        (
            // The endpoint, the Region and the database user are all public, so this is the
            // string a caller holding nothing composes.
            "a token naming a key id no store of this account accounts for",
            "AKIANOTHISACCOUNTS".to_string(),
            false,
        ),
        (
            "a token naming the published form of a session key nothing minted",
            "ASIANOTHISACCOUNTS".to_string(),
            false,
        ),
    ];
    for (case, key_id, admitted) in rows {
        let token = signed_as(&key_id, &address, port, IAM_USER, REGION, now);
        let opened = postgres_login(
            &address,
            port,
            Transport::Tls,
            IAM_USER,
            &token,
            Some(DATABASE),
        )
        .await;
        assert_eq!(
            opened.is_ok(),
            admitted,
            "case {case:?}: expected admitted={admitted}, got {:?}",
            opened.err()
        );
    }
}

/// The token [`auth_token`] builds, with the access key id its credential scope names replaced
/// by `key_id` — so each row above varies the CREDENTIAL and nothing else.
fn signed_as(
    key_id: &str,
    host: &str,
    port: u16,
    user: &str,
    region: &str,
    signed_at: SystemTime,
) -> String {
    let token = auth_token(host, port, user, region, signed_at, TOKEN_LIFETIME);
    let (before, rest) = token
        .split_once("X-Amz-Credential=")
        .expect("the token carries a credential scope");
    let (scope, after) = rest
        .split_once("&")
        .expect("the credential scope is followed by the rest of the query");
    let (_, within) = scope
        .split_once("%2F")
        .expect("the scope carries the date after the key id");
    format!("{before}X-Amz-Credential={key_id}%2F{within}&{after}")
}
