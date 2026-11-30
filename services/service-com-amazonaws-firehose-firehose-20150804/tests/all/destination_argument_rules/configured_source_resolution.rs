// SPDX-License-Identifier: CC0-1.0

//! The SOURCE a `KinesisStreamAsSource` create names, resolved before the stream is registered —
//! driven over the real `awsJson1_1` wire with Firehose, Amazon S3 and Amazon Kinesis Data
//! Streams mounted on one shared engine.
//!
//! The rule under test: a Firehose stream whose `DeliveryStreamType` is `KinesisStreamAsSource`
//! reads every record it ever delivers from the Kinesis data stream its
//! `KinesisStreamSourceConfiguration` names — "the stream and role Amazon Resource Names (ARNs)
//! for a Kinesis data stream used as the source for a Firehose stream" — so Firehose resolves
//! that stream against Kinesis Data Streams while the create is being served, in the Region the
//! `KinesisStreamARN` addresses. A source that service does not hold there is an argument fault
//! of the create: it is refused with `InvalidArgumentException` (HTTP 400) and the sentence
//! Firehose words for a stream it could not find, and nothing is registered under the name the
//! create asked for — rather than a stream that reports healthy and never takes a record. A
//! create naming a stream Kinesis Data Streams does hold is accepted and reports that source
//! back.
//!
//! No case here waits for a fixed time: the source stream and the Firehose stream are each
//! polled until they report `ACTIVE`.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{at, error_code, error_message, REGION, ROLE_ARN};
use crate::destination_delivery::Emulator;
use crate::kinesis_source_ingestion::{await_source_active, create_source_stream};
use crate::parquet_serializer_parameters::await_active;

/// The error code this operation's own argument faults carry.
const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// The error code a read of a stream this account does not hold carries.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The bucket every stream of this suite delivers to.
const BUCKET: &str = "configured-source-bucket";

/// The source stream this suite creates for real.
const HELD_SOURCE: &str = "configured-source-held";

/// The account every ARN of this suite names, which is the account the emulator serves.
const ACCOUNT: &str = "000000000000";

/// Firehose's sentence for a source stream it could not find: fixed text whose variable parts
/// are the stream NAME the request's ARN addressed and the account the lookup was scoped to.
fn absent_source(stream_name: &str) -> String {
    format!("Stream {stream_name} under account {ACCOUNT} not found.")
}

/// A Kinesis data stream ARN naming `name` in `region`, the form `KinesisStreamARN`'s own
/// modelled pattern requires (`smithy_query(query="shape", shape="KinesisStreamARN")`).
fn source_arn(region: &str, name: &str) -> String {
    format!("arn:aws:kinesis:{region}:{ACCOUNT}:stream/{name}")
}

/// The destination every stream of this suite is created with.
fn destination() -> Value {
    json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
        "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
    })
}

/// One `KinesisStreamAsSource` create: the source ARN it names, and whether Kinesis Data Streams
/// holds that stream where the ARN addresses it.
struct SourceRow {
    case: &'static str,
    /// The `KinesisStreamARN` the source configuration carries.
    arn: String,
    /// Whether the create must be refused for the source it named.
    refused: bool,
    /// The stream NAME the refusal states, for a row that is refused.
    named: &'static str,
}

/// The create cases.
///
/// The rows differ along what the rule generalises over: whether the source stream exists at all,
/// WHICH Region the ARN addresses it in (the one serving the call and two others, where no such
/// stream is held), and how the name itself differs from a held one (a name never created, and a
/// held name with a suffix).
fn source_rows() -> Vec<SourceRow> {
    vec![
        SourceRow {
            case: "the source stream this account holds in the Region serving the call",
            arn: source_arn(REGION, HELD_SOURCE),
            refused: false,
            named: HELD_SOURCE,
        },
        SourceRow {
            case: "a source stream nothing ever created",
            arn: source_arn(REGION, "configured-source-absent"),
            refused: true,
            named: "configured-source-absent",
        },
        SourceRow {
            case: "the held name with a suffix, which is another stream",
            arn: source_arn(REGION, "configured-source-held-2"),
            refused: true,
            named: "configured-source-held-2",
        },
        SourceRow {
            case: "the held name addressed in us-east-1",
            arn: source_arn("us-east-1", HELD_SOURCE),
            refused: true,
            named: HELD_SOURCE,
        },
        SourceRow {
            case: "the held name addressed in eu-west-1",
            arn: source_arn("eu-west-1", HELD_SOURCE),
            refused: true,
            named: HELD_SOURCE,
        },
    ]
}

