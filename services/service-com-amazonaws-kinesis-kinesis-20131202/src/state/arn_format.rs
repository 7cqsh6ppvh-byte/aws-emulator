// SPDX-License-Identifier: CC0-1.0

//! The ARN GRAMMAR this service resolves an identifier against, and how an identifier that
//! is no ARN of the kind the member addresses is refused.
//!
//! The modelled `@pattern` of an ARN member is not the grammar: `ChannelARN` is
//! `^arn:aws.*:kinesis:.*:\d{12}:channel/\S+$` and `ConsumerARN` is
//! `^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+$`
//! (`smithy_query(query="shape",shape="ChannelARN,ConsumerARN")`), and both admit strings
//! that address no resource at all — a `\S+` tail carries further `/` separators, and a
//! leading `.*` carries anything at all ahead of the resource type. So a member whose model
//! fixes the resource KIND it addresses is resolved only once the value is a well-formed
//! Kinesis ARN of that kind: `arn`, a partition, this service, a region token, a 12-digit
//! account, and a resource segment that is exactly that kind's resource
//! (`channel/<channel name>`, `stream/<stream name>/consumer/<consumer name>:<registration
//! instant>`), with the names inside the charset their own members are modelled with
//! (`^[a-zA-Z0-9_.-]+$`).
//!
//! Anything else is refused by its FORMAT, ahead of every lookup: the caller built a bad
//! ARN, which is a different answer from "no such resource" — an idempotent deleter treats a
//! lookup miss as success and stops retrying — and the sentence that states it names no
//! resource, no account and nothing from the request, so no slice of a submitted value is
//! reflected back and no stored state is leaked.

use super::is_region_name;

/// The resource type a channel's ARN carries, which is also how a sentence spells the kind.
const CHANNEL_RESOURCE_TYPE: &str = "channel";

/// The resource type a stream's ARN carries, which a consumer's ARN extends.
const STREAM_RESOURCE_TYPE: &str = "stream";

/// The resource type the segment a consumer's ARN extends its stream's with carries.
const CONSUMER_RESOURCE_TYPE: &str = "consumer";

/// The resource type a queue's ARN carries, which is also how a sentence spells the kind.
const QUEUE_RESOURCE_TYPE: &str = "queue";

/// How a sentence spells the kind a `ResourceARN` addresses: "the Kinesis resource" rather
/// than one kind of it.
const ANY_RESOURCE_TYPE: &str = "resource";

/// How many characters an AWS account id carries: `\d{12}`, as every ARN member's modelled
/// pattern spells the account segment.
const ACCOUNT_ID_DIGITS: usize = 12;

/// The partition every ARN this service serves belongs to begins with (`arn:aws.*`, as the
/// modelled patterns spell it).
const PARTITION_PREFIX: &str = "aws";

/// The most characters the NAME inside a resource segment carries: the `@length` maximum of
/// every name a resource of this service is addressed by — `ChannelName`, `StreamName` and
/// `ConsumerName` are each `@length 1..128`
/// (`smithy_query(query="shape",shape="ChannelName,StreamName,ConsumerName")`) — so an ARN
/// whose resource segment carries a longer one names no resource this service can hold.
const MAX_RESOURCE_NAME_LENGTH: usize = 128;

/// How a refusal states that the ARN a request named is no ARN of the kind the member it
/// arrived in addresses. FIXED text apart from the resource kind the member addresses: the
/// submitted value, the resource it was taken to name, and the account are all absent, since
/// the fault is the format of the identifier and nothing was looked up under it.
fn arn_format_invalid_message(resource_type: &str) -> String {
    format!("The format of the {resource_type} ARN is invalid.")
}

/// The sentence a `ChannelARN` is refused with when it is no channel ARN, or `None` when it
/// is one this service resolves a channel by.
pub fn channel_arn_format_refusal(arn: &str) -> Option<String> {
    let well_formed = kinesis_arn_resource(arn).is_some_and(|resource| {
        resource
            .split_once('/')
            .is_some_and(|(resource_type, name)| {
                resource_type == CHANNEL_RESOURCE_TYPE && is_resource_name(name)
            })
    });
    (!well_formed).then(|| arn_format_invalid_message(CHANNEL_RESOURCE_TYPE))
}

