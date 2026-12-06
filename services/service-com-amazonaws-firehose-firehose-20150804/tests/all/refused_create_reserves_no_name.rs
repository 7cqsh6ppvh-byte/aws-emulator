// SPDX-License-Identifier: CC0-1.0

//! WHAT a `CreateDeliveryStream` refused at the request boundary leaves behind, over the
//! real `awsJson1_1` wire.
//!
//! The rule asserted here: a create refused for a value outside an enumerated type registers
//! NOTHING and reserves nothing — the refusal states that type's whole accepted set, the name
//! the request addressed is still unknown to every control-plane read, and an otherwise
//! identical create of that same name carrying a value the type DOES accept is admitted,
//! settles `ACTIVE` and reports the configured value back. The accepted set is the service's
//! own, which for `CompressionFormat` is the published snapshot's values plus the one the
//! model overlay beside it adds (`smithy-model/local-additions.json`), so the value the
//! snapshot lacks is both listed in the refusal and taken on the retry.
//!
//! The rows differ along what the rule generalises over: WHICH member carried the value
//! outside the type (the extended Amazon S3 destination, the deprecated one, a nested backup
//! configuration, the Amazon S3 configuration backing a Splunk destination), HOW the refused
//! value is spelled (a format the service does not take, an accepted value miscased, one with
//! a trailing space, the empty string, a value of no modelled type), and WHICH accepted value
//! the retry of that same name carries — every value of the service's set in turn, so a set
//! that gained or lost a value cannot leave a row uncovered.
//!
//! The sibling suites pin the other halves of this: `admitted_compression_formats` that every
//! accepted value is configurable at every member that carries one, and
//! `enum_value_set_order_across_types` the ORDER the set is listed in, type by type. What is
//! new here is the pairing — the refusal, the absence it leaves in the register, and the
//! retry of the SAME name — which is the sequence a client that discovers the accepted values
//! from the refusal performs.
//!
//! The harness (`Emulator`, `at`, `error_code`, `error_message`) is the lifecycle suite's, the
//! request bodies are the `admitted_compression_formats` suite's, the constraint clause is the
//! `refusal_messages` suite's and the not-found sentence is the `stream_not_found_message`
//! suite's, so every request goes through the same router and every expectation is worded
//! once.

use serde_json::{json, Value};

use service_com_amazonaws_firehose_firehose_20150804::ops::types::shared_types::ADMITTED_COMPRESSION_FORMATS;

use crate::admitted_compression_formats::{
    backup_configuration, extended_configuration, legacy_configuration, splunk_configuration,
    STATED_LISTING,
};
use crate::delivery_stream_lifecycle::{at, error_code, error_message, Emulator};
use crate::refusal_messages::value_at;
use crate::stream_not_found_message::NotFoundWording;

/// The code a request refused at the model's boundary carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The code every control-plane read of a name no stream has answers with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// One refused create and the retry that follows it: which member carried the value, how the
/// refused value was spelled, which accepted value the retry carries, and where each is
/// reported.
struct Row {
    /// What this row varies, for the assertion messages.
    case: &'static str,
    /// The request body carrying a compression format at this row's member, without a name.
    body: fn(&str) -> Value,
    /// The member path the refused value sat at.
    path: &'static str,
    /// The value outside the type the create is refused for.
    refused: &'static str,
    /// The value inside the type the retry of the same name carries.
    retried_with: &'static str,
    /// Where the description reports the configured format, inside the stream's sole
    /// `DestinationDescription`.
    described_at: &'static str,
}

/// Where the extended destination's own member is reported.
const EXTENDED_REPORTS_AT: &str = "ExtendedS3DestinationDescription/CompressionFormat";
/// Where the deprecated destination's member is reported.
const LEGACY_REPORTS_AT: &str = "S3DestinationDescription/CompressionFormat";

/// Every row: one refusal spelling per member position, each retried with a different value
/// of the service's accepted set, so the whole set is exercised on the retry half.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a format the service does not take, on an extended destination",
            body: extended_configuration,
            path: "extendedS3DestinationConfiguration.compressionFormat",
            refused: "BOGUS_FORMAT",
            retried_with: "ZSTD",
            described_at: EXTENDED_REPORTS_AT,
        },
        Row {
            case: "an accepted value miscased, on the deprecated destination",
            body: legacy_configuration,
            path: "s3DestinationConfiguration.compressionFormat",
            refused: "gzip",
            retried_with: "GZIP",
            described_at: LEGACY_REPORTS_AT,
        },
        Row {
            case: "the empty string, on a backup configuration",
            body: backup_configuration,
            path: "extendedS3DestinationConfiguration.s3BackupConfiguration.compressionFormat",
            refused: "",
            retried_with: "ZIP",
            described_at: "ExtendedS3DestinationDescription/S3BackupDescription\
                           /CompressionFormat",
        },
        Row {
            case: "an accepted value with a trailing space, under a Splunk destination",
            body: splunk_configuration,
            path: "splunkDestinationConfiguration.s3Configuration.compressionFormat",
            refused: "Snappy ",
            retried_with: "Snappy",
            described_at: "SplunkDestinationDescription/S3DestinationDescription\
                           /CompressionFormat",
        },
        Row {
            case: "a value of no modelled type, on an extended destination",
            body: extended_configuration,
            path: "extendedS3DestinationConfiguration.compressionFormat",
            refused: "NotAModelledValue",
            retried_with: "HADOOP_SNAPPY",
            described_at: EXTENDED_REPORTS_AT,
        },
        Row {
            case: "a neighbouring format the service does not take, on the deprecated \
                   destination",
            body: legacy_configuration,
            path: "s3DestinationConfiguration.compressionFormat",
            refused: "LZ4",
            retried_with: "UNCOMPRESSED",
            described_at: LEGACY_REPORTS_AT,
        },
    ]
}

