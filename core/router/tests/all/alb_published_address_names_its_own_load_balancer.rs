// SPDX-License-Identifier: CC0-1.0

//! The address EACH Application Load Balancer of one emulator publishes, and the client that
//! dials exactly that value.
//!
//! RULE: **`LoadBalancer$DNSName` is "the public DNS name of the load balancer" — the ONE
//! address a client is handed for THAT load balancer, which the client then resolves and sends
//! its traffic to. So the value published is an address a client outside this process dials AS
//! IT STANDS, and it names that load balancer alone: two load balancers of one emulator publish
//! two different such values, each answering with the bytes of the service behind its OWN
//! listener, and a later `DescribeLoadBalancers` reports the very value the create answered.
//! Never a name no resolver on this machine answers, never a host AWS publishes its own
//! endpoints at, and never one host shared by every load balancer at once — which would leave
//! nothing in a request addressed there to say which load balancer its client was handed the
//! address for.**
//!
//! `LoadBalancer$Scheme` decides which clients may reach a load balancer in a real network
//! ("the nodes of an Internet-facing load balancer have public IP addresses … the nodes of an
//! internal load balancer have only private IP addresses"), and neither scheme changes what a
//! published value has to BE: every client of this emulator — a function, an instance, a client
//! on this machine — reaches a load balancer at the one address this emulator serves it on.
//!
//! What is this suite's own, beside the suites that pin the published value's FORM
//! (the ELBv2 crate's `tests/all/load_balancer_dns_name_form.rs`) and that a client dialling one
//! load balancer's address is served its task's bytes
//! ([`crate::alb_published_address_reaches_its_ecs_task`]): TWO load balancers are stood up at
//! once, each in front of a service of its own, so a value that named the EMULATOR rather than the
//! load balancer would answer the other row's bytes and fail the row — which is the half of the
//! rule a single-load-balancer suite cannot see.
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: Amazon EC2
//! owns the network and the security-group rule that lets a check and a request arrive, Amazon
//! ECS runs the container that serves the bytes at its task's own address, and Elastic Load
//! Balancing v2 publishes the address, holds the registration and answers the client. Everything
//! is driven through the real operations over ONE shared engine, through the fixtures the suite
//! that owns this topology already keeps
//! ([`crate::ecs_alb_serves_its_awsvpc_tasks_container`]), so this suite holds no second copy of
//! the network, the revision or the service.
//!
//! The rows differ along what the rule generalises over: the `Scheme` the load balancer carries
//! (both values `LoadBalancerSchemeEnum` names), the port its container serves on — which is its
//! target group's own traffic port — and the bytes its service serves.
//!
//! Every clock-owed move (the task's start, the registration it owes, the health the checks
//! determine) is POLLED for until it holds, never slept for, and each deadline is generous: a row
//! asserts that the move HAPPENS, not how fast this host runs.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The ONE element reader this test crate keeps for awsQuery suites (`all/query_wire.rs`:
// "Nothing new should write another one — call this module").
use crate::query_wire::{element, opt_element};
// The topology this suite measures is the sibling suite's, whose own header invites a suite
// standing it up for another rule to call these rather than keeping a second copy of them —
// including `dialled`, the ONE hand-written raw HTTP/1.1 exchange on a published address, which
// carries the published authority as the request's `Host` and opens the connection on the port
// that authority names.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    create_service, dialled, ecs_ok, elbv2, emulator, healthy_target, register_revision,
    seed_network, Network, CLUSTER,
};

/// The status a client is answered with by the address a load balancer published, once the
/// service behind its listener holds a healthy registration.
const OK: u16 = 200;

/// The address range the suite's own network is laid out in, which is the range a task's own
/// address falls in — the fixture's `VPC_CIDR` is `10.90.0.0/16`.
const VPC_PREFIX: &str = "10.90.";

/// The cadence every row's target group checks its registrations at: a verdict takes a run of
/// checks one interval apart, so the rows ask for the shortest interval the member admits ("the
/// range is 5-300") and the health a row waits for arrives well inside the fixture's own poll
/// deadline.
///
/// The same value the suite that owns this topology creates its groups with
/// (`ecs_alb_serves_its_awsvpc_tasks_container`'s own `HEALTH_CHECK_INTERVAL_SECONDS`, which is
/// private to it), so a row does not depend on whatever cadence a group that configures none is
/// checked at.
const HEALTH_CHECK_INTERVAL_SECONDS: &str = "5";

