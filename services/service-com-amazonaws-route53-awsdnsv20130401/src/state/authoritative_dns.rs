// SPDX-License-Identifier: CC0-1.0

//! The AUTHORITATIVE DNS of this service's public hosted zones: the name servers a zone is
//! delegated to, the address they answer at, and the DNS message one of them answers a query
//! with.
//!
//! A public hosted zone is only observable through the delegation the control plane publishes:
//! `CreateHostedZone`/`GetHostedZone` report four name servers (`DelegationSet$NameServers`), and
//! a client that follows that delegation resolves one of those hosts to an address and asks the
//! server there for a name of the zone. Both halves are this service's: it published the names,
//! and it holds the record sets the answer comes out of. This module is both halves —
//!
//! * the ADDRESS those names answer at ([`name_server_address`]), which is the address this
//!   emulator serves their DNS at, so a name this service published resolves to a server that
//!   really answers for the zone rather than to nothing at all;
//! * the ANSWER itself: one DNS message in, one out, read off the zones and record sets this
//!   service's own operations write at the instant the query is carried. The same reading
//!   `TestDNSAnswer` answers a simulated query from
//!   ([`crate::ops::test_dns_answer::answer`]) — which record set of a routing group answers,
//!   and what an alias resolves to — so the checking tool and the name servers cannot disagree
//!   about what the zone holds.
//!
//! It is recorded in the register the components that CARRY such a query ask
//! ([`::service_common::authoritative_dns`]), so a client running inside this emulator reaches
//! the name servers of a zone without this service holding a socket of its own: a datagram or a
//! connection its carrier hands over is answered here, out of the live store. The carrier also
//! states WHERE the client that asked sits ([`Querier`]), which — beside the client subnet the
//! resolver stated in the query itself — is what a record set routing by the geographic origin of
//! a query is answered by ([`wire_origin`]).
//!
//! What this is NOT is a resolver: a name server is authoritative for the zones it holds and
//! recurses for nothing, so a query for a name under no public zone of this account is REFUSED
//! rather than answered or forwarded ([`RESPONSE_REFUSED`]).
//!
//! One answer is not read off the record sets at all: a `DNSKEY` question is answered out of the
//! zone's own DNSSEC state ([`answered_dnskey`], [`dnssec_answers`]), which is where a resolver
//! reads a signed zone's key set from.
//!
//! LOCK ORDER: this service's store is taken when a query is answered and released before the
//! reply is built; nothing else is held while it is taken. The KMS store, where the key that
//! signs a zone's key set lives, is taken only after this one is released.

use ::std::net::{IpAddr, Ipv4Addr};
use ::std::sync::Arc;

use ::service_common::authoritative_dns::{
    AuthoritativeDns, AuthoritativeDnsPlane, Querier, DNS_PORT,
};
use ::service_common::dns_record_wire::{
    record_type_keyword, resource_record, write_response_code, RESPONSE_NAME_ERROR,
    RESPONSE_NOT_IMPLEMENTED, RESPONSE_NO_ERROR, RESPONSE_REFUSED,
};
use ::service_com_amazonaws_kms_trentservice as kms;
use ::simple_dns::{Packet, PacketFlag, Question, ResourceRecord, QTYPE, TYPE};

use crate::ops::test_dns_answer::{answered_records, wire_origin, AnsweredValue, QueryOrigin};

use super::{
    canonical_dns_name, dns_sort_key, dnssec_answers, name_is_in_zone, signing_key,
    ComAmazonawsRoute53Awsdnsv20130401State, ServedPlanes, StoredZone,
};

/// The network every name server of this emulator's hosted zones answers DNS on: this machine's
/// own loopback network, which is where every plane this emulator serves in process is reached
/// ([`::service_common::dialable_data_planes`]).
const NAME_SERVER_NETWORK: u8 = 127;

/// How many addresses of that network name a HOST: the last octet `0` names the network itself
/// and `255` its broadcast address, so a name server's address is drawn from the 254 in between.
const NAME_SERVER_HOST_OCTETS: u8 = 254;

