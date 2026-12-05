// SPDX-License-Identifier: CC0-1.0

//! The TTL a zone's own name servers put on the answers they serve, and what an
//! ALIAS to a record set of the same zone is answered with.
//!
//! RULE: every answer record a zone's name servers serve carries the TTL of the
//! record set its data was READ OFF — "the resource record cache time to live
//! (TTL), in seconds" (`ResourceRecordSet$TTL`) — which for a record set of its
//! own is its own TTL, for a record set covered by a WILDCARD is the wildcard's,
//! and for an ALIAS is the TTL of the record set the alias resolves to, because
//! "if you're creating or updating an alias resource record set, omit TTL. Amazon
//! Route 53 uses the value of TTL for the alias target". Only a value no record
//! set of a zone here stands behind — an alias to an Amazon Web Services resource
//! outside it — carries Route 53's own 60-second alias TTL. The answer is
//! authoritative rather than cached, so the TTL does not count down between
//! repeated queries, and rewriting a TTL through an `UPSERT` changes what is
//! served, the alias answer following its target's new value.
//!
//! The rows span what the rule generalises over: the TTL value (both published
//! bounds of `TTL`'s own range, `0` and `2147483647`, read from
//! `smithy_query(query="shape",shape="TTL")`, and ordinary values in between),
//! the record TYPE (`A`, `AAAA`, `CNAME`, `MX`, `TXT`), the number of values at
//! one name, where the TTL is read from (the name asked about, an alias target, a
//! two-hop alias chain, a wildcard that covers the name, the `CNAME` an answer is
//! chased through), and the number of answer records one reply carries.
//!
//! Nothing here is canned: every answer is read off the record sets
//! `ChangeResourceRecordSets` wrote, exchanged with the server at the address one
//! of the zone's own published name servers resolves to.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{call, change_batch_body, create_zone_body, Reply};
use crate::record_set_validation::{change, Rrset};

/// The zone every row below is asked inside.
const ZONE: &str = "ttl.example.com";

/// The id of every query this suite frames: one exchange is built and read back
/// before the next is framed, so it matches no other.
const QUERY_ID: u16 = 0x3b71;

/// The record sets of the zone, as the names they stand at.
const PLAIN: &str = "plain.ttl.example.com";
/// See [`PLAIN`]: the record set the aliases below route to.
const TARGET: &str = "target.ttl.example.com";
/// See [`PLAIN`]: an alias to [`TARGET`], which holds no TTL of its own.
const ALIAS: &str = "alias.ttl.example.com";
/// See [`PLAIN`]: an alias to [`ALIAS`], one hop further down the chain.
const CHAINED: &str = "chained.ttl.example.com";

/// The TTL written on [`PLAIN`] first, and the one an `UPSERT` rewrites it to.
const PLAIN_TTL: i64 = 5;
/// See [`PLAIN_TTL`].
const REWRITTEN_PLAIN_TTL: i64 = 43_200;
/// The TTL written on [`TARGET`] first, and the one an `UPSERT` rewrites it to —
/// which is the TTL the aliases to it are answered with.
const TARGET_TTL: i64 = 300;
/// See [`TARGET_TTL`].
const REWRITTEN_TARGET_TTL: i64 = 90;

/// The bounds of `TTL`'s own range (`smithy_query(query="shape",shape="TTL")`:
/// `min 0`, `max 2147483647`), which the rows below write and read back.
const SHORTEST_TTL: i64 = 0;
/// See [`SHORTEST_TTL`].
const LONGEST_TTL: i64 = 2_147_483_647;

/// One record set the zone is seeded with: a record set of its own values, or an
/// alias routing to another name of the SAME zone, which carries no TTL
/// ("if you're creating or updating an alias resource record set, omit TTL").
struct Seed {
    /// The name it stands at.
    name: &'static str,
    /// Its type.
    rr_type: &'static str,
    /// The TTL written on it, and `None` for an alias record set.
    ttl: Option<i64>,
    /// Its values, and empty for an alias record set.
    values: &'static [&'static str],
    /// The `AliasTarget.DNSName` it routes to, inside this same zone.
    alias: Option<&'static str>,
}

