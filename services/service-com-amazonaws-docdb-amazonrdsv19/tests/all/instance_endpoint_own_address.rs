// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS an Amazon DocumentDB INSTANCE publishes for its connection endpoint:
//! `DBInstance$Endpoint`, whose `Address` is "the DNS address of the instance" and whose
//! `Port` is "the port that the database engine is listening on"
//! (`smithy_query(query="shape",shape="Endpoint")`), under the structure's own rule —
//! "Client programs must specify a valid endpoint to access these Amazon DocumentDB
//! resources."
//!
//! THE RULE: an endpoint a service advertises is an address the service ANSWERS on, so the
//! `Endpoint` every `DBInstance`-returning operation publishes names one of THIS emulator's
//! own hosts — the host the core bound that instance's listener on — and the pair a client
//! composes from `Address` and `Port` is an address this emulator serves the engine's wire
//! at. A name in Amazon DocumentDB's public DNS namespace is never published for an instance
//! this emulator serves: it resolves to nothing on the machine the emulator runs on, so a
//! client that did what the model documents — read the endpoint and connect — would fail to
//! resolve it. Each member of a cluster is reached at an endpoint OF ITS OWN, because each
//! member is its own listener.
//!
//! The tables below span what the rule generalises over: the port the cluster was created
//! with (the engine's default, one the create asked for), whether the endpoint is encrypted
//! (the cluster's `tls` parameter), whether the cluster authenticates a master user, how many
//! members the cluster has, which role a member holds (the writer, a replica), which inputs
//! the member's own create carried (an Availability Zone, a promotion tier, a CA certificate
//! identifier — none of which the endpoint follows), and WHICH operation the endpoint is read
//! back through: the create that mints the instance, the describe a discovering client polls,
//! the unfiltered describe that lists every instance, and the delete that reports the
//! instance one last time. The recorded case — one instance of a cluster created with neither
//! a port nor a parameter group, read back through `CreateDBInstance` and
//! `DescribeDBInstances` — is one row of it.
//!
//! Reachability is asserted through the register of the planes this emulator serves in
//! process (`service_common::dialable_data_planes`), which is where a client that reads an
//! instance endpoint out of the control plane and dials it — the code of a function attached
//! to the cluster's virtual private cloud, the vantage point a DocumentDB endpoint is
//! reachable from — opens its connection. Nothing here reaches into the service's state: every
//! value asserted on is read off the wire.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use ::bson::doc;
use ::service_common::data_plane_addressing::host_port_authority;
use ::service_common::dialable_data_planes::DialablePlanes;

use crate::cluster_lifecycle::{
    text, texts, ClusterUnderTest, Docdb, SERVED_BY, SERVICE_DNS_SUFFIX,
};
use crate::instance_data_plane::{ok, Session};

/// `DBInstanceStatus` an instance reaches once the clock owes it no transition.
const AVAILABLE: &str = "available";

/// The master user a cluster under test is created with, where its row has one.
const MASTER_USERNAME: &str = "endpointadmin";

/// Its password, which only this test and the credential derived from it ever see.
const MASTER_PASSWORD: &str = "a-Secret-31";

/// How long a poll for a settled status keeps looking before giving up. Generous on purpose:
/// the test waits for the CONDITION, and a loaded host may take far longer than the window the
/// service owes the transition in.
const SETTLED_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// One row of the table: a cluster to create, and the members to give it.
struct Row {
    /// What a failing assertion names.
    case: &'static str,
    /// The cluster's identifier; its members are named after it.
    cluster: &'static str,
    /// `Port`, where the create names one; `None` takes the engine's default.
    port: Option<&'static str>,
    /// Whether the create carries a master user.
    master_user: bool,
    /// Whether the cluster's parameter group turns `tls` off, which serves its endpoints in
    /// the clear instead of TLS-from-the-first-byte.
    plaintext: bool,
    /// How many member instances the cluster is given: the first is its writer, the rest are
    /// replicas.
    members: usize,
}

/// The endpoint one response publishes for an instance: the pair a client dials.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Published {
    address: String,
    port: String,
}

impl Published {
    /// The endpoint the ONE `DBInstance` in `xml` publishes.
    fn read(xml: &str) -> Self {
        Self {
            address: text(xml, "Address"),
            port: text(xml, "Port"),
        }
    }

    /// The authority a client composes from the two members it was handed.
    fn authority(&self) -> String {
        host_port_authority(&self.address, self.tcp_port())
    }

    /// The published port, as a TCP port.
    fn tcp_port(&self) -> u16 {
        self.port
            .parse()
            .unwrap_or_else(|_| panic!("a published port must be a TCP port, got {:?}", self.port))
    }
}