/// The name each row addresses, refused first and created second.
fn addressed(index: usize) -> String {
    format!("refused-then-created-{index}")
}

/// `values` sorted, for comparing one set's MEMBERSHIP with another's.
fn membership(values: &[&str]) -> Vec<String> {
    let mut sorted: Vec<String> = values.iter().map(|value| (*value).to_string()).collect();
    sorted.sort_unstable();
    sorted
}

/// `row`'s create, addressed at `name` and configuring `format`.
fn create(row: &Row, name: &str, format: &str) -> Value {
    let mut request = (row.body)(format);
    request["DeliveryStreamName"] = json!(name);
    request
}

/// Refuse `row`'s create and assert the whole sentence it is refused with.
async fn refuse(emulator: &Emulator, row: &Row, name: &str) {
    let (status, refused) = emulator
        .call("CreateDeliveryStream", create(row, name, row.refused))
        .await;
    assert_eq!(
        status, 400,
        "case {:?}: expected HTTP 400, got {status} with {refused:?}",
        row.case
    );
    let code = error_code(&refused);
    assert_eq!(
        code, VALIDATION_EXCEPTION,
        "case {:?}: expected {VALIDATION_EXCEPTION}, got {code:?} with {refused:?}",
        row.case
    );
    let actual = error_message(&refused);
    let expected = value_at(
        row.path,
        &format!("Member must satisfy enum value set: [{STATED_LISTING}]"),
    );
    assert_eq!(
        actual, expected,
        "case {:?}: expected {expected:?}, got {actual:?}",
        row.case
    );
}

#[tokio::test]
async fn the_refusal_states_the_whole_accepted_set_and_registers_nothing() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();
    let absent = NotFoundWording::ControlPlaneRead.sentence(account);

    // Every row's retry covers one value of the accepted set, so the set cannot gain or lose
    // a value without a row to carry it.
    let retried: Vec<&str> = rows().iter().map(|row| row.retried_with).collect();
    assert_eq!(
        membership(&retried),
        membership(ADMITTED_COMPRESSION_FORMATS),
        "the rows must retry every accepted value once, got {retried:?} for {:?}",
        ADMITTED_COMPRESSION_FORMATS
    );

    for (index, row) in rows().iter().enumerate() {
        let name = addressed(index);
        refuse(&emulator, row, &name).await;

        // The name the refused create addressed is still unknown: every control-plane read
        // of it answers the one sentence a lookup that resolved nothing states.
        for (reader, request) in [
            (
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &name }),
            ),
            (
                "ListTagsForDeliveryStream",
                json!({ "DeliveryStreamName": &name }),
            ),
        ] {
            let (status, answered) = emulator.call(reader, request).await;
            assert_eq!(
                status, 400,
                "case {:?}: expected {reader} of {name:?} to be refused, got {status} with \
                 {answered:?}",
                row.case
            );
            let code = error_code(&answered);
            assert_eq!(
                code, NOT_FOUND,
                "case {:?}: expected {reader} of {name:?} to answer {NOT_FOUND}, got {code:?} \
                 with {answered:?}",
                row.case
            );
            let message = error_message(&answered);
            assert_eq!(
                message, absent,
                "case {:?}: expected {reader} of {name:?} to state {absent:?}, got {message:?}",
                row.case
            );
        }
    }

    // The register itself holds nothing either: no refused create reserved its name in it.
    let (status, listed) = emulator.call("ListDeliveryStreams", json!({})).await;
    assert_eq!(status, 200, "the register is readable, got {listed:?}");
    assert_eq!(
        listed["DeliveryStreamNames"],
        json!([]),
        "no refused create may be registered, got {listed:?}"
    );
}

#[tokio::test]
async fn the_refused_name_still_takes_a_create_carrying_a_value_the_set_accepts() {
    let emulator = Emulator::new();

    // Each row is refused and then created under the SAME name. Every create is issued
    // before any stream is awaited, so the suite waits out ONE clock-owed
    // `CREATING` -> `ACTIVE` span rather than one per row.
    let mut created: Vec<(&'static str, String, &'static str, &'static str)> = Vec::new();
    for (index, row) in rows().iter().enumerate() {
        let name = addressed(index);
        refuse(&emulator, row, &name).await;

        let (status, accepted) = emulator
            .call(
                "CreateDeliveryStream",
                create(row, &name, row.retried_with),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the retry of {name:?} with {} to be admitted, got {status} \
             with {accepted:?}",
            row.case, row.retried_with
        );
        assert!(
            at(&accepted, "DeliveryStreamARN")
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!("deliverystream/{name}"))),
            "case {:?}: expected the retry to answer an ARN naming {name:?}, got {accepted:?}",
            row.case
        );
        created.push((row.case, name, row.retried_with, row.described_at));
    }

    for (case, name, format, described_at) in created {
        emulator.await_active(&name).await;

        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &name }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {name:?} to be described, got {status} with {described:?}"
        );
        let description = &described["DeliveryStreamDescription"];
        assert_eq!(
            description["DeliveryStreamName"],
            json!(&name),
            "case {case:?}: expected the description to name {name:?}, got {described:?}"
        );
        let reported = at(&description["Destinations"][0], described_at);
        assert_eq!(
            reported,
            &json!(format),
            "case {case:?}: expected {described_at} to report {format}, got {reported:?}"
        );
    }
}
