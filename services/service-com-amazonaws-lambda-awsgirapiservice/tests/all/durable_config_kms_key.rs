// SPDX-License-Identifier: CC0-1.0

//! The KMS key a function's `DurableConfig` names: which keys a configuration may name, and
//! the probe of the key the account's event history records when one is set.
//!
//! Two rules are under test, each over the operations and values it generalises over.
//!
//! RULE 1 — `DurableConfig$KMSKeyArn` is the key Lambda itself encrypts a durable execution's
//! payload data under, and that encryption wraps a data key with the key, which only a
//! SYMMETRIC ENCRYPTION KMS key can do. So a configuration naming a key of any other key spec
//! is refused 400 `InvalidParameterValueException`, stating the member, the value the request
//! carried for it and the spec the key service reports the key under — and the function is left
//! with the durable configuration it already had, or with none at all. The rows span what the
//! rule generalises over: the KEY SPEC (an asymmetric encryption key, a larger one, a signing
//! key, an HMAC key, beside the symmetric key that IS accepted) and the OPERATION that states
//! the configuration (`CreateFunction` and `UpdateFunctionConfiguration`, the only two that
//! accept the member).
//!
//! RULE 2 — a call that SETS such a key makes Lambda probe it with the two operations that
//! encryption performs, and both probe calls are calls of the key service made for the caller:
//! the account's event history reports each of them under `kms.amazonaws.com` with the key in
//! its resources and `invokedBy` naming the Lambda service principal, so a lookup of the KEY's
//! own event history finds them. Each is a dry run, so it produces nothing and is answered by
//! the one exception a dry run is always answered with. The rows span the operation that sets
//! the key, a write that sets no key, and a READ of the configuration — which must record no
//! call at all, because nobody made one.
//!
//! Every call goes over the wire through a router carrying AWS Lambda, the key service and
//! CloudTrail on one engine, as `core/router/src/lib.rs` mounts them, and the probe's records
//! are read back through CloudTrail's own `LookupEvents`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_completion::{created_key, kms_call, message_of};
use crate::function_lifecycle::{
    create_function, function_arn, json_call, make_update_due, package_bytes, router_on, zip_file,
    Answer, ROLE,
};

/// The `DurableConfig$ExecutionTimeout` every function here runs under, in seconds.
const EXECUTION_TIMEOUT: u64 = 300;

/// The modelled 400 a configuration naming an unusable key is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The `eventSource` of the key service, which the probe's records belong to.
const KMS_EVENT_SOURCE: &str = "kms.amazonaws.com";

/// The service principal the probe's records name as having made the call.
const LAMBDA_SERVICE_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The resource type a record of a call on a KMS key names it by.
const KMS_KEY_RESOURCE_TYPE: &str = "AWS::KMS::Key";

/// The encryption-context entry every call on a durable key is made under.
const DURABLE_CONTEXT_NAME: &str = "aws:lambda:FunctionArn";

/// The class a dry run is always answered under.
const DRY_RUN_CODE: &str = "DryRunOperationException";

/// One key spec a configuration can name, and whether a configuration naming it is accepted.
///
/// The specs come from the key service's own `KeySpec` enum
/// (`smithy_query(query="shape",shape="KeySpec",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`),
/// each paired with a `KeyUsage` that spec supports; `SYMMETRIC_DEFAULT` is the one kind of key
/// a data key can be wrapped with, so every other row is refused.
struct Spec {
    /// The `KeySpec` the key is created with, which the refusal must name.
    key_spec: &'static str,
    /// A `KeyUsage` that spec supports, which `CreateKey` requires for every non-symmetric one.
    key_usage: &'static str,
    /// Whether a durable configuration may name such a key.
    accepted: bool,
}

