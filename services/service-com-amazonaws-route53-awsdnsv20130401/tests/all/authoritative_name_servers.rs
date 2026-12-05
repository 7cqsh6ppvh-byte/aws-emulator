// SPDX-License-Identifier: CC0-1.0

//! The AUTHORITATIVE DNS a public hosted zone is delegated to: that the name servers
//! `CreateHostedZone` publishes are reachable, and that one of them answers a query for the
//! zone's names out of the record sets the zone holds.
//!
//! RULE: every host a zone's `DelegationSet$NameServers` publishes resolves to an address this
//! emulator answers DNS at, and a DNS message sent to that address is answered AUTHORITATIVELY
//! out of that zone's own record sets: a name the zone holds a record set of the asked-for type
//! at answers with that record set's values and TTL, a name standing at an alias answers with the
//! alias and then with what the name it stands for holds, a name the zone holds no record at all
//! at answers that it does not exist, a name it holds some other type at answers with no record,
//! and a name under no public zone of this account is refused — a name server is authoritative
//! for the zones it holds and recurses for nothing.
//!
//! The rows span what the rule generalises over: the record TYPE (`A`, `AAAA`, `CNAME`, `MX`,
//! `TXT`, and the `NS`/`SOA` the zone is created with), the number of values at one name, which
//! of the four published name servers is asked, the depth of the alias chain, and the four
//! outcomes a query has (an answer, a name carrying no record of the type, a name that does not
//! exist, a name under no zone here).
//!
//! Nothing here is canned: the answer is read off the record sets
//! `ChangeResourceRecordSets` wrote, so the last suite deletes one and the same query comes back
//! as the absence it now is.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_body, RecordRow, Reply,
};

/// The zone the rows ask inside, and the private zone no public delegation answers for.
const ZONE: &str = "probe.example.com";
/// See [`ZONE`].
const PRIVATE_ZONE: &str = "internal.probe.test";
/// The VPC the private zone is created with, and the Region it was created in: a private zone is
/// a zone of ONE VPC, and naming that VPC is what makes it private (`CreateHostedZone$VPC`).
const PRIVATE_ZONE_VPC: &str = "vpc-0a1b2c3d4e5f60718";
/// See [`PRIVATE_ZONE_VPC`].
const PRIVATE_ZONE_REGION: &str = "us-west-2";

/// The id of every query this suite frames, which one exchange is built and read back before the
/// next is framed, so it matches no other.
const QUERY_ID: u16 = 0x9f0a;

/// The type code a `SOA` record carries, as RFC 1035 §3.2.2 numbers it: the record a negative
/// answer carries in its authority section.
const SOA_TYPE_CODE: u16 = 6;

/// The record sets the zone is seeded with: the Easy DKIM alias of an email identity, a custom
/// MAIL FROM subdomain's mail exchange and its sender policy, two addresses at one name, an IPv6
/// address, and an alias standing at the name that holds those addresses.
const PUBLISHED: &[RecordRow] = &[
    RecordRow {
        name: "token1._domainkey.probe.example.com",
        rr_type: "CNAME",
        ttl: 1800,
        values: &["token1.dkim.amazonses.com"],
    },
    RecordRow {
        name: "mail.probe.example.com",
        rr_type: "MX",
        ttl: 600,
        values: &["10 feedback-smtp.us-west-2.amazonses.com"],
    },
    RecordRow {
        name: "mail.probe.example.com",
        rr_type: "TXT",
        ttl: 600,
        values: &["\"v=spf1 include:amazonses.com ~all\""],
    },
    RecordRow {
        name: "api.probe.example.com",
        rr_type: "A",
        ttl: 60,
        values: &["192.0.2.10", "192.0.2.11"],
    },
    RecordRow {
        name: "api.probe.example.com",
        rr_type: "AAAA",
        ttl: 60,
        values: &["2001:db8::7"],
    },
    RecordRow {
        name: "www.probe.example.com",
        rr_type: "CNAME",
        ttl: 300,
        values: &["api.probe.example.com"],
    },
];

