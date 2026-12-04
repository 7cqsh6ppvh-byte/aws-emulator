// SPDX-License-Identifier: CC0-1.0

//! The INVOCATION half of the templated KINESIS STREAM target: the `PutRecord` one
//! occurrence writes onto the data stream the target's ARN names.
//!
//! `Target$KinesisParameters` is "the templated target type for the Amazon Kinesis
//! `PutRecord` API operation"
//! (`smithy_query(query="doc", shape="com.amazonaws.scheduler#Target",
//! member="KinesisParameters")`), so a schedule whose `Target$Arn` names a Kinesis DATA
//! STREAM is invoked by WRITING one record onto that stream — the same reading every other
//! templated kind is invoked by ([`super::invocation`]), where the ARN names the resource
//! and the API is the one that kind of resource is invoked by. So one occurrence leaves
//! exactly one record on the stream, which is what a consumer reading that stream's shards
//! sees.
//!
//! ## What the record carries
//!
//! Its DATA is what the occurrence hands its target — `Target$Input`, "the text, or
//! well-formed JSON, passed to the target", with the schedule's context attributes
//! substituted, or this service's own default event for a schedule stating no `Input` at all
//! ([`super::invocation`]) — and its PARTITION KEY is the one member this target's own block
//! states: `KinesisParameters$PartitionKey`, "specifies the shard to which EventBridge
//! Scheduler sends the event", modelled `@required` and `@length 1..256`
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#KinesisParameters")`). The
//! key is the target's as written: it is not derived from the payload and not defaulted
//! here, because the block states it and the model requires it.
//!
//! `PutRecord` takes the stream by `StreamARN` or by `StreamName` ("you must use either the
//! StreamARN or the StreamName parameter, or both. It is recommended that you use the
//! StreamARN input parameter"), and the target names the stream by its ARN, so the ARN
//! addresses it directly and no name is read out of it.
//!
//! A target whose ARN names a stream but which states no `KinesisParameters` names no
//! partition key, and `PutRecord` takes no record without one, so there is no call to make:
//! such an occurrence is reported as NOT ATTEMPTED ([`NO_PARTITION_KEY`]) rather than as a
//! delivery or as the failure of a call nothing made.
//!
//! ## How the call is made
//!
//! Over the in-process callback into this same emulator, through the one construction of that
//! hop this service's invocation half keeps ([`super::invocation`]) — the AWS SDK driven over
//! the emulator's own transport. No socket is opened, no name is resolved and nothing outside
//! this process is reachable from it: the endpoint the client is addressed to is built from
//! the REGION alone, so no part of the schedule's target decides a network destination. What
//! the ARN decides is which service of this emulator answers and in which Region, which is
//! how every other templated target is reached.
//!
//! ## Where the two readings are used
//!
//! What names a stream is stated ONCE here ([`names_stream`]) and read both by the half that
//! decides which API an occurrence's call is ([`super::invocation`]) and by the half that
//! authorizes it, so the kind a target is invoked as is the kind its call is authorized as.
//! The `PutRecord` REQUEST ([`put_record_request`]) is the document an attempt that could not
//! be delivered is dead-lettered as, written the way a universal target's own input writes
//! the same call — so what a client resubmits to replay the invocation is the request the
//! invocation was made with.

use ::serde_json::{Map, Value};

use crate::ops::types::Target;

/// The ARN namespace of Amazon Kinesis Data Streams, which is the `arnNamespace` of the
/// service whose `PutRecord` carries this kind of invocation.
pub(crate) const KINESIS_ARN_NAMESPACE: &str = "kinesis";

/// The resource TYPE a Kinesis ARN carries when it names a DATA STREAM
/// (`arn:<partition>:kinesis:<region>:<account>:stream/<name>`).
const STREAM_RESOURCE_TYPE: &str = "stream";

