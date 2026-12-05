// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-partnercentralanalytics-partnercentralanalytics service.
//!
//! The records here are the ONLY place a data subscription exists: every
//! implemented handler in `src/ops/` mints into this store or reads out of it,
//! so a create is observable by the next get, list or tag read, and a delete by
//! every later reader.
//!
//! # Two values are DERIVED, not stored
//!
//! `deliveryStatus` and `deliveryState` are computed from the two instants the
//! record does hold — when it was created and, if it was, when it was deleted —
//! rather than written into the record. Holding them as fields would mean two
//! places that can disagree about one subscription's lifecycle, and it would
//! make a reporting operation write to the store in order to answer. See
//! [`DataSubscription::delivery_status`] for the lifecycle the create owes the
//! clock and [`DataSubscription::delivery_state`] for the one a delete settles.
//!
//! # What this slice does not emulate
//!
//! Delivery itself: nothing writes to the caller's bucket, so
//! `deliveryCompleteness` / `deliveredThrough`, `lastDeliveryTime` and
//! `initialDeliveryProgress` are absent on every subscription, which is what the
//! model says those members mean ("Absent until the first successful
//! delivery"). The destination is likewise not probed, so no handler constructs
//! `S3AccessException` or `KmsKeyAccessException`, and authorization
//! (`AccessDeniedException`) and throttling (`TooManyRequestsException`) hold no
//! principals or rate to evaluate and are not constructed either — a reader
//! does not mistake a modelled error for reachable behaviour.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    BadRequestException, IdempotentParameterMismatchException, InternalServerException,
    ResourceNotFoundException, ServiceQuotaExceededException,
};

/// The ARN service namespace of every resource this service mints
/// (`OPERATIONS.md`: "ARN namespace: `partnercentral`").
pub const ARN_SERVICE: &str = "partnercentral";

/// The Region segment of a data subscription ARN, which `DataSubscriptionIdentifier`'s
/// own pattern spells EMPTY (`^arn:aws:partnercentral::[0-9]{12}:catalog/…`): the
/// subscription is a global Partner Central resource, so no Region names it.
pub const ARN_REGION: &str = "";

/// The ARN path segment under the catalog that every data subscription hangs
/// off, as `DataSubscriptionIdentifier`'s pattern spells it
/// (`…:catalog/(AWS|Sandbox)/ReportingData/[\w]+/DataSubscription/ds-[0-9a-z]{15}`).
pub const REPORTING_DATA_SEGMENT: &str = "ReportingData";

/// The ARN path segment that names the subscription itself, from the same pattern.
pub const DATA_SUBSCRIPTION_SEGMENT: &str = "DataSubscription";

/// The leading characters of every data subscription id this service mints
/// (`DataSubscriptionIdentifier`'s pattern ends `DataSubscription/ds-[0-9a-z]{15}`).
pub const SUBSCRIPTION_ID_PREFIX: &str = "ds-";

/// How many characters follow [`SUBSCRIPTION_ID_PREFIX`] in a minted id, from
/// that same `ds-[0-9a-z]{15}`.
pub const SUBSCRIPTION_ID_BODY_LEN: usize = 15;

/// The tag-key prefix a write may not use. `TagMap` documents it: "Keys
/// beginning with the reserved `aws:` prefix are rejected on write".
pub const RESERVED_TAG_PREFIX: &str = "aws:";

/// The most tags one data subscription holds.
///
/// `TagMap`'s own `@length(max: 50)` bounds ONE request's map, and
/// `ListTagsForResource` answers the whole accumulated map in a single required
/// `tags` member of that same shape — so 50 is the ceiling the service's own
/// contract implies per resource, and the one a merge has to respect. Without
/// it a caller could grow one subscription's map, and the process's memory,
/// without limit by repeating `TagResource` with fresh keys.
pub const MAX_TAGS_PER_RESOURCE: usize = 50;

/// The most data subscriptions this emulator holds at once, across every catalog.
///
/// A bound on how far the store can grow under repeated creates: a create past
/// it is refused with the modelled `ServiceQuotaExceededException` (HTTP 402)
/// rather than accepted, so a caller cannot grow the process's memory without
/// limit. AWS publishes its own per-dataset quota and it is not this number;
/// this is the emulator's own ceiling, chosen well above what a client script
/// needs.
pub const MAX_SUBSCRIPTIONS: usize = 200;