/// A router with just this service mounted, beside the engine it was mounted on — which is where
/// the register of the name servers it answers for lives.
fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // The account holds the VPC the private zone below names: Route 53 resolves
    // the VPC a private-zone create names against the account's own Amazon EC2
    // inventory before associating it.
    crate::hosted_zone_records::hold_vpcs(&engine, &[(PRIVATE_ZONE_VPC, PRIVATE_ZONE_REGION)]);
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The register the service recorded its authoritative DNS in when it was mounted.
fn name_servers(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
}

/// Create the zone `name` and answer its bare id beside the name servers it was delegated to.
async fn create_zone(
    router: &MultiServiceRouter,
    name: &str,
    reference: &str,
    config: &str,
) -> (String, Vec<String>) {
    let reply: Reply = call(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(name, reference, config),
    )
    .await;
    assert_eq!(
        reply.status, 201,
        "creating {name}: expected 201, got {} with body {}",
        reply.status, reply.body
    );
    let id = reply
        .first("HostedZone/Id")
        .unwrap_or_else(|| panic!("the create must answer the zone's Id; body {}", reply.body))
        .trim_start_matches("/hostedzone/")
        .to_string();
    let published: Vec<String> = reply
        .all("DelegationSet/NameServers/NameServer")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert!(
        !published.is_empty(),
        "the create must publish the zone's name servers; body {}",
        reply.body
    );
    (id, published)
}

/// Write `rows` into the zone `zone_id` and assert the batch was accepted.
async fn publish(router: &MultiServiceRouter, zone_id: &str, rows: &[RecordRow]) {
    let changes: String = rows
        .iter()
        .map(|row| change_element("CREATE", row))
        .collect();
    let reply = call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&changes, Some("the records the rows read back")),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "publishing {rows:?}: expected 200, got {} with body {}",
        reply.status, reply.body
    );
}

/// The zone of [`PUBLISHED`], its id, the hosts it is delegated to, and the engine the register
/// lives on.
async fn published_zone() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, Vec<String>) {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router, ZONE, "authoritative-dns", "").await;
    publish(&router, &zone_id, PUBLISHED).await;
    (router, engine, hosts)
}

/// One question, as a client frames it on the wire.
fn query(name: &str, kind: QTYPE) -> Vec<u8> {
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a test name"),
        kind,
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    packet.build_bytes_vec().expect("the query encodes")
}

/// What one exchange with a name server came to: the response code, whether the server claimed
/// authority, each answer record as `(owner name, TTL, value)`, and the owner name of every
/// record of the AUTHORITY section, by type.
#[derive(Debug)]
struct Answered {
    code: RCODE,
    authoritative: bool,
    records: Vec<(String, u32, String)>,
    authority: Vec<(String, u16)>,
}

/// Ask the name server published under `host` about `name` of `kind`, exactly as a client
/// following the zone's delegation does: resolve the published host, then exchange one DNS
/// message with the server at the address it resolves to.
fn asked(
    plane: &AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    kind: QTYPE,
) -> Answered {
    let addresses = plane.name_server_addresses(host);
    assert!(
        !addresses.is_empty(),
        "case {case:?}: the published name server {host:?} must resolve to an address, got \
         {addresses:?}"
    );
    let address = addresses[0];
    assert!(
        plane.answers_at(address, DNS_PORT),
        "case {case:?}: {host:?} must answer DNS at {address} on port {DNS_PORT}"
    );
    let reply = plane
        .reply(address, DNS_PORT, &query(name, kind), &Querier::nowhere())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the server at {address} must answer the query for {name:?}")
        });
    let parsed = Packet::parse(&reply)
        .unwrap_or_else(|error| panic!("case {case:?}: the reply must parse: {error}"));
    assert_eq!(
        parsed.id(),
        QUERY_ID,
        "case {case:?}: the reply must carry the query's own id, got {parsed:?}"
    );
    assert_eq!(
        parsed.questions.len(),
        1,
        "case {case:?}: the reply must carry the question back, got {parsed:?}"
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
                    record.ttl,
                    rendered(&record.rdata),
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
    }
}

