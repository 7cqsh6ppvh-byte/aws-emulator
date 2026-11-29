// SPDX-License-Identifier: CC0-1.0

//! The stored CONTEXT STORES of a global network, the transit gateways associated with
//! each, and the context entries a store reports.
//!
//! A context store "maintains context entries, such as security groups, subnets, and
//! attachments, for the resources connected to the transit gateways that you associate with
//! it" (`smithy_query query="doc" shape="CreateContextStore"`). It is a resource of its own
//! — an id, an ARN, a description, a state and tags — hanging off the global network it was
//! created in, and the transit gateways it observes are tied to it by an ASSOCIATION, which
//! carries no id of its own and is therefore keyed by the store plus the gateway's ARN, the
//! way a transit gateway REGISTRATION is keyed by the global network plus that ARN.
//!
//! What a store reports as its context entries is DERIVED from what this service holds for
//! the gateways it observes ([`ComAmazonawsNetworkmanagerNetworkmanagerState::context_entries_of`]),
//! so no entry is stored twice and a read of one never writes.

use super::*;

/// See [`GLOBAL_NETWORK_KIND`]. The model constrains a context store's id itself:
/// `ContextStoreId` carries `pattern ^context-store-([0-9a-f]{8,17})$` (`smithy_query
/// shape=ContextStoreId`), which the 17 hex digits of
/// [`ComAmazonawsNetworkmanagerNetworkmanagerState::next_id`] satisfy. One name serves the
/// id prefix (`context-store-<hex>`) and the ARN resource type (`context-store/<id>`).
pub const CONTEXT_STORE_KIND: &str = "context-store";

/// The resource kind a refusal names when what it is about is one ASSOCIATION between a
/// context store and a transit gateway.
///
/// Like [`TRANSIT_GATEWAY_REGISTRATION_KIND`] this is not an ARN resource type and no id is
/// minted for it: the modelled `ContextStoreAssociation` is the store / gateway pair plus
/// its creation time and state (`smithy_query shape=ContextStoreAssociation`), with no id,
/// so the pair travels in a refusal's `ResourceId` ([`context_store_association_key`]) and
/// this kind in its `ResourceType`.
pub const CONTEXT_STORE_ASSOCIATION_KIND: &str = "context-store-association";

/// The TERMINAL state of a context store that has been deleted: one of `ContextStoreState`'s
/// values (`smithy_query shape=ContextStoreState`, mirrored in
/// `ops::types::CONTEXT_STORE_STATE_VALUES`), which carries PENDING, AVAILABLE, UPDATING,
/// DELETING and DELETED — the first four being [`STATE_PENDING`], [`STATE_AVAILABLE`],
/// [`STATE_UPDATING`] and [`STATE_DELETING`], shared with the resources beside it.
pub const CONTEXT_STORE_STATE_DELETED: &str = "DELETED";

/// The states of an association between a context store and a transit gateway: "the
/// association is in the ASSOCIATING state when it's created, and changes to ASSOCIATED when
/// it's complete" (`smithy_query query="doc" shape="AssociateContextStore"`), and it "stays
/// in the DISASSOCIATING state until the disassociation completes" (`shape=
/// DisassociateContextStore`). The fourth value `ContextStoreAssociationState` carries is
/// FAILED (`smithy_query shape=ContextStoreAssociationState`, mirrored in
/// `ops::types::CONTEXT_STORE_ASSOCIATION_STATE_VALUES`), which nothing here reports: every
/// association this service accepts is one it can keep, so none of them fails.
pub const ASSOCIATION_STATE_ASSOCIATING: &str = "ASSOCIATING";
/// See [`ASSOCIATION_STATE_ASSOCIATING`].
pub const ASSOCIATION_STATE_ASSOCIATED: &str = "ASSOCIATED";
/// See [`ASSOCIATION_STATE_ASSOCIATING`].
pub const ASSOCIATION_STATE_DISASSOCIATING: &str = "DISASSOCIATING";