/// The record sets every probe below is answered out of.
const SEEDED: &[Seed] = &[
    Seed {
        name: PLAIN,
        rr_type: "A",
        ttl: Some(PLAIN_TTL),
        values: &["192.0.2.10"],
        alias: None,
    },
    Seed {
        name: "floor.ttl.example.com",
        rr_type: "A",
        ttl: Some(SHORTEST_TTL),
        values: &["192.0.2.11"],
        alias: None,
    },
    Seed {
        name: "ceiling.ttl.example.com",
        rr_type: "A",
        ttl: Some(LONGEST_TTL),
        values: &["192.0.2.12"],
        alias: None,
    },
    Seed {
        name: "pair.ttl.example.com",
        rr_type: "A",
        ttl: Some(120),
        values: &["192.0.2.13", "192.0.2.14"],
        alias: None,
    },
    Seed {
        name: TARGET,
        rr_type: "A",
        ttl: Some(TARGET_TTL),
        values: &["192.0.2.20"],
        alias: None,
    },
    Seed {
        name: ALIAS,
        rr_type: "A",
        ttl: None,
        values: &[],
        alias: Some(TARGET),
    },
    Seed {
        name: CHAINED,
        rr_type: "A",
        ttl: None,
        values: &[],
        alias: Some(ALIAS),
    },
    Seed {
        name: "six.ttl.example.com",
        rr_type: "AAAA",
        ttl: Some(1_800),
        values: &["2001:db8::7"],
        alias: None,
    },
    Seed {
        name: "six-alias.ttl.example.com",
        rr_type: "AAAA",
        ttl: None,
        values: &[],
        alias: Some("six.ttl.example.com"),
    },
    Seed {
        name: "mail.ttl.example.com",
        rr_type: "MX",
        ttl: Some(600),
        values: &["10 feedback-smtp.us-west-2.amazonses.com"],
        alias: None,
    },
    Seed {
        name: "text.ttl.example.com",
        rr_type: "TXT",
        ttl: Some(900),
        values: &["\"v=spf1 include:amazonses.com ~all\""],
        alias: None,
    },
    Seed {
        name: "www.ttl.example.com",
        rr_type: "CNAME",
        ttl: Some(60),
        values: &[TARGET],
        alias: None,
    },
    Seed {
        name: "*.wild.ttl.example.com",
        rr_type: "A",
        ttl: Some(777),
        values: &["192.0.2.30"],
        alias: None,
    },
];

/// One answer record a probe must be served: the owner name, the type code (RFC
/// 1035 §3.2.2), the TTL and the value in presentation form.
type Served = (&'static str, u16, i64, &'static str);

/// One query, and the answer section it must be served.
struct Probe {
    case: &'static str,
    /// The name asked about.
    name: &'static str,
    /// The type asked about, as a record set spells one.
    rr_type: &'static str,
    /// The answer section, in the order the server serves it.
    answered: &'static [Served],
}

/// The type codes a served record carries (RFC 1035 §3.2.2).
const TYPE_A: u16 = 1;
/// See [`TYPE_A`].
const TYPE_CNAME: u16 = 5;
/// See [`TYPE_A`].
const TYPE_MX: u16 = 15;
/// See [`TYPE_A`].
const TYPE_TXT: u16 = 16;
/// See [`TYPE_A`]: the code of an IPv6 address record.
const TYPE_AAAA: u16 = 28;

