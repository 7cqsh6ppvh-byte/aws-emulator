// SPDX-License-Identifier: CC0-1.0

//! What this service RECORDS of the calls it serves: the management events CloudTrail's
//! `LookupEvents` reports for Secrets Manager.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! its own event source, whatever that call answered — a call it served and a call its
//! handler REFUSED are both events of the account — each carrying the operation's own
//! `eventName` and `readOnly`, the Region the call was signed for, the account it was served
//! for, the id the caller was answered under, the members the request carried as
//! `requestParameters`, the `responseElements` a mutating call answered (none at all for a
//! read), and on a refusal the fault shape's name and the sentence the caller was answered
//! with. The one thing no record of this service carries is the secret material itself: the
//! members holding a secret value, a rotation token or a generated password are left OUT of
//! the document, key and value both.
//!
//! The rows span what the rule generalises over rather than the one read that motivated it:
//! which operation was called (a create, a read of the value it stored, a second write of a
//! value, a read of the metadata), both outcomes a served call can have (answered, refused by
//! the handler), both `readOnly` values, and whether the call carried or answered secret
//! material. A request the FRAMEWORK refused before any handler ran is the other side of the
//! rule: nothing served it, so event history holds nothing for it.
//!
//! Every call goes over the wire as a client's would (`awsJson1_1`, `x-amz-target`), and the
//! records are read back out of the SHARED log in the engine — the one store CloudTrail's own
//! `LookupEvents` reports (the cross-service half of this is
//! `core/router/tests/all/cloudtrail_secretsmanager_management_events.rs`).

use std::sync::Arc;

use engine::InMemoryEngine;
use serde_json::{json, Value};
use service_common::management_events::{ManagementEvent, ManagementEventLog};
use service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is the Region its record is filed in.
const REGION: &str = "us-west-2";

/// A SigV4 header naming `secretsmanager` in [`REGION`]; the router routes on the credential
/// scope and the emulator verifies signatures only when an authenticator is registered, which
/// this harness does not do.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-west-2/secretsmanager/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=deadbeef";

/// The `eventSource` CloudTrail stamps on a management event of this service, spelled here
/// independently of the crate under test.
///
/// SOURCE: `smithy_query(query="service_info")` — `awsService.cloudTrailEventSource:
/// secretsmanager.amazonaws.com`.
const EVENT_SOURCE: &str = "secretsmanager.amazonaws.com";

/// The secret the rows below create, read and write to.
const SECRET_NAME: &str = "audited/database/credentials";

/// The value that create stores, and the one the second write stores: distinctive strings, so
/// a record carrying either of them anywhere would be found by the scan below.
const SECRET_STRING: &str = "{\"password\":\"never-in-event-history-7f3a\"}";
const REPLACEMENT_SECRET_STRING: &str = "{\"password\":\"also-never-recorded-91cd\"}";

/// The staging label the refused read asks for: a label this secret carries no version at,
/// which is what makes the read a refusal rather than an answer.
const ABSENT_STAGE: &str = "AWSPENDING";

/// The fault shape a read that resolves no value is refused with
/// (`smithy_query(query="operation",operation="GetSecretValue")` lists
/// `ResourceNotFoundException`).
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The member names a record of this service must NEVER carry, whatever the call: the secret
/// material, as a CloudTrail document would name it (the modelled member with a lower-case
/// first letter).
const NEVER_RECORDED_MEMBERS: &[&str] =
    &["secretString", "secretBinary", "rotationToken", "randomPassword"];

/// One emulator carrying only this service, with the shared engine kept in hand: the log read
/// back below is the one the service wrote to.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// One answer as its caller reads it.
struct Answered {
    status: u16,
    body: Value,
    /// The id this service named the request with, which the record of the call carries as
    /// its `requestID`.
    request_id: Option<String>,
}

impl Emulator {
    /// Send one `awsJson1_1` request exactly as a client would.
    async fn call(&self, operation: &str, body: &Value) -> Answered {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("secretsmanager.{operation}"))
            .header("authorization", AUTHORIZATION)
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body is serializable"),
            ))
            .expect("the harness request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let request_id = response
            .headers()
            .get("x-amzn-requestid")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let body = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Answered {
            status,
            body,
            request_id,
        }
    }

    /// Send one request that must be served, and return what it answered.
    async fn served(&self, operation: &str, body: &Value, case: &str) -> Answered {
        let answered = self.call(operation, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200 from {operation}, got {} with {}",
            answered.status, answered.body
        );
        answered
    }

    /// Every record the shared log holds, oldest first, as the documents CloudTrail reports.
    fn recorded(&self) -> Vec<Value> {
        let log = self.engine.state::<ManagementEventLog>();
        let guard = log.lock();
        guard
            .iter()
            .map(ManagementEvent::to_cloudtrail_event_json)
            .collect()
    }
}

/// A token of the modelled length (`ClientRequestTokenType`, `@length` 32..64) naming the
/// version one write creates, unique per `suffix`.
fn version_token(suffix: &str) -> String {
    let token = format!("management-event-recording-token-{suffix}");
    assert!(
        (32..=64).contains(&token.len()),
        "case {suffix:?}: the harness token must be within the modelled length, got {}",
        token.len()
    );
    token
}

