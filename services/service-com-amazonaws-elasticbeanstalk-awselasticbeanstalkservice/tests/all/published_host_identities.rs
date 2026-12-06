// SPDX-License-Identifier: CC0-1.0

//! WHAT KIND OF VALUE an environment publishes for a client to reach it, over the
//! service's awsQuery HTTP surface.
//!
//! The rule under test: every member an operation of this service publishes an
//! environment's reachable identity in is a HOST IDENTITY — a fully qualified DNS
//! name, or an address — and carries no scheme, no port and no path.
//! `EnvironmentDescription$CNAME` ("the URL to the CNAME for this environment",
//! target `DNSCname` @length 1..255, from `smithy_query(query="operation",
//! operation="DescribeEnvironments")`) is the name the environment's CNAME prefix
//! forms: that prefix as the FIRST label, the sub-domain its account publishes in
//! that Region, the Region, and Elastic Beanstalk's own zone. `EndpointURL` ("for
//! load-balanced, autoscaling environments, the URL to the LoadBalancer. For
//! single-instance environments, the IP address of the instance") is the address of
//! what answers BEHIND that name, read off the inventory the environment is made of
//! (`DescribeEnvironmentResources`): the load balancer's own host where it has one,
//! and an instance's address where it has none.
//!
//! Why it has to be a host and nothing else: a client RESOLVES these values, writes
//! them into a DNS record or a certificate, states them as a request's `Host` or
//! points a health check at them — and a port or a path can appear in none of
//! those. WHERE this emulator answers the traffic sent to them is its own routing
//! detail and is in no published member, so this suite asserts the published value
//! is a host AND that the emulator answers a request stating it for the environment
//! that published it.
//!
//! The rows span what the rule generalises over: whether the launch supplies the
//! CNAME prefix or leaves it to be generated, the prefix's length at the
//! `DNSCnamePrefix` `@length(4, 63)` minimum, the Region (the same prefix in two
//! Regions is two names), and what the environment is made of — behind a load
//! balancer, as a single instance, or as a worker environment, which is what
//! decides which of the two forms its `EndpointURL` takes. The last test holds the
//! rule across the OTHER operations that report an `EnvironmentDescription`, since
//! the rule is about the members and not about one operation.
//!
//! The HTTP harness (the router, the form encoder and the XML element reader) is
//! the one `lifecycle.rs` owns in this same test binary. The published CNAME's own
//! labels are also `published_environment_name.rs`'s subject; what this suite adds
//! is the pair of FORMS and the inventory each follows.

use crate::harness::{wait_for_status, Answer, Emulator, SOLUTION_STACK};
use crate::lifecycle::{assert_published_cname, assert_published_host, CNAME_ZONE, TEST_REGION};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every environment below is launched under.
const APPLICATION: &str = "published-host-app";

/// The modelled length bounds of `DNSCname`, the shape `EnvironmentDescription$
/// CNAME` targets, from `smithy_query(query="operation",
/// operation="DescribeEnvironments")` -> `{CNAME: DNSCname @length 1..255}`.
const DNS_CNAME_LENGTH: std::ops::RangeInclusive<usize> = 1..=255;

/// The configuration-option namespace and option that say whether an environment
/// sits behind a load balancer, from Elastic Beanstalk's published
/// configuration-option reference: "EnvironmentType: Set to SingleInstance to
/// launch one EC2 instance with no load balancer", whose documented default is
/// `LoadBalanced`.
const NAMESPACE_ENVIRONMENT: &str = "aws:elasticbeanstalk:environment";
/// See [`NAMESPACE_ENVIRONMENT`].
const OPTION_ENVIRONMENT_TYPE: &str = "EnvironmentType";

/// The DNS label the load-balancing service's own names carry, as Amazon Web
/// Services publishes a load balancer's host
/// (`<load balancer>.<region>.elb.<domain>`) — spelled out here, so the
/// expectation holds the service to the published form.
const LOAD_BALANCER_SEGMENT: &str = "elb";

/// What this emulator answers a request it serves for an environment that runs no
/// application: the status a proxy answers for a request it has no upstream for
/// (`src/service/environment_plane.rs`, `NO_APPLICATION_STATUS`) — an answer FOR
/// that environment, as opposed to the 404 a host no environment of this store
/// holds is answered with.
const NO_APPLICATION_STATUS: u16 = 502;

