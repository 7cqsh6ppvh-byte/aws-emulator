// SPDX-License-Identifier: CC0-1.0

//! TWO endpoints deployed together over ONE capture destination bucket, which is how the
//! capture-delivery boundary is OBSERVED: the deployment whose execution role may write the
//! destination delivers, the one whose role may not delivers nothing, and the difference is
//! visible side by side at the same instant.
//!
//! The rule under test: an endpoint whose deployment carries a `DataCaptureConfig` settles to
//! `InService` whatever its execution role may write — capture permissions do not gate hosting —
//! answers every invocation with HTTP 200, and writes the exchange it served under
//! `DestinationS3Uri` exactly when IAM allows that role `s3:PutObject` on the object the write
//! addresses. So a destination bucket shared by two deployments holds one capture object per
//! invocation under the granted deployment's destination and NOTHING anywhere else, each record
//! pairing the request with the very answer that invocation was served.
//!
//! What this suite asks that [`crate::sagemaker_capture_delivery_authorization`] (the same rule,
//! one deployment per row) does not:
//!
//! * both endpoints are created BACK TO BACK and only then polled, so the lifecycle a client
//!   waiting on `DescribeEndpoint` walks is pinned for a fleet of more than one, and the active
//!   capture configuration is read back off each endpoint;
//! * the execution roles carry ONLY the read of the one artifact object and the two logging
//!   actions beside the row's own write grant — no `s3:ListBucket`, no bucket-wide grant — so
//!   the delivery decision is shown to rest on the write grant alone;
//! * the destination bucket is listed WHOLE after the invocations, so a delivery that leaked
//!   into the other deployment's destination, or anywhere else in the bucket, fails the case.
//!
//! Only a cross-service suite can ask this: the flow spans four services over ONE engine exactly
//! as `core/router/src/lib.rs` mounts them — IAM for the execution roles whose grants decide the
//! delivery, Amazon S3 for the artifact bucket and the separate capture bucket, the SageMaker
//! control plane to deploy, and the SageMaker runtime to invoke. The emulator, the artifact, the
//! role, the deployment and the Amazon S3 request builders are that sibling suite's rather than a
//! second copy of them.
//!
//! The rows differ along what the rule generalises over: which of the two deployments carries
//! the write grant (so nothing rests on the order they were created in), how many invocations
//! each endpoint serves and what they carry, the resource the grant names (the whole destination
//! prefix or only the granted deployment's own label), and the labels the two destinations are
//! laid out under.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::sagemaker_capture_delivery_authorization::{
    allow, artifact, artifact_read_grant, create_deployment, given_bucket, given_bytes,
    given_role_carrying, keys_under, object_text, ARTIFACT_BUCKET, ARTIFACT_KEY, CAPTURE_BUCKET,
    CAPTURE_PREFIX, VARIANT,
};
use crate::sagemaker_endpoint_serves_a_trained_model::{emulator, invoke, settled};

/// Hold an execution role carrying the read of the artifact object, the two logging actions a
/// deployment writes its container logs with, and `grant` when the row grants a write.
///
/// Deliberately NO `s3:ListBucket` and no bucket-wide grant: the recorded execution roles carry
/// neither, so a delivery that needed one would fail every case here.
async fn given_role(router: &MultiServiceRouter, name: &str, grant: Option<Value>) -> String {
    let mut statements = vec![
        artifact_read_grant(),
        allow("logs:CreateLogStream", "*".to_string()),
        allow("logs:PutLogEvents", "*".to_string()),
    ];
    statements.extend(grant);
    given_role_carrying(router, name, statements).await
}

/// Wait until `endpoint` reports `InService` and assert the capture configuration it was
/// deployed with is the one `DescribeEndpoint` reports as active.
async fn in_service_with_capture(
    router: &MultiServiceRouter,
    case: &str,
    endpoint: &str,
    destination: &str,
) {
    let described = settled(
        router,
        case,
        "DescribeEndpoint",
        &json!({ "EndpointName": endpoint }),
        "EndpointStatus",
        "InService",
    )
    .await;
    // `DataCaptureConfigSummary` is "the currently active data capture configuration used by
    // your Endpoint", so the deployment's own configuration is what it reports back.
    let summary = &described["DataCaptureConfig"];
    assert_eq!(
        summary["EnableCapture"].as_bool(),
        Some(true),
        "case {case:?}: {endpoint} must report its capture configuration active, got {described}"
    );
    assert_eq!(
        summary["CaptureStatus"].as_str(),
        Some("Started"),
        "case {case:?}: {endpoint} must report capture started, got {described}"
    );
    assert_eq!(
        summary["CurrentSamplingPercentage"].as_i64(),
        Some(100),
        "case {case:?}: {endpoint} must report the sampled share, got {described}"
    );
    assert_eq!(
        summary["DestinationS3Uri"].as_str(),
        Some(destination),
        "case {case:?}: {endpoint} must report the destination it captures to, got {described}"
    );
}