/// The `__type` discriminator of an `awsJson1_1` error body, without its namespace.
fn error_code(body: &Value, case: &str) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no __type in error body {body}"));
    raw.split('#').next_back().unwrap_or(raw).to_string()
}

/// The sentence an `awsJson1_1` error body carries.
fn error_message(body: &Value, case: &str) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no message in error body {body}"))
        .to_string()
}

/// The ONE record of `records` that names `event_name` and reports `error_code`.
fn record_of<'a>(
    case: &str,
    records: &'a [Value],
    event_name: &str,
    error_code: Option<&str>,
) -> &'a Value {
    let found: Vec<&'a Value> = records
        .iter()
        .filter(|document| document.get("eventName") == Some(&json!(event_name)))
        .filter(|document| document.get("errorCode").and_then(Value::as_str) == error_code)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one record of {event_name} with errorCode \
         {error_code:?}, got {found:?}"
    );
    found[0]
}

/// What every record of a served call must carry beside its own parameters: the identity of
/// the call, the Region and the account, and `readOnly` as the operation's own semantics
/// decide it.
fn assert_envelope(case: &str, document: &Value, event_name: &str, read_only: bool) {
    assert_eq!(
        (
            document.get("eventName"),
            document.get("eventSource"),
            document.get("eventType"),
            document.get("managementEvent"),
            document.get("readOnly"),
            document.get("awsRegion"),
            document.get("recipientAccountId"),
        ),
        (
            Some(&json!(event_name)),
            Some(&json!(EVENT_SOURCE)),
            Some(&json!("AwsApiCall")),
            Some(&json!(true)),
            Some(&json!(read_only)),
            Some(&json!(REGION)),
            Some(&json!(engine::emulator_account_id())),
        ),
        "case {case:?}: expected the served call's own record, got {document}"
    );
}

/// No record carries the secret material: neither a member that holds it nor any value equal
/// to one of the secrets this suite stored, anywhere in any document.
fn assert_no_secret_material(case: &str, records: &[Value]) {
    for document in records {
        let text = serde_json::to_string(document).expect("a record document is serializable");
        for member in NEVER_RECORDED_MEMBERS {
            assert!(
                !text.contains(&format!("\"{member}\"")),
                "case {case:?}: no record may name {member}, got {document}"
            );
        }
        for secret in [SECRET_STRING, REPLACEMENT_SECRET_STRING] {
            let value = &secret[1..secret.len() - 1];
            assert!(
                !text.contains(value),
                "case {case:?}: no record may carry a secret value, got {document}"
            );
        }
    }
}