/// The largest page `ListDataSubscriptions` answers, which is what
/// `DataSubscriptionSummaryList`'s own `@length(max: 100)` admits in one
/// response.
pub const MAX_PAGE_SIZE: i32 = 100;

/// How long each step of the create lifecycle takes.
///
/// `CreateDataSubscription` answers a subscription that is `Initiated` — the
/// delivery pipeline is not set up yet — so the clock, not a later call, owes
/// the move through `Pending` to `Created`. This is the emulator's own span, not
/// a duration AWS documents: a caller acting straight after the create still
/// observes the transient status, and nothing sleeps for it.
pub const DELIVERY_STATUS_SPAN: Duration = Duration::from_secs(3);

/// `DeliveryState`'s value for a subscription that was deleted — "The
/// subscription was deleted and no further data is delivered."
/// (`DeliveryState$CANCELLED`). Pinned against the model's own catalog by
/// `cancelled_is_a_modelled_delivery_state` below.
pub const DELIVERY_STATE_CANCELLED: &str = "CANCELLED";

/// The lifecycle state of a data subscription (`DeliveryStatus`).
///
/// The model declares two more values, `Create_Failed` and `Delete_Failed`, for
/// a create or delete the backend could not carry out. This emulator performs
/// neither against a real bucket, so nothing here can fail that way and no
/// variant exists for them: a status a handler cannot reach is better absent
/// than present and unreachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    /// The create was accepted and delivery is not set up yet.
    Initiated,
    /// Set-up is under way.
    Pending,
    /// The subscription is set up and delivery can run.
    Created,
    /// The subscription was deleted.
    Deleted,
}

impl DeliveryStatus {
    /// The value this status serializes as.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Initiated => "Initiated",
            Self::Pending => "Pending",
            Self::Created => "Created",
            Self::Deleted => "Deleted",
        }
    }
}

/// A data subscription, as `CreateDataSubscription` persisted it and the
/// reporting operations render it.
///
/// Subscriptions are immutable (`CreateDataSubscription`: "Subscriptions are
/// immutable; delete and recreate to change one"), so the only members a later
/// call changes are the tags and the delete instant.
#[derive(Debug, Clone)]
pub struct DataSubscription {
    /// `dataSubscriptionIdentifier`: this subscription's ARN, built by
    /// [`subscription_arn`] from the catalog, the dataset and [`Self::subscription_id`].
    pub arn: String,
    /// The `ds-…` id segment of [`Self::arn`], which is also this subscription's
    /// pagination cursor.
    pub subscription_id: String,
    /// `catalog` — `AWS` or `Sandbox`, as the request sent it.
    pub catalog: String,
    pub dataset_name: String,
    /// `deliveryMethod`, which `DeliveryMethod` declares one value for (`S3`).
    pub delivery_method: String,
    pub s3_arn: String,
    pub kms_key_arn: String,
    pub create_timestamp: SystemTime,
    /// `deleteTimestamp` — set by `DeleteDataSubscription`, and "Present only on
    /// deleted subscriptions".
    pub delete_timestamp: Option<SystemTime>,
    /// The tags of the create plus every later `TagResource`.
    pub tags: BTreeMap<String, String>,
    /// Mint order within this store, so a list page is answered in creation
    /// order and resumes deterministically. Not on the wire.
    pub sequence: u64,
}

impl DataSubscription {
    /// Whether this subscription has been deleted. A deleted subscription stays
    /// in the store — `GetDataSubscription` still returns it — and drops out of
    /// `ListDataSubscriptions`.
    pub fn is_deleted(&self) -> bool {
        self.delete_timestamp.is_some()
    }

