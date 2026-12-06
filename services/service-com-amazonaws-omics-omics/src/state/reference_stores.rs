// SPDX-License-Identifier: CC0-1.0

//! The reference store slice of this service's state.
//!
//! A reference store holds the reference genomes an aligned read set is read against
//! (`CreateReferenceStore` / `GetReferenceStore`). It is a resource of its own: stored
//! exactly once, keyed by the numeric id the modelled `^[0-9]+$` pattern describes, so
//! the create and every later read answer from the one record.
//!
//! Unlike a sequence store, a reference store carries NO status: neither
//! `CreateReferenceStoreResponse` nor `GetReferenceStoreResponse` models a status member,
//! so a store the create answered with is already usable and owes the clock nothing.

use super::*;

/// The resource portion a reference store ARN carries before its id.
pub const REFERENCE_STORE_ARN_RESOURCE_PREFIX: &str = "referenceStore/";

/// The resource type a reference store ARN names, named on its own because the tagging
/// path reads an ARN's resource type to decide which store a `resourceArn` addresses.
pub const REFERENCE_STORE_RESOURCE_TYPE: &str = "referenceStore";

/// How far above [`FIRST_SEQUENCE_STORE_ID`] the reference-store counter starts.
///
/// The modelled `ReferenceStoreId` is the same `^[0-9]+$` with length 10..36 as a
/// `SequenceStoreId`, so every id this mints is ten digits wide too. Offsetting it past
/// [`READ_SET_ID_OFFSET`] keeps a reference store id in its own range, so a cross-type
/// mix-up (a sequence store id handed to `GetReferenceStore`) resolves to nothing and is
/// answered "not found" instead of reaching an unrelated record.
pub const REFERENCE_STORE_ID_OFFSET: u64 = 3_000_000_000;

/// The most reference stores this emulator will hold.
///
/// Emulator resource guard, not an AWS quota — HealthOmics publishes no reference store
/// ceiling. A create past it is refused with the modelled
/// `ServiceQuotaExceededException`, the same way every other growth site in this slice is
/// capped.
pub const MAX_REFERENCE_STORES: usize = 500;

/// What every operation that resolves a modelled `ReferenceStoreId` answers when this
/// emulator holds no store for it.
///
/// The same wording class as [`SEQUENCE_STORE_NOT_FOUND_MESSAGE`]: fixed text naming the
/// kind of store that was requested and nothing of the request, so the one sentence
/// stands for every operation that looks a reference store up.
pub const REFERENCE_STORE_NOT_FOUND_MESSAGE: &str = "The specified reference store does not exist.";

/// One stored reference store: every member `CreateReferenceStore` and
/// `GetReferenceStore` report.
#[derive(Debug, Clone, Default)]
pub struct ReferenceStore {
    /// The decimal numeric id: this record's store key, rendered.
    pub id: String,
    pub arn: String,
    pub name: String,
    pub description: Option<String>,
    /// The server-side encryption settings the create named, when it named any.
    pub sse_config: Option<SseConfig>,
    pub creation_time_ms: i64,
    /// The tags the create carried, read back through the tagging operations: no `tags`
    /// member is modelled on either response.
    pub tags: BTreeMap<String, String>,
}

/// The ARN of the reference store `id` in `region`.
///
/// Well inside the modelled `ReferenceStoreArn` length (1..127): the account and region
/// are fixed and the id is at most 36 characters.
pub fn reference_store_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{REFERENCE_STORE_ARN_RESOURCE_PREFIX}{id}"),
    )
}

impl ComAmazonawsOmicsOmicsState {
    /// The reference store the modelled `ReferenceStoreId` `id` names, or `None`.
    pub fn reference_store(&self, id: &str) -> Option<&ReferenceStore> {
        self.reference_stores.get(&numeric_id(id)?)
    }

    /// The same record, for an operation that CHANGES the store, resolved by the same
    /// rule, so a read and a write cannot disagree about which store an id names. Reached
    /// today only by the ARN-addressed tagging path, which writes the store's own tags:
    /// this service models no update of a reference store's other members.
    pub fn reference_store_mut(&mut self, id: &str) -> Option<&mut ReferenceStore> {
        self.reference_stores.get_mut(&numeric_id(id)?)
    }

    /// Remove the reference store the modelled `ReferenceStoreId` `id` names, and answer the
    /// record that was removed (`None` when no store carries that id).
    ///
    /// A deleted store is GONE, not a record in a terminal status: nothing resolves its id
    /// afterwards, so every later call that names it answers "not found" rather than
    /// reporting a store a caller has already retired. The store's own tags go with it —
    /// they live ON the record ([`ReferenceStore::tags`]) — which is the same reclamation
    /// `DeleteSequenceStore` documents for a sequence store's tags, and so do the
    /// references it held and the import jobs that put them there
    /// ([`ComAmazonawsOmicsOmicsState::remove_reference_store_contents`]): each lives
    /// inside the store it names, so a record left behind would be one nothing could ever
    /// read.
    pub fn remove_reference_store(&mut self, id: &str) -> Option<ReferenceStore> {
        let key = numeric_id(id)?;
        let store = self.reference_stores.remove(&key)?;
        self.remove_reference_store_contents(key);
        Some(store)
    }

    /// Mint the next reference store id, from [`FIRST_SEQUENCE_STORE_ID`] plus
    /// [`REFERENCE_STORE_ID_OFFSET`] so every one is the ten-digit decimal the modelled
    /// `ReferenceStoreId` length admits and no reference store shares an id with a
    /// sequence store, an upload or a read set.
    pub fn next_reference_store_id(&mut self) -> (u64, String) {
        let key = FIRST_SEQUENCE_STORE_ID + REFERENCE_STORE_ID_OFFSET + self.next_reference_store_id;
        self.next_reference_store_id += 1;
        (key, key.to_string())
    }
}