/// The two kinds of change a context entry can have undergone between two versions of a
/// store's context entries: `ContextChangeType` carries ADDED and REMOVED (`smithy_query
/// shape=ContextChangeType`, mirrored in `ops::types::CONTEXT_CHANGE_TYPE_VALUES`).
pub const CONTEXT_CHANGE_ADDED: &str = "ADDED";
/// See [`CONTEXT_CHANGE_ADDED`].
pub const CONTEXT_CHANGE_REMOVED: &str = "REMOVED";

/// The `ContextType` of an entry describing an ATTACHMENT, and the `AttachmentType` of the
/// attachment a transit gateway PEERING leaves on the peered gateway.
///
/// "The type of the context entry, for example `SegmentId`, `Subnet`, or `Attachment`"
/// (`smithy_query query="doc" shape="ContextEntry" member="ContextType"`), and
/// `AttachmentType` is "the type of the attachment, for example `VPC`" — the type the
/// PEERED service gives the attachment, which for the attachment Cloud WAN leaves on a
/// transit gateway is its peering attachment.
pub const CONTEXT_TYPE_ATTACHMENT: &str = "Attachment";
/// See [`CONTEXT_TYPE_ATTACHMENT`].
pub const CONTEXT_ATTACHMENT_TYPE_PEERING: &str = "PEERING";

/// How many context stores one global network may hold here.
///
/// CHOSEN, like [`MAX_SITES_PER_GLOBAL_NETWORK`]: no published number bounds it and the
/// model carries none, so this bound exists only so that repeated creates cannot grow the
/// store without end. `CreateContextStore` DOES model a `ServiceQuotaExceededException`
/// (`smithy_query query="operation" operation="CreateContextStore"`), so reaching it is
/// answered with that modelled error (HTTP 402) and stores nothing.
pub const MAX_CONTEXT_STORES_PER_GLOBAL_NETWORK: usize = 100;

/// How many transit gateways one context store may be associated with here. CHOSEN for the
/// reason [`MAX_CONTEXT_STORES_PER_GLOBAL_NETWORK`] is; `AssociateContextStore` models no
/// `ServiceQuotaExceededException`, so reaching it is refused with the modelled
/// `ValidationException` (HTTP 400) naming the member that asked.
pub const MAX_ASSOCIATIONS_PER_CONTEXT_STORE: usize = 100;

/// How many past versions of its context entries one context store keeps, so the history a
/// `ListContextChanges` can diff from cannot grow without end. CHOSEN: the model carries no
/// number, and only the newest versions are reachable from a client that has just read one.
pub const MAX_CONTEXT_VERSIONS_PER_STORE: usize = 100;

/// See [`LIMIT_GLOBAL_NETWORKS_PER_ACCOUNT`].
pub const LIMIT_CONTEXT_STORES_PER_GLOBAL_NETWORK: &str = "context-stores-per-global-network";

/// See [`FIELD_CORE_NETWORK_ID`]: the context store a context, a change listing or an
/// association is addressed through.
pub const FIELD_CONTEXT_STORE_ID: &str = "contextStoreId";
/// See [`FIELD_CORE_NETWORK_ID`]: the version a change listing starts from.
pub const FIELD_FROM_VERSION_ID: &str = "fromVersionId";

/// The version a page token of a context listing names: the text ahead of the first `/` of
/// the key it decodes to.
///
/// A context listing pages over the entries of ONE version — "all pages of the same request
/// return the same version" (`smithy_query query="doc" shape="ListContextsResponse"
/// member="VersionId"`) — so the key a page ends on carries that version ahead of the entry
/// it ends on, and the next page is served from the entries that version named rather than
/// from whatever the store holds by then. A version id is a digest and carries no `/`, so the
/// FIRST one ends it.
pub fn page_version(key: &str) -> Option<&str> {
    key.split_once('/').map(|(version, _)| version)
}

/// The key one context entry is paged under inside the version `version_id`: see
/// [`page_version`].
pub fn context_page_key(version_id: &str, context_id: &str) -> String {
    format!("{version_id}/{context_id}")
}

