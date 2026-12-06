// SPDX-License-Identifier: CC0-1.0

//! The value a load balancer publishes as its `DNSName`, over the wire.
//!
//! The rule under test: **`LoadBalancer$DNSName` is "the public DNS name of the load
//! balancer" — the ONE address a client is handed, and what a client DOES with it is open a
//! connection and send the load balancer its traffic. So the value published is an address the
//! client that was handed it can ADDRESS: the `host:port` of the socket this emulator opened
//! for that load balancer, whose host names the interface this emulator is bound on. Never a
//! name no resolver on this machine answers, and never one host of this emulator's own shared
//! by every load balancer at once.**
//!
//! Why no name of Elastic Load Balancing's own FORM is published: a client out of this process
//! may address this emulator only at a host that names the interface it is bound on — the
//! core's own reading of which hosts it answers at, which admits a loopback address and the
//! literal `localhost` and no name under that zone — so a request carrying
//! `<name>-<id>.<region>.elb.<zone>` as its host reaches no socket of this emulator at all,
//! whatever zone that name is written over. The parts of such a name that identify the load
//! balancer are its `Name` and `LoadBalancerArn`, which every read reports beside the address.
//!
//! The rows span what the rule generalises over: every family the model's
//! `LoadBalancerTypeEnum` names, both schemes its `LoadBalancerSchemeEnum` names for the
//! families that carry one, a request that names no scheme at all (whose documented default is
//! the public one), names of different shapes and lengths, and two Regions — none of which may
//! change the one thing a published value has to be. Every assertion is made on what a later
//! `DescribeLoadBalancers` reports as well as on what the create answered, and no row asserts a
//! literal port: the core assigns it, so what is under test is that the value is DIALABLE, that
//! the two reads agree on it, and that no two load balancers publish the same one.
//!
//! The wire harness (`emulator`, `call_in_region`, `action`, `p`) comes from
//! `provisioning_loop`; nothing here restates it. That a published value really ANSWERS — a
//! client dialling it, completing the handshake and being served — is
//! `published_address_by_family_and_scheme.rs` and `alb_https_listener_tls.rs`.

use crate::provisioning_loop::{action, call_in_region, emulator, p, Reply};
use service_common::data_plane_addressing::{
    addressed_port, host_names_the_bound_interface, host_only, AWS_ENDPOINT_DNS_SUFFIXES,
};
use smithy_server_runtime::MultiServiceRouter;

/// The two Regions the rows run in: the one every other suite signs for, and a second one,
/// so a host that hard-coded a Region would fail a row.
const REGIONS: [&str; 2] = ["us-west-2", "eu-west-1"];

/// The HOST and the PORT a published value spells: the name a client resolves and the port it
/// dials it on, which a published value of this emulator carries because the core assigns it.
///
/// `pub(crate)` so every suite that reads a published address reads it one way.
pub(crate) fn published_host_and_port(published: &str) -> (&str, Option<u16>) {
    let port = addressed_port(Some(published)).and_then(|port| u16::try_from(port).ok());
    (host_only(published), port)
}

/// Whether `published` is a value a client out of this process DIALS as it stands: a host that
/// names the interface this emulator is bound on — the core's own reading of which hosts it
/// answers at ([`host_names_the_bound_interface`]) — on the port that socket answers at.
///
/// `pub(crate)` so every suite that asserts on a published address reads "an address a client
/// can dial" from one definition.
pub(crate) fn is_reachable_authority(published: &str) -> bool {
    let (host, port) = published_host_and_port(published);
    port.is_some_and(|port| port > 0) && host_names_the_bound_interface(host)
}

/// The port of a published address, which is the port a case dials on loopback.
///
/// `pub(crate)` for the same reason: one reading of a published value for the whole crate.
pub(crate) fn published_port(published: &str) -> u16 {
    let (_host, port) = published_host_and_port(published);
    port.unwrap_or_else(|| {
        panic!("the published address {published:?} carries no port the socket answers on")
    })
}

/// One row: the case name, the load balancer's `Name`, the `Type` it is created with, the
/// `Scheme` it names (`None` for a family that carries none, and for a request that spells
/// none out), and how many subnets it is placed in.
struct Row {
    case: &'static str,
    name: &'static str,
    lb_type: &'static str,
    scheme: Option<&'static str>,
    subnets: usize,
}

