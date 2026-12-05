// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-pinpointsmsvoice-pinpointsmsvoice service.
//!
//! One store per service, reached by every handler through [`service_state`]. The
//! records here mirror the Smithy model's optionality exactly (an absent member stays
//! absent, it is not defaulted on the way in), so a destination read back through
//! `GetConfigurationSetEventDestinations` carries precisely the members
//! `CreateConfigurationSetEventDestination` was given.
//!
//! ## Regions
//!
//! This is a REGIONAL service: the region a request is signed for selects which
//! configuration sets it can see and address, so a set created through one region's
//! endpoint is reported, resolved, changed and deleted only by requests signed for that
//! same region. The store therefore holds one [`RegionConfigurationSets`] partition per
//! region, reached with [`request_region`], instead of one flat map keyed by the bare
//! name. What the ACCOUNT holds whatever region it is addressed in — the legacy-surface
//! entitlement, the page-token key and the send log — stays above the partitions.
//!
//! A record of something a request DID therefore has to say which region it did it in: a
//! `ConfigurationSetName` is the identity of a set only together with a region, so the send
//! log's records each carry the region their request was signed for
//! ([`SentVoiceMessage::region`]) and one region's sends are read with
//! [`ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState::sent_messages_in`]. The log itself
//! stays ABOVE the partitions because its bound is the account's: `MAX_RECORDED_VOICE_MESSAGES`
//! caps how many records the store keeps whatever regions they were signed for, and keeping
//! that cap means evicting the oldest record of the account, which one chronological sequence
//! is what makes possible.
//!
//! ## Bounds
//!
//! Every collection here is bounded at the handler that grows it, so no sequence of
//! requests can grow this store without limit:
//!
//! * configuration sets — `MAX_CONFIGURATION_SETS` in `ops::create_configuration_set`,
//!   counted across every region ([`ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState::configuration_set_count`]),
//!   past which the create is refused with `LimitExceededException` (HTTP 412). Counting
//!   the whole store rather than one partition is what keeps that one bound the ceiling
//!   on the heap however many regions a caller signs for; a partition is created only by
//!   a create and dropped as soon as its last set is deleted, so the store holds no more
//!   partitions than sets.
//! * `ConfigurationSet::event_destinations` —
//!   `MAX_EVENT_DESTINATIONS_PER_CONFIGURATION_SET` in
//!   `ops::create_configuration_set_event_destination`, same refusal; together the two
//!   bound the sets x destinations product one caller can reach.
//! * `sent_messages` — `MAX_RECORDED_VOICE_MESSAGES` in `ops::send_voice_message`, with
//!   oldest-first eviction, because AWS caps no account's message count so a send must
//!   not be refused for a bound on the emulator's own record.
//!
//! `ops::list_configuration_sets` bounds the RESPONSE the same way, with
//! `DEFAULT_PAGE_SIZE` and `MAX_PAGE_SIZE`.

use std::collections::BTreeMap;
use std::time::SystemTime;

/// What an accepted voice message PUBLISHES about itself: the call events a send reports on
/// the event destinations of the configuration set it named, and the hand-over each
/// destination kind takes them through.
pub mod voice_events;

/// The workspace's one way of telling a continuation token a store ISSUED from one a
/// caller assembled; re-exported so the listing that mints and verifies tokens names
/// this module's key rather than reaching across the crate boundary itself.
pub use ::service_common::page_tokens::PageTokenKey;

