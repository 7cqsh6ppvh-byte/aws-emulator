// SPDX-License-Identifier: CC0-1.0

//! A Secrets Manager call read back out of CloudTrail event history, through the operation a
//! client audits with.
//!
//! RULE: every management (control-plane) API call an account's services serve is recorded in
//! that Region's event history and reported by CloudTrail's `LookupEvents`, whether or not a
//! trail exists — the call's own `eventName`, the serving service's `eventSource`, the
//! `eventCategory` `Management`, `readOnly` from the operation's own semantics, the members
//! the request was dispatched with as `requestParameters`, and for a call the service REFUSED
//! the fault shape's name as `errorCode` beside the sentence the caller was answered with. A
//! record of a Secrets Manager call carries no secret material: the members holding a secret
//! value are left out of the document, key and value both.
//!
//! Only a cross-service suite can pin this: the calls are served by Secrets Manager, the
//! records are read back through `cloudtrail:LookupEvents`, and the two meet in the one shared
//! management-event log of the engine `core/router/src/lib.rs` mounts them both on. The
//! Secrets-Manager-side half of the rule — which operations are recorded as which kind, and
//! which members its records never carry — is
//! `services/service-com-amazonaws-secretsmanager-secretsmanager/src/service/management_events.rs`
//! and its own tests.
//!
//! The rows span what the rule generalises over rather than the one read that motivated it: a
//! create, a read of the value it stored, a read the service refused, a second write of a
//! value and a read of the metadata — both `readOnly` values, both outcomes a served call can
//! have, and calls that carry secret material beside calls that do not. Every page of the
//! lookup is read, paging `NextToken` to exhaustion, because a record a client has to find is
//! a record it finds however the service pages.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, which is the Region the records are filed in
/// and the one the lookup is made in.
const REGION: &str = "us-west-2";

/// The account every emulated resource and every record belongs to.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The access key id every call below is presented as signed by.
const ACCESS_KEY_ID: &str = "AKIDTEST";

/// The `eventSource` of every record a Secrets Manager call makes: the model's own
/// `awsService.cloudTrailEventSource`.
const SECRETSMANAGER_EVENT_SOURCE: &str = "secretsmanager.amazonaws.com";

/// The `eventCategory` a lookup serves.
const MANAGEMENT_CATEGORY: &str = "Management";

/// The secret the calls below act on.
const SECRET_NAME: &str = "ct-secretsmanager-audited-secret";

/// The values those calls store: distinctive strings, so a record carrying either of them
/// anywhere would be found by the scan below.
const SECRET_STRING: &str = "password-never-in-event-history-4b19";
const REPLACEMENT_SECRET_STRING: &str = "password-also-never-recorded-d7e2";

/// The staging label the refused read asks for, which this secret carries no version at.
const ABSENT_STAGE: &str = "AWSPENDING";

/// The fault shape a read that resolves no value is refused with
/// (`smithy_query(query="operation",operation="GetSecretValue")`).
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// How many pages of one lookup are read at most: a bound on this test, not on the API — the
/// log holds a handful of records here, and a service that paged without end would fail here
/// rather than loop.
const MAX_PAGES: usize = 50;

/// How far back the lookup's own window reaches, as a client auditing a call it just made
/// states it: the records of this suite's calls are inside it, so the window cannot be what
/// makes a lookup answer them.
const LOOKUP_WINDOW_SECONDS: u64 = 300;

/// One answer as its caller reads it.
struct Answered {
    status: u16,
    body: Value,
    /// The id the serving service named the request with, which the record of the call
    /// carries as its `requestID`.
    request_id: Option<String>,
}

/// Secrets Manager and CloudTrail over one shared engine, exactly as `core/router/src/lib.rs`
/// mounts them. No trail is created: event history holds an account's management calls
/// whether or not a trail exists, which is part of the rule this suite pins.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so the signatures are not verified; the credential
    // scope is still carried, because it is what names the Region and the caller.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// Dispatch one `awsJson1_1` request at `signing_name` under `target`.