/// The sentence a `ConsumerARN` is refused with when it is no consumer ARN, or `None` when it
/// is one this service resolves a consumer by.
pub fn consumer_arn_format_refusal(arn: &str) -> Option<String> {
    let well_formed = kinesis_arn_resource(arn).is_some_and(consumer_resource_is_well_formed);
    (!well_formed).then(|| arn_format_invalid_message(CONSUMER_RESOURCE_TYPE))
}

/// The sentence a `ResourceARN` is refused with when it is no ARN of any resource this
/// service holds, or `None` when it is one a tagging call resolves a resource by.
///
/// A `ResourceARN` fixes no single KIND — it is modelled
/// `^arn:aws.*:kinesis:.*:\d{12}:.*(stream|channel|queue)/\S+$`, and the ARN of a consumer
/// registered with a stream satisfies it too — so the grammar admitted here is the UNION of
/// the kinds this service holds, each with the resource segment that kind is addressed by and
/// the name inside the charset and the length its own member is modelled with. An identifier
/// that passes the member's own `@length` and `@pattern` and still names no resource of any
/// kind (a stream segment longer than a stream name may be, an extra path segment, a name
/// carrying a separator) is a malformed identifier rather than a lookup miss, so it is refused
/// by its FORMAT ahead of every lookup: a client branches on that difference, since only a
/// well-formed ARN naming nothing becomes a resource once that resource is created.
pub fn resource_arn_format_refusal(arn: &str) -> Option<String> {
    let well_formed = kinesis_arn_resource(arn).is_some_and(|resource| {
        consumer_resource_is_well_formed(resource)
            || resource
                .split_once('/')
                .is_some_and(|(resource_type, name)| {
                    [
                        STREAM_RESOURCE_TYPE,
                        CHANNEL_RESOURCE_TYPE,
                        QUEUE_RESOURCE_TYPE,
                    ]
                    .contains(&resource_type)
                        && is_resource_name(name)
                })
    });
    (!well_formed).then(|| arn_format_invalid_message(ANY_RESOURCE_TYPE))
}

/// The RESOURCE segment of `arn` — everything after the account — when the five segments
/// ahead of it are the ones every ARN of this service carries: `arn`, a partition of the AWS
/// partitions, this service, a region token ([`is_region_name`]) and a 12-digit account.
/// `None` for anything else, whose resource segment names nothing.
///
/// Split into exactly six, so a resource segment that carries `:` of its own — a consumer's
/// ARN ends in `:<registration instant>` — keeps it.
fn kinesis_arn_resource(arn: &str) -> Option<&str> {
    let mut segments = arn.splitn(6, ':');
    let scheme = segments.next()?;
    let partition = segments.next()?;
    let service = segments.next()?;
    let region = segments.next()?;
    let account = segments.next()?;
    let resource = segments.next()?;
    (scheme == "arn"
        && is_partition(partition)
        && service == super::SERVICE_ARN_NAMESPACE
        && is_region_name(region)
        && is_account_id(account))
        .then_some(resource)
}

/// Whether `partition` names an AWS partition: `aws`, and the partitions whose names extend
/// it (`aws-cn`, `aws-us-gov`), which is the `aws.*` the modelled patterns admit — read as a
/// token, so a partition segment carrying a separator of another segment names none.
fn is_partition(partition: &str) -> bool {
    partition.starts_with(PARTITION_PREFIX)
        && partition
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Whether `account` is shaped like an AWS account id: the `\d{12}` every ARN member's
/// modelled pattern carries in that position. The id's VALUE is not judged here — an ARN of
/// another account is a resource this account does not hold, which is a lookup miss and not a
/// malformed identifier.
fn is_account_id(account: &str) -> bool {
    account.len() == ACCOUNT_ID_DIGITS && account.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether `name` is shaped like the name of a resource of this service: the charset
/// `^[a-zA-Z0-9_.-]+$` that `ChannelName`, `StreamName` and `ConsumerName` are all modelled
/// with, which admits no separator of an ARN — so a resource segment carrying an extra path
/// segment, a `:` or a space is no resource of this service — inside the length those members
/// are modelled with ([`MAX_RESOURCE_NAME_LENGTH`]), which an ARN padded out to the ARN
/// member's own far larger `@length` breaks.
fn is_resource_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_RESOURCE_NAME_LENGTH
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' || byte == b'-'
        })
}