/// The IAM action this invocation performs: EventBridge Scheduler calls `PutRecord` for a
/// schedule whose target names a data stream, which is the permission its execution role has
/// to carry.
pub(crate) const PUT_RECORD_ACTION: &str = "kinesis:PutRecord";

/// The members of `PutRecord`'s own request, in that operation's model spelling
/// (`smithy_query(query="operation", operation="PutRecord",
/// model_path="services/service-com-amazonaws-kinesis-kinesis-20131202/smithy-model/
/// com-amazonaws-kinesis-kinesis-20131202.json")`).
const STREAM_ARN_MEMBER: &str = "StreamARN";
/// See [`STREAM_ARN_MEMBER`]. `Data` is a BLOB, "base64-encoded when the blob is
/// serialized", so the request document carries the payload in that encoding rather than as
/// text.
const DATA_MEMBER: &str = "Data";
/// See [`STREAM_ARN_MEMBER`].
const PARTITION_KEY_MEMBER: &str = "PartitionKey";

/// Why an occurrence of a stream target stating no partition key attempts nothing: there is
/// no `PutRecord` to make, that operation's `PartitionKey` being `@required`.
pub(crate) const NO_PARTITION_KEY: &str =
    "the Kinesis target states no KinesisParameters, so it names no partition key to write \
     the record under";

/// Whether `parsed` names a Kinesis DATA STREAM, which is the resource a templated Kinesis
/// target addresses.
///
/// A stream's ARN names the stream directly (`stream/<name>`): an ARN of that service
/// carrying a further segment addresses something WITHIN a stream (one of its consumers)
/// rather than the stream, so a schedule pointed at one writes no record rather than having a
/// stream read out of it.
pub(crate) fn names_stream(parsed: &::service_common::arn::Arn<'_>) -> bool {
    if parsed.vendor != KINESIS_ARN_NAMESPACE || parsed.resource_type() != STREAM_RESOURCE_TYPE {
        return false;
    }
    parsed
        .resource
        .strip_prefix(STREAM_RESOURCE_TYPE)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains(['/', ':']))
}

/// The partition key the record one occurrence of this target writes is keyed by, or `None`
/// for a target stating no `KinesisParameters` block at all.
///
/// `KinesisParameters$PartitionKey` is `@required`, so a block always states one; a value
/// that is empty states none, the member being `@length 1..256`, and names no key either.
pub(crate) fn partition_key(target: &Target) -> Option<&str> {
    target
        .kinesis_parameters
        .as_ref()
        .map(|parameters| parameters.partition_key.as_str())
        .filter(|key| !key.is_empty())
}

/// The `PutRecord` request one occurrence of this target makes, or `None` for a target that
/// names no partition key and so makes no call ([`NO_PARTITION_KEY`]).
///
/// The ONE statement of that request's document: an attempt that could not be delivered is
/// dead-lettered as it ([`super::invocation`]), so the document a client resubmits to replay
/// the invocation is the request the invocation was made with.
pub(crate) fn put_record_request(target: &Target, payload: &str) -> Option<Value> {
    let key = partition_key(target)?;
    let mut request = Map::new();
    request.insert(
        STREAM_ARN_MEMBER.to_string(),
        Value::String(target.arn.clone()),
    );
    request.insert(
        DATA_MEMBER.to_string(),
        Value::String(::aws_smithy_types::base64::encode(payload.as_bytes())),
    );
    request.insert(
        PARTITION_KEY_MEMBER.to_string(),
        Value::String(key.to_string()),
    );
    Some(Value::Object(request))
}

#[cfg(test)]
mod tests {
    //! The two readings this module owns that take no in-process call: which ARN names a
    //! stream, and the request one occurrence of such a target makes. The write itself is
    //! driven through real requests in `tests/all/kinesis_target_invocation.rs`.

    use super::*;

    use crate::ops::types::KinesisParameters;

