// SPDX-License-Identifier: CC0-1.0

//! What a client that holds NOTHING BUT the address a Classic load balancer published gets
//! back, end to end, on an emulator that is served on an endpoint of its own.
//!
//! The rule asserted here: **the value published as `CreateAccessPointOutput$DNSName` — the
//! one address a Classic client is given, reported again on every `LoadBalancerDescription` —
//! is an address OF THIS EMULATOR that the client handed it reaches this load balancer's own
//! data plane at, and a request sent to it is relayed to a registered instance the load
//! balancer's own health checks report `InService`, so the client is handed that BACKEND's own
//! status and bytes.** Both ways a client on this machine can send that request are exercised
//! for every row, because both are things a client handed one address does: DIALLING the
//! published address over TCP, and addressing it as the request's `Host` on the endpoint it is
//! already reaching this emulator on.
//!
//! Where the backend's answer comes from is EC2's: an instance of this account runs the server
//! its own user data installed and started
//! (`service_com_amazonaws_ec2_amazonec2::state::guest_services`), so every row stands its
//! backend up through EC2's OWN `RunInstances` on the shared engine and asserts the documents
//! that server really holds — including the status the backend itself answers a path it holds
//! nothing at with, which a load balancer relays rather than replacing.
//!
//! The rows differ along what the rule generalises over: the user-data form that stands the
//! server up (the `#!` SCRIPT of the EC2 user guide's own web-server tutorial, which installs
//! a distribution's package and starts its unit, and a `#cloud-config` whose every-boot
//! commands run an interpreter's own HTTP server module), the load balancer's `Scheme` (the
//! default and `internal`), and the document asked for (one the backend holds, the page its
//! own package ships, and a path it holds nothing at).
//!
//! NOTHING here places a stored instant in the past: the health checks a registration owes
//! fall due on the clock, and each row WAITS FOR THE CONDITION — `DescribeInstanceHealth`
//! reporting `InService` — by polling for it until a generous deadline, which is what a client
//! that registers a backend and then sends it traffic does.

use std::time::Duration;

use base64::Engine as _;
use service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::service::data_plane::NO_IN_SERVICE_INSTANCE_STATUS;
use service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::state::HEALTH_IN_SERVICE;
use service_common::static_web_servers::APACHE_DEFAULT_DOCUMENT;
use smithy_server_runtime::MultiServiceRouter;

use super::wire::{
    assert_published_dns_name, call, dial_http, ec2_call, emulator_with_ec2_served_at, find,
    kid_text, launch_backend, members, param, parse, serving_user_data, settle_ec2_transition,
    Element, SERVED_BODY,
};

/// The region every call below is signed for, and the zone every load balancer and backend of
/// this suite is placed in: the node that takes a request serves the instances of its own zone
/// while `CrossZoneLoadBalancing` is at its modelled default.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The address this emulator's own API is served at, which is the position a running emulator
/// is in: the published address must be one the client reaching this endpoint can get to.
const ENDPOINT: &str = "https://127.0.0.1:9297";

/// The listener every load balancer below carries, and the port it forwards traffic to — the
/// port the backends serve, so a request the load balancer relays reaches a server that is
/// really there.
const LISTENER_PORT: i32 = 80;

/// The thresholds every health check below is configured with, at the lower bound the two
/// members are modelled with (`@range(min: 2, max: 10)`).
const THRESHOLD: i32 = 2;

/// The directory the distribution's Apache package serves, read off the catalog of servers a
/// guest can install, so this suite cannot drift from the server it is driving — as it reads
/// the page that package ships off the same catalog ([`APACHE_DEFAULT_DOCUMENT`]).
fn package_document_root() -> &'static str {
    service_common::static_web_servers::package_named(APACHE_PACKAGE)
        .unwrap_or_else(|| panic!("the catalog must hold the {APACHE_PACKAGE} package"))
        .document_root
}

/// The name the Amazon Linux family's Apache package is installed under, which is what the
/// user-data script below asks the package manager for.
const APACHE_PACKAGE: &str = "httpd";

/// How long a row waits for the condition it needs — a registration reaching its verdict —
/// before failing. Generous: the verdict is reached as soon as the checks the clock owes the
/// registration have fallen due, and this bound only has to outlast a loaded machine.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How often the wait looks again. The wait is for the CONDITION, never for a span.
const POLL_EVERY: Duration = Duration::from_millis(100);

