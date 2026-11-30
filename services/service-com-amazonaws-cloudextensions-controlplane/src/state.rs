// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-cloudextensions-controlplane service.
//!
//! One store holds two very different things, which is why this module is split by
//! concern:
//!
//! * the EXTENSION CATALOG ([`catalog`]) — released, immutable service data, seeded when
//!   the store is created and never written by a request. `Extension` is modelled as a
//!   resource with only `read` and `list` lifecycle operations, so nothing a caller can
//!   call adds to it.
//! * the PROFILES ([`profiles`]) a caller creates, each holding its own profile entries.
//!
//! Everything a read reports about an entry that the catalog or the owning profile
//! already knows — the extension's display name, its latest version, the version the
//! entry's policy selects, the defaults the entry inherits, the settings in force — is
//! COMPUTED from those two at read time ([`views`]) rather than copied into the entry, so
//! a reader cannot drift from the catalog.

mod catalog;
mod pagination;
mod profiles;
mod refusals;
mod views;

pub use catalog::*;
pub use pagination::*;
pub use profiles::*;
pub use refusals::*;
pub use views::*;

use std::collections::BTreeMap;

/// The `arnNamespace` of this service, the third segment of every ARN it mints (see the
/// crate's `OPERATIONS.md`).
pub const ARN_NAMESPACE: &str = "cloudextensions";

/// The region a request that carries no SigV4 credential scope is served in.
pub const DEFAULT_REGION: &str = "us-east-1";

/// How many profiles this store holds at once, across every region: the account-wide
/// ceiling `CreateProfile` answers its modelled `ServiceQuotaExceededException` past.
///
/// It is also what keeps the store finite however many profiles are created and however
/// many regions a caller signs for — the only collection in it that a request can grow
/// without bound otherwise. Entries need no second ceiling: a profile holds at most one
/// entry per extension ("Each profile can have one entry per extension." — the
/// `ProfileEntry` resource), so the catalog bounds them.
pub const MAX_PROFILES: usize = 100;

/// The largest page any listing in this service builds, and the page size a request that
/// omits `maxResults` is served: the maximum of the modelled `maxResults` range (1..100).
///
/// The centralized request walk already refuses a `maxResults` outside that range, but no
/// listing here depends on that — each clamps into `1..=MAX_PAGE_SIZE`, so the page it
/// allocates is sized by the server and never by the request.
pub const MAX_PAGE_SIZE: usize = 100;

/// Per-service state for com-amazonaws-cloudextensions-controlplane. A handler reaches it through [`service_state`].
#[derive(Debug)]
pub struct ComAmazonawsCloudextensionsControlplaneState {
    /// The released extensions this service publishes, by `ExtensionId` — seeded service
    /// data, read by every reader and written by no request.
    extensions: BTreeMap<String, Extension>,
    /// The profiles of each region, by the region of their ARNs. A profile is reachable
    /// only through the region it was created in, which is the region its ARN names.
    regions: BTreeMap<String, RegionalProfiles>,
    /// How many ids this store has minted, the uniqueness half of [`Self::next_id`].
    ids_minted: u64,
    /// The secret this store's page tokens are authenticated under, so a `nextToken` it
    /// did not mint names no position in any of its listings.
    page_tokens: ::service_common::page_tokens::PageTokenKey,
}

impl Default for ComAmazonawsCloudextensionsControlplaneState {
    /// A store holding the seeded extension catalog and no profiles.
    ///
    /// The catalog is part of what the service IS, not something a caller creates, so it
    /// is here rather than behind a write path: `ListExtensions` pages over exactly these
    /// records, and `CreateProfileEntry` resolves an `extensionIdentifier` against them.
    fn default() -> Self {
        Self {
            extensions: seeded_catalog(),
            regions: BTreeMap::new(),
            ids_minted: 0,
            page_tokens: ::service_common::page_tokens::PageTokenKey::new(),
        }
    }
}

impl ComAmazonawsCloudextensionsControlplaneState {
    /// The next service-generated id, in the shape `Id` models (pattern
    /// `^[a-z0-9]{10,63}$`): the minting instant and a per-store sequence number in
    /// lowercase hexadecimal, 20 characters.
    ///
    /// The sequence number makes two ids of one store always differ — it is 32 bits wide,
    /// so the count cannot wrap within the life of a store — and the instant keeps the ids
    /// of two stores apart. An id is an OPAQUE handle — nothing about a profile or an entry
    /// can be read back out of it.
    pub fn next_id(&mut self, now_millis: i64) -> String {
        self.ids_minted = self.ids_minted.wrapping_add(1);
        format!(
            "{:012x}{:08x}",
            (now_millis as u64) & 0xffff_ffff_ffff,
            self.ids_minted & 0xffff_ffff,
        )
    }

    /// The key this store's page tokens are authenticated under. `Copy`, so a listing can
    /// take it off the store and go on to borrow the records it is about to report.
    pub fn page_token_key(&self) -> ::service_common::page_tokens::PageTokenKey {
        self.page_tokens
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsCloudextensionsControlplaneState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsCloudextensionsControlplaneState>)
}

/// Now, as Unix epoch milliseconds.
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A stored epoch-millisecond instant as the modelled `IsoTimestamp`.
pub fn timestamp(millis: i64) -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from_millis(millis)
}

/// The region this request is addressed to: the region field of its SigV4 credential
/// scope, or [`DEFAULT_REGION`] when the request carries none.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}

/// The ARN of the profile `id` in `region`, from the `Profile` resource's own ARN
/// template (`profiles/{profileIdentifier}`).
pub fn profile_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("profiles/{id}"))
}

/// The ARN of the entry `entry_id` of the profile `profile_id` in `region`, from the
/// `ProfileEntry` resource's own ARN template
/// (`profiles/{profileIdentifier}/entries/{profileEntryIdentifier}`).
pub fn profile_entry_arn(region: &str, profile_id: &str, entry_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("profiles/{profile_id}/entries/{entry_id}"),
    )
}

/// The ARN of the extension `id`, from the `Extension` resource's own ARN template
/// (`extensions/{extensionIdentifier}`).
///
/// The catalog is one published set of releases for the whole partition, which is what
/// the resource's `noRegion` ARN annotation says, so the region segment is empty.
pub fn extension_arn(id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, "", &format!("extensions/{id}"))
}
