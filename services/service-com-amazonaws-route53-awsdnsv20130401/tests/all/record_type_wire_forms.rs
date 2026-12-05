// SPDX-License-Identifier: CC0-1.0

//! The WIRE FORM every record type a hosted zone may hold is answered in.
//!
//! RULE: a query for any record type the API lets a record set carry (`ResourceRecordSet$Type`'s
//! own value set) is answered out of the zone's record sets in THAT TYPE's own wire form — the
//! type's code, its data octets, the owner name asked about and the record set's TTL, under
//! `NOERROR` with the authority bit set — and a name of the zone holding no record set of the type
//! asked about is answered NODATA: `NOERROR`, no answer record, and the zone's apex `SOA` in the
//! authority section. No type a record set may carry is answered as a question the server does not
//! implement.
//!
//! The rows span the record TYPE across that whole value set — the types whose record form the
//! message crate carries and the types a record carries by its own code alone — the number of
//! values at one name, a type whose data carries a domain name and types whose data does not, and
//! the two outcomes a query for such a type has (the record set, and the absence of one).
//!
//! Three of those types ([`ASKED_BY_ITS_OWN_TYPE`]) are asked about only as part of EVERY type at
//! a name, which is how a question can reach them at all.
//!
//! Nothing here is canned: each answer is read off the record set `ChangeResourceRecordSets` wrote,
//! and the data octets each row expects are laid out from the RFC that defines that type rather
//! than read back from the server.

use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_body, RecordRow, Reply,
};

/// The zone every row is published in and asked inside.
const ZONE: &str = "wire.example.com";

/// The id of every query this suite frames, one exchange being built and read back before the
/// next is framed.
const QUERY_ID: u16 = 0x4c3a;

/// The type code of the `SOA` record a negative answer carries in its authority section, as RFC
/// 1035 §3.2.2 numbers it.
const SOA_TYPE_CODE: u16 = 6;

/// The name of the zone that holds a record set of ONE type, which every other type's query is
/// asked at to read the absence of a record set of that type back.
const NAME_WITH_ONE_TYPE: &str = "api.wire.example.com";

/// The types a question can NAME: the message layer every DNS exchange of this emulator is read
/// with reads a question's type out of the set of types it names, and refuses a code outside that
/// set before the question reaches a zone — so a question about one of the other types
/// (`SSHFP`, `TLSA`, `SPF`) is carried only as a question about every type at a name.
const ASKED_BY_ITS_OWN_TYPE: &[&str] = &["A", "TXT", "CAA", "DS", "NAPTR", "SVCB", "HTTPS"];

/// One record type a record set may carry, as a row: the record set to publish, the code the type
/// travels under, and the data octets each of its values travels as.
struct Row {
    case: &'static str,
    /// The keyword a record set spells the type with, which is also what a query asks for.
    keyword: &'static str,
    /// The type's own code on the wire, from the RFC that defines the type (`CAA` 257, RFC 8659
    /// §4.1; `DS` 43, RFC 4034 §5; `SSHFP` 44, RFC 4255 §3.1; `TLSA` 52, RFC 6698 §7.1; `SVCB` 64
    /// and `HTTPS` 65, RFC 9460 §14.1; `SPF` 99, RFC 4408 §3; `NAPTR` 35, RFC 3403 §4; `A` 1 and
    /// `TXT` 16, RFC 1035 §3.2.2).
    code: u16,
    name: &'static str,
    ttl: i64,
    values: &'static [&'static str],
    /// The octets the answer must carry for each value, in the order the values stand: the whole
    /// data of a type whose data carries no domain name, and the part before (or after) the name
    /// for a type whose data does, since a name on the wire may be compressed (RFC 1035 §4.1.4).
    octets: Vec<Vec<u8>>,
}

/// The data octets one `CAA` value travels as: the flags octet, the tag as a character string,
/// and the value's own octets (RFC 8659 §4.1.1).
fn authorization_octets(flags: u8, tag: &str, value: &str) -> Vec<u8> {
    let mut octets = vec![flags, u8::try_from(tag.len()).expect("a short tag")];
    octets.extend_from_slice(tag.as_bytes());
    octets.extend_from_slice(value.as_bytes());
    octets
}