/// RULE 1: a durable configuration may name only a symmetric encryption key, and a request
/// naming anything else is refused with the member, its value and the reported key spec — the
/// same refusal from both operations that accept the member, with nothing written either way.
#[tokio::test]
async fn a_durable_configuration_takes_only_a_symmetric_encryption_key() {
    let rows = [
        Spec {
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
            accepted: true,
        },
        Spec {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
            accepted: false,
        },
        Spec {
            key_spec: "RSA_4096",
            key_usage: "ENCRYPT_DECRYPT",
            accepted: false,
        },
        Spec {
            key_spec: "ECC_NIST_P384",
            key_usage: "SIGN_VERIFY",
            accepted: false,
        },
        Spec {
            key_spec: "HMAC_384",
            key_usage: "GENERATE_VERIFY_MAC",
            accepted: false,
        },
    ];

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with(&engine);
    // The key the function below is created with, and the one every refused update must leave
    // in its configuration.
    let symmetric = created_key(&router).await;
    let configured = "durable-key-spec";
    create_durable_function(&router, configured, Some(&symmetric)).await;

    for row in &rows {
        let key_arn = key_of_spec(&router, row.key_spec, row.key_usage).await;
        let expected = refusal_message(&key_arn, row.key_spec);

        // The UPDATE of a function that already holds a durable key.
        make_update_due(&engine);
        let updated = update_durable_config(&router, configured, &key_arn).await;
        if row.accepted {
            assert_eq!(
                updated.status,
                200,
                "case {:?} through UpdateFunctionConfiguration: expected the update to be \
                 served, got {} {}",
                row.key_spec,
                updated.status,
                String::from_utf8_lossy(&updated.body)
            );
        } else {
            assert_eq!(
                updated.status,
                400,
                "case {:?} through UpdateFunctionConfiguration: expected HTTP 400, got {} {}",
                row.key_spec,
                updated.status,
                String::from_utf8_lossy(&updated.body)
            );
            assert_eq!(
                updated.error_code(),
                INVALID_PARAMETER,
                "case {:?} through UpdateFunctionConfiguration: expected \
                 {INVALID_PARAMETER}, got {}",
                row.key_spec,
                updated.error_code()
            );
            assert_eq!(
                message_of(&updated),
                expected,
                "case {:?} through UpdateFunctionConfiguration: expected {expected:?}, got \
                 {:?}",
                row.key_spec,
                message_of(&updated)
            );
        }
        // Whichever way it went, the configuration the function now holds is the one the
        // call left behind: the key it named when it was served, and the key it already had
        // when it was refused.
        let kept = if row.accepted { &key_arn } else { &symmetric };
        let reported = configured_key(&router, configured).await;
        assert_eq!(
            reported.as_deref(),
            Some(kept.as_str()),
            "case {:?} through UpdateFunctionConfiguration: expected the stored key to be \
             {kept:?}, got {reported:?}",
            row.key_spec
        );
        // ... and the function is put back on the symmetric key, so the next row starts from
        // the configuration this one did.
        if row.accepted {
            make_update_due(&engine);
            let restored = update_durable_config(&router, configured, &symmetric).await;
            assert_eq!(
                restored.status,
                200,
                "case {:?}: the symmetric key must be configurable again, got {} {}",
                row.key_spec,
                restored.status,
                String::from_utf8_lossy(&restored.body)
            );
        }

        // The CREATE that states the same configuration, which holds no function yet.
        let created_name = format!("durable-create-{}", row.key_spec.to_lowercase());
        let created = create_durable_function_answer(&router, &created_name, Some(&key_arn)).await;
        if row.accepted {
            assert_eq!(
                created.status,
                201,
                "case {:?} through CreateFunction: expected the create to be served, got {} {}",
                row.key_spec,
                created.status,
                String::from_utf8_lossy(&created.body)
            );
        } else {
            assert_eq!(
                created.status,
                400,
                "case {:?} through CreateFunction: expected HTTP 400, got {} {}",
                row.key_spec,
                created.status,
                String::from_utf8_lossy(&created.body)
            );
            assert_eq!(
                message_of(&created),
                expected,
                "case {:?} through CreateFunction: expected {expected:?}, got {:?}",
                row.key_spec,
                message_of(&created)
            );
            // Nothing was written: the account holds no function under that name.
            let read = read_configuration(&router, &created_name).await;
            assert_eq!(
                read.status,
                404,
                "case {:?} through CreateFunction: a refused create must store nothing, got {} \
                 {}",
                row.key_spec,
                read.status,
                String::from_utf8_lossy(&read.body)
            );
        }
    }
}

