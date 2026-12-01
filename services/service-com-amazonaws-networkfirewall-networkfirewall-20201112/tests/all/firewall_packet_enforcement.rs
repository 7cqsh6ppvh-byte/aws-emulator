// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a firewall ENFORCES on the packets routed through its endpoint.
//!
//! RULE under test: a packet that follows a route naming a firewall endpoint as its target
//! crosses that firewall and is evaluated against the policy attached to it — the stateless
//! rules and, for a packet they forward (`aws:forward_to_sfe`), the stateful rules of the
//! referenced rule groups, where a matched rule's action decides it (`DROP` and `REJECT` stop
//! the packet, `PASS` and `ALERT` leave it on its way) and a packet no rule matches takes the
//! policy's own default actions. A packet whose route names no firewall endpoint is evaluated
//! against nothing.
//!
//! The only client that can OBSERVE a packet-level decision is one inside the network, so the
//! end-to-end test drives it the way the service is used: two instances of the account, a
//! firewall endpoint named in the route tables between their subnets, and the workload's own
//! user-data program probing the target's ports and reporting what it found on its console.
//! Amazon EC2 is mounted beside Network Firewall on one engine, because the VPC, the subnets,
//! the route tables, the endpoint and the instances are all ITS resources.
//!
//! The suites are tables: each row is one input in the class the rule covers, and every
//! assertion names its row and the actual value.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::{availability_zones, string_at, Harness, REGION};

/// How long a test waits for a CONDITION the clock owes before giving up. Far above the spans
/// the emulator owes a firewall and a guest, because what each wait below loops on is the state
/// the emulator reports, never an elapsed time.
const CONDITION_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The address range the test's VPC holds.
const VPC_CIDR: &str = "10.99.0.0/16";

/// The subnet the firewall's own endpoint is instantiated in.
const FIREWALL_CIDR: &str = "10.99.0.0/24";

/// The subnet the probing instance sits in, whose route table sends its traffic through the
/// firewall endpoint.
const WORKLOAD_CIDR: &str = "10.99.1.0/24";

/// The subnet the probed instance sits in.
const TARGET_CIDR: &str = "10.99.2.0/24";

/// The subnet of an instance whose route table names NO firewall endpoint, which is the control
/// for the rule: nothing filters its packets.
const BYPASS_CIDR: &str = "10.99.3.0/24";

/// The address the probed instance's own interface answers at.
const TARGET_ADDRESS: &str = "10.99.2.10";

/// The port the probed instance serves and the stateful rule DROPS.
const BLOCKED_PORT: i32 = 8080;

/// The other port it serves, which no rule names.
const OPEN_PORT: i32 = 8081;

/// A port nothing of the probed instance listens on, which no rule names either.
const CLOSED_PORT: i32 = 9090;

/// One probe of one port, as the workload's program reports it.
const ALLOWED: &str = "ALLOWED";
const BLOCKED: &str = "BLOCKED";

/// The `Protocol` a stateful rule header names TCP by
/// (`smithy_query(query="shape",shape="StatefulRuleProtocol")`).
const TCP: &str = "TCP";

/// One network the test builds, as Amazon EC2 minted it.
struct Network {
    vpc_id: String,
    firewall_subnet: String,
    workload_subnet: String,
    target_subnet: String,
    bypass_subnet: String,
    security_group_id: String,
}