/// One row: which deployment carries the write grant, what its endpoints are invoked with, how
/// the grant is scoped and the labels the two destinations are laid out under.
struct Row {
    case: &'static str,
    /// Whether the deployment carrying the write grant is the one created FIRST.
    granted_first: bool,
    /// The payloads every endpoint of the row is invoked with, in order.
    payloads: &'static [&'static str],
    /// Whether the grant names the whole destination prefix, rather than only the granted
    /// deployment's own label under it.
    grant_whole_prefix: bool,
    /// The labels the granted and the ungranted destinations are laid out under.
    labels: (&'static str, &'static str),
}

/// The table. The rows differ along which deployment carries the grant, how many invocations
/// each endpoint serves and what they carry, how narrowly the grant is scoped, and the labels
/// the destinations are laid out under.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the granted deployment created first, one invocation each",
            granted_first: true,
            payloads: &["0.5,0.5,0.5\n"],
            grant_whole_prefix: true,
            labels: ("withwrite", "nowrite"),
        },
        Row {
            case: "the granted deployment created second, three invocations each",
            granted_first: false,
            payloads: &["0.5,0.5,0.5\n", "7.5,1.25,0.5\n", "-3,4,5\n"],
            grant_whole_prefix: true,
            labels: ("withwrite", "nowrite"),
        },
        Row {
            case: "a grant scoped to the granted deployment's own destination",
            granted_first: true,
            payloads: &["2,2,2\n", "0,0,0\n"],
            grant_whole_prefix: false,
            labels: ("granted", "withheld"),
        },
    ]
}