/// A stored context store, back-referencing the global network it was created in.
///
/// Like every record of this service, `state` is not a field but a function of what is
/// stored and the clock ([`Self::state_at`]), so reading one never writes.
#[derive(Debug, Clone)]
pub struct ContextStoreRecord {
    pub id: String,
    pub arn: String,
    pub global_network_id: String,
    pub description: Option<String>,
    pub created_at: SystemTime,
    /// The instant the `PENDING` -> `AVAILABLE` transition the clock owes becomes due: "the
    /// context store is in the PENDING state when it's created, and changes to AVAILABLE
    /// when it's ready to use" (`smithy_query query="doc" shape="CreateContextStore"`).
    pub available_at: SystemTime,
    /// The instant the `UPDATING` -> `AVAILABLE` transition the clock owes becomes due, set
    /// by the update that changed the description and `None` while no update has ever
    /// touched it. See [`Self::state_at`].
    pub updating_until: Option<SystemTime>,
    /// The `ClientToken` of the request that minted this record, kept so a retry of that
    /// request answers this record instead of minting a second store.
    pub client_token: Option<String>,
    pub tags: Vec<Tag>,
    /// The context-entry versions this store has issued and still holds, oldest first: each
    /// one the entry set the store reported before a change its own operations made to the
    /// transit gateways it observes. A `ListContextChanges` names one of them as the version
    /// to diff the current entries against ([`Self::changes_since`]).
    pub versions: Vec<ContextVersionRecord>,
}

impl ContextStoreRecord {
    /// This store's lifecycle state as of `now`, by the rule [`GlobalNetworkRecord::state_at`]
    /// states: `UPDATING` while an update is outstanding, `PENDING` until the create
    /// settles, and `AVAILABLE` once neither is.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if self.updating_until.is_some_and(|due| now < due) {
            STATE_UPDATING
        } else if now < self.available_at {
            STATE_PENDING
        } else {
            STATE_AVAILABLE
        }
    }

    /// Whether this store is ready to use as of `now`: the one state the operations that
    /// change it or read its contexts require ("the context store must be in the AVAILABLE
    /// state", `smithy_query query="doc"
    /// shape="UpdateContextStore,DeleteContextStore,AssociateContextStore,ListContexts"`).
    pub fn is_available(&self, now: SystemTime) -> bool {
        self.state_at(now) == STATE_AVAILABLE
    }

    /// Record `description` as this store's description, at `now`, answering whether that
    /// CHANGED the record.
    ///
    /// A change leaves the store `UPDATING` until the transition the clock owes falls due a
    /// [`SETTLE_DELAY`] later; an update that asks for the description the store already
    /// carries is no change, so it writes nothing and owes no transition — the rule
    /// [`write_supplied`] states for every update of this service.
    pub fn set_description(&mut self, description: Option<String>, now: SystemTime) -> bool {
        if !write_supplied(&mut self.description, description.map(Some)) {
            return false;
        }
        self.updating_until = Some(now + SETTLE_DELAY);
        true
    }

    /// The modelled `ContextStore` for this record, as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> ContextStore {
        self.to_shape_with_state(self.state_at(now))
    }

    /// The modelled `ContextStore` for this record, forcing `state` — used by
    /// `DeleteContextStore`, which reports the record it just removed as `DELETING`.
    pub fn to_shape_with_state(&self, state: &str) -> ContextStore {
        ContextStore {
            global_network_id: Some(self.global_network_id.clone()),
            context_store_id: Some(self.id.clone()),
            context_store_arn: Some(self.arn.clone()),
            description: self.description.clone(),
            created_at: Some(epoch_seconds(self.created_at)),
            state: Some(state.to_string()),
            tags: Some(self.tags.clone()),
        }
    }

    /// The entries the version `version_id` named, where `current` is the entry set this store
    /// reports now, or `None` when this store has issued no such version.
    ///
    /// The CURRENT version is one of them: its id is the digest of `current`
    /// ([`context_version_id`]), so a client that has just read the entries is answered from
    /// those entries. Every other version is one this store RECORDED before a change its own
    /// operations made to what it observes ([`Self::versions`]), which is what keeps the
    /// version a client read before that change readable afterwards.
    pub fn entries_of_version<'a>(
        &'a self,
        version_id: &str,
        current: &'a [ContextEntryRecord],
    ) -> Option<&'a [ContextEntryRecord]> {
        if version_id == context_version_id(current) {
            return Some(current);
        }
        self.versions
            .iter()
            .find(|version| version.id == version_id)
            .map(|version| version.entries.as_slice())
    }

    /// The changes between the version `from_version_id` names and the entry set `current`
    /// is, or `None` when this store has issued no such version.
    ///
    /// The CURRENT version has no change to report: a client that reads its entries and asks
    /// straight away what changed since is answered an empty list rather than a refusal. The
    /// diff against any other version is the entries `current` has gained
    /// ([`CONTEXT_CHANGE_ADDED`]) and those it has lost ([`CONTEXT_CHANGE_REMOVED`]) — which
    /// is what the two values `ContextChangeType` carries describe.
    pub fn changes_since(
        &self,
        from_version_id: &str,
        current: &[ContextEntryRecord],
    ) -> Option<Vec<(&'static str, ContextEntryRecord)>> {
        let held = self.entries_of_version(from_version_id, current)?;
        let mut changes: Vec<(&'static str, ContextEntryRecord)> = current
            .iter()
            .filter(|entry| !held.contains(entry))
            .map(|entry| (CONTEXT_CHANGE_ADDED, entry.clone()))
            .collect();
        changes.extend(
            held.iter()
                .filter(|entry| !current.contains(entry))
                .map(|entry| (CONTEXT_CHANGE_REMOVED, entry.clone())),
        );
        Some(changes)
    }
}

