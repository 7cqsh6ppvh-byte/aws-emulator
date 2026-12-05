// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINTS a serverless cache publishes, on every operation that reports one, and the port
//! its ENGINE listens on, which is the `Port` each of them carries.
//!
//! RULE: `Endpoint$Port` is "the port number that the cache engine is listening on", and the
//! engine behind a serverless cache listens on the ports that engine always serves
//! (`state::serverless_endpoint_ports`: Valkey / Redis OSS serve writes on 6379 and reads on the
//! port above it, Memcached serves 11211 for both). Those ports are a property of the ENGINE — not
//! of the account, the cache's name or the process serving it — so every endpoint of every
//! serverless cache publishes them, whether or not this emulator serves that engine's wire, and a
//! client that captured the pair on one boot reads the same port on the next. What differs per
//! cache and per role is the ADDRESS: the name ElastiCache's own DNS zone would give a cache this
//! emulator serves no wire for, and an address of the endpoint's own for a cache it does serve —
//! so the two endpoints of one cache, and the endpoints of two caches of the account, stay
//! distinct. The same engine port is what a client's security group rule guarding that role names
//! ([`crate::serverless_cache_iam_session_over_tls`]).
//!
//! The rows span what the rule generalises over: the ENGINE the cache runs (Valkey and Redis
//! OSS, which this emulator serves a RESP data plane for, and Memcached, which it serves
//! nothing for and which uses one client port for both roles), the ROLE the endpoint is
//! published for (writer and reader), the OPERATION the pair is read from
//! (`CreateServerlessCache`'s own answer, a `DescribeServerlessCaches` poll and
//! `ModifyServerlessCache`'s answer), and WHICH cache of the account publishes it (two caches of
//! one engine, which never publish one another's endpoint).
//!
//! The published pair of a served cache is then DIALLED, so neither endpoint is an address
//! nothing answers at: a serverless cache is reached through a VPC endpoint in the account's own
//! subnets, so one session is opened the way the code this emulator runs inside that VPC opens
//! one ([`crate::cache_data_plane::open_tls_in_vpc`], which requires the exact published
//! authority to be the one this cache's own plane is held under). Everything else goes over the
//! wire through the production router.

use std::collections::BTreeSet;

use crate::cache_data_plane::{command, endpoint_of, open_tls_in_vpc, Resp};
use crate::harness::{
    assert_own_endpoint, params, poll_until, settle_pending_changes, Emulator, Reply, REGION,
};

/// One engine row: the engine a cache is created on, and the two ports that engine listens on.
///
/// The ports are written down here rather than read off the service, so the suite states the
/// requirement instead of repeating whatever the code computes. Source: the engines' own client
/// ports (Valkey / Redis OSS 6379, Memcached 11211 — `state::default_port`), with the read-only
/// role of a Valkey / Redis OSS serverless cache answering on the port directly above the one
/// its writes go to.
#[derive(Debug, Clone, Copy)]
struct EngineRow {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The `Engine` the create sends, in the spelling the client wrote.
    engine: &'static str,
    /// The port that engine listens on for WRITES.
    writer_port: &'static str,
    /// The port that engine serves READS on.
    reader_port: &'static str,
    /// Whether this emulator serves the engine's wire. A Valkey / Redis OSS cache is served a
    /// RESP data plane of its own, so each of its roles is published at the socket serving it;
    /// Memcached clients speak another protocol, so such a cache is published at the name
    /// ElastiCache's own zone would carry, carrying the port that engine listens on.
    served: bool,
}

/// Every engine a serverless cache runs on, with the ports that engine listens on.
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "valkey",
        engine: "valkey",
        writer_port: "6379",
        reader_port: "6380",
        served: true,
    },
    EngineRow {
        // The same pair under the other spelling of the engine that serves it, which is also
        // the engine a create naming none runs.
        case: "redis OSS",
        engine: "redis",
        writer_port: "6379",
        reader_port: "6380",
        served: true,
    },
    EngineRow {
        case: "memcached",
        engine: "memcached",
        writer_port: "11211",
        reader_port: "11211",
        served: false,
    },
];

/// Create the serverless cache `name` on `row`'s engine and answer the create's own reply.
async fn create(emulator: &Emulator, row: &EngineRow, name: &str) -> Reply {
    let created = emulator
        .call(
            "CreateServerlessCache",
            &params(&[("ServerlessCacheName", name), ("Engine", row.engine)]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {}: CreateServerlessCache must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    created
}

/// Read the cache `name` back until it reports itself `available`, as a client's own
/// convergence loop does.
async fn available(emulator: &Emulator, case: &str, name: &str) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        "the serverless cache reaching available",
        "DescribeServerlessCaches",
        &params(&[("ServerlessCacheName", name)]),
        |reply| reply.text("Status") == Some("available"),
    )
    .await
}