/// Every probe the seeded zone answers, with the TTL each answer record carries.
const PROBES: &[Probe] = &[
    Probe {
        case: "a record set of its own, with a TTL short enough for failover",
        name: PLAIN,
        rr_type: "A",
        answered: &[(PLAIN, TYPE_A, PLAIN_TTL, "192.0.2.10")],
    },
    Probe {
        case: "the shortest TTL the model admits",
        name: "floor.ttl.example.com",
        rr_type: "A",
        answered: &[("floor.ttl.example.com", TYPE_A, SHORTEST_TTL, "192.0.2.11")],
    },
    Probe {
        case: "the longest TTL the model admits",
        name: "ceiling.ttl.example.com",
        rr_type: "A",
        answered: &[(
            "ceiling.ttl.example.com",
            TYPE_A,
            LONGEST_TTL,
            "192.0.2.12",
        )],
    },
    Probe {
        case: "two values of one record set, each under that record set's TTL",
        name: "pair.ttl.example.com",
        rr_type: "A",
        answered: &[
            ("pair.ttl.example.com", TYPE_A, 120, "192.0.2.13"),
            ("pair.ttl.example.com", TYPE_A, 120, "192.0.2.14"),
        ],
    },
    Probe {
        case: "the record set the aliases route to",
        name: TARGET,
        rr_type: "A",
        answered: &[(TARGET, TYPE_A, TARGET_TTL, "192.0.2.20")],
    },
    Probe {
        case: "an alias to a record set of the same zone: the target's address under \
               the ALIASED name, with the target's TTL and no CNAME",
        name: ALIAS,
        rr_type: "A",
        answered: &[(ALIAS, TYPE_A, TARGET_TTL, "192.0.2.20")],
    },
    Probe {
        case: "an alias one hop further down the chain",
        name: CHAINED,
        rr_type: "A",
        answered: &[(CHAINED, TYPE_A, TARGET_TTL, "192.0.2.20")],
    },
    Probe {
        case: "an IPv6 record set of its own",
        name: "six.ttl.example.com",
        rr_type: "AAAA",
        answered: &[("six.ttl.example.com", TYPE_AAAA, 1_800, "2001:db8::7")],
    },
    Probe {
        case: "an alias to an IPv6 record set of the same zone",
        name: "six-alias.ttl.example.com",
        rr_type: "AAAA",
        answered: &[(
            "six-alias.ttl.example.com",
            TYPE_AAAA,
            1_800,
            "2001:db8::7",
        )],
    },
    Probe {
        case: "a mail exchange",
        name: "mail.ttl.example.com",
        rr_type: "MX",
        answered: &[(
            "mail.ttl.example.com",
            TYPE_MX,
            600,
            "10 feedback-smtp.us-west-2.amazonses.com",
        )],
    },
    Probe {
        case: "a sender policy",
        name: "text.ttl.example.com",
        rr_type: "TXT",
        answered: &[(
            "text.ttl.example.com",
            TYPE_TXT,
            900,
            "v=spf1 include:amazonses.com ~all",
        )],
    },
    Probe {
        case: "an address chased through a CNAME: each record under the TTL of the \
               record set it was read off",
        name: "www.ttl.example.com",
        rr_type: "A",
        answered: &[
            ("www.ttl.example.com", TYPE_CNAME, 60, TARGET),
            (TARGET, TYPE_A, TARGET_TTL, "192.0.2.20"),
        ],
    },
    Probe {
        case: "a name a wildcard record set covers, under the wildcard's own TTL",
        name: "anything.wild.ttl.example.com",
        rr_type: "A",
        answered: &[("anything.wild.ttl.example.com", TYPE_A, 777, "192.0.2.30")],
    },
];

/// A router with just this service mounted, beside the engine it was mounted on —
/// which is where the register of the name servers it answers for lives.
///
/// `pub(crate)` so a sibling suite exchanges its DNS messages with the SAME
/// mounting rather than growing a second copy of it.
pub(crate) fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Create the zone and answer its bare id beside the hosts it is delegated to.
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