async fn dispatch(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    body: &Value,
) -> Answered {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .body(Bytes::from(body.to_string().into_bytes()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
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

/// One Secrets Manager call, answered as it stands.
async fn secretsmanager(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        "secretsmanager",
        &format!("secretsmanager.{operation}"),
        body,
    )
    .await
}

/// One CloudTrail call that must be served.
async fn cloudtrail(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let answered = dispatch(
        router,
        "cloudtrail",
        &format!("CloudTrail_20131101.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {} with {}",
        answered.status, answered.body
    );
    answered.body
}

/// Every event of `attributes` inside the lookup's window, paging `NextToken` to exhaustion,
/// as the parsed `CloudTrailEvent` document of each one beside the `EventName` the event
/// itself reports.
async fn looked_up(
    router: &MultiServiceRouter,
    case: &str,
    attributes: &Value,
) -> Vec<(String, Value)> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the test clock is after the epoch")
        .as_secs()
        .saturating_sub(LOOKUP_WINDOW_SECONDS);
    let mut found: Vec<(String, Value)> = Vec::new();
    let mut next: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut request = json!({
            "LookupAttributes": [attributes],
            "StartTime": since,
            "MaxResults": 2,
        });
        if let Some(token) = &next {
            request["NextToken"] = json!(token);
        }
        let answered = cloudtrail(router, case, "LookupEvents", &request).await;
        for event in answered["Events"].as_array().unwrap_or(&Vec::new()) {
            let document = event["CloudTrailEvent"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: every event carries its CloudTrailEvent, got {event}")
            });
            let parsed: Value = serde_json::from_str(document).unwrap_or_else(|error| {
                panic!("case {case:?}: a CloudTrailEvent is JSON ({error}): {document}")
            });
            found.push((
                event["EventName"].as_str().unwrap_or_default().to_string(),
                parsed,
            ));
        }
        next = answered["NextToken"].as_str().map(ToString::to_string);
        if next.is_none() {
            return found;
        }
    }
    panic!(
        "case {case:?}: the lookup must page to exhaustion, got {} events",
        found.len()
    );
}

/// The `eventName`s of what a lookup answered.
fn names(found: &[(String, Value)]) -> Vec<&str> {
    found.iter().map(|(name, _)| name.as_str()).collect()
}

/// A token of the modelled length (`ClientRequestTokenType`, `@length` 32..64) naming the
/// version one write creates.
fn version_token(suffix: &str) -> String {
    let token = format!("ct-secretsmanager-audit-token-{suffix}");
    assert!(
        (32..=64).contains(&token.len()),
        "case {suffix:?}: the harness token must be within the modelled length, got {}",
        token.len()
    );
    token
}

/// One call this suite makes and reads back, and what the record of it must say.
struct Row {
    case: &'static str,
    /// The `eventName` CloudTrail publishes the call under, which for this service is the
    /// operation's own modelled name.
    event_name: &'static str,
    /// The operation's own semantics, as the record's `readOnly`.
    read_only: bool,
    /// The fault SHAPE's name a refused call records, and `None` for a served one.
    error_code: Option<&'static str>,
}

