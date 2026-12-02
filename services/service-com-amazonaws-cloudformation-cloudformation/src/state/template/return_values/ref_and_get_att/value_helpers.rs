// SPDX-License-Identifier: CC0-1.0

//! The values the Amazon Kinesis Data Streams rows of [`super`]'s table publish: the ARN a
//! delivery channel is addressed by, and the stand-in for the ARN a registered consumer is
//! addressed by. Carried in a file of their own so the table stays inside the line bound this
//! project holds a file to.

use super::*;

/// The ARN that service keys the channel named `name` in `region` by, which is this resource's
/// identity ("Ref returns the channel ARN") and the one value its type publishes.
///
/// It is the total function of the Region, the account and the channel's name that service
/// builds (`ChannelARN`'s pattern, `…:kinesis:…:\d{12}:channel/\S+$`), so this is that ARN
/// rather than a stand-in for one — the same reading the data stream's own `Arn` row is in.
pub(super) fn kinesis_channel_arn(region: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(
        KINESIS_ARN_NAMESPACE,
        region,
        &format!("{KINESIS_CHANNEL_PATH}/{name}"),
    )
}

/// The ARN a consumer named `name` registered with the stream at `stream_arn` is addressed by.
///
/// Its last segment is the instant that service registered the consumer at (`ConsumerARN`'s
/// pattern ends `…stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+$`) — a value no
/// naming rule can compute — so that segment is a STAND-IN of the form that model fixes, drawn
/// the way every derived identifier of this catalogue is, and `super::super::provisioning`
/// re-points the identity at what the registration really answered.
pub(super) fn kinesis_consumer_arn(stream_arn: &str, name: &str) -> String {
    let registered_at = derived_over(
        KINESIS_CONSUMER_ARN_INSTANT_SALT,
        name,
        KINESIS_CONSUMER_ARN_INSTANT_DIGITS,
        KINESIS_CONSUMER_ARN_INSTANT_ALPHABET,
    );
    format!("{stream_arn}/{KINESIS_CONSUMER_PATH}/{name}:{registered_at}")
}