/// The address the name server published under `host` answers DNS at.
///
/// The names themselves stay what Route 53 publishes (`ns-<n>.awsdns-<n>.<tld>`, minted per zone
/// by [`ComAmazonawsRoute53Awsdnsv20130401State::mint_name_servers`]); what this answers is WHERE
/// one of them is reached — a client inside this emulator resolves the published name to this
/// address and exchanges a real DNS message with the server at it.
///
/// Each published host answers at its OWN address, so the four servers a zone is delegated to are
/// four servers a client can tell apart and address one at a time, and the one that served a
/// query can be named by the address it answers at ([`crate::ops::test_dns_answer`]). All of them
/// are addresses of the one machine this emulator serves its planes on, which are the only
/// addresses a server of this emulator can be reached at.
///
/// Read off the name itself through the maintained `sha2` digest rather than recorded beside it:
/// the address a published name answers at is then the same for as long as that name is
/// published, and the same for every hosted zone and reusable delegation set that publishes it,
/// with no second record to keep in step with the names. The network holds 254 host addresses
/// under each of its 65 536 interior pairs, so two names of one account share an address only
/// once an account publishes name servers in the thousands — far past the four a zone is
/// delegated to and the eight a reusable set shares — and two that did would be one server
/// published under two names, which answers for both zones alike.
#[must_use]
pub fn name_server_address(host: &str) -> IpAddr {
    use ::sha2::{Digest, Sha256};

    let digest = Sha256::digest(canonical_dns_name(host).as_bytes());
    IpAddr::V4(Ipv4Addr::new(
        NAME_SERVER_NETWORK,
        digest[0],
        digest[1],
        digest[2] % NAME_SERVER_HOST_OCTETS + 1,
    ))
}

/// Whether this account PUBLISHES a name server `matching` names: a name server is published by a
/// public hosted zone's own delegation set and by a reusable delegation set the account holds;
/// either way it is a server THIS emulator answers for.
///
/// Read off the published names themselves rather than off a second index of them, so a zone the
/// control plane has just created or deleted publishes exactly what it holds now; the reading
/// costs one comparison per name server the account publishes, which is four per hosted zone.
fn publishes_a_name_server(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    matching: impl Fn(&str) -> bool,
) -> bool {
    store
        .zones
        .values()
        .filter(|zone| !zone.private_zone)
        .flat_map(|zone| zone.name_servers.iter())
        .chain(
            store
                .delegation_sets
                .values()
                .flat_map(|set| set.name_servers.iter()),
        )
        .any(|host| matching(host))
}

/// The response codes a name server answers with are the tree's one reading of them
/// ([`::service_common::dns_record_wire`], imported above): no error, a name that does not exist
/// in the zone, a question of a type this server carries no record form of, and a query it will
/// not answer at all — "Refused - The name server refuses to perform the specified operation"
/// (RFC 1035 §4.1.1), which is what an authoritative server that recurses for nothing answers a
/// name under no zone it holds with.
///
/// The response code [`answer`] states for a name the zone holds no record at, which is the one
/// code of its three that is not `NOERROR`.
const NXDOMAIN_KEYWORD: &str = "NXDOMAIN";

/// How many questions of ONE message a name server here answers.
///
/// A client asks one question per message — "the question section … usually contains exactly one
/// entry" (RFC 1035 §4.1.2) — and a datagram is bounded only by how much it can carry, so this is
/// the bound on how much work one message can ask for: how many zone lookups it may multiply.
/// A message past it is dropped, as one that carries no readable DNS message is.
const MAX_QUESTIONS_PER_MESSAGE: usize = 16;

/// How many ALIAS records one answer is chased through: a name standing at a `CNAME` is answered
/// with that record and then with what the name it stands for holds, which may itself stand at
/// one. Bounded, so no arrangement of record sets makes one query spin; far above the one or two
/// hops a name stands behind.
const MAX_ALIAS_RECORDS: usize = 8;