/// RULE 2: setting a durable key probes it with the two operations the encryption performs,
/// and the key's own event history reports both as calls of the key service made for this
/// caller by the Lambda service principal — while a write that sets no key, and a read of the
/// configuration, record no call at all.
#[tokio::test]
async fn setting_a_durable_key_records_the_probe_against_that_key() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with(&engine);
    let key_arn = created_key(&router).await;
    let name = "durable-key-probe";
    let probed_function = function_arn(name);

    // Nothing has been configured against the key yet, so its event history holds nothing.
    let before = probe_records(&router, &key_arn).await;
    assert!(
        before.is_empty(),
        "case \"before any configuration\": expected the key's event history to hold no \
         record, got {before:?}"
    );

    // Row 1: the CREATE that sets the key.
    create_durable_function(&router, name, Some(&key_arn)).await;
    assert_probe_pair(
        "CreateFunction setting the key",
        &probe_records(&router, &key_arn).await,
        &key_arn,
        &probed_function,
        1,
    );

    // Row 2: the UPDATE that sets it again — its own probe, so the pair is recorded twice.
    make_update_due(&engine);
    let updated = update_durable_config(&router, name, &key_arn).await;
    assert_eq!(
        updated.status,
        200,
        "case \"UpdateFunctionConfiguration setting the key\": expected 200, got {} {}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    assert_probe_pair(
        "UpdateFunctionConfiguration setting the key",
        &probe_records(&router, &key_arn).await,
        &key_arn,
        &probed_function,
        2,
    );

    // Row 3: a write that states a durable configuration naming NO key probes nothing.
    make_update_due(&engine);
    let timeout_only = json_call(
        &router,
        "PUT",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &json!({ "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT + 60 } }),
    )
    .await;
    assert_eq!(
        timeout_only.status,
        200,
        "case \"a durable configuration naming no key\": expected 200, got {} {}",
        timeout_only.status,
        String::from_utf8_lossy(&timeout_only.body)
    );
    // Row 4: a READ of the configuration records no call either — nobody made one.
    let read = read_configuration(&router, name).await;
    assert_eq!(
        read.status,
        200,
        "case \"a read of the configuration\": expected 200, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let unchanged = probe_records(&router, &key_arn).await;
    assert_eq!(
        unchanged.len(),
        4,
        "case \"a write naming no key and a read\": expected the key's event history to hold \
         the 4 records the two probes left, got {unchanged:?}"
    );
}

/// Assert that the key's event history holds `probes` probe pairs, and that the NEWEST pair
/// states both legs of the encryption as the rule requires.
fn assert_probe_pair(
    case: &str,
    records: &[Value],
    key_arn: &str,
    function_arn: &str,
    probes: usize,
) {
    assert_eq!(
        records.len(),
        probes * 2,
        "case {case:?}: expected {} record(s) in the key's event history, got {records:?}",
        probes * 2
    );
    for (operation, extra) in [
        // The wrap, which asks for a 256-bit data key.
        ("GenerateDataKey", ("keySpec", json!("AES_256"))),
        // The open, which presents no ciphertext and so asks for the authorization check
        // alone.
        (
            "Decrypt",
            ("dryRunModifiers", json!(["IGNORE_CIPHERTEXT"])),
        ),
    ] {
        let found: Vec<&Value> = records
            .iter()
            .filter(|record| record["EventName"] == json!(operation))
            .collect();
        assert_eq!(
            found.len(),
            probes,
            "case {case:?}: expected {probes} {operation} record(s), got {found:?}"
        );
        let record = found[0];
        assert_eq!(
            record["EventSource"],
            json!(KMS_EVENT_SOURCE),
            "case {case:?} / {operation}: expected the record to belong to the key service, \
             got {record}"
        );
        let named = record["Resources"]
            .as_array()
            .map(|resources| {
                resources
                    .iter()
                    .map(|resource| {
                        (
                            resource["ResourceType"].clone(),
                            resource["ResourceName"].clone(),
                        )
                    })
                    .collect::<Vec<(Value, Value)>>()
            })
            .unwrap_or_default();
        assert_eq!(
            named,
            vec![(json!(KMS_KEY_RESOURCE_TYPE), json!(key_arn))],
            "case {case:?} / {operation}: expected the record to name the key, got {record}"
        );

        let event: Value = serde_json::from_str(
            record["CloudTrailEvent"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?} / {operation}: {record} carries no event")),
        )
        .unwrap_or_else(|error| {
            panic!("case {case:?} / {operation}: the event must parse, got {error}")
        });
        for (member, expected) in [
            ("eventName", json!(operation)),
            ("eventSource", json!(KMS_EVENT_SOURCE)),
            ("readOnly", json!(true)),
            ("errorCode", json!(DRY_RUN_CODE)),
        ] {
            assert_eq!(
                event[member], expected,
                "case {case:?} / {operation}: expected {member} {expected}, got {event}"
            );
        }
        assert_eq!(
            event["userIdentity"]["invokedBy"],
            json!(LAMBDA_SERVICE_PRINCIPAL),
            "case {case:?} / {operation}: expected the call to be attributed to the Lambda \
             service principal, got {event}"
        );
        let parameters = &event["requestParameters"];
        for (member, expected) in [
            ("keyId", json!(key_arn)),
            ("dryRun", json!(true)),
            (extra.0, extra.1.clone()),
        ] {
            assert_eq!(
                parameters[member], expected,
                "case {case:?} / {operation}: expected {member} {expected}, got {parameters}"
            );
        }
        assert_eq!(
            parameters["encryptionContext"],
            json!({ DURABLE_CONTEXT_NAME: function_arn }),
            "case {case:?} / {operation}: expected the call to name the function it was made \
             for, got {parameters}"
        );
    }
}

/// The records the KEY's own event history holds, newest first — CloudTrail's own lookup by
/// the resource the call acted on.
async fn probe_records(router: &MultiServiceRouter, key_arn: &str) -> Vec<Value> {
    let answered = cloudtrail(
        router,
        "LookupEvents",
        &json!({
            "LookupAttributes": [
                { "AttributeKey": "ResourceName", "AttributeValue": key_arn },
            ],
        }),
    )
    .await;
    answered["Events"].as_array().cloned().unwrap_or_default()
}

/// One CloudTrail call (`awsJson1_1`), which must be served.
async fn cloudtrail(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("http://cloudtrail.us-east-1.amazonaws.com/")
        .header("host", "cloudtrail.us-east-1.amazonaws.com")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=emulator-test-key/20260101/us-east-1/cloudtrail/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("CloudTrail_20131101.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    assert_eq!(
        parts.status.as_u16(),
        200,
        "CloudTrail {operation} must be served, got {} {}",
        parts.status.as_u16(),
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).expect("CloudTrail answers JSON")
}

/// AWS Lambda, the key service and CloudTrail over ONE shared engine.
fn router_with(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = router_on(engine);
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
            engine,
        )),
    );
    router
}

