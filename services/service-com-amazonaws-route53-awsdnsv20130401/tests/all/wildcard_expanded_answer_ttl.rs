// SPDX-License-Identifier: CC0-1.0

//! The TTL a zone's own name servers put on an answer they SYNTHESISE from a
//! wildcard record set for a name no record set of the zone stands at.
//!
//! RULE: an answer record a name server synthesises from a record set carries
//! that record set's own stored TTL — "the resource record cache time to live
//! (TTL), in seconds" (`ResourceRecordSet$TTL`) — so a leftmost-label wildcard
//! (`ResourceRecordSet$Name`: "you can use the asterisk (*) wildcard to replace
//! the leftmost label in a domain name, for example, `*.example.com`") answers
//! for a name it covers with the TTL written on the WILDCARD, the owner name
//! being the only field the synthesis rewrites. No TTL of the server's own is
//! substituted for a record set that holds one: the 60 seconds
//! `ResourceRecordSet$TTL` mentions is a RECOMMENDATION for a health-check
//! association and for the non-alias siblings of an ELB alias, never a value a
//! name server imposes.
//!
//! The rows span what the rule generalises over: the TTL written on the
//! wildcard (both published bounds of `TTL`'s own range, `0` and `2147483647`,
//! read from `smithy_query(query="shape",shape="TTL")`, plus values below, at
//! and above 60 seconds), how far below the wildcard's parent the covered name
//! sits (one label, two labels through a name that holds its own record set,
//! three labels), the record TYPE the wildcard holds (`A`, `AAAA`, `TXT`, `MX`,
//! `CNAME`), the number of values the wildcard holds, and which wildcard covers
//! the name when two of them do. A rewrite of the wildcard's TTL through an
//! `UPSERT` changes what is served, which is what a constant could not do.
//!
//! Nothing here is canned: every answer is read off the record sets
//! `ChangeResourceRecordSets` wrote, exchanged with the server at the address
//! one of the zone's own published name servers resolves to.

use std::sync::Arc;

use simple_dns::RCODE;
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_body, RecordRow, Reply,
};
use crate::served_record_ttl::{asked, asked_type, name_servers, served};

/// The zone every row below is asked inside.
const ZONE: &str = "wildttl.example.com";

/// The bounds of `TTL`'s own range (`smithy_query(query="shape",shape="TTL")`:
/// `min 0`, `max 2147483647`), which the rows below write and read back.
const SHORTEST_TTL: i64 = 0;
/// See [`SHORTEST_TTL`].
const LONGEST_TTL: i64 = 2_147_483_647;

/// The TTL written on the wildcard that covers the whole zone, and the one an
/// `UPSERT` rewrites it to.
const TOP_TTL: i64 = 300;
/// See [`TOP_TTL`].
const REWRITTEN_TOP_TTL: i64 = 7_200;

/// The TTL written on the record set that stands at a name of its own, which the
/// answer chased through the wildcard `CNAME` is served under.
const STANDING_TTL: i64 = 240;

/// The TTL written on the wildcard deeper inside the zone, which is the closest
/// wildcard for the names below its own parent.
const CLOSER_TTL: i64 = 111;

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

/// The name that holds a record set of its OWN, so the names below it are
/// covered by the wildcard above rather than by one of theirs.
const STANDING: &str = "fixed.wildttl.example.com";