#[tokio::test]
async fn secrets_manager_calls_are_reported_by_a_cloudtrail_lookup() {
    let router = router();

    // The create, which carries secret material its record must not hold.
    let created = secretsmanager(
        &router,
        "CreateSecret",
        &json!({
            "Name": SECRET_NAME,
            "SecretString": SECRET_STRING,
            "ClientRequestToken": version_token("create"),
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateSecret must be served, got {} with {}",
        created.status, created.body
    );
    let arn = created
        .body
        .get("ARN")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("CreateSecret reports the secret's ARN, got {}", created.body))
        .to_string();

    // The read of the value it stored.
    let read = secretsmanager(&router, "GetSecretValue", &json!({ "SecretId": arn })).await;
    assert_eq!(
        read.status, 200,
        "setup: GetSecretValue must be served, got {} with {}",
        read.status, read.body
    );
    assert_eq!(
        read.body.get("SecretString"),
        Some(&json!(SECRET_STRING)),
        "setup: the read answers the stored value, got {}",
        read.body
    );

    // The same read for a staging label this secret carries no version at: the call the
    // service REFUSED, which is event history all the same.
    let refused = secretsmanager(
        &router,
        "GetSecretValue",
        &json!({ "SecretId": arn, "VersionStage": ABSENT_STAGE }),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "setup: the read of an absent staging label must be refused, got {} with {}",
        refused.status, refused.body
    );
    let refused_message = refused
        .body
        .get("message")
        .or_else(|| refused.body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the refusal carries a sentence, got {}", refused.body))
        .to_string();

    // A second write of a value and a read of the metadata: the other rows of the table.
    let put = secretsmanager(
        &router,
        "PutSecretValue",
        &json!({
            "SecretId": arn,
            "SecretString": REPLACEMENT_SECRET_STRING,
            "ClientRequestToken": version_token("put-value"),
        }),
    )
    .await;
    assert_eq!(
        put.status, 200,
        "setup: PutSecretValue must be served, got {} with {}",
        put.status, put.body
    );
    let described = secretsmanager(&router, "DescribeSecret", &json!({ "SecretId": arn })).await;
    assert_eq!(
        described.status, 200,
        "setup: DescribeSecret must be served, got {} with {}",
        described.status, described.body
    );

    let rows = [
        Row {
            case: "the create",
            event_name: "CreateSecret",
            read_only: false,
            error_code: None,
        },
        Row {
            case: "the read of the stored value",
            event_name: "GetSecretValue",
            read_only: true,
            error_code: None,
        },
        Row {
            case: "the read of an absent staging label",
            event_name: "GetSecretValue",
            read_only: true,
            error_code: Some(RESOURCE_NOT_FOUND_EXCEPTION),
        },
        Row {
            case: "the second write of a value",
            event_name: "PutSecretValue",
            read_only: false,
            error_code: None,
        },
        Row {
            case: "the read of the metadata",
            event_name: "DescribeSecret",
            read_only: true,
            error_code: None,
        },
    ];

    // One lookup per operation, by the name CloudTrail publishes its calls under — which is
    // exactly how an audit client finds the calls it made.
    for row in &rows {
        let found = looked_up(
            &router,
            row.case,
            &json!({ "AttributeKey": "EventName", "AttributeValue": row.event_name }),
        )
        .await;
        let matching: Vec<&Value> = found
            .iter()
            .filter(|(name, document)| {
                name == row.event_name
                    && document.get("errorCode").and_then(Value::as_str) == row.error_code
            })
            .map(|(_, document)| document)
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "case {:?}: expected exactly one record of {} with errorCode {:?} in event \
             history, got {:?}",
            row.case,
            row.event_name,
            row.error_code,
            names(&found)
        );
        let document = matching[0];
        assert_eq!(
            (
                document.get("eventSource"),
                document.get("eventCategory"),
                document.get("readOnly"),
                document.get("awsRegion"),
                document.get("recipientAccountId"),
                document.pointer("/userIdentity/accessKeyId"),
                document.pointer("/requestParameters/secretString"),
            ),
            (
                Some(&json!(SECRETSMANAGER_EVENT_SOURCE)),
                Some(&json!(MANAGEMENT_CATEGORY)),
                Some(&json!(row.read_only)),
                Some(&json!(REGION)),
                Some(&json!(ACCOUNT)),
                Some(&json!(ACCESS_KEY_ID)),
                None,
            ),
            "case {:?}: expected the served call's own record, got {document}",
            row.case
        );
        assert!(
            document
                .get("eventID")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty()),
            "case {:?}: every record carries an eventID, got {document}",
            row.case
        );
        match row.error_code {
            // A refused call records the fault shape's name and the sentence the caller was
            // answered with, which is what makes a refusal auditable — and the staging label
            // it asked for, with no response elements at all.
            Some(expected) => {
                assert_eq!(
                    (
                        document.get("errorCode"),
                        document.get("errorMessage"),
                        document.pointer("/requestParameters/versionStage"),
                        document.get("responseElements"),
                    ),
                    (
                        Some(&json!(expected)),
                        Some(&json!(refused_message)),
                        Some(&json!(ABSENT_STAGE)),
                        Some(&Value::Null),
                    ),
                    "case {:?}: expected the refusal's own record, got {document}",
                    row.case
                );
            }
            None => {
                assert_eq!(
                    document.get("errorCode"),
                    None,
                    "case {:?}: a served call carries no errorCode, got {document}",
                    row.case
                );
            }
        }
        // A read is recorded with a null `responseElements`, and every call but the create
        // addresses the secret by the ARN the create answered.
        if row.read_only {
            assert_eq!(
                document.get("responseElements"),
                Some(&Value::Null),
                "case {:?}: CloudTrail records a read with no response elements, got {document}",
                row.case
            );
            assert_eq!(
                document.pointer("/requestParameters/secretId"),
                Some(&json!(arn)),
                "case {:?}: the record names the secret the read addressed, got {document}",
                row.case
            );
        }
        // Whatever the call, no record of it carries the secret material.
        let text = document.to_string();
        for value in [SECRET_STRING, REPLACEMENT_SECRET_STRING] {
            assert!(
                !text.contains(value),
                "case {:?}: a secret value must reach no record, got {document}",
                row.case
            );
        }
    }

    // The record of a call names the request the CALLER was answered for, so a client holding
    // a response finds the record of that very call.
    let by_source = looked_up(
        &router,
        "a lookup over the whole source",
        &json!({ "AttributeKey": "EventSource", "AttributeValue": SECRETSMANAGER_EVENT_SOURCE }),
    )
    .await;
    assert_eq!(
        names(&by_source).len(),
        rows.len(),
        "case \"a lookup over the whole source\": expected one record per served call, got {:?}",
        names(&by_source)
    );
    let request_ids: BTreeSet<&str> = by_source
        .iter()
        .filter_map(|(_, document)| document.get("requestID").and_then(Value::as_str))
        .collect();
    for (case, answered) in [
        ("the create", &created.request_id),
        ("the read of the stored value", &read.request_id),
        ("the read of an absent staging label", &refused.request_id),
        ("the second write of a value", &put.request_id),
        ("the read of the metadata", &described.request_id),
    ] {
        let answered = answered
            .as_deref()
            .unwrap_or_else(|| panic!("case {case:?}: every response names its request"));
        assert!(
            request_ids.contains(answered),
            "case {case:?}: expected a record naming the request the caller was answered \
             under ({answered}), got {request_ids:?}"
        );
    }
}