/// The data octets one `DS` value travels as: the key tag, the algorithm, the digest type and the
/// digest itself (RFC 4034 §5.1).
fn delegation_signer_octets(key_tag: u16, algorithm: u8, digest_type: u8, digest: &str) -> Vec<u8> {
    let mut octets = key_tag.to_be_bytes().to_vec();
    octets.extend_from_slice(&[algorithm, digest_type]);
    octets.extend(hex_octets(digest));
    octets
}

/// The octets a sequence of fixed octets followed by a hexadecimal field travels as, which is the
/// data of a key fingerprint (RFC 4255 §3.1) and of a TLS association (RFC 6698 §2.1).
fn fixed_then_hex_octets(fixed: &[u8], hexadecimal: &str) -> Vec<u8> {
    let mut octets = fixed.to_vec();
    octets.extend(hex_octets(hexadecimal));
    octets
}

/// The octets a hexadecimal field spells, read here digit pair by digit pair so the expectation
/// owes nothing to the server's own reading of it.
fn hex_octets(digits: &str) -> Vec<u8> {
    assert!(
        digits.len().is_multiple_of(2),
        "a hexadecimal field spells whole octets, got {digits:?}"
    );
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).expect("hexadecimal digits"))
        .collect()
}

/// The octets one character string travels as: its length octet followed by its own octets (RFC
/// 1035 §3.3), which is the data of a `TXT` and of the `SPF` type it replaced.
fn character_string_octets(string: &str) -> Vec<u8> {
    let mut octets = vec![u8::try_from(string.len()).expect("a short string")];
    octets.extend_from_slice(string.as_bytes());
    octets
}

/// The octets one service parameter travels as: its key, the length of its value and the value
/// itself (RFC 9460 §2.2) — the part of a binding's data that stands AFTER its target name.
fn service_parameter_octets(key: u16, value: &[u8]) -> Vec<u8> {
    let mut octets = key.to_be_bytes().to_vec();
    octets.extend_from_slice(&u16::try_from(value.len()).expect("a short value").to_be_bytes());
    octets.extend_from_slice(value);
    octets
}

/// The digests and fingerprints the rows publish: invented values of the length each algorithm's
/// own digest has, written as a record set takes them.
const SHA1_DIGEST: &str = "2BB183AF5F22588179A53B0A98631FAD1A292118";
/// See [`SHA1_DIGEST`].
const SHA256_DIGEST: &str = "D4B7D520E7BB5F0F67674A0CCEB1E3E0614B93C4F9E99B8383F6A1E4469DA50A";