/// One document a row's backend is asked for through the load balancer: the path, the status
/// the BACKEND answers it with, and the text its body must carry — `None` for a status the
/// backend answers with no body of its own.
struct Document {
    path: &'static str,
    status: u16,
    marker: Option<&'static str>,
}

/// One row: a load balancer, the backend behind it and what that backend serves.
struct Case {
    /// What this row is, as every assertion below names it.
    case: &'static str,
    /// The load balancer's own name, within what `AccessPointName` allows.
    name: &'static str,
    /// `Scheme`, or `None` for a create that names none.
    scheme: Option<&'static str>,
    /// The program the backend's guest runs when it comes up, which is what leaves it
    /// serving.
    user_data: String,
    /// The ping path of the `HealthCheck$Target` the load balancer checks the backend with.
    check_path: &'static str,
    /// The documents the backend holds, asked for through the published address.
    documents: &'static [Document],
}

/// The user data of the EC2 user guide's own web-server tutorial: a `#!` SCRIPT that installs
/// the distribution's Apache package, starts its unit and writes the document the load
/// balancer's health check asks for into the directory that package serves.
fn package_server_script(check_path: &str) -> String {
    let document_root = package_document_root();
    format!(
        "#!/bin/bash\n\
         yum install -y {APACHE_PACKAGE}\n\
         systemctl start {APACHE_PACKAGE}\n\
         echo {SERVED_BODY} > {document_root}{check_path}\n"
    )
}

/// The rows.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a package-installed server from a user-data script",
            name: "pkg-server-script-elb",
            scheme: None,
            user_data: package_server_script("/ping"),
            check_path: "/ping",
            documents: &[
                Document {
                    path: "/ping",
                    status: 200,
                    marker: Some(SERVED_BODY),
                },
                Document {
                    // The page the package itself ships, which the program never wrote: the
                    // answer is the backend's, not this plane's.
                    path: "/",
                    status: 200,
                    marker: Some(APACHE_DEFAULT_DOCUMENT),
                },
                Document {
                    // A status the BACKEND chose, relayed as it stands.
                    path: "/not-held",
                    status: 404,
                    marker: None,
                },
            ],
        },
        Case {
            case: "an interpreter's own server module from a cloud-config",
            name: "module-server-cloudcfg-elb",
            scheme: Some("internal"),
            user_data: serving_user_data(LISTENER_PORT, &["/ok"]),
            check_path: "/ok",
            documents: &[
                Document {
                    path: "/ok",
                    status: 200,
                    marker: Some(SERVED_BODY),
                },
                Document {
                    path: "/not-held",
                    status: 404,
                    marker: None,
                },
            ],
        },
    ]
}

/// One answered data-plane request: the status the client was handed and the body with it.
#[derive(Debug)]
struct Answered {
    status: u16,
    body: String,
}

/// Address the published name as the request's `Host` on the endpoint this emulator's API is
/// served at — what an in-process client that read `DNSName` off the control plane does.
async fn addressed(router: &MultiServiceRouter, dns: &str, path: &str) -> Answered {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("http://{dns}{path}"))
        .header("host", dns)
        .body(bytes::Bytes::new())
        .expect("the data-plane request is well formed");
    let response = router.dispatch(request).await;
    Answered {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).into_owned(),
    }
}

/// DIAL the published address over TCP and speak one HTTP/1.1 request on it, carrying no AWS
/// credential — what a client that holds nothing but `DNSName` does. The connection itself is
/// the harness's one dial ([`super::wire::dial_http`]).
async fn dialled(dns: &str, path: &str) -> Answered {
    let answered = dial_http(dns, dns, path, None).await;
    Answered {
        status: answered.status,
        body: answered.body,
    }
}

