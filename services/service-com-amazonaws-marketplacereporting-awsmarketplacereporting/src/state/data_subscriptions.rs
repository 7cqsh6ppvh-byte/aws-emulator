// SPDX-License-Identifier: CC0-1.0

//! The data subscriptions this service holds: the seller half of AWS Marketplace
//! Reporting.
//!
//! `CreateDataSubscription` "creates a data subscription that delivers a seller
//! dataset to an S3 bucket in the caller's AWS account on a schedule", and
//! `GetDataSubscription`, `ListDataSubscriptions`, `DeleteDataSubscription`,
//! `TagResource`, `UntagResource` and `ListTagsForResource` all answer out of the
//! records below — so none of them can disagree about an ARN, a destination, a
//! lifecycle state, a tag or a timestamp.
//!
//! Every instant a lifecycle transition falls due at is recorded on the record and
//! compared against the emulator's own clock ([`::service_common::clock`]), never
//! the process clock, so an emulator whose clock stands still owes nothing and
//! nothing here ever sleeps. The wire timestamps a read reports are wall-clock
//! instants ([`timestamp`]), because that is what the model's `Timestamp` members
//! carry.
//!
//! The store is bounded on every axis a caller can grow: how many subscriptions
//! are live at once ([`MAX_ACTIVE_SUBSCRIPTIONS`] and, per dataset,
//! [`MAX_ACTIVE_SUBSCRIPTIONS_PER_DATASET`]), how many records are kept at all
//! ([`MAX_STORED_SUBSCRIPTIONS`]) and how many `ClientToken`s are remembered
//! ([`MAX_CLIENT_TOKENS`]).

use std::collections::BTreeMap;
use std::hash::BuildHasher;
use std::time::{Duration, Instant, SystemTime};

use ::service_common::page_tokens::{scope_digest, PageTokenKey};
use sha2::{Digest, Sha256};

use super::{ACCOUNT_ID_DIGITS, REPORTING_DATA_ARN_INFIX, REPORTING_DATA_ARN_PREFIX};
use crate::ops::types::{DataSubscriptionSummary, GetDataSubscriptionOutput};

/// How long after the call that started it each step of a subscription's delivery
/// setup falls due: `Initiated` -> `Pending` -> `Created`, the order
/// `DeliveryStatus` declares its states in.
///
/// A span this emulator chooses — nothing AWS publishes says how long setting a
/// delivery up takes — and it is never zero, so a caller that reads a
/// subscription straight after creating it still observes the transient state.
/// The instants the steps fall due are recorded on the record; nothing waits for
/// them.
pub const DELIVERY_SETUP_SPAN: Duration = Duration::from_secs(3);

/// How long a `ClientToken` keeps answering with the subscription it minted.
///
/// `CreateDataSubscriptionInput$clientToken` publishes the value: "Reusing a
/// token within 24 hours with the same parameters returns the original
/// subscription; reusing it with different parameters is rejected."
pub const CLIENT_TOKEN_VALIDITY: Duration = Duration::from_secs(24 * 60 * 60);

/// How many subscriptions of ONE seller dataset a caller may hold live at once.
///
/// `CreateDataSubscription` models `ServiceQuotaExceededException` ("Creating the
/// data subscription would exceed the per-dataset subscription quota for the
/// caller", HTTP 402) and the model publishes no number for it, so this ceiling
/// is the emulator's own: a create past it is refused with that error and nothing
/// is stored. Only subscriptions that are not deleted count, because a deleted
/// one delivers nothing.
pub const MAX_ACTIVE_SUBSCRIPTIONS_PER_DATASET: usize = 10;

/// How many subscriptions this emulator holds live at once, over the WHOLE store.
///
/// The per-dataset quota above bounds one dataset, and both the dataset and the
/// account its ARN names come from the request, so without this ceiling a caller
/// could multiply what the emulator holds by naming more of them. The same
/// modelled quota error refuses a create past it.
pub const MAX_ACTIVE_SUBSCRIPTIONS: usize = 100;