/// Create the cluster `row` describes with its members, and answer each member's identifier
/// beside the endpoint its own `CreateDBInstance` published.
async fn create(docdb: &Docdb, row: &Row) -> Vec<(String, Published)> {
    let cluster = ClusterUnderTest {
        case: row.case,
        identifier: row.cluster,
        port: row.port,
        master_user: row
            .master_user
            .then_some((MASTER_USERNAME, MASTER_PASSWORD)),
        plaintext: row.plaintext,
    };
    cluster.create(docdb).await;

    let mut minted = Vec::new();
    for member in 1..=row.members {
        let instance = cluster.member(member);
        // The inputs a member's own create may carry, varied per member: the endpoint follows
        // none of them, which is part of the rule under test.
        let zone = format!("{}c", crate::cluster_lifecycle::REGION);
        let tier = member.to_string();
        let extra: Vec<(&str, &str)> = match member % 2 {
            0 => vec![
                ("AvailabilityZone", zone.as_str()),
                ("PromotionTier", tier.as_str()),
                ("CACertificateIdentifier", "rds-ca-rsa4096-g1"),
            ],
            _ => Vec::new(),
        };
        let created = cluster.create_member(docdb, &instance, &extra).await;
        minted.push((instance, Published::read(&created)));
    }
    minted
}

/// `DescribeDBInstances` for one instance, polled until the clock owes it no transition — the
/// read path a discovering client takes after its create returned.
async fn settled(docdb: &Docdb, case: &str, instance: &str) -> String {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let described = docdb
            .ok(
                case,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", instance)],
            )
            .await;
        if text(&described, "DBInstanceStatus") == AVAILABLE {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance} must reach {AVAILABLE:?}, got {described}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// What this emulator serves at the authority a client composes from the published members, as
/// the register of in-process planes holds it.
fn served_at(docdb: &Docdb, endpoint: &Published) -> Option<String> {
    let planes = DialablePlanes::of(&**docdb.engine())
        .expect("the engine vends the register of served data planes");
    planes.served_by(&endpoint.authority())
}

/// Assert that `endpoint` names a host this emulator answers on — the whole rule, less the
/// register, which only an endpoint whose socket is still open can satisfy.
fn assert_own_host(case: &str, reader: &str, instance: &str, endpoint: &Published) {
    assert!(
        !endpoint.address.is_empty(),
        "case {case:?} ({reader}): {instance} must publish an Endpoint.Address, got none"
    );
    assert!(
        !endpoint.address.ends_with(SERVICE_DNS_SUFFIX),
        "case {case:?} ({reader}): {instance} must publish an address this emulator answers \
         on, not a name in Amazon DocumentDB's own DNS namespace, got {:?}",
        endpoint.address
    );
    // The core binds its listeners on this machine's loopback interface, so the address it
    // reports a listener dialable at is a loopback literal; an IPv6 one keeps its brackets.
    let host: IpAddr = endpoint
        .address
        .trim_matches(['[', ']'])
        .parse()
        .unwrap_or_else(|_| {
            panic!(
                "case {case:?} ({reader}): {instance} must publish the address its own listener \
                 is bound on, got {:?}",
                endpoint.address
            )
        });
    assert!(
        host.is_loopback(),
        "case {case:?} ({reader}): {instance} must publish one of this emulator's own hosts, \
         got {:?}",
        endpoint.address
    );
    assert!(
        endpoint.tcp_port() > 0,
        "case {case:?} ({reader}): {instance} must publish the port its engine listens on, got \
         {:?}",
        endpoint.port
    );
}

/// [`assert_own_host`] plus the register: the pair the control plane published is an address
/// this front door serves the instance at.
fn assert_served(docdb: &Docdb, case: &str, reader: &str, instance: &str, endpoint: &Published) {
    assert_own_host(case, reader, instance, endpoint);
    let served = served_at(docdb, endpoint);
    assert_eq!(
        served.as_deref(),
        Some(SERVED_BY),
        "case {case:?} ({reader}): the pair {} the control plane published for {instance} must \
         be an address this front door serves it at, got {served:?}",
        endpoint.authority()
    );
}

#[tokio::test]
async fn every_instance_publishes_an_endpoint_at_an_address_this_emulator_serves() {
    // RULE: the endpoint every `DBInstance`-returning operation publishes is one this emulator
    // answers the engine's wire at — over every input the rule generalises over, and through
    // every operation that reports an instance.
    let docdb = Docdb::new();
    let rows = [
        Row {
            case: "an instance of a cluster created with nothing but its engine",
            cluster: "plain-cluster",
            port: None,
            master_user: false,
            plaintext: false,
            members: 1,
        },
        Row {
            case: "two members of a cluster with a master user",
            cluster: "member-cluster",
            port: None,
            master_user: true,
            plaintext: false,
            members: 2,
        },
        Row {
            case: "a member of a cluster that asked for a port of its own",
            cluster: "ported-cluster",
            port: Some("28017"),
            master_user: true,
            plaintext: false,
            members: 1,
        },
        Row {
            case: "three members of a cluster served in the clear",
            cluster: "plaintext-cluster",
            port: Some("27117"),
            master_user: true,
            plaintext: true,
            members: 3,
        },
    ];
    for row in &rows {
        let minted = create(&docdb, row).await;
        let mut published = Vec::new();
        for (instance, created) in &minted {
            // The create that MINTS the instance publishes the endpoint too, so the rule is
            // asserted of it and not only of the read that follows.
            assert_served(&docdb, row.case, "CreateDBInstance", instance, created);

            let described = settled(&docdb, row.case, instance).await;
            let read_back = Published::read(&described);
            assert_served(&docdb, row.case, "DescribeDBInstances", instance, &read_back);
            assert_eq!(
                &read_back, created,
                "case {:?}: the endpoint {instance} publishes is the address its own listener \
                 answers on, so the describe must report what the create did, got {described}",
                row.case
            );

            // An endpoint does not move under a client that keeps what it was handed: a second
            // read reports the same pair.
            let again = Published::read(&settled(&docdb, row.case, instance).await);
            assert_eq!(
                again, read_back,
                "case {:?}: the endpoint published for {instance} must be stable across reads, \
                 got {again:?} then {read_back:?}",
                row.case
            );
            published.push((instance.clone(), read_back));
        }

        // The unfiltered list reports every instance at the same address its own describe does.
        let listed = docdb
            .ok(row.case, "DescribeDBInstances", &[])
            .await;
        let addresses = texts(&listed, "Address");
        for (instance, endpoint) in &published {
            assert!(
                addresses.contains(&endpoint.address),
                "case {:?}: the unfiltered DescribeDBInstances must report {instance} at \
                 {:?}, got {addresses:?}",
                row.case,
                endpoint.address
            );
        }

        // Each member is its own listener, so each is reached at an endpoint of its own: no two
        // members of one cluster publish the same pair.
        for (first, (one_instance, one)) in published.iter().enumerate() {
            for (other_instance, other) in published.iter().skip(first + 1) {
                assert_ne!(
                    one.authority(),
                    other.authority(),
                    "case {:?}: {one_instance} and {other_instance} are two members, so each \
                     must publish an endpoint of its own, got {} for both",
                    row.case,
                    one.authority()
                );
            }
        }
    }
}

#[tokio::test]
async fn the_published_instance_endpoint_answers_the_engine_s_own_wire() {
    // RULE: the published pair is not a string that merely looks like an address — it is one
    // this emulator answers the engine's own wire at, and what answers there is this member of
    // its cluster.
    let docdb = Docdb::new();
    let row = Row {
        case: "a handshake sent to the address the control plane published",
        cluster: "wire-cluster",
        port: Some("27317"),
        master_user: true,
        plaintext: true,
        members: 1,
    };
    let case = row.case;
    let minted = create(&docdb, &row).await;
    let (instance, _) = minted
        .first()
        .expect("the row gives the cluster one member");
    let endpoint = Published::read(&settled(&docdb, case, instance).await);
    assert_served(&docdb, case, "DescribeDBInstances", instance, &endpoint);

    let planes = DialablePlanes::of(&**docdb.engine())
        .expect("the engine vends the register of served data planes");
    let dialed = planes
        .dialable(&endpoint.address, endpoint.tcp_port())
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: nothing is served at the published pair {}",
                endpoint.authority()
            )
        });
    let connection = dialed.plane.dial(None).await.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: {} must accept a connection, got {error}",
            endpoint.authority()
        )
    });
    let mut session = Session::over(Box::new(connection));
    // The handshake a driver opens with, in the message form it sends before it knows what it
    // is talking to.
    let hello = session
        .legacy_command(case, "admin", doc! { "isMaster": 1_i32, "helloOk": true })
        .await;
    assert_eq!(
        ok(&hello),
        1.0,
        "case {case:?}: the published pair must answer the engine's handshake, got {hello:?}"
    );
    assert_eq!(
        hello.get_bool("isWritablePrimary").ok(),
        Some(true),
        "case {case:?}: the member answering is its cluster's writer, so it serves writes, got \
         {hello:?}"
    );
}

