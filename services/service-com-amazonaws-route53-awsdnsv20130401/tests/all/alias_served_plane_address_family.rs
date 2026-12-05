// SPDX-License-Identifier: CC0-1.0

//! What an ALIAS record set whose target names the endpoint of a resource THIS
//! emulator serves is answered with, for each address family a client asks
//! about.
//!
//! RULE: **an alias record set routes to another resource, and `RecordDataEntry`
//! documents the answer for an alias to an Amazon Web Services resource as "an
//! IP address or a domain name for the … resource" — so a query is answered,
//! under the ALIASED name and of the type it asked about, with the ADDRESS the
//! target resource answers at, written in the form that type carries: an `A`
//! query with the IPv4 address and an `AAAA` query with the IPv6 one.** Where
//! the target is an endpoint this emulator answers at — a `host:port` the
//! service that opened the listener published — that one address is the
//! resource's address in both families: the IPv6 form of an IPv4 endpoint is its
//! IPv4-mapped address (RFC 4291 §2.5.5.2), which names the same interface and
//! the same socket. An address no plane of this emulator answers at is only
//! itself, so a query for the OTHER family is answered with no record data
//! rather than with an address nothing stands behind.
//!
//! Why it matters: pointing a customer domain at a resource through an alias is
//! the documented way to publish that resource under a name of your own, and a
//! client resolves the name for whichever family it speaks. An alias answered in
//! one family only leaves the name unresolvable for a client asking the other,
//! which looks like a DNS outage rather than a configuration choice.
//!
//! The rows span what the rule generalises over: the family the TARGET is
//! published in (IPv4, IPv6, an IPv4-mapped IPv6 authority) against the family
//! the QUERY asks about, whether a plane of this emulator answers at the target
//! at all, whether the target is loopback or routable, the spelling of the target
//! (a port, a trailing dot, upper case), a target naming a HOST rather than an
//! address, and the service that published the plane. Every row is read back
//! BOTH through `TestDNSAnswer` and off the wire of one of the zone's delegated
//! name servers, which is where a client reads it, and the last suite withdraws
//! a published plane so the same query answers out of what the register holds
//! NOW.
//!
//! The change and query builders come from `hosted_zone_records` and
//! `record_set_validation`, so every call goes through the same router a
//! socket-served request goes through.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use service_common::published_data_planes::PublishedPlanes;
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{call, create_zone_body, Reply};
use crate::record_set_validation::{change, submit, Rrset};

/// The zone every row below is queried inside.
const ZONE: &str = "served-alias.example.com";

/// The hosted zone id the rows name in their `AliasTarget`: the one a publishing
/// service hands a caller for its own endpoint, which is no zone of this account
/// and fixes no domain — so what the rows turn on is the target itself rather
/// than the zone it was declared under.
const FOREIGN_ZONE_ID: &str = "Z2OJLYMUO9EFXC";

/// The response code of a query the zone answers, record data or not.
const NOERROR: &str = "NOERROR";

/// The TTL an answer carries for an alias to an Amazon Web Services resource:
/// "If you're creating an alias resource record set, omit TTL. Amazon Route 53
/// uses the value of the TTL for the alias target" (`ResourceRecordSet$TTL`),
/// and a target that is no record set of a zone here carries none to read.
const ALIAS_ANSWER_TTL: u32 = 60;

/// The id of every query this suite frames, one exchange at a time.
const QUERY_ID: u16 = 0x5d31;

/// The addresses this suite's planes are published at, each with the signing
/// name of the service that answers there — what the service that opened a
/// listener for one of its resources records engine-wide
/// (`service_common::published_data_planes`), under the `host:port` it published
/// as that resource's own endpoint.
const SERVED_PLANES: &[(&str, &str)] = &[
    // An edge CloudFront publishes as a distribution's `DomainName`.
    ("127.0.0.1:34621", "cloudfront"),
    // A load balancer's own `DNSName`, on a routable address: the rule is about
    // the address being one this emulator answers at, not about it being
    // loopback.
    ("203.0.113.9:8443", "elasticloadbalancing"),
    // A listener opened on this machine's IPv6 loopback.
    ("[::1]:34622", "cloudfront"),
    // A listener on a dual-stack bind, whose address is an IPv4 one written in
    // the IPv6 form.
    ("[::ffff:198.51.100.4]:34623", "elasticloadbalancing"),
];

