// SPDX-License-Identifier: CC0-1.0

//! The KMS key a log anomaly detector is created under is RESOLVED in KMS.
//!
//! The RULE pinned here: **a `kmsKeyId` a CloudWatch Logs resource is created under names a
//! key KMS can find in the Region the request was signed for and reports as usable — "make
//! sure the value provided is a valid KMS key ARN" and "if you attempt to associate a KMS key
//! [...] but the KMS key does not exist or the KMS key is disabled, you receive an
//! InvalidParameterException error" — so a create naming a key KMS holds no key for, one it
//! reports disabled, or one of another Region is refused `InvalidParameterException` and
//! stores nothing, while a create naming a key KMS does hold stores it and reads back the ARN
//! the caller named.**
//!
//! TWO crates have to agree for that to hold, which is why the suite is here: CloudWatch Logs
//! decides whether the detector is created, and KMS is the service that holds the key and the
//! state it is in. The step a client makes before creating a detector — `kms:CreateKey`, then
//! the create naming what KMS minted — crosses both.
//!
//! The rows differ in what KMS answers about the key the create names (a key it holds, a key
//! ARN it holds nothing under, a key it holds and reports disabled, and a key of another
//! Region, which this endpoint resolves nothing in), which is what the rule generalises over.
//! No row writes a key id of its own for the keys that exist: every ARN it names is the one
//! KMS minted, because any one run's generated id is no part of the requirement.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The SigV4 header of this test crate, written ONCE rather than per suite. It signs for the
// Region below, which is why this suite works in it.
use crate::rds_docdb_neptune_signing_name_routing::authorization;

/// The Region every request below is signed for — the one the shared caller signs for.
const REGION: &str = "us-east-1";

/// The log group every detector of this suite watches.
const GROUP: &str = "logs-detector-kms-key";

/// The refusal CloudWatch Logs answers for a parameter it will not accept ("A parameter is
/// specified incorrectly"), which is the class both conditions below are refused under.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The sentences CloudWatch Logs states for the two conditions, spelled out here rather than
/// imported from the crate under test, so wording drifting in an implementation cannot make
/// this suite pass.
const KEY_NOT_FOUND: &str = "The specified KMS Key Id could not be found.";
const KEY_DISABLED: &str = "The specified KMS key is marked as disabled.";

/// CloudWatch Logs and KMS over ONE engine, as `core/router/src/lib.rs` mounts them: the
/// detector is CloudWatch Logs' resource and the key it is created under is KMS's.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        engine,
    ));
    router
}

/// The status and parsed body of one dispatched request (`Value::Null` for an empty or
/// unparseable body).
async fn answered(router: &MultiServiceRouter, request: http::Request<Bytes>) -> (u16, Value) {
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One awsJson1.1 call of the service whose `x-amz-target` prefix is `target_prefix` and whose
/// signing name is `signing_name`, with whatever status it answered.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    answered(router, request).await
}

/// One CloudWatch Logs call.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(router, "logs", "Logs_20140328", operation, body).await
}

/// One KMS call.
async fn kms(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(router, "kms", "TrentService", operation, body).await
}

/// One call that must succeed, answered as its parsed body.
async fn ok(
    router: &MultiServiceRouter,
    case: &str,
    service: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = match service {
        "logs" => logs(router, operation, body).await,
        _ => kms(router, operation, body).await,
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {service} {operation}, got {status} with {parsed}"
    );
    parsed
}

