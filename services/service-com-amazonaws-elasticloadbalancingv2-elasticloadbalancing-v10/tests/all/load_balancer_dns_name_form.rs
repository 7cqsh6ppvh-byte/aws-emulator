// SPDX-License-Identifier: CC0-1.0

//! The value a load balancer publishes as its `DNSName`, over the wire.
//!
//! The rule under test: **`LoadBalancer$DNSName` is "the public DNS name of the load
//! balancer", and Elastic Load Balancing composes that name from the load balancer itself —
//! its own `Name`, an id generated for it, the Region it was created in and the `elb` label,
//! in the order its FAMILY publishes, with the fixed `internal-` prefix ahead of the name
//! exactly when an Application Load Balancer's `Scheme` is `internal`. So a client reads the
//! scheme off the published name: an internal load balancer's begins with that literal and a
//! publicly reachable one's does not. Never an address literal, which carries none of it.**
//!
//! Two parts of the value are this EMULATOR's rather than AWS's, and the rows read them as
//! such: the ZONE the labels are written over is a zone that resolves to the interface this
//! process binds its listeners on, never the `amazonaws.com` zone AWS serves (a name there
//! resolves nowhere near this process, or worse at genuine AWS infrastructure), and the name
//! carries the PORT of the socket this emulator opened for that load balancer, because the
//! core assigns that port and a published value is dialled exactly as it stands.
//!
//! The rows span what the rule generalises over: every family the model's
//! `LoadBalancerTypeEnum` names, both schemes its `LoadBalancerSchemeEnum` names for the
//! families that carry one, a request that names no scheme at all (whose documented default is
//! the public one), names of different shapes and lengths, and two Regions — the Region, the
//! family and the scheme are exactly what the published value is keyed on. Every assertion is
//! made on what a later `DescribeLoadBalancers` reports as well as on what the create
//! answered, and no row asserts a literal port or a literal id: both are generated, so what is
//! under test is the FORM, that the two reads agree on it, and that no two load balancers
//! publish the same value.
//!
//! The wire harness (`emulator`, `call_in_region`, `action`, `p`) comes from
//! `provisioning_loop`; nothing here restates it. That a published value really ANSWERS — a
//! client dialling it, completing the handshake and being served — is
//! `published_address_by_family_and_scheme.rs` and `alb_https_listener_tls.rs`; what this
//! suite holds is the form every family and scheme publishes.