/// One answer record's data in the presentation form a record set holds it in, read back off the
/// wire: the inverse of what the server wrote, so what is asserted is the bytes it answered with
/// rather than the value it was given.
fn rendered(rdata: &RData<'_>) -> String {
    match rdata {
        RData::A(address) => Ipv4Addr::from(address.address).to_string(),
        RData::AAAA(address) => Ipv6Addr::from(address.address).to_string(),
        RData::CNAME(name) => name.0.to_string(),
        RData::NS(name) => name.0.to_string(),
        RData::MX(mail) => format!("{} {}", mail.preference, mail.exchange),
        RData::SOA(authority) => format!("{} {}", authority.mname, authority.rname),
        RData::TXT(text) => text
            .attributes()
            .into_iter()
            .map(|(name, value)| match value {
                Some(value) => format!("{name}={value}"),
                None => name,
            })
            .collect::<Vec<String>>()
            .join(" "),
        other => format!("{other:?}"),
    }
}

/// The record type `keyword` names, as a question asks about it: one of the types a record set
/// spells, the question about EVERY type at a name (`*`, RFC 1035 §3.2.3), or a type no record
/// set of a zone carries.
fn asked_type(keyword: &str) -> QTYPE {
    match keyword {
        "A" => QTYPE::TYPE(TYPE::A),
        "AAAA" => QTYPE::TYPE(TYPE::AAAA),
        "CNAME" => QTYPE::TYPE(TYPE::CNAME),
        "MX" => QTYPE::TYPE(TYPE::MX),
        "TXT" => QTYPE::TYPE(TYPE::TXT),
        "NS" => QTYPE::TYPE(TYPE::NS),
        "SOA" => QTYPE::TYPE(TYPE::SOA),
        "SRV" => QTYPE::TYPE(TYPE::SRV),
        "HINFO" => QTYPE::TYPE(TYPE::HINFO),
        "ANY" => QTYPE::ANY,
        other => panic!("the suite asks no questions of type {other:?}"),
    }
}

/// RULE: every host the zone's delegation set publishes resolves to an address this emulator
/// answers DNS at, and each of them answers a query for a name of the zone out of the record sets
/// the zone holds — the same values, under the same name, with the record set's own TTL, and with
/// the server claiming authority for the zone.
///
/// The rows are the published record sets themselves, which span the types and the counts, and
/// every row is asked of EVERY published name server: the delegation is to four servers and a
/// client may follow any of them.
#[tokio::test]
async fn every_published_name_server_answers_the_records_the_zone_holds() {
    let (_router, engine, hosts) = published_zone().await;
    let plane = name_servers(&engine);
    assert!(
        hosts.len() >= 4,
        "the zone must be delegated to its four name servers, got {hosts:?}"
    );
    for host in &hosts {
        for row in PUBLISHED {
            let case = format!("{} {} asked of {host}", row.name, row.rr_type);
            let answered = asked(&plane, &case, host, row.name, asked_type(row.rr_type));
            assert_eq!(
                answered.code,
                RCODE::NoError,
                "case {case:?}: expected NOERROR, got {answered:?}"
            );
            assert!(
                answered.authoritative,
                "case {case:?}: the zone's own name server answers with authority, got \
                 {answered:?}"
            );
            let values: Vec<String> = row
                .values
                .iter()
                .map(|value| value.trim_matches('"').to_string())
                .collect();
            let answered_values: Vec<String> = answered
                .records
                .iter()
                .map(|(_name, _ttl, value)| value.clone())
                .collect();
            assert_eq!(
                answered_values, values,
                "case {case:?}: expected the record set's values {values:?}, got {answered:?}"
            );
            for (name, ttl, _value) in &answered.records {
                assert!(
                    name.eq_ignore_ascii_case(row.name),
                    "case {case:?}: the record is answered under the name asked about, got \
                     {answered:?}"
                );
                assert_eq!(
                    u64::from(*ttl),
                    u64::try_from(row.ttl).expect("a positive TTL"),
                    "case {case:?}: the record carries the record set's own TTL, got {answered:?}"
                );
            }
        }
    }
}