/// RULE: a `KinesisStreamAsSource` create resolves the Kinesis data stream its source
/// configuration names against Kinesis Data Streams, in the Region that ARN addresses, before
/// anything is registered — a source that service does not hold there is refused with
/// `InvalidArgumentException` and the not-found sentence naming that stream, and leaves no
/// Firehose stream behind; a source it does hold is accepted and reported back.
#[tokio::test]
async fn a_source_fed_create_resolves_its_kinesis_stream_before_registering_anything() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;
    create_source_stream(&emulator, HELD_SOURCE, 1).await;

    for (index, row) in source_rows().into_iter().enumerate() {
        let stream = format!("configured-source-{index}");
        let (status, answered) = emulator
            .firehose(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": stream,
                    "DeliveryStreamType": "KinesisStreamAsSource",
                    "KinesisStreamSourceConfiguration": {
                        "KinesisStreamARN": row.arn,
                        "RoleARN": ROLE_ARN,
                    },
                    "ExtendedS3DestinationConfiguration": destination(),
                }),
            )
            .await;

        if !row.refused {
            assert_eq!(
                status, 200,
                "case {:?}: expected the create to be accepted, got {status} with {answered:?}",
                row.case
            );
            await_active(&emulator, row.case, &stream).await;
            let described = emulator
                .firehose_ok(
                    "DescribeDeliveryStream",
                    json!({ "DeliveryStreamName": stream }),
                )
                .await;
            let reported = at(
                &described,
                "DeliveryStreamDescription/Source/KinesisStreamSourceDescription/KinesisStreamARN",
            )
            .clone();
            assert_eq!(
                reported,
                json!(row.arn),
                "case {:?}: expected the source {:?} to be reported, got {reported:?}",
                row.case,
                row.arn
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {:?}: expected the create to be refused, got {status} with {answered:?}",
            row.case
        );
        let code = error_code(&answered);
        assert_eq!(
            code, INVALID_ARGUMENT,
            "case {:?}: expected {INVALID_ARGUMENT}, got {code:?} with {answered:?}",
            row.case
        );
        let message = error_message(&answered);
        let want = absent_source(row.named);
        assert_eq!(
            message, want,
            "case {:?}: expected {want:?}, got {message:?}",
            row.case
        );

        // A refused create registers nothing under the name it asked for.
        let (status, read) = emulator
            .firehose(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the refused create must leave no stream behind, got {status} with \
             {read:?}",
            row.case
        );
        let code = error_code(&read);
        assert_eq!(
            code, NOT_FOUND,
            "case {:?}: expected {NOT_FOUND} for the refused name, got {code:?} with {read:?}",
            row.case
        );
    }
}

/// RULE (the same resolution, over a source whose creation the client chained): a create naming a
/// source Kinesis Data Streams already holds is accepted whatever lifecycle status that source is
/// in — the stream exists, so the read Firehose makes at this call resolves it — while a name
/// that service holds nothing under is refused.
#[tokio::test]
async fn a_source_still_being_created_is_a_source_the_create_resolves() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Created and NOT waited for: what a client chaining its creates does.
    let chained = "configured-source-chained";
    emulator
        .json_rpc(
            "kinesis",
            "Kinesis_20131202",
            "CreateStream",
            json!({ "StreamName": chained, "ShardCount": 1 }),
        )
        .await;

    let stream = "configured-source-chained-stream";
    let (status, answered) = emulator
        .firehose(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": stream,
                "DeliveryStreamType": "KinesisStreamAsSource",
                "KinesisStreamSourceConfiguration": {
                    "KinesisStreamARN": source_arn(REGION, chained),
                    "RoleARN": ROLE_ARN,
                },
                "ExtendedS3DestinationConfiguration": destination(),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "a chained create names a source that exists, got {status} with {answered:?}"
    );
    await_source_active(&emulator, "the chained source", chained).await;
    await_active(&emulator, "the chained stream", stream).await;

    // And the name of a stream that was never created is refused, in the same emulator.
    let absent = "configured-source-never";
    let (status, refused) = emulator
        .firehose(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": "configured-source-never-stream",
                "DeliveryStreamType": "KinesisStreamAsSource",
                "KinesisStreamSourceConfiguration": {
                    "KinesisStreamARN": source_arn(REGION, absent),
                    "RoleARN": ROLE_ARN,
                },
                "ExtendedS3DestinationConfiguration": destination(),
            }),
        )
        .await;
    assert_eq!(
        status, 400,
        "a source nothing created must be refused, got {status} with {refused:?}"
    );
    let message = error_message(&refused);
    let want = absent_source(absent);
    assert_eq!(message, want, "expected {want:?}, got {message:?}");
}