    /// `deliveryStatus` at `now`.
    ///
    /// `Deleted` once the subscription has been deleted, which is terminal.
    /// Otherwise the create's own lifecycle, which the CLOCK advances: the
    /// create answers `Initiated`, one [`DELIVERY_STATUS_SPAN`] later the
    /// subscription is `Pending`, and one span after that it is `Created`. The
    /// value is computed from the stored instants, so it is the same for every
    /// reader at the same moment and no read has to write it.
    pub fn delivery_status(&self, now: SystemTime) -> DeliveryStatus {
        if self.is_deleted() {
            return DeliveryStatus::Deleted;
        }
        let elapsed = now
            .duration_since(self.create_timestamp)
            .unwrap_or(Duration::ZERO);
        if elapsed >= DELIVERY_STATUS_SPAN.saturating_mul(2) {
            DeliveryStatus::Created
        } else if elapsed >= DELIVERY_STATUS_SPAN {
            DeliveryStatus::Pending
        } else {
            DeliveryStatus::Initiated
        }
    }

    /// `deliveryState`, the subscriber's view of whether data is arriving.
    ///
    /// [`DELIVERY_STATE_CANCELLED`] once the subscription is deleted. Absent
    /// otherwise: this emulator delivers nothing to the caller's bucket, so it
    /// cannot determine the state of a live subscription, and the member is
    /// documented "Absent when the service cannot determine it".
    pub fn delivery_state(&self) -> Option<&'static str> {
        self.is_deleted().then_some(DELIVERY_STATE_CANCELLED)
    }
}

/// The `CreateDataSubscription` parameters one `clientToken` was used with.
///
/// `ClientToken`'s own documentation states the rule this value serves:
/// "Reusing a token within 24 hours with the same parameters returns the
/// original subscription; reusing it with different parameters is rejected."
/// The tags held here are the ones the CREATE carried, not the ones the
/// subscription holds now, so a later `TagResource` does not turn a faithful
/// replay of the create into an idempotency mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateParameters {
    pub catalog: String,
    pub dataset_name: String,
    pub delivery_method: String,
    pub s3_arn: String,
    pub kms_key_arn: String,
    pub tags: BTreeMap<String, String>,
}

/// What a `clientToken` already used on a successful create resolves to: the
/// parameters it was used with, and the subscription it minted.
#[derive(Debug, Clone)]
pub struct IdempotentCreate {
    pub parameters: CreateParameters,
    pub arn: String,
}

/// Per-service state for com-amazonaws-partnercentralanalytics-partnercentralanalytics. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState {
    /// Every data subscription this emulator holds, deleted ones included,
    /// keyed by its ARN — which is the identifier every operation names one by.
    pub subscriptions: BTreeMap<String, DataSubscription>,
    /// The creates each `clientToken` has already served, keyed by the catalog
    /// the token was used in and the token itself.
    ///
    /// Bounded by the same ceiling as `subscriptions`: an entry is written only
    /// by a create that stored a subscription, and a create past
    /// [`MAX_SUBSCRIPTIONS`] is refused before either map is touched.
    pub client_tokens: BTreeMap<(String, String), IdempotentCreate>,
    /// Monotonic mint counter. Never decreases, so an id is never reused after a
    /// delete.
    minted: u64,
}

impl ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState {
    /// The next mint sequence number: unique within this store for the life of
    /// the process.
    pub fn next_sequence(&mut self) -> u64 {
        self.minted = self.minted.wrapping_add(1);
        self.minted
    }

    /// Mint a fresh subscription id for `sequence`: `ds-` and 15 characters from
    /// `^[0-9a-z]{15}$`, distinct for distinct sequence numbers.
    pub fn mint_subscription_id(sequence: u64) -> String {
        format!(
            "{SUBSCRIPTION_ID_PREFIX}{}",
            base36_fixed(mix64(sequence), SUBSCRIPTION_ID_BODY_LEN)
        )
    }

    /// The subscription `identifier` names in `catalog`, if this store holds it.
    ///
    /// The catalog is checked as well as the ARN: `catalog` is its own
    /// `@required` member on every operation, and a subscription of the other
    /// catalog is not one this request named.
    pub fn subscription(&self, catalog: &str, identifier: &str) -> Option<&DataSubscription> {
        self.subscriptions
            .get(identifier)
            .filter(|subscription| subscription.catalog == catalog)
    }