/// RULE: two endpoints deployed together over one capture destination bucket both settle to
/// `InService` and both answer HTTP 200, and the capture objects the bucket holds afterwards are
/// exactly one per invocation under the destination of the deployment whose execution role is
/// allowed `s3:PutObject` there, each pairing the request with the answer it was served — the
/// other deployment's destination, and the rest of the bucket, stay empty.
#[tokio::test]
async fn capture_delivery_separates_two_deployments_sharing_one_destination_bucket() {
    for row in rows() {
        let case = row.case;
        let (granted_label, denied_label) = row.labels;
        let router = emulator();
        given_bucket(&router, ARTIFACT_BUCKET).await;
        given_bucket(&router, CAPTURE_BUCKET).await;
        given_bytes(&router, ARTIFACT_BUCKET, ARTIFACT_KEY, &artifact()).await;

        let granted_destination = format!("s3://{CAPTURE_BUCKET}/{CAPTURE_PREFIX}/{granted_label}");
        let denied_destination = format!("s3://{CAPTURE_BUCKET}/{CAPTURE_PREFIX}/{denied_label}");
        // The ONE statement that separates the two roles: the write of the capture objects,
        // named either over the whole destination prefix or over this deployment's own
        // destination alone.
        let written = match row.grant_whole_prefix {
            true => format!("arn:aws:s3:::{CAPTURE_BUCKET}/{CAPTURE_PREFIX}/*"),
            false => format!("arn:aws:s3:::{CAPTURE_BUCKET}/{CAPTURE_PREFIX}/{granted_label}/*"),
        };
        let granted_role = given_role(
            &router,
            &format!("paired-role-{granted_label}"),
            Some(allow("s3:PutObject", written)),
        )
        .await;
        let denied_role = given_role(&router, &format!("paired-role-{denied_label}"), None).await;

        // Both deployments are created BEFORE either is polled, so the pair comes up together.
        let granted = (granted_label, granted_role, granted_destination);
        let denied = (denied_label, denied_role, denied_destination);
        let order = match row.granted_first {
            true => [granted, denied],
            false => [denied, granted],
        };
        let mut created: Vec<(&str, String, String)> = Vec::new();
        for (label, role_arn, destination) in order {
            let endpoint = format!("paired-capture-{label}");
            create_deployment(
                &router,
                &format!("paired-model-{label}"),
                &endpoint,
                &role_arn,
                &destination,
            )
            .await;
            created.push((label, endpoint, destination));
        }

        // Capture permissions do not gate hosting: every endpoint of the pair settles, whatever
        // its role may write, and reports the capture configuration it was deployed with.
        for (_, endpoint, destination) in &created {
            in_service_with_capture(&router, case, endpoint, destination).await;
        }

        // The inference is what the operation answers and the capture write is not: the same
        // payload is answered identically on both sides of the boundary. The answers are kept
        // per payload, because a capture record has to carry the very answer its invocation was
        // served.
        let mut served: BTreeMap<&str, String> = BTreeMap::new();
        for payload in row.payloads {
            let mut answered: Vec<String> = Vec::new();
            for (label, endpoint, _) in &created {
                let answer = invoke(
                    &router,
                    endpoint,
                    &[("content-type", "text/csv")],
                    payload.as_bytes(),
                )
                .await;
                assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: {label} must serve {payload:?} whatever its role may write, \
                     got {} {}",
                    answer.status,
                    answer.text()
                );
                answered.push(answer.text());
            }
            assert!(
                answered.windows(2).all(|pair| pair[0] == pair[1]),
                "case {case:?}: {payload:?} must be answered the same on both deployments, got \
                 {answered:?}"
            );
            served.insert(payload, answered.remove(0));
        }

        // One capture object per invocation under the granted destination, each laid out under
        // the endpoint and the variant that served it, each pairing the request with the answer
        // that invocation was served.
        let granted_endpoint = created
            .iter()
            .find(|(label, _, _)| *label == granted_label)
            .map(|(_, endpoint, _)| endpoint.clone())
            .unwrap_or_else(|| panic!("case {case:?}: the granted deployment must be in the pair"));
        let granted_prefix = format!("{CAPTURE_PREFIX}/{granted_label}/");
        let delivered = keys_under(&router, CAPTURE_BUCKET, &granted_prefix).await;
        assert_eq!(
            delivered.len(),
            row.payloads.len(),
            "case {case:?}: every served invocation is one capture object under \
             {granted_prefix:?}, got {delivered:?}"
        );
        let mut captured: Vec<String> = Vec::new();
        for key in &delivered {
            assert!(
                key.starts_with(&format!("{granted_prefix}{granted_endpoint}/{VARIANT}/")),
                "case {case:?}: a capture object is laid out under the endpoint and the variant \
                 that served it, got {key:?}"
            );
            let text = object_text(&router, CAPTURE_BUCKET, key).await;
            let record: Value = text
                .lines()
                .next()
                .and_then(|line| serde_json::from_str(line).ok())
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {key:?} holds no capture record, got {text:?}")
                });
            let input = record
                .pointer("/captureData/endpointInput/data")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {key:?} records no request half, got {record}")
                });
            let expected = served.get(input).unwrap_or_else(|| {
                panic!("case {case:?}: {key:?} records a request nothing sent: {input:?}")
            });
            assert_eq!(
                record
                    .pointer("/captureData/endpointOutput/data")
                    .and_then(Value::as_str),
                Some(expected.as_str()),
                "case {case:?}: {key:?} must pair {input:?} with the answer that invocation was \
                 served, got {record}"
            );
            captured.push(input.to_string());
        }
        for payload in row.payloads {
            assert!(
                captured.iter().any(|input| input == payload),
                "case {case:?}: the exchange {payload:?} must be one of the records delivered, \
                 got {captured:?}"
            );
        }

        // The other deployment's destination stays empty, and so does the rest of the bucket:
        // the objects the bucket holds are exactly the ones delivered above.
        let withheld_prefix = format!("{CAPTURE_PREFIX}/{denied_label}/");
        let leaked = keys_under(&router, CAPTURE_BUCKET, &withheld_prefix).await;
        assert!(
            leaked.is_empty(),
            "case {case:?}: a deployment whose role may not write the destination delivers \
             nothing under {withheld_prefix:?}, got {leaked:?}"
        );
        let whole_bucket = keys_under(&router, CAPTURE_BUCKET, "").await;
        assert_eq!(
            whole_bucket, delivered,
            "case {case:?}: the destination bucket holds only the granted deployment's capture \
             objects, got {whole_bucket:?} against {delivered:?}"
        );
    }
}
