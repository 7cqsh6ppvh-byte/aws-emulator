// SPDX-License-Identifier: CC0-1.0

//! The secret MATERIAL a session's references stand on, end to end over HTTP:
//! `StartBrowserSession` and `StartCodeInterpreterSession`, the Secrets Manager secrets their
//! `certificates` and `proxyConfiguration` name, and what the session a start creates TRUSTS.
//!
//! The rules under test:
//!
//! 1. a start reads the material each secret it references holds, out of the service that
//!    holds it, and creates NO session when that material cannot be used for what the session
//!    needs it for — a certificate whose validity window does not cover now (either side of
//!    it), material that is no X.509 certificate at all, and proxy credentials that are not a
//!    JSON object with a `username` and a `password` string each within the characters and the
//!    length the member publishes — while material that can be used starts the session as
//!    before;
//! 2. the certificate authorities a usable secret held are the ones the session TRUSTS: code
//!    running in a code interpreter session sees every one of them in its trust store, both
//!    as the default certificates of its TLS layer and as the CA store of the environment it
//!    runs in, and a session started with no certificate trusts none of its own;
//! 3. a refusal is the fixed text of the SETUP STEP that failed, then the clause for what the
//!    material is not — and where the fault is a validity bound, that clause quotes the bound
//!    the stored certificate holds, rendered to the second.
//!
//! The rows span what rule 1 generalises over: which start operation is called, which member
//! carries the reference, the position of the unusable reference among several, which side of
//! the validity window the clock is on, how the material fails to be a certificate, and which
//! field the proxy credentials are missing or spell outside what the member publishes.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves with,
//! over ONE engine carrying the AgentCore data plane, the AgentCore control plane and Secrets
//! Manager — the material is read from the service that really holds it, so nothing here stubs
//! a secret.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcorecontrol;
use service_com_amazonaws_secretsmanager_secretsmanager as secretsmanager;

use super::code_interpreter_tools::{invoke, is_error, result_event, text_of, SYSTEM_INTERPRETER};

/// The browser the service itself provides, held by every account without anything creating
/// it (source: smithy_query query="shape" shape="BrowserId" on the control plane's model).
const SYSTEM_BROWSER: &str = "aws.browser.v1";

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// One day, the span the validity windows below are placed either side of now with.
const DAY: Duration = Duration::from_secs(86_400);