/// How many subscription records this store keeps at all.
///
/// A deleted subscription stays readable — `ListDataSubscriptions` documents it
/// ("Deleted subscriptions are not listed; use GetDataSubscription to retrieve a
/// deleted subscription by its ARN") — so without a ceiling a long-lived emulator
/// would grow one record per create forever. Past it the OLDEST deleted records
/// are released ([`DataSubscriptionStore::record`]), which a caller cannot tell
/// from a subscription AWS has aged out, and a live subscription is never
/// released, so a caller cannot lose one by creating others.
pub const MAX_STORED_SUBSCRIPTIONS: usize = 200;

/// How many `ClientToken`s this store remembers at once.
///
/// Every token is released by the clock one [`CLIENT_TOKEN_VALIDITY`] after it
/// was presented, so the map is already bounded by the creates one day serves;
/// this is the emulator's own bound for a caller that creates faster than that.
/// Past it the oldest tokens — the ones closest to lapsing anyway — are dropped,
/// which a caller cannot tell from a token whose day ran out.
pub const MAX_CLIENT_TOKENS: usize = 200;

/// How many tags one data subscription holds, as `TagMap`'s own `@length(min: 0,
/// max: 50)` publishes it. A `TagResource` that would take a subscription past it
/// is refused rather than stored, because a later `ListTagsForResource` has to
/// report the map through that same bound.
pub const MAX_TAGS_PER_SUBSCRIPTION: usize = 50;

/// The tag-key prefix AWS reserves for itself, which `tags` on both
/// `CreateDataSubscription` and `TagResource` documents as rejected: "keys
/// beginning with the reserved `aws:` prefix are rejected".
pub const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// The widest page `ListDataSubscriptions` hands back, as `maxResults`' modelled
/// `@range(min: 1, max: 100)` publishes it — and also the `@length(max: 100)` of
/// `DataSubscriptionSummaryList`. It is the page size of a listing that names no
/// `maxResults`.
pub const MAX_LISTED_SUBSCRIPTIONS_PER_PAGE: usize = 100;

/// The lifecycle state a subscription is created in, out of the six
/// `DeliveryStatus` publishes (`Initiated | Pending | Created | Create_Failed |
/// Deleted | Delete_Failed`, in that order).
pub const DELIVERY_STATUS_INITIATED: &str = "Initiated";

/// The state a subscription reaches one [`DELIVERY_SETUP_SPAN`] after it was
/// created, while its delivery is being set up. See [`DELIVERY_STATUS_INITIATED`].
pub const DELIVERY_STATUS_PENDING: &str = "Pending";

/// The state a subscription whose delivery is in service stands in — reached one
/// more [`DELIVERY_SETUP_SPAN`] on, which is also the first successful delivery
/// `deliveryCompleteness` is absent until. See [`DELIVERY_STATUS_INITIATED`].
pub const DELIVERY_STATUS_CREATED: &str = "Created";

/// The terminal state `DeleteDataSubscription` leaves a subscription in:
/// "delivery stops immediately". See [`DELIVERY_STATUS_INITIATED`].
///
/// The two failure states `DeliveryStatus` also publishes (`Create_Failed` and
/// `Delete_Failed`) are not reached here: nothing in this emulator fails a
/// delivery setup or a deletion, and a state no work came to is a status for work
/// nothing performed.
pub const DELIVERY_STATUS_DELETED: &str = "Deleted";

/// The segment a `DataSubscriptionIdentifier` carries between its dataset family
/// and its own id, from that shape's `@pattern`
/// (`…/(BillingEvent_V1|…)/DataSubscription/ds-[0-9a-z]{15}$`).
const DATA_SUBSCRIPTION_ARN_SEGMENT: &str = "/DataSubscription/";

/// The segment a `SellerDatasetIdentifier` carries between its family and the
/// dataset's own name, from that shape's `@pattern`
/// (`…/(BillingEvent_V1/Dataset/(BilledRevenue_V1|…)|…)$`).
const SELLER_DATASET_ARN_SEGMENT: &str = "/Dataset/";

/// The prefix every data subscription id carries, from
/// `DataSubscriptionIdentifier`'s `@pattern` (`ds-[0-9a-z]{15}`).
const DATA_SUBSCRIPTION_ID_PREFIX: &str = "ds-";