/// The record sets every probe below is answered out of: the wildcards, and the
/// one record set that stands at a name of its own.
const SEEDED: &[RecordRow] = &[
    RecordRow {
        name: "*.wildttl.example.com",
        rr_type: "A",
        ttl: TOP_TTL,
        values: &["192.0.2.10", "192.0.2.11"],
    },
    RecordRow {
        name: STANDING,
        rr_type: "A",
        ttl: STANDING_TTL,
        values: &["192.0.2.20"],
    },
    RecordRow {
        name: "*.floor.wildttl.example.com",
        rr_type: "A",
        ttl: SHORTEST_TTL,
        values: &["192.0.2.30"],
    },
    RecordRow {
        name: "*.ceiling.wildttl.example.com",
        rr_type: "A",
        ttl: LONGEST_TTL,
        values: &["192.0.2.31"],
    },
    RecordRow {
        name: "*.brief.wildttl.example.com",
        rr_type: "A",
        ttl: 30,
        values: &["192.0.2.32"],
    },
    RecordRow {
        name: "*.minute.wildttl.example.com",
        rr_type: "A",
        ttl: 60,
        values: &["192.0.2.33"],
    },
    RecordRow {
        name: "*.day.wildttl.example.com",
        rr_type: "A",
        ttl: 86_400,
        values: &["192.0.2.34"],
    },
    RecordRow {
        name: "*.six.wildttl.example.com",
        rr_type: "AAAA",
        ttl: 1_200,
        values: &["2001:db8::1"],
    },
    RecordRow {
        name: "*.text.wildttl.example.com",
        rr_type: "TXT",
        ttl: 450,
        values: &["\"covered=yes\""],
    },
    RecordRow {
        name: "*.mail.wildttl.example.com",
        rr_type: "MX",
        ttl: 900,
        values: &["10 inbound.wildttl.example.com"],
    },
    RecordRow {
        name: "*.stands.wildttl.example.com",
        rr_type: "CNAME",
        ttl: 150,
        values: &[STANDING],
    },
    RecordRow {
        name: "*.deep.wildttl.example.com",
        rr_type: "A",
        ttl: CLOSER_TTL,
        values: &["192.0.2.40"],
    },
];

/// One answer record a probe must be served: the owner name, the type code (RFC
/// 1035 §3.2.2), the TTL and the value in presentation form.
type Served = (&'static str, u16, i64, &'static str);

/// One query a covered name is asked with, and the answer section it must be
/// served.
struct Probe {
    case: &'static str,
    /// The covered name asked about — a name the zone holds no record set at.
    name: &'static str,
    /// The type asked about, as a record set spells one.
    rr_type: &'static str,
    /// The answer section, in the order the server serves it.
    answered: &'static [Served],
}