/// The TTL an answer carries for a value NO record set of a zone here stands behind.
///
/// "If you're creating an alias resource record set, omit TTL. Amazon Route 53 uses the value of
/// the TTL for the alias target" (`ResourceRecordSet$TTL`) — so an alias to a record set is
/// served that record set's own TTL ([`AnsweredValue`]), and only an alias to an Amazon Web
/// Services resource, a target that is no record set of a zone here and carries no TTL to read,
/// is answered with the 60-second TTL Route 53 uses for one.
const ALIAS_ANSWER_TTL: i64 = 60;

/// The record type an alias at a name is held under, which is what a question about another type
/// is chased through.
const RECORD_TYPE_CNAME: &str = "CNAME";

/// The record type a zone's own AUTHORITY is held under at its apex, which a negative answer
/// carries ([`zone_authority`]).
const RECORD_TYPE_SOA: &str = "SOA";

/// This service's hosted zones as the register of authoritative DNS reaches them.
///
/// Holds the handle on the SAME store this service's operations write, so a query is answered out
/// of the zones and record sets as they are at the instant it is carried.
#[derive(Clone)]
pub struct AuthoritativeZones {
    /// The zones themselves, and the record sets they hold.
    zones: ::engine::ServiceState<ComAmazonawsRoute53Awsdnsv20130401State>,
    /// The KMS store, where the PRIVATE half of the customer managed key behind
    /// each key-signing key lives: a signed answer carries a signature that key
    /// made ([`signing_key::dnssec_signature`]), so the server reaches that
    /// store the same way every other reader of a key's material does. `None`
    /// for an engine that vends no KMS store, which is a server that signs
    /// nothing.
    signing_keys: Option<::engine::ServiceState<kms::state::ComAmazonawsKmsTrentserviceState>>,
    /// The registers of the data planes this emulator serves, which is where the
    /// ADDRESSES of the resource an alias target names are read from
    /// ([`super::alias_target_planes::ServedPlanes`]): a query for an alias to a
    /// resource of this emulator is answered with the address that resource
    /// answers at, in the family the question asked about.
    served: ServedPlanes,
}

/// Written by hand rather than derived: the state handle inside carries no `Debug`, and what is
/// diagnosable here is how many zones are served — never a name a client asked about.
impl ::std::fmt::Debug for AuthoritativeZones {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("AuthoritativeZones")
            .field("zones", &self.zones.lock().zones.len())
            .finish()
    }
}

impl AuthoritativeZones {
    /// This service's store in the shared engine, or `None` for an engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        super::service_state(engine).map(|zones| Self {
            zones,
            signing_keys: kms::state::service_state(engine),
            served: ServedPlanes::of(engine),
        })
    }
}

impl AuthoritativeDns for AuthoritativeZones {
    fn name_server_addresses(&self, name: &str) -> Vec<IpAddr> {
        let asked = canonical_dns_name(name);
        if asked.is_empty() {
            return Vec::new();
        }
        let store = self.zones.lock();
        // A name this account publishes a name server under resolves to the address that server
        // answers at; every other name is one this emulator's own DNS says nothing about.
        if publishes_a_name_server(&store, |published| canonical_dns_name(published) == asked) {
            return vec![name_server_address(&asked)];
        }
        Vec::new()
    }

    fn answers_at(&self, server: IpAddr, port: u16) -> bool {
        if port != DNS_PORT {
            return false;
        }
        let store = self.zones.lock();
        publishes_a_name_server(&store, |host| name_server_address(host) == server)
    }