/// The record sets the suite publishes, one row per type a record set may carry.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the CAA records that authorize a certification authority for a domain",
            keyword: "CAA",
            code: 257,
            name: "cert.wire.example.com",
            ttl: 300,
            values: &[
                "0 issue \"amazon.com\"",
                "0 issue \"amazontrust.com\"",
                "0 issuewild \"awstrust.com\"",
                "0 iodef \"mailto:security@example.com\"",
            ],
            octets: vec![
                authorization_octets(0, "issue", "amazon.com"),
                authorization_octets(0, "issue", "amazontrust.com"),
                authorization_octets(0, "issuewild", "awstrust.com"),
                authorization_octets(0, "iodef", "mailto:security@example.com"),
            ],
        },
        Row {
            case: "a critical authorization at the zone's apex",
            keyword: "CAA",
            code: 257,
            name: ZONE,
            ttl: 60,
            values: &["128 issue \";\""],
            octets: vec![authorization_octets(128, "issue", ";")],
        },
        Row {
            case: "the delegation signer of a signed child zone",
            keyword: "DS",
            code: 43,
            name: "signed.wire.example.com",
            ttl: 3600,
            values: &["60485 13 1 2BB183AF5F22588179A53B0A98631FAD1A292118"],
            octets: vec![delegation_signer_octets(60_485, 13, 1, SHA1_DIGEST)],
        },
        Row {
            case: "two key fingerprints of one host",
            keyword: "SSHFP",
            code: 44,
            name: "host.wire.example.com",
            ttl: 1800,
            values: &[
                "4 1 2BB183AF5F22588179A53B0A98631FAD1A292118",
                "4 2 D4B7D520E7BB5F0F67674A0CCEB1E3E0614B93C4F9E99B8383F6A1E4469DA50A",
            ],
            octets: vec![
                fixed_then_hex_octets(&[4, 1], SHA1_DIGEST),
                fixed_then_hex_octets(&[4, 2], SHA256_DIGEST),
            ],
        },
        Row {
            case: "the TLS association of a service port",
            keyword: "TLSA",
            code: 52,
            name: "_443._tcp.wire.example.com",
            ttl: 600,
            values: &[
                "3 1 1 D4B7D520E7BB5F0F67674A0CCEB1E3E0614B93C4F9E99B8383F6A1E4469DA50A",
            ],
            octets: vec![fixed_then_hex_octets(&[3, 1, 1], SHA256_DIGEST)],
        },
        Row {
            case: "a naming authority pointer, whose data carries a replacement name",
            keyword: "NAPTR",
            code: 35,
            name: "sip.wire.example.com",
            ttl: 900,
            values: &["100 50 \"s\" \"SIP+D2U\" \"\" _sip._udp.wire.example.com."],
            // The order, the preference and the three character strings, which stand before the
            // replacement name.
            octets: vec![[
                100_u16.to_be_bytes().to_vec(),
                50_u16.to_be_bytes().to_vec(),
                character_string_octets("s"),
                character_string_octets("SIP+D2U"),
                character_string_octets(""),
            ]
            .concat()],
        },
        Row {
            case: "a sender policy, the type a text record replaced",
            keyword: "SPF",
            code: 99,
            name: "mail.wire.example.com",
            ttl: 600,
            values: &["\"v=spf1 include:amazonses.com ~all\""],
            octets: vec![character_string_octets("v=spf1 include:amazonses.com ~all")],
        },
        Row {
            case: "a service binding and the parameters it carries",
            keyword: "SVCB",
            code: 64,
            name: "_dns.wire.example.com",
            ttl: 7200,
            values: &["1 dns.wire.example.com. alpn=dot port=853"],
            // The parameters, in ascending key order, which stand after the target name.
            octets: vec![[
                service_parameter_octets(1, &character_string_octets("dot")),
                service_parameter_octets(3, &853_u16.to_be_bytes()),
            ]
            .concat()],
        },
        Row {
            case: "an HTTPS binding at the owner name itself",
            keyword: "HTTPS",
            code: 65,
            name: "www.wire.example.com",
            ttl: 300,
            values: &["1 . alpn=h2"],
            octets: vec![service_parameter_octets(1, &character_string_octets("h2"))],
        },
        Row {
            case: "an address, the type whose answers the zone already carried",
            keyword: "A",
            code: 1,
            name: NAME_WITH_ONE_TYPE,
            ttl: 60,
            values: &["192.0.2.10"],
            octets: vec![vec![192, 0, 2, 10]],
        },
        Row {
            case: "a text value",
            keyword: "TXT",
            code: 16,
            name: "text.wire.example.com",
            ttl: 120,
            values: &["\"a published note\""],
            octets: vec![character_string_octets("a published note")],
        },
    ]
}

/// A router with just this service mounted, beside the engine whose register holds the name
/// servers of the zones it answers for.
fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Create the zone and answer its bare id beside the hosts it was delegated to.
async fn create_zone(router: &MultiServiceRouter) -> (String, Vec<String>) {
    let reply: Reply = call(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(ZONE, "record-type-wire-forms", ""),
    )
    .await;
    assert_eq!(
        reply.status, 201,
        "creating {ZONE}: expected 201, got {} with body {}",
        reply.status, reply.body
    );
    let id = reply
        .first("HostedZone/Id")
        .unwrap_or_else(|| panic!("the create must answer the zone's Id; body {}", reply.body))
        .trim_start_matches("/hostedzone/")
        .to_string();
    let hosts: Vec<String> = reply
        .all("DelegationSet/NameServers/NameServer")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert!(
        !hosts.is_empty(),
        "the create must publish the zone's name servers; body {}",
        reply.body
    );
    (id, hosts)
}

