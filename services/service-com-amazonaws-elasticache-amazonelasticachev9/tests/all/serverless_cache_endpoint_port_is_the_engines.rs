// SPDX-License-Identifier: CC0-1.0

//! That the `Port` each endpoint of a serverless cache publishes is the port that cache's ENGINE
//! listens on for the endpoint's role — the same number on every boot of this emulator — and that
//! the endpoints are still told apart and still answer with the port no longer telling them
//! apart.
//!
//! RULE: `Endpoint$Port` is "the port number that the cache engine is listening on", so the port a
//! serverless cache publishes for a role is a property of the ENGINE behind it — not of the
//! account, the cache's name, the process serving it or the run — and is therefore the same on
//! every boot, while the ADDRESS beside it is what differs per environment, per cache and per
//! role. Valkey and Redis OSS serve writes on the engine's client port and reads on the port
//! directly above it; Memcached serves its one client port for both roles.
//!
//! The rows span what the rule generalises over: the ENGINE the cache runs (both spellings of the
//! engine this emulator serves a RESP data plane for, and one it serves no wire for at all,
//! whose two roles share one port), whether the create names a `MajorEngineVersion`, the ROLE the
//! endpoint is published for, the OPERATION it is read from (the create's own answer and a
//! `DescribeServerlessCaches` poll) and the BOOT it is read on — two emulators, each with its own
//! listeners, which is what a client that captured an endpoint on one run and dials it on the
//! next has. The recorded case — an available Valkey cache publishing 6379 for writes and 6380
//! for reads — is one row of it.
//!
//! The second test is what the ADDRESS then has to carry: with one engine port per role, two
//! caches of the account and the two roles of one cache are told apart by their addresses alone,
//! so each published pair is still unique and still a pair this cache's own engine answers at —
//! dialled exactly as published, from inside the VPC the cache's endpoint is reached from, which
//! for this emulator is the code it runs there.
//!
//! Every assertion drives the control plane over the wire through the production router; the
//! clock is driven rather than waited on, and each data-plane session is opened at the exact
//! published authority.

use std::collections::{BTreeMap, BTreeSet};

use crate::cache_data_plane::{command, endpoint_of, open_tls_in_vpc, Resp};
use crate::harness::{params, poll_until, settle_pending_changes, Emulator, Reply, REGION};

/// One published endpoint, as a client reads it out of a reply: `(address, port)`.
type Endpoint = (String, String);
/// The two endpoints one reply publishes: the writer's and the reader's.
type BothEndpoints = (Endpoint, Endpoint);
/// The two PORTS one reply published: the writer's and the reader's.
type PortPair = (String, String);
/// What ONE boot published for one row: the boot's name and its two ports.
type BootPorts = (&'static str, PortPair);

/// One engine row: the engine a cache is created on, and the ports that engine listens on for the
/// two roles a serverless cache publishes.
///
/// The ports are written down here rather than read off the service, so the suite states the
/// requirement instead of repeating whatever the code computes. Source: the engines' own client
/// ports (Valkey / Redis OSS 6379, Memcached 11211 — `state::default_port`), with the read-only
/// role of a Valkey / Redis OSS serverless cache answering on the port directly above the one its
/// writes go to.
#[derive(Debug, Clone, Copy)]
struct EngineRow {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The `Engine` the create sends, in the spelling the client wrote.
    engine: &'static str,
    /// The `MajorEngineVersion` the create sends beside it, or `None` for a create that names
    /// none and takes the engine's own default.
    major_version: Option<&'static str>,
    /// The port that engine listens on for WRITES, which `Endpoint$Port` reports.
    writer_port: &'static str,
    /// The port that engine serves READS on, which `ReaderEndpoint$Port` reports.
    reader_port: &'static str,
    /// Whether this emulator serves that engine's wire: a Valkey / Redis OSS cache is served a
    /// RESP data plane of its own, and a Memcached cache — whose clients speak another protocol —
    /// is served none.
    served: bool,
}

/// Every engine a serverless cache runs on, with the ports that engine listens on.
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "valkey 9",
        engine: "valkey",
        major_version: Some("9"),
        writer_port: "6379",
        reader_port: "6380",
        served: true,
    },
    EngineRow {
        // The same pair under the other spelling of the engine that serves it, created without a
        // version of its own.
        case: "redis OSS on its default version",
        engine: "redis",
        major_version: None,
        writer_port: "6379",
        reader_port: "6380",
        served: true,
    },
    EngineRow {
        case: "memcached",
        engine: "memcached",
        major_version: None,
        writer_port: "11211",
        reader_port: "11211",
        served: false,
    },
];