    fn reply(
        &self,
        server: IpAddr,
        port: u16,
        query: &[u8],
        from: &Querier,
    ) -> Option<Vec<u8>> {
        if !self.answers_at(server, port) {
            return None;
        }
        let asked = Packet::parse(query).ok()?;
        if asked.questions.len() > MAX_QUESTIONS_PER_MESSAGE {
            return None;
        }
        let mut reply = Packet::new_reply(asked.id());
        // A query asked OF a name server is answered out of its own zones: it offers no
        // recursion, whether or not the client asked for it.
        let mut code = RESPONSE_NO_ERROR;
        // What the query's own OPT record asks for, read off its octets
        // ([`dnssec_answers::edns_request`]): whether this resolver asked for the
        // signatures of a signed zone, and whether it speaks EDNS(0) at all.
        let edns = dnssec_answers::edns_request(query);
        let mut to_sign: Vec<dnssec_answers::PendingSignature> = Vec::new();
        let store = self.zones.lock();
        // Where the query came from, as the one reading of a query's origin this service makes
        // ([`wire_origin`]): the client subnet the resolver stated in the query's own EDNS(0)
        // option, and the Region the client that carried the query sits in.
        let origin = wire_origin(edns.client_subnet, from.region());
        for question in &asked.questions {
            reply.questions.push(question.clone());
            let answered = answered_question(&store, question, origin, edns.dnssec_ok, &self.served);
            if answered.authoritative {
                reply.set_flags(PacketFlag::AUTHORITATIVE_ANSWER);
            }
            if answered.code != RESPONSE_NO_ERROR {
                code = answered.code;
            }
            for record in answered.records {
                reply.answers.push(record);
            }
            for record in answered.authority {
                reply.name_servers.push(record);
            }
            to_sign.extend(answered.signatures);
        }
        drop(store);
        // The signatures those answers still need. The key that makes each one
        // lives in the KMS store, so it is reached with THIS service's guard
        // already released — the two stores are never locked at once.
        for pending in to_sign {
            let Some(keys) = self.signing_keys.as_ref() else {
                break;
            };
            let made =
                signing_key::dnssec_signature(keys, pending.kms_arn(), pending.signed_material());
            if let Some(record) = made.and_then(|signature| pending.into_record(signature)) {
                reply.answers.push(record);
            }
        }
        // "If an OPT record is present in a received request, responders MUST include an OPT
        // record in their respective responses" (RFC 6891 §6.1.1), which is also where the DO
        // bit the query set is echoed ([`dnssec_answers::opt_answer`]).
        if let Some(opt) = dnssec_answers::opt_answer(edns) {
            reply.additional_records.push(opt);
        }
        let mut bytes = reply.build_bytes_vec().ok()?;
        // The RESPONSE CODE is written over the header the crate just built, through the tree's
        // one write of it ([`write_response_code`]).
        if !write_response_code(&mut bytes, code) {
            return None;
        }
        Some(bytes)
    }
}

/// What ONE question of a message came to: the records of the answer section, the records of the
/// AUTHORITY section, the response code, and whether this server holds the authority that says
/// so.
struct Answered {
    /// The answer section, in the order the server answered it.
    records: Vec<ResourceRecord<'static>>,
    /// The authority section: the zone's own `SOA` record on a NEGATIVE answer, and nothing on a
    /// positive one. "A negative answer that resulted from a name error (NXDOMAIN) should include
    /// the SOA record … in the authority section", and so should one that resulted from a type
    /// the name carries no record of (RFC 2308 §2.1, §2.2) — which is what tells a resolver how
    /// long it may remember the absence.
    authority: Vec<ResourceRecord<'static>>,
    /// The response code the client is answered with.
    code: u8,
    /// Whether the answer comes out of a zone this server is authoritative for.
    authoritative: bool,
    /// The signatures this answer still needs, for a resolver that asked for them: made
    /// with a key of another service's store, so they are computed once this service's
    /// guard is released ([`dnssec_answers::PendingSignature`]). Empty for every answer
    /// a zone's own record sets are enough for.
    signatures: Vec<dnssec_answers::PendingSignature>,
}

impl Answered {
    /// One POSITIVE answer, as it was read: the records themselves, and no authority section,
    /// because the answer itself is what the client asked for.
    fn of(records: Vec<ResourceRecord<'static>>, code: u8, authoritative: bool) -> Self {
        Self {
            records,
            authority: Vec::new(),
            code,
            authoritative,
            signatures: Vec::new(),
        }
    }

    /// One NEGATIVE answer out of `zone`: whatever was gathered, under `code`, with that zone's
    /// own `SOA` record in the authority section ([`Self::authority`]).
    fn negative(
        records: Vec<ResourceRecord<'static>>,
        code: u8,
        zone: &StoredZone,
    ) -> Self {
        Self {
            records,
            authority: zone_authority(zone),
            code,
            authoritative: true,
            signatures: Vec::new(),
        }
    }

