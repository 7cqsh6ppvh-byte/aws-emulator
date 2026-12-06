// SPDX-License-Identifier: CC0-1.0

//! WHICH identities a function's resource-based policy may be granted to, end to end over the
//! restJson1 wire.
//!
//! The rule under test: `AddPermission$Principal` is "The Amazon Web Services service, Amazon
//! Web Services account, IAM user, or IAM role that invokes the function"
//! (`smithy_query(query="doc", shape="AddPermissionRequest", member="Principal")`), so a grant
//! may name the wildcard, an account id, the ARN of an identity IAM itself holds (the account
//! root, a user, a role) or a service's domain-style identifier — and NOT one of the temporary
//! sessions STS mints for a credential it vended (an assumed-role session, a federated user),
//! which is not one of those forms and stops existing with the credential it belongs to. Such
//! a value is refused `400 InvalidParameterValueException` with the fixed sentence, nothing is
//! stored, and no invocation is authorized by a statement that was never written.
//!
//! The way a role's sessions ARE admitted is a grant on the ROLE, which this suite drives to
//! the end: the same session credential that the session-ARN grant does not get is served once
//! the role's own ARN is granted.
//!
//! The rows differ along what the rule generalises over: the identity kind the ARN names
//! (root, user, path'd role, assumed-role session, federated user), the partition it sits in,
//! and the non-ARN forms a grant may name.
//!
//! The decision is the real one: the role is made with IAM's own `CreateRole` and assumed
//! through STS's own `AssumeRole` over the same engine, so the session the invocation signs
//! with is one this emulator vended.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateFunction`, `AddPermission`, `GetPolicy` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The Region every request below signs for and addresses.
const REGION: &str = "us-east-1";

/// The access key id standing for the account's own published credential: neither STS nor IAM
/// holds a record for it, so it resolves to the account's own identity. Every fixture is built
/// with it.
const ACCOUNT_KEY_ID: &str = "AKIDTESTONLYACCOUNT1";

/// A well-formed execution role ARN for the created function, satisfying the model's `RoleArn`
/// pattern. It is not a role any CALLER assumes.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module the handler of the uploaded package lives in.
const HANDLER: &str = "lambda_function.lambda_handler";

/// A handler whose returned value proves the RUN happened rather than the request merely
/// having been accepted.
const SOURCE: &str = "def lambda_handler(event, context):\n    return {'ran': True}\n";

/// The session name the role below is assumed under.
const SESSION: &str = "probe";

/// The action every grant and every invocation below is about.
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The fixed sentence a `Principal` in none of the documented forms is refused with. Spelled
/// out here rather than read from the crate, so a change to that constant fails this suite.
const INVALID_PRINCIPAL: &str =
    "The provided principal was invalid. Please check the principal and try again.";

/// How long past a due instant this suite waits before calling. The transition is owed by the
/// CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(100);

/// The account id every ARN of this emulator carries.
fn account() -> &'static str {
    ::engine::emulator_account_id()
}

/// The ARN the account holds the role `role` under.
fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{}:role/{role}", account())
}