/// One row: a service of its own, behind a load balancer of its own.
struct Row {
    case: &'static str,
    /// The names this row's own resources take.
    family: &'static str,
    group_name: &'static str,
    load_balancer_name: &'static str,
    service_name: &'static str,
    /// The `Scheme` the row's load balancer is created with.
    scheme: &'static str,
    /// The port the row's container serves on, which is the `containerPort` its revision
    /// declares, the port its binding names and its target group's own.
    port: i64,
    /// The bytes the row's own container writes and serves, which is what the address that row's
    /// load balancer published must answer with.
    marker: &'static str,
}

/// The container command that writes `marker` into a directory of its own and serves that
/// directory on `port` with the interpreter's own HTTP server module.
///
/// The fixture's own `serving_command` runs the base image's server, which listens on the port
/// that image's configuration carries; a row that varies the PORT names it, so the command is
/// built with it here.
fn serving_command_on(marker: &str, port: i64) -> Vec<String> {
    vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        format!(
            "mkdir -p /srv/app && echo {marker} > /srv/app/index.html && python3 -m http.server \
             {port} --directory /srv/app"
        ),
    ]
}

const ROWS: [Row; 2] = [
    Row {
        case: "an internet-facing load balancer in front of a service on port 80",
        family: "publishedpublic",
        group_name: "published-public",
        load_balancer_name: "published-public-lb",
        service_name: "publishedpublic",
        scheme: "internet-facing",
        port: 80,
        marker: "PUBLISHED-ADDRESS-PUBLIC",
    },
    Row {
        case: "an internal load balancer in front of a service on port 8080",
        family: "publishedprivate",
        group_name: "published-private",
        load_balancer_name: "published-private-lb",
        service_name: "publishedprivate",
        scheme: "internal",
        port: 8080,
        marker: "PUBLISHED-ADDRESS-PRIVATE",
    },
];

/// Whether `host` names the interface this emulator's listeners are BOUND on — a loopback
/// literal, or the literal `localhost`, and NO name under that zone.
///
/// The reading the load balancer's own socket applies to the `Host` of a request that reaches it
/// (`service_common::data_plane_addressing::host_names_the_bound_interface`, which this test
/// target cannot call — `service-common` is not one of its dependencies, and a fix may change no
/// path outside `core/router/tests/` to add one), so a published value this admits is one a
/// request really reaches that socket with.
///
/// It is NARROWER than the reading the broker suite shares
/// ([`crate::msk_broker_logs_reach_the_declared_destinations::names_the_loopback_interface`],
/// which also admits every name under `.localhost` because a published broker address is a NODE's
/// own name in that zone): a name under that zone is exactly the value this suite exists to
/// refuse — the emulator answers no request carrying one, whatever a resolver would say — so that
/// reading cannot serve this rule. A host of AWS's own fails it too, being neither.
fn names_the_bound_interface(host: &str) -> bool {
    let named = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if named == "localhost" {
        return true;
    }
    named
        .parse::<std::net::IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

/// Judge one published value against the rule this suite states: a `host:port` whose host is one
/// this emulator answers at and whose port is the one its own socket was opened on.
fn assert_published_authority(case: &str, published: &str) {
    let (host, port) = published.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: a published address is a host:port pair, got {published:?}")
    });
    assert!(
        names_the_bound_interface(host),
        "case {case:?}: expected a host naming the interface this emulator is bound on, got \
         {host:?} in {published:?}"
    );
    assert!(
        port.parse::<u16>().is_ok_and(|port| port > 0),
        "case {case:?}: expected the port the load balancer's own socket answers on, got \
         {published:?}"
    );
}