/// RULE: a name standing at an alias is answered with the alias record and then with what the
/// name it stands for holds, so a client asking for an address at such a name reads the address
/// out of one exchange.
#[tokio::test]
async fn a_name_standing_at_an_alias_is_answered_through_it() {
    let (_router, engine, hosts) = published_zone().await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    // (case, the name asked about, the type, the values the answer section carries in order)
    let rows: &[(&str, &str, &str, &[&str])] = &[
        (
            "an address at a name standing at an alias",
            "www.probe.example.com",
            "A",
            &["api.probe.example.com", "192.0.2.10", "192.0.2.11"],
        ),
        (
            "an IPv6 address through the same alias",
            "www.probe.example.com",
            "AAAA",
            &["api.probe.example.com", "2001:db8::7"],
        ),
        (
            "the alias itself, which is answered without being chased",
            "www.probe.example.com",
            "CNAME",
            &["api.probe.example.com"],
        ),
    ];
    for (case, name, keyword, expected) in rows {
        let answered = asked(&plane, case, host, name, asked_type(keyword));
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: expected NOERROR, got {answered:?}"
        );
        let values: Vec<String> = answered
            .records
            .iter()
            .map(|(_name, _ttl, value)| value.clone())
            .collect();
        assert_eq!(
            values,
            expected.iter().map(|value| (*value).to_string()).collect::<Vec<String>>(),
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }
}

