// SPDX-License-Identifier: CC0-1.0

//! The announcement of a finished Amazon ECR image scan reaches a consumer that is ALREADY
//! WAITING on the rule's target queue when it is delivered — through the whole emulator.
//!
//! The RULE under test: **an announcement EventBridge delivers to a rule's Amazon SQS target
//! becomes a message of that queue like any other, so the wait a consumer's `ReceiveMessage`
//! is making when the delivery happens is ended BY that delivery — "the duration (in seconds)
//! for which the call waits for a message to arrive in the queue before returning. If a
//! message is available, the call returns sooner than `WaitTimeSeconds`"
//! (`ReceiveMessageRequest$WaitTimeSeconds`) — and a consumer that makes no wait at all is
//! handed the same announcement by a later call.**
//!
//! Three services have to agree for that to hold (Amazon ECR scans the pushed image and
//! publishes the finished run, EventBridge routes it to the rule's target, Amazon SQS holds it
//! and hands it to whoever is waiting), so this suite lives here. The siblings
//! [`super::ecr_scan_on_push_event_reaches_its_queue_target`] and
//! [`super::ecr_scan_on_push_event_reaches_a_rule_scoped_queue_target`] pin the announcement
//! member for member, over the raw layer-upload push and over the forms the queue's grant
//! takes; what only this suite reaches is the LONG POLL — the way a client that reacts to
//! image scanning through EventBridge actually watches the queue, waiting on a call that was
//! made before the scan it is waiting for had finished.
//!
//! The rows differ along what the rule generalises over: how the consumer asks for the
//! announcement — with no wait, with the shortest wait, with the longest wait a receive may
//! name, and with the wait carried by the queue itself rather than by the call.
//!
//! Nothing here sleeps for a delivery and nothing asserts on how long anything took: every
//! read is a poll of the queue, and the one span a row depends on is the wait it is testing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecr_scan_on_push_event_reaches_its_queue_target::{
    ecr, events, member, queue, router, sqs, target, DEFAULT_BUS, DELIVERY_DEADLINE,
    POLL_INTERVAL, REGION, SOURCE,
};

/// The `detail-type` Amazon ECR announces a finished image scan under, spelled out here rather
/// than imported from the service crate, so a wrong constant in the implementation cannot make
/// this suite pass.
const IMAGE_SCAN: &str = "ECR Image Scan";

/// The terminal `ScanStatus` a basic scan ends in when it could not examine the image: an
/// image whose only layer is no archive to read a package database out of is one basic
/// scanning does not support.
const FAILED: &str = "FAILED";

/// The media types a Docker image manifest V2 schema 2 and the blobs it references declare.
const MANIFEST_MEDIA_TYPE: &str = "application/vnd.docker.distribution.manifest.v2+json";
const CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";
const LAYER_MEDIA_TYPE: &str = "application/vnd.docker.image.rootfs.diff.tar.gzip";

/// The longest wait a receive may name, and the queue attribute carrying the same meaning:
/// "valid values: an integer from 0 to 20 (seconds). Default: 0"
/// (`ReceiveMessageWaitTimeSeconds`, the `QueueAttributeName` of the queue's own wait).
const LONGEST_WAIT: i64 = 20;

/// How a row's consumer asks for the announcement.
struct Row<'a> {
    /// What the row is about.
    case: &'a str,
    /// The `WaitTimeSeconds` the consumer's own call names, or `None` where it names none and
    /// the queue's attribute decides the wait.
    wait: Option<i64>,
    /// The `ReceiveMessageWaitTimeSeconds` the row puts on the queue, when it sets one.
    queue_wait: Option<i64>,
    /// Whether the wait in force is the longest one there is, so the announcement has to be
    /// handed to the consumer ON the call that was already waiting when it was delivered.
    waits_for_it: bool,
}

/// Every envelope one `ReceiveMessage` hands over, asked exactly as a watching client asks:
/// the whole visible batch, under the wait `seconds` names (none, where the queue's own
/// attribute decides it).
async fn receive(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    seconds: Option<i64>,
) -> Vec<Value> {
    let mut body = json!({"QueueUrl": url, "MaxNumberOfMessages": 10});
    if let Some(seconds) = seconds {
        body["WaitTimeSeconds"] = json!(seconds);
    }
    let received = sqs(router, case, "ReceiveMessage", &body).await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let raw = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str::<Value>(raw).unwrap_or(Value::Null)
        })
        .collect()
}

/// Whether `arrived` holds an announcement naming the image `digest`.
fn names(arrived: &[Value], digest: &str) -> bool {
    arrived
        .iter()
        .any(|envelope| envelope.pointer("/detail/image-digest") == Some(&json!(digest)))
}

/// Keep receiving off the queue at `url` until an announcement naming `digest` has arrived or
/// [`DELIVERY_DEADLINE`] passes — a GENEROUS ceiling, not an expectation.
async fn collect_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    seconds: Option<i64>,
    digest: &str,
) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + DELIVERY_DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(receive(router, case, url, seconds).await);
        if names(&arrived, digest) || tokio::time::Instant::now() >= deadline {
            return arrived;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The content digest of `content`: the `sha256:<hex>` form a registry addresses a blob by,
/// computed here independently of the emulator's own helper.
fn content_digest(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(content)))
}

