// SPDX-License-Identifier: CC0-1.0

//! A `command-runner.jar` step whose command line WRITES to Amazon S3 — through the cluster's
//! own filesystem over it and through the AWS CLI's Amazon S3 API — end to end over the wire,
//! with Amazon S3 and AWS KMS mounted beside Amazon EMR on one engine.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation), and a cluster's nodes carry the Hadoop distribution and the AWS CLI, so a
//! shell step that probes and writes through them really does: the objects it names exist
//! afterwards and the step ends in the status the command exited with. What the cluster's own
//! filesystem writes carries the server-side encryption its security configuration selected
//! ("you can choose a server-side encryption mode … for data that EMRFS writes to Amazon S3",
//! Amazon EMR Management Guide), while the CLI's own `aws s3` commands are the Amazon S3 API and
//! carry what the store itself applies.
//!
//! The rows span what a launch selects: no security configuration at all, one selecting
//! SSE-S3, and one selecting SSE-KMS with a key AWS KMS holds — the same script in each,
//! so what differs in the answer is what the configuration decides.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call of this suite is addressed to.
const REGION: &str = "us-east-1";

/// The bucket the step's script writes into.
const BUCKET: &str = "emr-emrfs-writes";

/// The roles a launch names.
const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// How long a row waits for its step to settle, and how often it looks.
///
/// Generous: the step's own span is a transition this emulator owes, and the wait is for the
/// CONDITION rather than for a span of the clock.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The states a step never leaves (`com.amazonaws.emr#StepState`).
const TERMINAL: [&str; 4] = ["COMPLETED", "CANCELLED", "FAILED", "INTERRUPTED"];

/// Amazon EMR, Amazon S3 and AWS KMS on one engine, the shape the router mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_emr_elasticmapreduce::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router
}

/// One `awsJson1_1` call that must be served, to the service `host_prefix` names under the
/// target prefix `target`.
async fn json_ok(
    router: &MultiServiceRouter,
    host_prefix: &str,
    signing: &str,
    target: &str,
    body: Value,
) -> Value {
    let host = format!("{host_prefix}.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261109/{REGION}/{signing}/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "{target} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One Amazon EMR call that must be served.
async fn emr_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    json_ok(
        router,
        "elasticmapreduce",
        "elasticmapreduce",
        &format!("ElasticMapReduce.{operation}"),
        body,
    )
    .await
}

/// One path-style Amazon S3 request, answered as `(status, headers, body)`.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host.clone())
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261109/{REGION}/s3/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    (
        parts.status.as_u16(),
        parts
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
        body.to_vec(),
    )
}

/// The value of one header of an answer, where it carries one.
fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(held, _value)| held == name)
        .map(|(_held, value)| value.clone())
}

/// One row: the security configuration a launch names, and the server-side encryption the
/// cluster's own filesystem then writes under.
struct Row {
    case: &'static str,
    /// The `S3EncryptionConfiguration` the row's security configuration carries — `None` for a
    /// launch naming no security configuration at all.
    mode: Option<&'static str>,
    /// `x-amz-server-side-encryption` the EMRFS-written object must report.
    algorithm: &'static str,
    /// Whether that object must report the configuration's own AWS KMS key.
    names_the_key: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no security configuration, so the store's own default stands",
            mode: None,
            algorithm: "AES256",
            names_the_key: false,
        },
        Row {
            case: "a configuration selecting SSE-S3",
            mode: Some("SSE-S3"),
            algorithm: "AES256",
            names_the_key: false,
        },
        Row {
            case: "a configuration selecting SSE-KMS",
            mode: Some("SSE-KMS"),
            algorithm: "aws:kms",
            names_the_key: true,
        },
    ]
}

/// The script every row's step submits: the five probes of the recorded shape — the CLI's own
/// listing, the filesystem's listing, a directory, a write through the filesystem and a write
/// through the CLI — each with the status it exited with written into the transcript, then the
/// transcript carried into Amazon S3 and the statuses read back out of it.
fn script(ordinal: usize) -> String {
    let nonce = format!("probe-{ordinal}");
    format!(
        "printf probe-body > /tmp/{nonce}\n\
         aws s3 ls s3://{BUCKET}/ >> /tmp/{nonce}.log 2>&1; \
         echo EXIT_LS=$? >> /tmp/{nonce}.log\n\
         hadoop fs -ls s3://{BUCKET}/ >> /tmp/{nonce}.log 2>&1; \
         echo EXIT_HLS=$? >> /tmp/{nonce}.log\n\
         hadoop fs -mkdir -p s3://{BUCKET}/{nonce}/emrfs >> /tmp/{nonce}.log 2>&1; \
         echo EXIT_MKDIR=$? >> /tmp/{nonce}.log\n\
         hadoop fs -put /tmp/{nonce} s3://{BUCKET}/{nonce}/emrfs/body >> /tmp/{nonce}.log 2>&1; \
         echo EXIT_EMRFS=$? >> /tmp/{nonce}.log\n\
         aws s3 cp /tmp/{nonce} s3://{BUCKET}/{nonce}/direct/body --region {REGION} \
         >> /tmp/{nonce}.log 2>&1; echo EXIT_DIRECT=$? >> /tmp/{nonce}.log\n\
         aws s3 cp /tmp/{nonce}.log s3://{BUCKET}/{nonce}/debug/transcript.log || true\n\
         grep -q EXIT_EMRFS=0 /tmp/{nonce}.log\n\
         grep -q EXIT_DIRECT=0 /tmp/{nonce}.log\n"
    )
}