/// The emulator: the AgentCore data plane, the control plane that owns the browsers and code
/// interpreters a session runs on, and Secrets Manager, over ONE engine.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcorecontrol::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(secretsmanager::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One `restJson1` call to the AgentCore signing name.
async fn agentcore(router: &MultiServiceRouter, path: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!(
            "https://bedrock-agentcore.{REGION}.amazonaws.com{path}"
        ))
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Secrets Manager call (`awsJson1_1`, `secretsmanager.<Operation>`).
async fn secrets(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://secretsmanager.{REGION}.amazonaws.com/"))
        .header("host", format!("secretsmanager.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/secretsmanager/\
                 aws4_request, SignedHeaders=host;x-amz-target, Signature=abc"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("secretsmanager.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Create one secret holding `value` and answer the ARN Secrets Manager minted for it.
///
/// `ClientRequestToken` is "a unique identifier for the new version of the secret" the create
/// stores, 32 to 64 characters long, which an SDK fills in for a caller that names none.
async fn given_secret(router: &MultiServiceRouter, name: &str, value: &str) -> String {
    let (status, created) = secrets(
        router,
        "CreateSecret",
        json!({
            "Name": name,
            "SecretString": value,
            "ClientRequestToken": format!("{name:-<36}"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateSecret({name:?}) expected 200, got {status} with {created}"
    );
    created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateSecret({name:?}) must report an ARN: {created}"))
        .to_string()
}

/// One certificate, as `Certificate$location` models it (source: smithy_query query="shape"
/// shape="CertificateLocation").
fn certificate(secret_arn: &str) -> Value {
    json!({"location": {"secretsManager": {"secretArn": secret_arn}}})
}

/// One proxy reached with HTTP Basic credentials held in `secret_arn` (source: smithy_query
/// query="shape" shape="ProxyConfiguration,ExternalProxy,BasicAuth").
fn proxy_configuration(secret_arn: &str) -> Value {
    json!({
        "proxies": [{"externalProxy": {
            "server": "proxy.example.com",
            "port": 8_080,
            "credentials": {"basicAuth": {"secretArn": secret_arn}},
        }}],
    })
}

/// `StartBrowserSession`: `PUT /browsers/{browserIdentifier}/sessions/start`.
async fn start_browser_session(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    agentcore(
        router,
        &format!("/browsers/{SYSTEM_BROWSER}/sessions/start"),
        body,
    )
    .await
}

/// `StartCodeInterpreterSession`: `PUT /code-interpreters/{id}/sessions/start`.
async fn start_code_interpreter_session(
    router: &MultiServiceRouter,
    body: Value,
) -> (u16, Value) {
    agentcore(
        router,
        &format!("/code-interpreters/{SYSTEM_INTERPRETER}/sessions/start"),
        body,
    )
    .await
}

/// How many sessions this emulator holds, across both session planes: what a refused start
/// must have left exactly as it was.
fn session_count(engine: &engine::InMemoryEngine) -> usize {
    let state = agentcore::state::service_state(engine).expect("the service state");
    let store = state.lock();
    let browser: usize = store
        .browsers
        .values()
        .map(|browser| browser.sessions.len())
        .sum();
    let interpreter: usize = store
        .code_interpreters
        .values()
        .map(|interpreter| interpreter.sessions.len())
        .sum();
    browser + interpreter
}

/// One certificate authority, minted for the window `(not_before, not_after)`, as
/// `(its PEM, the SHA-256 fingerprint of its DER)`.
///
/// The fingerprint is the digest of the certificate's own bytes, which is what a trust store
/// is listed by: computed here from the material the test put in the secret, so the assertion
/// states the expectation rather than reading it back out of the emulator.
fn authority(common_name: &str, not_before: SystemTime, not_after: SystemTime) -> (String, String) {
    let key = rcgen::KeyPair::generate().expect("a key pair");
    let mut parameters =
        rcgen::CertificateParams::new(Vec::<String>::new()).expect("certificate parameters");
    parameters.distinguished_name = rcgen::DistinguishedName::new();
    parameters
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    parameters.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    parameters.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    parameters.not_before = offset_date_time(not_before);
    parameters.not_after = offset_date_time(not_after);
    let minted = parameters.self_signed(&key).expect("a self-signed authority");
    let fingerprint = hex::encode(Sha256::digest(minted.der().as_ref()));
    (minted.pem(), fingerprint)
}

/// One authority whose validity window covers now.
fn usable_authority(common_name: &str) -> (String, String) {
    let now = SystemTime::now();
    authority(common_name, now - DAY, now + DAY)
}

/// `at` as the date-time type the certificate generator takes a validity bound in.
fn offset_date_time(at: SystemTime) -> time::OffsetDateTime {
    time::OffsetDateTime::from(at)
}

/// `at` with its sub-second part dropped: the precision an X.509 validity bound carries, so a
/// window minted from it is held — and quoted back — exactly.
fn whole_seconds(at: SystemTime) -> SystemTime {
    let since = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch");
    SystemTime::UNIX_EPOCH + Duration::from_secs(since.as_secs())
}

/// `at` as a refusal quotes a certificate's validity bound, `YYYY-MM-DDThh:mm:ssZ`, rendered
/// from the instant's own calendar components by the date-time library.
fn quoted_instant(at: SystemTime) -> String {
    let at = offset_date_time(at);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

/// The fixed text a refusal of certificate material opens with, before the clause for what the
/// material is not.
const CERTIFICATE_SETUP_REFUSAL: &str =
    "Failed to set up certificate. Validate your certificate config: ";

/// The fixed text a refusal of proxy credentials opens with.
const PROXY_SETUP_REFUSAL: &str = "Failed to set up browser proxy: ";

/// The whole sentence a start refuses a certificate whose window has CLOSED with: the setup
/// step, the bound the stored certificate holds, and the secret the request named.
fn expired_said(not_after: SystemTime, secret: &str) -> String {
    format!(
        "{CERTIFICATE_SETUP_REFUSAL}Certificate has expired on: {}. Renew your certificate and \
         retry: {secret}",
        quoted_instant(not_after)
    )
}

/// Likewise for one whose window has NOT OPENED.
fn not_yet_said(not_before: SystemTime, secret: &str) -> String {
    format!(
        "{CERTIFICATE_SETUP_REFUSAL}Certificate is not yet valid. Valid from: {}. Certificate: \
         {secret}",
        quoted_instant(not_before)
    )
}

/// Likewise for material that is no PEM X.509 certificate: no instant to quote, because there
/// is no certificate to read one off.
fn not_a_certificate_said(secret: &str) -> String {
    format!(
        "{CERTIFICATE_SETUP_REFUSAL}Certificate content is not valid PEM/X.509 format: \
         {secret}. Check your certificate format in Secrets Manager."
    )
}

/// Likewise for credentials that do not state `field` as a non-empty string — fixed text but
/// the field's name, and naming no secret.
fn missing_proxy_field_said(field: &str) -> String {
    format!("{PROXY_SETUP_REFUSAL}Field '{field}' is missing or empty in secret")
}

/// Likewise for one stated outside the characters or the length the member publishes.
fn refused_proxy_field_said(field: &str) -> String {
    format!("{PROXY_SETUP_REFUSAL}Field '{field}' in secret does not meet validation requirements")
}

/// The modelled error code an answer carries, with the shape namespace stripped.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Which start operation a row drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    Browser,
    CodeInterpreter,
}

/// What a refusal must carry: the request member the `fieldList` entry names, and the whole
/// sentence the refusal's message is.
type Refusal = (String, String);

/// RULE 1: a start creates no session when the material a secret it references holds cannot be
/// used — and starts one when it can.
#[tokio::test]
async fn a_start_refuses_secret_material_it_cannot_stand_on() {
    let (router, engine) = emulator();
    // Whole seconds, so every window below is one the minted certificates hold exactly.
    let now = whole_seconds(SystemTime::now());

    let (usable, _usable_print) = usable_authority("usable-ca");
    let (second_usable, _second_print) = usable_authority("second-usable-ca");
    let (expired, _expired_print) = authority("expired-ca", now - DAY * 3, now - DAY);
    let (not_yet, _not_yet_print) = authority("future-ca", now + DAY, now + DAY * 3);

    let usable_secret = given_secret(&router, "session-ca-usable", &usable).await;
    let second_secret = given_secret(&router, "session-ca-second", &second_usable).await;
    let expired_secret = given_secret(&router, "session-ca-expired", &expired).await;
    let not_yet_secret = given_secret(&router, "session-ca-not-yet", &not_yet).await;
    let not_pem_secret = given_secret(&router, "session-ca-not-pem", "not-a-certificate").await;
    let wrong_pem_secret = given_secret(
        &router,
        "session-ca-wrong-pem",
        "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
    )
    .await;
    let unreadable_body_secret = given_secret(
        &router,
        "session-ca-unreadable-body",
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .await;
    let field_secret = given_secret(
        &router,
        "session-ca-in-a-field",
        &json!({"note": "the account's root", "certificate": usable.clone()}).to_string(),
    )
    .await;
    let both_proxy_fields = given_secret(
        &router,
        "session-proxy-both",
        &json!({"username": "proxy_user", "password": "secure_password"}).to_string(),
    )
    .await;
    let no_password = given_secret(
        &router,
        "session-proxy-no-password",
        &json!({"username": "proxy_user"}).to_string(),
    )
    .await;
    let empty_password = given_secret(
        &router,
        "session-proxy-empty-password",
        &json!({"username": "proxy_user", "password": ""}).to_string(),
    )
    .await;
    let no_username = given_secret(
        &router,
        "session-proxy-no-username",
        &json!({"password": "secure_password"}).to_string(),
    )
    .await;
    let not_json = given_secret(
        &router,
        "session-proxy-not-json",
        "proxy_user:secure_password",
    )
    .await;
    let password_outside_pattern = given_secret(
        &router,
        "session-proxy-password-outside",
        // `password` is published as ^[a-zA-Z0-9@._+=\-!#$%&*]+$, which no space is in
        // (source: smithy_query query="shape" shape="BasicAuth").
        &json!({"username": "proxy_user", "password": "two words"}).to_string(),
    )
    .await;

    let no_such_secret = format!(
        "arn:aws:secretsmanager:{REGION}:000000000000:secret:session-ca-nothing-holds-AbCdEf"
    );

    // Which member each reference is, and the SENTENCE a refusal of it carries. Spelled out
    // here rather than read off the emulator, so the rows state the expectation: the fixed text
    // of the setup step that failed, the bound the stored certificate holds where the fault is
    // that bound, and the secret ARN the request carried where the step names it.
    let certificate_member =
        |position: usize| format!("certificates[{position}].location.secretsManager.secretArn");
    let proxy_member =
        "proxyConfiguration.proxies[0].externalProxy.credentials.basicAuth.secretArn".to_string();
    // The bounds the two unusable windows above were minted with.
    let expired_not_after = now - DAY;
    let not_yet_not_before = now + DAY;

    // (case, which start, the request body, the member and the sentence the refusal must carry
    // — or None when the start must be served)
    let cases: Vec<(&str, Start, Value, Option<Refusal>)> = vec![
        (
            "a browser session on a usable certificate",
            Start::Browser,
            json!({"certificates": [certificate(&usable_secret)]}),
            None,
        ),
        (
            "a code interpreter session on a usable certificate",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&usable_secret)]}),
            None,
        ),
        (
            "a session on two usable certificates",
            Start::CodeInterpreter,
            json!({
                "certificates": [
                    certificate(&usable_secret),
                    certificate(&second_secret),
                ],
            }),
            None,
        ),
        (
            "a certificate carried as one field of a secret",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&field_secret)]}),
            None,
        ),
        (
            "a session referencing no secret at all",
            Start::Browser,
            json!({"name": "no references"}),
            None,
        ),
        (
            // A reference this emulator can read NO material for is the permission-and-existence
            // question Secrets Manager's own `GetSecretValue` decides, which this reading does
            // not: there is no material to judge, so the start is served and the session trusts
            // nothing — the answer the rows below are stated against.
            "a reference no secret answers to",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&no_such_secret)]}),
            None,
        ),
        (
            "a browser session on an expired certificate",
            Start::Browser,
            json!({"certificates": [certificate(&expired_secret)]}),
            Some((
                certificate_member(0),
                expired_said(expired_not_after, &expired_secret),
            )),
        ),
        (
            "a code interpreter session on an expired certificate",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&expired_secret)]}),
            Some((
                certificate_member(0),
                expired_said(expired_not_after, &expired_secret),
            )),
        ),
        (
            "a browser session on a certificate that is not valid yet",
            Start::Browser,
            json!({"certificates": [certificate(&not_yet_secret)]}),
            Some((
                certificate_member(0),
                not_yet_said(not_yet_not_before, &not_yet_secret),
            )),
        ),
        (
            "a code interpreter session on a certificate that is not valid yet",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&not_yet_secret)]}),
            Some((
                certificate_member(0),
                not_yet_said(not_yet_not_before, &not_yet_secret),
            )),
        ),
        (
            "a second certificate that is no PEM at all",
            Start::Browser,
            json!({
                "certificates": [
                    certificate(&usable_secret),
                    certificate(&not_pem_secret),
                ],
            }),
            Some((
                certificate_member(1),
                not_a_certificate_said(&not_pem_secret),
            )),
        ),
        (
            "a third certificate framing a PEM of another type",
            Start::CodeInterpreter,
            json!({
                "certificates": [
                    certificate(&usable_secret),
                    certificate(&second_secret),
                    certificate(&wrong_pem_secret),
                ],
            }),
            Some((
                certificate_member(2),
                not_a_certificate_said(&wrong_pem_secret),
            )),
        ),
        (
            "certificate framing whose body is no certificate",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&unreadable_body_secret)]}),
            Some((
                certificate_member(0),
                not_a_certificate_said(&unreadable_body_secret),
            )),
        ),
        (
            "a proxy secret holding both fields",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&both_proxy_fields)}),
            None,
        ),
        (
            "a proxy secret with a username and no password",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&no_password)}),
            Some((proxy_member.clone(), missing_proxy_field_said("password"))),
        ),
        (
            "a proxy secret whose password is empty",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&empty_password)}),
            Some((proxy_member.clone(), missing_proxy_field_said("password"))),
        ),
        (
            "a proxy secret with no username",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&no_username)}),
            Some((proxy_member.clone(), missing_proxy_field_said("username"))),
        ),
        (
            "a proxy secret that is no JSON object",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&not_json)}),
            Some((proxy_member.clone(), missing_proxy_field_said("username"))),
        ),
        (
            "a proxy password outside the published characters",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&password_outside_pattern)}),
            Some((proxy_member.clone(), refused_proxy_field_said("password"))),
        ),
        (
            "an unusable certificate beside a usable proxy secret",
            Start::Browser,
            json!({
                "certificates": [certificate(&expired_secret)],
                "proxyConfiguration": proxy_configuration(&both_proxy_fields),
            }),
            Some((
                certificate_member(0),
                expired_said(expired_not_after, &expired_secret),
            )),
        ),
    ];

    for (case, start, body, refused) in cases {
        let held_before = session_count(&engine);
        let requested = body.to_string();
        let (status, answer) = match start {
            Start::Browser => start_browser_session(&router, body).await,
            Start::CodeInterpreter => start_code_interpreter_session(&router, body).await,
        };
        match refused {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the start to be served, got {status} with {answer}"
                );
                assert!(
                    answer.get("sessionId").and_then(Value::as_str).is_some(),
                    "case {case:?}: a served start reports a sessionId, got {answer}"
                );
                assert_eq!(
                    session_count(&engine),
                    held_before + 1,
                    "case {case:?}: a served start creates exactly one session"
                );
            }
            Some((member, expected_said)) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with {answer}"
                );
                assert_eq!(
                    error_code(&answer),
                    "ValidationException",
                    "case {case:?}: expected the modelled input failure, got {answer}"
                );
                // The sentence states the SETUP STEP that failed and then what the material is
                // not, so a client is told which step to go back to and what to correct.
                let said = message(&answer);
                assert_eq!(
                    said, expected_said,
                    "case {case:?}: expected {expected_said:?}, got {said:?}"
                );
                // A refusal that names a secret at all names the one the REQUEST referenced,
                // never another the emulator happens to hold.
                for named in said
                    .split_whitespace()
                    .filter(|word| word.starts_with("arn:"))
                {
                    let named = named.trim_end_matches('.');
                    assert!(
                        requested.contains(named),
                        "case {case:?}: expected the secret the request referenced, got \
                         {named:?} for {requested}"
                    );
                }
                assert_eq!(
                    answer["fieldList"][0]["name"].as_str(),
                    Some(member.as_str()),
                    "case {case:?}: expected the fieldList to name {member:?}, got {answer}"
                );
                assert_eq!(
                    answer["fieldList"][0]["message"].as_str(),
                    Some(said.as_str()),
                    "case {case:?}: expected the fieldList entry to carry the same sentence, \
                     got {answer}"
                );
                assert_eq!(
                    answer["reason"].as_str(),
                    Some("FieldValidationFailed"),
                    "case {case:?}: expected the member-level reason, got {answer}"
                );
                assert!(
                    answer.get("sessionId").is_none(),
                    "case {case:?}: a refused start reports no session, got {answer}"
                );
                assert_eq!(
                    session_count(&engine),
                    held_before,
                    "case {case:?}: a refused start must create no session"
                );
            }
        }
    }
}