/// Create the row's load balancer with one HTTP listener and answer the address it published.
async fn create_load_balancer(router: &MultiServiceRouter, case: &Case) -> String {
    let mut params = vec![
        param("LoadBalancerName", case.name),
        param("Listeners.member.1.Protocol", "HTTP"),
        param(
            "Listeners.member.1.LoadBalancerPort",
            &LISTENER_PORT.to_string(),
        ),
        param("Listeners.member.1.InstancePort", &LISTENER_PORT.to_string()),
        param("AvailabilityZones.member.1", ZONE),
    ];
    if let Some(scheme) = case.scheme {
        params.push(param("Scheme", scheme));
    }
    let created = call(router, REGION, "CreateLoadBalancer", &params).await;
    assert_eq!(
        created.status,
        200,
        "case {:?}: CreateLoadBalancer must answer 200, got {}",
        case.case,
        created.body
    );
    let doc = parse(&created.body);
    kid_text(created.result(&doc), "DNSName")
        .unwrap_or_else(|| panic!("case {:?}: no DNSName in {}", case.case, created.body))
}

/// Configure the health check of the load balancer `name` on the port its backend serves, and
/// register that backend.
async fn configure_and_register(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    check_path: &str,
    instance_id: &str,
) {
    let configured = call(
        router,
        REGION,
        "ConfigureHealthCheck",
        &[
            param("LoadBalancerName", name),
            param(
                "HealthCheck.Target",
                &format!("HTTP:{LISTENER_PORT}{check_path}"),
            ),
            param("HealthCheck.Interval", "5"),
            param("HealthCheck.Timeout", "2"),
            param("HealthCheck.HealthyThreshold", &THRESHOLD.to_string()),
            param("HealthCheck.UnhealthyThreshold", &THRESHOLD.to_string()),
        ],
    )
    .await;
    assert_eq!(
        configured.status, 200,
        "case {case:?}: ConfigureHealthCheck must answer 200, got {}",
        configured.body
    );
    let registered = call(
        router,
        REGION,
        "RegisterInstancesWithLoadBalancer",
        &[
            param("LoadBalancerName", name),
            param("Instances.member.1.InstanceId", instance_id),
        ],
    )
    .await;
    assert_eq!(
        registered.status, 200,
        "case {case:?}: RegisterInstancesWithLoadBalancer must answer 200, got {}",
        registered.body
    );
}

/// The `(State, ReasonCode, Description)` the load balancer `name` reports for `instance_id`
/// now.
async fn reported_health(
    router: &MultiServiceRouter,
    name: &str,
    instance_id: &str,
) -> (String, String, String) {
    let answer = call(
        router,
        REGION,
        "DescribeInstanceHealth",
        &[
            param("LoadBalancerName", name),
            param("Instances.member.1.InstanceId", instance_id),
        ],
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {name:?}: DescribeInstanceHealth must answer 200, got {}",
        answer.body
    );
    let doc = parse(&answer.body);
    let reported = members(answer.result(&doc), "InstanceStates");
    assert_eq!(
        reported.len(),
        1,
        "case {name:?}: one InstanceState per described instance, got {}",
        answer.body
    );
    let member = reported[0];
    (
        kid_text(member, "State").unwrap_or_default(),
        kid_text(member, "ReasonCode").unwrap_or_default(),
        kid_text(member, "Description").unwrap_or_default(),
    )
}

/// Look again until the registration of `instance_id` reports the health a backend that
/// ANSWERS its checks earns, or the deadline passes. The wait is for that condition: how long
/// it takes is the clock's, and nothing here asserts on how long it took.
async fn wait_in_service(router: &MultiServiceRouter, name: &str, instance_id: &str) {
    let expected = (
        HEALTH_IN_SERVICE.state.to_string(),
        HEALTH_IN_SERVICE.reason_code.to_string(),
        HEALTH_IN_SERVICE.description.to_string(),
    );
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    let mut last = reported_health(router, name, instance_id).await;
    while last != expected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {name:?}: the registered backend must reach {expected:?}, last read \
             {last:?}"
        );
        tokio::time::sleep(POLL_EVERY).await;
        last = reported_health(router, name, instance_id).await;
    }
}

