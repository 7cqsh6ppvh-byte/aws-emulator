// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-chimesdkmessaging-chimemessagingservice service.
//!
//! The channel-messaging slice keeps every channel this service minted, keyed by its
//! ARN, and the messages sent to each one inside that channel's record — so deleting a
//! channel drops its messages with it and no second map can disagree about either. The
//! channel FLOWS this service minted are kept the same way, keyed by their own ARN, and
//! the channel flow a channel is ASSOCIATED with is held on the channel's own record,
//! because a channel carries at most one of them.
//!
//! Timestamps are held as epoch MILLISECONDS rather than as
//! [`aws_smithy_types::DateTime`], because the list operations have to order and range
//! filter them and `DateTime` carries no total order. [`date_time`] converts one back
//! for the wire and [`millis_of`] converts an inbound filter bound in.
//!
//! Three things this service reads are NOT in the struct below, because another Chime
//! service reads or writes them too and the engine keys state by type: the app-instance
//! ADMIN directory ([`app_instance_admins`]), the family's ARN-keyed TAG directory
//! ([`chime_tags`]), which holds the tags of every channel and channel flow — including
//! the ones a create was given — and the family's identity NAME directory
//! ([`identity_names`]), which is where the name of the `AppInstanceUser` or
//! `AppInstanceBot` an [`Identity`] names is published.
//!
//! A participant is therefore stored as its ARN alone: every `Identity` this service puts
//! on the wire is PROJECTED from that ARN at read time ([`identity_of`]), so a renamed
//! identity is reported under its current name rather than the one it carried when the
//! membership, ban, moderator, channel or message was written.
//!
//! A membership carries the push-notification preferences its own member set, on the
//! membership record rather than beside it, so removing the member drops them with it;
//! which rules a membership may hold is [`push_notification_filters`]' question.
//!
//! The DATA STREAMING configurations of an app instance are kept per app instance rather
//! than per resource of this service: they are a setting on the app instance itself, so the
//! whole setting is one list, keyed by the `AppInstanceArn` the write named
//! ([`ComAmazonawsChimesdkmessagingChimemessagingserviceState::streaming_configurations`]).
//!
//! An ELASTIC channel's memberships belong to its SUB-CHANNELS: the channel keeps the ids
//! of the sub-channels it has in the order they were created, and each membership records
//! the one it was placed in ([`ChannelRecord::assign_sub_channel`]), so a sub-channel's
//! membership count is COUNTED from the memberships rather than kept beside them and no
//! second number can disagree with the set.

use std::collections::{HashMap, HashSet, VecDeque};

use ::aws_smithy_types::DateTime;

use crate::ops::types::{
    AppInstanceUserMembershipSummary, Channel, ChannelAssociatedWithFlowSummary, ChannelBan,
    ChannelBanSummary, ChannelFlow, ChannelFlowSummary, ChannelMembership,
    ChannelMembershipForAppInstanceUserSummary, ChannelMembershipPreferences,
    ChannelMembershipSummary, ChannelMessage,
    ChannelMessageStatusStructure, ChannelMessageSummary, ChannelModerator,
    ChannelModeratorSummary, ChannelSummary, ElasticChannelConfiguration, ExpirationSettings,
    Identity, MessageAttributeValue, Processor, StreamingConfiguration, SubChannelSummary,
    Target, FALLBACK_ACTION_VALUES, INVOCATION_TYPE_VALUES,
};

/// How many `CreateChannel` idempotency records this emulator keeps.
///
/// The records are the emulator's own bookkeeping rather than an emulated resource, and
/// no operation in the API deletes one, so the map needs a bound of its own or a caller
/// could grow it without limit: past this many records the OLDEST is dropped. The worst
/// consequence is that a replay of a very old `CreateChannel` mints a new channel
/// instead of answering with the first one's ARN. A record is a `ChimeArn` (modelled
/// `len 5..1600`) keyed by an `AppInstanceArn` (1600) and a `ClientRequestToken`
/// (modelled `len 2..64`), so 4096 records bound this map at about 13 MiB.
///
/// `CreateChannelFlow`'s ledger is bounded the same way, for the same reason and with the
/// same consequence.
pub const MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS: usize = 4096;

/// How many tags one resource of THIS service carries at once: the bound its own model
/// declares on `TagList` (`@length(min: 1, max: 50)`,
/// `smithy_query(query="operation",operation="TagResource")`), which is the family's
/// usual one — so the shared directory's default bound is this service's bound too.
pub const MAX_TAGS_PER_RESOURCE: usize = ::service_common::chime_tags::MAX_TAGS_PER_RESOURCE;

/// What the service states when an `AppInstanceArn` MEMBER of a request cannot be read as
/// an app instance at all ([`names_app_instance`]) — refused with the modelled
/// `BadRequestException` (HTTP 400), the error every operation that takes one declares for
/// an input it cannot read.
///
/// This is an INPUT-validation sentence about that member, so only an operation that HAS
/// one carries it. A request addressed by the ARN of a resource this service holds none of
/// is a resolution refusal instead, worded by how far that ARN resolves
/// ([`ComAmazonawsChimesdkmessagingChimemessagingserviceState::resolve_channel`],
/// [`ComAmazonawsChimesdkmessagingChimemessagingserviceState::resolve_channel_flow`]) —
/// and an ARN that resolves to no app-instance-scoped resource at all states the same
/// sentence as this one ([`UNMINTED_CHANNEL_FLOW_MESSAGE`]).
///
/// The sentence is the one Amazon Chime SDK Messaging itself returns for it (observed in
/// the AWS wire recordings this behaviour was implemented against). It names no value from
/// the request, so it is the same sentence for every caller.
///
/// Read by `ListChannels`, `ListChannelFlows`, `CreateChannel` and `CreateChannelFlow`, so
/// no two sides of one rule can drift.
pub const UNRESOLVABLE_APP_INSTANCE: &str =
    "An invalid App Instance ARN was supplied for the input parameter.";

/// How many bytes the digest every id this service mints is laid out from carries:
/// SHA-256's output length. Hex-rendered whole, it is the 64-character opaque id a
/// `MessageId` is, inside `MessageId`'s modelled maximum
/// (`smithy_query(query="shape", shape="MessageId")`: `len 1..128`); its first 16 bytes
/// are the ones a generated ARN id segment's uuid is laid out from.
const ID_DIGEST_BYTES: usize = 32;

/// How many channel flows this emulator stores at once.
///
/// `CreateChannelFlow` is the only way to add one and `DeleteChannelFlow` the only way to
/// remove one, and that reclamation is the CALLER's option — so without a cap of its own
/// the map grows with the request stream. Past this many live channel flows
/// `CreateChannelFlow` answers the modelled `ResourceLimitExceededException` instead of
/// minting another, which is also how the real service reports a quota it will not
/// exceed. A `ChannelFlowRecord` holds at most `Name` 256, three `Processor`s of
/// (`Name` 256 + `LambdaFunctionArn` 2048), so on the order of 7 KiB; 256 flows bound the
/// map at about 2 MiB. This emulator's own choice, not a modelled or documented service
/// limit.
pub const MAX_STORED_CHANNEL_FLOWS: usize = 256;

/// How many DELETED channel-flow ARNs this emulator remembers.
///
/// `DeleteChannelFlow` takes the record away, but the service still holds that this ARN
/// once named a channel flow of its app instance — which is what tells a later request
/// addressed to it apart from one addressed to an ARN this service never minted
/// ([`ComAmazonawsChimesdkmessagingChimemessagingserviceState::resolve_channel_flow`]).
/// Nothing in the API removes such a record, so the ledger needs a bound of its own: past
/// this many the ARN deleted LONGEST ago is forgotten, and a request addressed to it is
/// then refused the way one naming a channel flow this service never minted is. A record
/// is a `ChimeArn` (modelled `len 5..1600`), so 256 of them bound the ledger at about
/// 800 KiB. This emulator's own choice, not a modelled or documented service limit.
pub const MAX_DELETED_CHANNEL_FLOW_RECORDS: usize = 256;

/// How many channels this emulator stores at once.
///
/// `CreateChannel` is the only way to add one and `DeleteChannel` the only way to remove
/// one, and that reclamation is the CALLER's option — so without a cap of its own the
/// map grows with the request stream. Past this many live channels `CreateChannel`
/// answers the modelled `ResourceLimitExceededException` instead of minting another,
/// which is also how the real service reports a quota it will not exceed.
///
/// Memory: a `ChannelRecord`'s own members are at most `Name` 256 + `Metadata` 1024 +
/// `ChannelId` 64 + three `ChimeArn`s (3 x 1600), so on the order of 6 KiB; 256 channels
/// bound the records themselves at about 2 MiB, plus at most
/// [`MAX_MESSAGE_BYTES_PER_CHANNEL`] of messages each (256 MiB in total) — a bound every
/// retention path respects, because a message larger than [`MAX_MESSAGE_BYTES`] is
/// refused rather than stored.
pub const MAX_STORED_CHANNELS: usize = 256;

/// How many app instances this emulator keeps data streaming configurations for at once.
///
/// A streaming configuration is a SETTING on an app instance rather than a resource of
/// this service, so nothing but `DeleteMessagingStreamingConfigurations` removes one and
/// calling it is the caller's option — without a bound of its own the directory would grow
/// with the request stream, one entry per app-instance ARN a `Put` names. Past this many
/// app instances the entry written LONGEST ago is dropped, which a reader cannot tell from
/// that app instance's configurations having been deleted. One entry is an `AppInstanceArn`
/// (modelled `ChimeArn`, `len 5..1600`) and the at most two `StreamingConfiguration`s the
/// modelled `StreamingConfigurationList` (`len 1..2`) holds, each a `ChimeArn` beside a
/// short `MessagingDataType`, so 256 entries bound the directory at about 1.3 MiB. This
/// emulator's own choice, not a modelled or documented service limit.
pub const MAX_STREAMING_CONFIGURED_APP_INSTANCES: usize = 256;

/// How many memberships one channel keeps.
///
/// `CreateChannelMembership` is the only way to add one and `DeleteChannelMembership` /
/// `CreateChannelBan` the only ways to remove one, and that reclamation is the CALLER's
/// option — so the collection needs a bound of its own. Past this many members
/// `CreateChannelMembership` answers the modelled `ResourceLimitExceededException`
/// instead of adding another, which is also how the real service reports a quota it will
/// not exceed. This emulator's own choice, not a modelled or documented service limit.
pub const MAX_MEMBERSHIPS_PER_CHANNEL: usize = 256;

/// How many bans one channel keeps, for the same reason and with the same refusal as
/// [`MAX_MEMBERSHIPS_PER_CHANNEL`] — `DeleteChannelBan` is the only way one leaves.
pub const MAX_BANS_PER_CHANNEL: usize = 256;

/// How many moderators one channel keeps, for the same reason and with the same refusal
/// as [`MAX_MEMBERSHIPS_PER_CHANNEL`] — `DeleteChannelModerator` is the only way one
/// leaves.
pub const MAX_MODERATORS_PER_CHANNEL: usize = 64;

/// How many messages one channel keeps.
///
/// `SendChannelMessage` appends one record per request and this slice implements no
/// message delete, so the Vec needs a bound of its own: past this many the OLDEST
/// message is dropped, together with the `message_idempotency` record that named it — so
/// that map can never outgrow the messages it points at. An evicted message is simply no
/// longer there: `GetChannelMessage` answers its modelled 404 for it.
pub const MAX_MESSAGES_PER_CHANNEL: usize = 1024;

/// How many caller-supplied bytes one message may carry.
///
/// `Content` is modelled `NonEmptyContent, len 1..` — no MAXIMUM — so nothing in the
/// model stops one request from carrying a gigabyte, and a retained message that large
/// would break the aggregate bound below however the eviction is written. This emulator
/// therefore caps the message it will ACCEPT: `SendChannelMessage` refuses a larger one
/// with the modelled `BadRequestException` naming this limit, so every stored message
/// fits inside [`MAX_MESSAGE_BYTES_PER_CHANNEL`] and can be read back by the
/// `GetChannelMessage` that follows it. The value is this emulator's own choice, not a
/// modelled or documented service limit.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// How many caller-supplied bytes one channel's messages keep.
///
/// The oldest messages are dropped until the channel's stored bytes (see
/// [`ChannelMessageRecord::stored_bytes`]) are inside this budget — UNCONDITIONALLY, so
/// there is no retention path a request can take that this budget does not cover. It is
/// a whole multiple of [`MAX_MESSAGE_BYTES`], so a channel always keeps at least the
/// message it just accepted.
pub const MAX_MESSAGE_BYTES_PER_CHANNEL: usize = 16 * MAX_MESSAGE_BYTES;

/// How many entries one request's `MessageAttributes` map may carry.
///
/// `MessageAttributeMap` carries no modelled length, and an entry costs memory even when
/// its key and values are empty, so the count needs a cap of its own or a single request
/// could retain millions of near-zero-byte entries inside the byte budget.
/// `SendChannelMessage` refuses a larger map with the modelled `BadRequestException`.
/// This emulator's own choice, not a modelled or documented service limit.
pub const MAX_MESSAGE_ATTRIBUTES: usize = 64;

/// How many `StringValues` one message attribute may carry, for the same reason and with
/// the same refusal as [`MAX_MESSAGE_ATTRIBUTES`].
pub const MAX_MESSAGE_ATTRIBUTE_VALUES: usize = 64;

/// How many UTF-8 BYTES of `Content` a message of `ChannelMessageType` `CONTROL` carries.
///
/// Amazon Chime SDK Messaging publishes a size ceiling per message type — a control
/// message is a tiny signalling payload, a channel message a body — and measures it in
/// bytes of the encoded content rather than in characters, so one multi-byte character
/// costs as much as the bytes it encodes to. `Content` itself is modelled with a MINIMUM
/// only (`NonEmptyContent`, `len 1..`,
/// `smithy_query(query="shape", shape="NonEmptyContent")`), so the ceiling is the
/// service's documented quota rather than a modelled constraint, and a body exactly AT it
/// is accepted. [`content_limit_exceeded`] is the refusal.
pub const MAX_CONTROL_MESSAGE_CONTENT_BYTES: usize = 30;

/// How many UTF-8 BYTES of `Content` a message of `ChannelMessageType` `STANDARD`
/// carries — the documented 4 KiB body, counted the same way as
/// [`MAX_CONTROL_MESSAGE_CONTENT_BYTES`].
pub const MAX_STANDARD_MESSAGE_CONTENT_BYTES: usize = 4096;

/// What one element of a stored collection costs beyond its own bytes: the `String` /
/// `Target` header the element itself occupies. Counting it is what keeps a request of
/// many EMPTY elements from being accounted at zero and so escaping the retention
/// budget.
const COLLECTION_ELEMENT_OVERHEAD: usize = std::mem::size_of::<String>();