/// The `<Change>` element one seed is written with: an alias names its target and
/// omits `TTL`, and a record set of its own carries both.
fn seed_change(action: &str, zone_id: &str, seed: &Seed) -> String {
    let mut record = Rrset::new(seed.name, seed.rr_type);
    if let Some(ttl) = seed.ttl {
        record = record.ttl(ttl);
    }
    if !seed.values.is_empty() {
        record = record.values(seed.values);
    }
    if let Some(target) = seed.alias {
        record = record.alias(zone_id, target);
    }
    change(action, &record)
}

/// Write `seeds` into the zone under `action` and assert the batch was accepted.
async fn write_seeds(
    router: &MultiServiceRouter,
    zone_id: &str,
    action: &str,
    seeds: &[Seed],
) {
    for seed in seeds {
        let reply = call(
            router,
            "POST",
            &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
            &change_batch_body(&seed_change(action, zone_id, seed), None),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "{action} of {} {}: expected 200, got {} with body {}",
            seed.name, seed.rr_type, reply.status, reply.body
        );
    }
}

/// The register the service recorded its authoritative DNS in when it was mounted.
///
/// `pub(crate)` for the same reason [`served`] is.
pub(crate) fn name_servers(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
}

/// One question, as a client frames it on the wire, with recursion NOT asked for.
///
/// `pub(crate)` for the same reason [`served`] is.
pub(crate) fn query(name: &str, kind: QTYPE) -> Vec<u8> {
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a test name"),
        kind,
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    packet.build_bytes_vec().expect("the query encodes")
}

/// What one exchange came to: the response code, whether the server claimed
/// authority, and each answer record as `(owner name, type code, TTL, value)`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) code: RCODE,
    pub(crate) authoritative: bool,
    pub(crate) records: Vec<(String, u16, i64, String)>,
}