/// And the status a host no environment of this store answers at is given (same
/// module, `NOT_SERVED_STATUS`).
const NOT_SERVED_STATUS: u16 = 404;

/// One launch, and what the pair it publishes must then be.
struct HostRow {
    case: &'static str,
    /// The Region the launch is signed for, which is a label of the name.
    region: &'static str,
    environment_name: &'static str,
    /// The `CNAMEPrefix` the launch supplies, or `None` for a launch that leaves it
    /// to be generated ("if not specified, the CNAME is generated automatically by
    /// appending a random alphanumeric string to the environment name").
    cname_prefix: Option<&'static str>,
    /// The `aws:elasticbeanstalk:environment` / `EnvironmentType` the launch sets,
    /// or `None` to leave the documented default (`LoadBalanced`) in force.
    environment_type: Option<&'static str>,
    /// The `Tier` the launch asks for, as a request sends it — a worker
    /// environment takes its work from a queue and has no load balancer either.
    tier: &'static [(&'static str, &'static str)],
}

/// The rows, one per form the rule generalises over.
fn rows() -> Vec<HostRow> {
    vec![
        HostRow {
            case: "a supplied prefix, behind the default load balancer",
            region: TEST_REGION,
            environment_name: "host-supplied",
            cname_prefix: Some("host-supplied-site"),
            environment_type: None,
            tier: &[],
        },
        HostRow {
            case: "a generated prefix",
            region: TEST_REGION,
            environment_name: "host-generated",
            cname_prefix: None,
            environment_type: None,
            tier: &[],
        },
        HostRow {
            case: "a prefix at the length trait's minimum",
            region: TEST_REGION,
            environment_name: "host-shortest",
            cname_prefix: Some("abcd"),
            environment_type: None,
            tier: &[],
        },
        HostRow {
            // The same prefix in two Regions is two names, so the Region label is
            // what tells them apart.
            case: "another Region",
            region: "eu-central-1",
            environment_name: "host-elsewhere",
            cname_prefix: Some("host-supplied-site"),
            environment_type: None,
            tier: &[],
        },
        HostRow {
            case: "a single-instance environment",
            region: TEST_REGION,
            environment_name: "host-single",
            cname_prefix: Some("host-single-site"),
            environment_type: Some(eb::state::ENVIRONMENT_TYPE_SINGLE_INSTANCE),
            tier: &[],
        },
        HostRow {
            case: "a worker environment",
            region: TEST_REGION,
            environment_name: "host-worker",
            cname_prefix: Some("host-worker-site"),
            environment_type: None,
            tier: &[("Tier.Name", "Worker"), ("Tier.Type", "SQS/HTTP")],
        },
    ]
}