    /// The answer to a query this server will not answer at all: a name under no zone it holds.
    fn refused() -> Self {
        Self::of(Vec::new(), RESPONSE_REFUSED, false)
    }

    /// The answer to a question of a type this server carries no record form of: it implements
    /// no answer for it, which is not a statement about the name (RFC 1035 §4.1.1's `Not
    /// Implemented`).
    fn not_implemented() -> Self {
        Self::of(Vec::new(), RESPONSE_NOT_IMPLEMENTED, false)
    }
}

/// What the zones of this account answer one question with.
///
/// The zone that answers is the one DELEGATED the name — the public zone whose own name is the
/// longest suffix of it ([`authoritative_zone`]), which is the zone whose name servers a client
/// following the delegation reaches. A name under no such zone is one this server holds no
/// authority for, so it is REFUSED rather than answered or recursed for.
///
/// Inside the zone the answer is the reading `TestDNSAnswer` makes of the same question
/// ([`answer`]): the record set of a routing group that answers, the values an alias resolves to,
/// `NOERROR` with no record for a name the zone holds no record of the asked-for type at, and
/// `NXDOMAIN` for a name it holds nothing at. A question about ALL types at a name is answered out
/// of every record set there ([`answered_every_type`]), and one about a type this server carries
/// no record form of is answered as a question it does not implement — never as a name the zone
/// holds nothing at.
///
/// A name standing at a `CNAME` is answered the way a name server answers one: the alias record
/// itself, and then what the name it stands for holds, chased while that name is still inside a
/// zone this server is authoritative for and bounded by [`MAX_ALIAS_RECORDS`].
fn answered_question(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    question: &Question<'_>,
    origin: QueryOrigin,
    dnssec_ok: bool,
    served: &ServedPlanes,
) -> Answered {
    let mut owner = canonical_dns_name(&question.qname.to_string());
    // A zone's DNSSEC key set is not one of its record sets: it is published from the
    // zone's own signing state, at its apex ([`answered_dnskey`]).
    if question.qtype == QTYPE::TYPE(TYPE::DNSKEY) {
        return answered_dnskey(store, &owner, dnssec_ok);
    }
    // WHICH record sets the question asks about: the type it names; every type the zone holds at
    // the name for a question about ALL of them ([`answered_every_type`]); and nothing at all for
    // a type this server carries no record form of, which is a question it does not implement
    // rather than a name the zone holds nothing at.
    let Some(record_type) = record_type_keyword(question.qtype) else {
        if question.qtype == QTYPE::ANY {
            return answered_every_type(store, &owner, origin, served);
        }
        return Answered::not_implemented();
    };
    let mut records: Vec<ResourceRecord<'static>> = Vec::new();
    for _hop in 0..MAX_ALIAS_RECORDS {
        let Some(zone) = authoritative_zone(store, &owner) else {
            // The chase left the zones of this account: what the alias stands for is a name
            // this server holds no authority for, so the answer is what it gathered so far.
            return if records.is_empty() {
                Answered::refused()
            } else {
                Answered::of(records, RESPONSE_NO_ERROR, true)
            };
        };
        let (code, values) = answered_records(store, zone, &owner, record_type, origin, served);
        if !values.is_empty() {
            records.extend(wire_records(&owner, record_type, &values));
            return Answered::of(records, RESPONSE_NO_ERROR, true);
        }
        // Nothing of the type asked about stands at the name. An ALIAS does, for every type but
        // the alias's own: it is answered, and the name it stands for is asked about next.
        let aliased = (record_type != RECORD_TYPE_CNAME)
            .then(|| answered_records(store, zone, &owner, RECORD_TYPE_CNAME, origin, served))
            .filter(|(_code, values)| !values.is_empty());
        let Some((_code, stands_for)) = aliased else {
            let code = if code == NXDOMAIN_KEYWORD {
                RESPONSE_NAME_ERROR
            } else {
                RESPONSE_NO_ERROR
            };
            // A name the zone does hold, answered with no record of the type asked about, is
            // still this zone's answer — and so is a name it holds nothing at. Either way it is
            // a NEGATIVE answer, which carries the zone's own authority
            // ([`Answered::negative`]).
            return Answered::negative(records, code, zone);
        };
        records.extend(wire_records(&owner, RECORD_TYPE_CNAME, &stands_for));
        let Some(next) = stands_for
            .first()
            .map(|answered| canonical_dns_name(&answered.value))
        else {
            return Answered::of(records, RESPONSE_NO_ERROR, true);
        };
        if next == owner {
            return Answered::of(records, RESPONSE_NO_ERROR, true);
        }
        owner = next;
    }
    // A chain longer than the bound is answered with what was gathered inside it.
    Answered::of(records, RESPONSE_NO_ERROR, true)
}