/// Every family against both schemes it can carry, with names of different shapes and
/// lengths — the name is carried into the host verbatim, so a row with hyphens and digits in
/// it is a different input from a plain one.
const ROWS: &[Row] = &[
    Row {
        case: "an internet-facing application load balancer",
        name: "alb-public",
        lb_type: "application",
        scheme: Some("internet-facing"),
        subnets: 2,
    },
    Row {
        case: "an internal application load balancer",
        name: "alb-private",
        lb_type: "application",
        scheme: Some("internal"),
        subnets: 2,
    },
    Row {
        // "If `scheme` is not specified, the default is internet-facing"
        // (`CreateLoadBalancerInput$Scheme`), so this row publishes no prefix either.
        case: "an application load balancer naming no scheme",
        name: "alb-default",
        lb_type: "application",
        scheme: None,
        subnets: 2,
    },
    Row {
        case: "an application load balancer with digits and hyphens in its name",
        name: "alb-7-edge-01",
        lb_type: "application",
        scheme: Some("internet-facing"),
        subnets: 3,
    },
    Row {
        case: "an internal application load balancer with a one-character name",
        name: "a",
        lb_type: "application",
        scheme: Some("internal"),
        subnets: 2,
    },
    Row {
        case: "an internet-facing network load balancer",
        name: "nlb-public",
        lb_type: "network",
        scheme: Some("internet-facing"),
        subnets: 1,
    },
    Row {
        case: "an internal network load balancer",
        name: "nlb-private",
        lb_type: "network",
        scheme: Some("internal"),
        subnets: 3,
    },
    Row {
        // A Gateway Load Balancer carries no scheme at all, so neither gateway row names
        // one; what they vary is the name and the placement.
        case: "a gateway load balancer in one subnet",
        name: "gwlb-public",
        lb_type: "gateway",
        scheme: None,
        subnets: 1,
    },
    Row {
        case: "a gateway load balancer in two subnets",
        name: "gwlb-private",
        lb_type: "gateway",
        scheme: None,
        subnets: 2,
    },
];

impl Row {
    /// How many subnets this row places its load balancer in, read where the create needs it.
    fn placed_in(&self) -> usize {
        self.subnets
    }
}

/// Judge one published value against the rule this suite states, whatever `row` asked for.
fn assert_published_form(case: &str, published: &str) {
    assert!(
        is_reachable_authority(published),
        "case {case:?}: expected an address a client out of this process can address, got \
         {published:?}"
    );
    let (host, _port) = published_host_and_port(published);
    let lowered = host.to_ascii_lowercase();
    // And never a host AWS publishes its own endpoints at: such a value resolves nowhere near
    // this process, or worse at genuine AWS infrastructure.
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !lowered.ends_with(suffix),
            "case {case:?}: expected no host of AWS's own, got one under {suffix:?}: \
             {published:?}"
        );
    }
}

/// Create the load balancer `row` describes in `region`, and answer what the create replied.
async fn create(router: &MultiServiceRouter, region: &str, row: &Row) -> Reply {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", row.name));
    form.push(p("Type", row.lb_type));
    if let Some(scheme) = row.scheme {
        form.push(p("Scheme", scheme));
    }
    if row.lb_type == "gateway" {
        // A Gateway Load Balancer carries IPv4 addresses alone.
        form.push(p("IpAddressType", "ipv4"));
    }
    for index in 1..=row.placed_in() {
        form.push(p(
            &format!("Subnets.member.{index}"),
            &format!("subnet-{index}{index}{index}{index}{index}{index}{index}{index}"),
        ));
    }
    let reply = call_in_region(router, region, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {:?} in {region}: expected the create to be served, got {} body {}",
        row.case, reply.status, reply.body
    );
    reply
}

/// RULE: see the module docs — every family and scheme publishes an address a client out of
/// this process can address, a later read reports the very value the create answered, and no
/// two load balancers publish the same one.
#[tokio::test]
async fn the_published_value_is_an_address_a_client_can_reach() {
    // Every value seen, so no two load balancers publish the same one.
    let mut seen: Vec<String> = Vec::new();

    for region in REGIONS {
        let (router, _engine) = emulator();
        for row in ROWS {
            let case = row.case;
            let created = create(&router, region, row).await;
            let published = created
                .text("DNSName")
                .unwrap_or_else(|| panic!("case {case:?}: no DNSName in {}", created.body));
            let arn = created
                .text("LoadBalancerArn")
                .unwrap_or_else(|| panic!("case {case:?}: no LoadBalancerArn in {}", created.body));

            assert_published_form(case, &published);

            // The read reports the value the create answered: it is stored, not recomposed.
            let mut form = action("DescribeLoadBalancers");
            form.push(p("LoadBalancerArns.member.1", &arn));
            let read = call_in_region(&router, region, &form).await;
            assert_eq!(
                read.status, 200,
                "case {case:?} in {region}: expected 200 from the read, got {} body {}",
                read.status, read.body
            );
            assert_eq!(
                read.text("DNSName").as_deref(),
                Some(published.as_str()),
                "case {case:?} in {region}: a read must report the value the create published, \
                 got body {}",
                read.body
            );

            assert!(
                !seen.contains(&published),
                "case {case:?} in {region}: every load balancer publishes a value of its own, \
                 {published:?} repeated"
            );
            seen.push(published);
        }
    }
}