/// Every covered name the seeded zone synthesises an answer for, with the TTL
/// each answer record has to carry.
const PROBES: &[Probe] = &[
    Probe {
        case: "a name one label below the wildcard's parent, both of the \
               wildcard's values under the wildcard's TTL",
        name: "nx-one.wildttl.example.com",
        rr_type: "A",
        answered: &[
            ("nx-one.wildttl.example.com", TYPE_A, TOP_TTL, "192.0.2.10"),
            ("nx-one.wildttl.example.com", TYPE_A, TOP_TTL, "192.0.2.11"),
        ],
    },
    Probe {
        case: "a covered name two labels below the wildcard's parent, under a \
               name that holds a record set of its own",
        name: "deeper.fixed.wildttl.example.com",
        rr_type: "A",
        answered: &[
            (
                "deeper.fixed.wildttl.example.com",
                TYPE_A,
                TOP_TTL,
                "192.0.2.10",
            ),
            (
                "deeper.fixed.wildttl.example.com",
                TYPE_A,
                TOP_TTL,
                "192.0.2.11",
            ),
        ],
    },
    Probe {
        case: "a covered name three labels below the wildcard's parent",
        name: "a.b.c.wildttl.example.com",
        rr_type: "A",
        answered: &[
            ("a.b.c.wildttl.example.com", TYPE_A, TOP_TTL, "192.0.2.10"),
            ("a.b.c.wildttl.example.com", TYPE_A, TOP_TTL, "192.0.2.11"),
        ],
    },
    Probe {
        case: "the shortest TTL the model admits, written on the wildcard",
        name: "nx.floor.wildttl.example.com",
        rr_type: "A",
        answered: &[(
            "nx.floor.wildttl.example.com",
            TYPE_A,
            SHORTEST_TTL,
            "192.0.2.30",
        )],
    },
    Probe {
        case: "the longest TTL the model admits, written on the wildcard",
        name: "nx.ceiling.wildttl.example.com",
        rr_type: "A",
        answered: &[(
            "nx.ceiling.wildttl.example.com",
            TYPE_A,
            LONGEST_TTL,
            "192.0.2.31",
        )],
    },
    Probe {
        case: "a wildcard TTL shorter than the 60 seconds the documentation \
               recommends elsewhere",
        name: "nx.brief.wildttl.example.com",
        rr_type: "A",
        answered: &[("nx.brief.wildttl.example.com", TYPE_A, 30, "192.0.2.32")],
    },
    Probe {
        case: "a wildcard TTL of exactly 60 seconds",
        name: "nx.minute.wildttl.example.com",
        rr_type: "A",
        answered: &[("nx.minute.wildttl.example.com", TYPE_A, 60, "192.0.2.33")],
    },
    Probe {
        case: "a wildcard TTL far longer than 60 seconds",
        name: "nx.day.wildttl.example.com",
        rr_type: "A",
        answered: &[("nx.day.wildttl.example.com", TYPE_A, 86_400, "192.0.2.34")],
    },
    Probe {
        case: "an IPv6 wildcard",
        name: "nx.six.wildttl.example.com",
        rr_type: "AAAA",
        answered: &[(
            "nx.six.wildttl.example.com",
            TYPE_AAAA,
            1_200,
            "2001:db8::1",
        )],
    },
    Probe {
        case: "a text wildcard",
        name: "nx.text.wildttl.example.com",
        rr_type: "TXT",
        answered: &[("nx.text.wildttl.example.com", TYPE_TXT, 450, "covered=yes")],
    },
    Probe {
        case: "a mail-exchange wildcard",
        name: "nx.mail.wildttl.example.com",
        rr_type: "MX",
        answered: &[(
            "nx.mail.wildttl.example.com",
            TYPE_MX,
            900,
            "10 inbound.wildttl.example.com",
        )],
    },
    Probe {
        case: "an address chased through a wildcard CNAME: the alias record \
               under the wildcard's TTL, the address under the TTL of the record \
               set it was read off",
        name: "nx.stands.wildttl.example.com",
        rr_type: "A",
        answered: &[
            ("nx.stands.wildttl.example.com", TYPE_CNAME, 150, STANDING),
            (STANDING, TYPE_A, STANDING_TTL, "192.0.2.20"),
        ],
    },
    Probe {
        case: "a name two wildcards cover, answered by the closest one's TTL",
        name: "nx.deep.wildttl.example.com",
        rr_type: "A",
        answered: &[(
            "nx.deep.wildttl.example.com",
            TYPE_A,
            CLOSER_TTL,
            "192.0.2.40",
        )],
    },
    Probe {
        case: "a deeper name under that closer wildcard",
        name: "nx.inner.deep.wildttl.example.com",
        rr_type: "A",
        answered: &[(
            "nx.inner.deep.wildttl.example.com",
            TYPE_A,
            CLOSER_TTL,
            "192.0.2.40",
        )],
    },
];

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

/// Write `rows` into the zone under `action` and assert each batch was accepted.
async fn write_rows(router: &MultiServiceRouter, zone_id: &str, action: &str, rows: &[RecordRow]) {
    for row in rows {
        let reply = call(
            router,
            "POST",
            &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
            &change_batch_body(&change_element(action, row), None),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "{action} of {} {}: expected 200, got {} with body {}",
            row.name, row.rr_type, reply.status, reply.body
        );
    }
}

/// The answer section a probe expects, as the exchange reports one.
fn expected(answered: &[Served]) -> Vec<(String, u16, i64, String)> {
    answered
        .iter()
        .map(|(name, code, ttl, value)| ((*name).to_string(), *code, *ttl, (*value).to_string()))
        .collect()
}

/// The zone of [`SEEDED`], its id, the hosts it is delegated to, and the engine
/// the register of its name servers lives on.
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
    write_rows(&router, &zone_id, "CREATE", SEEDED).await;
    (router, engine, zone_id, hosts)
}