/// The `DNSName` `DescribeLoadBalancers` reports for the load balancer `name` — the address a
/// client that did not keep the create's answer reads.
async fn described_dns_name(router: &MultiServiceRouter, name: &str) -> String {
    let described = call(
        router,
        REGION,
        "DescribeLoadBalancers",
        &[param("LoadBalancerNames.member.1", name)],
    )
    .await;
    assert_eq!(
        described.status, 200,
        "case {name:?}: DescribeLoadBalancers must answer 200, got {}",
        described.body
    );
    let doc = parse(&described.body);
    let descriptions = members(described.result(&doc), "LoadBalancerDescriptions");
    assert_eq!(
        descriptions.len(),
        1,
        "case {name:?}: one description per named load balancer, got {}",
        described.body
    );
    kid_text(descriptions[0], "DNSName")
        .unwrap_or_else(|| panic!("case {name:?}: no DNSName in {}", described.body))
}

/// One id out of an EC2 answer: the first element named `tag`, which is how EC2's own
/// ec2Query envelopes carry the id of the resource a create minted.
async fn ec2_id(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
    tag: &str,
) -> String {
    let answer = ec2_call(router, REGION, action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: {action} must answer 200, got {}",
        answer.body
    );
    find(&parse(&answer.body), tag)
        .and_then(Element::text)
        .unwrap_or_else(|| panic!("case {case:?}: no {tag} in {}", answer.body))
        .to_string()
}

