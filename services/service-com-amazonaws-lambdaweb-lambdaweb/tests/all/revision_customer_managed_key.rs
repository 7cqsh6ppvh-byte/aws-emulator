// SPDX-License-Identifier: CC0-1.0

//! The customer managed KMS key a web function revision is encrypted under: which keys a
//! create accepts, and what the account's event history records about every call this
//! service makes on the key it accepted.
//!
//! RULE: `kmsKeyArn` is "the ARN of the AWS KMS key used to encrypt the revision's code and
//! environment variables", and encrypting data under a KMS key means wrapping a data key
//! with it — which only a SYMMETRIC ENCRYPTION key does ("you must use a symmetric
//! encryption KMS key to encrypt data keys. You cannot use an asymmetric KMS key", the key
//! service's own `GenerateDataKey` documentation). So a create naming any other key, or a
//! key the account holds none of, is refused with the operation's modelled
//! `ValidationException` and stores nothing, and a create naming a usable one wraps a data
//! key under it there and then.
//!
//! RULE: every call this service makes on such a key reaches the account's event history as
//! a `kms.amazonaws.com` record naming the key in its `Resources` and carrying the one
//! encryption-context entry that binds a revision's material to that revision. A call made
//! while SERVING the client's own request carries the CALLER's identity with `invokedBy`
//! naming this service; a use of the key by the SERVICE itself — the decrypt an execution
//! environment needs to open the code it is about to run, and the dry run that probes that
//! very use — carries the service as the identity instead.
//!
//! Each test states its rule over a SET of inputs: the rows differ along what KIND of key
//! the request names (symmetric encryption, asymmetric encryption, asymmetric signing, MAC,
//! disabled, absent), so the recorded case — an `RSA_2048` `ENCRYPT_DECRYPT` key — is one
//! row of the class. The keys themselves are created through the key service's own
//! `CreateKey` over the same in-process callback, so a key a revision names is a key that
//! service really holds.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_lambdaweb_lambdaweb::state::endpoint_plane::serve_request;
use service_com_amazonaws_lambdaweb_lambdaweb::state::revision_key::{
    asymmetric_key_message, unsymmetric_key_message, REVISION_ENCRYPTION_CONTEXT_NAME,
    SERVICE_PRINCIPAL,
};
use service_com_amazonaws_lambdaweb_lambdaweb::state::service_state;

use super::revision_build_outcome::{archive, create_bucket, stage_object, BUCKET};
use super::web_function_endpoint::poll_until_active;
use super::web_function_lifecycle::{build_config, percent_encoded, role_arn, Emulator, Reply};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// A SigV4 `Authorization` header, as a signed client sends one — what an `IamAuth`
/// endpoint admits.
const SIGNED: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/lambda/\
                      aws4_request, SignedHeaders=host, Signature=deadbeef";

/// The access key id every request of this suite is signed with, which is the credential
/// a caller-attributed record names.
const ACCESS_KEY_ID: &str = "AKIDEXAMPLE";

/// The `eventSource` of the service every call below is made TO.
const KMS_EVENT_SOURCE: &str = "kms.amazonaws.com";

/// `userIdentity.type` of a record of a call an AWS SERVICE made as its own service
/// principal, written out here rather than taken from the shared recorder's constant.
const AWS_SERVICE_IDENTITY: &str = "AWSService";

/// The key the deployment package every function here is built from is staged under.
const PACKAGE_KEY: &str = "revision-key-application.zip";

/// How long a poll looks for a condition the CLOCK owes before giving up: far longer than
/// the service's own provisioning span, so a loaded machine changes nothing about the
/// outcome.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll sleeps between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A deployment package whose code is a Node.js HTTP server, so a published endpoint has a
/// revision whose code can actually answer.
fn application() -> Vec<u8> {
    archive(&[(
        "index.js",
        br#"
const http = require('http');
http.createServer((req, res) => {
  res.writeHead(200, { 'content-type': 'text/plain' });
  res.end('served from an encrypted revision');
}).listen(8080);
"#,
    )])
}

