// SPDX-License-Identifier: CC0-1.0

//! The host a load balancer publishes as its `DNSName`, over the wire.
//!
//! One rule: the value is the address a client that honours it reaches the load balancer
//! AT, so EVERY family publishes the `host:port` of the socket this emulator opened for that
//! load balancer — an address a client on this machine dials. BOTH schemes publish it:
//! `Scheme` decides which clients may reach the load balancer in a real network (an
//! internet-facing one's "nodes … have public IP addresses", while an internal one's "have
//! only private IP addresses" and "can route requests only from clients with access to the
//! VPC for the load balancer"), and in this emulator every such client — a function, an
//! instance, a CloudFront VPC origin, a client on this machine — reaches the load balancer at
//! the one address this emulator serves it on. A Gateway Load Balancer is no exception: the
//! member is the address a client is handed whatever the family, and a host under Elastic
//! Load Balancing's own zone resolves nowhere near this process.
//!
//! The rows span what the rule generalises over: every family the model's
//! `LoadBalancerTypeEnum` names, both schemes its `LoadBalancerSchemeEnum` names for the
//! families that carry one, names of different shapes, and two Regions — the Region and the
//! family are exactly what the published value would be keyed on. Every assertion is made on
//! what a later `DescribeLoadBalancers` reports as well as on what the create answered, and
//! no row asserts a literal port: it is assigned, so what is under test is the FORM, that the
//! two reads agree on it, and that no two load balancers publish the same address.
//!
//! The wire harness (`emulator`, `call_in_region`, `action`, `p`) comes from
//! `provisioning_loop`; nothing here restates it. That a published address really ANSWERS —
//! a client dialling it, completing the handshake and being served — is
//! `alb_https_listener_tls.rs`; what this suite holds is the FORM each family publishes.

use crate::provisioning_loop::{action, call_in_region, emulator, p, Reply};
use smithy_server_runtime::MultiServiceRouter;

/// The two Regions the rows run in: the one every other suite signs for, and a second one,
/// so a host that hard-coded a Region would fail a row.
const REGIONS: [&str; 2] = ["us-west-2", "eu-west-1"];

/// One row: the case name, the load balancer's `Name`, the `Type` it is created with, the
/// `Scheme` it names (`None` for a family that carries none), and how many subnets it is
/// placed in.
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
        case: "an application load balancer with digits and hyphens in its name",
        name: "alb-7-edge-01",
        lb_type: "application",
        scheme: Some("internet-facing"),
        subnets: 3,
    },
    Row {
        case: "an application load balancer with a one-character name",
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

/// The published value as an address a client on this machine dials, or an explanation of how
/// it is not one: a loopback address with the port the socket this emulator opened answers on.
fn dialable(host: &str) -> Result<(), String> {
    let address: std::net::SocketAddr = host
        .parse()
        .map_err(|error| format!("expected an address a client can dial, got {host:?} ({error})"))?;
    if !address.ip().is_loopback() {
        return Err(format!(
            "expected an address on an interface of this machine, got {host:?}"
        ));
    }
    if address.port() == 0 {
        return Err(format!(
            "expected the port the socket answers on, got {host:?}"
        ));
    }
    Ok(())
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
    for index in 1..=row.subnets {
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

/// The value a load balancer publishes as its `DNSName` is the address a client reaches it
/// at: the address of the socket this emulator opened for it, whatever its family, scheme,
/// name or Region — with a later read reporting the same value, and no two load balancers
/// publishing the same address.
#[tokio::test]
async fn the_published_host_follows_the_form_of_its_family() {
    // Every host seen, so no two load balancers publish the same one.
    let mut seen: Vec<String> = Vec::new();

    for region in REGIONS {
        let (router, _engine) = emulator();
        for row in ROWS {
            let created = create(&router, region, row).await;
            let host = created
                .text("DNSName")
                .unwrap_or_else(|| panic!("case {:?}: no DNSName in {}", row.case, created.body));
            let arn = created.text("LoadBalancerArn").unwrap_or_else(|| {
                panic!("case {:?}: no LoadBalancerArn in {}", row.case, created.body)
            });

            dialable(&host).unwrap_or_else(|why| {
                panic!("case {:?} in {region}: {why}", row.case)
            });

            // The read reports the host the create answered: it is stored, not recomposed.
            let mut form = action("DescribeLoadBalancers");
            form.push(p("LoadBalancerArns.member.1", &arn));
            let read = call_in_region(&router, region, &form).await;
            assert_eq!(
                read.status, 200,
                "case {:?} in {region}: expected 200 from the read, got {} body {}",
                row.case, read.status, read.body
            );
            assert_eq!(
                read.text("DNSName").as_deref(),
                Some(host.as_str()),
                "case {:?} in {region}: a read must report the host the create published, \
                 got body {}",
                row.case,
                read.body
            );

            assert!(
                !seen.contains(&host),
                "case {:?} in {region}: every load balancer publishes its own host, \
                 {host:?} repeated",
                row.case
            );
            seen.push(host);
        }
    }
}