/// The principal ARN a session assumed from `role` speaks for.
fn session_arn(role: &str) -> String {
    format!("arn:aws:sts::{}:assumed-role/{role}/{SESSION}", account())
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn error_code(&self) -> String {
        self.error_type
            .clone()
            .or_else(|| {
                self.json()
                    .get("__type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    fn message(&self) -> String {
        let document = self.json();
        document
            .get("Message")
            .or_else(|| document.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// Lambda beside the IAM and STS services over ONE shared engine, which is what `core/router`
/// assembles.
fn router_with_identity() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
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

/// One Lambda request signed with `access_key_id`.
async fn lambda(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    body: &[u8],
) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        error_type: parts
            .headers
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body,
    }
}

/// Percent-encode one component of an `application/x-www-form-urlencoded` body, which is how
/// an `awsQuery` parameter travels.
fn form_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The text of the first `<tag>` element of an XML body.
fn xml_element(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// One `awsQuery` call to IAM or STS, signed with the account's own credential.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.amazonaws.com/"))
        .header("host", format!("{signing_name}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// A .zip deployment package holding [`SOURCE`] as `lambda_function.py`.
fn package() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// Create the function `function` with the account's own credential, and wait out the
/// provisioning window the create documents.
async fn given_function(router: &MultiServiceRouter, function: &str) {
    // The create resolves the execution role against this account's IAM before it stores
    // anything, and IAM is mounted here, so the role is provisioned through its own
    // `CreateRole` first.
    crate::event_source_mapping_role_access::given_execution_role(router, function, EXECUTION_ROLE)
        .await;
    let created = lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": function,
            "Role": EXECUTION_ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 5,
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(package()) },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {function:?}: CreateFunction must succeed, got {} {}",
        created.status,
        created.text()
    );
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// `AddPermission` on `function`, granting [`INVOKE_ACTION`] to `principal` under `sid`.
async fn add_permission(
    router: &MultiServiceRouter,
    function: &str,
    sid: &str,
    principal: &str,
) -> Answer {
    lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        &serde_json::to_vec(&json!({
            "StatementId": sid,
            "Action": INVOKE_ACTION,
            "Principal": principal,
        }))
        .expect("the grant body serializes"),
    )
    .await
}

/// `GetPolicy` on `function`.
async fn get_policy(router: &MultiServiceRouter, function: &str) -> Answer {
    lambda(
        router,
        ACCOUNT_KEY_ID,
        "GET",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        &[],
    )
    .await
}

/// Create the role `role` through `iam:CreateRole`, assume it through `sts:AssumeRole`, and
/// answer the access key id of the session.
async fn given_assumed_role(router: &MultiServiceRouter, case: &str, role: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{}:root", account()) },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, body) = query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", role.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole must succeed, got {status} {body}"
    );
    let (status, body) = query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", role_arn(role)),
            ("RoleSessionName", SESSION.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssumeRole must succeed, got {status} {body}"
    );
    xml_element(&body, "AccessKeyId").unwrap_or_else(|| {
        panic!("case {case:?}: AssumeRole must answer an AccessKeyId, got {body}")
    })
}

/// One principal row: the value a grant names, and whether it names an identity at all.
struct PrincipalCase {
    case: &'static str,
    principal: String,
    admitted: bool,
}

/// The rows, spanning the identity kinds an ARN names, the partitions one sits in and the
/// non-ARN forms a grant may name.
fn principal_cases() -> Vec<PrincipalCase> {
    let admitted = |case: &'static str, principal: String| PrincipalCase {
        case,
        principal,
        admitted: true,
    };
    let refused = |case: &'static str, principal: String| PrincipalCase {
        case,
        principal,
        admitted: false,
    };
    vec![
        admitted("the wildcard", "*".to_string()),
        admitted("an account id", "123456789012".to_string()),
        admitted(
            "an account's root",
            "arn:aws:iam::123456789012:root".to_string(),
        ),
        admitted(
            "an IAM user",
            "arn:aws:iam::123456789012:user/someone".to_string(),
        ),
        admitted(
            "a path'd IAM role",
            "arn:aws:iam::123456789012:role/service-role/invoker".to_string(),
        ),
        admitted(
            "an IAM role of another partition",
            "arn:aws-cn:iam::123456789012:role/invoker".to_string(),
        ),
        admitted("a service identifier", "s3.amazonaws.com".to_string()),
        refused(
            "an assumed-role session",
            "arn:aws:sts::123456789012:assumed-role/invoker/session".to_string(),
        ),
        refused(
            "an assumed-role session of another partition",
            "arn:aws-us-gov:sts::123456789012:assumed-role/invoker/session".to_string(),
        ),
        refused(
            "an assumed-role session whose name carries a dot",
            "arn:aws:sts::123456789012:assumed-role/invoker/probe.session".to_string(),
        ),
        refused(
            "a federated user",
            "arn:aws:sts::123456789012:federated-user/someone".to_string(),
        ),
        refused("a service short name", "s3".to_string()),
    ]
}

/// RULE: a grant names an identity IAM holds, an account, every principal or a service — and a
/// temporary STS session is none of those, so it is refused and nothing is stored.
#[tokio::test]
async fn a_grant_names_a_long_lived_identity_and_never_a_session() {
    let router = router_with_identity();
    given_function(&router, "principal-forms").await;

    for (index, row) in principal_cases().into_iter().enumerate() {
        let sid = format!("granted-{index}");
        let answered = add_permission(&router, "principal-forms", &sid, &row.principal).await;
        if row.admitted {
            assert_eq!(
                answered.status,
                201,
                "case {:?}: expected the grant to {:?} to be served, got {} {}",
                row.case,
                row.principal,
                answered.status,
                answered.text()
            );
            continue;
        }
        assert_eq!(
            (answered.status, answered.error_code()),
            (400, "InvalidParameterValueException".to_string()),
            "case {:?}: expected 400 InvalidParameterValueException for {:?}, got {} {}",
            row.case,
            row.principal,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.message(),
            INVALID_PRINCIPAL,
            "case {:?}: expected {INVALID_PRINCIPAL:?}, got {:?}",
            row.case,
            answered.message()
        );
    }

    // What the policy HOLDS is read back through `GetPolicy`: one statement per admitted row
    // and none for a refused one, so a grant that was refused but stored fails here.
    let admitted = principal_cases()
        .into_iter()
        .filter(|row| row.admitted)
        .count();
    let read = get_policy(&router, "principal-forms").await;
    let document: Value = serde_json::from_str(
        read.json()
            .get("Policy")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("GetPolicy must report a Policy, got {}", read.text())),
    )
    .expect("the reported policy is a JSON document");
    let held = document
        .get("Statement")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(
        held, admitted,
        "case \"what the policy holds\": expected {admitted} statements, got {held} in {document}"
    );
}

/// RULE: a role's sessions are admitted by a grant on the ROLE, and a grant naming one session
/// is no grant at all — so the same session credential is refused the invocation until the
/// role's own ARN is granted.
#[tokio::test]
async fn a_session_is_invoked_under_the_grant_on_its_role() {
    let router = router_with_identity();
    given_function(&router, "session-invoker").await;
    let key_id = given_assumed_role(&router, "the session's own role", "session-caller").await;
    let invoke_uri = format!("{FUNCTIONS_URI}/session-invoker/invocations");

    // The grant AWS refuses: the session's own ARN.
    let refused = add_permission(
        &router,
        "session-invoker",
        "by-session",
        &session_arn("session-caller"),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidParameterValueException".to_string()),
        "case \"a grant naming the session\": expected the refusal, got {} {}",
        refused.status,
        refused.text()
    );

    // So nothing authorizes the session's invocation.
    let unauthorized = lambda(&router, &key_id, "POST", &invoke_uri, b"{}").await;
    assert_eq!(
        (unauthorized.status, unauthorized.error_code()),
        (403, "AccessDeniedException".to_string()),
        "case \"the session invoking with no grant\": expected 403 AccessDeniedException, got {} {}",
        unauthorized.status,
        unauthorized.text()
    );

    // The grant AWS admits: the ROLE's own ARN, which covers every session of that role.
    let granted = add_permission(
        &router,
        "session-invoker",
        "by-role",
        &role_arn("session-caller"),
    )
    .await;
    assert_eq!(
        granted.status,
        201,
        "case \"a grant naming the role\": expected the grant to be served, got {} {}",
        granted.status,
        granted.text()
    );
    let served = lambda(&router, &key_id, "POST", &invoke_uri, b"{}").await;
    assert_eq!(
        (served.status, served.json()),
        (200, json!({ "ran": true })),
        "case \"the session invoking under the role's grant\": expected the run's own answer, \
         got {} {}",
        served.status,
        served.text()
    );
}