    /// The same subscription, for mutation.
    pub fn subscription_mut(
        &mut self,
        catalog: &str,
        identifier: &str,
    ) -> Option<&mut DataSubscription> {
        self.subscriptions
            .get_mut(identifier)
            .filter(|subscription| subscription.catalog == catalog)
    }

    /// Whether the store is full, which is what makes a further create a
    /// modelled quota refusal rather than unbounded growth.
    pub fn at_quota(&self) -> bool {
        self.subscriptions.len() >= MAX_SUBSCRIPTIONS
    }

    /// Every subscription of `catalog` that is not deleted, in creation order —
    /// which is what `ListDataSubscriptions` pages over ("Deleted subscriptions
    /// are not listed").
    pub fn listed_subscriptions(&self, catalog: &str) -> Vec<&DataSubscription> {
        let mut listed: Vec<&DataSubscription> = self
            .subscriptions
            .values()
            .filter(|subscription| subscription.catalog == catalog && !subscription.is_deleted())
            .collect();
        listed.sort_by_key(|subscription| subscription.sequence);
        listed
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState>)
}

// ---------------------------------------------------------------------------
// Identifiers and wire values
// ---------------------------------------------------------------------------

/// The ARN of a data subscription, through the one ARN builder the framework
/// vends, so the account segment is the canonical emulator account and no
/// handler writes an ARN literal.
///
/// Every segment comes from the request or from the store: the catalog and the
/// dataset the create asked for, and the id this store minted.
pub fn subscription_arn(catalog: &str, dataset_name: &str, subscription_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        ARN_REGION,
        &format!(
            "catalog/{catalog}/{REPORTING_DATA_SEGMENT}/{dataset_name}/\
             {DATA_SUBSCRIPTION_SEGMENT}/{subscription_id}"
        ),
    )
}

/// A `SystemTime` as a modelled `Timestamp`, at millisecond precision.
pub fn as_date_time(time: SystemTime) -> ::aws_smithy_types::DateTime {
    let millis = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    ::aws_smithy_types::DateTime::from_millis(millis)
}

/// The dataset a request named, as one identifier an audit record can carry
/// before any subscription id exists for it.
pub fn dataset_resource(catalog: &str, dataset_name: &str) -> String {
    format!("catalog/{catalog}/{REPORTING_DATA_SEGMENT}/{dataset_name}")
}

/// The tracing target every audit record this service emits carries.
pub const AUDIT_TARGET: &str = "emulator::audit";

/// Emit the structured audit record a state-changing operation owes: the
/// operation, the resource it changed, how the call ended, the Region it was
/// signed for and the access key id the caller presented. The subscriber stamps
/// the time.
///
/// Only identifiers are recorded. The signature, the secret, the request body,
/// the tag keys and values and every other header stay out of it, so a record
/// can never be the thing that leaks a credential or the caller's data.
pub fn audit(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
    outcome: &str,
) {
    let headers = &ctx.parts().headers;
    ::tracing::info!(
        target: AUDIT_TARGET,
        operation,
        resource,
        outcome,
        region = %request_region(headers),
        access_key_id = %::engine::extract_akid(headers),
        "PartnerCentral Analytics state change"
    );
}

/// The Region the request's SigV4 credential scope names, for attribution in an
/// audit record; empty when the request presented no scope.
///
/// No ARN this service mints carries a Region ([`ARN_REGION`]), so this value
/// never reaches a response — a crafted `Authorization` header cannot steer a
/// stored identifier.
fn request_region(headers: &::http::HeaderMap) -> String {
    ::emulator_server::sigv4_credential_scope(headers)
        .map(|scope| scope.region)
        .unwrap_or_default()
}