/// Publish every row's record set into the zone, and assert the batch was accepted — a record set
/// the API refuses is no record set a query could be answered out of.
async fn publish(router: &MultiServiceRouter, zone_id: &str, rows: &[Row]) {
    for row in rows {
        let change = change_element(
            "CREATE",
            &RecordRow {
                name: row.name,
                rr_type: row.keyword,
                ttl: row.ttl,
                values: row.values,
            },
        );
        let reply = call(
            router,
            "POST",
            &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
            &change_batch_body(&change, Some("the record sets the rows read back")),
        )
        .await;
        assert_eq!(
            reply.status,
            200,
            "case {:?}: publishing the record set must be accepted, got {} with body {}",
            row.case,
            reply.status,
            reply.body
        );
    }
}

/// One question, as a client following the zone's delegation frames it: a type the message crate
/// names by name, and one it names by its own code alone.
fn query(name: &str, keyword: &str, code: u16) -> Vec<u8> {
    let kind = match keyword {
        "A" => QTYPE::TYPE(TYPE::A),
        "TXT" => QTYPE::TYPE(TYPE::TXT),
        "CAA" => QTYPE::TYPE(TYPE::CAA),
        "DS" => QTYPE::TYPE(TYPE::DS),
        "NAPTR" => QTYPE::TYPE(TYPE::NAPTR),
        "SVCB" => QTYPE::TYPE(TYPE::SVCB),
        "HTTPS" => QTYPE::TYPE(TYPE::HTTPS),
        "ANY" => QTYPE::ANY,
        _other => QTYPE::TYPE(TYPE::Unknown(code)),
    };
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a test name"),
        kind,
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    packet.build_bytes_vec().expect("the query encodes")
}

/// What one exchange with the zone's name server came to, with the reply's own octets kept: the
/// data of a record is asserted against the octets that travelled.
struct Answered {
    code: RCODE,
    authoritative: bool,
    /// Each answer record as `(owner name, type code, TTL)`.
    records: Vec<(String, u16, u32)>,
    /// The owner name of every record of the authority section, by type code.
    authority: Vec<(String, u16)>,
    /// The names the records of the answer section carry inside their data, for a type whose data
    /// carries one.
    names: Vec<String>,
    bytes: Vec<u8>,
}

impl ::std::fmt::Debug for Answered {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("Answered")
            .field("code", &self.code)
            .field("authoritative", &self.authoritative)
            .field("records", &self.records)
            .field("authority", &self.authority)
            .field("names", &self.names)
            .finish_non_exhaustive()
    }
}

/// Ask the zone's first published name server about `name` of the type `keyword` names, exactly as
/// a client following the delegation does: resolve the published host, then exchange one DNS
/// message with the server at the address it resolves to.
fn asked(
    plane: &AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    keyword: &str,
    code: u16,
) -> Answered {
    let addresses = plane.name_server_addresses(host);
    assert!(
        !addresses.is_empty(),
        "case {case:?}: the published name server {host:?} must resolve to an address"
    );
    let address = addresses[0];
    let reply = plane
        .reply(address, DNS_PORT, &query(name, keyword, code), &Querier::nowhere())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the server at {address} must answer the query for {name:?}")
        });
    let parsed = Packet::parse(&reply)
        .unwrap_or_else(|error| panic!("case {case:?}: the reply must parse: {error}"));
    assert_eq!(
        parsed.id(),
        QUERY_ID,
        "case {case:?}: the reply must carry the query's own id"
    );
    Answered {
        code: parsed.rcode(),
        authoritative: parsed.has_flags(PacketFlag::AUTHORITATIVE_ANSWER),
        records: parsed
            .answers
            .iter()
            .map(|record| {
                (
                    record.name.to_string().trim_end_matches('.').to_string(),
                    u16::from(record.rdata.type_code()),
                    record.ttl,
                )
            })
            .collect(),
        authority: parsed
            .name_servers
            .iter()
            .map(|record| {
                (
                    record.name.to_string().trim_end_matches('.').to_string(),
                    u16::from(record.rdata.type_code()),
                )
            })
            .collect(),
        names: parsed
            .answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::NAPTR(pointer) => Some(pointer.replacement.to_string()),
                RData::SVCB(binding) => Some(binding.target.to_string()),
                RData::HTTPS(binding) => Some(binding.0.target.to_string()),
                _other => None,
            })
            .collect(),
        bytes: reply,
    }
}