use crate::provisioning_loop::{action, call_in_region, emulator, p, Reply};
use service_common::data_plane_addressing::{
    addressed_port, host_only, names_the_loopback_interface, AWS_ENDPOINT_DNS_SUFFIXES,
    LOOPBACK_ZONE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The two Regions the rows run in: the one every other suite signs for, and a second one,
/// so a host that hard-coded a Region would fail a row.
const REGIONS: [&str; 2] = ["us-west-2", "eu-west-1"];

/// The fixed prefix an INTERNAL Application Load Balancer's name begins with, which is the one
/// part of a published name that states the scheme — and the prefix
/// `CreateLoadBalancerInput$Name` documents no caller may begin a name with ("must not begin
/// with \"internal-\"").
const INTERNAL_PREFIX: &str = "internal-";

/// The label every Elastic Load Balancing name carries ahead of its zone, from the form that
/// service's own zone gives a load balancer (`<name>-<id>.<region>.elb.amazonaws.com`).
const ELB_LABEL: &str = "elb";

/// How many decimal digits the id in an APPLICATION Load Balancer's name has, from the form
/// that family's guide publishes (`my-load-balancer-1234567890.us-west-2.elb.amazonaws.com`).
const APPLICATION_ID_DIGITS: usize = 10;

/// The HOST and the PORT a published value spells: the name a client resolves and the port it
/// dials it on, which a published value of this emulator carries because the core assigns it.
///
/// `pub(crate)` so every suite that reads a published address reads it one way.
pub(crate) fn published_host_and_port(published: &str) -> (&str, Option<u16>) {
    let port = addressed_port(Some(published)).and_then(|port| u16::try_from(port).ok());
    (host_only(published), port)
}

/// Whether `published` is a value a client on this machine DIALS as it stands: a host that
/// resolves to the interface the core binds its listeners on — an address of it, or a name in
/// the zone RFC 6761 reserves for it — on the port that socket answers at.
///
/// `pub(crate)` so every suite that asserts on a published address reads "an address a client
/// can dial" from one definition.
pub(crate) fn is_reachable_authority(published: &str) -> bool {
    let (host, port) = published_host_and_port(published);
    port.is_some_and(|port| port > 0) && names_the_loopback_interface(host)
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
    /// Whether this row's load balancer publishes the `internal-` prefix: an Application Load
    /// Balancer whose scheme is `internal`, and nothing else — the Network and Gateway forms
    /// state the scheme nowhere.
    fn carries_the_internal_prefix(&self) -> bool {
        self.lb_type == "application" && self.scheme == Some("internal")
    }
}

/// The labels a published host must carry AFTER the `<name>-<id>` label, in order: the
/// Application family puts the Region ahead of the `elb` label and the Network and Gateway
/// families put them the other way round, as each family's guide publishes it.
fn labels_after_the_name(row: &Row, region: &str) -> Vec<String> {
    match row.lb_type {
        "application" => vec![region.to_string(), ELB_LABEL.to_string()],
        _ => vec![ELB_LABEL.to_string(), region.to_string()],
    }
}

/// How the generated id in a published host is judged for `row`: an Application Load
/// Balancer's is a decimal number minted for the host alone, and a Network or Gateway Load
/// Balancer's is the very id its ARN carries.
fn assert_generated_id(case: &str, row: &Row, id: &str, arn: &str) {
    if row.lb_type == "application" {
        assert!(
            id.len() == APPLICATION_ID_DIGITS && id.chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected {APPLICATION_ID_DIGITS} decimal digits beside the name, \
             got {id:?}"
        );
        let arn_id = arn.rsplit('/').next().unwrap_or_default();
        assert_ne!(
            id, arn_id,
            "case {case:?}: expected an id minted for the published name, got the ARN's own \
             {arn_id:?}"
        );
        return;
    }
    let arn_id = arn.rsplit('/').next().unwrap_or_default();
    assert_eq!(
        id, arn_id,
        "case {case:?}: expected the id the ARN carries beside the name, got {id:?}"
    );
}

/// Judge one published value against the form `row` must publish in `region`, and answer the
/// value itself.
fn assert_published_form(case: &str, row: &Row, region: &str, published: &str, arn: &str) {
    assert!(
        is_reachable_authority(published),
        "case {case:?}: expected a value a client on this machine dials, got {published:?}"
    );
    let (host, _port) = published_host_and_port(published);
    let lowered = host.to_ascii_lowercase();

    // The scheme, which is the first thing a client reads off the name.
    assert_eq!(
        lowered.starts_with(INTERNAL_PREFIX),
        row.carries_the_internal_prefix(),
        "case {case:?}: expected the {INTERNAL_PREFIX:?} prefix to be carried \
         {}, got {published:?}",
        row.carries_the_internal_prefix()
    );
    // The zone: one that resolves to the interface this emulator binds on, and never one AWS
    // publishes its own endpoints in.
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !lowered.ends_with(suffix),
            "case {case:?}: expected a name this emulator may announce, got one under \
             {suffix:?}: {published:?}"
        );
    }
    assert!(
        lowered.ends_with(&format!(".{LOOPBACK_ZONE}")),
        "case {case:?}: expected the name to sit in a zone that resolves to this machine, got \
         {published:?}"
    );

    // And the labels themselves: `[internal-]<name>-<id>`, then the family's own order of the
    // Region and the `elb` label, then the zone.
    let mut labels = lowered.split('.');
    let first = labels.next().unwrap_or_default();
    let expected_prefix = match row.carries_the_internal_prefix() {
        true => format!("{INTERNAL_PREFIX}{}-", row.name),
        false => format!("{}-", row.name),
    };
    let id = first.strip_prefix(&expected_prefix).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the first label to be {expected_prefix:?} and the \
             generated id, got {first:?} in {published:?}"
        )
    });
    assert_generated_id(case, row, id, arn);
    let after: Vec<String> = labels.map(str::to_string).collect();
    let mut expected: Vec<String> = labels_after_the_name(row, region);
    expected.push(LOOPBACK_ZONE.to_string());
    assert_eq!(
        after, expected,
        "case {case:?}: expected the labels after the name to be {expected:?}, got {after:?} \
         in {published:?}"
    );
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

/// RULE: see the module docs — the published value carries the form its family and scheme
/// publish, a later read reports the very value the create answered, and no two load
/// balancers publish the same one.
#[tokio::test]
async fn the_published_host_follows_the_form_of_its_family() {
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

            assert_published_form(case, row, region, &published, &arn);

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