/// Call `action` signed for `region`, failing the named case unless it answered
/// 200.
async fn ok_in(
    emulator: &Emulator,
    case: &str,
    region: &str,
    action: &str,
    params: &[(&str, &str)],
) -> Answer {
    let answer = emulator.call_in_region(region, action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// Launch the environment `row` describes and answer the launching call's own
/// answer.
async fn launch(emulator: &Emulator, row: &HostRow) -> Answer {
    let mut params: Vec<(&str, &str)> = vec![
        ("ApplicationName", APPLICATION),
        ("EnvironmentName", row.environment_name),
        ("SolutionStackName", SOLUTION_STACK.as_str()),
    ];
    if let Some(prefix) = row.cname_prefix {
        params.push(("CNAMEPrefix", prefix));
    }
    if let Some(environment_type) = row.environment_type {
        params.push(("OptionSettings.member.1.Namespace", NAMESPACE_ENVIRONMENT));
        params.push(("OptionSettings.member.1.OptionName", OPTION_ENVIRONMENT_TYPE));
        params.push(("OptionSettings.member.1.Value", environment_type));
    }
    for (name, value) in row.tier {
        params.push((name, value));
    }
    ok_in(emulator, row.case, row.region, "CreateEnvironment", &params).await
}

/// The name of the load balancer the environment `environment_name` holds, read
/// back through `DescribeEnvironmentResources` — the inventory the environment is
/// MADE of, which is what decides which form its `EndpointURL` takes. `None` for
/// an environment with no load balancer in front of it.
///
/// `pub(crate)` for the sibling suite in this same binary that asks the same
/// question of the same inventory (`published_pair_across_mutations.rs`), so one
/// reading of it serves both.
pub(crate) async fn load_balancer_of(
    emulator: &Emulator,
    case: &str,
    region: &str,
    environment_name: &str,
) -> Option<String> {
    ok_in(
        emulator,
        case,
        region,
        "DescribeEnvironmentResources",
        &[("EnvironmentName", environment_name)],
    )
    .await
    .value("EnvironmentResources/LoadBalancers/member/Name")
    .map(str::to_string)
}

/// Hold the published `EndpointURL` `endpoint` to the form the environment's own
/// inventory puts it in: the host of the load balancer `load_balancer` where the
/// environment has one, and the address of an instance where it has none.
///
/// `pub(crate)` for the same reason as [`load_balancer_of`]: the sibling suite
/// holds the value to this one form rather than to a second statement of it.
pub(crate) fn assert_endpoint_form(
    case: &str,
    endpoint: &str,
    region: &str,
    load_balancer: Option<&str>,
) {
    assert_published_host(case, "EndpointURL", endpoint);
    match load_balancer {
        Some(name) => {
            let label = service_common::data_plane_addressing::dns_label(name);
            assert_eq!(
                endpoint.split('.').next(),
                Some(label.as_str()),
                "case {case:?}: a load-balanced environment publishes its own load balancer's \
                 host, got {endpoint:?} for {name:?}"
            );
            assert!(
                endpoint.contains(&format!(".{region}.{LOAD_BALANCER_SEGMENT}.")),
                "case {case:?}: the load balancer's host carries its Region and the \
                 load-balancing service's label, got {endpoint:?}"
            );
        }
        None => assert!(
            endpoint.parse::<std::net::IpAddr>().is_ok(),
            "case {case:?}: an environment with no load balancer publishes the IP address of \
             its instance, got {endpoint:?}"
        ),
    }
}

/// What a request STATING the published host `host` is answered: a client that
/// resolved that host to this emulator, carrying no credential of any kind and
/// nothing but the host to say which environment the request is for.
async fn answered_at(emulator: &Emulator, host: &str) -> Answer {
    emulator.get_url(&format!("http://{host}/")).await
}

/// One member of the environment `environment_name`, as `DescribeEnvironments`
/// reports it.
async fn described(
    emulator: &Emulator,
    case: &str,
    region: &str,
    environment_name: &str,
    member: &str,
) -> String {
    ok_in(
        emulator,
        case,
        region,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", environment_name)],
    )
    .await
    .expect(&format!("Environments/member/{member}"), case)
    .to_string()
}

/// The sub-domain label the published name `cname` carries: its second label.
fn sub_domain_of(cname: &str) -> String {
    cname.split('.').nth(1).unwrap_or_default().to_string()
}

/// RULE: the pair an environment publishes is a host identity each — the CNAME the
/// fully qualified name its prefix forms, the `EndpointURL` the host of its load
/// balancer or the address of its instance — neither carrying a port or a path, and
/// this emulator answers a request stating either one for that environment.
#[tokio::test]
async fn an_environment_publishes_two_host_identities() {
    let emulator = Emulator::new();
    ok_in(
        &emulator,
        "setup",
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    // The sub-domain each published name carries, per Region, so the one label an
    // account holds in a Region is asserted over every row rather than row by row.
    let mut sub_domains: Vec<(&str, String)> = Vec::new();

    for row in rows() {
        let case = row.case;
        let launched = launch(&emulator, &row).await;
        // The launch resolves both values, so the launching call already publishes
        // them.
        let launched_cname = launched.expect("CNAME", case).to_string();
        let launched_endpoint = launched.expect("EndpointURL", case).to_string();
        // "Ready: Environment is available to have an action performed on it" —
        // waited for as the CONDITION the environment reaches, never as a fixed
        // time.
        wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;

        let cname = described(&emulator, case, row.region, row.environment_name, "CNAME").await;
        let endpoint =
            described(&emulator, case, row.region, row.environment_name, "EndpointURL").await;
        assert_eq!(
            (launched_cname.as_str(), launched_endpoint.as_str()),
            (cname.as_str(), endpoint.as_str()),
            "case {case:?}: the launch must publish the pair the environment reads back as"
        );

        // The CNAME: the name this prefix forms, within the member's modelled
        // length, and never the address of what answers behind it.
        let prefix = row
            .cname_prefix
            .map(str::to_string)
            .unwrap_or_else(|| row.environment_name.to_string());
        assert_published_cname(case, &cname, row.region, &prefix);
        assert_published_host(case, "CNAME", &cname);
        assert!(
            DNS_CNAME_LENGTH.contains(&cname.len()),
            "case {case:?}: expected a CNAME within the modelled {DNS_CNAME_LENGTH:?}, got {} in \
             {cname:?}",
            cname.len()
        );
        assert!(
            cname.ends_with(&format!(".{}.{CNAME_ZONE}", row.region)),
            "case {case:?}: the published name sits in this Region's zone, got {cname:?}"
        );
        assert_ne!(
            cname, endpoint,
            "case {case:?}: the EndpointURL is the address of what answers behind the name, not \
             the name"
        );

        // The EndpointURL: the form the environment's own inventory puts it in.
        let load_balancer = load_balancer_of(&emulator, case, row.region, row.environment_name).await;
        assert_eq!(
            load_balancer.is_none(),
            row.environment_type == Some(eb::state::ENVIRONMENT_TYPE_SINGLE_INSTANCE)
                || row.tier.contains(&("Tier.Name", "Worker")),
            "case {case:?}: only an environment with no load balancer in front of it has none, \
             got {load_balancer:?}"
        );
        assert_endpoint_form(case, &endpoint, row.region, load_balancer.as_deref());

        // The documented route back to the prefix: the first label of the
        // published name, which `CheckDNSAvailability` accepts and reports as
        // taken, since this environment holds it.
        let (_region, recovered) =
            eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
                panic!("case {case:?}: expected the published name to name a prefix, got {cname:?}")
            });
        let checked = ok_in(
            &emulator,
            case,
            row.region,
            "CheckDNSAvailability",
            &[("CNAMEPrefix", recovered)],
        )
        .await;
        assert_eq!(
            checked.value("Available"),
            Some("false"),
            "case {case:?}: the prefix this environment holds must not be available, got body {}",
            checked.body
        );

        // And both published hosts are ANSWERED for this environment, which runs
        // no application here: a request stating either reaches it, while a host
        // no environment of this store holds reaches nothing.
        for (member, host) in [("CNAME", &cname), ("EndpointURL", &endpoint)] {
            let answered = answered_at(&emulator, host).await;
            assert_eq!(
                answered.status, NO_APPLICATION_STATUS,
                "case {case:?}: a request stating the published {member} {host:?} must be \
                 answered for the environment that published it, got {} and body {}",
                answered.status, answered.body
            );
        }
        let unheld = format!("{recovered}-unheld.{}.{CNAME_ZONE}", row.region);
        let answered = answered_at(&emulator, &unheld).await;
        assert_eq!(
            answered.status, NOT_SERVED_STATUS,
            "case {case:?}: a name no environment holds must be served nothing, got {} for \
             {unheld:?}",
            answered.status
        );
        sub_domains.push((row.region, sub_domain_of(&cname)));
    }

    // Every environment an account launches in one Region publishes its name under
    // the ONE sub-domain that account holds there — two of them differ in their
    // CNAME prefix and in nothing else — while another Region's is its own.
    for (region, sub_domain) in &sub_domains {
        let of_this_region: Vec<&String> = sub_domains
            .iter()
            .filter(|(named, _)| named == region)
            .map(|(_, sub_domain)| sub_domain)
            .collect();
        assert!(
            of_this_region.iter().all(|beside| *beside == sub_domain),
            "every environment of {region:?} must publish one sub-domain, got {of_this_region:?}"
        );
        assert!(
            sub_domains
                .iter()
                .all(|(named, beside)| named == region || beside != sub_domain),
            "another Region's sub-domain is its own, got {sub_domain:?} in {sub_domains:?}"
        );
    }
}

/// RULE, the other half: the port and the path this emulator answers that traffic
/// on are its OWN routing detail — kept out of every published member, and still
/// served. A client that has only the emulator's endpoint reaches an environment by
/// the plane path naming its prefix in its Region, or the one naming the
/// environment itself by its `EnvironmentId`, and neither of those strings is a
/// value this service publishes.
#[tokio::test]
async fn the_plane_addressing_is_served_and_is_published_in_no_member() {
    let case = "the plane's own addressing";
    let prefix = "host-plane-site";
    let emulator = Emulator::new();
    ok_in(
        &emulator,
        case,
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;
    let row = HostRow {
        case,
        region: TEST_REGION,
        environment_name: "host-plane",
        cname_prefix: Some(prefix),
        environment_type: None,
        tier: &[],
    };
    let launched = launch(&emulator, &row).await;
    let environment_id = launched.expect("EnvironmentId", case).to_string();
    wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;

    let cname = described(&emulator, case, TEST_REGION, row.environment_name, "CNAME").await;
    let endpoint =
        described(&emulator, case, TEST_REGION, row.environment_name, "EndpointURL").await;
    for (which, address) in [
        ("the prefix's", emulator.environment_address(TEST_REGION, prefix)),
        (
            "the environment's own",
            emulator.environment_own_address(TEST_REGION, &environment_id),
        ),
    ] {
        // It is served: a request to it is answered for this environment, which
        // runs no application here.
        let answered = emulator.get_url(&format!("http://{address}/")).await;
        assert_eq!(
            answered.status, NO_APPLICATION_STATUS,
            "case {case:?}: {which} plane address {address:?} must be answered for this \
             environment, got {} and body {}",
            answered.status, answered.body
        );
        // And it is in NEITHER published member: a name and an address carry no
        // port and no path.
        for (member, published) in [("CNAME", &cname), ("EndpointURL", &endpoint)] {
            assert_ne!(
                published, &address,
                "case {case:?}: the published {member} must not be {which} plane address"
            );
            assert_published_host(case, member, published);
        }
    }
}

/// RULE across the OTHER operations that report an `EnvironmentDescription`: the
/// pair is the environment's, so `UpdateEnvironment` and `TerminateEnvironment`
/// report the same two host identities `DescribeEnvironments` does — the rule is
/// about the members, not about one operation.
#[tokio::test]
async fn every_operation_reporting_an_environment_publishes_the_same_pair() {
    let case = "the pair every operation reports";
    let prefix = "host-every-op-site";
    let emulator = Emulator::new();
    ok_in(
        &emulator,
        case,
        TEST_REGION,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;
    let row = HostRow {
        case,
        region: TEST_REGION,
        environment_name: "host-every-op",
        cname_prefix: Some(prefix),
        environment_type: None,
        tier: &[],
    };
    launch(&emulator, &row).await;
    wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;

    let cname = described(&emulator, case, TEST_REGION, row.environment_name, "CNAME").await;
    let endpoint =
        described(&emulator, case, TEST_REGION, row.environment_name, "EndpointURL").await;
    assert_published_cname(case, &cname, TEST_REGION, prefix);
    assert_published_host(case, "EndpointURL", &endpoint);

    for (action, params) in [
        (
            "UpdateEnvironment",
            vec![
                ("EnvironmentName", row.environment_name),
                ("Description", "updated"),
            ],
        ),
        (
            "TerminateEnvironment",
            vec![("EnvironmentName", row.environment_name)],
        ),
    ] {
        // An update has to finish before the environment can be terminated:
        // "Ready" is the CONDITION each call waits for, never a fixed time.
        wait_for_status(&emulator, case, row.environment_name, eb::state::STATUS_READY).await;
        let answered = ok_in(&emulator, case, TEST_REGION, action, &params).await;
        assert_eq!(
            answered.value("CNAME"),
            Some(cname.as_str()),
            "case {case:?}: {action} must report the name the environment publishes, got body {}",
            answered.body
        );
        assert_eq!(
            answered.value("EndpointURL"),
            Some(endpoint.as_str()),
            "case {case:?}: {action} must report the address behind that name, got body {}",
            answered.body
        );
    }
}