/// The caller-supplied footprint a `SendChannelMessage` request would store, which is
/// what [`MAX_MESSAGE_BYTES`] refuses on and [`MAX_MESSAGE_BYTES_PER_CHANNEL`] budgets.
///
/// One function so the size the handler refuses on and the size the store accounts for
/// can never disagree, and it measures RETAINED FOOTPRINT rather than string lengths
/// alone: every map entry and every collection element is charged for the storage it
/// occupies, so a request made of empty strings cannot be accounted at zero.
pub fn message_bytes(
    content: &str,
    metadata: Option<&str>,
    content_type: Option<&str>,
    attributes: Option<&HashMap<String, MessageAttributeValue>>,
    target: Option<&[Target]>,
) -> usize {
    let attribute_bytes = attributes.map_or(0, |attributes| {
        attributes
            .iter()
            .map(|(key, value)| {
                std::mem::size_of::<String>()
                    + std::mem::size_of::<MessageAttributeValue>()
                    + key.len()
                    + value.string_values.as_ref().map_or(0, |values| {
                        values
                            .iter()
                            .map(|value| value.len() + COLLECTION_ELEMENT_OVERHEAD)
                            .sum::<usize>()
                    })
            })
            .sum()
    });
    // `TargetList` is modelled `len 1..1`, so the model itself bounds this collection;
    // it is charged for anyway, so no stored member escapes the accounting.
    let target_bytes = target.map_or(0, |targets| {
        targets
            .iter()
            .map(|target| {
                std::mem::size_of::<Target>()
                    + target.member_arn.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
    });
    content.len()
        + metadata.map_or(0, str::len)
        + content_type.map_or(0, str::len)
        + attribute_bytes
        + target_bytes
}

/// The `Message` a `CONTROL` message whose `Content` is past
/// [`MAX_CONTROL_MESSAGE_CONTENT_BYTES`] is refused with, beside the modelled
/// `BadRequestException`.
///
/// The whole sentence is fixed text — it names neither the limit nor the size of the body
/// that broke it — so it is the same sentence for every caller, and it is the one Amazon
/// Chime SDK Messaging itself answers for a control message over its ceiling (observed in
/// the AWS wire recordings this behaviour was implemented against).
pub const CONTROL_MESSAGE_TOO_LARGE_MESSAGE: &str = "Control Messages size limit exceeded.";

/// The `Message` a `STANDARD` message whose `Content` is past
/// [`MAX_STANDARD_MESSAGE_CONTENT_BYTES`] is refused with — fixed text for the same reason
/// as [`CONTROL_MESSAGE_TOO_LARGE_MESSAGE`], naming the channel-message ceiling instead.
pub const CHANNEL_MESSAGE_TOO_LARGE_MESSAGE: &str = "Channel Messages size limit exceeded.";

/// The sentence `content` is refused with for a message of `message_type`, or `None` when
/// the content is inside that type's ceiling.
///
/// `str::len` is the count the ceiling is stated in: the number of UTF-8 BYTES the content
/// encodes to, so a body short in characters and long in bytes is over the limit. A
/// `message_type` outside the modelled `ChannelMessageType` catalog carries no ceiling
/// here — the catalog check refuses it first.
///
/// One function so every operation that stores a message's content — the send and the
/// edit — holds it to the same ceiling.
#[must_use]
pub fn content_size_refusal(message_type: &str, content: &str) -> Option<&'static str> {
    let (limit, refusal) = match message_type {
        "CONTROL" => (
            MAX_CONTROL_MESSAGE_CONTENT_BYTES,
            CONTROL_MESSAGE_TOO_LARGE_MESSAGE,
        ),
        "STANDARD" => (
            MAX_STANDARD_MESSAGE_CONTENT_BYTES,
            CHANNEL_MESSAGE_TOO_LARGE_MESSAGE,
        ),
        _ => return None,
    };
    (content.len() > limit).then_some(refusal)
}

/// Per-service state for com-amazonaws-chimesdkmessaging-chimemessagingservice. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsChimesdkmessagingChimemessagingserviceState {
    /// Every live channel, keyed by its `ChannelArn`. Channels and the messages they own
    /// are emulated RESOURCES, reclaimed by `DeleteChannel`; because that reclamation is
    /// the caller's option, the map is additionally capped at [`MAX_STORED_CHANNELS`]
    /// and each channel's messages at [`MAX_MESSAGES_PER_CHANNEL`] /
    /// [`MAX_MESSAGE_BYTES_PER_CHANNEL`], so the store cannot grow with the request
    /// stream. No response returns more than the modelled `MaxResults` maximum at once.
    pub channels: HashMap<String, ChannelRecord>,
    /// Every live channel flow, keyed by its `ChannelFlowArn`. A channel flow is an
    /// emulated RESOURCE, reclaimed by `DeleteChannelFlow`; because that reclamation is
    /// the caller's option, the map is additionally capped at
    /// [`MAX_STORED_CHANNEL_FLOWS`], so the store cannot grow with the request stream.
    pub channel_flows: HashMap<String, ChannelFlowRecord>,
    /// `(AppInstanceArn, ClientRequestToken) -> ChannelArn`: the result the FIRST
    /// `CreateChannel` carrying that `@idempotencyToken` produced, so a replay answers
    /// with it instead of minting a second channel. The record is the recorded outcome
    /// of that request, so it outlives the channel itself — which is why it is read and
    /// written through [`Self::remembered_channel`] / [`Self::remember_channel`], which
    /// keep the map inside [`MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS`].
    create_channel_idempotency: IdempotencyLedger,
    /// The same ledger for `CreateChannelFlow`, whose `ClientRequestToken` is modelled
    /// `@idempotencyToken` too — read and written through
    /// [`Self::remembered_channel_flow`] / [`Self::remember_channel_flow`].
    create_channel_flow_idempotency: IdempotencyLedger,
    /// Draws [`Self::id_digest`], so two ids minted in the same nanosecond differ.
    id_counter: u64,
    /// The secret every `NextToken` this store issues is sealed under
    /// ([`encode_next_token`]): drawn from the system's randomness when the store is
    /// created, held only in memory, never derived from a request and never reported.
    ///
    /// A continuation token carries its position INSIDE it — no page is kept on the side
    /// to look up — so the authenticator over that position is what tells a token this
    /// store issued from one a caller assembled.
    page_token_key: ::service_common::page_tokens::PageTokenKey,
    /// The data streaming configurations of each app instance, keyed by its
    /// `AppInstanceArn`: what `PutMessagingStreamingConfigurations` wrote is what
    /// `GetMessagingStreamingConfigurations` reports, until
    /// `DeleteMessagingStreamingConfigurations` removes it.
    ///
    /// Those configurations are a setting ON an app instance — a resource the Chime SDK
    /// Identity service owns, and one no ARN of this service's own addresses — so they are
    /// held as a LIST per app instance rather than as records keyed by an ARN each. One
    /// list is the whole setting: a second `Put` for the same app instance REPLACES it,
    /// which is what makes the operation idempotent in the request's own terms.
    ///
    /// Read and written through [`Self::streaming_configurations`],
    /// [`Self::put_streaming_configurations`] and
    /// [`Self::delete_streaming_configurations`], which keep the directory inside
    /// [`MAX_STREAMING_CONFIGURED_APP_INSTANCES`].
    streaming_configurations: StreamingConfigurationDirectory,
    /// The channel-flow ARNs `DeleteChannelFlow` took the record away from: this service
    /// minted each of them, so an ARN in here still names a channel flow of its app
    /// instance even though no record is held for it any more.
    ///
    /// Read by [`Self::resolve_channel_flow`], which words the refusal an unresolvable
    /// `ChannelFlowArn` owes from it, and written by [`Self::remove_channel_flow`], which
    /// keeps the ledger inside [`MAX_DELETED_CHANNEL_FLOW_RECORDS`].
    deleted_channel_flows: DeletedChannelFlowLedger,
}

/// The channel-flow ARNs this service deleted, with the order they were deleted in so the
/// one deleted longest ago can be dropped at [`MAX_DELETED_CHANNEL_FLOW_RECORDS`].
///
/// Same shape and same reason as [`IdempotencyLedger`]: a `HashSet` has no order of its
/// own, so the bound needs one kept beside it.
#[derive(Debug, Default)]
struct DeletedChannelFlowLedger {
    /// Every channel-flow ARN a `DeleteChannelFlow` removed the record of.
    arns: HashSet<String>,
    /// The order those ARNs were deleted in, so the oldest is dropped first.
    order: VecDeque<String>,
}

impl DeletedChannelFlowLedger {
    /// Whether this service deleted the channel flow `arn` named.
    fn holds(&self, arn: &str) -> bool {
        self.arns.contains(arn)
    }

    /// Record that the channel flow `arn` named was deleted, dropping the ARN deleted
    /// longest ago once the ledger is at [`MAX_DELETED_CHANNEL_FLOW_RECORDS`].
    fn remember(&mut self, arn: &str) {
        if self.arns.insert(arn.to_string()) {
            self.order.push_back(arn.to_string());
        }
        while self.order.len() > MAX_DELETED_CHANNEL_FLOW_RECORDS {
            if let Some(oldest) = self.order.pop_front() {
                self.arns.remove(&oldest);
            }
        }
    }
}

/// The data streaming configurations held per app instance, with the order they were
/// written in so the oldest entry can be dropped at
/// [`MAX_STREAMING_CONFIGURED_APP_INSTANCES`].
///
/// Same shape and same reason as [`IdempotencyLedger`]: a `HashMap` has no order of its
/// own, so the bound needs one kept beside it.
#[derive(Debug, Default)]
struct StreamingConfigurationDirectory {
    /// `AppInstanceArn -> the configurations that app instance streams under`. Never an
    /// empty list: the modelled `StreamingConfigurationList` is `len 1..2`, so an app
    /// instance either streams under at least one configuration or has no entry at all.
    records: HashMap<String, Vec<StreamingConfiguration>>,
    /// The order those entries were first written in, so the oldest is dropped first.
    order: VecDeque<String>,
}

impl StreamingConfigurationDirectory {
    /// The configurations `app_instance_arn` streams under, or `None` when it has none.
    fn configurations(&self, app_instance_arn: &str) -> Option<&[StreamingConfiguration]> {
        self.records
            .get(app_instance_arn)
            .map(|configurations| configurations.as_slice())
    }

    /// Replace the configurations of `app_instance_arn`, dropping the entry written
    /// longest ago once the directory is at [`MAX_STREAMING_CONFIGURED_APP_INSTANCES`].
    fn put(&mut self, app_instance_arn: &str, configurations: Vec<StreamingConfiguration>) {
        if self
            .records
            .insert(app_instance_arn.to_string(), configurations)
            .is_none()
        {
            self.order.push_back(app_instance_arn.to_string());
        }
        while self.order.len() > MAX_STREAMING_CONFIGURED_APP_INSTANCES {
            if let Some(oldest) = self.order.pop_front() {
                self.records.remove(&oldest);
            }
        }
    }

    /// Remove the configurations of `app_instance_arn`, reporting whether it had any.
    fn remove(&mut self, app_instance_arn: &str) -> bool {
        self.order.retain(|held| held != app_instance_arn);
        self.records.remove(app_instance_arn).is_some()
    }
}

/// What the FIRST request carrying an `@idempotencyToken` produced, so a replay of it
/// answers with that result instead of minting a second resource.
///
/// One type for every operation in this slice that models such a token, so the bound and
/// the eviction order are stated once: the oldest record is dropped past
/// [`MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS`], because no operation in the API deletes
/// one and the map would otherwise grow with the request stream.
#[derive(Debug, Default)]
struct IdempotencyLedger {
    /// `(resource scope, ClientRequestToken) -> the ARN that request returned`.
    records: HashMap<(String, String), String>,
    /// The order those records were written in, so the oldest can be dropped first.
    order: VecDeque<(String, String)>,
}

impl IdempotencyLedger {
    /// The ARN an earlier request with this key returned, if the record is still held.
    fn remembered(&self, key: &(String, String)) -> Option<&String> {
        self.records.get(key)
    }

    /// Record what this request returned, dropping the oldest record once the ledger is
    /// at [`MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS`].
    fn remember(&mut self, key: (String, String), arn: String) {
        if self.records.insert(key.clone(), arn).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS {
            if let Some(oldest) = self.order.pop_front() {
                self.records.remove(&oldest);
            }
        }
    }
}

impl ComAmazonawsChimesdkmessagingChimemessagingserviceState {
    /// The key this store's `NextToken`s are sealed under, for a listing that is about to
    /// issue one or read one back ([`encode_next_token`], [`decode_next_token`]).
    ///
    /// `Copy`, so a read takes the key off the store and goes on to borrow the records it
    /// is about to report in the same call.
    #[must_use]
    pub fn page_token_key(&self) -> ::service_common::page_tokens::PageTokenKey {
        self.page_token_key
    }

    /// Mint the id segment of an ARN this service derives for a resource it creates: a
    /// channel id or a channel flow id.
    ///
    /// Both carry the same id shape, because both are the generated last segment of an
    /// app-instance-scoped ARN of this service (`…/channel/<id>`,
    /// `…/channel-flow/<id>`): the canonical hyphenated lowercase UUID form, which is the
    /// form `CreateChannel` documents for an id the caller did not supply —
    /// `smithy_query(query="doc", shape="CreateChannelRequest", member="ChannelId")`: "An
    /// ID for the channel being created. If you do not specify an ID, a UUID will be
    /// created for the channel." — and which fits `ChannelId`'s modelled `len 1..64` and
    /// its `^[A-Za-z0-9]([A-Za-z0-9:\-_.@]{0,62}[A-Za-z0-9])?$`. The family's one
    /// rendering of 16 opaque bytes in that form is
    /// [`::service_common::uuid_from_random_bytes`], so the version and variant bits and
    /// the group boundaries are not restated here.
    ///
    /// The bytes handed to it come from [`Self::id_digest`], so two ids minted in the same
    /// nanosecond differ and nothing the caller sent is recoverable from the result.
    pub fn mint_resource_id(&mut self, salt: &str) -> String {
        let digest = self.id_digest(salt);
        let bytes: [u8; 16] = digest[..16]
            .try_into()
            .expect("16 of the digest's 32 bytes");
        ::service_common::uuid_from_random_bytes(bytes)
    }

    /// Mint a `MessageId` for a message this service accepts.
    ///
    /// A message id carries a different shape from the ARN id segments above: it is no
    /// ARN segment and the API documents no UUID for it, so it is an OPAQUE id — a FULL
    /// lowercase hex digest, 64 undelimited characters, inside `MessageId`'s modelled
    /// `len 1..128` and `^[-_a-zA-Z0-9]*$`
    /// (`smithy_query(query="operation", operation="SendChannelMessage")`), which is the
    /// shape the ids Amazon Chime SDK Messaging assigns to messages carry.
    ///
    /// The digest comes from [`Self::id_digest`], the same source the ARN id segments
    /// draw, so the uniqueness argument is the one stated there.
    pub fn mint_message_id(&mut self, salt: &str) -> String {
        hex::encode(self.id_digest(salt))
    }

    /// The digest every id this service mints is laid out from: a SHA-256 over `salt`, a
    /// monotonic counter and the current instant.
    ///
    /// The counter is what makes two ids minted in the same nanosecond differ, and the
    /// digest is what keeps `salt` — which carries the caller's own ARNs — unrecoverable
    /// from the id.
    fn id_digest(&mut self, salt: &str) -> [u8; ID_DIGEST_BYTES] {
        self.id_counter = self.id_counter.wrapping_add(1);
        let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
        sha2::Digest::update(&mut hasher, salt.as_bytes());
        sha2::Digest::update(&mut hasher, self.id_counter.to_be_bytes());
        sha2::Digest::update(&mut hasher, now_nanos().to_be_bytes());
        let digest = sha2::Digest::finalize(hasher);
        digest.into()
    }

    /// The `ChannelArn` an earlier `CreateChannel` with this `(AppInstanceArn,
    /// ClientRequestToken)` returned, if the record is still held.
    pub fn remembered_channel(&self, key: &(String, String)) -> Option<&String> {
        self.create_channel_idempotency.remembered(key)
    }

    /// Record what this `CreateChannel` returned, dropping the oldest record once the
    /// ledger is at [`MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS`].
    pub fn remember_channel(&mut self, key: (String, String), channel_arn: String) {
        self.create_channel_idempotency.remember(key, channel_arn);
    }

    /// The `ChannelFlowArn` an earlier `CreateChannelFlow` with this `(AppInstanceArn,
    /// ClientRequestToken)` returned, if the record is still held.
    pub fn remembered_channel_flow(&self, key: &(String, String)) -> Option<&String> {
        self.create_channel_flow_idempotency.remembered(key)
    }