/// How many characters follow that prefix, from the same `@pattern`
/// (`[0-9a-z]{15}`).
const DATA_SUBSCRIPTION_ID_CHARS: usize = 15;

/// The dataset families a data subscription can belong to, as
/// `DataSubscriptionIdentifier`'s own `@pattern` alternation publishes them —
/// read it with
/// `smithy_query(query="shape",shape="DataSubscriptionIdentifier")`. A
/// `SellerDatasetIdentifier` names its family out of this same set, which is what
/// lets a subscription's ARN be built from the dataset's.
pub const DATA_SUBSCRIPTION_FAMILIES: [&str; 5] = [
    "BillingEvent_V1",
    "Agreement_V1",
    "TaxItem_V1",
    "Usage_V1",
    "Marketing_V1",
];

/// What separates the fields a pagination cursor and a `ClientToken` key carry. A
/// byte no scope digest, no ARN and no `ClientToken` holds (`ClientToken`'s
/// `@pattern` is `^[\x21-\x7E]+$`), so the split is unambiguous.
const FIELD_SEPARATOR: char = '\u{1f}';

/// A stored instant as the wire timestamp a `Timestamp` member of this model
/// carries.
///
/// Seconds and sub-second nanos separately, so the instant the store holds
/// survives the conversion exactly rather than through a float.
#[must_use]
pub fn timestamp(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let since_epoch = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    ::aws_smithy_types::DateTime::from_secs_and_nanos(
        i64::try_from(since_epoch.as_secs()).unwrap_or(i64::MAX),
        since_epoch.subsec_nanos(),
    )
}

/// One seller dataset a subscription can deliver, as a
/// `SellerDatasetIdentifier` names it.
///
/// A dataset is reporting data AWS Marketplace maintains for an account rather
/// than a resource a caller creates — the model gives its resource no lifecycle
/// operations at all — so it is RESOLVED from the identifier rather than stored
/// per ARN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SellerDataset {
    /// The dataset's ARN, as `SellerDatasetIdentifier` carries it.
    pub identifier: String,
    /// The account the dataset reports on — the ARN's account segment, and the
    /// account segment of every subscription to it.
    pub account_id: String,
    /// The dataset family, one of [`DATA_SUBSCRIPTION_FAMILIES`].
    pub family: String,
    /// The dataset's own name — the last segment of its ARN.
    pub name: String,
}

impl SellerDataset {
    /// The dataset a `SellerDatasetIdentifier` names, or `None` when the value
    /// names no dataset this service publishes.
    ///
    /// The boundary validator refuses a value outside that shape's `@pattern`
    /// before any handler runs, so over the wire this answers `None` only for a
    /// value the pattern admits and the families above do not name.
    #[must_use]
    pub fn parse(identifier: &str) -> Option<Self> {
        let rest = identifier.strip_prefix(REPORTING_DATA_ARN_PREFIX)?;
        let (account_id, tail) = rest.split_once(REPORTING_DATA_ARN_INFIX)?;
        if account_id.len() != ACCOUNT_ID_DIGITS
            || !account_id.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let (family, name) = tail.split_once(SELLER_DATASET_ARN_SEGMENT)?;
        if !DATA_SUBSCRIPTION_FAMILIES.contains(&family) || name.is_empty() {
            return None;
        }
        Some(Self {
            identifier: identifier.to_string(),
            account_id: account_id.to_string(),
            family: family.to_string(),
            name: name.to_string(),
        })
    }

    /// The `DataSubscriptionIdentifier` of the subscription `id` to this dataset.
    ///
    /// Built from the dataset's own ARN — its account and its family — because
    /// that shape's `@pattern` is the dataset ARN's with `Dataset/<name>`
    /// replaced by `DataSubscription/<id>`: a subscription belongs to the account
    /// and the family of the dataset it delivers.
    #[must_use]
    pub fn subscription_identifier(&self, id: &str) -> String {
        format!(
            "{REPORTING_DATA_ARN_PREFIX}{}{REPORTING_DATA_ARN_INFIX}{}{DATA_SUBSCRIPTION_ARN_SEGMENT}{id}",
            self.account_id, self.family
        )
    }
}