/// The TTLs one exchange's answer records carry.
fn served_ttls(answered: &crate::served_record_ttl::Answered) -> Vec<i64> {
    answered
        .records
        .iter()
        .map(|(_name, _code, ttl, _value)| *ttl)
        .collect()
}

/// RULE: a wildcard-expanded answer carries the TTL stored on the WILDCARD
/// record set the answer was synthesised from — whatever TTL the client wrote on
/// it, however far below the wildcard's parent the covered name sits, and
/// whichever type the wildcard holds — with the owner name, and only the owner
/// name, rewritten to the queried name.
#[tokio::test]
async fn a_wildcard_expanded_answer_carries_the_wildcards_own_ttl() {
    let (_router, engine, _zone_id, hosts) = seeded_zone("wildcard-expanded-ttl").await;
    let plane = name_servers(&engine);
    for host in &hosts {
        for probe in PROBES {
            let case = format!("{} asked of {host}", probe.case);
            let answered = asked(&plane, &case, host, probe.name, asked_type(probe.rr_type));
            assert_eq!(
                answered.code,
                RCODE::NoError,
                "case {case:?}: a covered name exists, so the answer is NOERROR, got {answered:?}"
            );
            assert!(
                answered.authoritative,
                "case {case:?}: the zone's own name server answers with authority, \
                 got {answered:?}"
            );
            let want = expected(probe.answered);
            assert_eq!(
                answered.records, want,
                "case {case:?}: expected {want:?}, got {:?}",
                answered.records
            );
        }
    }
}

/// RULE: the served TTL is READ OFF the wildcard record set as it stands, so an
/// `UPSERT` that rewrites the wildcard's TTL changes the TTL every name that
/// wildcard covers is answered with — which no TTL of the server's own could do.
#[tokio::test]
async fn rewriting_the_wildcards_ttl_changes_what_every_covered_name_is_served() {
    let (router, engine, zone_id, hosts) = seeded_zone("wildcard-expanded-ttl-upsert").await;
    let plane = name_servers(&engine);
    let host = &hosts[0];

    // (case, the covered name asked about, how many answer records it carries)
    let covered: &[(&str, &str, usize)] = &[
        (
            "a name one label below the wildcard's parent",
            "nx-one.wildttl.example.com",
            2,
        ),
        (
            "a covered name two labels below it",
            "deeper.fixed.wildttl.example.com",
            2,
        ),
        (
            "a covered name three labels below it",
            "a.b.c.wildttl.example.com",
            2,
        ),
    ];

    for (case, name, records) in covered {
        let answered = asked(&plane, case, host, name, asked_type("A"));
        let served = served_ttls(&answered);
        assert_eq!(
            served,
            vec![TOP_TTL; *records],
            "case {case:?}: expected {TOP_TTL} before the rewrite, got {answered:?}"
        );
    }

    let rewritten = [RecordRow {
        name: "*.wildttl.example.com",
        rr_type: "A",
        ttl: REWRITTEN_TOP_TTL,
        values: &["192.0.2.10", "192.0.2.11"],
    }];
    write_rows(&router, &zone_id, "UPSERT", &rewritten).await;

    for (case, name, records) in covered {
        let answered = asked(&plane, case, host, name, asked_type("A"));
        let served = served_ttls(&answered);
        assert_eq!(
            served,
            vec![REWRITTEN_TOP_TTL; *records],
            "case {case:?}: expected {REWRITTEN_TOP_TTL} after the rewrite, got {answered:?}"
        );
    }

    // The record set that stands at a name of its OWN keeps its own TTL: the
    // rewrite above changed the wildcard, and nothing else.
    let standing = asked(
        &plane,
        "the name that stands at a record set of its own",
        host,
        STANDING,
        asked_type("A"),
    );
    assert_eq!(
        served_ttls(&standing),
        vec![STANDING_TTL],
        "the record set standing at {STANDING} keeps its own TTL, got {standing:?}"
    );
}