/// One version of a context store's context entries: the id that version is named by and
/// the entries it held, so a later `ListContextChanges` can say what has changed since.
#[derive(Debug, Clone)]
pub struct ContextVersionRecord {
    /// The version's id, which is [`context_version_id`] of its entries.
    pub id: String,
    /// The entries the store reported at that version.
    pub entries: Vec<ContextEntryRecord>,
}

/// A stored association between a context store and one transit gateway.
///
/// The pair IS its identity ([`context_store_association_key`]) — the modelled shape carries
/// no id — and a transit gateway "can't be associated with more than one context store"
/// (`smithy_query query="doc" shape="AssociateContextStore"`), which is a rule over the
/// whole store rather than over one key.
#[derive(Debug, Clone)]
pub struct ContextStoreAssociationRecord {
    pub context_store_id: String,
    pub transit_gateway_arn: String,
    pub created_at: SystemTime,
    /// The instant the `ASSOCIATING` -> `ASSOCIATED` transition the clock owes becomes due.
    pub associated_at: SystemTime,
}

impl ContextStoreAssociationRecord {
    /// This association's state as of `now`: [`ASSOCIATION_STATE_ASSOCIATING`] until the
    /// transition the clock owes falls due and [`ASSOCIATION_STATE_ASSOCIATED`] after it.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if now >= self.associated_at {
            ASSOCIATION_STATE_ASSOCIATED
        } else {
            ASSOCIATION_STATE_ASSOCIATING
        }
    }

    /// The modelled `ContextStoreAssociation` for this record, as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> ContextStoreAssociation {
        self.to_shape_with_state(self.state_at(now))
    }

    /// The modelled `ContextStoreAssociation` for this record, forcing `state` — used by
    /// `DisassociateContextStore`, which reports the association it just removed as
    /// [`ASSOCIATION_STATE_DISASSOCIATING`].
    pub fn to_shape_with_state(&self, state: &str) -> ContextStoreAssociation {
        ContextStoreAssociation {
            context_store_id: Some(self.context_store_id.clone()),
            transit_gateway_arn: Some(self.transit_gateway_arn.clone()),
            created_at: Some(epoch_seconds(self.created_at)),
            state: Some(state.to_string()),
        }
    }
}

/// The key the association store holds one association under: the context store, then the
/// transit gateway's ARN, so one store's associations are a contiguous run of the map
/// ordered by that ARN and a pagination token can name an offset into it.
pub fn context_store_association_key(context_store_id: &str, transit_gateway_arn: &str) -> String {
    format!("{context_store_id}/{transit_gateway_arn}")
}