/// RULE: the outcomes a query has at an authoritative server — a name the zone holds a
/// record of the asked-for type at is answered with it, a question about EVERY type at a name is
/// answered out of every record set there, a name the zone holds some other type at is answered
/// with no record and no error, a name under the zone it holds nothing at does not exist, a
/// question of a type this server carries no record form of is one it does not implement, and a
/// name under no public zone of this account is REFUSED, because the server holds no authority
/// for it and recurses for nothing. Every answer out of a zone that carries no record carries
/// that zone's own `SOA` in the authority section.
///
/// The rows span those outcomes, the zone's own default apex records (`NS`, `SOA`), the private
/// hosted zone no public delegation answers for, and a name under another domain entirely.
#[tokio::test]
async fn a_name_outside_the_zone_is_refused_and_one_absent_inside_it_does_not_exist() {
    let (router, engine, hosts) = published_zone().await;
    // A PRIVATE zone of the same account: it is answered only inside the VPCs it is associated
    // with, never by a public delegation.
    let (_private_id, _private_hosts) = create_zone(
        &router,
        PRIVATE_ZONE,
        "authoritative-dns-private",
        &format!(
            "<HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>\
             <VPC><VPCId>{PRIVATE_ZONE_VPC}</VPCId><VPCRegion>{PRIVATE_ZONE_REGION}</VPCRegion>\
             </VPC>"
        ),
    )
    .await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    // (case, the name, the type, the response code, how many records the answer carries, whether
    // the authority section carries the zone's own SOA)
    let rows: &[(&str, &str, &str, RCODE, usize, bool)] = &[
        (
            "the zone's own apex delegation",
            ZONE,
            "NS",
            RCODE::NoError,
            4,
            false,
        ),
        (
            "the zone's own apex authority",
            ZONE,
            "SOA",
            RCODE::NoError,
            1,
            false,
        ),
        (
            "every type at a name the zone holds two record sets at",
            "mail.probe.example.com",
            "ANY",
            RCODE::NoError,
            2,
            false,
        ),
        (
            "a name the zone holds another type at",
            "mail.probe.example.com",
            "A",
            RCODE::NoError,
            0,
            true,
        ),
        (
            "a service record no record set of the zone carries",
            "api.probe.example.com",
            "SRV",
            RCODE::NoError,
            0,
            true,
        ),
        (
            "a DKIM alias that was never published",
            "token9._domainkey.probe.example.com",
            "CNAME",
            RCODE::NameError,
            0,
            true,
        ),
        (
            "another name the zone holds nothing at",
            "ghost.probe.example.com",
            "A",
            RCODE::NameError,
            0,
            true,
        ),
        (
            "every type at a name the zone holds nothing at",
            "ghost.probe.example.com",
            "ANY",
            RCODE::NameError,
            0,
            true,
        ),
        (
            // A type this server carries no record form of is a question it does not implement,
            // which says nothing about the name: never a name that does not exist.
            "a type no record set of a zone carries at all",
            "api.probe.example.com",
            "HINFO",
            RCODE::NotImplemented,
            0,
            false,
        ),
        (
            "a name of the account's PRIVATE zone",
            "db.internal.probe.test",
            "A",
            RCODE::Refused,
            0,
            false,
        ),
        (
            "a name under no zone of this account",
            "www.example.net",
            "A",
            RCODE::Refused,
            0,
            false,
        ),
        (
            "every type at a name under no zone of this account",
            "www.example.net",
            "ANY",
            RCODE::Refused,
            0,
            false,
        ),
    ];
    for (case, name, keyword, code, carried, carries_soa) in rows {
        let answered = asked(&plane, case, host, name, asked_type(keyword));
        assert_eq!(
            answered.code, *code,
            "case {case:?}: expected {code:?}, got {answered:?}"
        );
        assert_eq!(
            answered.records.len(),
            *carried,
            "case {case:?}: expected {carried} record(s), got {answered:?}"
        );
        assert_eq!(
            answered.authoritative,
            *code == RCODE::NoError || *code == RCODE::NameError,
            "case {case:?}: the server claims authority for its own zones alone, got {answered:?}"
        );
        // A NEGATIVE answer out of the zone — a name that does not exist, and a name carrying no
        // record of the type asked about — carries that zone's own `SOA` in the authority
        // section, which is what a resolver reads the negative-caching TTL off (RFC 2308 §2).
        // A positive answer carries none, and so does a query the server does not answer out of a
        // zone at all.
        let authority: Vec<String> = answered
            .authority
            .iter()
            .filter(|(_name, record_type)| *record_type == SOA_TYPE_CODE)
            .map(|(name, _record_type)| name.clone())
            .collect();
        let expected: Vec<String> = if *carries_soa {
            vec![ZONE.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            authority, expected,
            "case {case:?}: expected the authority section to hold {expected:?}, got {answered:?}"
        );
    }
}

/// RULE: what a name server answers is read off the zone's record sets AS THEY ARE, so a record
/// set the account deletes is gone from the next answer and one it writes is in it — nothing of
/// the answer is held from an earlier query.
#[tokio::test]
async fn the_answer_follows_the_record_sets_the_zone_holds_now() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router, ZONE, "authoritative-dns-changes", "").await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    let row = RecordRow {
        name: "token1._domainkey.probe.example.com",
        rr_type: "CNAME",
        ttl: 1800,
        values: &["token1.dkim.amazonses.com"],
    };

    let before = asked(
        &plane,
        "before the record set is written",
        host,
        row.name,
        asked_type(row.rr_type),
    );
    assert_eq!(
        before.code,
        RCODE::NameError,
        "a name the zone holds nothing at yet does not exist, got {before:?}"
    );

    publish(&router, &zone_id, &[row]).await;
    let written = asked(
        &plane,
        "once it is written",
        host,
        row.name,
        asked_type(row.rr_type),
    );
    assert_eq!(
        written
            .records
            .iter()
            .map(|(_name, _ttl, value)| value.clone())
            .collect::<Vec<String>>(),
        vec![row.values[0].to_string()],
        "the answer carries the value the change wrote, got {written:?}"
    );

    let deleted = call(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&change_element("DELETE", &row), None),
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "deleting the record set: expected 200, got {} with body {}",
        deleted.status, deleted.body
    );
    let after = asked(
        &plane,
        "once it is deleted",
        host,
        row.name,
        asked_type(row.rr_type),
    );
    assert_eq!(
        after.code,
        RCODE::NameError,
        "the deleted record set is gone from the answer, got {after:?}"
    );
}