/// RULE: the refusal a start answers is the fixed text of the setup step that failed, then the
/// clause for what the material is not — and where the fault IS a validity bound, that clause
/// quotes the bound the STORED certificate holds, to the second, so a caller learns when the
/// material stopped being (or starts being) usable.
///
/// The rows differ along what the rule generalises over: which start operation is called, which
/// side of the validity window the clock is on, the calendar instant the bound falls on (a
/// historic one, one just behind now, one far ahead, one days ahead), how the material fails to
/// be a certificate, the position of the offending reference, and which credential field the
/// proxy secret is missing.
#[tokio::test]
async fn a_refusal_quotes_the_bound_the_stored_certificate_holds() {
    let (router, engine) = emulator();
    // Whole seconds, so the window a certificate holds is the one the row states.
    let now = whole_seconds(SystemTime::now());
    let epoch = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);

    // Four windows, each on its own calendar instant: one wholly in the past with a
    // time-of-day, one that closed just behind now, one that opens far ahead, one that opens in
    // a few days.
    let historic = (epoch(1_433_116_800), epoch(1_464_739_200 + 45_296));
    let just_closed = (now - DAY * 2, now - Duration::from_secs(90));
    let far_ahead = (epoch(2_215_000_000), epoch(2_246_000_000));
    let days_ahead = (now + DAY * 3, now + DAY * 30);

    let (historic_pem, _) = authority("historic-ca", historic.0, historic.1);
    let (just_closed_pem, _) = authority("just-closed-ca", just_closed.0, just_closed.1);
    let (far_ahead_pem, _) = authority("far-ahead-ca", far_ahead.0, far_ahead.1);
    let (days_ahead_pem, _) = authority("days-ahead-ca", days_ahead.0, days_ahead.1);
    let (usable_pem, _) = usable_authority("wording-usable-ca");

    let historic_secret = given_secret(&router, "wording-ca-historic", &historic_pem).await;
    let just_closed_secret = given_secret(&router, "wording-ca-just-closed", &just_closed_pem).await;
    let far_ahead_secret = given_secret(&router, "wording-ca-far-ahead", &far_ahead_pem).await;
    let days_ahead_secret = given_secret(&router, "wording-ca-days-ahead", &days_ahead_pem).await;
    let usable_secret = given_secret(&router, "wording-ca-usable", &usable_pem).await;
    let plain_text_secret = given_secret(
        &router,
        "wording-ca-plain-text",
        "this is not a certificate, it is a note",
    )
    .await;
    let no_password_secret = given_secret(
        &router,
        "wording-proxy-no-password",
        &json!({"username": "proxy.user"}).to_string(),
    )
    .await;
    let no_username_secret = given_secret(
        &router,
        "wording-proxy-no-username",
        &json!({"password": "s3cure!pass"}).to_string(),
    )
    .await;

    // (case, which start, the request, the whole sentence the refusal must be, text that must
    // NOT appear in it — the bound the fault is not about, and a sibling secret the refusal has
    // no business naming)
    let cases: Vec<(&str, Start, Value, String, Vec<String>)> = vec![
        (
            "a window that closed on a historic instant",
            Start::Browser,
            json!({"certificates": [certificate(&historic_secret)]}),
            expired_said(historic.1, &historic_secret),
            vec![quoted_instant(historic.0)],
        ),
        (
            "a window that closed just behind now, on the other start",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&just_closed_secret)]}),
            expired_said(just_closed.1, &just_closed_secret),
            vec![quoted_instant(just_closed.0)],
        ),
        (
            "a window that opens far ahead",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&far_ahead_secret)]}),
            not_yet_said(far_ahead.0, &far_ahead_secret),
            vec![quoted_instant(far_ahead.1)],
        ),
        (
            "a window that opens in a few days, on the other start",
            Start::Browser,
            json!({"certificates": [certificate(&days_ahead_secret)]}),
            not_yet_said(days_ahead.0, &days_ahead_secret),
            vec![quoted_instant(days_ahead.1)],
        ),
        (
            "material that is plain text",
            Start::CodeInterpreter,
            json!({"certificates": [certificate(&plain_text_secret)]}),
            not_a_certificate_said(&plain_text_secret),
            Vec::new(),
        ),
        (
            // Only the offending entry is named: the sibling whose secret holds a usable
            // authority is not.
            "a second entry that is no certificate, beside a usable first",
            Start::Browser,
            json!({
                "certificates": [
                    certificate(&usable_secret),
                    certificate(&plain_text_secret),
                ],
            }),
            not_a_certificate_said(&plain_text_secret),
            vec![usable_secret.clone()],
        ),
        (
            "proxy credentials stating no password",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&no_password_secret)}),
            missing_proxy_field_said("password"),
            // The secret is the `fieldList` entry's business, not the sentence's.
            vec![no_password_secret.clone(), "username".to_string()],
        ),
        (
            "proxy credentials stating no username",
            Start::Browser,
            json!({"proxyConfiguration": proxy_configuration(&no_username_secret)}),
            missing_proxy_field_said("username"),
            vec![no_username_secret.clone(), "password".to_string()],
        ),
    ];

    for (case, start, body, expected_said, forbidden) in cases {
        let held_before = session_count(&engine);
        let (status, answer) = match start {
            Start::Browser => start_browser_session(&router, body).await,
            Start::CodeInterpreter => start_code_interpreter_session(&router, body).await,
        };
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case:?}: expected the modelled input failure, got {answer}"
        );
        let said = message(&answer);
        assert_eq!(
            said, expected_said,
            "case {case:?}: expected {expected_said:?}, got {said:?}"
        );
        for unwanted in forbidden {
            assert!(
                !said.contains(&unwanted),
                "case {case:?}: expected the refusal not to carry {unwanted:?}, got {said:?}"
            );
        }
        assert_eq!(
            session_count(&engine),
            held_before,
            "case {case:?}: a refused start must create no session"
        );
    }
}