/// One context entry a store reports: the members of the modelled `ContextEntry`
/// (`smithy_query shape=ContextEntry`) as this service computes them.
///
/// A record rather than the generated shape because entries are COMPARED — the changes
/// between two versions of a store's entries are the set difference
/// ([`ContextStoreRecord::changes_since`]) — and the generated shape carries no `PartialEq`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContextEntryRecord {
    /// `ContextId`: the id of the ENTRY, which is the store it belongs to and the resource
    /// it describes — the one pair that names this entry and no other.
    pub context_id: String,
    /// `ContextType`, e.g. [`CONTEXT_TYPE_ATTACHMENT`].
    pub context_type: &'static str,
    /// `PublicId`: "the ID of the resource, for example a security group ID, subnet ID, or
    /// transit gateway attachment ID" (`smithy_query query="doc" shape="ContextEntry"
    /// member="PublicId"`).
    pub public_id: String,
    /// `Region`: the Amazon Web Services Region the resource is in.
    pub region: String,
    /// `AttachmentType`, which "Network Manager returns only when the context type is
    /// `Attachment`" (`smithy_query query="doc" shape="ContextEntry"
    /// member="AttachmentType"`).
    pub attachment_type: Option<&'static str>,
}

impl ContextEntryRecord {
    /// The modelled `ContextEntry` for this record.
    ///
    /// `SegmentType` and `AvailabilityZone` stay absent: Network Manager "returns this value
    /// only when the context type is `SegmentId`" and "only when the context type is
    /// `Subnet`" respectively (`smithy_query query="doc" shape="ContextEntry"
    /// member="SegmentType"`), and every entry this service computes describes an attachment.
    pub fn to_shape(&self) -> ContextEntry {
        ContextEntry {
            context_id: Some(self.context_id.clone()),
            context_type: Some(self.context_type.to_string()),
            segment_type: None,
            public_id: Some(self.public_id.clone()),
            region: Some(self.region.clone()),
            availability_zone: None,
            attachment_type: self.attachment_type.map(str::to_string),
        }
    }
}

/// The id of the version `entries` ARE: a digest of the entries themselves, so the id a read
/// reports is a function of what it reported and of nothing else.
///
/// Two reads of an unchanged entry set therefore answer the SAME version id without anything
/// being stored between them, and a set that has gained or lost an entry answers a different
/// one — which is what makes the id a client hands to `ListContextChanges` name the entries
/// it was answered. The digest is taken over the canonical text of each entry's members, so
/// the id depends on the entries and not on the order a walk of the store happened to
/// produce them in.
pub fn context_version_id(entries: &[ContextEntryRecord]) -> String {
    use ::sha2::{Digest, Sha256};

    let mut canonical: Vec<String> = entries
        .iter()
        .map(|entry| {
            format!(
                "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
                entry.context_id,
                entry.context_type,
                entry.public_id,
                entry.region,
                entry.attachment_type.unwrap_or_default()
            )
        })
        .collect();
    canonical.sort();
    let mut digest = Sha256::new();
    for line in canonical {
        digest.update(line.as_bytes());
        digest.update(*b"\n");
    }
    ::hex::encode(digest.finalize())
}

impl ComAmazonawsNetworkmanagerNetworkmanagerState {
    /// How many context stores `global_network_id` holds, for the per-global-network quota.
    pub fn context_store_count_of(&self, global_network_id: &str) -> usize {
        self.context_stores
            .values()
            .filter(|store| store.global_network_id == global_network_id)
            .count()
    }

    /// How many transit gateways `context_store_id` is associated with, for the
    /// per-store bound.
    pub fn context_store_association_count_of(&self, context_store_id: &str) -> usize {
        self.context_store_associations
            .values()
            .filter(|association| association.context_store_id == context_store_id)
            .count()
    }

    /// The context store, other than `besides`, that `transit_gateway_arn` is already
    /// associated with, or `None` when no other store observes that gateway.
    ///
    /// A transit gateway "can't be associated with more than one context store"
    /// (`smithy_query query="doc" shape="AssociateContextStore"`), so this is what an
    /// associate checks before it stores anything.
    pub fn context_store_observing(
        &self,
        transit_gateway_arn: &str,
        besides: &str,
    ) -> Option<&str> {
        self.context_store_associations
            .values()
            .find(|association| {
                association.transit_gateway_arn == transit_gateway_arn
                    && association.context_store_id != besides
            })
            .map(|association| association.context_store_id.as_str())
    }

