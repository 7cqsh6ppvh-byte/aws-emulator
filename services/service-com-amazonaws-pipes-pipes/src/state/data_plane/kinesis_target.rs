// SPDX-License-Identifier: CC0-1.0

//! The KINESIS DATA STREAM target stage: what a pipe does with the events it is delivering
//! when its `Target` names an Amazon Kinesis data stream.
//!
//! "The parameters for using a Kinesis stream as a target" are one member
//! (`PipeTargetKinesisStreamParameters$PartitionKey`, `@required`): "determines which shard in
//! the stream the data record is assigned to". So a stream target takes each event as ONE
//! record whose `Data` is the payload the target stage was handed — the record envelope, or
//! what the pipe's `InputTemplate` rendered from it — under that partition key. The key is
//! used as configured unless it is a JSON path into the event
//! ([`super::resolved_parameter`]), which is resolved against the event being delivered, so
//! one pipe can put each record under the key that record itself carries.
//!
//! How many CALLS a batch comes to is this target's own, as it is for every other kind
//! ([`super::deliver_batch`]): `PutRecords` takes a list of records whose length is
//! `@length(min: 1, max: 500)` (`PutRecordsRequest$Records` of
//! `services/service-com-amazonaws-kinesis-kinesis-20131202/smithy-model/com-amazonaws-kinesis-kinesis-20131202.json`),
//! so the events of a batch are put [`MAX_RECORDS_PER_CALL`] at a time rather than in one
//! call of any length.
//!
//! A record the stream did not take is the target stage FAILING, exactly as a refused
//! `SendMessage` is: the records stay on their source and the pipe hands them over again. A
//! batch longer than one call's records is put chunk by chunk, so a chunk the stream refused
//! leaves the chunks before it on the stream and their source records where they were —
//! delivery is at-least-once, as it is for every other target, and never atomic per batch.
//!
//! The put is made over the in-process callback into THIS emulator ([`super::Clients`]), so
//! the only stream a pipe can reach is one this emulator itself holds: no socket is opened and
//! no name is resolved for the ARN a pipe carries.

use super::{resolved_parameter, CallFailure, Clients, Delivery};
use crate::ops::types::PipeTargetKinesisStreamParameters;

/// The IAM action the delivery to a data stream is authorized under: the API call that PUTS
/// the records on it, in Kinesis Data Streams' own namespace.
pub(super) const PUT_RECORDS_ACTION: &str = "kinesis:PutRecords";

/// The `PartitionKey` target parameter, named as the model names it — what a resolution
/// failure of that parameter is reported by, and the member a write that configures a pipe
/// refuses an unresolvable path at.
pub(crate) const PARTITION_KEY: &str = "PartitionKey";

/// The most records ONE `PutRecords` carries: `PutRecordsRequest$Records` is
/// `@length(min: 1, max: 500)`, so a batch longer than this is put over several calls.
const MAX_RECORDS_PER_CALL: usize = 500;

/// The data stream a pipe's events are put on: the stream itself and the partition key its
/// `KinesisStreamParameters` configure.
///
/// The key is held AS THE PIPE CONFIGURED IT, because it may be a JSON path into the event and
/// is then resolved for every delivery rather than once for the pipe.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Stream {
    /// The stream's ARN as the pipe configured it: what the puts name their stream by, and the
    /// resource the delivery is authorized on.
    arn: String,
    /// The Region the ARN names — a record is put on the stream in its own Region.
    region: String,
    /// `PartitionKey`: "determines which shard in the stream the data record is assigned to".
    partition_key: String,
}

impl Stream {
    /// The ARN the pipe named this stream by: the resource the delivery is authorized on, and
    /// what the puts name their stream by.
    pub(super) fn arn(&self) -> &str {
        &self.arn
    }
}