/// Poll `ListSteps` until every step of `cluster_id` is terminal.
async fn drained(case: &str, router: &MultiServiceRouter, cluster_id: &str) -> Vec<Value> {
    let started = Instant::now();
    loop {
        let listed = emr_ok(router, "ListSteps", json!({ "ClusterId": cluster_id })).await;
        let steps: Vec<Value> = listed["Steps"].as_array().cloned().unwrap_or_default();
        let states: Vec<String> = steps
            .iter()
            .map(|step| step["Status"]["State"].as_str().unwrap_or_default().to_string())
            .collect();
        if !states.is_empty() && states.iter().all(|state| TERMINAL.contains(&state.as_str())) {
            return steps;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: expected every step to reach a terminal state, got {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every row: the shell step's probes all exit zero, every object it named is really in the
/// store — the transcript included — and the object the cluster's own filesystem wrote reports
/// the encryption that cluster's security configuration selected.
#[tokio::test]
async fn a_shell_step_writes_through_emrfs_and_the_cli_under_the_configured_encryption() {
    let router = emulator();
    let (status, _headers, answered) = s3(&router, "PUT", &format!("/{BUCKET}")).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    // The key the SSE-KMS row's configuration names, created through AWS KMS itself.
    let key = json_ok(&router, "kms", "kms", "TrentService.CreateKey", json!({})).await;
    let key_arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .expect("CreateKey answers the key's ARN")
        .to_string();

    let rows = rows();
    let mut launched: Vec<String> = Vec::new();
    for (ordinal, row) in rows.iter().enumerate() {
        let named = row.mode.map(|mode| {
            let name = format!("configuration-{ordinal}");
            let document = json!({
                "EncryptionConfiguration": {
                    "EnableAtRestEncryption": true,
                    "AtRestEncryptionConfiguration": {
                        "S3EncryptionConfiguration": {
                            "EncryptionMode": mode,
                            "AwsKmsKey": key_arn,
                        }
                    }
                }
            });
            (name, document)
        });
        if let Some((name, document)) = named.as_ref() {
            emr_ok(
                &router,
                "CreateSecurityConfiguration",
                json!({ "Name": name, "SecurityConfiguration": document.to_string() }),
            )
            .await;
        }
        let mut launch = json!({
            "Name": row.case,
            "ReleaseLabel": "emr-6.15.0",
            "JobFlowRole": INSTANCE_PROFILE,
            "ServiceRole": SERVICE_ROLE,
            "Applications": [{ "Name": "Hadoop" }],
            "Steps": [{
                "Name": row.case,
                "ActionOnFailure": "CONTINUE",
                "HadoopJarStep": {
                    "Jar": "command-runner.jar",
                    "Args": ["bash", "-c", script(ordinal)],
                },
            }],
            "Instances": {
                "InstanceCount": 1,
                "MasterInstanceType": "m5.xlarge",
                "KeepJobFlowAliveWhenNoSteps": true,
            },
        });
        if let Some((name, _document)) = named {
            launch["SecurityConfiguration"] = Value::String(name);
        }
        let answered = emr_ok(&router, "RunJobFlow", launch).await;
        launched.push(
            answered["JobFlowId"]
                .as_str()
                .expect("RunJobFlow answers a JobFlowId")
                .to_string(),
        );
    }

    for (ordinal, (row, cluster_id)) in rows.iter().zip(&launched).enumerate() {
        let case = row.case;
        let nonce = format!("probe-{ordinal}");
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        // The transcript is read FIRST, so a step that failed says which probe did.
        let (status, _headers, transcript) = s3(
            &router,
            "GET",
            &format!("/{BUCKET}/{nonce}/debug/transcript.log"),
        )
        .await;
        let transcript = String::from_utf8_lossy(&transcript).to_string();
        assert!(
            (200..300).contains(&status),
            "case {case:?}: the transcript the script uploaded must be in the store, \
             got {status} {transcript}"
        );
        for probe in ["EXIT_LS=0", "EXIT_HLS=0", "EXIT_MKDIR=0", "EXIT_EMRFS=0", "EXIT_DIRECT=0"] {
            assert!(
                transcript.contains(probe),
                "case {case:?}: expected {probe} in the step's transcript, got {transcript:?}"
            );
        }
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: expected the step its command completed, got {step}"
        );
        // Both writes are really in the store, each holding what the script wrote.
        for key in [
            format!("{nonce}/emrfs/body"),
            format!("{nonce}/direct/body"),
        ] {
            let (status, _headers, body) = s3(&router, "GET", &format!("/{BUCKET}/{key}")).await;
            assert!(
                (200..300).contains(&status),
                "case {case:?}: expected {key} in the store, got {status}"
            );
            assert_eq!(
                String::from_utf8_lossy(&body),
                "probe-body",
                "case {case:?}: expected {key} to hold what the script wrote"
            );
        }
        // What the cluster's own filesystem wrote reports the configured encryption.
        let (status, headers, _body) = s3(
            &router,
            "HEAD",
            &format!("/{BUCKET}/{nonce}/emrfs/body"),
        )
        .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: HeadObject on the EMRFS object must be served, got {status}"
        );
        assert_eq!(
            header(&headers, "x-amz-server-side-encryption").as_deref(),
            Some(row.algorithm),
            "case {case:?}: expected the EMRFS write to report {}, got {headers:?}",
            row.algorithm
        );
        let named_key = header(&headers, "x-amz-server-side-encryption-aws-kms-key-id");
        if row.names_the_key {
            assert_eq!(
                named_key.as_deref(),
                Some(key_arn.as_str()),
                "case {case:?}: expected the EMRFS write to name the configured key"
            );
        } else {
            assert_eq!(
                named_key, None,
                "case {case:?}: a write under no key names none, got {named_key:?}"
            );
        }
    }
}