#[tokio::test]
async fn the_delete_report_names_the_address_the_instance_published() {
    // RULE: the last report of an instance names the address it published while it answered —
    // the removal report is a `DBInstance` like any other, so the rule holds of it too.
    let docdb = Docdb::new();
    let rows = [
        Row {
            case: "the only member of its cluster",
            cluster: "gone-cluster",
            port: None,
            master_user: true,
            plaintext: false,
            members: 1,
        },
        Row {
            case: "a replica of a cluster served in the clear",
            cluster: "gone-plaintext-cluster",
            port: Some("27417"),
            master_user: false,
            plaintext: true,
            members: 2,
        },
    ];
    for row in &rows {
        let minted = create(&docdb, row).await;
        let (instance, _) = minted
            .last()
            .expect("every row gives the cluster at least one member");
        let endpoint = Published::read(&settled(&docdb, row.case, instance).await);
        let deleted = docdb
            .ok(
                row.case,
                "DeleteDBInstance",
                &[("DBInstanceIdentifier", instance.as_str())],
            )
            .await;
        let reported = Published::read(&deleted);
        // The socket goes with the instance, so the register no longer holds the pair; what the
        // report must not do is name a host this emulator never answered on.
        assert_own_host(row.case, "DeleteDBInstance", instance, &reported);
        assert_eq!(
            reported, endpoint,
            "case {:?}: the delete must report the endpoint {instance} published, got \
             {reported:?} for {endpoint:?} in {deleted}",
            row.case
        );
    }
}