/// Create the `ip` target group, the load balancer of `row`'s own scheme and the listener that
/// forwards to it, and answer the group's ARN with the address the load balancer published.
///
/// The fixture's own front door creates one scheme only; what varies here is the `Scheme`, so the
/// three calls are made with it rather than around it.
async fn front_door_of_scheme(
    router: &MultiServiceRouter,
    network: &Network,
    row: &Row,
) -> (String, String) {
    let created = elbv2(
        router,
        "CreateTargetGroup",
        &[
            ("Name", row.group_name),
            ("Protocol", "HTTP"),
            ("Port", &row.port.to_string()),
            ("TargetType", "ip"),
            ("VpcId", network.vpc.as_str()),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", "/"),
            (
                "HealthCheckIntervalSeconds",
                HEALTH_CHECK_INTERVAL_SECONDS,
            ),
        ],
    )
    .await;
    let group = opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("case {:?}: no TargetGroupArn in {created}", row.case));
    let balanced = elbv2(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", row.load_balancer_name),
            ("Type", "application"),
            ("Scheme", row.scheme),
            ("Subnets.member.1", network.subnets[0].as_str()),
            ("Subnets.member.2", network.subnets[1].as_str()),
            (
                "SecurityGroups.member.1",
                network.load_balancer_group.as_str(),
            ),
        ],
    )
    .await;
    let load_balancer = element(&balanced, "LoadBalancerArn");
    let published = element(&balanced, "DNSName");
    elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", load_balancer.as_str()),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", group.as_str()),
        ],
    )
    .await;
    (group, published)
}

/// What a later read reports as `row`'s load balancer's `DNSName` — asked of the service by the
/// load balancer's NAME, so the answer is the stored record's rather than the create's reply.
async fn read_published(router: &MultiServiceRouter, row: &Row) -> String {
    let read = elbv2(
        router,
        "DescribeLoadBalancers",
        &[("Names.member.1", row.load_balancer_name)],
    )
    .await;
    opt_element(&read, "DNSName")
        .unwrap_or_else(|| panic!("case {:?}: no DNSName in {read}", row.case))
}

// ---------------------------------------------------------------------------
// RULE: every load balancer publishes an address a client out of this process dials as it
// stands, and that address names THAT load balancer — so two of them publish two values, each
// answering with the bytes of the service behind its own listener.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_load_balancer_publishes_an_address_of_its_own_a_client_dials() {
    let router = emulator();
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;

    // Both rows are stood up before anything is dialled, so each address is dialled with the
    // other row's load balancer and service live beside it.
    let mut estate: Vec<(&Row, String)> = Vec::new();
    for row in &ROWS {
        let case = row.case;
        let command = serving_command_on(row.marker, row.port);
        let borrowed: Vec<&str> = command.iter().map(String::as_str).collect();
        let revision = register_revision(&router, row.family, row.port, &borrowed).await;
        let (group, published) = front_door_of_scheme(&router, &network, row).await;
        assert_published_authority(case, &published);
        create_service(
            &router,
            &network,
            row.service_name,
            &revision,
            &group,
            row.port,
        )
        .await;
        // A load balancer forwards only to a registration its own checks found healthy, so the
        // row waits for that verdict before it dials.
        let registered = healthy_target(&router, case, &group, row.service_name).await;
        assert!(
            registered.starts_with(VPC_PREFIX),
            "case {case:?}: the registration names the task's own address in the VPC, got \
             {registered:?}"
        );
        // The value is STORED, not recomposed: a later read reports exactly what the create
        // answered.
        let read = read_published(&router, row).await;
        assert_eq!(
            read, published,
            "case {case:?}: a read must report the value the create published, got {read:?}"
        );
        estate.push((row, published));
    }

    // No two load balancers publish the same value: one host shared by both would leave nothing
    // in a request addressed there to say which of them its client was handed it for.
    let mut seen: Vec<&str> = Vec::new();
    for (row, published) in &estate {
        assert!(
            !seen.contains(&published.as_str()),
            "case {:?}: every load balancer publishes an address of its own, {published:?} \
             repeated",
            row.case
        );
        seen.push(published);
    }

    // And each address answers with the bytes of the service behind ITS OWN listener.
    for (row, published) in &estate {
        let case = row.case;
        let answered = dialled(case, published, "/").await;
        assert_eq!(
            (answered.status, answered.body.trim()),
            (OK, row.marker),
            "case {case:?}: expected {OK} with {:?} from {published}, got {} with {:?}",
            row.marker,
            answered.status,
            answered.body
        );
        for other in &ROWS {
            if other.marker == row.marker {
                continue;
            }
            assert!(
                !answered.body.contains(other.marker),
                "case {case:?}: {published} must answer its own load balancer's service, it \
                 answered {:?} with {:?} in it",
                answered.body,
                other.marker
            );
        }
    }
}
