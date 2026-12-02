// SPDX-License-Identifier: CC0-1.0

//! The CloudFormation-declared estate whose source role is one retrieval call short — the estate
//! this suite is named for — driven with a record that only LOOKS packed.
//!
//! The rule under test: **a Firehose stream reading a Kinesis data stream as its source splits a
//! retrieved record into the user records its producer packed into it only where the record really
//! carries that framing — the magic prefix, a protobuf message, and the MD5 digest OF that message
//! at the end. A record that merely begins with those four bytes is a producer's own bytes, so it
//! is delivered exactly as the source held it, frame-looking head and all; and a stream whose role
//! may not read the records of its source delivers neither, whatever its records look like.**
//!
//! The estate, the template and the deployment are the sibling suite
//! `cfn_firehose_declared_source_grant_decides_the_retrieval`'s, reused rather than restated: that
//! suite owns WHETHER each leg of this estate retrieves (the stack deploys, the permitted leg
//! delivers, the short leg reports `Kinesis.AccessDenied`, and a grant stated in place repairs it).
//! This one asks what a leg that retrieves DELIVERS for a record whose framing does not hold up,
//! over the same deployed estate — the half of the rule that keeps a producer's own bytes intact.
//!
//! The positive half — a record that does carry the framing, delivered as the payloads it packs —
//! is tabled over the forms of record it generalises over by `kpl_aggregated_source_records` in the
//! Firehose crate, which is where the digest the framing ends with can be computed.
//!
//! Nothing here is asserted about how fast the host ran: every wait polls for the CONDITION under
//! a generous deadline, and what must stay empty is re-read at every one of those readings.

use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The estate this suite drives, and the readings that deploy it: ONE declaration of that stack,
// shared with the sibling suite that owns the permission half of the rule.
use crate::cfn_firehose_declared_source_grant_decides_the_retrieval::{
    await_settled, deployed_names, emulator, json_rpc, template, Deployed, Leg, CREATE_COMPLETE,
    LEGS, POLL_INTERVAL, STACK,
};
use crate::cloudformation_metric_stream_exports_to_s3::{cloudformation, send};
use crate::query_wire::{element, elements, outputs_of};

/// How long a delivery, or a stream reporting itself usable, is waited for: far longer than the
/// emulator's own source poll, authorization span and buffer window together.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How long the leg that may not retrieve goes on being re-read once the other has delivered.
const SILENCE_WINDOW: Duration = Duration::from_secs(2);

/// The four bytes the aggregated-record framing begins with, as every producer library writes them
/// and every consumer of such a stream reads them.
const MAGIC: [u8; 4] = [0xF3, 0x89, 0x9A, 0xC2];

/// The record the producer writes to the shared source: the framing's own magic prefix, bytes that
/// read as a protobuf message carrying one payload, and sixteen trailing bytes that are NOT the
/// digest of them — so the framing does not hold up and these are a producer's own bytes.
///
/// Written out byte by byte rather than built by anything under test, so what the emulator reads is
/// the record a producer sent.
fn frame_looking_record() -> Vec<u8> {
    let mut record = MAGIC.to_vec();
    // Field 1 (the partition key table), length-delimited: "pk-0".
    record.extend_from_slice(&[0x0A, 0x04]);
    record.extend_from_slice(b"pk-0");
    // Field 3 (one user record), length-delimited: its key index (field 1) and its payload
    // (field 3).
    record.extend_from_slice(&[0x1A, 0x0E, 0x08, 0x00, 0x1A, 0x0A]);
    record.extend_from_slice(b"|payload|\n");
    // Sixteen bytes where the digest of the message above belongs, which they are not.
    record.extend_from_slice(&[0x5A; 16]);
    record
}