/// An AWS KMS client over this emulator's own in-process callback — the seam a client
/// creating a key reaches, so the keys below are keys that service really holds.
fn kms(emulator: &Emulator) -> aws_sdk_kms::Client {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(emulator.router().clone());
    let config = aws_sdk_kms::Config::builder()
        .behavior_version(aws_sdk_kms::config::BehaviorVersion::latest())
        .region(aws_sdk_kms::config::Region::new(REGION))
        .endpoint_url(format!("https://kms.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(aws_sdk_kms::config::retry::RetryConfig::disabled())
        .timeout_config(aws_sdk_kms::config::timeout::TimeoutConfig::disabled())
        .identity_cache(aws_sdk_kms::config::IdentityCache::no_cache())
        .stalled_stream_protection(aws_sdk_kms::config::StalledStreamProtectionConfig::disabled())
        .build();
    aws_sdk_kms::Client::from_conf(config)
}

/// One key of `key_spec` and `key_usage`, created through the key service's OWN
/// `CreateKey`, and the key ARN it answered with.
///
/// The spec and usage values are that service's own `KeySpec` / `KeyUsageType` enums
/// (`smithy_query(query="shape",shape="KeySpec")`,
/// `smithy_query(query="shape",shape="KeyUsageType")`).
async fn created_key(emulator: &Emulator, case: &str, key_spec: &str, key_usage: &str) -> String {
    let created = kms(emulator)
        .create_key()
        .key_spec(aws_sdk_kms::types::KeySpec::from(key_spec))
        .key_usage(aws_sdk_kms::types::KeyUsageType::from(key_usage))
        .send()
        .await;
    let created = created
        .unwrap_or_else(|error| panic!("case {case:?}: the key must be created, got {error:?}"));
    created
        .key_metadata()
        .and_then(|metadata| metadata.arn())
        .unwrap_or_else(|| panic!("case {case:?}: the created key reports an ARN"))
        .to_string()
}

/// A symmetric encryption key — the one kind a revision may be encrypted under.
async fn symmetric_key(emulator: &Emulator, case: &str) -> String {
    created_key(emulator, case, "SYMMETRIC_DEFAULT", "ENCRYPT_DECRYPT").await
}

/// `PUT /web-functions` with no initial revision, so a test adds exactly the revisions its
/// rows call for.
async fn create_function(emulator: &Emulator, name: &str) {
    let created = emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({ "functionName": name })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "case {name:?}: CreateWebFunction expected 202, got {} with {:?}",
        created.status, created.body
    );
}

/// `POST /web-functions/{name}/revisions`, optionally naming `kms_key_arn`.
async fn create_revision(emulator: &Emulator, name: &str, kms_key_arn: Option<&str>) -> Reply {
    let mut body = json!({
        "buildConfig": build_config("nodejs24.x", BUCKET, PACKAGE_KEY, None),
        "serviceConfig": { "executionRoleArn": role_arn(name) },
    });
    if let Some(key) = kms_key_arn {
        body["kmsKeyArn"] = json!(key);
    }
    emulator
        .send(
            "POST",
            &format!("/web-functions/{name}/revisions"),
            REGION,
            Some(body),
        )
        .await
}

/// Every `revisionId` the function `name` holds, as `ListWebFunctionRevisions` reports
/// them.
async fn listed_revisions(emulator: &Emulator, name: &str) -> Vec<String> {
    let listed = emulator
        .send(
            "POST",
            &format!("/web-functions/{}/list-revisions", percent_encoded(name)),
            REGION,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        listed.status, 200,
        "case {name:?}: ListWebFunctionRevisions expected 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .field("revisions")
        .and_then(Value::as_array)
        .map(|revisions| {
            revisions
                .iter()
                .filter_map(|revision| revision.get("revisionId"))
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every record of the account's management-event log, as the document CloudTrail reports
/// in an event's `CloudTrailEvent` — the very documents `LookupEvents` serves.
fn recorded_events(emulator: &Emulator) -> Vec<Value> {
    let log = service_common::on_behalf_of_calls::management_event_log(&**emulator.engine())
        .expect("the shared engine carries the account's event history");
    let held = log.lock();
    held.iter().map(|event| event.to_cloudtrail_event_json()).collect()
}

/// The records of calls of `event_name` on the key `key_arn` — the lookup an auditor makes:
/// by the operation, and by the key the record names in its `Resources`.
fn records_on_key(emulator: &Emulator, event_name: &str, key_arn: &str) -> Vec<Value> {
    recorded_events(emulator)
        .into_iter()
        .filter(|event| {
            event["eventSource"] == json!(KMS_EVENT_SOURCE)
                && event["eventName"] == json!(event_name)
                && event["resources"]
                    .as_array()
                    .is_some_and(|resources| {
                        resources
                            .iter()
                            .any(|resource| resource["ARN"] == json!(key_arn))
                    })
        })
        .collect()
}

/// Poll the log until a record of `event_name` on `key_arn` satisfying `holds` is there,
/// and answer it.
///
/// A record is written while the call it describes is served, so the test looks for the
/// CONDITION rather than waiting a duration: it looks again until a record satisfies it, or
/// until a deadline far longer than anything the service owes has passed.
async fn poll_for_record(
    emulator: &Emulator,
    case: &str,
    event_name: &str,
    key_arn: &str,
    holds: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let found = records_on_key(emulator, event_name, key_arn)
            .into_iter()
            .find(&holds);
        if let Some(found) = found {
            return found;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: no {event_name} record on {key_arn} matched; the records of that \
             call are {:?}",
            records_on_key(emulator, event_name, key_arn)
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll `GetWebFunctionRevision` until the revision reports `Active`, and answer that read.
async fn poll_until_revision_active(emulator: &Emulator, name: &str, revision_id: &str) -> Value {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let read = emulator
            .send(
                "GET",
                &format!("/web-functions/{name}/revisions/{revision_id}"),
                REGION,
                None,
            )
            .await;
        if read.field("state") == Some(&json!("Active")) {
            return read.body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {name:?}/{revision_id:?}: the revision never reached Active, last read {:?}",
            read.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the key table: the key a create names, and what the service does with it.
struct KeyCase {
    case: &'static str,
    /// The key service's `KeySpec`, or `None` for a row whose key the account never
    /// created.
    key_spec: Option<&'static str>,
    /// The key service's `KeyUsageType` for that spec.
    key_usage: &'static str,
    /// Whether the key is disabled after it is created.
    disabled: bool,
    /// What the refusal has to say, or `None` for a key the create accepts.
    refusal: Option<fn(&str) -> String>,
}

/// RULE: a revision may be encrypted only under a SYMMETRIC ENCRYPTION KMS key the account
/// holds and that can serve a cryptographic operation; a create naming any other key is
/// refused with `ValidationException` naming the key and what is wrong with it, and stores
/// no revision.
///
/// The rows differ along what KIND of key the request names — the cryptographic scheme
/// (symmetric encryption, asymmetric encryption, asymmetric signing, MAC), the key's state,
/// and a key the account never created — drawn from the key service's own `KeySpec` and
/// `KeyUsageType` enums, so the recorded `RSA_2048` case is one row.
#[tokio::test]
async fn only_a_usable_symmetric_encryption_key_may_encrypt_a_revision() {
    let emulator = Emulator::with_object_store_and_key_service();
    create_bucket(&emulator).await;
    stage_object(&emulator, PACKAGE_KEY, application()).await;
    let rows = [
        KeyCase {
            case: "a symmetric encryption key",
            key_spec: Some("SYMMETRIC_DEFAULT"),
            key_usage: "ENCRYPT_DECRYPT",
            disabled: false,
            refusal: None,
        },
        KeyCase {
            case: "an RSA_2048 encrypt/decrypt key",
            key_spec: Some("RSA_2048"),
            key_usage: "ENCRYPT_DECRYPT",
            disabled: false,
            refusal: Some(asymmetric_key_message),
        },
        KeyCase {
            case: "an elliptic-curve sign/verify key",
            key_spec: Some("ECC_NIST_P256"),
            key_usage: "SIGN_VERIFY",
            disabled: false,
            refusal: Some(asymmetric_key_message),
        },
        KeyCase {
            case: "an HMAC key, which is symmetric but authenticates rather than encrypts",
            key_spec: Some("HMAC_256"),
            key_usage: "GENERATE_VERIFY_MAC",
            disabled: false,
            refusal: Some(unsymmetric_key_message),
        },
        KeyCase {
            case: "a symmetric encryption key its owner disabled",
            key_spec: Some("SYMMETRIC_DEFAULT"),
            key_usage: "ENCRYPT_DECRYPT",
            disabled: true,
            // The state a key is in is reported as the tree's one sentence for that class,
            // written out here rather than taken from the shared helper so a drift in it is
            // caught: the key, then the `KeyState` as prose.
            refusal: Some(|key_arn| format!("{key_arn} is disabled.")),
        },
        KeyCase {
            case: "a key the account never created",
            key_spec: None,
            key_usage: "ENCRYPT_DECRYPT",
            disabled: false,
            refusal: Some(|key_arn| format!("Key '{key_arn}' does not exist")),
        },
    ];

    let function = "key-table";
    create_function(&emulator, function).await;
    let mut expected_revisions: Vec<String> = Vec::new();
    for row in rows {
        let key_arn = match row.key_spec {
            Some(key_spec) => created_key(&emulator, row.case, key_spec, row.key_usage).await,
            // A key identifier of the form the member's own pattern admits, naming a key
            // this account and Region hold none of.
            None => format!(
                "arn:aws:kms:{REGION}:{}:key/9f1c0b7a-5d22-4a31-9c64-0e7b2f3a8d51",
                engine::EMULATOR_ACCOUNT_ID
            ),
        };
        if row.disabled {
            let disabled = kms(&emulator).disable_key().key_id(&key_arn).send().await;
            assert!(
                disabled.is_ok(),
                "case {:?}: the key must be disabled, got {disabled:?}",
                row.case
            );
        }

        let created = create_revision(&emulator, function, Some(&key_arn)).await;
        match row.refusal {
            None => {
                assert_eq!(
                    created.status, 202,
                    "case {:?}: expected the create to be accepted, got {} with {:?}",
                    row.case, created.status, created.body
                );
                let revision_id = created
                    .string("revisionId")
                    .unwrap_or_else(|| panic!("case {:?}: revisionId is @required", row.case));
                assert_eq!(
                    created.string("kmsKeyArn"),
                    Some(key_arn.clone()),
                    "case {:?}: the create reports the key it stored, got {:?}",
                    row.case,
                    created.body
                );
                // Read back through the implemented reader: what the create reported is
                // what the store holds.
                let read = poll_until_revision_active(&emulator, function, &revision_id).await;
                assert_eq!(
                    read.get("kmsKeyArn"),
                    Some(&json!(key_arn)),
                    "case {:?}: GetWebFunctionRevision reports the stored key, got {read:?}",
                    row.case
                );
                expected_revisions.push(revision_id);
            }
            Some(message) => {
                assert_eq!(
                    created.status, 400,
                    "case {:?}: expected the create to be refused, got {} with {:?}",
                    row.case, created.status, created.body
                );
                assert_eq!(
                    created.error(),
                    "ValidationException",
                    "case {:?}: expected ValidationException, got {:?}",
                    row.case,
                    created.body
                );
                let stated = created.string("message").unwrap_or_default();
                assert_eq!(
                    stated,
                    message(&key_arn),
                    "case {:?}: expected the refusal to name the key and what is wrong with \
                     it, got {stated:?}",
                    row.case
                );
            }
        }
        let held = listed_revisions(&emulator, function).await;
        assert_eq!(
            held, expected_revisions,
            "case {:?}: a refused create stores no revision, so the listing must hold {:?}, \
             got {held:?}",
            row.case, expected_revisions
        );
    }
}

/// RULE: the message of the asymmetric refusal is the class's — it names the key as
/// asymmetric, whatever asymmetric spec the key service reports it under, and the only part
/// that varies is the key.
///
/// The rows are the asymmetric specs of the key service's own `KeySpec` enum
/// (`smithy_query(query="shape",shape="KeySpec")`), one per family, so no one spec has a
/// sentence of its own.
#[test]
fn the_asymmetric_refusal_names_the_key_as_asymmetric_for_every_asymmetric_spec() {
    let account = engine::EMULATOR_ACCOUNT_ID;
    for key_spec in [
        "RSA_2048",
        "RSA_3072",
        "RSA_4096",
        "ECC_NIST_P256",
        "ECC_NIST_P521",
        "ECC_SECG_P256K1",
        "SM2",
    ] {
        let key_arn =
            format!("arn:aws:kms:{REGION}:{account}:key/{}", key_spec.to_lowercase());
        let stated = asymmetric_key_message(&key_arn);
        assert!(
            stated.to_lowercase().contains("asymmetric"),
            "case {key_spec:?}: the refusal must say the key is asymmetric, got {stated:?}"
        );
        assert!(
            stated.contains(&key_arn),
            "case {key_spec:?}: the refusal must name the key the request gave, got {stated:?}"
        );
    }
}

/// RULE: the calls a create makes on a revision's key reach the account's event history —
/// the `DescribeKey` that judged the key and the `GenerateDataKey` that sealed the
/// revision's material as the CALLER's own calls with `invokedBy` naming this service, and
/// the dry run that probes this service's own later decrypt as the SERVICE principal's,
/// answered by the one exception a dry run is always answered with.
#[tokio::test]
async fn the_creates_calls_on_the_key_reach_the_accounts_event_history() {
    let emulator = Emulator::with_object_store_and_key_service();
    create_bucket(&emulator).await;
    stage_object(&emulator, PACKAGE_KEY, application()).await;
    let case = "a revision moved onto a customer managed key";
    let key_arn = symmetric_key(&emulator, case).await;
    let function = "key-audit";
    create_function(&emulator, function).await;

    let created = create_revision(&emulator, function, Some(&key_arn)).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: expected the create to be accepted, got {} with {:?}",
        created.status, created.body
    );
    let revision_arn = created
        .string("revisionArn")
        .unwrap_or_else(|| panic!("case {case:?}: revisionArn is @required"));

    // The lookup that judged the key: made for the caller, by this service.
    let described = poll_for_record(&emulator, case, "DescribeKey", &key_arn, |_| true).await;
    assert_eq!(
        described["userIdentity"]["invokedBy"],
        json!(SERVICE_PRINCIPAL),
        "case {case:?}: the lookup was made by this service for the caller, got {described}"
    );
    assert_eq!(
        described["userIdentity"]["accessKeyId"],
        json!(ACCESS_KEY_ID),
        "case {case:?}: the record names the CALLER's own credential, got {described}"
    );
    assert_eq!(
        described["userIdentity"]["arn"],
        json!(service_common::caller_principal::ambient_user_arn()),
        "case {case:?}: the record names the caller's own identity, got {described}"
    );
    assert!(
        described["errorCode"].is_null()
            && described["requestParameters"]["dryRun"].is_null(),
        "case {case:?}: the lookup was served and was no dry run, got {described}"
    );

    // The data key the revision's material was sealed with: the caller's own call too.
    let generated =
        poll_for_record(&emulator, case, "GenerateDataKey", &key_arn, |_| true).await;
    assert_eq!(
        generated["requestParameters"]["encryptionContext"][REVISION_ENCRYPTION_CONTEXT_NAME],
        json!(revision_arn),
        "case {case:?}: the data key is bound to the revision it was drawn for, got {generated}"
    );
    assert_eq!(
        generated["userIdentity"]["invokedBy"],
        json!(SERVICE_PRINCIPAL),
        "case {case:?}: the seal was made by this service for the caller, got {generated}"
    );
    assert!(
        generated["responseElements"].is_null(),
        "case {case:?}: no record carries key material, got {generated}"
    );

    // The probe of this service's own later decrypt: the service's call, answered by the
    // exception a dry run is always answered with.
    let probed = poll_for_record(&emulator, case, "Decrypt", &key_arn, |event| {
        event["requestParameters"]["dryRun"] == json!(true)
    })
    .await;
    assert_eq!(
        probed["userIdentity"]["type"],
        json!(AWS_SERVICE_IDENTITY),
        "case {case:?}: the probe is the service's own use of the key, got {probed}"
    );
    assert_eq!(
        probed["userIdentity"]["invokedBy"],
        json!(SERVICE_PRINCIPAL),
        "case {case:?}: the probe names the service principal that made it, got {probed}"
    );
    assert_eq!(
        probed["requestParameters"]["encryptionContext"][REVISION_ENCRYPTION_CONTEXT_NAME],
        json!(revision_arn),
        "case {case:?}: the probe is made under the revision's own context, got {probed}"
    );
    assert_eq!(
        probed["errorCode"],
        json!("DryRunOperationException"),
        "case {case:?}: a dry run is always answered by the exception that says so, got {probed}"
    );

    // A create that names NO key makes no call on any key at all.
    let plain = create_revision(&emulator, function, None).await;
    assert_eq!(
        plain.status, 202,
        "case a revision on no customer managed key: expected 202, got {} with {:?}",
        plain.status, plain.body
    );
    let on_the_key = records_on_key(&emulator, "GenerateDataKey", &key_arn);
    assert_eq!(
        on_the_key.len(),
        1,
        "case a revision on no customer managed key: it draws no data key, so the key still \
         carries exactly the one record, got {on_the_key:?}"
    );
}

/// RULE: serving a revision encrypted under a customer managed key OPENS that revision's
/// material under the key, as the Lambda service principal and under the revision's own
/// encryption context — so the use of the key reaches event history with no dry run and no
/// error — and it takes no grant on the key to do it.
#[tokio::test]
async fn serving_an_encrypted_revision_decrypts_under_its_key_as_the_service_principal() {
    let emulator = Emulator::with_object_store_and_key_service();
    create_bucket(&emulator).await;
    stage_object(&emulator, PACKAGE_KEY, application()).await;
    let case = "an endpoint serving a revision on a customer managed key";
    let key_arn = symmetric_key(&emulator, case).await;
    let function = "key-serving";

    let created = emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": function,
                "revisionConfig": {
                    "buildConfig": build_config("nodejs24.x", BUCKET, PACKAGE_KEY, None),
                    "serviceConfig": { "executionRoleArn": role_arn(function) },
                    "kmsKeyArn": key_arn,
                },
                "endpointConfig": {
                    "endpointName": "ep",
                    "endpointType": "HomeRegion",
                    "authType": "IamAuth",
                },
            })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: expected 202, got {} with {:?}",
        created.status, created.body
    );
    let revision_arn = created
        .field("revision")
        .and_then(|revision| revision.get("revisionArn"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the create reports the initial revision"))
        .to_string();
    poll_until_active(&emulator, function, "ep").await;

    // No record of the SERVING decrypt exists before a request is served: the key is used
    // when an execution environment opens the code it is about to run.
    let before = records_on_key(&emulator, "Decrypt", &key_arn)
        .into_iter()
        .filter(|event| event["requestParameters"]["dryRun"].is_null())
        .count();
    assert_eq!(
        before, 0,
        "case {case:?}: nothing has run the revision yet, so no serving decrypt is recorded"
    );

    let request = ::http::Request::builder()
        .method("GET")
        .uri("/")
        .header("host", "lambda-web.example")
        .header("authorization", SIGNED)
        .body(Vec::new())
        .expect("a well-formed request");
    let state = service_state(&**emulator.engine()).expect("this service's store");
    let answered = serve_request(&state, function, "ep", &request).await;
    assert_eq!(
        answered.status().as_u16(),
        200,
        "case {case:?}: the revision's own code answers the request, got {:?}",
        String::from_utf8_lossy(answered.body())
    );

    let decrypted = poll_for_record(&emulator, case, "Decrypt", &key_arn, |event| {
        event["requestParameters"]["dryRun"].is_null()
    })
    .await;
    assert_eq!(
        decrypted["userIdentity"]["type"],
        json!(AWS_SERVICE_IDENTITY),
        "case {case:?}: the decrypt is the service's own use of the key, got {decrypted}"
    );
    assert_eq!(
        decrypted["userIdentity"]["invokedBy"],
        json!(SERVICE_PRINCIPAL),
        "case {case:?}: it names the service principal that made it, got {decrypted}"
    );
    assert_eq!(
        decrypted["requestParameters"]["encryptionContext"][REVISION_ENCRYPTION_CONTEXT_NAME],
        json!(revision_arn),
        "case {case:?}: it is made under the revision's own context, got {decrypted}"
    );
    assert!(
        decrypted["errorCode"].is_null(),
        "case {case:?}: the open was served, so the record carries no error, got {decrypted}"
    );
    assert!(
        decrypted["userIdentity"]["accessKeyId"].is_null(),
        "case {case:?}: no credential of the account made this call, got {decrypted}"
    );

    // The key policy alone authorises it: nothing took a grant on the key.
    let grants = kms(&emulator).list_grants().key_id(&key_arn).send().await;
    let grants = grants
        .unwrap_or_else(|error| panic!("case {case:?}: ListGrants must answer, got {error:?}"));
    assert!(
        grants.grants().is_empty(),
        "case {case:?}: serving an encrypted revision takes no grant, got {:?}",
        grants.grants()
    );
}