/// The parameters a `CreateDataSubscription` named, as the one value a repeated
/// `ClientToken` is compared against.
///
/// A digest rather than the values themselves: `tags` is 50 entries of up to 384
/// characters, and a remembered token must not hold a copy of every one of them.
/// Two creates agree on their parameters exactly when they agree on this.
#[must_use]
pub fn create_parameters_digest(
    dataset_identifier: &str,
    delivery_method: &str,
    s3_arn: &str,
    kms_key_arn: &str,
    tags: &BTreeMap<String, String>,
) -> String {
    let mut digest = Sha256::new();
    for field in [dataset_identifier, delivery_method, s3_arn, kms_key_arn] {
        digest.update(field.as_bytes());
        digest.update([0]);
    }
    // The tags are walked in key order (the map is ordered), so two creates that
    // named the same tags in different orders agree.
    for (key, value) in tags {
        digest.update(key.as_bytes());
        digest.update([0]);
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    ::hex::encode(digest.finalize())
}

/// One data subscription: what a `CreateDataSubscription` asked for, who it
/// belongs to, and where its lifecycle stands.
#[derive(Debug, Clone)]
pub struct DataSubscription {
    /// The subscription's own ARN, as `DataSubscriptionIdentifier` carries it.
    pub identifier: String,
    /// The caller the subscription belongs to, as the request presented it
    /// ([`super::caller_principal`]). Every read, delete and tag edit of this
    /// subscription is scoped by it: the modelled `ResourceNotFoundException`
    /// covers both halves ("does not exist or is not owned by the calling
    /// account").
    pub owner: String,
    /// The seller dataset delivered, as the create named it.
    pub dataset_identifier: String,
    /// `deliveryMethod`: how the dataset is delivered.
    pub delivery_method: String,
    /// `s3Arn`: the bucket in the caller's account that receives deliveries.
    pub s3_arn: String,
    /// `kmsKeyArn`: the caller-owned key delivered objects are encrypted under.
    pub kms_key_arn: String,
    /// `createTimestamp`: when the subscription was created.
    pub created_at: SystemTime,
    /// `deliveryStatus`, as of the last instant it was settled against the
    /// clock.
    pub delivery_status: String,
    /// `deliveryCompleteness`: "the extract date through which data has been
    /// delivered. Absent until the first successful delivery."
    pub delivery_completeness: Option<SystemTime>,
    /// `deleteTimestamp`: "present only on deleted subscriptions".
    pub delete_timestamp: Option<SystemTime>,
    /// The subscription's tags, keyed by tag key — a key identifies at most one
    /// tag, so the map is the store rather than a list.
    pub tags: BTreeMap<String, String>,
    /// Where this subscription falls in the creation order, which is the order a
    /// listing reports and a `NextToken` resumes at.
    pub sequence: u64,
    /// When `Pending` falls due: `created_at` + one [`DELIVERY_SETUP_SPAN`].
    pending_due_at: Instant,
    /// When `Created` falls due: `created_at` + two of them.
    created_due_at: Instant,
    /// `created_at` + two spans as a WALL instant, which is the extract date the
    /// first successful delivery covers.
    delivered_at: SystemTime,
}

impl DataSubscription {
    /// A subscription created now, from what a `CreateDataSubscription` asked
    /// for.
    ///
    /// Stored `Initiated` — the first state `DeliveryStatus` declares — with the
    /// clock owing it `Pending` a span later and `Created` a span after that:
    /// "the delivery destination is validated before the subscription is
    /// created", and the delivery itself is then set up asynchronously.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        identifier: String,
        owner: String,
        dataset_identifier: String,
        delivery_method: String,
        s3_arn: String,
        kms_key_arn: String,
        tags: BTreeMap<String, String>,
        sequence: u64,
        now: Instant,
        now_at: SystemTime,
    ) -> Self {
        let setup = DELIVERY_SETUP_SPAN.saturating_mul(2);
        Self {
            identifier,
            owner,
            dataset_identifier,
            delivery_method,
            s3_arn,
            kms_key_arn,
            created_at: now_at,
            delivery_status: DELIVERY_STATUS_INITIATED.to_string(),
            delivery_completeness: None,
            delete_timestamp: None,
            tags,
            sequence,
            pending_due_at: now
                .checked_add(DELIVERY_SETUP_SPAN)
                .unwrap_or(now),
            created_due_at: now.checked_add(setup).unwrap_or(now),
            delivered_at: now_at.checked_add(setup).unwrap_or(now_at),
        }
    }

    /// Materialise the lifecycle step the clock already owes this subscription by
    /// `now`, if any.
    ///
    /// A write every reader makes before it reports: each step was owed at its
    /// due instant whether or not anybody called, so what a read reports does not
    /// depend on when it was read. A deleted subscription is terminal and owes
    /// nothing.
    pub fn settle(&mut self, now: Instant) {
        if self.is_deleted() {
            return;
        }
        if now >= self.created_due_at {
            self.delivery_status = DELIVERY_STATUS_CREATED.to_string();
            // The first successful delivery is what `deliveryCompleteness`
            // reports an extract date for, and it happened when the subscription
            // reached `Created`.
            self.delivery_completeness = Some(self.delivered_at);
        } else if now >= self.pending_due_at {
            self.delivery_status = DELIVERY_STATUS_PENDING.to_string();
        }
    }

    /// Whether this subscription has been deleted, which is the one terminal
    /// state of its lifecycle.
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.delivery_status == DELIVERY_STATUS_DELETED
    }

    /// Delete this subscription: "delivery stops immediately; data already
    /// delivered stays in the caller's bucket".
    ///
    /// Idempotent, as the operation is modelled: a second delete of the same
    /// subscription keeps the instant the first one recorded, so
    /// `deleteTimestamp` names when delivery actually stopped. The extract date
    /// already delivered is kept for the same reason.
    pub fn delete(&mut self, now_at: SystemTime) {
        if self.is_deleted() {
            return;
        }
        self.delivery_status = DELIVERY_STATUS_DELETED.to_string();
        self.delete_timestamp = Some(now_at);
    }

    /// This record as `GetDataSubscription`'s answer.
    #[must_use]
    pub fn get_output(&self) -> GetDataSubscriptionOutput {
        GetDataSubscriptionOutput {
            data_subscription_identifier: self.identifier.clone(),
            dataset_identifier: self.dataset_identifier.clone(),
            delivery_method: self.delivery_method.clone(),
            s3_arn: self.s3_arn.clone(),
            kms_key_arn: self.kms_key_arn.clone(),
            create_timestamp: timestamp(self.created_at),
            delivery_completeness: self.delivery_completeness.map(timestamp),
            delivery_status: self.delivery_status.clone(),
            // "Additional detail about the delivery status, when available."
            // Every state this emulator reaches is the plain lifecycle state, so
            // there is no additional detail to report rather than an invented
            // sentence.
            delivery_status_message: None,
            delete_timestamp: self.delete_timestamp.map(timestamp),
        }
    }

    /// This record as one entry of a `ListDataSubscriptions` page.
    #[must_use]
    pub fn summary(&self) -> DataSubscriptionSummary {
        DataSubscriptionSummary {
            data_subscription_identifier: self.identifier.clone(),
            dataset_identifier: self.dataset_identifier.clone(),
        }
    }

    /// The tags as the modelled `TagMap` travels on the wire.
    #[must_use]
    pub fn tag_map(&self) -> std::collections::HashMap<String, String> {
        self.tags
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }
}

