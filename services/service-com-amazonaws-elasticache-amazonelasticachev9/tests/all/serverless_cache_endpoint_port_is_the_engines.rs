// SPDX-License-Identifier: CC0-1.0

//! WHERE the port a serverless cache's ENGINE listens on is the rule, now that it is not the
//! port the control plane publishes: it is the port the SECURITY GROUP rules guarding each role
//! are read against, and the `Port` published beside the DNS name of a cache this emulator serves
//! no wire for.
//!
//! RULE: a cache placed in a VPC of the account is reached through an interface its security
//! groups govern, and the port those inbound rules are read against is the port the cache ENGINE
//! accepts connections on for the role — a property of the engine, not of the account, the cache's
//! name or the process serving it, so it is the same number on every boot
//! (`state::serverless_endpoint_ports`: Valkey and Redis OSS serve writes on the engine's client
//! port and reads on the port directly above it; Memcached serves its one client port for both
//! roles). A connection no rule naming that port admits is DROPPED; the port of the socket this
//! emulator happens to serve the cache on is not what a client's rule names, and is not what
//! admission is decided by.
//!
//! What the control plane PUBLISHES is a different question, and its answer is the pair a
//! connection is accepted at — the host and the port of the socket serving that role, which the
//! core assigns, so it differs per boot ([`crate::serverless_cache_endpoint_answers_a_host_socket`]
//! dials it). Only a cache this emulator serves no wire for publishes the engine's port, beside
//! the name ElastiCache's own zone would give it, because no client of this machine opens a
//! connection to that name either way.
//!
//! The rows span what the rule generalises over: the ENGINE the cache runs (both spellings of the
//! engine this emulator serves a RESP data plane for, and one it serves no wire for at all, whose
//! two roles share one port), the ROLE the rule guards (the writer's and the reader's), and the
//! BOOT the cache is created on — two emulators, each with its own listeners, which is what a
//! client that wrote a security group rule for one run and reused it on the next has.
//!
//! Every assertion drives the control plane over the wire through the production router; the clock
//! is driven rather than waited on, and each data-plane session is opened over an ordinary socket
//! of this machine at the exact published pair.

use std::collections::{BTreeMap, BTreeSet};

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_pairs};
use crate::cache_data_plane::{command, endpoint_of, open_tls, Resp};
use crate::harness::{params, poll_until, settle_pending_changes, Emulator, Reply, REGION};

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
    /// The port that engine listens on for WRITES.
    writer_port: i32,
    /// The port that engine serves READS on.
    reader_port: i32,
    /// Whether this emulator serves that engine's wire: a Valkey / Redis OSS cache is served a
    /// RESP data plane of its own, and a Memcached cache — whose clients speak another protocol —
    /// is served none.
    served: bool,
}

/// Every engine a serverless cache runs on, with the ports that engine listens on.
const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "valkey",
        engine: "valkey",
        writer_port: 6379,
        reader_port: 6380,
        served: true,
    },
    EngineRow {
        // The same pair under the other spelling of the engine that serves it.
        case: "redis OSS",
        engine: "redis",
        writer_port: 6379,
        reader_port: 6380,
        served: true,
    },
    EngineRow {
        case: "memcached",
        engine: "memcached",
        writer_port: 11211,
        reader_port: 11211,
        served: false,
    },
];