    /// The context entries the context store `context_store_id` holds, in entry-id order.
    ///
    /// A context store maintains its entries "for the resources connected to the transit
    /// gateways that you associate with it" (`smithy_query query="doc"
    /// shape="CreateContextStore"`), so the entries are a function of the associations the
    /// store holds and of what this service knows those gateways to be connected to.
    ///
    /// What it knows is the attachment Cloud WAN itself leaves on a peered transit gateway:
    /// every transit gateway PEERING of the global network that owns the store holds the id
    /// of that attachment ([`PeeringRecord::transit_gateway_peering_attachment_id`]), which
    /// is a "transit gateway attachment ID" exactly as `ContextEntry$PublicId` describes
    /// one. The subnets and security groups BEHIND such a gateway are resources of Amazon
    /// VPC, of which this service holds no inventory — the position
    /// [`Self::telemetry_resources`] takes for the VPN connections a registered gateway
    /// carries — so an entry is reported for each attachment this service really holds and
    /// for nothing else.
    ///
    /// Nothing is written: every entry is computed from the stored associations and
    /// peerings, so a read of a store's contexts leaves the store as the next caller would
    /// have found it.
    pub fn context_entries_of(&self, context_store_id: &str) -> Vec<ContextEntryRecord> {
        let Some(store) = self.context_stores.get(context_store_id) else {
            return Vec::new();
        };
        let observed: BTreeSet<&str> = self
            .context_store_associations
            .values()
            .filter(|association| association.context_store_id == context_store_id)
            .map(|association| association.transit_gateway_arn.as_str())
            .collect();
        let mut entries: Vec<ContextEntryRecord> = self
            .peerings_of_global_network(&store.global_network_id)
            .filter(|peering| observed.contains(peering.resource_arn.as_str()))
            .map(|peering| ContextEntryRecord {
                context_id: format!(
                    "{context_store_id}/{}",
                    peering.transit_gateway_peering_attachment_id
                ),
                context_type: CONTEXT_TYPE_ATTACHMENT,
                public_id: peering.transit_gateway_peering_attachment_id.clone(),
                region: peering.edge_location.clone(),
                attachment_type: Some(CONTEXT_ATTACHMENT_TYPE_PEERING),
            })
            .collect();
        entries.sort();
        entries
    }

    /// The version the context store `context_store_id` reports NOW: its id and the entries it
    /// names, for a caller about to change what that store observes.
    ///
    /// Nothing is written here — the entries are computed ([`Self::context_entries_of`]) and
    /// the id is their digest — so the caller decides whether to record the version it was
    /// handed, and bounds the history it records it in.
    pub fn context_version_now(&self, context_store_id: &str) -> ContextVersionRecord {
        let entries = self.context_entries_of(context_store_id);
        ContextVersionRecord {
            id: context_version_id(&entries),
            entries,
        }
    }

    /// The versions the context store `context_store_id` has issued and still holds, for
    /// WRITING, or `None` when this service holds no such store.
    ///
    /// Every write of this service that changes which transit gateways a store observes
    /// records the version it took from [`Self::context_version_now`] here first, so the
    /// version a client could have read before that change stays diffable afterwards
    /// ([`ContextStoreRecord::changes_since`]). The caller does the recording, and trims the
    /// history to [`MAX_CONTEXT_VERSIONS_PER_STORE`] as it does, so the bound on that growth
    /// is stated where the growth happens.
    pub fn context_version_history_mut(
        &mut self,
        context_store_id: &str,
    ) -> Option<&mut Vec<ContextVersionRecord>> {
        self.context_stores
            .get_mut(context_store_id)
            .map(|store| &mut store.versions)
    }

    /// Drop everything the context store `context_store_id` holds beside its own record: the
    /// associations tying transit gateways to it, which are addressed only through it and so
    /// are unreachable once it is gone. Answers how many were removed.
    pub fn untie_context_store(&mut self, context_store_id: &str) -> usize {
        let keys: Vec<String> = self
            .context_store_associations
            .iter()
            .filter(|(_, association)| association.context_store_id == context_store_id)
            .map(|(key, _)| key.clone())
            .collect();
        let removed = keys.len();
        for key in keys {
            self.context_store_associations.remove(&key);
        }
        removed
    }
}