/// What one remembered `ClientToken` answers with.
#[derive(Debug, Clone)]
pub struct ClientTokenRecord {
    /// The subscription the create under this token minted.
    pub identifier: String,
    /// The digest of the parameters that create named
    /// ([`create_parameters_digest`]), so a reuse with different ones is told
    /// from a replay.
    pub parameters: String,
    /// When this token stops answering: one [`CLIENT_TOKEN_VALIDITY`] after it
    /// was presented.
    pub lapses_at: Instant,
}

/// Every data subscription this emulator holds, and what a create and a listing
/// need beside them.
#[derive(Debug, Default)]
pub struct DataSubscriptionStore {
    /// The subscriptions, keyed by their own `DataSubscriptionIdentifier`.
    pub subscriptions: BTreeMap<String, DataSubscription>,
    /// The identifiers in CREATION order, which is the order a listing reports
    /// them in.
    pub order: Vec<String>,
    /// `ClientToken` -> what that token answers with, keyed by the token and the
    /// caller that presented it: idempotency is one caller's, so another
    /// caller's identical token is a token of its own.
    pub create_tokens: BTreeMap<String, ClientTokenRecord>,
    /// The secret THIS store's pagination tokens are authenticated under, so a
    /// `nextToken` this service never issued names no page.
    pub page_token_key: PageTokenKey,
    /// The counter subscription ids are minted from, so two creates never mint
    /// the same id.
    next_id_seq: u64,
    /// How many subscriptions have been created, which is what the next one's
    /// [`DataSubscription::sequence`] is taken from. Separate from the order
    /// vector so releasing an aged-out record cannot renumber a position a
    /// `nextToken` already names.
    next_sequence: u64,
}