/// A router with just this service mounted, beside the engine it was mounted on
/// — which is where the register of the planes this emulator serves lives, and
/// the register of the name servers it answers DNS for.
fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The register of the addresses this emulator has published for resource data
/// planes, as the service that opened each listener writes it.
fn planes(engine: &Arc<engine::InMemoryEngine>) -> PublishedPlanes {
    PublishedPlanes::of(&**engine).expect("the engine vends the records")
}

/// The register the service recorded its authoritative DNS in when it was
/// mounted.
fn name_servers(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
}

/// Create [`ZONE`] and answer its bare id beside the hosts it was delegated to.
async fn create_zone(router: &MultiServiceRouter, reference: &str) -> (String, Vec<String>) {
    let reply: Reply = call(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(ZONE, reference, ""),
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

/// Seed one alias record set and assert the batch was accepted.
async fn seed(router: &MultiServiceRouter, zone_id: &str, record: &Rrset) {
    let reply = submit(router, zone_id, &change("CREATE", record)).await;
    assert_eq!(
        reply.status, 200,
        "seeding {record:?}: expected 200, got {} with body {}",
        reply.status, reply.body
    );
}

/// Ask `TestDNSAnswer` for one name and type, as the checking tool does.
async fn asked_tool(router: &MultiServiceRouter, zone_id: &str, name: &str, rr_type: &str) -> Reply {
    call(
        router,
        "GET",
        &format!(
            "/2013-04-01/testdnsanswer?hostedzoneid={zone_id}&recordname={name}\
             &recordtype={rr_type}"
        ),
        "",
    )
    .await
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

/// What one exchange with a name server came to: the response code, whether the
/// server claimed authority, and each answer record as `(owner name, type code,
/// TTL, value)`.
#[derive(Debug)]
struct Answered {
    code: RCODE,
    authoritative: bool,
    records: Vec<(String, u16, u32, String)>,
}

/// Ask the name server published under `host` about `name` of `kind`, exactly as
/// a client following the zone's delegation does: resolve the published host,
/// then exchange one DNS message with the server at the address it resolves to.
fn asked_wire(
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
                    rendered(&record.rdata),
                )
            })
            .collect(),
    }
}

/// One answer record's data in the presentation form a record set holds it in,
/// read back off the wire: the inverse of what the server wrote, so what is
/// asserted is the bytes it answered with rather than the value it was given.
fn rendered(rdata: &RData<'_>) -> String {
    match rdata {
        RData::A(address) => Ipv4Addr::from(address.address).to_string(),
        RData::AAAA(address) => Ipv6Addr::from(address.address).to_string(),
        RData::CNAME(name) => name.0.to_string(),
        other => format!("{other:?}"),
    }
}

/// The record type `keyword` names, as a question asks about it, beside the type
/// code that question's answers carry (RFC 1035 §3.2.2 for `A`, RFC 3596 §2.1
/// for `AAAA`).
fn asked_type(keyword: &str) -> (QTYPE, u16) {
    match keyword {
        "A" => (QTYPE::TYPE(TYPE::A), 1),
        "AAAA" => (QTYPE::TYPE(TYPE::AAAA), 28),
        other => panic!("the suite asks no questions of type {other:?}"),
    }
}

/// One row: the alias record set to seed, the query to ask of it, and the record
/// data the answer must carry.
struct Row {
    case: &'static str,
    /// The name the alias record set stands at, inside [`ZONE`].
    name: &'static str,
    /// The record set's own type, which is also the type queried.
    rr_type: &'static str,
    /// The `AliasTarget.DNSName` the record set routes to.
    target: &'static str,
    /// The record data the query must be answered with, as `TestDNSAnswer`
    /// reports it.
    answer: &'static [&'static str],
    /// The same answer as it travels on the wire: the records of a DNS message,
    /// so a value this emulator carries no wire form of — a domain name under an
    /// `A` question — is not among them, while an ADDRESS is written as the
    /// record data of the type asked about.
    wire: &'static [&'static str],
}