    /// Record what this `CreateChannelFlow` returned, dropping the oldest record once the
    /// ledger is at [`MAX_CREATE_CHANNEL_IDEMPOTENCY_RECORDS`].
    pub fn remember_channel_flow(&mut self, key: (String, String), channel_flow_arn: String) {
        self.create_channel_flow_idempotency
            .remember(key, channel_flow_arn);
    }

    /// The data streaming configurations `app_instance_arn` streams under, or `None` when
    /// it streams under none — what `GetMessagingStreamingConfigurations` reports.
    ///
    /// An app instance either streams under at least one configuration or has no entry
    /// here at all: the modelled `StreamingConfigurationList` is `len 1..2`, so no empty
    /// list is ever stored, and how a reader REPORTS "streams under none" is that
    /// operation's own question.
    #[must_use]
    pub fn streaming_configurations(
        &self,
        app_instance_arn: &str,
    ) -> Option<&[StreamingConfiguration]> {
        self.streaming_configurations.configurations(app_instance_arn)
    }

    /// Make `configurations` the configurations `app_instance_arn` streams under,
    /// REPLACING whatever it streamed under before — what
    /// `PutMessagingStreamingConfigurations` writes.
    pub fn put_streaming_configurations(
        &mut self,
        app_instance_arn: &str,
        configurations: Vec<StreamingConfiguration>,
    ) {
        self.streaming_configurations
            .put(app_instance_arn, configurations);
    }

    /// Stop `app_instance_arn` streaming under any configuration, reporting whether it
    /// streamed under one — what `DeleteMessagingStreamingConfigurations` writes.
    pub fn delete_streaming_configurations(&mut self, app_instance_arn: &str) -> bool {
        self.streaming_configurations.remove(app_instance_arn)
    }

    /// The channel flow `channel_flow_arn` names, or the `Message` the refusal owes when
    /// this service holds no channel flow for it.
    ///
    /// Resolving a channel-flow ARN for the caller is an ACCESS decision answered with the
    /// modelled `ForbiddenException` (HTTP 403, `Code` `Forbidden`) — no operation
    /// addressed by a `ChannelFlowArn` declares a `NotFoundException` — and WHICH sentence
    /// that refusal carries follows how far the ARN resolves
    /// ([`Self::unresolvable_channel_flow_message`]).
    pub fn resolve_channel_flow(
        &self,
        channel_flow_arn: &str,
    ) -> Result<&ChannelFlowRecord, &'static str> {
        let refusal = self.unresolvable_channel_flow_message(channel_flow_arn);
        self.channel_flows.get(channel_flow_arn).ok_or(refusal)
    }

    /// [`Self::resolve_channel_flow`] for a caller that goes on to WRITE the channel flow
    /// it resolves, so the unresolvable case is worded by the one rule either way.
    pub fn resolve_channel_flow_mut(
        &mut self,
        channel_flow_arn: &str,
    ) -> Result<&mut ChannelFlowRecord, &'static str> {
        let refusal = self.unresolvable_channel_flow_message(channel_flow_arn);
        self.channel_flows.get_mut(channel_flow_arn).ok_or(refusal)
    }

    /// The `Message` an operation addressed by a `ChannelFlowArn` this service holds no
    /// channel flow for is refused with.
    ///
    /// The service answers two different conditions on the one `ForbiddenException`
    /// channel, and the sentence is what tells them apart:
    ///
    /// * an ARN this service DID mint and a `DeleteChannelFlow` then removed still names a
    ///   channel flow of its app instance, so the caller is told it may not reach that
    ///   resource — the error class's own [`INSUFFICIENT_ACCESS_MESSAGE`];
    /// * an ARN this service never minted — a channel-flow id nothing created, or one
    ///   under another app instance, account or region — resolves to no resource in any
    ///   app-instance scope this service holds, so the refusal states that the ARN
    ///   supplied does not resolve ([`UNMINTED_CHANNEL_FLOW_MESSAGE`]).
    ///
    /// Both sentences are fixed text: neither carries the ARN, an id or any other value
    /// from the request or from the store.
    fn unresolvable_channel_flow_message(&self, channel_flow_arn: &str) -> &'static str {
        if self.deleted_channel_flows.holds(channel_flow_arn) {
            INSUFFICIENT_ACCESS_MESSAGE
        } else {
            UNMINTED_CHANNEL_FLOW_MESSAGE
        }
    }

    /// Remove the channel flow `channel_flow_arn` names, or the `Message` the refusal owes
    /// when this service holds none for it — [`Self::resolve_channel_flow`]'s rule for the
    /// operation that takes the record away.
    ///
    /// A removed ARN is REMEMBERED as one this service minted, so every later request
    /// addressed to it is refused as a channel flow the caller may not reach rather than
    /// as an ARN that names no resource of this service at all.
    pub fn remove_channel_flow(
        &mut self,
        channel_flow_arn: &str,
    ) -> Result<ChannelFlowRecord, &'static str> {
        let refusal = self.unresolvable_channel_flow_message(channel_flow_arn);
        let removed = self
            .channel_flows
            .remove(channel_flow_arn)
            .ok_or(refusal)?;
        self.deleted_channel_flows.remember(channel_flow_arn);
        Ok(removed)
    }

    /// The channel `channel_arn` names, or the `Message` the refusal owes when this
    /// service holds no channel for it.
    ///
    /// Resolving a channel ARN for the caller is an ACCESS decision, not a lookup that
    /// reports absence: an ARN this service holds no channel for names a channel scope it
    /// cannot resolve, so the REQUIREMENT is the modelled `ForbiddenException` — HTTP 403
    /// with `Code` `Forbidden` — carrying [`INSUFFICIENT_ACCESS_MESSAGE`]. That is also
    /// the only terminal client error most of the operations that resolve a channel
    /// model: all but one of them declare no `NotFoundException` at all, so a 404 is an
    /// error they cannot raise. The error CLASS is the one this service's other
    /// ARN-addressed resource is refused with too, which words the sentence from how far
    /// the ARN resolves ([`Self::resolve_channel_flow`]).
    pub fn resolve_channel(&self, channel_arn: &str) -> Result<&ChannelRecord, &'static str> {
        self.channels
            .get(channel_arn)
            .ok_or(INSUFFICIENT_ACCESS_MESSAGE)
    }

    /// [`Self::resolve_channel`] for a caller that goes on to WRITE the channel it
    /// resolves, so the unresolvable case is worded by the one rule either way.
    pub fn resolve_channel_mut(
        &mut self,
        channel_arn: &str,
    ) -> Result<&mut ChannelRecord, &'static str> {
        self.channels
            .get_mut(channel_arn)
            .ok_or(INSUFFICIENT_ACCESS_MESSAGE)
    }

    /// The channel `channel_arn` names when `caller` may READ it, or the `Message` the
    /// refusal owes.
    ///
    /// One function for the whole gate a read passes, because the three ways it can fail
    /// are one refusal: a channel this service cannot resolve ([`Self::resolve_channel`]),
    /// a PRIVATE channel the caller is not in, and a caller BANNED from it
    /// ([`ChannelRecord::read_refusal`], which words the ban for its reason). Every one of
    /// them is the modelled `ForbiddenException`.
    pub fn readable_channel(
        &self,
        channel_arn: &str,
        caller: &str,
    ) -> Result<&ChannelRecord, &'static str> {
        let channel = self.resolve_channel(channel_arn)?;
        match channel.read_refusal(caller) {
            Some(reason) => Err(reason),
            None => Ok(channel),
        }
    }

    /// Every channel this service holds that `channel_flow_arn`'s channel flow is
    /// associated with.
    ///
    /// One reader for the whole association view, so the operation that LISTS those
    /// channels and the one that refuses to delete a channel flow still associated with
    /// any of them cannot disagree about which channels those are. The channels come out
    /// in no particular order, because a `HashMap` has none: a caller that needs a stable
    /// order imposes it (the listing orders by `ChannelArn`).
    pub fn channels_with_flow<'a>(
        &'a self,
        channel_flow_arn: &'a str,
    ) -> impl Iterator<Item = &'a ChannelRecord> {
        self.channels
            .values()
            .filter(move |channel| channel.channel_flow_arn.as_deref() == Some(channel_flow_arn))
    }

    /// True when `arn` still names a live resource of this service.
    pub fn resource_exists(&self, arn: &str) -> bool {
        self.channels.contains_key(arn) || self.channel_flows.contains_key(arn)
    }

    /// Whether a tagging call may address `arn`.
    ///
    /// The family's one rule for that question lives in
    /// [`::service_common::chime_tags::addresses_taggable_resource`]; this store answers
    /// the half of it only this service can — whether an ARN that names a resource THIS
    /// service mints ([`names_messaging_resource`]) is one it still holds.
    pub fn taggable(&self, arn: &str) -> bool {
        ::service_common::chime_tags::addresses_taggable_resource(
            arn,
            names_messaging_resource(arn).then(|| self.resource_exists(arn)),
        )
    }
}

/// Whether `arn` names an APP INSTANCE — the owner every resource of this service hangs
/// off, and the scope an `AppInstanceArn` member addresses.
///
/// An app instance is one resource type of the Chime SDK family:
/// `arn:<partition>:chime:<region>:<account>:app-instance/<id>`, which is exactly what
/// Chime SDK Identity's `CreateAppInstance` mints. So an ARN that satisfies `ChimeArn`'s
/// modelled pattern but carries another vendor, another resource type, or a longer
/// resource path (an app instance's own channel, user or bot) names no app instance, and a
/// member documented as the ARN of an app instance cannot be resolved to one: the request
/// is refused on its input ([`UNRESOLVABLE_APP_INSTANCE`]) rather than answered about a
/// scope that does not exist.
///
/// The vendor and the resource field are read through the workspace's one ARN parse
/// ([`::service_common::arn`]), so this service and its family read an ARN the same way.
#[must_use]
pub fn names_app_instance(arn: &str) -> bool {
    if ::service_common::arn::vendor(arn) != Some(ARN_SERVICE) {
        return false;
    }
    let Some(resource) = ::service_common::arn::resource(arn) else {
        return false;
    };
    let tokens: Vec<&str> = resource.split('/').collect();
    matches!(tokens.as_slice(), [APP_INSTANCE_RESOURCE_TYPE, id] if !id.is_empty())
}

/// The ARN vendor field (`aws.api#service$arnNamespace`) every resource of the Amazon
/// Chime SDK family carries.
const ARN_SERVICE: &str = "chime";

/// The resource TYPE every ARN this service addresses carries: an app instance is
/// `app-instance/<id>`, and both of this service's own resources extend that same path.
const APP_INSTANCE_RESOURCE_TYPE: &str = "app-instance";

/// The SEGMENT a channel hangs off its app instance under.
const CHANNEL_SEGMENT: &str = "channel";

/// The SEGMENT a channel flow hangs off its app instance under.
const CHANNEL_FLOW_SEGMENT: &str = "channel-flow";

/// Whether `arn` names a resource THIS service mints, so that this service's store is
/// what says whether it exists.
///
/// Both of them hang off an app instance under a segment of their own: a channel is
/// `arn:…:chime:…:app-instance/<id>/channel/<id>` and a channel flow
/// `…/channel-flow/<id>` (`CreateChannel` and `CreateChannelFlow` derive the ARN that
/// way). The app instance itself and its identity children (`…/user/<id>`, `…/bot/<id>`)
/// are the Chime SDK Identity service's, and every other family member's resources carry
/// a different resource type altogether, so none of them reads as this service's.
///
/// The question is about the resource TYPE the ARN names, never about the id it carries:
/// which store can resolve an ARN is settled by whose resource type it spells, so a path
/// of one of this service's own types with no id at all (`…/channel`, `…/channel/`) is
/// this store's to resolve too. The store is then what says whether it holds a resource
/// under that ARN, and no id is the id of no resource — so "this service holds nothing
/// under it" and "another member's resource, which this service cannot check" stay
/// different answers.
///
/// The app-instance type and the id under it are read through the workspace's one ARN parse
/// ([`::service_common::arn`]), so both separators AWS writes a resource id with
/// (`app-instance/<id>`, `app-instance:<id>`) reach the same answer here and in the sibling
/// that mints the app instance.
#[must_use]
pub fn names_messaging_resource(arn: &str) -> bool {
    if ::service_common::arn::resource_type(arn) != Some(APP_INSTANCE_RESOURCE_TYPE) {
        return false;
    }
    // What the resource field carries UNDER that type: the app instance's own id, and the
    // segment pair one of this service's resources hangs off it under. A resource field that
    // is the type alone carries no child segment at all, so it names the app instance rather
    // than anything of this service's.
    let Some(under_type) =
        ::service_common::arn::resource_id_of_type(arn, APP_INSTANCE_RESOURCE_TYPE)
    else {
        return false;
    };
    let tokens: Vec<&str> = under_type.split('/').collect();
    match tokens.as_slice() {
        // The child with its id segment, and the child type with no id segment at all.
        [_, child] | [_, child, _] => matches!(*child, CHANNEL_SEGMENT | CHANNEL_FLOW_SEGMENT),
        _ => false,
    }
}

/// Whether `arn` names a CHANNEL of this service — an app instance's ARN extended by
/// `/channel/<id>`, which is what `CreateChannel` mints.
#[must_use]
pub fn names_channel(arn: &str) -> bool {
    names_app_instance_child(arn, CHANNEL_SEGMENT)
}

/// Whether `arn` names a CHANNEL FLOW of this service — an app instance's ARN extended by
/// `/channel-flow/<id>`, which is what `CreateChannelFlow` mints.
#[must_use]
pub fn names_channel_flow(arn: &str) -> bool {
    names_app_instance_child(arn, CHANNEL_FLOW_SEGMENT)
}

/// Whether `arn` names one of the two IDENTITIES an app instance owns — an
/// `AppInstanceUser` (`…/user/<id>`) or an `AppInstanceBot` (`…/bot/<id>`).
///
/// Those are the only principals this service's identity-typed members can name: the model
/// documents `x-amz-chime-bearer` as "the ARN of the AppInstanceUser or AppInstanceBot that
/// makes the API call", and a channel's member, ban, moderator and search value as
/// `AppInstanceUserArn`s.
#[must_use]
pub fn names_app_instance_identity(arn: &str) -> bool {
    names_app_instance_child(arn, "user") || names_app_instance_child(arn, "bot")
}

/// Whether `arn` names a `<child_type>/<id>` child of an app instance of this family, read
/// through the workspace's one ARN parse ([`::service_common::arn`]) so every kind of ARN
/// this service admits is read the same way.
///
/// A resource of this family is always REGIONAL and always belongs to an account — every ARN
/// this service mints carries both fields — so a value that leaves either empty names no
/// resource of it, however its resource path reads.
fn names_app_instance_child(arn: &str, child_type: &str) -> bool {
    let Some(parsed) = ::service_common::arn::parse(arn) else {
        return false;
    };
    if parsed.vendor != ARN_SERVICE || parsed.region.is_empty() || parsed.account.is_empty() {
        return false;
    }
    let tokens: Vec<&str> = parsed.resource.split('/').collect();
    matches!(
        tokens.as_slice(),
        [APP_INSTANCE_RESOURCE_TYPE, id, child, child_id]
            if !id.is_empty() && !child_id.is_empty() && *child == child_type
    )
}