/// Create the serverless cache `name` on `row`'s engine, in the account's own subnets and guarded
/// by `security_group`, and answer the create's own reply.
async fn create(
    emulator: &Emulator,
    row: &EngineRow,
    name: &str,
    security_group: &str,
    subnets: &[String],
) -> Reply {
    let mut pairs = params(&[("ServerlessCacheName", name), ("Engine", row.engine)]);
    pairs.extend(subnet_pairs("SubnetId", subnets));
    pairs.push((
        "SecurityGroupIds.SecurityGroupId.1".to_string(),
        security_group.to_string(),
    ));
    let created = emulator.call("CreateServerlessCache", &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateServerlessCache must answer 200, got {} {}",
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
fn both_endpoints(reply: &Reply, case: &str) -> ((String, String), (String, String)) {
    (
        endpoint_of(reply, "Endpoint/Address", "Endpoint/Port", case),
        endpoint_of(reply, "ReaderEndpoint/Address", "ReaderEndpoint/Port", case),
    )
}

/// The ports ONE boot answered for an engine: the boot's name and the pair.
type BootPorts<T> = (&'static str, (T, T));
/// What every boot answered for each engine row, keyed by the row's case.
type PerBoot<T> = BTreeMap<&'static str, Vec<BootPorts<T>>>;

#[tokio::test]
async fn the_engine_ports_a_serverless_cache_is_guarded_by_are_the_same_on_every_boot() {
    // Two boots of the emulator: each builds its own engine, so each binds its own listeners on
    // its own ports — the difference between one run and the next for a client that wrote a
    // security group rule once.
    let boots = [
        ("the first boot", Emulator::new()),
        ("the second boot", Emulator::new()),
    ];
    // What each boot answered for the engine's ports, and what each boot published, so the two
    // can be compared.
    let mut guarded: PerBoot<i32> = BTreeMap::new();
    let mut published: PerBoot<String> = BTreeMap::new();
    for (boot, emulator) in &boots {
        let subnets = account_subnet_ids(emulator).await;
        for row in ENGINES {
            // The ports the cache's ENGINE listens on, as the service answers the question a
            // client's security group rule is written from.
            let ports = state::serverless_endpoint_ports(row.engine);
            assert_eq!(
                ports,
                (row.writer_port, row.reader_port),
                "case {:?} ({boot}): the {} engine listens on {}/{} for the two roles of a \
                 serverless cache, got {ports:?}",
                row.case,
                row.engine,
                row.writer_port,
                row.reader_port
            );
            guarded.entry(row.case).or_default().push((boot, ports));

            // The rule a client writes so the clients of this cache may open a connection to it
            // at all: one per port the engine accepts connections on, and nothing naming the
            // port of the socket this emulator serves the cache on.
            let security_group = emulator
                .security_group_named(&format!("engine-ports-{}-{boot}", row.engine))
                .await;
            for port in BTreeSet::from([ports.0, ports.1]) {
                emulator
                    .authorize_tcp_ingress_from_anywhere(&security_group, port)
                    .await;
            }
            let name = format!("engine-port-{}", row.engine);
            create(emulator, row, &name, &security_group, &subnets[..2]).await;
            settle_pending_changes(emulator);
            let described = available(emulator, row.case, &name).await;
            let (writer, reader) = both_endpoints(&described, row.case);
            published
                .entry(row.case)
                .or_default()
                .push((boot, (writer.1.clone(), reader.1.clone())));

            if !row.served {
                continue;
            }
            // A connection to the published pair is ADMITTED, because a rule naming the engine's
            // port for that role admits it: the dial is the assertion, and it is the engine's
            // port — not the socket's, which no rule here names — that admission was decided by.
            for (what, (address, port)) in
                [("the writer endpoint", &writer), ("the reader endpoint", &reader)]
            {
                let mut session = open_tls(
                    &format!("{:?} ({boot}): {what}", row.case),
                    address,
                    port,
                )
                .await;
                let answered = command(row.case, &mut session, &["PING"]).await;
                assert_eq!(
                    answered,
                    Resp::Status("PONG".to_string()),
                    "case {:?} ({boot}): {what}, {address}:{port}, must be admitted by a rule \
                     naming the engine's port and answer PING, got {answered:?}",
                    row.case
                );
            }
        }
    }

    for row in ENGINES {
        // The ports a rule names are the ENGINE's, so both boots answered the same pair: no value
        // of one run's leaks into them.
        let reads = guarded
            .get(row.case)
            .unwrap_or_else(|| panic!("case {:?}: both boots must have been read", row.case));
        for (boot, ports) in reads {
            assert_eq!(
                *ports,
                (row.writer_port, row.reader_port),
                "case {:?} ({boot}): the ports a rule guarding this cache names must be the \
                 engine's pair, got {ports:?}",
                row.case
            );
        }
        // What was PUBLISHED, by contrast, is the pair the socket serving each role answers at,
        // which the core assigns per boot: an unserved cache keeps the engine's ports beside its
        // DNS name, and a served one publishes ports neither equal to the engine's nor the same
        // on the next boot.
        let publications = published
            .get(row.case)
            .unwrap_or_else(|| panic!("case {:?}: both boots must have published", row.case));
        let engines_pair = (
            row.writer_port.to_string(),
            row.reader_port.to_string(),
        );
        for (boot, ports) in publications {
            match row.served {
                false => assert_eq!(
                    ports, &engines_pair,
                    "case {:?} ({boot}): a cache this emulator serves no wire for must publish \
                     the engine's ports, got {ports:?}",
                    row.case
                ),
                // A served cache's pair is its SOCKETS': the ports the core assigned the two
                // listeners serving its roles, which are neither the engine's figures — no socket
                // of this process is bound on those — nor one another's.
                true => {
                    assert_ne!(
                        ports, &engines_pair,
                        "case {:?} ({boot}): a served cache must publish the ports of the sockets \
                         serving its roles, not the engine's pair {engines_pair:?}",
                        row.case
                    );
                    assert_ne!(
                        ports.0, ports.1,
                        "case {:?} ({boot}): each role must publish the port of its own socket, \
                         got {ports:?}",
                        row.case
                    );
                }
            }
        }
        // And across the two boots: an unserved cache publishes the engine's pair on both, while a
        // served one publishes the ports THAT boot's listeners were assigned — each boot binds its
        // own, so a client that captured a served pair on one run does not find it on the next.
        if let [(first_boot, first), (second_boot, second)] = &publications[..] {
            match row.served {
                false => assert_eq!(
                    first, second,
                    "case {:?}: the engine's ports must be the same on {first_boot} and \
                     {second_boot}, got {first:?} and {second:?}",
                    row.case
                ),
                true => assert!(
                    first.0 != second.0 && first.1 != second.1,
                    "case {:?}: a served cache's published ports are its sockets', so \
                     {first_boot} and {second_boot} must publish different ones, got {first:?} \
                     and {second:?}",
                    row.case
                ),
            }
        } else {
            panic!(
                "case {:?}: exactly the two boots must have published, got {publications:?}",
                row.case
            );
        }
    }
}