/// The rows, crossing the family the target is published in with the family the
/// query asks about, over served and unserved targets alike.
const ROWS: &[Row] = &[
    Row {
        case: "an A query for an edge served at an IPv4 address",
        name: "edge.served-alias.example.com",
        rr_type: "A",
        target: "127.0.0.1:34621",
        answer: &["127.0.0.1"],
        wire: &["127.0.0.1"],
    },
    Row {
        case: "an AAAA query for that same edge, in the IPv6 form of its address",
        name: "edge.served-alias.example.com",
        rr_type: "AAAA",
        target: "127.0.0.1:34621",
        answer: &["::ffff:127.0.0.1"],
        wire: &["::ffff:127.0.0.1"],
    },
    Row {
        case: "an A query for a plane served at a routable address",
        name: "lb.served-alias.example.com",
        rr_type: "A",
        target: "203.0.113.9:8443",
        answer: &["203.0.113.9"],
        wire: &["203.0.113.9"],
    },
    Row {
        case: "an AAAA query for that routable plane",
        name: "lb.served-alias.example.com",
        rr_type: "AAAA",
        target: "203.0.113.9:8443",
        answer: &["::ffff:203.0.113.9"],
        wire: &["::ffff:203.0.113.9"],
    },
    Row {
        case: "an AAAA query for a plane served at an IPv6 address",
        name: "six.served-alias.example.com",
        rr_type: "AAAA",
        target: "[::1]:34622",
        answer: &["::1"],
        wire: &["::1"],
    },
    Row {
        // `::1` is no IPv4 address written in the IPv6 form, so this endpoint has
        // no IPv4 address to answer with.
        case: "an A query for that IPv6-only plane carries no record data",
        name: "six.served-alias.example.com",
        rr_type: "A",
        target: "[::1]:34622",
        answer: &[],
        wire: &[],
    },
    Row {
        case: "an A query for a plane served at an IPv4-mapped IPv6 address",
        name: "mapped.served-alias.example.com",
        rr_type: "A",
        target: "[::ffff:198.51.100.4]:34623",
        answer: &["198.51.100.4"],
        wire: &["198.51.100.4"],
    },
    Row {
        case: "an AAAA query for that same plane",
        name: "mapped.served-alias.example.com",
        rr_type: "AAAA",
        target: "[::ffff:198.51.100.4]:34623",
        answer: &["::ffff:198.51.100.4"],
        wire: &["::ffff:198.51.100.4"],
    },
    Row {
        case: "an AAAA query for the served edge, the target written with a trailing dot",
        name: "dotted.served-alias.example.com",
        rr_type: "AAAA",
        target: "127.0.0.1:34621.",
        answer: &["::ffff:127.0.0.1"],
        wire: &["::ffff:127.0.0.1"],
    },
    Row {
        case: "an AAAA query for the mapped plane, the target written in upper case",
        name: "upper.served-alias.example.com",
        rr_type: "AAAA",
        target: "[::FFFF:198.51.100.4]:34623",
        answer: &["::ffff:198.51.100.4"],
        wire: &["::ffff:198.51.100.4"],
    },
    Row {
        case: "an A query whose target is an address nothing here answers at",
        name: "unserved.served-alias.example.com",
        rr_type: "A",
        target: "127.0.0.1:34699",
        answer: &["127.0.0.1"],
        wire: &["127.0.0.1"],
    },
    Row {
        // Nothing here knows what else the resource behind that address is
        // reached at, so there is no second family to answer in.
        case: "an AAAA query for that unserved IPv4 address carries no record data",
        name: "unserved.served-alias.example.com",
        rr_type: "AAAA",
        target: "127.0.0.1:34699",
        answer: &[],
        wire: &[],
    },
    Row {
        case: "an AAAA query whose target is an IPv6 address nothing here answers at",
        name: "unserved-six.served-alias.example.com",
        rr_type: "AAAA",
        target: "2001:db8::5",
        answer: &["2001:db8::5"],
        wire: &["2001:db8::5"],
    },
    Row {
        case: "an A query for that unserved IPv6 address carries no record data",
        name: "unserved-six.served-alias.example.com",
        rr_type: "A",
        target: "2001:db8::5",
        answer: &[],
        wire: &[],
    },
    Row {
        // Unchanged by the address reading: `RecordDataEntry`'s other documented
        // answer for an alias to a resource outside this store. A domain name is
        // not the record data of an `A` record, so the wire answer carries no
        // record for it.
        case: "a target that names a host rather than an address",
        name: "to-a-host.served-alias.example.com",
        rr_type: "A",
        target: "d111abcdef8.cloudfront.net",
        answer: &["d111abcdef8.cloudfront.net."],
        wire: &[],
    },
];