/// The alphabet a minted subscription id is rendered in — exactly the
/// characters `ds-[0-9a-z]{15}` admits after the prefix.
const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// SplitMix64's finalizer: a bijection on `u64`, so distinct mint counters
/// always give distinct ids while the rendered id carries no readable sequence
/// number. The store keeps the sequence itself for ordering.
fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Render `value` in base36, zero-padded to exactly `len` characters.
///
/// 36^13 already exceeds `u64::MAX`, so a 15-character rendering of a `u64`
/// loses nothing: the mapping stays injective and the result matches
/// `^[0-9a-z]+$`.
fn base36_fixed(mut value: u64, len: usize) -> String {
    let mut out = vec![b'0'; len];
    for slot in out.iter_mut().rev() {
        let digit = usize::try_from(value % 36).unwrap_or(0);
        *slot = BASE36.get(digit).copied().unwrap_or(b'0');
        value /= 36;
    }
    String::from_utf8(out).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

/// Whether `key` uses the prefix `TagMap` reserves ("Keys beginning with the
/// reserved `aws:` prefix are rejected on write").
///
/// Compared without regard to ASCII case: the prefix is reserved however it is
/// spelled, so `AWS:` is no more available to a caller than `aws:` is.
pub fn is_reserved_tag_key(key: &str) -> bool {
    key.len() >= RESERVED_TAG_PREFIX.len()
        && key
            .get(..RESERVED_TAG_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_TAG_PREFIX))
}

/// The first tag key of `tags` that uses the reserved prefix, in key order so
/// one request is always refused for the same key.
pub fn reserved_tag_key<'a, I>(tags: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a String>,
{
    let mut reserved: Vec<&str> = tags
        .into_iter()
        .map(String::as_str)
        .filter(|key| is_reserved_tag_key(key))
        .collect();
    reserved.sort_unstable();
    reserved.first().copied()
}

/// How many tags a resource holding `held` would hold after `incoming` is
/// merged into it — a key present in both is one tag, not two.
pub fn merged_tag_count(
    held: &BTreeMap<String, String>,
    incoming: &BTreeMap<String, String>,
) -> usize {
    held.len()
        + incoming
            .keys()
            .filter(|key| !held.contains_key(key.as_str()))
            .count()
}

/// The modelled 400 for a tag write that would leave a subscription holding
/// more tags than [`MAX_TAGS_PER_RESOURCE`].
///
/// The message states the ceiling and the count the request would have left
/// behind, both read off the store and the request, so a caller can fix the
/// request from it alone.
pub fn too_many_tags(merged: usize) -> BadRequestException {
    BadRequestException {
        message: Some(format!(
            "a data subscription holds at most {MAX_TAGS_PER_RESOURCE} tags; this request would \
             leave it with {merged}"
        )),
    }
}

/// A stored tag map as the wire carries `tags`.
pub fn wire_tags(tags: &BTreeMap<String, String>) -> ::std::collections::HashMap<String, String> {
    tags.iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// A request's `tags` map as the store holds it: key order, so two requests
/// carrying the same tags compare equal whatever order they arrived in.
pub fn stored_tags(
    tags: Option<&::std::collections::HashMap<String, String>>,
) -> BTreeMap<String, String> {
    tags.map(|tags| {
        tags.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    })
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Paging
// ---------------------------------------------------------------------------

/// Where one page of a list begins and ends in the filtered, ordered items, and
/// the `nextToken` that resumes after it.
#[derive(Debug, Clone)]
pub struct Page {
    /// Index of the first item on this page.
    pub start: usize,
    /// Index one past the last item on this page.
    pub end: usize,
    /// `nextToken`, absent on the last page.
    pub next_token: Option<String>,
}

/// One page of a `@paginated` list over `cursors`, which are the subscription
/// ids of the items the filters kept, in the order the list answers them.
///
/// `nextToken` is the id the next page starts at: the only cursor this store has
/// that survives concurrent writes, and `ds-…` satisfies `NextToken`'s
/// `^[A-Za-z0-9+/=_-]+$`. A token naming no kept item was never issued for this
/// query, so this answers `None` and the caller is told so rather than silently
/// served the whole collection from the start. `maxResults` is clamped to
/// [`MAX_PAGE_SIZE`], which is the longest `dataSubscriptions` list the model
/// admits, and an absent one asks for a full page.
pub fn page(cursors: &[String], next_token: Option<&str>, max_results: Option<i32>) -> Option<Page> {
    let start = match next_token {
        Some(token) => cursors.iter().position(|cursor| cursor == token)?,
        None => 0,
    };
    let limit = usize::try_from(max_results.map_or(MAX_PAGE_SIZE, |value| value.clamp(1, MAX_PAGE_SIZE)))
        .unwrap_or(1);
    let end = start.saturating_add(limit).min(cursors.len());
    Some(Page {
        start,
        end,
        next_token: cursors.get(end).cloned(),
    })
}

// ---------------------------------------------------------------------------
// The modelled refusals these operations answer with
// ---------------------------------------------------------------------------

/// The modelled 500 for a request that could not reach this service's store.
pub fn state_unavailable() -> InternalServerException {
    InternalServerException {
        message: Some(
            "the PartnerCentral Analytics state store is unavailable".to_string(),
        ),
    }
}

/// The modelled 404 for an identifier that names no data subscription in the
/// catalog the request asked about.
///
/// The message names the identifier and the catalog the request sent, which is
/// what the caller can act on.
pub fn subscription_not_found(catalog: &str, identifier: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(format!(
            "no data subscription {identifier} in catalog {catalog}"
        )),
    }
}

/// The modelled 400 for a tag write using the reserved key prefix.
pub fn reserved_tag_key_refused(key: &str) -> BadRequestException {
    BadRequestException {
        message: Some(format!(
            "tag key {key} is not valid: keys beginning with the reserved prefix \
             {RESERVED_TAG_PREFIX} cannot be created or modified"
        )),
    }
}

/// The modelled 400 for a `nextToken` this query never issued.
pub fn unknown_next_token(token: &str) -> BadRequestException {
    BadRequestException {
        message: Some(format!(
            "nextToken {token} was not issued for this request's catalog"
        )),
    }
}

/// The modelled 402 for a create past this emulator's store ceiling.
pub fn quota_exceeded() -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "this emulator holds at most {MAX_SUBSCRIPTIONS} data subscriptions"
        )),
    }
}