/// A key of `key_spec` this account holds, answered by its ARN.
async fn key_of_spec(router: &MultiServiceRouter, key_spec: &str, key_usage: &str) -> String {
    let created = kms_call(
        router,
        "CreateKey",
        &json!({ "KeySpec": key_spec, "KeyUsage": key_usage }),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup {key_spec:?}: expected 200 from CreateKey, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    created
        .json()
        .pointer("/KeyMetadata/Arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "setup {key_spec:?}: expected a key ARN, got {}",
                String::from_utf8_lossy(&created.body)
            )
        })
        .to_string()
}

/// The sentence a configuration naming a key of `key_spec` must be refused with.
fn refusal_message(key_arn: &str, key_spec: &str) -> String {
    format!(
        "The DurableConfig.KMSKeyArn value {key_arn} is not a symmetric key (key spec: \
         {key_spec}). Durable Functions require a symmetric KMS key."
    )
}

/// `UpdateFunctionConfiguration` putting `key_arn` on the function's durable configuration.
async fn update_durable_config(
    router: &MultiServiceRouter,
    name: &str,
    key_arn: &str,
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &json!({
            "DurableConfig": {
                "ExecutionTimeout": EXECUTION_TIMEOUT,
                "RetentionPeriodInDays": 1,
                "KMSKeyArn": key_arn,
            },
        }),
    )
    .await
}

/// `GetFunctionConfiguration` on the function, answered as it stands.
async fn read_configuration(router: &MultiServiceRouter, name: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &Value::Null,
    )
    .await
}

/// The key the function's STORED durable configuration reports, read back through
/// `GetFunctionConfiguration`.
async fn configured_key(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let read = read_configuration(router, name).await;
    assert_eq!(
        read.status,
        200,
        "setup: the configuration read of {name:?} must be served, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
        .pointer("/DurableConfig/KMSKeyArn")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A durable function, created and asserted to have been created.
async fn create_durable_function(router: &MultiServiceRouter, name: &str, key_arn: Option<&str>) {
    let created = create_durable_function_answer(router, name, key_arn).await;
    assert_eq!(
        created.status,
        201,
        "setup {name:?}: expected 201 from CreateFunction, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// `CreateFunction` for a durable function, answered as it stands. Nothing here invokes the
/// function, so its package needs no runnable handler.
async fn create_durable_function_answer(
    router: &MultiServiceRouter,
    name: &str,
    key_arn: Option<&str>,
) -> Answer {
    let mut durable = json!({
        "ExecutionTimeout": EXECUTION_TIMEOUT,
        "RetentionPeriodInDays": 1,
    });
    if let Some(key_arn) = key_arn {
        durable["KMSKeyArn"] = json!(key_arn);
    }
    create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 30,
            "DurableConfig": durable,
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await
}