/// `len` bytes that depend only on `len` and `marker`: content spread over the whole byte
/// range, as a compressed layer's bytes are, and no archive any scanner can read.
fn blob_bytes(marker: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| u8::try_from((index * 31 + usize::from(marker) * 7 + 13) % 256).unwrap_or(0))
        .collect()
}

/// Register one blob in `repository` through the sequence a registry client uses, and answer
/// the digest the registry stored it under.
async fn register_blob(
    router: &MultiServiceRouter,
    case: &str,
    repository: &str,
    bytes: &[u8],
) -> String {
    let opened = ecr(
        router,
        case,
        "InitiateLayerUpload",
        &json!({"repositoryName": repository}),
    )
    .await;
    let upload_id = member(case, &opened, "/uploadId");
    let last = i64::try_from(bytes.len()).expect("a test blob fits in an i64") - 1;
    ecr(
        router,
        case,
        "UploadLayerPart",
        &json!({
            "repositoryName": repository,
            "uploadId": &upload_id,
            "partFirstByte": 0,
            "partLastByte": last,
            "layerPartBlob": aws_smithy_types::base64::encode(bytes),
        }),
    )
    .await;
    let digest = content_digest(bytes);
    let completed = ecr(
        router,
        case,
        "CompleteLayerUpload",
        &json!({
            "repositoryName": repository,
            "uploadId": &upload_id,
            "layerDigests": [&digest],
        }),
    )
    .await;
    assert_eq!(
        completed["layerDigest"].as_str(),
        Some(digest.as_str()),
        "case {case:?}: the completed upload must register the blob under the digest of its own \
         bytes ({digest}), got {completed}"
    );
    digest
}

/// Push a single-layer image into `repository` through the raw layer-upload sequence, and
/// answer the digest the registry stored its manifest under.
///
/// `marker` makes one row's image differ from another's, so every push is a distinct image
/// with a scan of its own.
async fn push_layered_image(
    router: &MultiServiceRouter,
    case: &str,
    repository: &str,
    marker: u8,
    tag: &str,
) -> String {
    let config = blob_bytes(marker, 96);
    let layer = blob_bytes(marker.wrapping_add(101), 512);
    let config_digest = register_blob(router, case, repository, &config).await;
    let layer_digest = register_blob(router, case, repository, &layer).await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": MANIFEST_MEDIA_TYPE,
        "config": {
            "mediaType": CONFIG_MEDIA_TYPE,
            "digest": &config_digest,
            "size": config.len(),
        },
        "layers": [{
            "mediaType": LAYER_MEDIA_TYPE,
            "digest": &layer_digest,
            "size": layer.len(),
        }],
    })
    .to_string();
    let pushed = ecr(
        router,
        case,
        "PutImage",
        &json!({
            "repositoryName": repository,
            "imageManifest": &manifest,
            "imageManifestMediaType": MANIFEST_MEDIA_TYPE,
            "imageTag": tag,
        }),
    )
    .await;
    member(case, &pushed, "/image/imageId/imageDigest")
}

/// An ENABLED rule on the default bus matching the finished scans of `repository`.
async fn rule(router: &MultiServiceRouter, case: &str, name: &str, repository: &str) {
    events(
        router,
        case,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [IMAGE_SCAN],
                "detail": {"repository-name": [repository]},
            })
            .to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
}

/// The one envelope of `arrived` naming the image `digest`, or a panic naming the case.
fn announcement<'a>(case: &str, arrived: &'a [Value], digest: &str) -> &'a Value {
    arrived
        .iter()
        .find(|envelope| envelope.pointer("/detail/image-digest") == Some(&json!(digest)))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an {IMAGE_SCAN:?} announcement naming the pushed image \
                 {digest}, got {arrived:?}"
            )
        })
}