/// The whole rule, over every row and on both surfaces a client reads an answer
/// from.
#[tokio::test]
async fn an_alias_is_answered_with_its_targets_address_in_the_family_asked_for() {
    let (router, engine) = served();
    let published = planes(&engine);
    // The planes the rows alias: each recorded by the service that opened the
    // listener, under the `host:port` it published for that resource.
    for (authority, signing_name) in SERVED_PLANES {
        published.publish(authority, signing_name);
    }
    let (zone_id, hosts) = create_zone(&router, "served-alias-answers").await;
    let plane = name_servers(&engine);

    let mut seeded: Vec<(&str, &str)> = Vec::new();
    for row in ROWS {
        if seeded.contains(&(row.name, row.rr_type)) {
            continue;
        }
        seeded.push((row.name, row.rr_type));
        seed(
            &router,
            &zone_id,
            &Rrset::new(row.name, row.rr_type).alias(FOREIGN_ZONE_ID, row.target),
        )
        .await;
    }

    for row in ROWS {
        let case = row.case;
        // What the checking tool reports for the query.
        let reply = asked_tool(&router, &zone_id, row.name, row.rr_type).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from TestDNSAnswer, got {} with body {}",
            reply.status, reply.body
        );
        let code = reply.first("ResponseCode").unwrap_or("");
        assert_eq!(
            code, NOERROR,
            "case {case:?}: expected {NOERROR}, got {code:?} with body {}",
            reply.body
        );
        let data = reply.all("RecordData/RecordDataEntry");
        assert_eq!(
            data, row.answer,
            "case {case:?}: expected {:?} from TestDNSAnswer, got {data:?}",
            row.answer
        );

        // And what a client reads off the wire of each of the zone's own name
        // servers, which is where the answer is actually used.
        let (kind, type_code) = asked_type(row.rr_type);
        for host in &hosts {
            let case = format!("{case} asked of {host}");
            let answered = asked_wire(&plane, &case, host, row.name, kind);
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
            let values: Vec<String> = answered
                .records
                .iter()
                .map(|(_name, _type_code, _ttl, value)| value.clone())
                .collect();
            let expected: Vec<String> = row
                .wire
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            assert_eq!(
                values, expected,
                "case {case:?}: expected {expected:?} on the wire, got {answered:?}"
            );
            for (name, answered_type, ttl, _value) in &answered.records {
                assert!(
                    name.eq_ignore_ascii_case(row.name),
                    "case {case:?}: the record is answered under the aliased name, got \
                     {answered:?}"
                );
                assert_eq!(
                    *answered_type, type_code,
                    "case {case:?}: the record carries the type asked about, got {answered:?}"
                );
                assert_eq!(
                    *ttl, ALIAS_ANSWER_TTL,
                    "case {case:?}: the record carries the alias answer's TTL, got {answered:?}"
                );
            }
        }
    }
}

/// RULE, the other half: the answer is read off the register of the planes this
/// emulator serves at the instant the query is carried — so an endpoint whose
/// listener has closed is one no family is answered for beyond the address the
/// target itself names.
#[tokio::test]
async fn an_alias_to_a_withdrawn_plane_is_answered_only_as_the_address_it_names() {
    let (router, engine) = served();
    let published = planes(&engine);
    let authority = "127.0.0.1:34711";
    published.publish(authority, "cloudfront");
    let (zone_id, hosts) = create_zone(&router, "withdrawn-plane-answers").await;
    let plane = name_servers(&engine);
    let name = "closing.served-alias.example.com";
    for rr_type in ["A", "AAAA"] {
        seed(
            &router,
            &zone_id,
            &Rrset::new(name, rr_type).alias(FOREIGN_ZONE_ID, authority),
        )
        .await;
    }

    // (case, what the register holds, the A answer, the AAAA answer)
    let rows: &[(&str, bool, &[&str], &[&str])] = &[
        (
            "while the plane answers there",
            true,
            &["127.0.0.1"],
            &["::ffff:127.0.0.1"],
        ),
        (
            "once its listener has closed",
            false,
            &["127.0.0.1"],
            &[],
        ),
    ];
    for (case, holds, expected_a, expected_six) in rows {
        if !*holds {
            published.withdraw(authority);
        }
        for (rr_type, expected) in [("A", *expected_a), ("AAAA", *expected_six)] {
            let case = format!("{case}, asked for {rr_type}");
            let (kind, _type_code) = asked_type(rr_type);
            let answered = asked_wire(&plane, &case, &hosts[0], name, kind);
            let values: Vec<String> = answered
                .records
                .iter()
                .map(|(_name, _type_code, _ttl, value)| value.clone())
                .collect();
            assert_eq!(
                values,
                expected
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect::<Vec<String>>(),
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}