/// Create the serverless cache `name` on `row`'s engine and answer the create's own reply.
async fn create(emulator: &Emulator, row: &EngineRow, name: &str) -> Reply {
    let mut pairs = params(&[("ServerlessCacheName", name), ("Engine", row.engine)]);
    if let Some(version) = row.major_version {
        pairs.extend(params(&[("MajorEngineVersion", version)]));
    }
    let created = emulator.call("CreateServerlessCache", &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {}: CreateServerlessCache must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    created
}

/// Read the cache `name` back until it reports itself `available`, as a client's own convergence
/// loop does.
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
fn both_endpoints(reply: &Reply, case: &str) -> BothEndpoints {
    (
        endpoint_of(reply, "Endpoint/Address", "Endpoint/Port", case),
        endpoint_of(reply, "ReaderEndpoint/Address", "ReaderEndpoint/Port", case),
    )
}

/// Assert both endpoints `reply` publishes carry the ports `row`'s engine listens on, and answer
/// the two pairs.
fn assert_engine_ports(row: &EngineRow, where_from: &str, reply: &Reply) -> BothEndpoints {
    let case = row.case;
    let (writer, reader) = both_endpoints(reply, case);
    for (what, (address, port), expected) in [
        ("the writer endpoint", &writer, row.writer_port),
        ("the reader endpoint", &reader, row.reader_port),
    ] {
        assert_eq!(
            port, expected,
            "case {case:?} ({where_from}): {what} must carry the port the {} engine listens on \
             for its role ({expected}), got {port} at {address}",
            row.engine
        );
        assert!(
            !address.is_empty(),
            "case {case:?} ({where_from}): {what} must publish an address beside its port, got \
             {address:?}"
        );
    }
    (writer, reader)
}

#[tokio::test]
async fn every_serverless_cache_publishes_its_engines_ports_on_every_boot() {
    // Two boots of the emulator: each builds its own engine, so each binds its own listeners on
    // its own ports — the difference between one run and the next for a client that captured an
    // endpoint.
    let boots = [("the first boot", Emulator::new()), ("the second boot", Emulator::new())];
    // What each boot published for each row, so the two can be compared member by member.
    let mut published: BTreeMap<&str, Vec<BootPorts>> = BTreeMap::new();
    for (boot, emulator) in &boots {
        for row in ENGINES {
            let name = format!("engine-port-{}", row.engine);
            // The create's OWN answer already publishes both pairs, while the cache is creating.
            let created = create(emulator, row, &name).await;
            assert_engine_ports(row, &format!("the create's own answer, {boot}"), &created);

            // And so does the poll past the change the clock owes the cache.
            settle_pending_changes(emulator);
            let described = available(emulator, row.case, &name).await;
            let (writer, reader) =
                assert_engine_ports(row, &format!("the poll, {boot}"), &described);
            published
                .entry(row.case)
                .or_default()
                .push((boot, (writer.1, reader.1)));
        }
    }

    // The ports are the ENGINE's, so the two boots published the same pair for each row — no
    // value of this run's leaks into them.
    for row in ENGINES {
        let reads = published
            .get(row.case)
            .unwrap_or_else(|| panic!("case {:?}: both boots must have been read", row.case));
        let expected = (row.writer_port.to_string(), row.reader_port.to_string());
        for (boot, ports) in reads {
            assert_eq!(
                ports, &expected,
                "case {:?} ({boot}): the published ports must be the engine's pair {expected:?}, \
                 got {ports:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn the_two_roles_and_two_caches_are_told_apart_by_their_addresses_and_answer_there() {
    let emulator = Emulator::new();
    // Two caches per row, so what the suite sees is what an account with more than one cache
    // sees: the pairs are the engine's ports at addresses of their own.
    let mut named: Vec<(&EngineRow, String)> = Vec::new();
    for row in ENGINES {
        for which in ["first", "second"] {
            let name = format!("told-apart-{}-{which}", row.engine);
            create(&emulator, row, &name).await;
            named.push((row, name));
        }
    }
    settle_pending_changes(&emulator);

    // Every pair, and every ADDRESS, the account's caches published: with one port per role, the
    // address is what makes an endpoint this cache's own.
    let mut pairs: BTreeSet<Endpoint> = BTreeSet::new();
    let mut addresses: BTreeSet<String> = BTreeSet::new();
    for (row, name) in &named {
        let described = available(&emulator, row.case, name).await;
        let (writer, reader) = assert_engine_ports(row, "the poll", &described);
        for (what, endpoint) in [("the writer endpoint", &writer), ("the reader endpoint", &reader)]
        {
            assert!(
                pairs.insert(endpoint.clone()),
                "case {:?}: {what} of {name}, {}:{}, is already published by another endpoint of \
                 the account",
                row.case,
                endpoint.0,
                endpoint.1
            );
            assert!(
                addresses.insert(endpoint.0.clone()),
                "case {:?}: {what} of {name} must be published at an address of its own, got \
                 {} again",
                row.case,
                endpoint.0
            );
        }

        // The served rows are then dialled exactly as published: a serverless cache is reached
        // through a VPC endpoint in the account's own subnets, so the session is opened the way
        // the code this emulator runs inside that VPC opens one, and what answers there is THIS
        // cache's own keyspace — the writer takes the write, the reader answers it and takes
        // none, and no other cache of the account holds the key.
        if !row.served {
            continue;
        }
        let key = format!("{name}:key");
        let mut writer_session =
            open_tls_in_vpc(&emulator, row.case, &writer.0, &writer.1).await;
        assert_eq!(
            command(row.case, &mut writer_session, &["SET", &key, name]).await,
            Resp::Status("OK".to_string()),
            "case {:?}: the writer endpoint {}:{} must take a write",
            row.case,
            writer.0,
            writer.1
        );
        let mut reader_session = open_tls_in_vpc(&emulator, row.case, &reader.0, &reader.1).await;
        assert_eq!(
            command(row.case, &mut reader_session, &["GET", &key]).await,
            Resp::Bulk(name.clone()),
            "case {:?}: the reader endpoint {}:{} must answer what the writer wrote",
            row.case,
            reader.0,
            reader.1
        );
        let refused = command(row.case, &mut reader_session, &["SET", &key, "at-the-reader"]).await;
        assert_eq!(
            refused.error_code(),
            Some("READONLY"),
            "case {:?}: a write on the reader endpoint must be refused READONLY, got {refused:?}",
            row.case
        );
    }

    // The keys each served cache holds are its own: a key written at one cache's writer endpoint
    // is not in another cache's keyspace, which is what makes two published pairs two caches.
    let served: Vec<&(&EngineRow, String)> = named.iter().filter(|(row, _)| row.served).collect();
    for (row, name) in &served {
        let described = available(&emulator, row.case, name).await;
        let ((address, port), _) = both_endpoints(&described, row.case);
        let mut session = open_tls_in_vpc(&emulator, row.case, &address, &port).await;
        for (other_row, other_name) in &served {
            let key = format!("{other_name}:key");
            let answered = command(row.case, &mut session, &["GET", &key]).await;
            let expected = match other_name == name {
                true => Resp::Bulk((*name).clone()),
                false => Resp::Nil,
            };
            assert_eq!(
                answered, expected,
                "case {:?}: {address}:{port} must answer {expected:?} for the key written at \
                 {other_name} ({}), got {answered:?}",
                row.case, other_row.case
            );
        }
    }
}
