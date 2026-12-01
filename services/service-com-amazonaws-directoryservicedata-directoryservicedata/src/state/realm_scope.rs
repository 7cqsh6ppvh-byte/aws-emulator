// SPDX-License-Identifier: CC0-1.0

//! WHICH DOMAIN a request may ask this data plane about: the realm scope of a call.
//!
//! Every realm-valued member of this API (`Realm`, `MemberRealm`) names the domain the
//! objects a call is about live in, and it is optional because the call may reach outside
//! the directory's own domain: "This parameter is optional, so you can return groups
//! outside of your Managed Microsoft AD domain. When no value is defined, only your Managed
//! Microsoft AD groups are returned. This value is case insensitive and defaults to your
//! Managed Microsoft AD domain."
//! (`smithy_query(query="doc",shape="ListGroupsForMemberRequest",member="Realm",model_path="services/service-com-amazonaws-directoryservicedata-directoryservicedata/smithy-model/com-amazonaws-directoryservicedata-directoryservicedata.json")`).
//!
//! A domain OUTSIDE the directory's own is reachable only across a TRUST relationship the
//! directory holds with it — that relationship is the control plane's record
//! (`ds:CreateTrust`, read here through that plane's own store) — so a realm that is
//! neither the directory's own domain nor a domain it trusts names a domain this directory
//! cannot query at all, and the request is refused rather than answered about some other
//! domain. The modelled `ValidationExceptionReason` carries the value for exactly that
//! refusal, `INVALID_REALM`
//! (`smithy_query(query="shape",shape="ValidationExceptionReason")`).
//!
//! A realm the directory DOES trust is answered: this plane holds the objects of the
//! directory's own domain only, so a call scoped to a trusted domain reports none of them —
//! which is what each operation's own realm filter already decides.
//!
//! LOCK ORDER: the check reads the CONTROL plane's store (for the directory's trusts), so a
//! handler runs it BEFORE it locks this service's own store, the order every cross-plane
//! read of this crate keeps (see `crate::state::ad_directory_inventory`).

use ::std::time::SystemTime;

use ::service_com_amazonaws_directoryservice_directoryservice_20150416::state as control_plane;

use crate::ops::types::ValidationException;

/// The `ValidationException` `Reason` for a realm the directory a call names cannot answer
/// about. One of `ValidationExceptionReason`'s modelled values.
pub const INVALID_REALM: &str = "INVALID_REALM";

/// The refusal a request earns when a realm-valued member names a domain the directory it
/// is addressed to neither owns nor trusts, or `None` when every realm the request named is
/// one that directory can answer about.
///
/// `requested` is the values of the request's realm-valued members (`Realm`, `MemberRealm`),
/// each `None` when the request left that member out: the refusal is the same sentence
/// whichever of them cannot be reached, because what it states is the directory the realm
/// could not be resolved for.
pub fn unreachable_realm<Eng: Send + Sync + 'static>(
    engine: &Eng,
    directory_id: &str,
    directory_realm: &str,
    requested: &[Option<&str>],
) -> Option<ValidationException> {
    for realm in requested {
        let Some(realm) = realm else {
            // A member the request left out names the directory's own domain.
            continue;
        };
        if crate::state::realm_matches(Some(realm), directory_realm) {
            continue;
        }
        if trusted_domain(engine, directory_id, realm) {
            continue;
        }
        return Some(invalid_realm(directory_id));
    }
    None
}

/// The `ValidationException` payload for a realm this directory cannot answer about: the
/// sentence Directory Service Data states for it — fixed text around the `DirectoryId` the
/// request named, which is its only variable part — and the modelled [`INVALID_REALM`]
/// reason.
///
/// The realm the request carried is not quoted: what the caller has to change is the realm
/// it sent, which it already holds, and the directory's trusts are not the caller's to read
/// off a refusal.
fn invalid_realm(directory_id: &str) -> ValidationException {
    ValidationException {
        message: Some(format!("Invalid realm for directory {directory_id}.")),
        reason: Some(INVALID_REALM.to_string()),
    }
}

/// Whether the control plane records a trust relationship `directory_id` HOLDS with the
/// domain `realm`.
///
/// Read from that plane's own store rather than from a copy here: the trusts of a directory
/// are created, verified and torn down by `ds`, so the relationships a directory holds are
/// whatever that plane answers `DescribeTrusts` with. A process with no control plane
/// mounted holds no trust, so the directory's own domain is the only one it can answer
/// about.
fn trusted_domain<Eng: Send + Sync + 'static>(
    engine: &Eng,
    directory_id: &str,
    realm: &str,
) -> bool {
    let Some(state) = control_plane::service_state(engine) else {
        return false;
    };
    let mut store = state.lock();
    // The trust states the clock already owes are materialised before they are read, so a
    // relationship whose establishment has failed is not read as one the directory holds —
    // exactly as every operation of that plane reads them.
    store.advance_clock(SystemTime::now());
    store.trust_of(directory_id, realm).is_some()
}