/// Create the test's network in `ec2`: the VPC, its four subnets and a security group that
/// admits every TCP connection inside the VPC, so the security groups are not what decides any
/// row below.
async fn create_network(ec2: &::aws_sdk_ec2::Client, case: &str) -> Network {
    let created = ec2
        .create_vpc()
        .cidr_block(VPC_CIDR)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must create the VPC: {error:?}"));
    let vpc_id = created
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must report the VPC it minted"))
        .to_string();
    let zones = availability_zones(ec2, case).await;
    let zone = zones
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: {REGION} must have an Availability Zone"))
        .clone();
    let mut subnets: Vec<String> = Vec::new();
    for cidr in [FIREWALL_CIDR, WORKLOAD_CIDR, TARGET_CIDR, BYPASS_CIDR] {
        let created = ec2
            .create_subnet()
            .vpc_id(&vpc_id)
            .cidr_block(cidr)
            .availability_zone(&zone)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: EC2 must create the subnet {cidr}: {error:?}")
            });
        subnets.push(
            created
                .subnet()
                .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: CreateSubnet must report the subnet it minted")
                })
                .to_string(),
        );
    }
    let group = ec2
        .create_security_group()
        .vpc_id(&vpc_id)
        .group_name(format!("probe-{}", subnets.len()))
        .description("every TCP connection inside the VPC")
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must create the security group: {error:?}")
        });
    let security_group_id = group
        .group_id()
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateSecurityGroup must report the group it minted")
        })
        .to_string();
    for (is_egress, description) in [(false, "inbound"), (true, "outbound")] {
        let permission = ::aws_sdk_ec2::types::IpPermission::builder()
            .ip_protocol("tcp")
            .from_port(0)
            .to_port(65_535)
            .ip_ranges(
                ::aws_sdk_ec2::types::IpRange::builder()
                    .cidr_ip(VPC_CIDR)
                    .build(),
            )
            .build();
        let authorized = if is_egress {
            ec2.authorize_security_group_egress()
                .group_id(&security_group_id)
                .ip_permissions(permission)
                .send()
                .await
                .map(|_| ())
                .map_err(|error| format!("{error:?}"))
        } else {
            ec2.authorize_security_group_ingress()
                .group_id(&security_group_id)
                .ip_permissions(permission)
                .send()
                .await
                .map(|_| ())
                .map_err(|error| format!("{error:?}"))
        };
        authorized.unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must admit {description} TCP in the VPC: {error}")
        });
    }
    Network {
        vpc_id,
        firewall_subnet: subnets[0].clone(),
        workload_subnet: subnets[1].clone(),
        target_subnet: subnets[2].clone(),
        bypass_subnet: subnets[3].clone(),
        security_group_id,
    }
}

