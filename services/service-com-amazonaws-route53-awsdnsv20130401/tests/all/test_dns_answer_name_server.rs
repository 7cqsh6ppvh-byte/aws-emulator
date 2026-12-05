// SPDX-License-Identifier: CC0-1.0

//! WHICH name server `TestDNSAnswer` reports served a simulated query, and how it names it.
//!
//! RULE: an operation that reports which server answered a request names that server by the
//! ADDRESS it answers at — the address this emulator serves that server's own protocol on, which
//! the caller can go and ask itself — rather than by restating a name the caller already holds
//! from the control plane; and when several equivalent servers can answer, which one did is
//! drawn per request rather than fixed to the first.
//!
//! Here that is `Nameserver`, "the Amazon Route 53 name server used to respond to the request":
//! the address one of the name servers the QUERIED zone is delegated to answers DNS at, a value
//! of the address class and never one of the zone's published `ns-<n>.awsdns-<n>.<tld>` hosts,
//! varying over queries across the servers the zone is delegated to, and really answering the
//! same question on the wire.
//!
//! The rows span what the rule generalises over: how the zone's delegation set came about (four
//! name servers minted for the zone alone, four shared through a reusable delegation set), the
//! outcome of the query (an answer, a name carrying no record of the asked-for type, a name the
//! zone holds nothing at), the record type and the number of values at one name, and the
//! spelling the query uses.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;

use service_com_amazonaws_route53_awsdnsv20130401::state::authoritative_dns::name_server_address;
use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, Question, QCLASS, QTYPE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_body, RecordRow, Reply,
};
use crate::reusable_delegation_sets::{create_set, delegation_set_element};

/// The zone every suite below queries inside.
const ZONE: &str = "served.example.com";

/// The second zone, created IN a reusable delegation set, so its four name servers are that
/// set's rather than four minted for it alone.
const SHARED_ZONE: &str = "shared.example.net";

/// The id of every DNS query framed here: one exchange is built and read back before the next is
/// framed, so it matches no other.
const QUERY_ID: u16 = 0x51c3;

/// How many queries the varying suite asks of one zone.
///
/// A query reaches one of the four servers the zone is delegated to, drawn per query, so this is
/// how many draws the suite reads the spread of: far above the four it must cover, which leaves
/// the chance of a draw never visiting one of them below any rate a run could notice, and small
/// enough that the whole suite is one round of in-process calls.
const DRAWS: usize = 128;

/// The record sets the zone is seeded with: several addresses at one name, an IPv6 address, an
/// alias, and a mail exchange — the types and counts the rows below ask about.
const PUBLISHED: &[RecordRow] = &[
    RecordRow {
        name: "api.served.example.com",
        rr_type: "A",
        ttl: 60,
        values: &["192.0.2.10", "192.0.2.11", "192.0.2.12"],
    },
    RecordRow {
        name: "api.served.example.com",
        rr_type: "AAAA",
        ttl: 60,
        values: &["2001:db8::7"],
    },
    RecordRow {
        name: "www.served.example.com",
        rr_type: "CNAME",
        ttl: 300,
        values: &["api.served.example.com"],
    },
    RecordRow {
        name: "mail.served.example.com",
        rr_type: "MX",
        ttl: 600,
        values: &["10 inbound.served.example.com"],
    },
];

/// The record set the shared zone is seeded with, so a query against it answers as well.
const SHARED_PUBLISHED: &[RecordRow] = &[RecordRow {
    name: "api.shared.example.net",
    rr_type: "A",
    ttl: 60,
    values: &["198.51.100.4"],
}];

/// A router with just this service mounted, beside the engine it was mounted on — which is where
/// the register of the name servers it answers for lives.
fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Create the zone `name` with `config` and answer its bare id beside the hosts it is delegated
/// to.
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
        published.len() >= 4,
        "creating {name}: the zone must publish the name servers it is delegated to, got \
         {published:?}"
    );
    (id, published)
}

/// Write `rows` into the zone `zone_id` and assert the batch was accepted.
async fn publish(router: &MultiServiceRouter, zone_id: &str, rows: &[RecordRow]) {
    let changes: String = rows.iter().map(|row| change_element("CREATE", row)).collect();
    let reply = call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&changes, Some("the records these suites read back")),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "publishing {rows:?}: expected 200, got {} with body {}",
        reply.status, reply.body
    );
}

/// Ask `TestDNSAnswer` about one name and type in the zone `zone_id`.
async fn ask(router: &MultiServiceRouter, zone_id: &str, name: &str, rr_type: &str) -> Reply {
    call(
        router,
        "GET",
        &format!(
            "/2013-04-01/testdnsanswer?hostedzoneid={zone_id}&recordname={name}&recordtype={rr_type}"
        ),
        "",
    )
    .await
}