/// The writer and the reader endpoint one reply publishes, as `(address, port)` pairs.
fn both_endpoints(reply: &Reply, case: &str) -> ((String, String), (String, String)) {
    (
        endpoint_of(reply, "Endpoint/Address", "Endpoint/Port", case),
        endpoint_of(reply, "ReaderEndpoint/Address", "ReaderEndpoint/Port", case),
    )
}

/// Assert both endpoints `reply` publishes are what `row` requires of them, and answer the two
/// pairs.
fn assert_published_pairs(
    row: &EngineRow,
    where_from: &str,
    reply: &Reply,
) -> ((String, String), (String, String)) {
    let case = row.case;
    let (writer, reader) = both_endpoints(reply, case);
    for (what, endpoint, engine_port) in [
        ("the writer endpoint", &writer, row.writer_port),
        ("the reader endpoint", &reader, row.reader_port),
    ] {
        let (address, port) = endpoint;
        // The PORT is the engine's, whichever role and whichever engine: it is the port the
        // cache engine is listening on, and this process never binds it.
        assert_eq!(
            port, engine_port,
            "case {case:?} ({where_from}): {what} must carry the port the {} engine listens \
             on for its role ({engine_port}), got {port} at {address}",
            row.engine
        );
        if row.served {
            // A served role is published at an address this emulator answers on.
            assert_own_endpoint(
                case,
                &format!("{what} ({where_from})"),
                address,
                Some(port.as_str()),
            );
        } else {
            assert!(
                !address.is_empty(),
                "case {case:?} ({where_from}): {what} must publish an address beside its port, \
                 got {address:?}"
            );
        }
    }
    // The relationship between the two roles of one cache: an engine that serves reads on a port
    // of its own answers them one port above the one its writes go to, and one that has no port
    // of its own for reads carries that one port twice.
    let (writer_number, reader_number) = (
        writer.1.parse::<i64>().unwrap_or_else(|error| {
            panic!("case {case:?} ({where_from}): the writer port must be a number: {error}")
        }),
        reader.1.parse::<i64>().unwrap_or_else(|error| {
            panic!("case {case:?} ({where_from}): the reader port must be a number: {error}")
        }),
    );
    let expected_offset = match row.writer_port == row.reader_port {
        true => 0,
        false => 1,
    };
    assert_eq!(
        reader_number - writer_number,
        expected_offset,
        "case {case:?} ({where_from}): the reader port must be {expected_offset} above the \
         writer port, got {writer_number} and {reader_number}"
    );
    (writer, reader)
}