/// Whether `resource` is the resource segment of a CONSUMER's ARN: its stream's resource
/// segment continued with the consumer's own —
/// `stream/<stream name>/consumer/<consumer name>:<registration instant>`, which
/// [`super::consumer_arn`] builds and which carries the registration instant in whole seconds
/// since the epoch, because "consumer ARNs contain the creation timestamp"
/// (`Consumer$ConsumerARN`).
fn consumer_resource_is_well_formed(resource: &str) -> bool {
    let Some((stream_type, stream_rest)) = resource.split_once('/') else {
        return false;
    };
    let Some((stream_name, consumer_rest)) = stream_rest.split_once('/') else {
        return false;
    };
    let Some((consumer_type, registration)) = consumer_rest.split_once('/') else {
        return false;
    };
    let Some((consumer_name, created_at)) = registration.split_once(':') else {
        return false;
    };
    stream_type == STREAM_RESOURCE_TYPE
        && consumer_type == CONSUMER_RESOURCE_TYPE
        && is_resource_name(stream_name)
        && is_resource_name(consumer_name)
        && !created_at.is_empty()
        && created_at.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed channel ARN of this emulator's account, which is what every malformed row
    /// below is a variation of.
    fn channel_arn() -> String {
        super::super::channel_arn("us-west-2", "a-channel")
    }

    /// A well-formed consumer ARN of this emulator's account: a stream's ARN continued with
    /// the consumer segment.
    fn consumer_arn() -> String {
        format!(
            "{}/consumer/a-consumer:1700000000",
            super::super::stream_arn("us-west-2", "a-stream")
        )
    }

    #[test]
    fn only_a_well_formed_channel_arn_resolves_a_channel() {
        let held = channel_arn();
        // The rows differ along which part of the grammar the identifier breaks: the resource
        // path, the resource type, the name's charset, each fixed segment, and the account and
        // region tokens — and the first row is the ARN this service itself builds.
        let cases: [(&str, String, bool); 14] = [
            ("the ARN this service builds", held.clone(), true),
            (
                "a name at the modelled maximum",
                super::super::channel_arn("us-west-2", &"a".repeat(128)),
                true,
            ),
            (
                "a name one past the modelled maximum",
                super::super::channel_arn("us-west-2", &"a".repeat(129)),
                false,
            ),
            ("another partition", held.replacen("arn:aws:", "arn:aws-cn:", 1), true),
            ("another account", held.replacen("000000000000", "123456789012", 1), true),
            ("an extra path segment", format!("{held}/x"), false),
            ("an empty name", held.replacen("a-channel", "", 1), false),
            ("a name carrying a separator", held.replacen("a-channel", "a channel", 1), false),
            ("a stream resource", super::super::stream_arn("us-west-2", "a-stream"), false),
            ("no resource type at all", held.replacen("channel/", "", 1), false),
            ("an account that is not 12 digits", held.replacen("000000000000", "0000000000000", 1), false),
            ("an account that is not digits", held.replacen("000000000000", "00000000000x", 1), false),
            ("another service", held.replacen(":kinesis:", ":firehose:", 1), false),
            ("no region token", held.replacen(":us-west-2:", "::", 1), false),
        ];
        for (case, arn, resolves) in cases {
            let refusal = channel_arn_format_refusal(&arn);
            let expected =
                (!resolves).then(|| "The format of the channel ARN is invalid.".to_string());
            assert_eq!(
                refusal, expected,
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
        }
    }

    #[test]
    fn only_a_well_formed_consumer_arn_resolves_a_consumer() {
        let held = consumer_arn();
        let stream = super::super::stream_arn("us-west-2", "a-stream");
        // The rows differ along which part of the consumer grammar the identifier breaks: the
        // registration instant, each resource segment, the names' charset, and the ARN
        // segments ahead of them.
        let cases: [(&str, String, bool); 12] = [
            ("the ARN this service builds", held.clone(), true),
            (
                "a consumer name one past the modelled maximum",
                format!("{stream}/consumer/{}:1700000000", "a".repeat(129)),
                false,
            ),
            (
                "a consumer name at the modelled maximum",
                format!("{stream}/consumer/{}:1700000000", "a".repeat(128)),
                true,
            ),
            ("no registration instant", format!("{stream}/consumer/a-consumer"), false),
            (
                "a registration instant that is not digits",
                format!("{stream}/consumer/a-consumer:later"),
                false,
            ),
            ("the stream's ARN alone", stream.clone(), false),
            (
                "an extra segment ahead of the stream",
                held.replacen(":stream/", ":x/stream/", 1),
                false,
            ),
            (
                "a consumer name carrying a separator",
                format!("{stream}/consumer/a/consumer:1700000000"),
                false,
            ),
            ("a channel resource", super::super::channel_arn("us-west-2", "a-channel"), false),
            ("no ARN at all", "a".repeat(64), false),
            (
                "an account that is not 12 digits",
                held.replacen("000000000000", "0000000000000", 1),
                false,
            ),
            ("another partition", held.replacen("arn:aws:", "arn:aws-us-gov:", 1), true),
        ];
        for (case, arn, resolves) in cases {
            let refusal = consumer_arn_format_refusal(&arn);
            let expected =
                (!resolves).then(|| "The format of the consumer ARN is invalid.".to_string());
            assert_eq!(
                refusal, expected,
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
        }
    }

    /// A `ResourceARN` resolves a resource only when it is a well-formed ARN of one of the
    /// kinds this service holds — a stream, a channel, a queue or a consumer — and is refused
    /// by its FORMAT otherwise, whatever the member's own `@length` and `@pattern` admit.
    #[test]
    fn only_a_well_formed_resource_arn_resolves_a_resource() {
        let stream = super::super::stream_arn("us-west-2", "a-stream");
        let channel = super::super::channel_arn("us-west-2", "a-channel");
        let queue = super::super::queue_arn(
            "us-west-2",
            "a-queue",
            ::std::time::SystemTime::UNIX_EPOCH,
        );
        // The rows differ along which kind the ARN names and which part of the grammar a
        // malformed one breaks: the name's length, its charset, the resource path, the
        // resource type and the segments ahead of them.
        let cases: [(&str, String, bool); 12] = [
            ("a stream", stream.clone(), true),
            ("a channel", channel.clone(), true),
            ("a queue", queue.clone(), true),
            (
                "a consumer of a stream",
                format!("{stream}/consumer/a-consumer:1700000000"),
                true,
            ),
            (
                "a stream name at the modelled maximum",
                super::super::stream_arn("us-west-2", &"q".repeat(128)),
                true,
            ),
            (
                // The recorded case: an ARN padded out to the member's own `@length` of 2048,
                // whose stream segment is longer than a stream name may be.
                "a stream name one past the modelled maximum",
                super::super::stream_arn("us-west-2", &"q".repeat(129)),
                false,
            ),
            (
                "a stream name padded to the member's own maximum",
                super::super::stream_arn("us-west-2", &"q".repeat(2048)),
                false,
            ),
            ("an extra path segment", format!("{stream}/x"), false),
            ("an empty name", stream.replacen("a-stream", "", 1), false),
            (
                "a name carrying a separator",
                stream.replacen("a-stream", "a stream", 1),
                false,
            ),
            (
                "a resource type this service does not hold",
                stream.replacen(":stream/", ":shard/", 1),
                false,
            ),
            ("another service", stream.replacen(":kinesis:", ":firehose:", 1), false),
        ];
        for (case, arn, resolves) in cases {
            let refusal = resource_arn_format_refusal(&arn);
            let expected =
                (!resolves).then(|| "The format of the resource ARN is invalid.".to_string());
            assert_eq!(
                refusal, expected,
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
        }
    }
}
