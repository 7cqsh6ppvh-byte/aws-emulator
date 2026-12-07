// SPDX-License-Identifier: CC0-1.0

//! The value set a refusal of a `DeliveryStreamType` outside the type states, over the real
//! `awsJson1_1` wire.
//!
//! The rule under test: a value outside a modelled enumerated type is refused at the request
//! boundary with `ValidationException` (HTTP 400) and the clause `Value at '<member path>'
//! failed to satisfy constraint: Member must satisfy enum value set: [<values>]`, and for
//! `DeliveryStreamType` those values are listed in the order the MODEL declares them
//! (`smithy_query(query="shape", shape="DeliveryStreamType")` -> `DirectPut`,
//! `KinesisStreamAsSource`, `MSKAsSource`, `DatabaseAsSource`). The listing belongs to the
//! TYPE and not to a member, so every operation whose input targets it reads the same way —
//! which is what the rows below vary: the operation carrying the value
//! (`CreateDeliveryStream`, whose create would mint a stream, and `ListDeliveryStreams`,
//! which only filters a listing), beside several shapes of rejected value.
//!
//! A refused create must also leave nothing behind, which the last assertion of each row
//! checks through `DescribeDeliveryStream`.
//!
//! The harness is the lifecycle suite's.

use serde_json::json;
use service_com_amazonaws_firehose_firehose_20150804::ops::types::shared_types::DELIVERY_STREAM_TYPE_VALUES;

use crate::delivery_stream_lifecycle::{error_code, error_message, s3_configuration, Emulator};

/// The listing a refusal states this type's values in: the order the model declares them.
const STATED_VALUE_SET: &str = "[DirectPut, KinesisStreamAsSource, MSKAsSource, DatabaseAsSource]";

/// The clause a refusal of `member` states, with the value set this type is listed in.
fn stated(member: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         Member must satisfy enum value set: {STATED_VALUE_SET}"
    )
}

#[tokio::test]
async fn a_delivery_stream_type_outside_the_type_states_the_models_declared_order() {
    let emulator = Emulator::new();

    // The listing is the modelled MEMBERSHIP re-ordered, so a model revision that adds or
    // drops a value fails here rather than stating a set of its own.
    let mut listed: Vec<&str> = STATED_VALUE_SET
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(", ")
        .collect();
    listed.sort_unstable();
    let mut modelled: Vec<&str> = DELIVERY_STREAM_TYPE_VALUES.to_vec();
    modelled.sort_unstable();
    assert_eq!(
        listed, modelled,
        "the stated set must hold exactly the modelled values, got {STATED_VALUE_SET}"
    );

    // The rows differ along the shape of the rejected value: a misspelling of a declared
    // value, a declared value in another case, one of another service's vocabulary, and the
    // empty string.
    let rejected = [
        "KinesisStream",
        "directput",
        "KINESIS_STREAM_AS_SOURCE",
        "Kinesis",
        "",
    ];

    for value in rejected {
        // On the create, which is the call that would mint a stream.
        let stream = format!("typed-{}", value.replace(['_'], "-").to_lowercase());
        let (status, refused) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": &stream,
                    "DeliveryStreamType": value,
                    "S3DestinationConfiguration": s3_configuration(),
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {value:?}: the create must be refused, got {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {value:?}: expected ValidationException, got {refused:?}"
        );
        let expected = stated("deliveryStreamType");
        assert_eq!(
            error_message(&refused),
            expected,
            "case {value:?}: expected {expected:?}, got {refused:?}"
        );

        // And nothing was created under the name it asked for.
        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {value:?}: the refused name must resolve no stream, got {described:?}"
        );
        assert_eq!(
            error_code(&described),
            "ResourceNotFoundException",
            "case {value:?}: expected ResourceNotFoundException, got {described:?}"
        );

        // The same type under another operation's member reads the same way: the listing is
        // the TYPE's, not the create's.
        let (status, refused) = emulator
            .call(
                "ListDeliveryStreams",
                json!({ "DeliveryStreamType": value }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {value:?}: the listing must be refused, got {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {value:?}: expected ValidationException, got {refused:?}"
        );
        let expected = stated("deliveryStreamType");
        assert_eq!(
            error_message(&refused),
            expected,
            "case {value:?}: expected {expected:?}, got {refused:?}"
        );
    }
}