/// The APP INSTANCE an app-instance child's ARN hangs off, or `None` when the value names
/// no child of one.
///
/// Every resource this service addresses is written as the app instance's own ARN extended
/// by `/<child>/<id>` ([`names_app_instance_child`]), so the owning scope is that ARN with
/// the child's two segments removed — and the result is only answered when it does name an
/// app instance ([`names_app_instance`]), so a value that reads as a child of something
/// else yields none.
///
/// Read where a decision is scoped to the app instance that owns the resource the request
/// names rather than to the resource itself: the administrator role an
/// `AppInstanceAdmin` holds is granted over an app instance
/// ([`app_instance_admins`]), so an operation reserved for the administrator of ANOTHER
/// identity's app instance has to name that instance.
#[must_use]
pub fn owning_app_instance(child_arn: &str) -> Option<&str> {
    let (without_id, _) = child_arn.rsplit_once('/')?;
    let (app_instance, _) = without_id.rsplit_once('/')?;
    names_app_instance(app_instance).then_some(app_instance)
}

/// What the service states when a member documented as the ARN of a CHANNEL carries an ARN
/// that names no channel.
///
/// Every member of this service typed `ChimeArn` satisfies one pattern
/// (`smithy_query(query="shape",shape="ChimeArn")`), which says only that the value is an
/// ARN — it cannot say WHICH resource kind the member names. So telling "this ARN is
/// syntactically fine but is not the kind of resource this member addresses" from "the
/// caller may not reach the resource it names" is the handler's, and the first of those is
/// a refusal on the INPUT: the modelled `BadRequestException` (HTTP 400, `Code`
/// `BadRequest`), which every operation that takes such a member declares.
///
/// The sentence NAMES a kind where the API's own wording does, as it does for a channel. It
/// is fixed text, with no value from the request in it.
pub const INVALID_CHANNEL_ARN_MESSAGE: &str =
    "An invalid Channel ARN was supplied for the input parameter.";

/// [`INVALID_CHANNEL_ARN_MESSAGE`]'s generic form: what the service states for a value that
/// names no resource in its APP-INSTANCE SCOPE at all ([`unadmitted_arn`]) — text that is no
/// ARN, another vendor's ARN, or an ARN of this family that hangs off no app instance — so
/// there is no kind for the refusal to name.
pub const INVALID_ARN_MESSAGE: &str = "An invalid ARN was supplied for the input parameter.";

/// What the service states for a value in its app-instance scope that names the wrong kind
/// where the member it arrived in needs an app instance IDENTITY.
///
/// The counterpart of [`INVALID_CHANNEL_ARN_MESSAGE`] for the family's identity kind, and
/// distinct from [`INVALID_BEARER_MESSAGE`]: this one refuses an INPUT PARAMETER, while that
/// one refuses the caller the `x-amz-chime-bearer` header names.
pub const INVALID_APP_INSTANCE_USER_ARN_MESSAGE: &str =
    "An invalid app instance user ARN was supplied for the input parameter.";

/// What the service states when the `x-amz-chime-bearer` header cannot be resolved to an
/// app instance identity — absent, or an ARN that names no `AppInstanceUser` or
/// `AppInstanceBot` ([`names_app_instance_identity`]).
///
/// A bearer the service cannot resolve is an IDENTITY problem rather than a schema one: the
/// request carries no usable caller, so it is refused with the modelled
/// `UnauthorizedClientException` (HTTP 401, `Code` `Unauthorized`) — "the client is not
/// currently authorized to make the request" — rather than with a permission denial, which
/// says the identity is usable and the action is not. The header's NAME is part of the fixed
/// sentence; no value from the request is.
pub const INVALID_BEARER_MESSAGE: &str =
    "An invalid app instance user ARN was supplied for the x-amz-chime-bearer HTTP header.";

/// What the service states when a `ChannelFlowArn` that DOES name a channel flow resolves to
/// none this service holds, on an operation whose model declares `NotFoundException` (HTTP
/// 404, `Code` `NotFound`, documented "One or more of the resources in the request does not
/// exist in the system"): an absent dependency is reported as absent rather than as a
/// permission denial.
pub const CHANNEL_FLOW_NOT_FOUND_MESSAGE: &str = "The specified channel flow was not found.";