/// The modelled 409 for a `clientToken` reused with different parameters.
///
/// The wording is the model's own account of the error
/// (`IdempotentParameterMismatchException`), with the token the request sent;
/// the subscription the FIRST request minted is not named, because this request
/// has not been shown to be allowed to see it.
pub fn idempotent_parameter_mismatch(token: &str) -> IdempotentParameterMismatchException {
    IdempotentParameterMismatchException {
        message: Some(format!(
            "the clientToken {token} was used on a prior successful request with different \
             parameters"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{DELIVERY_STATE_VALUES, DELIVERY_STATUS_VALUES};

    #[test]
    fn cancelled_is_a_modelled_delivery_state() {
        assert!(
            DELIVERY_STATE_VALUES.contains(&DELIVERY_STATE_CANCELLED),
            "DELIVERY_STATE_CANCELLED must be one of {DELIVERY_STATE_VALUES:?}"
        );
    }

    #[test]
    fn every_delivery_status_this_slice_answers_is_modelled() {
        for status in [
            DeliveryStatus::Initiated,
            DeliveryStatus::Pending,
            DeliveryStatus::Created,
            DeliveryStatus::Deleted,
        ] {
            assert!(
                DELIVERY_STATUS_VALUES.contains(&status.as_wire()),
                "{status:?} serializes as {:?}, which is not one of {DELIVERY_STATUS_VALUES:?}",
                status.as_wire()
            );
        }
    }

    #[test]
    fn minted_ids_match_the_modelled_identifier_shape_and_never_repeat() {
        let mut state = ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState::default();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..1_000 {
            let sequence = state.next_sequence();
            let id =
                ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState::mint_subscription_id(
                    sequence,
                );
            let body = id
                .strip_prefix(SUBSCRIPTION_ID_PREFIX)
                .unwrap_or_else(|| panic!("id {id} must start with {SUBSCRIPTION_ID_PREFIX}"));
            assert_eq!(
                body.len(),
                SUBSCRIPTION_ID_BODY_LEN,
                "id {id} must carry {SUBSCRIPTION_ID_BODY_LEN} characters after the prefix"
            );
            assert!(
                body.bytes()
                    .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
                "id {id} must match ^ds-[0-9a-z]{{15}}$"
            );
            assert!(seen.insert(id.clone()), "id {id} was minted twice");
        }
    }
}