/// Ask the name server published under `host` about `name` of `kind`, exactly as a
/// client following the zone's delegation does: resolve the published host, then
/// exchange one DNS message with the server at the address it resolves to.
pub(crate) fn asked(
    plane: &AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    kind: QTYPE,
) -> Answered {
    let addresses = plane.name_server_addresses(host);
    let address = *addresses.first().unwrap_or_else(|| {
        panic!("case {case:?}: the published name server {host:?} must resolve to an address")
    });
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
                    i64::from(record.ttl),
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
        RData::MX(mail) => format!("{} {}", mail.preference, mail.exchange),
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

/// The type a probe asks about, as a question spells one.
///
/// `pub(crate)` for the same reason [`served`] is.
pub(crate) fn asked_type(keyword: &str) -> QTYPE {
    match keyword {
        "A" => QTYPE::TYPE(TYPE::A),
        "AAAA" => QTYPE::TYPE(TYPE::AAAA),
        "CNAME" => QTYPE::TYPE(TYPE::CNAME),
        "MX" => QTYPE::TYPE(TYPE::MX),
        "TXT" => QTYPE::TYPE(TYPE::TXT),
        other => panic!("the suite asks no questions of type {other:?}"),
    }
}

/// The answer section a probe expects, as the exchange reports one.
fn expected(answered: &[Served]) -> Vec<(String, u16, i64, String)> {
    answered
        .iter()
        .map(|(name, code, ttl, value)| {
            ((*name).to_string(), *code, *ttl, (*value).to_string())
        })
        .collect()
}

/// The zone of [`SEEDED`], its id, the hosts it is delegated to, and the engine
/// the register lives on.
async fn seeded_zone(
    reference: &str,
) -> (
    MultiServiceRouter,
    Arc<engine::InMemoryEngine>,
    String,
    Vec<String>,
) {
    let (router, engine) = served();
    let (zone_id, hosts) = create_zone(&router, reference).await;
    write_seeds(&router, &zone_id, "CREATE", SEEDED).await;
    (router, engine, zone_id, hosts)
}

/// RULE: every answer record a zone's name servers serve carries the TTL of the
/// record set its data was read off — the record set at the name asked about, the
/// wildcard that covers that name, or the record set an alias resolves to — and
/// the answer is authoritative, so asking again serves the very same TTL rather
/// than one counted down.
#[tokio::test]
async fn every_answer_carries_the_ttl_of_the_record_set_it_was_read_off() {
    let (_router, engine, _zone_id, hosts) = seeded_zone("served-record-ttl").await;
    let plane = name_servers(&engine);
    for host in &hosts {
        for probe in PROBES {
            let case = format!("{} asked of {host}", probe.case);
            let first = asked(&plane, &case, host, probe.name, asked_type(probe.rr_type));
            assert_eq!(
                first.code,
                RCODE::NoError,
                "case {case:?}: expected NOERROR, got {first:?}"
            );
            assert!(
                first.authoritative,
                "case {case:?}: the zone's own name server answers with authority, got {first:?}"
            );
            let want = expected(probe.answered);
            assert_eq!(
                first.records, want,
                "case {case:?}: expected {want:?}, got {:?}",
                first.records
            );
            // An authoritative answer is not a cached one, so its TTL does not
            // count down: the same question asked again is served the same TTL.
            let again = asked(
                &plane,
                &format!("{case} a second time"),
                host,
                probe.name,
                asked_type(probe.rr_type),
            );
            assert_eq!(
                again, first,
                "case {case:?}: an authoritative TTL does not count down; expected {first:?}, \
                 got {again:?}"
            );
        }
    }
}

/// RULE: what is served is read off the record sets as they ARE, so an `UPSERT`
/// that rewrites a TTL changes the TTL served at that name, and the alias to a
/// rewritten record set follows its target's new value — the alias holds no TTL of
/// its own to go stale.
#[tokio::test]
async fn an_upsert_that_rewrites_a_ttl_changes_what_is_served() {
    let (router, engine, zone_id, hosts) = seeded_zone("served-record-ttl-upsert").await;
    let plane = name_servers(&engine);
    let host = &hosts[0];

    // (case, the name asked about, the type, the TTL served before the rewrite,
    // the TTL served after it)
    let rows: &[(&str, &str, &str, i64, i64)] = &[
        (
            "the record set the TTL was rewritten on",
            PLAIN,
            "A",
            PLAIN_TTL,
            REWRITTEN_PLAIN_TTL,
        ),
        (
            "the alias target, rewritten in the same batch",
            TARGET,
            "A",
            TARGET_TTL,
            REWRITTEN_TARGET_TTL,
        ),
        (
            "the alias to it, which follows its target's new TTL",
            ALIAS,
            "A",
            TARGET_TTL,
            REWRITTEN_TARGET_TTL,
        ),
        (
            "the alias one hop further down the chain",
            CHAINED,
            "A",
            TARGET_TTL,
            REWRITTEN_TARGET_TTL,
        ),
    ];

    for (case, name, rr_type, before, _after) in rows {
        let answered = asked(&plane, case, host, name, asked_type(rr_type));
        let served: Vec<i64> = answered
            .records
            .iter()
            .map(|(_name, _code, ttl, _value)| *ttl)
            .collect();
        assert_eq!(
            served,
            vec![*before],
            "case {case:?}: expected {before} before the rewrite, got {answered:?}"
        );
    }

    let rewritten = [
        Seed {
            name: PLAIN,
            rr_type: "A",
            ttl: Some(REWRITTEN_PLAIN_TTL),
            values: &["192.0.2.10"],
            alias: None,
        },
        Seed {
            name: TARGET,
            rr_type: "A",
            ttl: Some(REWRITTEN_TARGET_TTL),
            values: &["192.0.2.20"],
            alias: None,
        },
    ];
    write_seeds(&router, &zone_id, "UPSERT", &rewritten).await;

    for (case, name, rr_type, _before, after) in rows {
        let answered = asked(&plane, case, host, name, asked_type(rr_type));
        let served: Vec<i64> = answered
            .records
            .iter()
            .map(|(_name, _code, ttl, _value)| *ttl)
            .collect();
        assert_eq!(
            served,
            vec![*after],
            "case {case:?}: expected {after} after the rewrite, got {answered:?}"
        );
    }
}