/// What an ARN-typed input member of this service NAMES, as the model documents that member.
///
/// One admission check for every such member ([`input_arn_refusal`]), so no two operations
/// can disagree about which ARNs a member admits or how the refusal is worded.
#[derive(Debug, Clone, Copy)]
pub enum ArnMember<'a> {
    /// A member documented as the ARN of a channel (`ChannelArn`).
    Channel(&'a str),
    /// A `ChannelFlowArn` (`ChannelFlowArn`), on any operation that takes one.
    ChannelFlow(&'a str),
    /// A member documented as the ARN of an app instance identity: `MemberArn`,
    /// `ChannelModeratorArn`, `AppInstanceUserArn`, a `SearchChannels` field value.
    Identity(&'a str),
    /// The `x-amz-chime-bearer` header as the request carried it — `None` when it carried
    /// none, which is a bearer the service cannot resolve either.
    Bearer(Option<&'a str>),
}

impl ArnMember<'_> {
    /// The sentence a refusal of THIS member states for a value inside this service's
    /// app-instance scope that names the wrong KIND there.
    ///
    /// The API words a sentence for two kinds: an app instance IDENTITY, which the members
    /// documented as `AppInstanceUserArn`s need, and a CHANNEL, which is the kind named for
    /// every other member of this slice — the channel is the resource those requests
    /// address, and the API words no sentence of its own for a channel flow.
    fn kind_message(self) -> &'static str {
        match self {
            Self::Identity(_) => INVALID_APP_INSTANCE_USER_ARN_MESSAGE,
            Self::Channel(_) | Self::ChannelFlow(_) | Self::Bearer(_) => {
                INVALID_CHANNEL_ARN_MESSAGE
            }
        }
    }
}

/// The refusal class an unadmissible input ARN owes: the error SHAPE and `Code` differ by
/// what the member is, so the handler that raises it maps this onto the variant its own
/// model declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputArnRefusal {
    /// The modelled `BadRequestException`, HTTP 400, `Code` `BadRequest`.
    BadRequest(&'static str),
    /// The modelled `UnauthorizedClientException`, HTTP 401, `Code` `Unauthorized`.
    UnauthorizedClient(&'static str),
}

/// The refusal the first member of `members` that cannot name its documented resource KIND
/// owes, or `None` when every one of them can.
///
/// Read FIRST by every handler that takes such a member, before the request's resources are
/// resolved and before any permission decision: a value that cannot name the kind its
/// member addresses is a defect in the request, not an access decision about a resource.
#[must_use]
pub fn input_arn_refusal(members: &[ArnMember<'_>]) -> Option<InputArnRefusal> {
    members.iter().find_map(|member| match *member {
        // A member documented as a CHANNEL's ARN names that kind whatever its value reads
        // as: the value had to name a channel, so the channel is the kind the refusal
        // states.
        ArnMember::Channel(arn) => (!names_channel(arn))
            .then_some(InputArnRefusal::BadRequest(INVALID_CHANNEL_ARN_MESSAGE)),
        ArnMember::ChannelFlow(arn) => (!names_channel_flow(arn))
            .then(|| InputArnRefusal::BadRequest(unadmitted_arn(*member, arn))),
        ArnMember::Identity(arn) => (!names_app_instance_identity(arn))
            .then(|| InputArnRefusal::BadRequest(unadmitted_arn(*member, arn))),
        ArnMember::Bearer(bearer) => bearer
            .is_none_or(|arn| !names_app_instance_identity(arn))
            .then_some(InputArnRefusal::UnauthorizedClient(INVALID_BEARER_MESSAGE)),
    })
}

/// The sentence a value that cannot name the kind `member` addresses is refused with.
///
/// Three readings, because the three say different things to the caller:
///
/// * a value that names no resource in this service's APP-INSTANCE SCOPE at all — one
///   without even the six colon-separated fields an ARN is written with
///   ([`::service_common::arn::has_arn_fields`]), one of another vendor, or one of this
///   family that hangs off no app instance — takes the generic [`INVALID_ARN_MESSAGE`],
///   which names no kind, because every resource this service addresses hangs off an app
///   instance and the value names none of them;
/// * a value inside that scope that names a CHANNEL takes [`INVALID_CHANNEL_ARN_MESSAGE`]
///   whatever member carried it, so a caller that put a channel's ARN where another kind
///   belongs is told which kind it supplied;
/// * every other value inside that scope takes the sentence for the kind the MEMBER needs
///   ([`ArnMember::kind_message`]).
fn unadmitted_arn(member: ArnMember<'_>, arn: &str) -> &'static str {
    if !addresses_app_instance_scope(arn) {
        return INVALID_ARN_MESSAGE;
    }
    if names_a_channel(arn) {
        INVALID_CHANNEL_ARN_MESSAGE
    } else {
        member.kind_message()
    }
}

/// Whether `arn` names a resource in this service's APP-INSTANCE SCOPE: an ARN of this
/// family whose resource field is the app instance itself or something under it.
///
/// Every resource this service addresses — a channel, a channel flow, an identity — hangs
/// off an app instance, so a value outside that scope names none of the kinds it could have
/// meant, which is what the refusal for it states.
fn addresses_app_instance_scope(arn: &str) -> bool {
    ::service_common::arn::has_arn_fields(arn)
        && ::service_common::arn::vendor(arn) == Some(ARN_SERVICE)
        && ::service_common::arn::resource(arn)
            .is_some_and(|resource| resource.split('/').next() == Some("app-instance"))
}

/// Whether `arn`'s resource path names a CHANNEL of this family, however the rest of the
/// value reads.
///
/// Looser than [`names_channel`], which answers whether the value is a channel ARN this
/// service can RESOLVE: this one answers which kind a value the service is refusing names,
/// so a channel ARN with an empty id or a deeper path under one still reads as a channel's.
/// The kind is the resource SEGMENT, so a channel flow (`channel-flow`) is not a channel.
fn names_a_channel(arn: &str) -> bool {
    ::service_common::arn::vendor(arn) == Some(ARN_SERVICE)
        && ::service_common::arn::resource(arn)
            .is_some_and(|resource| resource.split('/').any(|segment| segment == "channel"))
}

/// The app instance identity the `x-amz-chime-bearer` header names, or the refusal an
/// unresolvable bearer owes ([`InputArnRefusal`]).
///
/// What a handler whose `ChimeBearer` member is OPTIONAL calls: the model leaves the header
/// off the required list, so the framework admits a request without one, and the bearer is
/// then one more value this service resolves — absent and present-but-naming-no-identity are
/// the SAME failure, because either way the request carries no caller the service can act
/// for.
pub fn resolved_bearer(bearer: Option<&str>) -> Result<&str, InputArnRefusal> {
    match bearer {
        Some(arn) if names_app_instance_identity(arn) => Ok(arn),
        _ => Err(InputArnRefusal::UnauthorizedClient(INVALID_BEARER_MESSAGE)),
    }
}

/// A channel flow minted by `CreateChannelFlow`: the container for the processor Lambda
/// functions messages sent to an associated channel go through.
#[derive(Debug, Clone)]
pub struct ChannelFlowRecord {
    pub arn: String,
    pub app_instance_arn: String,
    pub name: String,
    /// The processors as the caller declared them, in request order.
    pub processors: Vec<Processor>,
    pub created_millis: i64,
    pub last_updated_millis: i64,
}

impl ChannelFlowRecord {
    /// The modelled `ChannelFlow` this record describes, as `DescribeChannelFlow`
    /// returns it.
    pub fn to_channel_flow(&self) -> ChannelFlow {
        ChannelFlow {
            channel_flow_arn: Some(self.arn.clone()),
            processors: Some(self.processors.clone()),
            name: Some(self.name.clone()),
            created_timestamp: Some(date_time(self.created_millis)),
            last_updated_timestamp: Some(date_time(self.last_updated_millis)),
        }
    }

    /// The modelled `ChannelFlowSummary` this record describes, as `ListChannelFlows`
    /// returns it. The summary carries no timestamps.
    pub fn to_summary(&self) -> ChannelFlowSummary {
        ChannelFlowSummary {
            channel_flow_arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            processors: Some(self.processors.clone()),
        }
    }
}

/// A channel minted by `CreateChannel`, with the messages sent to it.
#[derive(Debug, Clone)]
pub struct ChannelRecord {
    pub arn: String,
    pub app_instance_arn: String,
    pub channel_id: String,
    pub name: String,
    /// `ChannelMode` wire value — see `CHANNEL_MODE_VALUES`.
    pub mode: String,
    /// `ChannelPrivacy` wire value — see `CHANNEL_PRIVACY_VALUES`.
    pub privacy: String,
    pub metadata: Option<String>,
    /// The identity that created the channel, which the model calls `CreatedBy`. Held as
    /// an ARN, because the `Name` the wire shape carries beside it is the identity's
    /// current one ([`identity_of`]) rather than a snapshot taken at create time.
    pub created_by_arn: String,
    pub created_millis: i64,
    pub last_updated_millis: i64,
    /// Set by the last PERSISTENT message sent to the channel; `None` until then.
    pub last_message_millis: Option<i64>,
    pub elastic_channel_configuration: Option<ElasticChannelConfiguration>,
    pub expiration_settings: Option<ExpirationSettings>,
    /// The `ChannelFlowArn` of the channel flow `AssociateChannelFlow` associated with
    /// this channel, and `None` while no flow is associated.
    ///
    /// The association is held HERE, on the channel, rather than as a list on the channel
    /// flow: a channel carries at most one channel flow — the wire `Channel` has a single
    /// `ChannelFlowArn` and the association is addressed as one sub-resource of the
    /// channel (`PUT /channels/{ChannelArn}/channel-flow`) — so one owner of the fact
    /// means `DescribeChannel` and `ListChannelsAssociatedWithChannelFlow` can never
    /// disagree about it, and deleting the channel takes its association with it.
    pub channel_flow_arn: Option<String>,
    /// Messages in the order they were accepted, which is ASCENDING `CreatedTimestamp`.
    pub messages: Vec<ChannelMessageRecord>,
    /// `ClientRequestToken -> MessageId` for this channel's `SendChannelMessage` calls.
    pub message_idempotency: HashMap<String, String>,
    /// The channel's members, in the order they were added — the set `SendChannelMessage`
    /// and the privacy rule read, `ListChannelMemberships` pages and `SearchChannels`
    /// matches on.
    pub memberships: Vec<ChannelMembershipRecord>,
    /// The ids of the SUB-CHANNELS this channel has, in the order they were created, which
    /// is the order `ListSubChannels` pages them in.
    ///
    /// Only an ELASTIC channel has any: a channel created without an
    /// `ElasticChannelConfiguration` never gets one, because nothing places a membership
    /// in a sub-channel of it ([`ChannelRecord::assign_sub_channel`]). How many members
    /// each one holds is counted from [`Self::memberships`]
    /// ([`ChannelRecord::membership_count_in`]), so the count a reader reports is the set
    /// of memberships the store holds and never a second tally beside it.
    ///
    /// The list cannot grow with the request stream: a sub-channel is created only to hold
    /// a membership that fits in none of the ones already here, so this list is never
    /// longer than [`MAX_MEMBERSHIPS_PER_CHANNEL`] — nor than the channel's own
    /// `MaximumSubChannels`, whichever is smaller.
    pub sub_channels: Vec<String>,
    /// The members banned from the channel, in the order they were banned.
    pub bans: Vec<ChannelBanRecord>,
    /// The channel's moderators, in the order they were added. The `AppInstanceUser` that
    /// created the channel is its first one.
    pub moderators: Vec<ChannelModeratorRecord>,
}

/// One member added to a channel by `CreateChannelMembership`.
#[derive(Debug, Clone)]
pub struct ChannelMembershipRecord {
    pub member_arn: String,
    /// `ChannelMembershipType` wire value — see `CHANNEL_MEMBERSHIP_TYPE_VALUES`.
    pub r#type: String,
    /// The ARN of the caller that added this member, which the model calls `InvitedBy`.
    pub invited_by_arn: String,
    pub created_millis: i64,
    pub last_updated_millis: i64,
    /// What `PutChannelMembershipPreferences` last wrote for this member, and `None` while
    /// the member has set none.
    ///
    /// The preferences belong to the MEMBERSHIP rather than to the member: they are set
    /// and read per channel, so deleting the membership (a member removed, or banned)
    /// drops them with it and a membership created later starts with none.
    pub preferences: Option<ChannelMembershipPreferences>,
    /// The SUB-CHANNEL this membership was placed in, and `None` on a channel that has no
    /// sub-channels — every channel created without an `ElasticChannelConfiguration`.
    ///
    /// The placement is made ONCE, when the membership is created
    /// ([`ChannelRecord::assign_sub_channel`]), and held on the membership, so the member
    /// stays in the sub-channel it joined and every reader of the membership reports the
    /// same one.
    pub sub_channel_id: Option<String>,
}

/// One member banned from a channel by `CreateChannelBan`.
#[derive(Debug, Clone)]
pub struct ChannelBanRecord {
    pub member_arn: String,
    /// The ARN of the caller that banned the member.
    pub created_by_arn: String,
    pub created_millis: i64,
}

/// One moderator of a channel: the caller that created it, or one added by
/// `CreateChannelModerator`.
#[derive(Debug, Clone)]
pub struct ChannelModeratorRecord {
    pub moderator_arn: String,
    /// The ARN of the caller that promoted the moderator.
    pub created_by_arn: String,
    pub created_millis: i64,
}

/// One message appended to a channel by `SendChannelMessage`.
#[derive(Debug, Clone)]
pub struct ChannelMessageRecord {
    pub message_id: String,
    pub content: String,
    pub content_type: Option<String>,
    pub metadata: Option<String>,
    /// `ChannelMessageType` wire value — see `CHANNEL_MESSAGE_TYPE_VALUES`.
    pub r#type: String,
    /// `ChannelMessagePersistenceType` wire value — see
    /// `CHANNEL_MESSAGE_PERSISTENCE_TYPE_VALUES`.
    pub persistence: String,
    pub created_millis: i64,
    pub last_updated_millis: i64,
    pub last_edited_millis: Option<i64>,
    /// The ARN of the identity that sent the message, which the model calls `Sender`.
    pub sender_arn: String,
    pub redacted: bool,
    /// `ChannelMessageStatus` wire value — see `CHANNEL_MESSAGE_STATUS_VALUES`.
    pub status: String,
    pub message_attributes: Option<HashMap<String, MessageAttributeValue>>,
    pub target: Option<Vec<Target>>,
}

impl ChannelRecord {
    /// The modelled `Channel` this record describes, as `DescribeChannel` returns it.
    pub fn to_channel(&self, names: &IdentityNameDirectory) -> Channel {
        Channel {
            name: Some(self.name.clone()),
            channel_arn: Some(self.arn.clone()),
            mode: Some(self.mode.clone()),
            privacy: Some(self.privacy.clone()),
            metadata: self.metadata.clone(),
            created_by: Some(identity_of(&self.created_by_arn, names)),
            created_timestamp: Some(date_time(self.created_millis)),
            last_message_timestamp: self.last_message_millis.map(date_time),
            last_updated_timestamp: Some(date_time(self.last_updated_millis)),
            channel_flow_arn: self.channel_flow_arn.clone(),
            elastic_channel_configuration: self.elastic_channel_configuration.clone(),
            expiration_settings: self.expiration_settings.clone(),
        }
    }

    /// The modelled `ChannelSummary` this record describes, as `ListChannels` returns it.
    pub fn to_summary(&self) -> ChannelSummary {
        ChannelSummary {
            name: Some(self.name.clone()),
            channel_arn: Some(self.arn.clone()),
            mode: Some(self.mode.clone()),
            privacy: Some(self.privacy.clone()),
            metadata: self.metadata.clone(),
            last_message_timestamp: self.last_message_millis.map(date_time),
        }
    }

    /// The modelled `ChannelAssociatedWithFlowSummary` this record describes, as
    /// `ListChannelsAssociatedWithChannelFlow` returns it: the channel's own name, ARN,
    /// mode, privacy and metadata, which is every member that shape carries.
    pub fn to_associated_with_flow_summary(&self) -> ChannelAssociatedWithFlowSummary {
        ChannelAssociatedWithFlowSummary {
            name: Some(self.name.clone()),
            channel_arn: Some(self.arn.clone()),
            mode: Some(self.mode.clone()),
            privacy: Some(self.privacy.clone()),
            metadata: self.metadata.clone(),
        }
    }

    /// Whether this channel is ELASTIC: a channel created with an
    /// `ElasticChannelConfiguration` is the only kind that has sub-channels.
    pub fn is_elastic(&self) -> bool {
        self.elastic_channel_configuration.is_some()
    }

    /// Whether a request carrying `sub_channel_id` is admitted on this channel, and why it
    /// is not when it is not.
    ///
    /// `SubChannelId` is modelled OPTIONAL on every operation that takes it and addresses a
    /// SUB-CHANNEL of the channel the request names. Only an elastic channel has
    /// sub-channels, so a channel with no `ElasticChannelConfiguration` must not be given
    /// one — a verdict that depends on the RESOLVED channel and on nothing else about the
    /// request, least of all on the value supplied.
    ///
    /// One function, so every operation that accepts the member decides elasticity from the
    /// same place and refuses for the same reason.
    pub fn sub_channel_admission(
        &self,
        sub_channel_id: Option<&str>,
    ) -> Result<(), SubChannelRefusal> {
        match (sub_channel_id, self.is_elastic()) {
            // The request addresses the channel itself, which every channel is.
            (None, _) => Ok(()),
            (Some(_), false) => Err(SubChannelRefusal::NonElasticChannel),
            (Some(_), true) => Err(SubChannelRefusal::SubChannelsUnserved),
        }
    }

    /// How many of this channel's memberships were placed in `sub_channel_id`.
    ///
    /// COUNTED from the memberships themselves, so a member removed from the channel —
    /// or banned out of it — leaves its sub-channel by the same act, and the count a
    /// reader reports can never drift from the set of memberships the store holds.
    pub fn membership_count_in(&self, sub_channel_id: &str) -> usize {
        self.memberships
            .iter()
            .filter(|m| m.sub_channel_id.as_deref() == Some(sub_channel_id))
            .count()
    }

    /// The modelled `SubChannelSummary` of one of this channel's sub-channels, as
    /// `ListSubChannels` reports it: the sub-channel's id and how many members it holds.
    pub fn sub_channel_summary(&self, sub_channel_id: &str) -> SubChannelSummary {
        SubChannelSummary {
            sub_channel_id: Some(sub_channel_id.to_string()),
            membership_count: Some(
                i32::try_from(self.membership_count_in(sub_channel_id)).unwrap_or(i32::MAX),
            ),
        }
    }

    /// The SUB-CHANNEL a membership this channel is about to accept belongs to, placing it
    /// and creating a sub-channel for it when one is owed.
    ///
    /// The rule the configuration states: a sub-channel holds at most
    /// `TargetMembershipsPerSubChannel` members ("The maximum number of members allowed in
    /// a SubChannel"), the members are BALANCED across the sub-channels the channel has
    /// ("Ceil of the calculated value is used in balancing members among SubChannels of
    /// the elastic channel"), and the channel has at most `MaximumSubChannels` of them
    /// (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`). So the
    /// emptiest sub-channel still under the target takes the member — ties going to the
    /// one created first — and a new sub-channel is created only once every sub-channel the
    /// channel has is at the target. A channel with no `ElasticChannelConfiguration` has no
    /// sub-channels, so its memberships belong to the channel itself and the placement is
    /// `None`.
    ///
    /// A member that MODERATES the channel is not placed by the service: the model states
    /// that a moderator's sub-channel is the one the request names
    /// (`smithy_query(query="doc", shape="CreateChannelMembershipRequest",
    /// member="SubChannelId")` — "Only required when creating membership in a SubChannel
    /// for a moderator in an elastic channel"), so a moderator belongs to the sub-channels
    /// it joined by name and to no sub-channel the service chose for it.
    ///
    /// `minted_sub_channel_id` is the id a sub-channel created here takes; it is DROPPED
    /// when the member fits in one the channel already has, so the caller mints it before
    /// taking the channel for writing without having to know whether it will be used.
    ///
    /// Past the channel's own capacity — every one of its `MaximumSubChannels`
    /// sub-channels at the target — there is nowhere to place the member, which is the
    /// quota refusal [`ElasticChannelAtCapacity`] carries the sentence for.
    pub fn assign_sub_channel(
        &mut self,
        member_arn: &str,
        minted_sub_channel_id: String,
    ) -> Result<Option<String>, ElasticChannelAtCapacity> {
        let Some(configuration) = self.elastic_channel_configuration.as_ref() else {
            return Ok(None);
        };
        if self.is_moderator(member_arn) {
            return Ok(None);
        }
        let target = usize::try_from(configuration.target_memberships_per_sub_channel).unwrap_or(0);
        let maximum = usize::try_from(configuration.maximum_sub_channels).unwrap_or(0);
        let emptiest = self
            .sub_channels
            .iter()
            .enumerate()
            .map(|(position, sub_channel_id)| (self.membership_count_in(sub_channel_id), position))
            .min();
        if let Some((count, position)) = emptiest {
            if count < target {
                return Ok(self.sub_channels.get(position).cloned());
            }
        }
        if self.sub_channels.len() >= maximum {
            return Err(ElasticChannelAtCapacity {
                maximum_sub_channels: maximum,
                target_memberships_per_sub_channel: target,
            });
        }
        self.sub_channels.push(minted_sub_channel_id.clone());
        Ok(Some(minted_sub_channel_id))
    }

    /// Record `member_arn`'s membership of this channel, answering the SUB-CHANNEL the
    /// membership belongs to.
    ///
    /// ONE membership write, reached both by the single-member add and by each member of a
    /// BATCH add, so a member added either way lands in the same [`Self::memberships`] set
    /// — the one `DescribeChannelMembership`, `ListChannelMemberships`, `ListSubChannels`,
    /// `SearchChannels` and the privacy and send rules all read. A batch whose response
    /// reports a member as added is therefore a member the next read of the channel
    /// reports.
    ///
    /// The three rules it applies per member:
    ///
    /// * a member BANNED from the channel stays out until `DeleteChannelBan` removes the
    ///   ban, which `CreateChannelBan` documents;
    /// * the membership is a SET, so a member the channel already holds keeps the one
    ///   membership it has rather than gaining a second;
    /// * a NEW membership is placed in one of an elastic channel's sub-channels
    ///   ([`Self::assign_sub_channel`]), which is also where the two capacity refusals come
    ///   from.
    ///
    /// The answer is the sub-channel the membership sits in whether this call placed it or
    /// an earlier one did, and `None` on a channel that has no sub-channels.
    /// `minted_sub_channel_id` is the id a sub-channel created here takes, as
    /// [`Self::assign_sub_channel`] describes.
    pub fn add_membership(
        &mut self,
        member_arn: &str,
        membership_type: &str,
        invited_by_arn: &str,
        now: i64,
        minted_sub_channel_id: String,
    ) -> Result<Option<String>, MembershipRefusal> {
        if self.is_banned(member_arn) {
            return Err(MembershipRefusal::Banned);
        }
        if self.membership(member_arn).is_none() {
            if self.memberships.len() >= MAX_MEMBERSHIPS_PER_CHANNEL {
                return Err(MembershipRefusal::ChannelAtCapacity);
            }
            let sub_channel_id = self
                .assign_sub_channel(member_arn, minted_sub_channel_id)
                .map_err(MembershipRefusal::ElasticChannelAtCapacity)?;
            self.memberships.push(ChannelMembershipRecord {
                member_arn: member_arn.to_string(),
                r#type: membership_type.to_string(),
                invited_by_arn: invited_by_arn.to_string(),
                created_millis: now,
                last_updated_millis: now,
                // A new membership carries no push-notification preferences until its own
                // member sets them (`PutChannelMembershipPreferences`).
                preferences: None,
                // The sub-channel the channel's own configuration placed this member in,
                // and `None` on a channel that has no sub-channels.
                sub_channel_id,
            });
        }
        Ok(self
            .membership(member_arn)
            .and_then(|membership| membership.sub_channel_id.clone()))
    }

    /// The message with `message_id`, if this channel holds it.
    pub fn message(&self, message_id: &str) -> Option<&ChannelMessageRecord> {
        self.messages.iter().find(|m| m.message_id == message_id)
    }

    /// The membership of `member_arn`, if this channel holds one.
    pub fn membership(&self, member_arn: &str) -> Option<&ChannelMembershipRecord> {
        self.memberships
            .iter()
            .find(|m| m.member_arn == member_arn)
    }

    /// Whether `member_arn` is a member of this channel.
    pub fn is_member(&self, member_arn: &str) -> bool {
        self.membership(member_arn).is_some()
    }

    /// [`Self::membership`] for a caller that goes on to WRITE the membership it resolves
    /// — the membership's preferences, which are the member's own to set.
    pub fn membership_mut(&mut self, member_arn: &str) -> Option<&mut ChannelMembershipRecord> {
        self.memberships
            .iter_mut()
            .find(|m| m.member_arn == member_arn)
    }

    /// The moderator record of `moderator_arn`, if this channel holds one.
    pub fn moderator(&self, moderator_arn: &str) -> Option<&ChannelModeratorRecord> {
        self.moderators
            .iter()
            .find(|m| m.moderator_arn == moderator_arn)
    }

    /// Whether `moderator_arn` moderates this channel.
    pub fn is_moderator(&self, moderator_arn: &str) -> bool {
        self.moderator(moderator_arn).is_some()
    }

    /// The ban on `member_arn`, if this channel holds one.
    pub fn ban(&self, member_arn: &str) -> Option<&ChannelBanRecord> {
        self.bans.iter().find(|b| b.member_arn == member_arn)
    }

    /// Whether `member_arn` is banned from this channel.
    pub fn is_banned(&self, member_arn: &str) -> bool {
        self.ban(member_arn).is_some()
    }

    /// Whether `caller` may READ this channel's messages.
    ///
    /// The model states the rule on `CreateChannelMembership`: a PUBLIC channel's messages
    /// can be listed without a membership, a PRIVATE channel's only by its members. A
    /// moderator of the channel reads it the way a member does.
    pub fn readable_by(&self, caller: &str) -> bool {
        self.privacy != "PRIVATE" || self.is_member(caller) || self.is_moderator(caller)
    }

    /// The `Message` a read of this channel by `caller` is refused with, or `None` when
    /// the caller may read it.
    ///
    /// One function, so every reporting operation on a channel refuses for the same two
    /// reasons and words each one the same way: a member BANNED from the channel is out
    /// of it altogether, whatever the channel's privacy, and a caller that is not a member
    /// cannot read a PRIVATE one.
    pub fn read_refusal(&self, caller: &str) -> Option<&'static str> {
        if self.is_banned(caller) {
            return Some(BANNED_MESSAGE);
        }
        (!self.readable_by(caller)).then_some(INSUFFICIENT_ACCESS_MESSAGE)
    }

    /// Drop `member_arn`'s membership, answering whether this channel held one.
    pub fn remove_membership(&mut self, member_arn: &str) -> bool {
        let before = self.memberships.len();
        self.memberships.retain(|m| m.member_arn != member_arn);
        self.memberships.len() != before
    }

    /// Append `message`, recording `client_request_token` as the token that produced it.
    ///
    /// The OLDEST messages are then dropped until the channel is inside both
    /// [`MAX_MESSAGES_PER_CHANNEL`] and [`MAX_MESSAGE_BYTES_PER_CHANNEL`], and each
    /// eviction takes the `message_idempotency` record that named the evicted message
    /// with it — so neither collection grows with the request stream, and the map can
    /// never outgrow the messages it points at. Both bounds apply unconditionally; a
    /// message too large to sit inside the byte budget is refused by
    /// `SendChannelMessage` ([`MAX_MESSAGE_BYTES`]) rather than stored here, so the
    /// message just appended is always still there for the get that follows.
    pub fn append_message(
        &mut self,
        message: ChannelMessageRecord,
        client_request_token: String,
    ) {
        let message_id = message.message_id.clone();
        self.messages.push(message);
        self.message_idempotency
            .insert(client_request_token, message_id);
        while !self.messages.is_empty()
            && (self.messages.len() > MAX_MESSAGES_PER_CHANNEL
                || self.stored_bytes() > MAX_MESSAGE_BYTES_PER_CHANNEL)
        {
            let evicted = self.messages.remove(0);
            self.message_idempotency
                .retain(|_, id| *id != evicted.message_id);
        }
    }

    /// The caller-supplied bytes this channel's messages hold.
    pub fn stored_bytes(&self) -> usize {
        self.messages
            .iter()
            .map(ChannelMessageRecord::stored_bytes)
            .sum()
    }
}

impl ChannelMessageRecord {
    /// The modelled `ChannelMessage` this record describes, as `GetChannelMessage`
    /// returns it. The channel ARN is the owning channel's, which the record does not
    /// repeat.
    ///
    /// A REDACTED message carries no `Content` and no `MessageAttributes`: redaction
    /// removes what the message carried while the message itself stays in the channel.
    pub fn to_channel_message(
        &self,
        channel_arn: &str,
        names: &IdentityNameDirectory,
    ) -> ChannelMessage {
        ChannelMessage {
            channel_arn: Some(channel_arn.to_string()),
            message_id: Some(self.message_id.clone()),
            content: self.visible_content(),
            metadata: self.metadata.clone(),
            r#type: Some(self.r#type.clone()),
            created_timestamp: Some(date_time(self.created_millis)),
            last_edited_timestamp: self.last_edited_millis.map(date_time),
            last_updated_timestamp: Some(date_time(self.last_updated_millis)),
            sender: Some(identity_of(&self.sender_arn, names)),
            redacted: self.redacted,
            persistence: Some(self.persistence.clone()),
            status: Some(self.status_structure()),
            message_attributes: self.visible_attributes(),
            // No message a sub-channel holds is stored here, and a request addressing one
            // never reaches this projection ([`ChannelRecord::sub_channel_admission`]).
            sub_channel_id: None,
            content_type: self.content_type.clone(),
            target: self.target.clone(),
        }
    }

    /// The modelled `ChannelMessageSummary`, as `ListChannelMessages` returns it.
    pub fn to_summary(&self, names: &IdentityNameDirectory) -> ChannelMessageSummary {
        ChannelMessageSummary {
            message_id: Some(self.message_id.clone()),
            content: self.visible_content(),
            metadata: self.metadata.clone(),
            r#type: Some(self.r#type.clone()),
            created_timestamp: Some(date_time(self.created_millis)),
            last_updated_timestamp: Some(date_time(self.last_updated_millis)),
            last_edited_timestamp: self.last_edited_millis.map(date_time),
            sender: Some(identity_of(&self.sender_arn, names)),
            redacted: self.redacted,
            status: Some(self.status_structure()),
            message_attributes: self.visible_attributes(),
            content_type: self.content_type.clone(),
            target: self.target.clone(),
        }
    }

    /// The `Content` a reader sees: the content as sent, or none once the message was
    /// redacted.
    fn visible_content(&self) -> Option<String> {
        (!self.redacted).then(|| self.content.clone())
    }

    /// The `MessageAttributes` a reader sees, which redaction removes with the content.
    fn visible_attributes(&self) -> Option<HashMap<String, MessageAttributeValue>> {
        if self.redacted {
            return None;
        }
        self.message_attributes.clone()
    }

    /// Redact this message: its content, metadata and attributes are dropped from the
    /// store and the message itself stays in the channel, so every later reader reports
    /// the message with `Redacted` true and none of what it carried.
    pub fn redact(&mut self, now: i64) {
        self.content.clear();
        self.metadata = None;
        self.message_attributes = None;
        self.redacted = true;
        self.last_updated_millis = now;
    }

    /// This message's delivery status as the modelled structure.
    pub fn status_structure(&self) -> ChannelMessageStatusStructure {
        ChannelMessageStatusStructure {
            value: Some(self.status.clone()),
            // `Detail` carries the reason a channel flow denied or failed a message;
            // nothing in this slice can produce one.
            detail: None,
        }
    }

    /// The caller-supplied footprint this record holds, which is what
    /// [`MAX_MESSAGE_BYTES_PER_CHANNEL`] budgets. Every stored caller-supplied member is
    /// charged, `Target` included.
    pub fn stored_bytes(&self) -> usize {
        self.message_id.len()
            + message_bytes(
                &self.content,
                self.metadata.as_deref(),
                self.content_type.as_deref(),
                self.message_attributes.as_ref(),
                self.target.as_deref(),
            )
    }
}

impl ChannelMembershipRecord {
    /// The modelled `ChannelMembership`, as `DescribeChannelMembership` returns it.
    pub fn to_channel_membership(
        &self,
        channel_arn: &str,
        names: &IdentityNameDirectory,
    ) -> ChannelMembership {
        ChannelMembership {
            invited_by: Some(identity_of(&self.invited_by_arn, names)),
            r#type: Some(self.r#type.clone()),
            member: Some(identity_of(&self.member_arn, names)),
            channel_arn: Some(channel_arn.to_string()),
            created_timestamp: Some(date_time(self.created_millis)),
            last_updated_timestamp: Some(date_time(self.last_updated_millis)),
            // The sub-channel this membership was placed in, which only an ELASTIC
            // channel's memberships have ([`ChannelRecord::assign_sub_channel`]).
            sub_channel_id: self.sub_channel_id.clone(),
        }
    }

    /// The modelled `ChannelMembershipSummary`, as `ListChannelMemberships` returns it.
    pub fn to_summary(&self, names: &IdentityNameDirectory) -> ChannelMembershipSummary {
        ChannelMembershipSummary {
            member: Some(identity_of(&self.member_arn, names)),
        }
    }

    /// The modelled `ChannelMembershipForAppInstanceUserSummary`: `channel` as
    /// `ListChannels` summarises it, beside the membership this record holds on it.
    ///
    /// ONE projection, because every operation that reports a channel BY the membership an
    /// app instance identity holds on it answers with this shape — the listing of such
    /// channels and the read of one of them — so the two cannot disagree about what a row
    /// carries.
    ///
    /// `ReadMarkerTimestamp` is the instant the identity last marked the channel as read,
    /// which only `UpdateChannelReadMarker` sets; nothing in the store holds one, so the
    /// optional member carries none rather than an invented instant. `SubChannelId` is the
    /// sub-channel the membership was placed in, which only an ELASTIC channel's
    /// memberships have ([`ChannelRecord::assign_sub_channel`]) — the same value
    /// `DescribeChannelMembership` reports for it.
    pub fn to_app_instance_user_summary(
        &self,
        channel: &ChannelRecord,
    ) -> ChannelMembershipForAppInstanceUserSummary {
        ChannelMembershipForAppInstanceUserSummary {
            channel_summary: Some(channel.to_summary()),
            app_instance_user_membership_summary: Some(AppInstanceUserMembershipSummary {
                r#type: Some(self.r#type.clone()),
                read_marker_timestamp: None,
                sub_channel_id: self.sub_channel_id.clone(),
            }),
        }
    }
}

impl ChannelBanRecord {
    /// The modelled `ChannelBan`, as `DescribeChannelBan` returns it.
    pub fn to_channel_ban(
        &self,
        channel_arn: &str,
        names: &IdentityNameDirectory,
    ) -> ChannelBan {
        ChannelBan {
            member: Some(identity_of(&self.member_arn, names)),
            channel_arn: Some(channel_arn.to_string()),
            created_timestamp: Some(date_time(self.created_millis)),
            created_by: Some(identity_of(&self.created_by_arn, names)),
        }
    }

    /// The modelled `ChannelBanSummary`, as `ListChannelBans` returns it.
    pub fn to_summary(&self, names: &IdentityNameDirectory) -> ChannelBanSummary {
        ChannelBanSummary {
            member: Some(identity_of(&self.member_arn, names)),
        }
    }
}

impl ChannelModeratorRecord {
    /// The modelled `ChannelModerator`, as `DescribeChannelModerator` returns it.
    pub fn to_channel_moderator(
        &self,
        channel_arn: &str,
        names: &IdentityNameDirectory,
    ) -> ChannelModerator {
        ChannelModerator {
            moderator: Some(identity_of(&self.moderator_arn, names)),
            channel_arn: Some(channel_arn.to_string()),
            created_timestamp: Some(date_time(self.created_millis)),
            created_by: Some(identity_of(&self.created_by_arn, names)),
        }
    }

    /// The modelled `ChannelModeratorSummary`, as `ListChannelModerators` returns it.
    pub fn to_summary(&self, names: &IdentityNameDirectory) -> ChannelModeratorSummary {
        ChannelModeratorSummary {
            moderator: Some(identity_of(&self.moderator_arn, names)),
        }
    }
}

/// The `Message` this service answers an authorization refusal with.
///
/// Amazon Chime SDK Messaging words every `ForbiddenException` the same way, whatever
/// the caller's role and whichever resource it asked for — so the sentence is stated
/// ONCE here and every operation's refusal reads it, rather than each one inventing its
/// own wording. The reason a particular request was refused stays in the comment at the
/// refusal, which is where a maintainer needs it; a client branches on the `Code`, which
/// is `Forbidden`.
pub const INSUFFICIENT_ACCESS_MESSAGE: &str =
    "You do not have sufficient access to perform this action.";

/// The `Message` a request addressed by a `ChannelFlowArn` this service NEVER MINTED is
/// refused with, beside the modelled `ForbiddenException` (HTTP 403, `Code` `Forbidden`)
/// every operation that takes such a member declares.
///
/// A channel flow's ARN is its app instance's ARN extended by `/channel-flow/<id>`, so an
/// id this service never issued — one nothing created, one of another app instance, account
/// or region — resolves to no resource in any app-instance scope it holds: the service
/// answers that the ARN supplied does not resolve, which is the same sentence an
/// `AppInstanceArn` member that names no app instance is refused with
/// ([`UNRESOLVABLE_APP_INSTANCE`]), on this operation's `ForbiddenException` channel rather
/// than on a `BadRequestException`. An ARN this service DID mint keeps
/// [`INSUFFICIENT_ACCESS_MESSAGE`] instead
/// ([`ComAmazonawsChimesdkmessagingChimemessagingserviceState::resolve_channel_flow`]).
///
/// The sentence is the one Amazon Chime SDK Messaging itself returns for it (observed in
/// the AWS wire recordings this behaviour was implemented against), stated once here
/// because it is one sentence with [`UNRESOLVABLE_APP_INSTANCE`], and it names no value
/// from the request.
pub const UNMINTED_CHANNEL_FLOW_MESSAGE: &str = UNRESOLVABLE_APP_INSTANCE;

/// The `Message` a request by a member BANNED from the channel is refused with.
///
/// A ban is the one refusal this service words for its reason rather than with
/// [`INSUFFICIENT_ACCESS_MESSAGE`]: a banned member is out of the channel, so every
/// operation on it — sending a message as much as reading one — tells them the ban is
/// why.
pub const BANNED_MESSAGE: &str = "App instance user is banned from Channel.";

/// The `Message` a read of a BAN the channel does not hold is refused with, beside the
/// modelled `NotFoundException` that `DescribeChannelBan` declares.
///
/// The counterpart of [`BANNED_MESSAGE`], which the operations a banned member is refused
/// on carry: this service names the ban in both answers rather than describing the
/// request, so neither sentence carries a value from it.
pub const NOT_BANNED_MESSAGE: &str = "App instance user is not banned from the specified Channel.";

/// The `Message` a read of a MODERATOR the channel does not hold is refused with, beside
/// the modelled `NotFoundException` that `DescribeChannelModerator` declares.
///
/// Like [`NOT_BANNED_MESSAGE`], the sentence Amazon Chime SDK Messaging itself returns for
/// it (observed in the AWS wire recording this behaviour was implemented against): it
/// names neither the user nor the channel, so it is the same sentence for every caller.
pub const NOT_A_MODERATOR_MESSAGE: &str =
    "App instance user is not a moderator of the specified Channel.";

/// The `Message` a `DeleteChannelFlow` naming a channel flow that is still associated
/// with a channel is refused with, beside the modelled `ForbiddenException` (HTTP 403,
/// `Code` `Forbidden`) rather than the `ConflictException` that operation also declares.
///
/// The model states the rule on the operation itself: deleting a channel flow "works only
/// when the channel flow is not associated with any channel". The status, code and
/// sentence are the ones Amazon Chime SDK Messaging itself answers for that refusal
/// (observed in the AWS wire recording this behaviour was implemented against). The
/// sentence names no channel, so it is the same sentence however many channels carry the
/// flow and whichever they are — the listing the model points at is what reports those.
pub const CHANNEL_FLOW_STILL_ASSOCIATED_MESSAGE: &str =
    "Channel flow associated with a channel cannot be deleted.";

/// The `Message` a `DisassociateChannelFlow` naming a channel flow the channel is not
/// associated with is refused with, beside the modelled `BadRequestException`.
///
/// The association is the sub-resource the request addresses, so a channel that carries no
/// association, or carries a DIFFERENT channel flow's, holds nothing for this request to
/// remove: the request names a channel flow that is not this channel's, which is what the
/// sentence states.
pub const CHANNEL_FLOW_NOT_ASSOCIATED_MESSAGE: &str =
    "Channel flow provided in the request is not associated with the channel.";

/// The `Message` a request that names a `SubChannelId` on a channel that is NOT elastic is
/// refused with, beside the modelled `BadRequestException` (HTTP 400, `Code` `BadRequest`)
/// that every operation accepting the member declares.
///
/// A sub-channel is a dimension only an ELASTIC channel has — one created with an
/// `ElasticChannelConfiguration` — so a channel without that configuration has no
/// sub-channel for the request to address, whatever value it supplied. The sentence is the
/// one Amazon Chime SDK Messaging itself answers for that refusal (observed in the AWS wire
/// recordings this behaviour was implemented against) and it is FIXED text: it names
/// neither the sub-channel the caller asked for nor the channel it asked on, so a client
/// that matches on it matches every such refusal.
pub const NON_ELASTIC_SUB_CHANNEL_MESSAGE: &str =
    "Non elastic channel must not specify SubChannelId.";

/// [`NON_ELASTIC_SUB_CHANNEL_MESSAGE`]'s counterpart where Amazon Chime SDK Messaging words
/// the same verdict about the CHANNEL rather than about the member supplied.
///
/// Two operations answer this sentence, each with the error class its own recording carries:
///
/// * `BatchCreateChannelMembership`, for a `SubChannelId` on a channel that carries no
///   `ElasticChannelConfiguration` — the modelled `BadRequestException` (HTTP 400, `Code`
///   `BadRequest`); the operations whose own recordings carry
///   [`NON_ELASTIC_SUB_CHANNEL_MESSAGE`] answer that sentence for the same condition;
/// * `ListSubChannels`, whose whole listing is documented over an ELASTIC channel, for a
///   channel that carries no such configuration — the modelled `ForbiddenException` (HTTP
///   403, `Code` `Forbidden`).
///
/// The sentence is likewise fixed text that names neither the sub-channel nor the channel.
pub const NON_ELASTIC_CHANNEL_ARN_MESSAGE: &str =
    "The Channel ARN supplied is not an Elastic Channel.";

/// The `ExpirationCriterion` wire value that expires a channel on the instant of its last
/// message — the one an ELASTIC channel cannot be given
/// ([`expiration_settings_refusal`]). One of the two values the modelled
/// `ExpirationCriterion` enum carries (`EXPIRATION_CRITERION_VALUES`).
pub const LAST_MESSAGE_TIMESTAMP_CRITERION: &str = "LAST_MESSAGE_TIMESTAMP";

/// The `Message` a request that would give an ELASTIC channel expiration settings keyed on
/// the channel's LAST MESSAGE is refused with, beside the modelled `BadRequestException`
/// (HTTP 400, `Code` `BadRequest`).
///
/// An elastic channel's messages belong to its sub-channels rather than to the channel
/// itself, so there is no last-message instant such a channel could be expired on: of the
/// two values the modelled `ExpirationCriterion` carries, only `CREATED_TIMESTAMP` is
/// served for an elastic channel, while a channel created without an
/// `ElasticChannelConfiguration` may be expired on either. The sentence is the one Amazon
/// Chime SDK Messaging itself answers for that refusal (observed in the AWS wire recordings
/// this behaviour was implemented against) and it is FIXED text — it spells the criterion
/// the way the service's prose does and names neither the channel nor the day count — so a
/// client that matches on it matches every such refusal.
pub const ELASTIC_LAST_MESSAGE_EXPIRATION_MESSAGE: &str =
    "Elastic channels do not support expiration settings based on LastMessageTimestamp.";

/// The sentence `settings` are refused with for a channel whose elasticity is `is_elastic`,
/// and `None` when that channel may hold them.
///
/// One function, so every operation that WRITES a channel's expiration settings — the
/// create that is given them beside the channel's elastic configuration, and the expiry
/// sub-resource's PUT, which is given them for a channel already stored — decides the pair
/// in the same place, refuses with the same sentence, and refuses BEFORE anything is
/// written: an unsupported setting the service never accepts is a setting no later read of
/// the channel can report.
#[must_use]
pub fn expiration_settings_refusal(
    is_elastic: bool,
    settings: Option<&ExpirationSettings>,
) -> Option<&'static str> {
    let expires_on_last_message = settings
        .is_some_and(|settings| settings.expiration_criterion == LAST_MESSAGE_TIMESTAMP_CRITERION);
    if is_elastic && expires_on_last_message {
        return Some(ELASTIC_LAST_MESSAGE_EXPIRATION_MESSAGE);
    }
    None
}

/// The `Message` a request addressing the membership preferences of a member of an ELASTIC
/// channel is refused with, beside the modelled `BadRequestException` (HTTP 400, `Code`
/// `BadRequest`) both operations on the sub-resource declare.
///
/// Membership preferences are not supported on elastic channels, so the sub-resource is not
/// there to be read or written for ANY member of one: the call is refused rather than
/// answered with an empty view, which a caller could not tell from a member that has set
/// none. Fixed text, with neither the channel nor the member in it.
pub const ELASTIC_CHANNEL_PREFERENCES_MESSAGE: &str =
    "Elastic channels do not support membership preferences";

/// The `Message` a request addressing the membership preferences on `channel` is refused
/// with for a channel that cannot carry them, and `None` when the channel can.
///
/// One function, so the GET and the PUT of the sub-resource weigh the same precondition on
/// the channel, before either of them decides anything about the caller or the membership:
/// the preferences of a membership of an elastic channel are not the caller's to read or to
/// write because they do not exist for any member of such a channel.
#[must_use]
pub fn channel_preferences_refusal(channel: &ChannelRecord) -> Option<&'static str> {
    channel
        .is_elastic()
        .then_some(ELASTIC_CHANNEL_PREFERENCES_MESSAGE)
}

/// Why a request addressing a membership's PREFERENCES is refused — the verdict
/// [`membership_preferences_refusal`] reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipPreferencesRefusal {
    /// The caller is BANNED from the channel, so it is out of the channel altogether and
    /// has no membership there to carry preferences.
    Banned,
    /// The request addresses the preferences of ANOTHER member, which are not the caller's
    /// to read or to write whatever role it holds on the channel.
    AnotherMember,
    /// The caller addresses its OWN preferences on a channel it is not a member of, so
    /// there is no membership of its own to carry them.
    NotAMember,
}