#[tokio::test]
async fn a_deployed_estate_delivers_a_record_that_only_looks_packed_as_it_stands() {
    let router = emulator();

    // ---- The estate, as the sibling suite declares it. ----
    let body = template();
    let (status, answered) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreateStack, got {status} with body {answered}"
    );
    let described = await_settled(&router).await;
    let reported = element(&described, "StackStatus");
    if reported != CREATE_COMPLETE {
        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
        let failures: Vec<String> = elements(&events, "ResourceStatusReason");
        panic!(
            "expected the stack to reach {CREATE_COMPLETE}, got {reported} with resource \
             failures {failures:?}"
        );
    }
    let deployed = deployed_names(&router, &outputs_of(&described)).await;
    for leg in LEGS {
        await_stream_usable(&router, *leg, &deployed).await;
    }

    // ---- ONE record on the shared source, which each deployed stream retrieves for itself — if
    // its role lets it. ----
    let record = frame_looking_record();
    let (status, answered) = json_rpc(
        &router,
        "kinesis",
        "Kinesis_20131202.PutRecord",
        &json!({
            "StreamName": deployed.source_stream,
            "PartitionKey": "pk-frame-looking",
            "Data": ::aws_smithy_types::base64::encode(&record),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the source to accept the record, got {status} with {answered}"
    );

    let permitted = LEGS
        .iter()
        .copied()
        .find(|leg| leg.may_retrieve)
        .expect("one leg's declared role may make the whole read");
    let denied = LEGS
        .iter()
        .copied()
        .find(|leg| !leg.may_retrieve)
        .expect("one leg's declared role is one call short");

    // ---- The leg that may retrieve delivers the record the source held, byte for byte: nothing
    // of it is read as a frame, so nothing of it is split away or left behind. ----
    let held = await_holding(&router, permitted, &deployed, &record).await;
    assert_eq!(
        held,
        record,
        "case {:?}: expected the destination to hold the record the source carried, got {} bytes \
         of {:?}",
        permitted.case,
        held.len(),
        String::from_utf8_lossy(&held)
    );

    // ---- And the leg whose role may not read the records delivers nothing at all, at every
    // reading taken over one more window. ----
    let until = Instant::now() + SILENCE_WINDOW;
    loop {
        let keys = keys_under(&router, denied, &deployed).await;
        assert!(
            keys.is_empty(),
            "case {:?}: a refused retrieval delivers nothing, got {keys:?}",
            denied.case
        );
        if Instant::now() >= until {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll Firehose until it reports `leg`'s deployed stream usable.
async fn await_stream_usable(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let name = &deployed.streams[leg.key];
    loop {
        let (status, body) = json_rpc(
            router,
            "firehose",
            "Firehose_20150804.DescribeDeliveryStream",
            &json!({ "DeliveryStreamName": name }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from DescribeDeliveryStream, got {status} with {body}",
            leg.case
        );
        if body["DeliveryStreamDescription"]["DeliveryStreamStatus"] == json!("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the stream {name} to become usable, got {body}",
            leg.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Wait until `leg`'s prefix holds `expected` between its objects, and answer the bytes of those
/// objects in key order — which is the order the buffers were flushed in.
async fn await_holding(
    router: &MultiServiceRouter,
    leg: Leg,
    deployed: &Deployed,
    expected: &[u8],
) -> Vec<u8> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let held = delivered_bytes(router, leg, deployed).await;
        if held
            .windows(expected.len())
            .any(|window| window == expected)
        {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the retrieved record under {:?} within {DELIVERY_DEADLINE:?}, \
             the destination holds {:?}",
            leg.case,
            leg.prefix(),
            String::from_utf8_lossy(&held)
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The bytes of every object under `leg`'s prefix, in key order.
async fn delivered_bytes(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) -> Vec<u8> {
    let mut held = Vec::new();
    for key in keys_under(router, leg, deployed).await {
        held.extend(object(router, deployed, &key).await);
    }
    held
}

/// Every key the deployed bucket holds under `leg`'s prefix, read through Amazon S3's own
/// `ListObjectsV2`.
async fn keys_under(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) -> Vec<String> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{}?list-type=2&prefix={}", deployed.bucket, leg.prefix()),
        &[],
        Vec::new(),
    )
    .await;
    let text = String::from_utf8_lossy(&body).to_string();
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListObjectsV2 on {} under {:?}, got {status} with {text}",
        deployed.bucket,
        leg.prefix()
    );
    let mut keys = elements(&text, "Key");
    keys.sort();
    keys
}

/// The bytes one delivered object holds, read through `GetObject`.
async fn object(router: &MultiServiceRouter, deployed: &Deployed, key: &str) -> Vec<u8> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{}/{key}", deployed.bucket),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "expected HTTP 200 from GetObject for {key:?}, got {status} with {}",
        String::from_utf8_lossy(&body)
    );
    body
}