/// What a `DNSKEY` question is answered with: the key set the zone publishes at its APEX,
/// and the signatures over it for a resolver that asked for them.
///
/// A zone's keys are published by the zone's own name servers, so this is the one place the
/// control plane's DNSSEC state ([`dnssec_answers`]) becomes an answer. Three outcomes, each
/// out of that state alone:
///
/// * a name under no public zone of this account is REFUSED, as any other such name is;
/// * a zone that publishes a key set answers with it under `NOERROR` — plus an `RRSIG` over
///   that set per key-signing key in use when the query set the DO bit, which is what a
///   resolver asks the signatures with (RFC 4035 §3.2.1);
/// * a zone that publishes none answers NEGATIVELY: `NOERROR` with an empty answer section
///   and the zone's own `SOA` in the authority section, which is the NODATA answer RFC 2308
///   §2.2 defines and what tells a resolver the zone exists and is not signed.
///
/// The keys stand at the apex and nowhere else, so the same question at any other name of
/// the zone is a name carrying no record of the type asked about — or, for a name the zone
/// holds nothing at, a name that does not exist.
fn answered_dnskey(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    owner: &str,
    dnssec_ok: bool,
) -> Answered {
    let Some(zone) = authoritative_zone(store, owner) else {
        return Answered::refused();
    };
    if owner != zone.name {
        let code = if zone.holds_record_name(owner) {
            RESPONSE_NO_ERROR
        } else {
            RESPONSE_NAME_ERROR
        };
        return Answered::negative(Vec::new(), code, zone);
    }
    let records = dnssec_answers::dnskey_records(zone);
    if records.is_empty() {
        return Answered::negative(Vec::new(), RESPONSE_NO_ERROR, zone);
    }
    let mut answered = Answered::of(records, RESPONSE_NO_ERROR, true);
    if dnssec_ok {
        answered.signatures = dnssec_answers::pending_signatures(zone);
    }
    answered
}

/// The AUTHORITY section a negative answer out of `zone` carries: that zone's own `SOA` record,
/// which is the record a resolver reads the negative-caching TTL off (RFC 2308 §3).
///
/// Empty for a zone holding no `SOA` record set — a zone whose own apex records the account has
/// taken away, which is a zone with no authority to state.
fn zone_authority(zone: &StoredZone) -> Vec<ResourceRecord<'static>> {
    let apex = zone.name.clone();
    let values: Vec<AnsweredValue> = zone
        .records_at(&apex, RECORD_TYPE_SOA)
        .iter()
        .flat_map(|record| {
            record
                .resource_records
                .iter()
                .flatten()
                .map(|value| AnsweredValue {
                    value: value.value.clone(),
                    ttl: record.ttl,
                })
        })
        .collect();
    wire_records(&apex, RECORD_TYPE_SOA, &values)
}