/// Per-service state for com-amazonaws-pinpointsmsvoice-pinpointsmsvoice. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState {
    /// One partition of configuration sets per region something is stored in, reached
    /// through [`Self::region`], [`Self::region_mut`] and [`Self::region_entry`].
    ///
    /// Private, because WHICH partition a request may observe is not a handler's choice:
    /// it is the region the request is signed for ([`request_region`]), and the methods
    /// above are the only way in. A `BTreeMap` so the store has one stable order whatever
    /// order regions were first written in.
    regions: BTreeMap<String, RegionConfigurationSets>,
    /// Whether the account this emulator serves holds the entitlement this legacy API's
    /// RESOURCE-SCOPED actions need (`ops::types::authorization` states the rule and the
    /// refusal; `ops::list_configuration_sets`, which is account-scoped, does not consult
    /// it).
    ///
    /// `false` by default, because that is what the service answers the account this
    /// emulator serves: the entitlement is granted to an account out of band and there is
    /// no operation in this model that grants it, so nothing a caller sends can change
    /// this field. A suite that exercises what the actions DO sets it, which is also what
    /// keeps the gate out of those suites' way.
    pub legacy_surface_entitled: bool,
    /// Every voice message `SendVoiceMessage` accepted, oldest first, capped at
    /// `MAX_RECORDED_VOICE_MESSAGES` with oldest-first eviction by the handler that
    /// pushes onto it (`ops::send_voice_message`).
    ///
    /// One sequence over the account, each record naming the region its send was signed
    /// for ([`SentVoiceMessage::region`]), so what one region sent is
    /// [`Self::sent_messages_in`] and the account-wide cap can evict the oldest record
    /// there is.
    pub sent_messages: Vec<SentVoiceMessage>,
    /// The secret every `NextToken` this store's listing hands out is authenticated
    /// under — one key per store, drawn from the system's randomness when the store is
    /// created, never derived from a request and never reported.
    ///
    /// Private, reached through [`page_token_key`](
    /// ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState::page_token_key): what a
    /// listing needs is to mint and to verify, not to read the secret out.
    page_token_key: PageTokenKey,
}

impl ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState {
    /// The key this store's page tokens are minted and verified under.
    ///
    /// `Copy`, so a listing takes the key off the store and goes on to borrow the
    /// records it is about to report in the same call.
    pub fn page_token_key(&self) -> PageTokenKey {
        self.page_token_key
    }

    /// What a request signed for `region` may observe: that region's configuration sets,
    /// and nothing else.
    ///
    /// A region nothing was ever stored in reads as an EMPTY partition, so a read
    /// answers honestly for any region a caller signs for WITHOUT creating a partition
    /// for it.
    pub fn region(&self, region: &str) -> &RegionConfigurationSets {
        static EMPTY: ::std::sync::OnceLock<RegionConfigurationSets> =
            ::std::sync::OnceLock::new();
        self.regions
            .get(region)
            .unwrap_or_else(|| EMPTY.get_or_init(RegionConfigurationSets::default))
    }

    /// `region`'s partition for a write INSIDE a set that is already stored there, or
    /// `None` when nothing was ever stored in that region — so reaching for a set to
    /// change creates no partition, and a region holding nothing resolves every name to
    /// nothing.
    pub fn region_mut(&mut self, region: &str) -> Option<&mut RegionConfigurationSets> {
        self.regions.get_mut(region)
    }

    /// `region`'s partition for storing a NEW set in it, created when this is the first
    /// set stored in that region.
    ///
    /// The store's only growth site in the number of regions; `MAX_CONFIGURATION_SETS`,
    /// checked against [`Self::configuration_set_count`] by the create handler, is what
    /// bounds it, since a partition is dropped again as soon as its last set is removed
    /// ([`Self::remove_configuration_set`]).
    pub fn region_entry(&mut self, region: &str) -> &mut RegionConfigurationSets {
        self.regions.entry(region.to_string()).or_default()
    }

    /// Take the set named `name` out of `region`'s partition, or `None` when that region
    /// holds no such set.
    ///
    /// Dropping the partition once its last set is gone is what keeps the number of
    /// partitions bounded by the number of stored sets: an emptied region is
    /// indistinguishable from one never written in ([`Self::region`]), so removing it
    /// changes nothing a caller can observe.
    pub fn remove_configuration_set(
        &mut self,
        region: &str,
        name: &str,
    ) -> Option<ConfigurationSet> {
        let partition = self.regions.get_mut(region)?;
        let removed = partition.configuration_sets.remove(name);
        if partition.configuration_sets.is_empty() {
            self.regions.remove(region);
        }
        removed
    }

