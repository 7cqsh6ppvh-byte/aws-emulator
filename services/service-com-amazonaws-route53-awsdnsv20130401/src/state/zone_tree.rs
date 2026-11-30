// SPDX-License-Identifier: CC0-1.0

//! The tree of names INSIDE one hosted zone: which record set of the zone answers for a name
//! the zone holds no record set of its own at, and where the zone's own authority ends.
//!
//! A zone's record sets stand at names, and a name is a PATH: what answers for it depends on
//! the names above it as well as on itself. Two readings of that path are needed wherever a
//! zone is asked what it answers — the simulated query `TestDNSAnswer` answers and the real
//! query a name server of this emulator answers both go through them
//! ([`crate::ops::test_dns_answer::answer`]), so the checking tool and the name servers cannot
//! disagree about which record set answers:
//!
//! * the WILDCARD that covers a name ([`wildcard_source_of_synthesis`]) — a record set whose
//!   leftmost label is `*` answers for the names below its parent that hold no record of their
//!   own;
//! * the DELEGATION that ends the zone's authority ([`delegation_cut`]) — an `NS` record set at
//!   a name other than the zone's apex hands that name and everything below it to another
//!   zone's name servers.
//!
//! Both walk UP from the queried name, so the work of one query is bounded by that name's own
//! labels — the model bounds a queried name's length (`DNSName`, len 0..1024) — and by the
//! record sets the zone holds at the few names along the way, never by the zone's size.

use super::{canonical_dns_name, dns_parent_names, name_is_in_zone, StoredZone};

/// The leftmost LABEL a wildcard record set stands at.
///
/// `ResourceRecordSet$Name`'s own documentation: "You can use the asterisk (*) wildcard to
/// replace the leftmost label in a domain name, for example, `*.example.com` … The * must
/// replace the entire label. For example, you can't specify `*prod.example.com` or
/// `prod*.example.com`. The * can't replace any of the middle labels … If you include * in any
/// position other than the leftmost label in a domain name, DNS treats it as an * character
/// (ASCII 42), not as a wildcard." So a wildcard stands at ONE label, the leftmost, and the
/// name it is spelled in is the name of the record set — held and compared in the canonical
/// form every name of this store is ([`canonical_dns_name`], which spells the `*` as its
/// escape code).
pub const WILDCARD_LABEL: &str = "*";

/// The `RRType` a DELEGATION is held under.
///
/// An `NS` record set names the name servers authoritative for a name: the zone's own at its
/// apex — the delegation set `CreateHostedZone` publishes — and a delegated subdomain's at the
/// name where that subdomain's own authority begins.
pub const RECORD_TYPE_NS: &str = "NS";

/// The name of the WILDCARD record set that answers for `name` of `rr_type`, when the zone
/// holds one that covers it.
///
/// A wildcard record set answers for the names BELOW its own parent that hold no record set of
/// their own, which is the matching rule of the DNS domain-name format
/// `ResourceRecordSet$Name` points at: `*.example.com` answers for a subdomain of
/// `example.com` whether that subdomain is one label deeper or several, and a record set
/// created at a covered name takes precedence over the wildcard at its own name. A name the
/// zone DOES hold a record set at — of any type, since the record set standing at a name is
/// what answers for it — is therefore answered from that name and never from a wildcard.
///
/// The CLOSEST wildcard answers: the walk goes up from the name's immediate parent, so
/// `*.sub.example.com` answers for `host.sub.example.com` even when `*.example.com` covers the
/// same name as well. It stops at the zone's apex, because a wildcard above the apex stands in
/// another zone, which this zone answers nothing out of.
///
/// No `NS` answer is ever synthesised from a wildcard: `ResourceRecordSet$Name`'s own
/// documentation is that "you can't use the * wildcard for resource records sets that have a
/// type of NS", so a wildcard is not a source of synthesis for that type.
pub fn wildcard_source_of_synthesis(
    zone: &StoredZone,
    name: &str,
    rr_type: &str,
) -> Option<String> {
    if rr_type == RECORD_TYPE_NS || zone.holds_record_name(name) {
        return None;
    }
    dns_parent_names(name)
        .into_iter()
        .take_while(|ancestor| name_is_in_zone(ancestor, &zone.name))
        .map(|ancestor| canonical_dns_name(&format!("{WILDCARD_LABEL}.{ancestor}")))
        .find(|wildcard| zone.holds_record_name(wildcard))
}

/// The DELEGATION `name` lies at or below, when the zone holds one above it: the name of the
/// `NS` record set that hands authority to another zone's name servers.
///
/// `TestDNSAnswer`'s own documentation: "The TestDnsAnswer returns information similar to what
/// you would expect from the answer section of the dig command. Therefore, if you query for
/// the name servers of a subdomain that point to the parent name servers, those will not be
/// returned." A delegation is held in the parent zone as an `NS` record set at the delegated
/// name, and it is not ANSWER-section data of this zone: the servers it names are authoritative
/// for that name and everything below it, so it is the point where this zone's own authority
/// ends.
///
/// The zone's APEX `NS` record set is never a cut: it is the zone's own delegation — the four
/// name servers `CreateHostedZone` publishes — and it is answered as this zone's data.
///
/// The walk starts at the name itself and goes up to the apex, so the cut is found whether the
/// query asks about the delegated name or about a name below it.
pub fn delegation_cut(zone: &StoredZone, name: &str) -> Option<String> {
    let canonical = canonical_dns_name(name);
    ::std::iter::once(canonical)
        .chain(dns_parent_names(name))
        .take_while(|candidate| name_is_in_zone(candidate, &zone.name))
        .filter(|candidate| *candidate != zone.name)
        .find(|candidate| !zone.records_at(candidate, RECORD_TYPE_NS).is_empty())
}