impl MembershipPreferencesRefusal {
    /// The `Message` this refusal carries, where `another_member` is the sentence the
    /// OPERATION states for a request that addresses another member's preferences — the
    /// service names the action it refused there, so the reading and the writing of the
    /// sub-resource each state their own.
    #[must_use]
    pub fn message(self, another_member: &'static str) -> &'static str {
        match self {
            Self::Banned => BANNED_MESSAGE,
            Self::AnotherMember => another_member,
            Self::NotAMember => INSUFFICIENT_ACCESS_MESSAGE,
        }
    }
}

/// Why a request addressing the MEMBERSHIP PREFERENCES of `member_arn` by `caller` is
/// refused, and `None` when that caller may read and write them.
///
/// The model states the rule on both operations that address the sub-resource: the member
/// "must be a member of the channel", "only the user or bot who owns the membership can
/// set preferences", callers "in the AppInstanceAdmin and channel moderator roles can't
/// set preferences for other users", and a banned user or bot cannot reach the preferences
/// of the channel it is banned from. A membership's preferences are therefore reachable by
/// exactly ONE caller — the member itself, for as long as it belongs to the channel — and
/// every other caller is refused with the modelled `ForbiddenException` (HTTP 403, `Code`
/// `Forbidden`), the only terminal client error either operation declares for a request it
/// will not serve.
///
/// One function, so the PUT and the GET of the sub-resource admit the same callers and
/// refuse the rest for the same reason.
#[must_use]
pub fn membership_preferences_refusal(
    channel: &ChannelRecord,
    member_arn: &str,
    caller: &str,
) -> Option<MembershipPreferencesRefusal> {
    if channel.is_banned(caller) {
        return Some(MembershipPreferencesRefusal::Banned);
    }
    if caller != member_arn {
        return Some(MembershipPreferencesRefusal::AnotherMember);
    }
    (!channel.is_member(member_arn)).then_some(MembershipPreferencesRefusal::NotAMember)
}

/// The `Message` a `FilterRule` this service cannot read as a push-notification filter is
/// refused with — see [`push_notification_filters`].
mod push_notification_filters;
pub use push_notification_filters::{
    push_notification_preferences_refusal, INVALID_FILTER_RULE, MAX_FILTER_RULE_BYTES,
};

/// Why a request's `SubChannelId` is not admitted on the channel it addresses —
/// [`ChannelRecord::sub_channel_admission`]'s verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubChannelRefusal {
    /// The channel carries no `ElasticChannelConfiguration`, so it has no sub-channels at
    /// all: the modelled `BadRequestException` with [`NON_ELASTIC_SUB_CHANNEL_MESSAGE`].
    NonElasticChannel,
    /// The channel IS elastic, so the request addresses ONE of its sub-channels — which
    /// nothing here serves ([`sub_channels_unserved`]).
    SubChannelsUnserved,
}