/// The stream the `Target` ARN `arn` names, carrying the partition key `parameters` configure,
/// or why this data plane does not deliver to it.
///
/// `PartitionKey` is `@required`, so a configuration carrying the member carries a key; one
/// carrying NO `KinesisStreamParameters` at all configures no key, and a pipe has no value to
/// put its records under — which is why the writes that configure a pipe refuse such a
/// configuration ([`crate::state::cross_resource_violation`]) and why a record that reached
/// this data plane carrying none polls nothing rather than putting records under a key the
/// pipe never named.
pub(super) fn resolve(
    arn: &str,
    region: &str,
    parameters: Option<&PipeTargetKinesisStreamParameters>,
) -> Result<Stream, String> {
    let partition_key = parameters
        .map(|parameters| parameters.partition_key.clone())
        .ok_or_else(|| {
            "it carries no KinesisStreamParameters, so there is no partition key to put its \
             records under"
                .to_string()
        })?;
    Ok(Stream {
        arn: arn.to_string(),
        region: region.to_string(),
        partition_key,
    })
}

/// Put every event of the batch on the stream, or why the stream did not take them.
///
/// Each record carries ONE event's payload as its `Data`, under the partition key that event
/// resolves to. A call the stream refused, and a record it reported it did not take, are both
/// the whole attempt failing: nothing of the batch is finished with its source, so the records
/// are handed over again.
pub(super) async fn put(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    stream: &Stream,
    payloads: &[Delivery<'_>],
) -> Result<(), CallFailure> {
    // Cloned once: the client is reached through the store of clients, and the records of a
    // call are built while the request that carries them is held.
    let client = clients.kinesis(callback, &stream.region).clone();
    for chunk in payloads.chunks(MAX_RECORDS_PER_CALL) {
        let mut request = client.put_records().stream_arn(stream.arn());
        for delivery in chunk {
            request = request.records(record(stream, delivery)?);
        }
        let answered = request.send().await.map_err(|error| {
            super::called_service::call_failure(
                format!(
                    "the target stream {} did not take the events ({})",
                    stream.arn,
                    ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                ),
                super::called_service::KINESIS,
                stream.arn(),
                &error,
            )
        })?;
        // "The number of unsuccessfully processed records in a PutRecords request"
        // (`PutRecordsOutput$FailedRecordCount`): a record the stream refused is reported on
        // the record itself rather than as a refusal of the call, so what it says about that
        // record is what this stage failed with.
        if answered.failed_record_count().unwrap_or_default() > 0 {
            let refused = answered
                .records()
                .iter()
                .find_map(|result| {
                    result.error_code().map(|code| {
                        format!("{code}: {}", result.error_message().unwrap_or_default())
                    })
                })
                .unwrap_or_else(|| "the stream named no reason".to_string());
            return Err(CallFailure::from(format!(
                "the target stream {} refused a record ({refused})",
                stream.arn
            )));
        }
    }
    Ok(())
}

/// ONE event as the record that puts it: the payload the target stage was handed as its
/// `Data`, under the partition key THIS event resolves to.
///
/// The `Data` is the payload as the BODY it is — an event rendered through the target's
/// `InputTemplate` puts the bytes that render produced, so a consumer of the stream reads the
/// payload the template's author spelled out.
fn record(
    stream: &Stream,
    delivery: &Delivery<'_>,
) -> Result<::aws_sdk_kinesis::types::PutRecordsRequestEntry, String> {
    let key = resolved_parameter(
        PARTITION_KEY,
        Some(stream.partition_key.as_str()),
        delivery.event(),
    )?
    .ok_or_else(|| format!("the target parameter {PARTITION_KEY} configures no value"))?;
    ::aws_sdk_kinesis::types::PutRecordsRequestEntry::builder()
        .data(::aws_sdk_kinesis::primitives::Blob::new(
            delivery.payload().body().into_owned().into_bytes(),
        ))
        .partition_key(key)
        .build()
        .map_err(|error| {
            format!(
                "the record for the target stream {} could not be built ({error})",
                stream.arn
            )
        })
}

#[cfg(test)]
mod tests {
    use ::serde_json::json;

    use super::super::{Delivery, Payload};
    use super::{record, resolve};
    use crate::ops::types::PipeTargetKinesisStreamParameters;

    /// The stream every row below puts on.
    const STREAM: &str = "arn:aws:kinesis:us-east-1:000000000000:stream/orders";

    /// The event one record comes to, as the target stage reads it: a queue record whose body
    /// spells a JSON document.
    fn event() -> ::serde_json::Value {
        json!({
            "messageId": "a2f1c0e4-0000-4000-8000-000000000000",
            "body": { "tenant": "tenant-amber", "n": 7 },
            "eventSourceARN": "arn:aws:sqs:us-east-1:000000000000:orders",
        })
    }

    /// RULE: a stream target puts each event the stage was handed as one record whose `Data`
    /// is that payload, under the `PartitionKey` the pipe configured — used as configured
    /// unless it is a JSON path into the event, which is resolved against the event being
    /// put.
    ///
    /// The rows differ along whether the key is a literal value or a path, and along which
    /// member of the record a path names (a member of the body, a member of the envelope), which
    /// is what the rule generalises over.
    #[test]
    fn a_record_carries_the_payload_under_the_resolved_partition_key() {
        // (case, the configured PartitionKey, the key the record must carry)
        let rows: [(&str, &str, &str); 4] = [
            ("a literal key", "orders", "orders"),
            (
                "a path into the record's body",
                "$.body.tenant",
                "tenant-amber",
            ),
            (
                "a path into the envelope",
                "$.messageId",
                "a2f1c0e4-0000-4000-8000-000000000000",
            ),
            ("a path naming a number", "$.body.n", "7"),
        ];
        for (case, configured, expected) in rows {
            let stream = resolve(
                STREAM,
                "us-east-1",
                Some(&PipeTargetKinesisStreamParameters {
                    partition_key: configured.to_string(),
                }),
            )
            .unwrap_or_else(|reason| panic!("case {case:?}: no stream was resolved ({reason})"));
            let event = event();
            // A target the pipe configures no template for is handed the event itself, which
            // is what this table is about: the KEY the record is put under.
            let delivery = Delivery::of(
                Payload::Event(&event),
                ::std::borrow::Cow::Borrowed(&event),
            );
            let built = record(&stream, &delivery)
                .unwrap_or_else(|reason| panic!("case {case:?}: no record was built ({reason})"));
            assert_eq!(
                built.partition_key(),
                Some(expected),
                "case {case:?}: expected the partition key {expected:?}, got {built:?}"
            );
            assert_eq!(
                built.data().as_ref(),
                event.to_string().as_bytes(),
                "case {case:?}: expected the event as the record's data, got {built:?}"
            );
        }
    }

    /// RULE: a `PartitionKey` that is a path naming no one value of the event is a FAILED
    /// delivery, not a record put under the path itself — and a configuration carrying no
    /// `KinesisStreamParameters` resolves no stream at all.
    #[test]
    fn a_key_that_cannot_be_resolved_fails_the_delivery() {
        // (case, the configured PartitionKey)
        let rows: [(&str, &str); 3] = [
            ("a path naming nothing of the event", "$.body.missing"),
            ("a path naming an object", "$.body"),
            ("a path that does not parse", "$.body.order..id["),
        ];
        for (case, configured) in rows {
            let stream = resolve(
                STREAM,
                "us-east-1",
                Some(&PipeTargetKinesisStreamParameters {
                    partition_key: configured.to_string(),
                }),
            )
            .unwrap_or_else(|reason| panic!("case {case:?}: no stream was resolved ({reason})"));
            let event = event();
            let delivery = Delivery::of(
                Payload::Event(&event),
                ::std::borrow::Cow::Borrowed(&event),
            );
            let built = record(&stream, &delivery);
            assert!(
                built.is_err(),
                "case {case:?}: expected the delivery to fail, got {built:?}"
            );
        }
        let unconfigured = resolve(STREAM, "us-east-1", None);
        assert!(
            unconfigured.is_err(),
            "case \"no stream parameters at all\": expected no stream to be resolved, got \
             {unconfigured:?}"
        );
    }
}