#[tokio::test]
async fn every_served_call_is_recorded_as_a_management_event_of_this_service() {
    let aws = emulator();

    // The create, which carries secret material its record must not hold.
    let created = aws
        .served(
            "CreateSecret",
            &json!({
                "Name": SECRET_NAME,
                "SecretString": SECRET_STRING,
                "ClientRequestToken": version_token("create"),
                "Description": "the secret the audited calls act on",
            }),
            "the create",
        )
        .await;
    let arn = created
        .body
        .get("ARN")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("CreateSecret reports the secret's ARN, got {}", created.body))
        .to_string();

    // The read of the value it stored: a call that ANSWERS secret material, recorded
    // read-only and with no response elements at all.
    let read = aws
        .served(
            "GetSecretValue",
            &json!({ "SecretId": arn }),
            "the read of the stored value",
        )
        .await;
    assert_eq!(
        read.body.get("SecretString"),
        Some(&json!(SECRET_STRING)),
        "case \"the read of the stored value\": expected the stored value, got {}",
        read.body
    );

    // The same read for a staging label the secret carries no version at: the call this
    // account's API REFUSED, which is event history all the same.
    let refused = aws
        .call(
            "GetSecretValue",
            &json!({ "SecretId": arn, "VersionStage": ABSENT_STAGE }),
        )
        .await;
    assert_eq!(
        refused.status, 400,
        "case \"the refused read\": expected a 400 client error, got {} with {}",
        refused.status, refused.body
    );
    let refused_code = error_code(&refused.body, "the refused read");
    let refused_message = error_message(&refused.body, "the refused read");
    assert_eq!(
        refused_code, RESOURCE_NOT_FOUND_EXCEPTION,
        "case \"the refused read\": expected {RESOURCE_NOT_FOUND_EXCEPTION}, got \
         {refused_code} with {}",
        refused.body
    );

    // A second write of a value, and a read of the metadata: the other rows of the table,
    // differing in `readOnly`, in which members their parameters carry and in whether the
    // call carried secret material.
    aws.served(
        "PutSecretValue",
        &json!({
            "SecretId": arn,
            "SecretString": REPLACEMENT_SECRET_STRING,
            "ClientRequestToken": version_token("put-value"),
        }),
        "the second write of a value",
    )
    .await;
    aws.served(
        "DescribeSecret",
        &json!({ "SecretId": arn }),
        "the read of the metadata",
    )
    .await;

    let records = aws.recorded();
    let reported: Vec<&str> = records
        .iter()
        .filter_map(|document| document["eventName"].as_str())
        .collect();
    assert_eq!(
        reported,
        vec![
            "CreateSecret",
            "GetSecretValue",
            "GetSecretValue",
            "PutSecretValue",
            "DescribeSecret",
        ],
        "expected one record per served call, in call order, got {reported:?}"
    );

    // The create: the name it was given and the description it carried, with no key at all
    // for the value it stored, and the elements it answered.
    let create_record = record_of("the create", &records, "CreateSecret", None);
    assert_envelope("the create", create_record, "CreateSecret", false);
    assert_eq!(
        (
            create_record.pointer("/requestParameters/name"),
            create_record.pointer("/requestParameters/description"),
            create_record.pointer("/requestParameters/secretString"),
            create_record.get("errorCode"),
            create_record.get("errorMessage"),
        ),
        (
            Some(&json!(SECRET_NAME)),
            Some(&json!("the secret the audited calls act on")),
            None,
            None,
            None,
        ),
        "case \"the create\": expected the create's own record, got {create_record}"
    );
    assert_ne!(
        create_record.get("responseElements"),
        Some(&Value::Null),
        "case \"the create\": a mutating call records what it answered, got {create_record}"
    );

    // The served read: `readOnly`, the secret it addressed, no response elements at all —
    // CloudTrail records a read with a null `responseElements` — and the id the CALLER was
    // answered under, which is how a client joins its own response to this record.
    let read_record = record_of("the read of the stored value", &records, "GetSecretValue", None);
    assert_envelope(
        "the read of the stored value",
        read_record,
        "GetSecretValue",
        true,
    );
    assert_eq!(
        (
            read_record.pointer("/requestParameters/secretId"),
            read_record.get("responseElements"),
            read_record.get("errorCode"),
            read_record.get("requestID").and_then(Value::as_str),
        ),
        (
            Some(&json!(arn)),
            Some(&Value::Null),
            None,
            read.request_id.as_deref(),
        ),
        "case \"the read of the stored value\": expected the read's own record, got \
         {read_record}"
    );

    // The refused read: the same operation, recorded under the code and the sentence the
    // caller was answered with, carrying the staging label it asked for.
    let refused_record = record_of(
        "the refused read",
        &records,
        "GetSecretValue",
        Some(RESOURCE_NOT_FOUND_EXCEPTION),
    );
    assert_envelope("the refused read", refused_record, "GetSecretValue", true);
    assert_eq!(
        (
            refused_record.pointer("/requestParameters/secretId"),
            refused_record.pointer("/requestParameters/versionStage"),
            refused_record.get("errorCode"),
            refused_record.get("errorMessage"),
            refused_record.get("responseElements"),
        ),
        (
            Some(&json!(arn)),
            Some(&json!(ABSENT_STAGE)),
            Some(&json!(RESOURCE_NOT_FOUND_EXCEPTION)),
            Some(&json!(refused_message)),
            Some(&Value::Null),
        ),
        "case \"the refused read\": expected the refusal's own record, got {refused_record}"
    );

    // The second write: the version it named, with no key for the value it stored.
    let put_record = record_of("the second write of a value", &records, "PutSecretValue", None);
    assert_envelope(
        "the second write of a value",
        put_record,
        "PutSecretValue",
        false,
    );
    assert_eq!(
        (
            put_record.pointer("/requestParameters/secretId"),
            put_record.pointer("/requestParameters/clientRequestToken"),
            put_record.pointer("/requestParameters/secretString"),
        ),
        (
            Some(&json!(arn)),
            Some(&json!(version_token("put-value"))),
            None,
        ),
        "case \"the second write of a value\": expected the write's own record, got {put_record}"
    );

    // The metadata read, which changes nothing and is recorded as a read.
    let describe_record = record_of("the read of the metadata", &records, "DescribeSecret", None);
    assert_envelope(
        "the read of the metadata",
        describe_record,
        "DescribeSecret",
        true,
    );
    assert_eq!(
        (
            describe_record.pointer("/requestParameters/secretId"),
            describe_record.get("responseElements"),
        ),
        (Some(&json!(arn)), Some(&Value::Null)),
        "case \"the read of the metadata\": expected the read's own record, got \
         {describe_record}"
    );

    // Across every record of every one of those calls: the secret material appears nowhere.
    assert_no_secret_material("every record of the audited calls", &records);
}

#[tokio::test]
async fn a_request_refused_before_any_handler_is_not_event_history() {
    let aws = emulator();
    // A read naming no secret at all: the framework refuses it against the input schema
    // before any handler runs, so no call was served and event history holds nothing for it.
    let refused = aws.call("GetSecretValue", &json!({})).await;
    assert_eq!(
        refused.status, 400,
        "a read naming no secret must be refused, got {} with {}",
        refused.status, refused.body
    );
    let records = aws.recorded();
    assert!(
        records.is_empty(),
        "expected event history to hold no record of a request nothing served, got {records:?}"
    );
}