impl DataSubscriptionStore {
    /// Materialise every lifecycle step the clock owes any stored subscription by
    /// `now`.
    ///
    /// Bounded by [`MAX_STORED_SUBSCRIPTIONS`], so the walk one request takes
    /// over the store is bounded by a constant.
    pub fn settle_all(&mut self, now: Instant) {
        for subscription in self.subscriptions.values_mut() {
            subscription.settle(now);
        }
    }

    /// Release every `ClientToken` whose day the clock has run out, and hold the
    /// remembered tokens to [`MAX_CLIENT_TOKENS`].
    ///
    /// Both are owed at the instant they fall due whether or not anybody calls,
    /// so a later call materialising them changes nothing a caller could
    /// otherwise have observed.
    pub fn forget_lapsed_client_tokens(&mut self, now: Instant) {
        self.create_tokens.retain(|_, held| now < held.lapses_at);
        let excess = self.create_tokens.len().saturating_sub(MAX_CLIENT_TOKENS);
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(Instant, String)> = self
            .create_tokens
            .iter()
            .map(|(key, held)| (held.lapses_at, key.clone()))
            .collect();
        by_age.sort();
        for (_, key) in by_age.into_iter().take(excess) {
            self.create_tokens.remove(&key);
        }
    }

    /// The subscription `identifier` names for `owner`, or `None` when this
    /// emulator holds no such subscription for that caller.
    ///
    /// A subscription another caller owns answers `None` here, which is the half
    /// of the modelled not-found error that reads "or is not owned by the calling
    /// account".
    #[must_use]
    pub fn subscription(&self, owner: &str, identifier: &str) -> Option<&DataSubscription> {
        self.subscriptions
            .get(identifier)
            .filter(|held| held.owner == owner)
    }

    /// [`DataSubscriptionStore::subscription`], for a caller about to write to the
    /// record.
    pub fn subscription_mut(
        &mut self,
        owner: &str,
        identifier: &str,
    ) -> Option<&mut DataSubscription> {
        self.subscriptions
            .get_mut(identifier)
            .filter(|held| held.owner == owner)
    }

    /// The live subscription `owner` already holds with this dataset, delivery
    /// method and destination, if any — which is exactly what
    /// `CreateDataSubscription`'s `ConflictException` is about.
    #[must_use]
    pub fn active_to_destination(
        &self,
        owner: &str,
        dataset_identifier: &str,
        delivery_method: &str,
        s3_arn: &str,
    ) -> Option<&DataSubscription> {
        self.subscriptions.values().find(|held| {
            !held.is_deleted()
                && held.owner == owner
                && held.dataset_identifier == dataset_identifier
                && held.delivery_method == delivery_method
                && held.s3_arn == s3_arn
        })
    }

    /// How many live subscriptions `owner` holds to one dataset — the count the
    /// per-dataset quota is measured against.
    #[must_use]
    pub fn active_count_for_dataset(&self, owner: &str, dataset_identifier: &str) -> usize {
        self.subscriptions
            .values()
            .filter(|held| {
                !held.is_deleted()
                    && held.owner == owner
                    && held.dataset_identifier == dataset_identifier
            })
            .count()
    }