/// A program that prints the SHA-256 fingerprint of every certificate its TLS layer verifies
/// against by default — the trust store of the environment the session runs in, read the way a
/// program reads one.
const TRUST_STORE_PROBE: &str = r"
import hashlib
import ssl

context = ssl.create_default_context()
for der in context.get_ca_certs(binary_form=True):
    print(hashlib.sha256(der).hexdigest())
";

/// The same store read as the environment's CA BUNDLE instead: the file an environment
/// publishes its certificate authorities in.
const CA_BUNDLE_PROBE: &str = r"
import base64
import hashlib

BEGIN = '-----BEGIN CERTIFICATE-----'
END = '-----END CERTIFICATE-----'
with open('/etc/ssl/certs/ca-certificates.crt') as held:
    bundle = held.read()
for block in bundle.split(END):
    if BEGIN not in block:
        continue
    body = ''.join(block.split(BEGIN)[1].split())
    print(hashlib.sha256(base64.b64decode(body)).hexdigest())
";

/// Run `program` in `session` and answer the lines it printed.
async fn printed(router: &MultiServiceRouter, case: &str, session: &str, program: &str) -> Vec<String> {
    let call = invoke(
        router,
        Some(session),
        "executeCode",
        json!({"code": program, "language": "python"}),
    )
    .await;
    let result = result_event(case, &call);
    assert!(
        !is_error(&result),
        "case {case:?}: the probe must run, got {}",
        text_of(&result)
    );
    let stdout = result
        .get("structuredContent")
        .and_then(|structured| structured.get("stdout"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let stderr = result
        .get("structuredContent")
        .and_then(|structured| structured.get("stderr"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        stderr.is_empty(),
        "case {case:?}: the probe must not fail, got {stderr:?}"
    );
    let mut lines: Vec<String> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    lines.sort();
    lines.dedup();
    lines
}

/// The same store read through the TLS layer's DEFAULT VERIFY PATHS: the path the environment
/// reports its bundle at, loaded into a context of the program's own.
const DEFAULT_VERIFY_PATHS_PROBE: &str = r"
import hashlib
import ssl

paths = ssl.get_default_verify_paths()
context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
context.load_verify_locations(cafile=paths.cafile)
for der in context.get_ca_certs(binary_form=True):
    print(hashlib.sha256(der).hexdigest())
";

/// The same store read as the FILES an environment keeps its locally installed authorities in,
/// found by matching the directory it keeps them in rather than by naming each file.
const INSTALLED_FILES_PROBE: &str = r"
import base64
import glob
import hashlib

for path in sorted(glob.glob('/usr/local/share/ca-certificates/*.crt')):
    with open(path) as held:
        text = held.read()
    body = text.split('-----BEGIN CERTIFICATE-----')[1]
    body = ''.join(body.split('-----END CERTIFICATE-----')[0].split())
    print(hashlib.sha256(base64.b64decode(body)).hexdigest())
";

/// And read by LISTING the directory the bundle is published beside.
const LISTED_DIRECTORY_PROBE: &str = r"
import base64
import hashlib
import os

for name in sorted(os.listdir('/etc/ssl/certs')):
    if not name.endswith('.pem'):
        continue
    with open('/etc/ssl/certs/' + name) as held:
        text = held.read()
    body = text.split('-----BEGIN CERTIFICATE-----')[1]
    body = ''.join(body.split('-----END CERTIFICATE-----')[0].split())
    print(hashlib.sha256(base64.b64decode(body)).hexdigest())
";

/// RULE 2: a code interpreter session trusts every root certificate authority the secrets it
/// was started with held — and a session started with none trusts none of its own.
///
/// The rows differ along how many authorities the session installed and how the program reads
/// the store it installed them in: the TLS layer's default context, the path that layer reports
/// its store at, the bundle file, the files of the directory an environment keeps locally
/// installed authorities in, and a listing of the directory the bundle sits beside. Every one
/// of them must report the SAME authorities, because there is one store.
#[tokio::test]
async fn a_code_interpreter_session_trusts_every_secret_held_root_ca() {
    let (router, _engine) = emulator();

    let (first, first_print) = usable_authority("first-root-ca");
    let (second, second_print) = usable_authority("second-root-ca");
    let first_secret = given_secret(&router, "trusted-root-one", &first).await;
    let second_secret = given_secret(&router, "trusted-root-two", &second).await;

    let mut both: Vec<String> = vec![first_print.clone(), second_print.clone()];
    both.sort();

    // (case, the certificates the session was started with, the fingerprints it must trust)
    // (case, the certificates the session was started with, the fingerprints it must trust,
    // whether every reading of the store is driven for it — the recorded case drives them all,
    // the others drive the two cheapest, so one suite does not spend an interpreter per
    // reading per row)
    let cases: Vec<(&str, Value, Vec<String>, bool)> = vec![
        (
            "two secrets, each holding a root CA",
            json!({
                "certificates": [
                    certificate(&first_secret),
                    certificate(&second_secret),
                ],
            }),
            both.clone(),
            true,
        ),
        (
            "one secret holding a root CA",
            json!({"certificates": [certificate(&second_secret)]}),
            vec![second_print.clone()],
            false,
        ),
        ("no certificate at all", json!({}), Vec::new(), false),
    ];

    for (case, body, expected, every_reading) in cases {
        let (status, started) = start_code_interpreter_session(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the start must be served, got {status} with {started}"
        );
        let session = started["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a started session has an id: {started}"))
            .to_string();

        let through_tls = printed(&router, case, &session, TRUST_STORE_PROBE).await;
        let installed: Vec<String> = through_tls
            .iter()
            .filter(|held| expected.contains(held))
            .cloned()
            .collect();
        assert_eq!(
            installed, expected,
            "case {case:?}: the session's TLS layer must verify against every authority its \
             secrets held, got {through_tls:?}"
        );

        if expected.is_empty() {
            // A session that installed nothing has no CA store to read, so the bundle is not
            // there to be opened — nothing is published for authorities nothing provisioned.
            let call = invoke(
                &router,
                Some(&session),
                "executeCode",
                json!({"code": CA_BUNDLE_PROBE, "language": "python"}),
            )
            .await;
            let result = result_event(case, &call);
            let stderr = result
                .get("structuredContent")
                .and_then(|structured| structured.get("stderr"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                stderr.contains("FileNotFoundError"),
                "case {case:?}: expected no CA store for a session that installed none, got \
                 {stderr:?}"
            );
            continue;
        }

        let mut readings: Vec<(&str, &str)> = vec![("the environment's CA bundle", CA_BUNDLE_PROBE)];
        if every_reading {
            readings.extend([
                (
                    "the TLS layer's default verify paths",
                    DEFAULT_VERIFY_PATHS_PROBE,
                ),
                (
                    "the files of the installed-authority directory",
                    INSTALLED_FILES_PROBE,
                ),
                (
                    "a listing of the certificate directory",
                    LISTED_DIRECTORY_PROBE,
                ),
            ]);
        }
        for (reading, probe) in readings {
            let read = printed(&router, case, &session, probe).await;
            assert_eq!(
                read, expected,
                "case {case:?} read through {reading}: expected every authority the session's \
                 secrets held"
            );
        }

        if !every_reading {
            continue;
        }
        // The COMMAND plane reads the same one store: the bundle a command prints frames one
        // message per authority the session installed.
        let printed_bundle = command(
            &router,
            case,
            &session,
            "cat /etc/ssl/certs/ca-certificates.crt",
        )
        .await;
        assert_eq!(
            printed_bundle.matches("-----BEGIN CERTIFICATE-----").count(),
            expected.len(),
            "case {case:?}: a command must read the same store, got {printed_bundle:?}"
        );
    }
}

/// Run `line` in the session's shell and answer what it printed.
async fn command(router: &MultiServiceRouter, case: &str, session: &str, line: &str) -> String {
    let call = invoke(
        router,
        Some(session),
        "executeCommand",
        json!({"command": line}),
    )
    .await;
    let result = result_event(case, &call);
    assert!(
        !is_error(&result),
        "case {case:?}: the command must run, got {}",
        text_of(&result)
    );
    result
        .get("structuredContent")
        .and_then(|structured| structured.get("stdout"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