/// Whether `octets` stand somewhere in the reply, which is how the DATA of one answer record is
/// asserted: the octets that travelled, rather than a value read back through the same reading
/// that wrote them.
fn carries(answered: &Answered, octets: &[u8]) -> bool {
    !octets.is_empty()
        && answered
            .bytes
            .windows(octets.len())
            .any(|window| window == octets)
}

/// RULE: a query for any type a record set may carry is answered authoritatively out of the record
/// set the zone holds, in that type's own wire form — the type's code, its data octets, the owner
/// name asked about and the record set's TTL.
#[tokio::test]
async fn every_type_a_record_set_may_carry_is_answered_in_its_own_wire_form() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router).await;
    let rows = rows();
    publish(&router, &zone_id, &rows).await;
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    let host = &hosts[0];
    for row in rows
        .iter()
        .filter(|row| ASKED_BY_ITS_OWN_TYPE.contains(&row.keyword))
    {
        let answered = asked(&plane, row.case, host, row.name, row.keyword, row.code);
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {:?}: expected NOERROR, got {answered:?}",
            row.case
        );
        assert!(
            answered.authoritative,
            "case {:?}: the zone's own name server answers with authority, got {answered:?}",
            row.case
        );
        assert_eq!(
            answered.records.len(),
            row.values.len(),
            "case {:?}: expected one record per value, got {answered:?}",
            row.case
        );
        for (name, code, ttl) in &answered.records {
            assert!(
                name.eq_ignore_ascii_case(row.name),
                "case {:?}: the record is answered under the name asked about, got {answered:?}",
                row.case
            );
            assert_eq!(
                *code, row.code,
                "case {:?}: the record travels under its type's own code, got {answered:?}",
                row.case
            );
            assert_eq!(
                u64::from(*ttl),
                u64::try_from(row.ttl).expect("a positive TTL"),
                "case {:?}: the record carries the record set's own TTL, got {answered:?}",
                row.case
            );
        }
        for (value, octets) in row.values.iter().zip(&row.octets) {
            assert!(
                carries(&answered, octets),
                "case {:?}: the answer must carry the data octets of {value:?} ({octets:?}), got \
                 {answered:?}",
                row.case
            );
        }
    }
}

/// RULE: a type whose data carries a domain name answers that name as the record set holds it —
/// the one part of such a record's data the wire may compress.
#[tokio::test]
async fn a_type_whose_data_carries_a_name_answers_the_name_the_record_set_holds() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router).await;
    let rows = rows();
    publish(&router, &zone_id, &rows).await;
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    // (case, the record set asked about, its type, the name its data must carry)
    let expected: &[(&str, &str, &str, u16, &str)] = &[
        (
            "the replacement of a naming authority pointer",
            "sip.wire.example.com",
            "NAPTR",
            35,
            "_sip._udp.wire.example.com",
        ),
        (
            "the target of a service binding",
            "_dns.wire.example.com",
            "SVCB",
            64,
            "dns.wire.example.com",
        ),
        (
            // "." is the root, which is how a binding names its own owner (RFC 9460 §2.4.3).
            "the owner name an HTTPS binding points at",
            "www.wire.example.com",
            "HTTPS",
            65,
            "",
        ),
    ];
    for (case, name, keyword, code, carried) in expected {
        let answered = asked(&plane, case, &hosts[0], name, keyword, *code);
        let names: Vec<String> = answered
            .names
            .iter()
            .map(|name| name.trim_end_matches('.').to_string())
            .collect();
        assert_eq!(
            names,
            vec![(*carried).to_string()],
            "case {case:?}: expected the data to carry {carried:?}, got {answered:?}"
        );
    }
}