/// The ARN form of the log group `GROUP`, read back from CloudWatch Logs rather than written
/// here: `logGroupArn` is the form without the trailing `:*`, which the modelled
/// `LogGroupArn` pattern admits.
async fn watched_group(router: &MultiServiceRouter) -> String {
    ok(
        router,
        "setup",
        "logs",
        "CreateLogGroup",
        &json!({"logGroupName": GROUP}),
    )
    .await;
    let described = ok(
        router,
        "setup",
        "logs",
        "DescribeLogGroups",
        &json!({"logGroupIdentifiers": [GROUP]}),
    )
    .await;
    described
        .get("logGroups")
        .and_then(Value::as_array)
        .and_then(|groups| groups.first())
        .and_then(|group| group.get("logGroupArn"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: the log group reports logGroupArn, got {described}"))
        .to_string()
}

/// Create one symmetric customer managed key and answer the `(key id, key ARN)` KMS minted.
async fn create_key(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let answered = ok(router, case, "kms", "CreateKey", &json!({})).await;
    let metadata = &answered["KeyMetadata"];
    let key_id = metadata["KeyId"].as_str().unwrap_or_default().to_string();
    let arn = metadata["Arn"].as_str().unwrap_or_default().to_string();
    assert!(
        !key_id.is_empty() && !arn.is_empty(),
        "case {case:?}: CreateKey must report the key's id and ARN, got {answered}"
    );
    (key_id, arn)
}

/// Every detector the account holds, as `ListLogAnomalyDetectors` reports them, each as the
/// `kmsKeyId` it was created under (`"<none>"` for a detector created under no key).
async fn detectors(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let page = ok(
        router,
        case,
        "logs",
        "ListLogAnomalyDetectors",
        &json!({}),
    )
    .await;
    page.get("anomalyDetectors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: a listing reports anomalyDetectors, got {page}"))
        .iter()
        .map(|detector| {
            detector
                .get("kmsKeyId")
                .and_then(Value::as_str)
                .unwrap_or("<none>")
                .to_string()
        })
        .collect()
}

/// A create naming a key KMS reports as usable is accepted and reads back the key the caller
/// named; one naming a key KMS reports nothing for, one it reports disabled, and one of
/// another Region are each refused and store nothing.
#[tokio::test]
async fn a_detectors_kms_key_is_the_one_kms_reports() {
    let router = router();
    let group_arn = watched_group(&router).await;
    let (usable_id, usable_key) = create_key(&router, "a key KMS holds").await;
    let (disabled_id, disabled_key) = create_key(&router, "a key KMS reports disabled").await;
    ok(
        &router,
        "a key KMS reports disabled",
        "kms",
        "DisableKey",
        &json!({"KeyId": disabled_id}),
    )
    .await;

    // A key ARN of the form the member takes, in this Region, that KMS holds no key under:
    // the id is the usable key's with its first hexadecimal digit replaced, so it is a key
    // identifier of exactly the same shape and not the one KMS minted.
    let unheld_key = unheld_key_arn(&usable_key);
    // The usable key, named in another Region: this endpoint resolves no key of that Region.
    let out_of_region_key = usable_key.replacen(REGION, "eu-west-1", 1);

    // The create that must be ACCEPTED, and what the detector then reports.
    let created = ok(
        &router,
        "a key KMS holds",
        "logs",
        "CreateLogAnomalyDetector",
        &json!({"logGroupArnList": [&group_arn], "kmsKeyId": &usable_key}),
    )
    .await;
    let arn = created
        .get("anomalyDetectorArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a create answers anomalyDetectorArn, got {created}"))
        .to_string();
    let read = ok(
        &router,
        "a key KMS holds",
        "logs",
        "GetLogAnomalyDetector",
        &json!({"anomalyDetectorArn": arn}),
    )
    .await;
    assert_eq!(
        read.get("kmsKeyId").and_then(Value::as_str),
        Some(usable_key.as_str()),
        "case \"a key KMS holds\": the detector reports the key it was created under, got {read}"
    );

    // (case, the key the create names, the sentence the refusal states)
    let refused: Vec<(&str, &str, &str)> = vec![
        (
            "a key ARN KMS holds no key under",
            unheld_key.as_str(),
            KEY_NOT_FOUND,
        ),
        (
            "a key KMS reports disabled",
            disabled_key.as_str(),
            KEY_DISABLED,
        ),
        (
            "a key of another Region",
            out_of_region_key.as_str(),
            KEY_NOT_FOUND,
        ),
    ];
    for (case, key, expected) in refused {
        let (status, answer) = logs(
            &router,
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [&group_arn], "kmsKeyId": key}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {answer}"
        );
        let code = answer
            .get("__type")
            .and_then(Value::as_str)
            .map(|raw| raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string())
            .unwrap_or_default();
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {answer}"
        );
        assert_eq!(
            answer.get("message").and_then(Value::as_str),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {answer}"
        );
        // The refusal wrote nothing: the one accepted create above is still the only
        // detector the account holds.
        let held = detectors(&router, case).await;
        assert_eq!(
            held,
            vec![usable_key.clone()],
            "case {case:?}: a refused create persists nothing, got {held:?}"
        );
    }

    // The key the refusals named is still KMS's own business: the usable one is untouched by
    // them, which is what makes the refusals a judgement of the key rather than of the ARN's
    // spelling.
    let metadata = ok(
        &router,
        "after the refusals",
        "kms",
        "DescribeKey",
        &json!({"KeyId": usable_id}),
    )
    .await;
    assert_eq!(
        metadata["KeyMetadata"]["KeyState"].as_str(),
        Some("Enabled"),
        "case \"after the refusals\": the key the detector uses is still enabled, got {metadata}"
    );
}

/// A key ARN of the same shape as `minted` that names another key: its first hexadecimal
/// digit is replaced, so the value is a key identifier KMS holds nothing under rather than a
/// malformed one.
fn unheld_key_arn(minted: &str) -> String {
    let (prefix, key_id) = minted
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a key ARN names its key after a '/', got {minted:?}"));
    let swapped: String = key_id
        .chars()
        .enumerate()
        .map(|(index, digit)| match (index, digit) {
            (0, '0') => '1',
            (0, _) => '0',
            (_, digit) => digit,
        })
        .collect();
    format!("{prefix}/{swapped}")
}