    /// The voice messages a request signed for `region` sent, oldest first.
    ///
    /// The send log is one sequence over the account ([`Self::sent_messages`]), so which
    /// region a record belongs to is the region on the record itself — the one its send
    /// was signed for — and that is also the region its `ConfigurationSetName` names a set
    /// in, resolved in [`Self::region`]'s partition for exactly that region.
    pub fn sent_messages_in<'store>(
        &'store self,
        region: &'store str,
    ) -> impl Iterator<Item = &'store SentVoiceMessage> + 'store {
        self.sent_messages
            .iter()
            .filter(move |message| message.region == region)
    }

    /// How many configuration sets the store holds across every region, which
    /// `MAX_CONFIGURATION_SETS` bounds.
    pub fn configuration_set_count(&self) -> usize {
        self.regions
            .values()
            .map(|partition| partition.configuration_sets.len())
            .sum()
    }
}

/// The configuration sets of ONE region: what a request signed for that region sees.
#[derive(Debug, Default)]
pub struct RegionConfigurationSets {
    /// This region's configuration sets, keyed by `ConfigurationSetName` — the name is
    /// unique within an account and region, so the region partition plus this key is the
    /// identity of a set.
    ///
    /// A `BTreeMap` rather than a `HashMap`: `ListConfigurationSets` pages over one
    /// region's map, and a resumable `NextToken` needs a total order that does not change
    /// between calls. Bounded across the whole store at `MAX_CONFIGURATION_SETS` by the
    /// handler that inserts into it (`ops::create_configuration_set`).
    pub configuration_sets: BTreeMap<String, ConfigurationSet>,
}

/// One configuration set and the event destinations attached to it.
#[derive(Debug, Clone)]
pub struct ConfigurationSet {
    /// The name the set was created with; also its key in
    /// [`RegionConfigurationSets::configuration_sets`].
    pub name: String,
    /// When `CreateConfigurationSet` inserted the set.
    pub created_at: SystemTime,
    /// Event destinations keyed by `EventDestinationName`, in a `BTreeMap` so
    /// `GetConfigurationSetEventDestinations` reports a stable order. Bounded at
    /// `MAX_EVENT_DESTINATIONS_PER_CONFIGURATION_SET` by the handler that inserts into
    /// it (`ops::create_configuration_set_event_destination`).
    pub event_destinations: BTreeMap<String, EventDestinationRecord>,
}

impl ConfigurationSet {
    /// A freshly created, empty configuration set named `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            created_at: SystemTime::now(),
            event_destinations: BTreeMap::new(),
        }
    }
}

/// A stored event destination: the `EventDestinationDefinition` the caller sent, plus
/// the name it was filed under.
///
/// It is a live SUBSCRIPTION, not only a record: `Enabled` and `MatchingEventTypes` decide
/// which of an accepted call's events this destination is published the records of, and the
/// three nested destinations name where those records go ([`voice_events`]).
#[derive(Debug, Clone, Default)]
pub struct EventDestinationRecord {
    /// The `EventDestinationName` used at create time, reported back as
    /// `EventDestination$Name`.
    pub name: String,
    /// `EventDestinationDefinition$Enabled`, absent when the caller omitted it.
    pub enabled: Option<bool>,
    /// `EventDestinationDefinition$MatchingEventTypes`, absent when omitted.
    pub matching_event_types: Option<Vec<String>>,
    /// `EventDestinationDefinition$CloudWatchLogsDestination`.
    pub cloud_watch_logs: Option<CloudWatchLogsDest>,
    /// `EventDestinationDefinition$KinesisFirehoseDestination`.
    pub kinesis_firehose: Option<KinesisFirehoseDest>,
    /// `EventDestinationDefinition$SnsDestination`.
    pub sns: Option<SnsDest>,
}

