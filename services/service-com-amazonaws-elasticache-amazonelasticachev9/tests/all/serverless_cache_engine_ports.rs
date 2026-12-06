// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINTS a serverless cache publishes, on every operation that reports one, and what
//! each of them carries.
//!
//! RULE: a published endpoint is an address a connection to the resource is ACCEPTED at, dialled
//! exactly as published (`Endpoint$Address` "the DNS hostname of the cache node", `Endpoint$Port`
//! "the port number that the cache engine is listening on"), so each endpoint of a cache this
//! emulator serves carries the host and the PORT of the socket serving that role — the port the
//! core assigned it, because a socket accepts a connection on the port it listens on and on no
//! other. Two sockets mean two pairs, so the two roles of one cache, and the endpoints of two
//! caches of the account, stay distinct and each one is reached at the endpoint published for it. A
//! cache this emulator serves no wire for keeps the name ElastiCache's own DNS zone would give it
//! and the port that engine's clients connect to (`state::serverless_endpoint_ports`: Valkey and
//! Redis OSS 6379 with reads on the port above it, Memcached 11211 for both roles), which is also
//! the port a client's security group rule guarding the role names
//! ([`crate::serverless_cache_endpoint_port_is_the_engines`]).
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
//! nothing answers at: one session is opened the way the code this emulator runs inside the
//! cache's VPC opens one ([`crate::cache_data_plane::open_tls_in_vpc`], which requires the exact
//! published authority to be the one this cache's own plane is held under), and a socket of this
//! machine reaches the same pair
//! ([`crate::serverless_cache_endpoint_answers_a_host_socket`]). Everything else goes over the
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
    /// RESP data plane of its own, so each of its roles is published at the pair the socket
    /// serving it answers at; Memcached clients speak another protocol, so such a cache is
    /// published at the name ElastiCache's own zone would carry, carrying the port that engine
    /// listens on.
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
        match row.served {
            // A served role is published at a pair this emulator ANSWERS at: the host one of its
            // sockets is dialable on and the port the core assigned that socket. The engine's own
            // port is not a port this process binds, so it is not what is published here — a pair
            // naming it would be a pair nothing accepts a connection at.
            true => assert_own_endpoint(
                case,
                &format!("{what} ({where_from})"),
                address,
                Some(port.as_str()),
            ),
            // A cache this emulator serves no wire for keeps the name ElastiCache's own zone
            // would carry and the port that engine's clients connect to.
            false => assert_eq!(
                port, engine_port,
                "case {case:?} ({where_from}): {what} of a cache this emulator serves no wire \
                 for must carry the port the {} engine listens on for its role ({engine_port}), \
                 got {port} at {address}",
                row.engine
            ),
        }
    }
    // Two endpoints, not one reported twice: each role is reached at a pair of its own, which for
    // a served cache is its own socket's and for an unserved one its own DNS name.
    assert_ne!(
        (writer.0.as_str(), writer.1.as_str()),
        (reader.0.as_str(), reader.1.as_str()),
        "case {case:?} ({where_from}): the reader endpoint must be an endpoint of its own, got \
         the writer's {}:{} twice",
        writer.0,
        writer.1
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
    // The ports the caches of ONE engine published: the engine's own pair for a cache this
    // emulator serves no wire for, whatever the cache is called, and a pair of its own — its
    // sockets' — for every cache it does serve.
    let mut ports_by_engine: Vec<(&EngineRow, (String, String))> = Vec::new();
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
        ports_by_engine.push((row, (writer.1.clone(), reader.1.clone())));
    }

    // What the ports of two caches of ONE engine say: an unserved cache publishes that engine's
    // pair, so the two caches carry the same ports and are told apart by their DNS names; a
    // served cache publishes the ports of its own sockets, so no two served roles of the account
    // carry the same port, which is what makes each published pair a different backend.
    let mut served_ports: BTreeSet<String> = BTreeSet::new();
    for (row, ports) in &ports_by_engine {
        match row.served {
            false => {
                let siblings = ports_by_engine
                    .iter()
                    .filter(|(other, _)| other.engine == row.engine);
                for (_, other) in siblings {
                    assert_eq!(
                        other, ports,
                        "case {:?}: every cache this emulator serves no wire for must publish \
                         that engine's ports, got {ports:?} and {other:?}",
                        row.case
                    );
                }
            }
            true => {
                for (what, port) in [
                    ("the writer endpoint", &ports.0),
                    ("the reader endpoint", &ports.1),
                ] {
                    assert!(
                        served_ports.insert(port.clone()),
                        "case {:?}: {what} must carry the port of its own socket, but {port} is \
                         already published by another served role of the account",
                        row.case
                    );
                }
            }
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
    // this emulator serves is published at the pairs the sockets it gains answer at, so the
    // endpoints follow the engine the cache runs rather than staying whatever its create
    // reported.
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