    /// How many live subscriptions this store holds at all.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.subscriptions
            .values()
            .filter(|held| !held.is_deleted())
            .count()
    }

    /// What a `ClientToken` `owner` presents already answers with, if this store
    /// still remembers it.
    ///
    /// Call [`DataSubscriptionStore::forget_lapsed_client_tokens`] first: a token
    /// past its day answers with nothing.
    #[must_use]
    pub fn client_token(&self, owner: &str, client_token: &str) -> Option<&ClientTokenRecord> {
        self.create_tokens
            .get(&client_token_key(owner, client_token))
    }

    /// Mint the id a new subscription's ARN carries: `ds-` and fifteen characters
    /// of `[0-9a-z]`, as `DataSubscriptionIdentifier`'s `@pattern` publishes it.
    ///
    /// The counter guarantees two creates never mint the same id (the loop skips
    /// a collision, which is what makes its wrap safe); hashing it with the
    /// creation instant and a per-process random seed is what keeps the next id
    /// from being readable off the last one. Hexadecimal is inside the pattern's
    /// `[0-9a-z]`.
    pub fn mint_identifier(&mut self, dataset: &SellerDataset, now_at: SystemTime) -> String {
        let since_epoch = now_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        loop {
            self.next_id_seq = self.next_id_seq.wrapping_add(1);
            let entropy =
                ::std::collections::hash_map::RandomState::new().hash_one(self.next_id_seq);
            let mut digest = Sha256::new();
            digest.update(self.next_id_seq.to_be_bytes());
            digest.update(since_epoch.to_be_bytes());
            digest.update(entropy.to_be_bytes());
            let rendered = ::hex::encode(digest.finalize());
            let id = format!(
                "{DATA_SUBSCRIPTION_ID_PREFIX}{}",
                &rendered[..DATA_SUBSCRIPTION_ID_CHARS]
            );
            let identifier = dataset.subscription_identifier(&id);
            if !self.subscriptions.contains_key(&identifier) {
                return identifier;
            }
        }
    }

    /// The position the next create takes in the listing order.
    pub fn next_sequence(&mut self) -> u64 {
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.next_sequence
    }

    /// Store `subscription` as the newest one, remembering `client_token` against
    /// it when the create carried one, and answer with the record as stored —
    /// which is what the response is then built from.
    ///
    /// The OLDEST deleted subscriptions are released while the store would
    /// otherwise hold more than [`MAX_STORED_SUBSCRIPTIONS`], and a
    /// `ClientToken` naming a released subscription goes with it: a token that
    /// answered with an ARN must never answer with one no read resolves. The
    /// record just taken is the newest and is live, so the release never drops
    /// it and `None` is unreachable — a store that answers `None` is reported as
    /// a server error rather than panicked on.
    pub fn record(
        &mut self,
        subscription: DataSubscription,
        client_token: Option<&str>,
        parameters: &str,
        now: Instant,
    ) -> Option<&DataSubscription> {
        let identifier = subscription.identifier.clone();
        let owner = subscription.owner.clone();
        self.order.push(identifier.clone());
        self.subscriptions.insert(identifier.clone(), subscription);
        if let Some(token) = client_token {
            self.create_tokens.insert(
                client_token_key(&owner, token),
                ClientTokenRecord {
                    identifier: identifier.clone(),
                    parameters: parameters.to_string(),
                    lapses_at: now.checked_add(CLIENT_TOKEN_VALIDITY).unwrap_or(now),
                },
            );
        }
        while self.order.len() > MAX_STORED_SUBSCRIPTIONS {
            let Some(releasable) = self.order.iter().position(|held| {
                self.subscriptions
                    .get(held)
                    .is_some_and(DataSubscription::is_deleted)
            }) else {
                break;
            };
            let released = self.order.remove(releasable);
            self.subscriptions.remove(&released);
            self.create_tokens
                .retain(|_, held| held.identifier != released);
        }
        self.subscriptions.get(&identifier)
    }

    /// One page of `owner`'s live subscriptions, in creation order, resuming
    /// after the position a previous page ended on.
    ///
    /// Deleted subscriptions are left out, as `ListDataSubscriptions` documents
    /// ("Deleted subscriptions are not listed"). The second member is the
    /// `nextToken` for the page after this one, and is present only while
    /// subscriptions of this caller remain — a page that exhausted them ends the
    /// listing.
    #[must_use]
    pub fn page(
        &self,
        owner: &str,
        resume_after: Option<u64>,
        page_size: usize,
    ) -> (Vec<DataSubscriptionSummary>, Option<String>) {
        let mut summaries: Vec<DataSubscriptionSummary> = Vec::new();
        let mut next_token = None;
        let mut last_included: Option<u64> = None;
        for identifier in &self.order {
            let Some(held) = self
                .subscriptions
                .get(identifier)
                .filter(|held| held.owner == owner && !held.is_deleted())
            else {
                continue;
            };
            if resume_after.is_some_and(|cursor| held.sequence <= cursor) {
                continue;
            }
            if summaries.len() >= page_size {
                // At least one more subscription of this caller remains, so hand
                // back a cursor that resumes exactly where this page ended.
                next_token = last_included.map(|cursor| self.page_token_for(owner, cursor));
                break;
            }
            summaries.push(held.summary());
            last_included = Some(held.sequence);
        }
        (summaries, next_token)
    }

    /// The opaque `nextToken` that resumes a listing of `owner` after `cursor`.
    ///
    /// Authenticated under this store's own secret and rendered as lowercase
    /// hexadecimal, which is inside `NextToken`'s modelled 1..4096 length.
    #[must_use]
    fn page_token_for(&self, owner: &str, cursor: u64) -> String {
        ::hex::encode(
            self.page_token_key
                .mint(&format!("{}{FIELD_SEPARATOR}{cursor}", list_scope(owner))),
        )
    }

    /// The position a `nextToken` resumes after, or `None` for any value THIS
    /// listing did not issue: one that is not hexadecimal, one this store's
    /// secret does not authenticate, one minted for another caller's listing, and
    /// one whose cursor is not a position at all.
    #[must_use]
    pub fn resume_cursor(&self, owner: &str, token: &str) -> Option<u64> {
        let cursor = self
            .page_token_key
            .cursor_of(&::hex::decode(token).ok()?)?;
        let (scope, sequence) = cursor.split_once(FIELD_SEPARATOR)?;
        if scope != list_scope(owner) {
            return None;
        }
        sequence.parse::<u64>().ok()
    }
}