/// Stored form of `CloudWatchLogsDestination`.
#[derive(Debug, Clone, Default)]
pub struct CloudWatchLogsDest {
    pub iam_role_arn: Option<String>,
    pub log_group_arn: Option<String>,
}

/// Stored form of `KinesisFirehoseDestination`.
#[derive(Debug, Clone, Default)]
pub struct KinesisFirehoseDest {
    pub delivery_stream_arn: Option<String>,
    pub iam_role_arn: Option<String>,
}

/// Stored form of `SnsDestination`.
#[derive(Debug, Clone, Default)]
pub struct SnsDest {
    pub topic_arn: Option<String>,
}

/// One accepted voice message.
#[derive(Debug, Clone)]
pub struct SentVoiceMessage {
    /// The `MessageId` reported to the caller: the opaque identifier
    /// `ops::send_voice_message` minted from the system's randomness, unique across this
    /// emulator's lifetime and reporting nothing about this store.
    pub message_id: String,
    /// The region the send was signed for ([`request_region`]), which is the region every
    /// region-scoped name on this record is resolved in — so a recorded
    /// [`Self::configuration_set_name`] names the set of THIS region's partition, and the
    /// record says which region's set that is even when another region holds a set of the
    /// same name and this one holds none.
    pub region: String,
    /// The `ConfigurationSetName` the send named, absent when it named none. Resolved in
    /// [`Self::region`], never account-wide: the name is the identity of a set only within
    /// one region.
    pub configuration_set_name: Option<String>,
    pub caller_id: Option<String>,
    pub destination_phone_number: Option<String>,
    pub origination_phone_number: Option<String>,
    pub content: VoiceContentRecord,
    /// When `SendVoiceMessage` accepted the message.
    pub sent_at: SystemTime,
}

/// Stored form of `VoiceMessageContent`: whichever one of the three message bodies
/// the caller supplied.
///
/// Each body is its own `Option`, so WHICH body the request carried is recorded
/// independently of the members that body itself carried: every member of all three
/// body shapes is optional, so a body present with nothing inside it is still a body
/// the caller supplied and must not read back as no body at all.
#[derive(Debug, Clone, Default)]
pub struct VoiceContentRecord {
    /// `CallInstructionsMessageType`.
    pub call_instructions: Option<CallInstructionsRecord>,
    /// `PlainTextMessageType`.
    pub plain_text: Option<VoiceTextRecord>,
    /// `SSMLMessageType`.
    pub ssml: Option<VoiceTextRecord>,
}

/// Stored form of `CallInstructionsMessageType`, which declares the single optional
/// member `Text` — and only that member, so this is not a [`VoiceTextRecord`].
#[derive(Debug, Clone, Default)]
pub struct CallInstructionsRecord {
    pub text: Option<String>,
}

/// Stored form of the two spoken-message shapes (`PlainTextMessageType`,
/// `SSMLMessageType`), which carry the same three members.
#[derive(Debug, Clone, Default)]
pub struct VoiceTextRecord {
    pub text: Option<String>,
    pub language_code: Option<String>,
    pub voice_id: Option<String>,
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>)
}

/// The region a request carrying no SigV4 credential scope is served in.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The region the request was signed for, which is the one region its configuration sets
/// live in — or [`DEFAULT_REGION`] for a request that names none.
///
/// The scope is parsed by `emulator_server::sigv4_credential_scope`, the framework's
/// single source of SigV4-scope reading: it answers `None` for a header it cannot parse
/// rather than failing, so a request with no or a malformed authorization header is served
/// in the default region instead of being refused. Only that default lives here.
///
/// The value is a partition key of this store and nothing else — it reaches no response,
/// no ARN and no endpoint — so it is used exactly as signed.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}