#[tokio::test]
async fn every_serverless_cache_publishes_an_endpoint_of_its_own_per_role() {
    let emulator = Emulator::new();
    // Every cache of the table is created first, so the one wait below covers them all
    // rather than one wait per row; the clock owes each of them `available`.
    let mut named: Vec<(&EngineRow, String)> = Vec::new();
    for row in ENGINES {
        for which in ["first", "second"] {
            let name = format!("ports-{}-{which}", row.case.replace(' ', "-"));
            create(&emulator, row, &name).await;
            named.push((row, name));
        }
    }

    // What every cache of the account published, so two caches never pass by publishing one
    // another's endpoint.
    let mut endpoints: BTreeSet<(String, String)> = BTreeSet::new();
    // The ports the caches of ONE engine published, which must be the one pair whatever the
    // cache is called and whether or not this emulator serves its wire: a cache publishes the
    // engine's ports, not a socket's.
    let mut ports_by_engine: Vec<(&str, (String, String))> = Vec::new();
    settle_pending_changes(&emulator);
    for (row, name) in &named {
        let described = available(&emulator, row.case, name).await;
        let (writer, reader) = assert_published_pairs(row, "the poll", &described);

        // A read changes nothing a later reader sees: the second poll publishes the same pair.
        let again = available(&emulator, row.case, name).await;
        assert_eq!(
            both_endpoints(&again, row.case),
            (writer.clone(), reader.clone()),
            "case {:?}: a second poll must publish the endpoints the first did",
            row.case
        );

        for (what, endpoint) in [("the writer endpoint", &writer), ("the reader endpoint", &reader)]
        {
            assert!(
                endpoints.insert(endpoint.clone()),
                "case {:?}: {what} of {name}, {}:{}, is already published by another cache of \
                 the account",
                row.case,
                endpoint.0,
                endpoint.1
            );
        }
        ports_by_engine.push((row.engine, (writer.1.clone(), reader.1.clone())));
    }

    // The ports are the ENGINE's: every cache running one published the same pair, while the
    // endpoints above were all distinct — what tells two caches apart is the address.
    for (engine, ports) in &ports_by_engine {
        let others: Vec<&(String, String)> = ports_by_engine
            .iter()
            .filter(|(other, _)| other == engine)
            .map(|(_, ports)| ports)
            .collect();
        for other in others {
            assert_eq!(
                other, ports,
                "case {engine:?}: every cache of one engine must publish that engine's ports, \
                 got {ports:?} and {other:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_create_and_the_modify_publish_the_endpoints_the_cache_then_has() {
    let emulator = Emulator::new();
    // The create's OWN answer already publishes both pairs, while the cache is still creating.
    for row in ENGINES {
        let name = format!("created-{}", row.case.replace(' ', "-"));
        let created = create(&emulator, row, &name).await;
        assert_published_pairs(row, "the create's own answer", &created);
    }

    // "Modifies the engine listed in a serverless cache request": a cache moved onto an engine
    // this emulator serves is published at the address it gains and at the ports that engine
    // listens on, so the pair follows the engine the cache runs rather than staying whatever its
    // create reported.
    let memcached = &ENGINES[2];
    let valkey = &ENGINES[0];
    let moved = "moved-onto-another-engine";
    create(&emulator, memcached, moved).await;
    settle_pending_changes(&emulator);
    let before = available(&emulator, "memcached before the move", moved).await;
    let (writer_before, reader_before) =
        assert_published_pairs(memcached, "the poll before the move", &before);

    let modified = emulator
        .call(
            "ModifyServerlessCache",
            &params(&[
                ("ServerlessCacheName", moved),
                ("Engine", valkey.engine),
                ("MajorEngineVersion", "8"),
            ]),
        )
        .await;
    assert_eq!(
        modified.status, 200,
        "case {:?}: ModifyServerlessCache must answer 200, got {} {}",
        valkey.case, modified.status, modified.body
    );
    assert_eq!(
        modified.text("Engine"),
        Some(valkey.engine),
        "case {:?}: the modify must report the engine the cache was moved onto, got {}",
        valkey.case,
        modified.body
    );
    let (writer_after, reader_after) =
        assert_published_pairs(valkey, "the modify's own answer", &modified);
    for (what, before, after) in [
        ("the writer endpoint", &writer_before, &writer_after),
        ("the reader endpoint", &reader_before, &reader_after),
    ] {
        assert_ne!(
            before, after,
            "case {:?}: {what} must be the endpoint the cache gained on the engine it was moved \
             onto, not the pair it was published at before the move",
            valkey.case
        );
    }

    // And the read past it reports the same pair, because it is the stored one.
    settle_pending_changes(&emulator);
    let described = available(&emulator, valkey.case, moved).await;
    assert_eq!(
        both_endpoints(&described, valkey.case),
        (writer_after, reader_after),
        "case {:?}: the poll after the modify must publish what the modify did",
        valkey.case
    );
}

#[tokio::test]
async fn the_published_pair_is_an_address_each_role_answers_resp_at() {
    let emulator = Emulator::new();
    for row in ENGINES.iter().filter(|row| row.served) {
        let name = format!("dialled-{}", row.case.replace(' ', "-"));
        create(&emulator, row, &name).await;
        settle_pending_changes(&emulator);
        let described = available(&emulator, row.case, &name).await;
        let ((writer_address, writer_port), (reader_address, reader_port)) =
            assert_published_pairs(row, "the poll", &described);

        // The pair a client was handed is dialled exactly as published, and what answers
        // there is this cache's own RESP server: the writer takes the write and the reader
        // answers it, which is what makes each pair the endpoint of the role it was
        // published for.
        let key = format!("{name}:key");
        let mut writer = open_tls_in_vpc(&emulator, row.case, &writer_address, &writer_port).await;
        assert_eq!(
            command(row.case, &mut writer, &["SET", &key, "written-at-the-writer"]).await,
            Resp::Status("OK".to_string()),
            "case {:?}: the writer endpoint {writer_address}:{writer_port} must take a write",
            row.case
        );
        let mut reader = open_tls_in_vpc(&emulator, row.case, &reader_address, &reader_port).await;
        assert_eq!(
            command(row.case, &mut reader, &["GET", &key]).await,
            Resp::Bulk("written-at-the-writer".to_string()),
            "case {:?}: the reader endpoint {reader_address}:{reader_port} must answer what \
             the writer wrote",
            row.case
        );
        let refused = command(row.case, &mut reader, &["SET", &key, "written-at-the-reader"]).await;
        assert_eq!(
            refused.error_code(),
            Some("READONLY"),
            "case {:?}: a write on the reader endpoint must be refused READONLY, got {refused:?}",
            row.case
        );
    }
}