/// Drive one row: a repository scanned on push, a queue granted to EventBridge and wired to a
/// rule that matches the repository's finished scans, a consumer that starts asking for the
/// announcement BEFORE the push that earns it, and the push.
async fn drive(router: &MultiServiceRouter, row: &Row<'_>, index: usize) {
    let case = row.case;
    let name = format!("ecr-scan-waiting-{index}");

    ecr(
        router,
        case,
        "CreateRepository",
        &json!({
            "repositoryName": &name,
            "imageScanningConfiguration": {"scanOnPush": true},
        }),
    )
    .await;
    let (url, arn) = queue(router, case, &name).await;
    if let Some(seconds) = row.queue_wait {
        sqs(
            router,
            case,
            "SetQueueAttributes",
            &json!({
                "QueueUrl": &url,
                "Attributes": {"ReceiveMessageWaitTimeSeconds": seconds.to_string()},
            }),
        )
        .await;
    }
    rule(router, case, &name, &name).await;
    target(router, case, &name, &arn).await;

    // The consumer asks FIRST and the push is made while it is asking: the receive below is
    // dispatched before the push starts, so the announcement the push earns is delivered into
    // the queue while that call is the one waiting for it.
    let (waiting_call, digest) = tokio::join!(
        receive(router, case, &url, row.wait),
        push_layered_image(router, case, &name, u8::try_from(index).unwrap_or(0), "v1"),
    );

    let mut arrived = waiting_call;
    let handed_to_the_waiting_call = names(&arrived, &digest);
    if row.waits_for_it {
        assert!(
            handed_to_the_waiting_call,
            "case {case:?}: the announcement of the scan of {digest} must be handed to the \
             consumer whose call was already waiting for it, got {arrived:?}"
        );
    }
    if !handed_to_the_waiting_call {
        arrived.extend(collect_until(router, case, &url, row.wait, &digest).await);
    }
    let envelope = announcement(case, &arrived, &digest);

    // What the run the push started reads back as, which is what the announcement reports.
    let read = ecr(
        router,
        case,
        "DescribeImageScanFindings",
        &json!({"repositoryName": &name, "imageId": {"imageDigest": &digest}}),
    )
    .await;
    let reported_status = member(case, &read, "/imageScanStatus/status");
    assert_eq!(
        reported_status, FAILED,
        "case {case:?}: a basic scan of a single-layer image that is no filesystem it can read \
         ends {FAILED}, got {read}"
    );
    let expected_arn = format!(
        "arn:aws:ecr:{REGION}:{}:repository/{name}",
        engine::EMULATOR_ACCOUNT_ID
    );
    for (pointer, expected) in [
        ("/source", json!(SOURCE)),
        ("/detail-type", json!(IMAGE_SCAN)),
        ("/region", json!(REGION)),
        ("/resources", json!([expected_arn])),
        ("/detail/repository-name", json!(name)),
        ("/detail/image-digest", json!(digest)),
        ("/detail/scan-status", json!(reported_status)),
    ] {
        let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} of the announcement to be {expected}, got \
             {actual} in {envelope}"
        );
    }
}

/// RULE: however the consumer asks — with no wait, with the shortest wait, with the longest
/// wait a receive may name, or with the wait the queue itself carries — the announcement of
/// the finished scan reaches it, and a call that is already waiting when the delivery happens
/// is the call that is handed it.
#[tokio::test]
async fn a_finished_scans_announcement_reaches_the_consumer_waiting_for_it() {
    let router = router();
    let rows = [
        Row {
            case: "a consumer that makes no wait at all",
            wait: None,
            queue_wait: None,
            waits_for_it: false,
        },
        Row {
            case: "a consumer naming the shortest wait there is",
            wait: Some(0),
            queue_wait: None,
            waits_for_it: false,
        },
        Row {
            case: "a consumer naming the longest wait a receive may make",
            wait: Some(LONGEST_WAIT),
            queue_wait: None,
            waits_for_it: true,
        },
        Row {
            case: "a consumer whose QUEUE carries the longest wait, its call naming none",
            wait: None,
            queue_wait: Some(LONGEST_WAIT),
            waits_for_it: true,
        },
    ];
    for (index, row) in rows.iter().enumerate() {
        drive(&router, row, index).await;
    }
}

/// The negative half, on a WAITING consumer: a rule that holds no target delivers nowhere, so
/// a consumer waiting on a queue no rule targets is handed nothing — read at the instant a
/// rule that IS targeted has already been given the same announcement, rather than after a
/// span of the clock.
#[tokio::test]
async fn a_waiting_consumer_of_an_untargeted_rules_queue_is_handed_nothing() {
    let case = "a rule that holds no target, and a rule that holds one";
    let router = router();
    let repository = "ecr-scan-waiting-untargeted";

    ecr(
        &router,
        case,
        "CreateRepository",
        &json!({
            "repositoryName": repository,
            "imageScanningConfiguration": {"scanOnPush": true},
        }),
    )
    .await;
    // Two queues on the same repository's finished scans: one whose rule is targeted from the
    // start, and one whose rule is never given a target at all.
    let (probe_url, probe_arn) = queue(&router, case, "ecr-scan-waiting-probe").await;
    let (silent_url, _silent_arn) = queue(&router, case, "ecr-scan-waiting-silent").await;
    rule(&router, case, "ecr-scan-waiting-probe", repository).await;
    target(&router, case, "ecr-scan-waiting-probe", &probe_arn).await;
    rule(&router, case, "ecr-scan-waiting-silent", repository).await;

    let digest = push_layered_image(&router, case, repository, 240, "v1").await;
    let probed = collect_until(&router, case, &probe_url, Some(LONGEST_WAIT), &digest).await;
    announcement(case, &probed, &digest);

    // The announcement has been published and routed, so at this instant the queue of the
    // rule that holds no target has nothing for a consumer, however long that consumer waits.
    let silent = receive(&router, case, &silent_url, Some(1)).await;
    assert!(
        silent.is_empty(),
        "case {case:?}: a rule that holds no target must deliver nowhere, yet a consumer of its \
         queue was handed {silent:?}"
    );
}
