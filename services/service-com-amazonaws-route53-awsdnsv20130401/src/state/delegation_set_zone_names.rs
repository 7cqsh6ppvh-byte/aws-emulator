// SPDX-License-Identifier: CC0-1.0

//! Which hosted zone names can share one reusable delegation set, and the
//! sentence a zone that would collide with one already in the set is refused
//! with.
//!
//! `ConflictingDomainExists`'s own documentation, for the case "Create a public
//! hosted zone": "Two hosted zones that have the same name or that have a
//! parent/child relationship (example.com and test.example.com) can't have any
//! common name servers. You tried to create a hosted zone that has the same name
//! as an existing hosted zone or that's the parent or child of an existing hosted
//! zone, and you specified a delegation set that shares one or more name servers
//! with the existing hosted zone."
//!
//! A reusable delegation set is exactly four name servers shared by every zone
//! created in it, so two such zones share ALL of their name servers: those four
//! hosts would be authoritative for two zones whose namespaces overlap, with no
//! way for a resolver to tell which answer belongs to which zone. The collision
//! is therefore refused at the create rather than stored.
//!
//! A READ of the zone store: nothing here writes, so gating a create never
//! changes what a later caller sees.

use crate::state::{dns_lower_labels, ComAmazonawsRoute53Awsdnsv20130401State, StoredZone};

/// The hosted zone already created in the reusable delegation set `set_id` whose
/// name collides with `name`, if there is one.
///
/// Two names collide when they are the same name or when one lies inside the
/// other — the parent/child relationship the error's documentation names — which
/// is a comparison of their LABELS: a child's labels end with its parent's.
pub fn conflicting_zone<'store>(
    store: &'store ComAmazonawsRoute53Awsdnsv20130401State,
    set_id: &str,
    name: &str,
) -> Option<&'store StoredZone> {
    let requested = dns_lower_labels(name);
    store.zones.values().find(|zone| {
        zone.delegation_set_id.as_deref() == Some(set_id) && {
            let existing = dns_lower_labels(&zone.name);
            existing.ends_with(&requested) || requested.ends_with(&existing)
        }
    })
}

/// How the service words that refusal (`ConflictingDomainExists`, HTTP 400).
///
/// REQUEST-DERIVED: the delegation set the create asked for and the name it
/// asked for, each as the request spelled it. The sentence states the one fact a
/// caller can act on — this set already serves a name that overlaps — and names
/// no zone of the account, because the zone holding the set is not what the
/// caller asked about. The `DelegationSetId:` inside the sentence is part of the
/// fixed text, beside the member name that precedes it.
pub fn conflict_message(requested_set_id: &str, requested_name: &str) -> String {
    format!(
        "Cannot create hosted zone with DelegationSetId DelegationSetId:{requested_set_id} as \
         the DNSName {requested_name} conflicts with existing ones sharing the delegation set"
    )
}