/// Create a STATEFUL rule group named `name` whose only rule takes `action` on TCP traffic to
/// `destination` port `port`, and answer its ARN.
async fn create_stateful_rule_group(
    harness: &Harness,
    case: &str,
    name: &str,
    action: &str,
    destination: &str,
    port: &str,
) -> String {
    let (status, body) = harness
        .call(
            "CreateRuleGroup",
            &json!({
                "RuleGroupName": name,
                "Type": "STATEFUL",
                "Capacity": 100,
                "RuleGroup": {
                    "RulesSource": {
                        "StatefulRules": [{
                            "Action": action,
                            "Header": {
                                "Protocol": TCP,
                                "Source": "ANY",
                                "SourcePort": "ANY",
                                "Direction": "FORWARD",
                                "Destination": destination,
                                "DestinationPort": port,
                            },
                            "RuleOptions": [{ "Keyword": "sid", "Settings": ["1"] }],
                        }],
                    },
                },
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRuleGroup must be served, got {status} {body:?}"
    );
    string_at(&body, &["RuleGroupResponse", "RuleGroupArn"]).to_string()
}

/// Create a firewall named `name` on `subnet_id`, through a policy whose stateless default
/// actions are `stateless_defaults` and which references `rule_group_arns`; answer the id of
/// the endpoint it instantiated once it reports `READY`.
async fn create_firewall(
    harness: &Harness,
    case: &str,
    name: &str,
    vpc_id: &str,
    subnet_id: &str,
    stateless_defaults: &[&str],
    rule_group_arns: &[String],
) -> String {
    let references: Vec<Value> = rule_group_arns
        .iter()
        .map(|arn| json!({ "ResourceArn": arn }))
        .collect();
    let (status, body) = harness
        .call(
            "CreateFirewallPolicy",
            &json!({
                "FirewallPolicyName": name,
                "FirewallPolicy": {
                    "StatelessDefaultActions": stateless_defaults,
                    "StatelessFragmentDefaultActions": stateless_defaults,
                    "StatefulRuleGroupReferences": references,
                },
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateFirewallPolicy must be served, got {status} {body:?}"
    );
    let policy_arn = string_at(&body, &["FirewallPolicyResponse", "FirewallPolicyArn"]).to_string();
    let (status, body) = harness
        .call(
            "CreateFirewall",
            &json!({
                "FirewallName": name,
                "FirewallPolicyArn": policy_arn,
                "VpcId": vpc_id,
                "SubnetMappings": [{ "SubnetId": subnet_id }],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateFirewall must be served, got {status} {body:?}"
    );
    let firewall_arn = string_at(&body, &["Firewall", "FirewallArn"]).to_string();
    ready_endpoint(harness, case, &firewall_arn).await
}

/// Poll `DescribeFirewall` until the firewall reports `READY`, and answer the endpoint id its
/// one attachment carries.
async fn ready_endpoint(harness: &Harness, case: &str, firewall_arn: &str) -> String {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, body) = harness
            .call("DescribeFirewall", &json!({ "FirewallArn": firewall_arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeFirewall must be served, got {status} {body:?}"
        );
        let state = body
            .get("FirewallStatus")
            .and_then(|status| status.get("Status"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if state == "READY" {
            let sync_states = body
                .get("FirewallStatus")
                .and_then(|status| status.get("SyncStates"))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("case {case:?}: a READY firewall reports SyncStates"));
            let endpoint = sync_states
                .values()
                .filter_map(|sync_state| sync_state.get("Attachment"))
                .filter_map(|attachment| attachment.get("EndpointId"))
                .filter_map(Value::as_str)
                .next()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a READY attachment reports its EndpointId")
                });
            return endpoint.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the firewall never reported READY, it reports {state:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a route table for `subnet_id` and, where `through_endpoint` names one, a route
/// sending `destination_cidr` through that firewall endpoint.
async fn route_subnet(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    vpc_id: &str,
    subnet_id: &str,
    destination_cidr: &str,
    through_endpoint: Option<&str>,
) {
    let created = ec2
        .create_route_table()
        .vpc_id(vpc_id)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must create a route table: {error:?}"));
    let route_table_id = created
        .route_table()
        .and_then(::aws_sdk_ec2::types::RouteTable::route_table_id)
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateRouteTable must report the table it minted")
        })
        .to_string();
    ec2.associate_route_table()
        .route_table_id(&route_table_id)
        .subnet_id(subnet_id)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must associate {subnet_id} with its table: {error:?}")
        });
    if let Some(endpoint_id) = through_endpoint {
        ec2.create_route()
            .route_table_id(&route_table_id)
            .destination_cidr_block(destination_cidr)
            .vpc_endpoint_id(endpoint_id)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: EC2 must route {destination_cidr} through {endpoint_id}: \
                     {error:?}"
                )
            });
    }
}

/// The image every instance of these tests is launched from: one Amazon publishes, as EC2
/// reports them.
async fn published_image(ec2: &::aws_sdk_ec2::Client, case: &str) -> String {
    let described = ec2
        .describe_images()
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must list its images: {error:?}"));
    described
        .images()
        .iter()
        .filter_map(::aws_sdk_ec2::types::Image::image_id)
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: EC2 must publish an image to launch from"))
        .to_string()
}

/// Launch one instance in `subnet_id` carrying `user_data` as its own boot program, and answer
/// its id.
async fn launch(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    image_id: &str,
    subnet_id: &str,
    security_group_id: &str,
    private_address: Option<&str>,
    user_data: &str,
) -> String {
    let mut request = ec2
        .run_instances()
        .image_id(image_id)
        .instance_type(::aws_sdk_ec2::types::InstanceType::T3Micro)
        .min_count(1)
        .max_count(1)
        .subnet_id(subnet_id)
        .security_group_ids(security_group_id)
        .user_data(::aws_smithy_types::base64::encode(user_data));
    if let Some(address) = private_address {
        request = request.private_ip_address(address);
    }
    let launched = request.send().await.unwrap_or_else(|error| {
        panic!("case {case:?}: EC2 must launch an instance in {subnet_id}: {error:?}")
    });
    launched
        .instances()
        .iter()
        .filter_map(::aws_sdk_ec2::types::Instance::instance_id)
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report the instance it minted"))
        .to_string()
}

/// The boot program of the probed instance: it serves the two ports a probe asks about, with
/// the interpreter's own HTTP server module.
fn target_program() -> String {
    format!(
        "#!/bin/bash\npython3 -m http.server {BLOCKED_PORT}\n\
         python3 -m http.server {OPEN_PORT}\n"
    )
}

/// The boot program of a probing instance: it opens a connection to each port of
/// [`TARGET_ADDRESS`] and reports on its own console whether that port was reachable.
fn probe_program(ports: &[i32]) -> String {
    let mut program = String::from("#!/bin/bash\n");
    for port in ports {
        program.push_str(&format!(
            "nc -z {TARGET_ADDRESS} {port} && echo PORT-{port}={ALLOWED} || \
             echo PORT-{port}={BLOCKED}\n"
        ));
    }
    program
}

/// Poll the console of `instance_id` until it reports every port of `ports`, and answer what it
/// reported for each.
async fn probed_ports(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    instance_id: &str,
    ports: &[i32],
) -> BTreeMap<i32, String> {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let output = ec2
            .get_console_output()
            .instance_id(instance_id)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: EC2 must serve the console of {instance_id}: {error:?}")
            });
        let console = output
            .output()
            .map(|encoded| {
                String::from_utf8_lossy(
                    &::aws_smithy_types::base64::decode(encoded).unwrap_or_default(),
                )
                .into_owned()
            })
            .unwrap_or_default();
        let reported: BTreeMap<i32, String> = ports
            .iter()
            .filter_map(|port| {
                for verdict in [ALLOWED, BLOCKED] {
                    if console.contains(&format!("PORT-{port}={verdict}")) {
                        return Some((*port, verdict.to_string()));
                    }
                }
                None
            })
            .collect();
        if reported.len() == ports.len() {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the probe never reported every port of {ports:?}; it reported \
             {reported:?} and its console is {console:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a packet routed through a firewall endpoint is evaluated against the policy attached
/// to that firewall — the stateful `DROP` rule stops the port it names and leaves every other
/// port of the same host alone — and a packet whose route names no firewall endpoint is
/// evaluated against nothing.
#[tokio::test]
async fn a_stateful_drop_rule_stops_the_port_it_names_on_the_routed_path() {
    let case = "a stateful DROP rule on one port of one host";
    let harness = Harness::with_ec2();
    let ec2 = harness.ec2();
    let network = create_network(&ec2, case).await;
    let rule_group = create_stateful_rule_group(
        &harness,
        case,
        "drops-8080",
        "DROP",
        &format!("{TARGET_ADDRESS}/32"),
        &BLOCKED_PORT.to_string(),
    )
    .await;
    let endpoint_id = create_firewall(
        &harness,
        case,
        "enforcing",
        &network.vpc_id,
        &network.firewall_subnet,
        &["aws:forward_to_sfe"],
        &[rule_group],
    )
    .await;
    // The workload's and the target's traffic for each other crosses the endpoint; the bypass
    // subnet's table names no endpoint at all, so its instance's packets cross no firewall.
    route_subnet(
        &ec2,
        case,
        &network.vpc_id,
        &network.workload_subnet,
        TARGET_CIDR,
        Some(&endpoint_id),
    )
    .await;
    route_subnet(
        &ec2,
        case,
        &network.vpc_id,
        &network.target_subnet,
        WORKLOAD_CIDR,
        Some(&endpoint_id),
    )
    .await;
    route_subnet(
        &ec2,
        case,
        &network.vpc_id,
        &network.bypass_subnet,
        TARGET_CIDR,
        None,
    )
    .await;

    let image_id = published_image(&ec2, case).await;
    // The probed instance first, so the clock brings its guest up before the probes run.
    let target = launch(
        &ec2,
        case,
        &image_id,
        &network.target_subnet,
        &network.security_group_id,
        Some(TARGET_ADDRESS),
        &target_program(),
    )
    .await;
    let probed = [BLOCKED_PORT, OPEN_PORT, CLOSED_PORT];
    let workload = launch(
        &ec2,
        case,
        &image_id,
        &network.workload_subnet,
        &network.security_group_id,
        None,
        &probe_program(&probed),
    )
    .await;
    let bypass = launch(
        &ec2,
        case,
        &image_id,
        &network.bypass_subnet,
        &network.security_group_id,
        None,
        &probe_program(&[BLOCKED_PORT, OPEN_PORT]),
    )
    .await;
    assert_ne!(
        target, workload,
        "case {case:?}: expected two instances, got one id twice"
    );

    // (the case, the port, what the probe through the firewall endpoint must report)
    let rows: &[(&str, i32, &str)] = &[
        ("the port the DROP rule names", BLOCKED_PORT, BLOCKED),
        ("another served port of the same host", OPEN_PORT, ALLOWED),
        ("a port nothing of that host serves", CLOSED_PORT, BLOCKED),
    ];
    let reported = probed_ports(&ec2, case, &workload, &probed).await;
    for (row, port, expected) in rows {
        let read = reported.get(port).cloned().unwrap_or_default();
        assert_eq!(
            read, *expected,
            "case {row:?}: expected tcp/{port} to be {expected}, got {read:?}"
        );
    }

    // The control: the same two ports probed from a subnet whose route table names no firewall
    // endpoint are both reachable, so what blocked one of them above is the firewall and not
    // the host, the security groups or the port.
    let unfiltered = probed_ports(&ec2, case, &bypass, &[BLOCKED_PORT, OPEN_PORT]).await;
    for port in [BLOCKED_PORT, OPEN_PORT] {
        let read = unfiltered.get(&port).cloned().unwrap_or_default();
        assert_eq!(
            read, ALLOWED,
            "case \"no firewall endpoint on the route\": expected tcp/{port} to be {ALLOWED}, \
             got {read:?}"
        );
    }
}