/// Why one member could not be added to a channel —
/// [`ChannelRecord::add_membership`]'s verdict.
///
/// Stated as a value rather than as one operation's error, because the same three refusals
/// are reported two ways: the single-member add FAILS the request with the modelled error
/// its class owes, while a BATCH add reports the refused member in its own `Errors` list
/// beside the members it did add. Both read the `ErrorCode` and the sentence from here, so
/// a member refused in a batch and the same member refused on its own cannot be told
/// apart by what the refusal says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipRefusal {
    /// The member names an app instance identity this emulator holds no registration of,
    /// so there is no `AppInstanceUser` or `AppInstanceBot` to make a member of anything:
    /// the family's `Forbidden` code, worded as the service words an input ARN that
    /// resolves to no identity ([`INVALID_APP_INSTANCE_USER_ARN_MESSAGE`]).
    UnregisteredMember,
    /// The member is BANNED from the channel, so it stays out until the ban is deleted:
    /// the family's `Forbidden` code, worded for the ban ([`BANNED_MESSAGE`]).
    Banned,
    /// The channel already holds as many memberships as this emulator keeps for one
    /// ([`MAX_MEMBERSHIPS_PER_CHANNEL`]): the family's `ResourceLimitExceeded`.
    ChannelAtCapacity,
    /// The channel is ELASTIC and has nowhere left to place the member
    /// ([`ElasticChannelAtCapacity`]): the family's `ResourceLimitExceeded`, worded with
    /// the capacity the caller configured.
    ElasticChannelAtCapacity(ElasticChannelAtCapacity),
}

impl MembershipRefusal {
    /// The family's `ErrorCode` this refusal carries — the `Code` of the modelled error a
    /// single-member add fails with, and the `ErrorCode` a batch add reports for the
    /// refused member (`smithy_query(query="shape", shape="ErrorCode")`).
    #[must_use]
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::UnregisteredMember | Self::Banned => "Forbidden",
            Self::ChannelAtCapacity | Self::ElasticChannelAtCapacity(_) => "ResourceLimitExceeded",
        }
    }

    /// The sentence this refusal states.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::UnregisteredMember => INVALID_APP_INSTANCE_USER_ARN_MESSAGE.to_string(),
            Self::Banned => BANNED_MESSAGE.to_string(),
            Self::ChannelAtCapacity => format!(
                "this emulator holds at most {MAX_MEMBERSHIPS_PER_CHANNEL} memberships per channel"
            ),
            Self::ElasticChannelAtCapacity(at_capacity) => at_capacity.message(),
        }
    }
}

/// The refusal a member that names no identity this emulator holds owes, and `None` for a
/// member the family's identity directory resolves.
///
/// A channel member is an `AppInstanceUser` or an `AppInstanceBot` the Chime SDK Identity
/// service created, and the record of those is the family's shared identity directory
/// ([`::service_common::chime_identity_names`]), which that service writes on every create,
/// rename and delete. So a `MemberArn` inside the identity grammar
/// ([`names_app_instance_identity`]) that the directory holds no entry for names no identity
/// at all, and there is nothing to make a member of a channel: it is refused rather than
/// written into the roster, where every later read — the membership listing, the per-member
/// reads, the membership counts and the send and privacy rules — would be computed against a
/// member that does not exist.
///
/// One function, so both writers of the membership set decide it the same way: the
/// single-member add FAILS the request with the modelled error this refusal's class owes,
/// while a BATCH add reports the member in its own `Errors` list beside the members it did
/// add ([`MembershipRefusal`]).
#[must_use]
pub fn unregistered_member_refusal(
    names: &IdentityNameDirectory,
    member_arn: &str,
) -> Option<MembershipRefusal> {
    (!names.holds(member_arn)).then_some(MembershipRefusal::UnregisteredMember)
}

/// An elastic channel with nowhere left to place a member: every one of its
/// `MaximumSubChannels` sub-channels is at its `TargetMembershipsPerSubChannel`
/// ([`ChannelRecord::assign_sub_channel`]).
///
/// The two numbers are the channel's own configuration, so the sentence states the capacity
/// the caller configured rather than a limit of this emulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElasticChannelAtCapacity {
    pub maximum_sub_channels: usize,
    pub target_memberships_per_sub_channel: usize,
}

impl ElasticChannelAtCapacity {
    /// The `Message` the quota refusal this capacity owes carries.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "The elastic channel holds its configured maximum of {} sub-channels, each at \
             its target of {} memberships.",
            self.maximum_sub_channels, self.target_memberships_per_sub_channel
        )
    }
}

/// The answer a request that addresses ONE sub-channel of an ELASTIC channel owes: HTTP
/// 501, because nothing here routes a request to a single sub-channel — an elastic channel's
/// memberships are placed in its sub-channels
/// ([`ChannelRecord::assign_sub_channel`]) and counted by `ListSubChannels`, but no
/// operation reads or writes one sub-channel's own memberships or messages.
///
/// Stated once, generically over an operation's error channel, so the honest "not written
/// yet" answer reads the same whichever operation carried the `SubChannelId` — and so it
/// can never be confused with the modelled 400 a NON-elastic channel owes
/// ([`NON_ELASTIC_SUB_CHANNEL_MESSAGE`]), which is a property of the request rather than of
/// this emulator.
pub fn sub_channels_unserved<E>(operation: &str) -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::NotImplemented(crate::scaffolded::NotImplemented {
        message: format!(
            "{operation} with a SubChannelId is not implemented in this emulator: a request \
             addressed to one sub-channel of an elastic channel is not served here"
        ),
    })
}

/// Why a `NextToken` yielded no cursor — the REASON the refusal below names.
///
/// A continuation token is a wrapped payload: it is decoded, the wrapper says which
/// envelope schema it was written under, and only then is the payload itself unsealed. A
/// token fails at exactly one of those three steps, and which one it failed at is what the
/// refusal reports — a function of the token presented, never of the rest of the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextTokenRefusal {
    /// The token's wrapper could not be decoded at all, so nothing can be read out of it.
    Decoding,
    /// The wrapper decoded, and names an envelope schema this service does not issue
    /// tokens under: the schema number the token itself carries, read as the SIGNED 16-bit
    /// integer the refusal reports it as.
    WrappingSchema(i16),
    /// The envelope is this service's, but the payload inside it is not one this store
    /// sealed — a payload assembled by the caller, altered on the way back, or sealed by
    /// another store.
    Decryption,
}

impl NextTokenRefusal {
    /// The reason clause [`pagination_token_exception`] states for this failure.
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::Decoding => "decoding error; possible tampering detected".to_string(),
            Self::WrappingSchema(schema) => format!("invalid payload wrapping schema {schema}"),
            Self::Decryption => "decryption error".to_string(),
        }
    }
}

/// The `Message` a `NextToken` this service cannot resolve is refused with, beside HTTP 400
/// `ValidationException`.
///
/// Amazon Chime SDK Messaging words this refusal "Pagination token exception in operation
/// '<OperationName>': <reason>" — the error is framework-level and in no operation's
/// modelled error set, so the form is the one the AWS wire recordings this was implemented
/// against carry. The operation is named because the same token means nothing to another
/// one, and the reason ([`NextTokenRefusal::reason`]) says HOW the token failed to yield a
/// cursor: a wrapper that does not decode, an envelope schema this service never issues,
/// or a payload this store did not seal.
pub fn pagination_token_exception(operation: &str, refusal: &NextTokenRefusal) -> String {
    format!(
        "Pagination token exception in operation '{operation}': {}",
        refusal.reason()
    )
}

/// The `Message` a request whose `@idempotencyToken` was already used for a DIFFERENT
/// request is refused with, beside the modelled `ConflictException`.
///
/// One token stands for one request: replaying it answers with the resource the first
/// request produced, and reusing it for another request is a conflict rather than a second
/// resource. Stated once here so `CreateChannel` and `SendChannelMessage` refuse a reused
/// token identically.
pub const TOKEN_CONFLICT_MESSAGE: &str =
    "The provided ClientRequestToken is already associated with an existing resource.";

/// Now, as epoch milliseconds — the resolution the restJson1 timestamps carry.
pub fn now_millis() -> i64 {
    let now = std::time::SystemTime::now();
    match now.duration_since(std::time::UNIX_EPOCH) {
        Ok(since_epoch) => i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX),
        Err(before_epoch) => -i64::try_from(before_epoch.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// Now, as epoch nanoseconds, which is what the digest behind every id this service mints
/// hashes beside its counter.
fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_nanos())
}

/// An epoch-milliseconds instant as the modelled timestamp type.
pub fn date_time(millis: i64) -> DateTime {
    DateTime::from_millis(millis)
}