/// The page size a listing serves: what `maxResults` asked for, held to the range
/// the model publishes for it, and [`MAX_LISTED_SUBSCRIPTIONS_PER_PAGE`] for a
/// listing that named none.
///
/// The boundary validator already refused a value outside `@range(min: 1, max:
/// 100)`, so the clamp is what keeps a direct caller (another service through the
/// in-process callback, a typed test) inside the same bound.
#[must_use]
pub fn page_size(max_results: Option<i32>) -> usize {
    max_results
        .and_then(|asked| usize::try_from(asked).ok())
        .map_or(MAX_LISTED_SUBSCRIPTIONS_PER_PAGE, |asked| {
            asked.clamp(1, MAX_LISTED_SUBSCRIPTIONS_PER_PAGE)
        })
}

/// The store key a `ClientToken` is remembered under: the caller and the token,
/// because idempotency is one caller's.
#[must_use]
fn client_token_key(owner: &str, client_token: &str) -> String {
    format!("{owner}{FIELD_SEPARATOR}{client_token}")
}

/// The sequence a pagination cursor names a position in: one caller's data
/// subscriptions, as the one digest a cursor carries it by
/// ([`::service_common::page_tokens::scope_digest`]).
#[must_use]
fn list_scope(owner: &str) -> String {
    scope_digest(&format!("dataSubscriptions?owner={owner}"))
}

/// The key of a tag whose key AWS reserves for itself, out of the tags a request
/// named, or `None` when every key is the caller's own.
///
/// `tags` on `CreateDataSubscription` and `TagResource` both document the rule:
/// "keys beginning with the reserved `aws:` prefix are rejected". The comparison
/// is case-insensitive on the prefix, because the reservation is of the prefix
/// rather than of one spelling of it.
#[must_use]
pub fn reserved_tag_key(tags: &BTreeMap<String, String>) -> Option<&String> {
    tags.keys().find(|key| {
        key.len() >= RESERVED_TAG_KEY_PREFIX.len()
            && key
                .get(..RESERVED_TAG_KEY_PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_TAG_KEY_PREFIX))
    })
}
