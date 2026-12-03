// SPDX-License-Identifier: CC0-1.0

//! Which record sets of one name and type ANSWER a query, as a resolver of another crate that
//! answers out of these zones reads it.
//!
//! One name and type of a zone are served either by a single record set carrying no routing
//! policy or by a GROUP whose members share that name and type and are told apart by their
//! `SetIdentifier` — and which members of a group answer is the group's own policy: "up to eight
//! healthy records" for a multivalue group (`ResourceRecordSet$MultiValueAnswer`), one member in
//! proportion to its `Weight` for a weighted one, the healthy role of a failover pair, the member
//! whose location covers the query for a geolocation one. That decision is this service's, made
//! once ([`crate::ops::test_dns_answer`]) for the checking tool, for the name servers a public
//! zone is delegated to ([`super::authoritative_dns`]) and here.
//!
//! It is read through this module by the Resolver data plane of a VPC, which answers a query
//! asked inside the VPC out of the PRIVATE hosted zones associated with it: that resolver holds
//! no copy of the policies, so a group it answers with and a group this service's own answer
//! paths answer with cannot disagree.

use crate::ops::test_dns_answer::{answering_members, origin_of};
use crate::ops::types::shared_types::ResourceRecordSet;

use super::ComAmazonawsRoute53Awsdnsv20130401State;

/// The members of `group` — the record sets of ONE name and type, as
/// [`super::StoredZone::records_at`] answers them — that answer a query right now: all of them
/// for a single record set carrying no routing policy, and the ones its policy selects for a
/// group that carries one.
///
/// EMPTY for an empty group, and for a group whose policy selects no member at all (a
/// geolocation group holding no default member answers "no answer" for an origin none of its
/// locations covers).
///
/// The query is placed the way one that arrived over the wire is: the client is the resolver that
/// asked and it names no EDNS(0) client subnet of its own, which is the same reading the name
/// servers of a public zone take ([`super::authoritative_dns`]).
#[must_use]
pub fn answering_record_sets<'a>(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    group: &[&'a ResourceRecordSet],
) -> Vec<&'a ResourceRecordSet> {
    answering_members(store, group, origin_of(None, None, None))
}