/// An inbound modelled timestamp as epoch milliseconds, for range comparison.
pub fn millis_of(value: &DateTime) -> i64 {
    value
        .secs()
        .saturating_mul(1000)
        .saturating_add(i64::from(value.subsec_nanos() / 1_000_000))
}

/// The identity NAME directory this service reads an [`Identity`]'s `Name` out of.
pub type IdentityNameDirectory = ::service_common::chime_identity_names::ChimeIdentityNameDirectory;

/// The modelled `Identity` of the `AppInstanceUser` or `AppInstanceBot` `identity_arn`
/// names: its ARN, and the `Name` it is registered under.
///
/// The name is not this service's own state — an identity is registered, renamed and
/// deleted through Chime SDK Identity — so it is read from the family's shared directory
/// ([`identity_names`]) at the moment the response is built. An identity the directory
/// holds no entry for carries no name, which is what the optional member says: nothing is
/// invented for it.
pub fn identity_of(identity_arn: &str, names: &IdentityNameDirectory) -> Identity {
    Identity {
        arn: Some(identity_arn.to_string()),
        name: names.name_of(identity_arn).map(str::to_string),
    }
}

/// The envelope schema number every `NextToken` this service issues is wrapped under.
///
/// The leading two bytes of a decoded token are its envelope id, big-endian, so a reader
/// knows how to unwrap the payload behind them before touching it; a token wrapped under
/// any other number is refused as [`NextTokenRefusal::WrappingSchema`] naming the number
/// the token carried. The value is this emulator's own envelope — not an AWS-published
/// one — and it is deliberately a low number no text token can begin with, so a value a
/// caller assembled out of printable characters is reported as the unknown schema it
/// names rather than as a payload that failed to unseal.
const NEXT_TOKEN_SCHEMA: i16 = 1;

/// How many bytes the envelope id occupies at the front of a decoded token.
const NEXT_TOKEN_SCHEMA_BYTES: usize = 2;

/// Encode a pagination cursor as an opaque `NextToken`.
///
/// The token is the envelope id ([`NEXT_TOKEN_SCHEMA`]) followed by the cursor SEALED
/// under the store's own key — the workspace's one authenticated page-token payload
/// ([`::service_common::page_tokens::PageTokenKey::mint`]), whose secret is drawn from the
/// system's randomness, never leaves the process and is never reported — and the whole
/// thing rendered base64, which is the form a continuation token of this service arrives
/// in and stays inside `NextToken`'s `.*` pattern and its 2048-character bound.
///
/// Sealing it is what makes a token one this service ISSUED: no caller can produce the
/// authenticator for a position of its own, so a listing is never resumed at a page it
/// never handed out.
pub fn encode_next_token(key: ::service_common::page_tokens::PageTokenKey, cursor: &str) -> String {
    let mut wrapped = NEXT_TOKEN_SCHEMA.to_be_bytes().to_vec();
    wrapped.extend_from_slice(&key.mint(cursor));
    ::aws_smithy_types::base64::encode(wrapped)
}

/// The cursor inside a `NextToken`, or WHY the token yielded none.
///
/// The three failures are the three steps of unwrapping it, and each is reported as its
/// own [`NextTokenRefusal`]: a value whose characters are not the token encoding at all (or
/// that is too short to carry an envelope id), a value wrapped under an envelope schema this
/// service does not issue, and a payload this store's key did not seal — which is what an
/// issued token altered on the way back comes out as.
pub fn decode_next_token(
    key: ::service_common::page_tokens::PageTokenKey,
    token: &str,
) -> Result<String, NextTokenRefusal> {
    let wrapped = decode_token_bytes(token).ok_or(NextTokenRefusal::Decoding)?;
    // A value too short to carry an envelope id cannot be unwrapped at all, which is the
    // same failure as one that does not decode.
    let (envelope, payload) = wrapped
        .split_at_checked(NEXT_TOKEN_SCHEMA_BYTES)
        .ok_or(NextTokenRefusal::Decoding)?;
    let envelope: [u8; NEXT_TOKEN_SCHEMA_BYTES] =
        envelope.try_into().map_err(|_| NextTokenRefusal::Decoding)?;
    let schema = i16::from_be_bytes(envelope);
    if schema != NEXT_TOKEN_SCHEMA {
        return Err(NextTokenRefusal::WrappingSchema(schema));
    }
    key.cursor_of(payload).ok_or(NextTokenRefusal::Decryption)
}

/// The bytes a presented `NextToken` carries, or `None` for a value that is not the token
/// encoding at all.
///
/// A continuation token is base64, and the service READS both of base64's alphabets, treats
/// the trailing padding as optional and ignores the trailing bits of a final partial group:
/// `-` and `_` carry the same two values as `+` and `/`. So a token read back from a URL, or
/// one a client re-encoded, still yields the bytes it was issued as — and a
/// caller-assembled value made of those characters yields the bytes it spells, which the
/// envelope schema those bytes name is then reported on, rather than being answered as a
/// value that could not be read at all. Only a value carrying a character outside the
/// alphabet is that.
fn decode_token_bytes(token: &str) -> Option<Vec<u8>> {
    let normalized: String = token
        .chars()
        .map(|character| match character {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    ::base64::Engine::decode(&TOKEN_BASE64, normalized).ok()
}

/// How a presented `NextToken` is decoded ([`decode_token_bytes`]): base64 with its padding
/// OPTIONAL and the trailing bits of a final partial group ignored, which is what a reader
/// of a token it did not issue has to accept — the only alternative is to report a value it
/// could in fact read as unreadable.
const TOKEN_BASE64: ::base64::engine::GeneralPurpose = ::base64::engine::GeneralPurpose::new(
    &::base64::alphabet::STANDARD,
    ::base64::engine::GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(::base64::engine::DecodePaddingMode::Indifferent),
);

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsChimesdkmessagingChimemessagingserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsChimesdkmessagingChimemessagingserviceState>)
}

/// The SHARED app-instance ADMIN directory in the shared engine: call it with a
/// handler's `&*self.engine`.
///
/// An `AppInstanceAdmin` is a resource of the Chime SDK Identity service, which records
/// every promotion in ONE directory under one shared type
/// ([`::service_common::chime_app_instance_admins::AppInstanceAdminDirectory`]); this
/// service READS it, because the model reserves two of its actions for an administrator
/// of the app instance — listing an account's PRIVATE channels (`ListChannels`) and
/// deleting a channel message (`DeleteChannelMessage`). The engine keys state by TYPE, so
/// a copy of its own inside
/// [`ComAmazonawsChimesdkmessagingChimemessagingserviceState`] would never see what the
/// identity service wrote.
///
/// LOCK ORDER: a reader takes [`service_state`] first and this directory second, and
/// never the other way round, so the order cannot invert.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn app_instance_admins<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<
    ::engine::ServiceState<
        ::service_common::chime_app_instance_admins::AppInstanceAdminDirectory,
    >,
> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(
            ::engine::InMemoryEngine::state::<
                ::service_common::chime_app_instance_admins::AppInstanceAdminDirectory,
            >,
        )
}

/// The SHARED Chime TAG directory in the shared engine: call it with a handler's
/// `&*self.engine`.
///
/// A resource's tags are keyed by ARN and live in ONE directory
/// ([`::service_common::chime_tags::ChimeTagDirectory`]) rather than on the channel and
/// channel-flow records of this state struct, because the family's generic tagging routes
/// are served by one member for every member's resource: a copy inside
/// [`ComAmazonawsChimesdkmessagingChimemessagingserviceState`] would be invisible to the
/// sibling serving a tagging call, which would then report "no tags" for a channel that
/// has them.
///
/// LOCK ORDER: a writer takes [`service_state`] first and this directory second, and no
/// reader holds this one while taking another store, so the order cannot invert.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn chime_tags<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<::service_common::chime_tags::ChimeTagDirectory>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<::service_common::chime_tags::ChimeTagDirectory>)
}

/// The SHARED Chime IDENTITY NAME directory in the shared engine: call it with a handler's
/// `&*self.engine`.
///
/// The name an `AppInstanceUser` or `AppInstanceBot` is registered under is a resource of
/// the Chime SDK Identity service, which publishes it in ONE ARN-keyed directory
/// ([`::service_common::chime_identity_names::ChimeIdentityNameDirectory`]); this service
/// READS it, because every participant it reports — a channel's creator, a message's
/// sender, a member, a banned member, a moderator, an inviter — is an `Identity` of an ARN
/// and that name. The engine keys state by TYPE, so a copy of its own inside
/// [`ComAmazonawsChimesdkmessagingChimemessagingserviceState`] would never see what the
/// identity service wrote.
///
/// LOCK ORDER: a reader takes [`service_state`] first and this directory second, and never
/// the other way round, so the order cannot invert.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn identity_names<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<IdentityNameDirectory>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<IdentityNameDirectory>)
}

/// The `aws.api#service$arnNamespace` a `LambdaFunctionArn` carries, which is what
/// `service_common::arn::region_of` matches a processor's ARN against.
const LAMBDA_ARN_VENDOR: &str = "lambda";

/// What the service states when a processor's Lambda function cannot be invoked.
///
/// The REQUIREMENT for this refusal is the modelled `BadRequestException` — HTTP 400 with
/// `Code` `BadRequest` — and the sentence is the one Amazon Chime SDK Messaging itself
/// returns for it (observed in the AWS wire recording this behaviour was implemented
/// against). It names no value from the request, so it is the same sentence for every
/// caller; which processor it was is logged instead.
///
/// Read by `CreateChannelFlow` and `UpdateChannelFlow` — the two operations that declare a
/// channel flow's processors — so the two sides of one rule cannot drift.
pub const UNINVOKABLE_PROCESSOR_LAMBDA: &str =
    "One or more resource Arn provided in the request are invalid as lambda function cannot be invoked";

/// Why a channel flow cannot carry these processors as declared, or `None` when every one
/// of them names only values the model declares.
///
/// `FallbackAction` and `InvocationType` are modelled as enums but arrive as plain strings,
/// so the catalog the model declares for each is checked here rather than by the boundary
/// validator — the same reading `CreateChannel` applies to `Mode` and `Privacy`. Both
/// operations that declare a channel flow's processors (`CreateChannelFlow` and
/// `UpdateChannelFlow`) refuse on this with the modelled `BadRequestException`, so the two
/// writes of one resource accept exactly the same processor lists.
pub fn unmodelled_processor_value(processors: &[Processor]) -> Option<String> {
    for processor in processors {
        if !FALLBACK_ACTION_VALUES.contains(&processor.fallback_action.as_str()) {
            return Some(format!(
                "Processors[{}].FallbackAction must be one of {FALLBACK_ACTION_VALUES:?}; got {:?}",
                processor.name, processor.fallback_action
            ));
        }
        let invocation_type = &processor.configuration.lambda.invocation_type;
        if !INVOCATION_TYPE_VALUES.contains(&invocation_type.as_str()) {
            return Some(format!(
                "Processors[{}].Configuration.Lambda.InvocationType must be one of {INVOCATION_TYPE_VALUES:?}; got {invocation_type:?}",
                processor.name
            ));
        }
    }
    None
}

/// Why a channel flow's processors cannot be stored because one of their Lambda functions
/// cannot be resolved, or `None` when the flow may be written.
///
/// The per-processor reading is [`unresolvable_processor_lambda`]; this walks the list a
/// request declares, logs which processor failed and hands back the ONE sentence the
/// refusal carries, so `CreateChannelFlow` and `UpdateChannelFlow` resolve the same
/// processors the same way. Nothing is written when it answers `Some`.
pub async fn unresolvable_processor_lambdas(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    processors: &[Processor],
) -> Option<&'static str> {
    for processor in processors {
        let resource_arn = &processor.configuration.lambda.resource_arn;
        if let Some(reason) = unresolvable_processor_lambda(ctx, resource_arn).await {
            ::tracing::info!(
                processor = %processor.name,
                %resource_arn,
                %reason,
                "refusing the channel flow write: a processor's Lambda function could not \
                 be resolved"
            );
            return Some(UNINVOKABLE_PROCESSOR_LAMBDA);
        }
    }
    None
}

/// Why a channel flow write must refuse a processor whose Lambda function this emulator
/// cannot resolve, or `None` when the channel flow may be written.
///
/// A channel flow's processors ARE Lambda functions: Amazon Chime SDK Messaging resolves
/// `Processor.Configuration.Lambda.ResourceArn` when the flow's processors are declared —
/// not when a message is processed — and refuses the request, persisting nothing, when that
/// function cannot be invoked. Lambda is reached the way any emulated service reaches another:
/// through the in-process callback
/// ([`smithy_server_runtime::OperationContext::callback`]), so this crate names no other
/// service crate.
///
/// `None` also covers the case where this emulator has no Lambda to ask (a router with
/// only this service mounted, say): nothing is then known about the function, and a
/// refusal has to be grounded in what Lambda answered, never assumed. What this emulator
/// does NOT do is decide whether an existing function is invocable BY the Chime SDK —
/// that is a resource policy on another account's function, which nothing here can read,
/// so it is never fabricated either way.
///
/// An ARN that is not a Lambda function ARN with a Region LABEL is refused WITHOUT asking
/// anything: there is no endpoint such an ARN resolves to, so nothing about it could be
/// looked up. The Region is read through `service_common::arn::region_of`, the one owner of
/// that rule — it reports the field only when it is a Region label (`[a-z0-9-]`, bounded,
/// non-empty), precisely because the value ends up in an endpoint URL's authority. The
/// model's `LambdaFunctionArn` pattern already refuses such an ARN before this handler
/// runs, which makes this the second of two gates rather than the only one.
pub async fn unresolvable_processor_lambda(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    resource_arn: &str,
) -> Option<String> {
    let Some(region) = service_common::arn::region_of(resource_arn, LAMBDA_ARN_VENDOR) else {
        return Some(format!(
            "{resource_arn} is not a Lambda function ARN naming a Region, so no Lambda \
             function can be resolved from it"
        ));
    };
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for
        // a stalled stream, and each of those would need a sleep implementation this
        // client is not given. The same goes for caching the identity: the credentials
        // are handed over directly.
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    let answer = ::aws_sdk_lambda::Client::from_conf(config)
        .get_function()
        .function_name(resource_arn)
        .send()
        .await;
    match answer {
        // The function is there, so nothing about it is a ground to refuse on.
        Ok(_) => None,
        // Lambda says this account holds no such function: the refusal is grounded.
        Err(error) if function_is_absent(&error) => Some(format!(
            "the processor Lambda function {resource_arn} could not be resolved, so it \
             cannot be invoked to process messages"
        )),
        // Any other answer is this emulator failing to ask, not Lambda reporting a bad
        // function, so it refuses nothing — and it is worth a warning, because a
        // deployment with no Lambda to ask is one where this gate does not run.
        Err(error) => {
            ::tracing::warn!(
                %resource_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "could not resolve a channel flow processor's Lambda function; the \
                 channel flow is created without that check"
            );
            None
        }
    }
}

/// Whether a `GetFunction` failure is Lambda reporting that the function is not there,
/// rather than this emulator failing to ask.
///
/// One other service resolves a caller-supplied Lambda function the same way — see
/// `lambda_function_is_absent` in
/// `services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/src/state.rs`
/// — so the in-process client policy above and this classifier are to be MIGRATED into
/// `service-common` as one `lambda` reader, the way the ARN Region read already lives
/// there. They are left here only because this change does not own that service's issue.
fn function_is_absent(
    error: &::aws_sdk_lambda::error::SdkError<
        ::aws_sdk_lambda::operation::get_function::GetFunctionError,
        ::aws_smithy_runtime_api::client::orchestrator::HttpResponse,
    >,
) -> bool {
    error
        .as_service_error()
        .is_some_and(::aws_sdk_lambda::operation::get_function::GetFunctionError::is_resource_not_found_exception)
}