/// What a question about EVERY type at a name is answered with: the record sets the zone holds at
/// that name, each read through the same reading a question about its own type is
/// ([`answered_question`]).
///
/// "`*` A request for all records" (RFC 1035 §3.2.3), so the answer is the name's own record sets
/// rather than one type's. A name the zone holds nothing at is still the negative answer that
/// zone states, and a name under no zone of this account is refused as any other such name is.
fn answered_every_type(
    store: &ComAmazonawsRoute53Awsdnsv20130401State,
    owner: &str,
    origin: QueryOrigin,
    served: &ServedPlanes,
) -> Answered {
    let Some(zone) = authoritative_zone(store, owner) else {
        return Answered::refused();
    };
    let mut records: Vec<ResourceRecord<'static>> = Vec::new();
    for record_type in types_at(zone, owner) {
        let (_code, values) = answered_records(store, zone, owner, &record_type, origin, served);
        records.extend(wire_records(owner, &record_type, &values));
    }
    if records.is_empty() {
        let code = if zone.holds_record_name(owner) {
            RESPONSE_NO_ERROR
        } else {
            RESPONSE_NAME_ERROR
        };
        return Answered::negative(records, code, zone);
    }
    Answered::of(records, RESPONSE_NO_ERROR, true)
}

/// The record types `zone` holds a record set at `owner` of, in the order the zone holds them —
/// one entry per type however many members a routing group at that name and type has.
fn types_at(zone: &StoredZone, owner: &str) -> Vec<String> {
    let name_key = dns_sort_key(owner);
    let mut types: Vec<String> = Vec::new();
    for held in zone
        .records
        .keys()
        .filter(|held| held.name_sort_key == name_key)
    {
        if !types.contains(&held.rr_type) {
            types.push(held.rr_type.clone());
        }
    }
    types
}

/// The PUBLIC hosted zone this server answers `name` out of: the zone whose own name is the
/// longest suffix of it, which is the zone the name is delegated to.
///
/// `None` for a name under no public zone of this account. A PRIVATE zone is never one of them:
/// it is answered only inside the VPCs it is associated with ("This call only supports querying
/// public hosted zones", `TestDNSAnswer`), by the resolver of such a VPC
/// ([`::service_common::vpc_private_dns`]), and never by a public delegation.
fn authoritative_zone<'a>(
    store: &'a ComAmazonawsRoute53Awsdnsv20130401State,
    name: &str,
) -> Option<&'a StoredZone> {
    store
        .zones
        .values()
        .filter(|zone| !zone.private_zone && name_is_in_zone(name, &zone.name))
        .max_by_key(|zone| zone.name.len())
}

/// The ANSWER RECORDS one record set's values are carried in, under the name they were asked
/// about and with the TTL the record set they were read off holds them for
/// ([`AnsweredValue`]).
///
/// Each value carries its OWN TTL rather than one read off the name asked about: the record set
/// an answer's data came from is not always the one standing at that name — an ALIAS holds no
/// TTL and "Amazon Route 53 uses the value of TTL for the alias target"
/// (`ResourceRecordSet$TTL`), and a WILDCARD answers for a name it covers with its own TTL. A
/// value no record set of a zone this service holds stands behind — an alias to an Amazon Web
/// Services resource — carries [`ALIAS_ANSWER_TTL`].
///
/// A value this emulator carries no wire form of is left out, which is a record set the zone's
/// own write path could not have written
/// ([`::service_common::dns_record_wire::resource_record`]).
fn wire_records(
    name: &str,
    record_type: &str,
    values: &[AnsweredValue],
) -> Vec<ResourceRecord<'static>> {
    values
        .iter()
        .filter_map(|answered| {
            resource_record(
                name,
                record_type,
                answered.ttl.unwrap_or(ALIAS_ANSWER_TTL),
                &answered.value,
            )
        })
        .collect()
}

/// Record this service as the authoritative DNS of `engine`'s public hosted zones, which it does
/// when it is mounted on it ([`crate::service::EmulatedService::new`]).
///
/// A component of ANOTHER crate that carries a query to a zone's published name servers then
/// reads the address those names answer at, and the reply itself, out of that register instead of
/// holding a copy of the zones.
pub fn register_as_the_authoritative_dns<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(register), Some(zones)) = (
        AuthoritativeDnsPlane::of(engine),
        AuthoritativeZones::of(engine),
    ) {
        register.registering(Arc::new(zones));
    }
}