    /// A target naming `arn`, stating `key` as its `KinesisParameters$PartitionKey`.
    fn target(arn: &str, key: Option<&str>) -> Target {
        Target {
            arn: arn.to_string(),
            role_arn: format!(
                "arn:aws:iam::{}:role/scheduled",
                ::engine::emulator_account_id()
            ),
            kinesis_parameters: key.map(|key| KinesisParameters {
                partition_key: key.to_string(),
            }),
            ..Target::default()
        }
    }

    /// A stream's own ARN names a target this module writes a record onto; an ARN addressing
    /// something within a stream, or a resource of another service, names none.
    #[test]
    fn only_a_streams_own_arn_names_this_target() {
        // (case, the ARN, whether it names a data stream)
        let rows: [(&str, &str, bool); 7] = [
            (
                "a data stream",
                "arn:aws:kinesis:eu-west-2:000000000000:stream/events",
                true,
            ),
            (
                "a data stream in another partition",
                "arn:aws-cn:kinesis:cn-north-1:000000000000:stream/events",
                true,
            ),
            (
                "a CONSUMER of a stream, which is another resource",
                "arn:aws:kinesis:eu-west-2:000000000000:stream/events/consumer/reader:1",
                false,
            ),
            (
                "the resource type with no name after it",
                "arn:aws:kinesis:eu-west-2:000000000000:stream/",
                false,
            ),
            (
                "a stream of the video service's namespace",
                "arn:aws:kinesisvideo:eu-west-2:000000000000:stream/events",
                false,
            ),
            (
                "a Firehose delivery stream, whose resource type is its own",
                "arn:aws:firehose:eu-west-2:000000000000:deliverystream/events",
                false,
            ),
            ("a queue", "arn:aws:sqs:eu-west-2:000000000000:events", false),
        ];

        for (case, arn, expected) in rows {
            let parsed = ::service_common::arn::parse(arn)
                .unwrap_or_else(|| panic!("case {case:?}: {arn} is a well-formed ARN"));
            let named = names_stream(&parsed);
            assert_eq!(
                named, expected,
                "case {case:?}: expected names_stream({arn}) == {expected}, got {named}"
            );
        }
    }

    /// The request carries the stream the ARN names, the payload base64-encoded as that
    /// operation's blob member, and the partition key the target states — and is no request
    /// at all for a target naming no key.
    #[test]
    fn the_request_is_the_stream_the_data_and_the_partition_key() {
        let arn = "arn:aws:kinesis:eu-west-2:000000000000:stream/events";
        // The longest key `KinesisParameters$PartitionKey` admits (`@length 1..256`), which
        // the request carries as written.
        let longest = "k".repeat(256);
        // (case, the key the target states, the payload, the request expected)
        let rows: [(&str, Option<&str>, &str, Option<Value>); 5] = [
            (
                "a short key and a JSON payload",
                Some("pk"),
                r#"{"k":"v"}"#,
                Some(::serde_json::json!({
                    "StreamARN": arn,
                    "Data": "eyJrIjoidiJ9",
                    "PartitionKey": "pk",
                })),
            ),
            (
                "a payload that is not JSON at all",
                Some("pk"),
                "plain text",
                Some(::serde_json::json!({
                    "StreamARN": arn,
                    "Data": "cGxhaW4gdGV4dA==",
                    "PartitionKey": "pk",
                })),
            ),
            (
                "a key at the modelled maximum length",
                Some(longest.as_str()),
                "{}",
                Some(::serde_json::json!({
                    "StreamARN": arn,
                    "Data": "e30=",
                    "PartitionKey": longest,
                })),
            ),
            ("no KinesisParameters block at all", None, "{}", None),
            ("a block whose key is empty", Some(""), "{}", None),
        ];

        for (case, key, payload, expected) in rows {
            let request = put_record_request(&target(arn, key), payload);
            assert_eq!(
                request, expected,
                "case {case:?}: expected {expected:?} as the PutRecord request, got {request:?}"
            );
        }
    }
}