/// RULE: a name of the zone holding no record set of the type asked about is answered NODATA —
/// `NOERROR` with the authority bit set, no answer record, and the zone's apex `SOA` in the
/// authority section — never as a question the server does not implement.
///
/// Asked for EVERY type a record set may carry, at a name the zone holds exactly one other type
/// at, so each row is the absence of that type rather than the absence of the name.
#[tokio::test]
async fn a_name_holding_no_record_set_of_the_type_asked_about_is_answered_nodata() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router).await;
    let rows = rows();
    publish(&router, &zone_id, &rows).await;
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    for row in &rows {
        if row.name == NAME_WITH_ONE_TYPE || !ASKED_BY_ITS_OWN_TYPE.contains(&row.keyword) {
            continue;
        }
        let case = format!("{} at a name holding none", row.keyword);
        let answered = asked(
            &plane,
            &case,
            &hosts[0],
            NAME_WITH_ONE_TYPE,
            row.keyword,
            row.code,
        );
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: expected NOERROR, got {answered:?}"
        );
        assert!(
            answered.authoritative,
            "case {case:?}: the answer carries the zone's own authority, got {answered:?}"
        );
        assert!(
            answered.records.is_empty(),
            "case {case:?}: expected no answer record, got {answered:?}"
        );
        let authority: Vec<String> = answered
            .authority
            .iter()
            .filter(|(_name, code)| *code == SOA_TYPE_CODE)
            .map(|(name, _code)| name.clone())
            .collect();
        assert_eq!(
            authority,
            vec![ZONE.to_string()],
            "case {case:?}: a NODATA answer carries the zone's apex SOA, got {answered:?}"
        );
    }
}

/// RULE: a question about EVERY type at a name is answered out of each record set standing there,
/// each in its own type's wire form — including the types a question cannot name on its own
/// ([`ASKED_BY_ITS_OWN_TYPE`]), which is where a client reads them.
#[tokio::test]
async fn a_question_about_every_type_at_a_name_carries_each_record_set_standing_there() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router).await;
    let rows = rows();
    publish(&router, &zone_id, &rows).await;
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    for row in &rows {
        let case = format!("every type at {} ({})", row.name, row.keyword);
        let answered = asked(&plane, &case, &hosts[0], row.name, "ANY", row.code);
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: expected NOERROR, got {answered:?}"
        );
        assert!(
            answered.authoritative,
            "case {case:?}: the answer carries the zone's own authority, got {answered:?}"
        );
        let of_this_type = answered
            .records
            .iter()
            .filter(|(_name, code, _ttl)| *code == row.code)
            .count();
        assert_eq!(
            of_this_type,
            row.values.len(),
            "case {case:?}: expected one record of code {} per value, got {answered:?}",
            row.code
        );
        for (value, octets) in row.values.iter().zip(&row.octets) {
            assert!(
                carries(&answered, octets),
                "case {case:?}: the answer must carry the data octets of {value:?} ({octets:?}), \
                 got {answered:?}"
            );
        }
    }
}

/// RULE: the answer is read off the record sets the zone holds at the instant of the query — a
/// record set the account takes away is answered as the absence it now is.
#[tokio::test]
async fn a_type_whose_record_set_is_deleted_is_answered_as_the_absence_it_becomes() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router).await;
    let rows = rows();
    publish(&router, &zone_id, &rows).await;
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    let published = rows
        .iter()
        .find(|row| row.keyword == "CAA" && row.name != ZONE)
        .expect("the rows publish a CAA record set");
    let before = asked(
        &plane,
        "before the delete",
        &hosts[0],
        published.name,
        published.keyword,
        published.code,
    );
    assert_eq!(
        before.records.len(),
        published.values.len(),
        "before the delete the zone answers every value it holds, got {before:?}"
    );
    let change = change_element(
        "DELETE",
        &RecordRow {
            name: published.name,
            rr_type: published.keyword,
            ttl: published.ttl,
            values: published.values,
        },
    );
    let reply = call(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&change, None),
    )
    .await;
    assert_eq!(
        reply.status,
        200,
        "deleting the record set: expected 200, got {} with body {}",
        reply.status,
        reply.body
    );
    let after = asked(
        &plane,
        "after the delete",
        &hosts[0],
        published.name,
        published.keyword,
        published.code,
    );
    assert_eq!(
        after.code,
        RCODE::NameError,
        "a name the zone now holds nothing at does not exist, got {after:?}"
    );
    assert!(
        after.records.is_empty(),
        "the deleted record set is answered with no record, got {after:?}"
    );
}
