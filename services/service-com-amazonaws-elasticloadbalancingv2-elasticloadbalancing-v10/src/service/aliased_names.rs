// SPDX-License-Identifier: CC0-1.0

//! The NAMES a load balancer answers at besides the one it published itself: the names the
//! account's own DNS resolves to it.
//!
//! `LoadBalancer$DNSName` is "the public DNS name of the load balancer", and the standard way
//! a client reaches a load balancer under a name of its OWN is to publish a record for that
//! name in a zone it holds and point the record at the load balancer — an `A` or `AAAA` record
//! set whose `AliasTarget` is "the DNS domain name for another resource with which you want to
//! route traffic to" (`AliasTarget$DNSName`), or a `CNAME` whose value is that same name. A
//! client that then dials the name it published resolves it to the load balancer's own address
//! and sends its request there, carrying that name as the `Host` and as the name it asks for in
//! the handshake — and the load balancer answers it, because WHICH name a client used to find
//! the load balancer is no part of what decides the answer.
//!
//! RULE: a load balancer answers a request addressed to ANY name the account's own DNS resolves
//! to the address it published, not only to that address itself.
//!
//! That is what this module answers for [`super::data_plane`]: which addresses the name a
//! request was addressed to resolves to ([`resolved_targets`]), read from the Route 53 store of
//! the SAME shared engine, so a record a caller publishes starts resolving the name with it and
//! a record it deletes stops. Nothing is copied into this service's own records: a load balancer
//! answers under the names that resolve to it NOW.
//!
//! A chain is followed, because a published name may be a `CNAME` to another name of the
//! account before the record that names the load balancer ([`MAX_RESOLUTION_HOPS`] bounds it, so
//! a loop a caller publishes ends the walk instead of running forever).
//!
//! BOTH kinds of zone are read. A public zone is what resolves an internet-facing load
//! balancer's name for a client outside, and a PRIVATE zone — "visible only in the VPCs that
//! you specify" — is how an internal one's name is resolved by a client inside the network,
//! which is the only kind of client such a load balancer has.
//!
//! LOCK ORDER: this service's own store is held by the plane that calls in and the Route 53
//! store is taken under it — this service locks Elastic Load Balancing, then Route 53, never
//! the other way round. The DNS service takes no lock of this one (its own cross-reads reach
//! the engine-wide address registers, which are taken last by their own order), so the order is
//! this reading's to state and a cross-read added in the other direction has to keep it.

use ::service_com_amazonaws_route53_awsdnsv20130401::state as dns_store;

/// How many records deep a name is followed before the walk stops: the `CNAME` hops between
/// the name a client dialled and the record that names the load balancer.
///
/// A client publishes one or two hops ("www" to "site", "site" aliased at the load balancer),
/// so a handful is more than any real publication needs — and the bound is what makes a cycle
/// a caller published (two `CNAME`s naming each other) end the walk rather than run forever.
const MAX_RESOLUTION_HOPS: usize = 4;

/// The record types a name is resolved through: the two an `AliasTarget` may be published under
/// ("Amazon Route 53 … supports alias records for A and AAAA record types") and the one whose
/// value is itself a name.
const RESOLVED_TYPES: [&str; 3] = ["A", "AAAA", "CNAME"];

/// Every address or name the account's own DNS resolves `host` to, each in the one canonical
/// form the DNS service identifies a name by (`dns_store::canonical_dns_name`), so a caller
/// compares them with the same reading whatever spelling a record was published with.
///
/// Empty for a name no zone of the account publishes a record for, and for an engine carrying
/// no DNS store at all — which holds no zone, so it resolves nothing.
#[must_use]
pub fn resolved_targets<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    host: &str,
) -> Vec<String> {
    let Some(state) = dns_store::service_state(engine) else {
        return Vec::new();
    };
    let zones = state.lock();
    let mut named = dns_store::canonical_dns_name(host);
    let mut targets: Vec<String> = Vec::new();
    let mut walked: Vec<String> = Vec::new();
    for _hop in 0..MAX_RESOLUTION_HOPS {
        walked.push(named.clone());
        let mut followed: Option<String> = None;
        for zone in zones.zones.values() {
            if !dns_store::name_is_in_zone(&named, &zone.name) {
                continue;
            }
            for rr_type in RESOLVED_TYPES {
                for record in zone.records_at(&named, rr_type) {
                    // An alias record set carries no value of its own: what it resolves to is
                    // the resource its target names.
                    if let Some(alias) = record.alias_target.as_ref() {
                        push(&mut targets, dns_store::canonical_dns_name(&alias.dns_name));
                        continue;
                    }
                    for data in record.resource_records.iter().flatten() {
                        let value = dns_store::canonical_dns_name(&data.value);
                        // A `CNAME`'s value is itself a name: it is both something this name
                        // resolves to and the name the next hop resolves.
                        if rr_type == "CNAME" && !walked.contains(&value) {
                            followed = Some(value.clone());
                        }
                        push(&mut targets, value);
                    }
                }
            }
        }
        match followed {
            Some(next) => named = next,
            None => break,
        }
    }
    targets
}

/// Add `target` to `targets` unless it is already there, so one name resolved through two
/// zones is reported once.
fn push(targets: &mut Vec<String>, target: String) {
    if !targets.contains(&target) {
        targets.push(target);
    }
}

/// Whether `published` — the address or name a load balancer publishes — is what the DNS
/// resolved to in `target`, which is already in the canonical form [`resolved_targets`] reports.
#[must_use]
pub fn names_the_published_address(published: &str, target: &str) -> bool {
    !published.is_empty() && dns_store::canonical_dns_name(published) == target
}