/// RULE, over the placement a VPC load balancer is created with: the ONE address this emulator
/// publishes stands for a node the load balancer's name would really carry, so it serves the
/// registered `InService` backend of whichever enabled zone has one — and answers the status
/// it answers for having no capacity while no zone has any.
///
/// Elastic Load Balancing withdraws from a load balancer's name the node of an Availability
/// Zone that has no in-service registered instance, so an address a client resolves never
/// names a node that cannot serve the request. The backend here is launched into the SECOND of
/// the load balancer's subnets — the placement form a VPC load balancer is created with,
/// `Subnets` — so the zone the one published address serves is read off where the in-service
/// instance is rather than fixed to the first subnet's zone.
#[tokio::test]
async fn the_published_address_serves_the_zone_of_a_vpc_load_balancer_that_has_a_backend() {
    const CASE: &str = "a VPC load balancer whose backend is in its second subnet";
    const NAME: &str = "vpc-second-subnet-elb";
    /// The ping path this row's backend holds a document at, which its health check asks for
    /// and its client asks for.
    const CHECK_PATH: &str = "/ping";
    let (router, _engine) = emulator_with_ec2_served_at(ENDPOINT);

    // The estate: a VPC with one subnet per zone, as a public estate is built.
    let vpc = ec2_id(
        &router,
        CASE,
        "CreateVpc",
        &[param("CidrBlock", "10.0.0.0/16")],
        "vpcId",
    )
    .await;
    let mut subnets: Vec<String> = Vec::new();
    for (index, zone) in [ZONE, "us-east-1b"].iter().enumerate() {
        subnets.push(
            ec2_id(
                &router,
                CASE,
                "CreateSubnet",
                &[
                    param("VpcId", &vpc),
                    param("CidrBlock", &format!("10.0.{}.0/24", index + 1)),
                    param("AvailabilityZone", zone),
                ],
                "subnetId",
            )
            .await,
        );
    }

    // The load balancer over BOTH subnets, placed by subnet as a VPC load balancer is.
    let mut params = vec![
        param("LoadBalancerName", NAME),
        param("Listeners.member.1.Protocol", "HTTP"),
        param(
            "Listeners.member.1.LoadBalancerPort",
            &LISTENER_PORT.to_string(),
        ),
        param("Listeners.member.1.InstancePort", &LISTENER_PORT.to_string()),
        param("Scheme", "internet-facing"),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        params.push(param(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let created = call(&router, REGION, "CreateLoadBalancer", &params).await;
    assert_eq!(
        created.status, 200,
        "case {CASE:?}: CreateLoadBalancer must answer 200, got {}",
        created.body
    );
    let doc = parse(&created.body);
    let dns = kid_text(created.result(&doc), "DNSName")
        .unwrap_or_else(|| panic!("case {CASE:?}: no DNSName in {}", created.body));
    assert_published_dns_name(CASE, &dns);

    // Nothing is registered yet: the load balancer has no instance it may send a request to,
    // whichever zone it is in.
    let empty = addressed(&router, &dns, CHECK_PATH).await;
    assert_eq!(
        empty.status, NO_IN_SERVICE_INSTANCE_STATUS,
        "case {CASE:?}, nothing registered: expected the status for no capacity, got {empty:?}"
    );

    // The backend is launched into the SECOND subnet, so its zone is not the load balancer's
    // first.
    let instance_id = ec2_id(
        &router,
        CASE,
        "RunInstances",
        &[
            param("ImageId", "ami-0123456789abcdef0"),
            param("MinCount", "1"),
            param("MaxCount", "1"),
            param("SubnetId", &subnets[1]),
            param(
                "UserData",
                &base64::engine::general_purpose::STANDARD
                    .encode(package_server_script(CHECK_PATH).as_bytes()),
            ),
        ],
        "instanceId",
    )
    .await;
    settle_ec2_transition().await;
    configure_and_register(&router, CASE, NAME, CHECK_PATH, &instance_id).await;
    wait_in_service(&router, NAME, &instance_id).await;

    // The published address is answered out of that backend, by both ways a client that holds
    // it reaches it.
    for (reach, answered) in [
        (
            "addressed on this emulator's endpoint",
            addressed(&router, &dns, CHECK_PATH).await,
        ),
        ("dialled over TCP", dialled(&dns, CHECK_PATH).await),
    ] {
        assert_eq!(
            answered.status, 200,
            "case {CASE:?}, {reach}: the published address must relay the backend's own \
             answer, got {answered:?}"
        );
        assert!(
            answered.body.contains(SERVED_BODY),
            "case {CASE:?}, {reach}: expected the backend's own document, got {answered:?}"
        );
    }
}

/// RULE: the address a load balancer publishes is an address of this emulator the client
/// handed it reaches that load balancer at, and what it is answered there is the registered
/// `InService` backend's OWN status and bytes.
#[tokio::test]
async fn the_published_address_relays_the_registered_backends_own_answer() {
    let (router, _engine) = emulator_with_ec2_served_at(ENDPOINT);
    let cases = cases();

    // Every backend is launched first, so the one state change EC2 owes them all is waited
    // out once rather than once per row.
    let mut backends: Vec<String> = Vec::new();
    for case in &cases {
        backends.push(
            launch_backend(
                &router,
                REGION,
                Some(ZONE),
                case.case,
                Some(case.user_data.as_str()),
            )
            .await,
        );
    }
    settle_ec2_transition().await;

    // Then every load balancer, so the checks their registrations owe fall due alongside one
    // another too.
    let mut published: Vec<String> = Vec::new();
    for (case, instance_id) in cases.iter().zip(&backends) {
        let dns = create_load_balancer(&router, case).await;
        assert_published_dns_name(case.case, &dns);
        configure_and_register(&router, case.case, case.name, case.check_path, instance_id).await;
        published.push(dns);
    }

    for ((case, instance_id), dns) in cases.iter().zip(&backends).zip(&published) {
        // The address a later reader is given is the SAME one the create answered: a client
        // holds one address for a load balancer, however it read it.
        let described = described_dns_name(&router, case.name).await;
        assert_eq!(
            &described, dns,
            "case {:?}: DescribeLoadBalancers must report the published address",
            case.case
        );

        // A registered backend that answers the configured check reaches the one state in
        // which a load balancer sends it traffic, on the clock and without being placed.
        wait_in_service(&router, case.name, instance_id).await;

        for document in case.documents {
            for (reach, answered) in [
                ("addressed on this emulator's endpoint", addressed(&router, dns, document.path).await),
                ("dialled over TCP", dialled(dns, document.path).await),
            ] {
                assert_eq!(
                    answered.status, document.status,
                    "case {:?}, {reach}, {:?}: expected the backend's own status {}, got \
                     {answered:?}",
                    case.case, document.path, document.status
                );
                if let Some(marker) = document.marker {
                    assert!(
                        answered.body.contains(marker.trim()),
                        "case {:?}, {reach}, {:?}: expected a body carrying {marker:?}, got \
                         {answered:?}",
                        case.case,
                        document.path
                    );
                } else {
                    assert!(
                        answered.body.is_empty(),
                        "case {:?}, {reach}, {:?}: a status the backend answers with no \
                         document of its own carries no body, got {answered:?}",
                        case.case,
                        document.path
                    );
                }
            }
        }
    }
}