/// The `Nameserver` of an answer, asserted to be of the class the member carries: the ADDRESS the
/// server that answered is reached at.
fn reported_name_server(case: &str, reply: &Reply, hosts: &[String]) -> IpAddr {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200, got {} with body {}",
        reply.status, reply.body
    );
    let reported = reply.first("Nameserver").unwrap_or("").to_string();
    assert!(
        !hosts.iter().any(|host| host.eq_ignore_ascii_case(&reported)),
        "case {case:?}: the answering server must not be reported as one of the delegation \
         set's host names ({hosts:?}), got {reported:?}"
    );
    reported.parse::<IpAddr>().unwrap_or_else(|error| {
        panic!(
            "case {case:?}: Nameserver must carry the address the answering server is reached \
             at, got {reported:?} ({error})"
        )
    })
}

/// The addresses the hosts of a delegation set answer DNS at, which is how the server that
/// answered is named.
fn addresses_of(hosts: &[String]) -> BTreeSet<IpAddr> {
    hosts.iter().map(|host| name_server_address(host)).collect()
}

/// The register the service recorded its authoritative DNS in when it was mounted.
fn plane(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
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

/// The record type `keyword` names, as a question asks about it.
fn asked_type(keyword: &str) -> QTYPE {
    match keyword {
        "A" => QTYPE::TYPE(TYPE::A),
        "AAAA" => QTYPE::TYPE(TYPE::AAAA),
        "CNAME" => QTYPE::TYPE(TYPE::CNAME),
        "MX" => QTYPE::TYPE(TYPE::MX),
        other => panic!("these suites ask no questions of type {other:?}"),
    }
}

/// One answer record's data in the presentation form a record set holds it in, read back off the
/// wire.
fn rendered(rdata: &RData<'_>) -> String {
    match rdata {
        RData::A(address) => std::net::Ipv4Addr::from(address.address).to_string(),
        RData::AAAA(address) => std::net::Ipv6Addr::from(address.address).to_string(),
        RData::CNAME(name) => name.0.to_string(),
        RData::MX(mail) => format!("{} {}", mail.preference, mail.exchange),
        other => format!("{other:?}"),
    }
}

/// One value as both halves spell it, so a name with and one without a trailing dot compare
/// equal.
fn comparable(value: &str) -> String {
    value.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The record data of an answer, in the order the response lists it.
fn record_data(reply: &Reply) -> Vec<String> {
    reply
        .all("RecordData/RecordDataEntry")
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// RULE (the class and the server): `Nameserver` carries the ADDRESS one of the name servers the
/// QUERIED zone is delegated to answers DNS at — never one of that zone's published host names,
/// never a server only another zone is delegated to — and this emulator really answers DNS
/// there.
#[tokio::test]
async fn the_reported_name_server_is_the_address_one_of_the_zones_own_answers_at() {
    let (router, engine) = served();
    let set = create_set(&router, "ref-reported-name-server-set", None).await;
    assert_eq!(
        set.status, 201,
        "seeding a reusable delegation set: expected 201, got {} with body {}",
        set.status, set.body
    );
    let set_id = set
        .first("DelegationSet/Id")
        .unwrap_or_else(|| panic!("the created set must carry its Id; body {}", set.body))
        .to_string();

    let (zone_id, hosts) = create_zone(&router, ZONE, "ref-reported-name-server", "").await;
    publish(&router, &zone_id, PUBLISHED).await;
    let (shared_id, shared_hosts) = create_zone(
        &router,
        SHARED_ZONE,
        "ref-reported-name-server-shared",
        &delegation_set_element(&set_id),
    )
    .await;
    publish(&router, &shared_id, SHARED_PUBLISHED).await;

    let served_at = plane(&engine);
    // (case, the zone queried, the hosts it is delegated to, the name, the type)
    let rows: &[(&str, &str, &[String], &str, &str)] = &[
        (
            "three addresses at one name",
            &zone_id,
            &hosts,
            "api.served.example.com",
            "A",
        ),
        (
            "an IPv6 address at the same name",
            &zone_id,
            &hosts,
            "api.served.example.com",
            "AAAA",
        ),
        (
            "an alias, queried with a trailing dot",
            &zone_id,
            &hosts,
            "www.served.example.com.",
            "CNAME",
        ),
        (
            "a mail exchange, queried in upper case",
            &zone_id,
            &hosts,
            "MAIL.SERVED.EXAMPLE.COM",
            "MX",
        ),
        (
            "the zone's own apex delegation",
            &zone_id,
            &hosts,
            ZONE,
            "NS",
        ),
        (
            "a name the zone holds another type at",
            &zone_id,
            &hosts,
            "mail.served.example.com",
            "A",
        ),
        (
            "a name the zone holds nothing at",
            &zone_id,
            &hosts,
            "absent.served.example.com",
            "A",
        ),
        (
            "a zone delegated through a reusable delegation set",
            &shared_id,
            &shared_hosts,
            "api.shared.example.net",
            "A",
        ),
        (
            "a name that zone holds nothing at",
            &shared_id,
            &shared_hosts,
            "absent.shared.example.net",
            "AAAA",
        ),
    ];
    for (case, zone, published, name, rr_type) in rows {
        let reply = ask(&router, zone, name, rr_type).await;
        let answering = reported_name_server(case, &reply, published);
        let own = addresses_of(published);
        assert!(
            own.contains(&answering),
            "case {case:?}: the answering server must be one the zone is delegated to, by the \
             address it answers at ({own:?}), got {answering:?}"
        );
        assert!(
            served_at.answers_at(answering, DNS_PORT),
            "case {case:?}: this emulator must answer DNS at the address it reports answered, \
             got {answering:?}"
        );
        // A zone delegated to four servers of its own is never answered by another zone's: the
        // two zones here share no name server, so neither shares an address.
        let elsewhere: BTreeSet<IpAddr> = if *published == hosts.as_slice() {
            addresses_of(&shared_hosts)
        } else {
            addresses_of(&hosts)
        };
        assert!(
            !elsewhere.contains(&answering),
            "case {case:?}: the answering server must not come from the other zone's delegation \
             set ({elsewhere:?}), got {answering:?}"
        );
    }
}

/// RULE (which server answered): a query reaches ONE of the servers the zone is delegated to and
/// the choice is the resolver's among equals, so over many queries of one zone every server it
/// is delegated to is reported — never the same one every time.
#[tokio::test]
async fn which_of_the_zones_name_servers_answered_varies_over_queries() {
    let (router, _engine) = served();
    let (zone_id, hosts) = create_zone(&router, ZONE, "ref-varying-name-server", "").await;
    publish(&router, &zone_id, PUBLISHED).await;

    let mut answered: BTreeSet<IpAddr> = BTreeSet::new();
    for draw in 0..DRAWS {
        let case = format!("query {draw} of {DRAWS}");
        let reply = ask(&router, &zone_id, "api.served.example.com", "A").await;
        answered.insert(reported_name_server(&case, &reply, &hosts));
    }
    let own = addresses_of(&hosts);
    assert_eq!(
        answered, own,
        "over {DRAWS} queries every server the zone is delegated to must be reported as having \
         answered one of them: expected {own:?}, got {answered:?}"
    );
}

/// RULE (the address is real): the server `Nameserver` names really answers — a DNS message sent
/// to the address it reports comes back with the same record data the operation reported,
/// because both are read off the zone's own record sets.
#[tokio::test]
async fn the_reported_name_server_answers_the_same_query_on_the_wire() {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router, ZONE, "ref-name-server-answers", "").await;
    publish(&router, &zone_id, PUBLISHED).await;
    let served_at = plane(&engine);

    for row in PUBLISHED {
        let case = format!("{} {} asked of the server that answered", row.name, row.rr_type);
        let reply = ask(&router, &zone_id, row.name, row.rr_type).await;
        let answering = reported_name_server(&case, &reply, &hosts);
        let reported = record_data(&reply);
        assert!(
            !reported.is_empty(),
            "case {case:?}: the record set the zone holds must be answered with its values, got \
             body {}",
            reply.body
        );

        let wire = served_at
            .reply(
                answering,
                DNS_PORT,
                &query(row.name, asked_type(row.rr_type)),
                &Querier::nowhere(),
            )
            .unwrap_or_else(|| {
                panic!("case {case:?}: the server at {answering} must answer the same query")
            });
        let parsed = Packet::parse(&wire)
            .unwrap_or_else(|error| panic!("case {case:?}: the reply must parse: {error}"));
        let on_the_wire: Vec<String> = parsed
            .answers
            .iter()
            .map(|record| comparable(&rendered(&record.rdata)))
            .collect();
        let expected: Vec<String> = reported.iter().map(|value| comparable(value)).collect();
        assert_eq!(
            on_the_wire, expected,
            "case {case:?}: the server reported as having answered must answer the same record \
             data on the wire: expected {expected:?}, got {on_the_wire:?}"
        );
    }
}
