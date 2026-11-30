// SPDX-License-Identifier: CC0-1.0

//! Every ARM of an Amazon ElastiCache slow-log delivery, driven end to end by the only client a
//! cache placed in a VPC of the account has: a function attached to that VPC.
//!
//! RULE: each status a cache's slow-log delivery flow reports reaches its TERMINAL value within
//! the span the service's own clock owes it, so a client that polls `DescribeCacheClusters`
//! converges — `CacheClusterStatus` `creating` then `available`, a newly asked-for
//! `LogDeliveryConfiguration` `enabling` then `active`, one a request asks for no longer off
//! `active`, and one asked for again `active` again — and while a configuration is active the
//! cache delivers, into the CloudWatch Logs group it names, a record of every command its engine
//! recorded, naming the address the client that issued it reached the cache FROM and the name
//! that client gave itself.
//!
//! The rows span what the rule generalises over: the ARM the command was issued on (an active
//! delivery, one being withdrawn, one asked for again), which is what decides whether the
//! destination carries a record of it, and the command issued on each arm (a different read-only
//! verb per arm, so a record is matched by what it names rather than by its position).
//!
//! Only a cross-service suite can pin this: Amazon EC2 owns the VPC, its subnets and the address
//! of the interface Lambda stands up for the function, Amazon ElastiCache opens the cache's socket
//! and records what its engine executed, Lambda runs the handler that dials it, and CloudWatch
//! Logs holds what was delivered — over ONE engine, exactly as `core/router/src/lib.rs` mounts
//! them.
//!
//! What the sibling suites pin, and what this one adds: `elasticache_slow_log_delivery_to_cloudwatch_logs`
//! drives the threshold, depth and `LogFormat` axes over a session opened in this process;
//! `elasticache_slow_log_delivery_stops_and_resumes` drives the three arms over that same
//! in-process session; `elasticache_slow_log_names_its_in_vpc_client` and
//! `elasticache_slow_log_client_for_every_attachment` pin WHO one record of an active delivery
//! names. This suite is the two halves TOGETHER — the arms as the only reachable client issues
//! them — over the shape a cache carries in practice: an engine port the create names itself, a
//! subnet group spanning the VPC's subnets, and a security group admitting the VPC's own range on
//! that port.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::elasticache_slow_log_delivery_to_cloudwatch_logs::{elasticache, logs, params};
use super::elasticache_slow_log_names_its_in_vpc_client::{
    cloudformation, ec2, lambda, PROBE_HANDLER,
};
use super::query_wire::{block_of, element, elements, opt_element};

/// The network the cache and its client both sit in, and the two subnets the cache's subnet
/// group spans.
const VPC_CIDR: &str = "10.37.0.0/16";
/// See [`VPC_CIDR`]: `(the subnet's own range, the zone it is in)`.
const SUBNETS: [(&str, &str); 2] = [("10.37.1.0/24", "us-west-2a"), ("10.37.2.0/24", "us-west-2b")];

/// The port the create names as the one the cache's nodes accept connections on, which is the
/// port the inbound rule guarding them names too.
const CACHE_PORT: &str = "6379";

/// The resources this suite creates.
const SECURITY_GROUP: &str = "xsvc-ec-arms-group";
/// See [`SECURITY_GROUP`].
const SUBNET_GROUP: &str = "xsvc-ec-arms-subnets";
/// See [`SECURITY_GROUP`].
const PARAMETER_GROUP: &str = "xsvc-ec-arms-parameters";
/// See [`SECURITY_GROUP`].
const CLUSTER: &str = "xsvc-ec-arms-cluster";
/// See [`SECURITY_GROUP`].
const LOG_GROUP: &str = "/aws/elasticache/xsvc-ec-arms";
/// See [`SECURITY_GROUP`].
const STACK: &str = "xsvc-ec-arms-probe";
/// See [`SECURITY_GROUP`].
const EXEC_ROLE: &str = "xsvc-ec-arms-exec";
/// See [`SECURITY_GROUP`].
const FUNCTION: &str = "xsvc-ec-arms-fn";

/// The parameter-group family of the version line the cluster runs — one of
/// `CacheParameterGroupFamily`'s own valid values.
const FAMILY: &str = "redis7";

/// The threshold the cluster's parameter group states for `slowlog-log-slower-than`: the bottom
/// of that parameter's published range, which records every command.
const EVERY_COMMAND: &str = "0";

/// The depth it states for `slowlog-max-len`, which is deeper than this suite records.
const DEPTH: &str = "1000";

/// The `CacheClusterStatus` the create answers with, and the one the clock owes it.
const CREATING: &str = "creating";
/// See [`CREATING`].
const AVAILABLE: &str = "available";

/// The `LogDeliveryConfigurationStatus` a newly asked-for delivery answers with, and the one the
/// clock owes it.
const ENABLING: &str = "enabling";
/// See [`ENABLING`].
const ACTIVE: &str = "active";

/// The `StackStatus` the probe stack must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// How long one invocation is given, as the function's own `Timeout`, and the memory it is
/// configured with. Both generous: what is under test is what the cache records of the handler's
/// connection, never how fast an interpreter gets through one run.
const FUNCTION_TIMEOUT: u64 = 120;
/// See [`FUNCTION_TIMEOUT`].
const FUNCTION_MEMORY: u64 = 3_008;

/// How often to look while waiting for work a service's own clock owes, and how long to keep
/// looking. Nothing here sleeps for a fixed span: every wait is for the CONDITION, and the
/// deadline is generous — far past what any step of this suite takes — so a loaded host cannot
/// decide the outcome.
const LOOK: Duration = Duration::from_millis(50);
/// See [`LOOK`].
const DEADLINE: Duration = Duration::from_secs(240);

/// The key every arm's command reads, and the value written under it.
const KEY: &str = "slowlog:arms";
/// See [`KEY`].
const VALUE: &str = "written-inside-the-vpc";

/// The name the client gives itself on the last arm, which is what a record of its commands
/// states as `ClientName` — "empty only when the client set none".
const CLIENT_NAME: &str = "slowlog-arms-prober";

/// The members a delivered slow-log record carries, as ElastiCache's log-delivery documentation
/// states them for the `json` `LogFormat`
/// (<https://docs.aws.amazon.com/AmazonElastiCache/latest/dg/Log_Delivery.html>).
const RECORD_MEMBERS: &[&str] = &[
    "CacheClusterId",
    "CacheNodeId",
    "Id",
    "Timestamp",
    "Duration (us)",
    "Command",
    "ClientAddress",
    "ClientName",
];

/// The network the cache and the function share, minted by EC2 itself.
struct Network {
    subnets: Vec<String>,
    group: String,
}

/// Create that network through EC2's own operations: a VPC, both subnets of it, and a group whose
/// inbound rule admits the VPC's own range on the cache's engine port.
async fn ec2_network(router: &MultiServiceRouter) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNETS {
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", vpc.as_str()),
                ("GroupName", SECURITY_GROUP),
                ("GroupDescription", "the group of the cache and its client"),
            ],
        )
        .await,
        "groupId",
    );
    // The inbound rule that admits the cache's client: a cache placed in the account's VPC is
    // reached through an interface this group governs, and a connection no inbound rule of it
    // admits is dropped rather than served. The source is the VPC's OWN range — how a client
    // admits everything it runs in that VPC to its cache — and the port is the one the create
    // names as the one the cache's nodes accept connections on.
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", CACHE_PORT),
            ("IpPermissions.1.ToPort", CACHE_PORT),
            ("IpPermissions.1.IpRanges.1.CidrIp", VPC_CIDR),
        ],
    )
    .await;
    Network { subnets, group }
}

/// The log-delivery configuration the create and the re-enable ask for, as the form-encoded
/// members of one `LogDeliveryConfigurationRequest`.
fn asked_configuration(enabled: &str) -> Vec<(String, String)> {
    let prefix = "LogDeliveryConfigurations.LogDeliveryConfigurationRequest.1";
    vec![
        (format!("{prefix}.LogType"), "slow-log".to_string()),
        (
            format!("{prefix}.DestinationType"),
            "cloudwatch-logs".to_string(),
        ),
        (
            format!("{prefix}.DestinationDetails.CloudWatchLogsDetails.LogGroup"),
            LOG_GROUP.to_string(),
        ),
        (format!("{prefix}.LogFormat"), "json".to_string()),
        (format!("{prefix}.Enabled"), enabled.to_string()),
    ]
}

/// Create the log group, the parameter group that records every command, the cache subnet group
/// over both subnets and the cluster that delivers its slow log — and answer what the CREATE
/// reported, which is the transient pair a polling client starts from.
async fn created_cache(router: &MultiServiceRouter, network: &Network) -> String {
    logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
        "setup",
    )
    .await;
    elasticache(
        router,
        "CreateCacheParameterGroup",
        &params(&[
            ("CacheParameterGroupName", PARAMETER_GROUP),
            ("CacheParameterGroupFamily", FAMILY),
            ("Description", "records every command"),
        ]),
    )
    .await
    .served("setup");
    elasticache(
        router,
        "ModifyCacheParameterGroup",
        &params(&[
            ("CacheParameterGroupName", PARAMETER_GROUP),
            (
                "ParameterNameValues.ParameterNameValue.1.ParameterName",
                "slowlog-log-slower-than",
            ),
            (
                "ParameterNameValues.ParameterNameValue.1.ParameterValue",
                EVERY_COMMAND,
            ),
            (
                "ParameterNameValues.ParameterNameValue.2.ParameterName",
                "slowlog-max-len",
            ),
            (
                "ParameterNameValues.ParameterNameValue.2.ParameterValue",
                DEPTH,
            ),
        ]),
    )
    .await
    .served("setup");
    let mut subnet_group = params(&[
        ("CacheSubnetGroupName", SUBNET_GROUP),
        ("CacheSubnetGroupDescription", "the cache's own subnets"),
    ]);
    for (index, subnet) in network.subnets.iter().enumerate() {
        subnet_group.push((
            format!("SubnetIds.SubnetIdentifier.{}", index + 1),
            subnet.clone(),
        ));
    }
    elasticache(router, "CreateCacheSubnetGroup", &subnet_group)
        .await
        .served("setup");
    let mut create = params(&[
        ("CacheClusterId", CLUSTER),
        ("Engine", "redis"),
        ("CacheNodeType", "cache.t3.micro"),
        ("NumCacheNodes", "1"),
        ("Port", CACHE_PORT),
        ("CacheSubnetGroupName", SUBNET_GROUP),
        ("CacheParameterGroupName", PARAMETER_GROUP),
        ("SecurityGroupIds.SecurityGroupId.1", network.group.as_str()),
    ]);
    create.extend(asked_configuration("true"));
    elasticache(router, "CreateCacheCluster", &create)
        .await
        .served("the create of a cache that delivers its slow log")
}

/// What `DescribeCacheClusters` reports for the cluster right now, read with its node detail
/// exactly as a client reads the endpoint.
async fn described(router: &MultiServiceRouter, case: &str) -> String {
    elasticache(
        router,
        "DescribeCacheClusters",
        &params(&[("CacheClusterId", CLUSTER), ("ShowCacheNodeInfo", "true")]),
    )
    .await
    .served(case)
}

/// The `LogDeliveryConfiguration$Status` the cluster reports for its slow-log configuration, and
/// `None` once the cache carries no configuration for that log type at all.
fn configuration_status(body: &str) -> Option<String> {
    block_of(body, "LogDeliveryConfigurations").and_then(|block| opt_element(block, "Status"))
}

/// Poll the cluster until `settled` holds of what it reports, and answer that reading.
async fn awaited<F>(router: &MultiServiceRouter, case: &str, what: &str, settled: F) -> String
where
    F: Fn(&str) -> bool,
{
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        let body = described(router, case).await;
        if settled(&body) {
            return body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {what}, last reported CacheClusterStatus {:?} with slow-log \
             configuration status {:?}",
            opt_element(&body, "CacheClusterStatus"),
            configuration_status(&body),
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The template the suite deploys: the execution role, and the probe function ATTACHED to the
/// cache's own VPC, over both of its subnets. The inline source is archived into the deployment
/// package by CloudFormation, which is how a function whose handler is written here comes to
/// exist.
fn stack_template(network: &Network) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ExecRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": EXEC_ROLE,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "probe-grants",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
                                    "logs:CreateLogGroup",
                                    "logs:CreateLogStream",
                                    "logs:PutLogEvents",
                                    "ec2:CreateNetworkInterface",
                                    "ec2:DescribeNetworkInterfaces",
                                    "ec2:DeleteNetworkInterface",
                                ],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Probe": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ExecRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "VpcConfig": {
                        "SubnetIds": network.subnets,
                        "SecurityGroupIds": [network.group],
                    },
                    "Code": {"ZipFile": PROBE_HANDLER},
                },
            },
        },
    })
    .to_string()
}

/// Deploy the stack and wait for `CREATE_COMPLETE`, then for Lambda to report the function
/// `Active`.
async fn deployed_probe(router: &MultiServiceRouter, network: &Network) {
    let template = stack_template(network);
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack({STACK:?}) must be accepted, got {status} with {answered}"
    );
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK:?}) must succeed, got {status} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE {
            break;
        }
        assert!(
            reported.ends_with("_IN_PROGRESS"),
            "setup: the stack must reach {CREATE_COMPLETE}, got {reported}"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "setup: the stack must reach {CREATE_COMPLETE}, last reported {reported}"
        );
        tokio::time::sleep(LOOK).await;
    }
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        let (_, _, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            &[],
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "setup: Lambda must report {FUNCTION:?} Active, last reported {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The private addresses Amazon EC2 holds for the interfaces Lambda stood up for the probe
/// function: one per subnet of the function's own VPC configuration.
async fn function_interface_addresses(
    router: &MultiServiceRouter,
    network: &Network,
) -> BTreeSet<String> {
    let (held, seen) = held_interfaces(router).await;
    assert_eq!(
        held.len(),
        SUBNETS.len(),
        "setup: EC2 must hold one interface of {FUNCTION:?} per subnet of its configuration \
         ({:?}), got {held:?} out of {seen:?}",
        network.subnets,
    );
    held
}

/// The addresses EC2 holds for the probe function's interfaces, and a reading of every
/// interface the inventory holds.
async fn held_interfaces(router: &MultiServiceRouter) -> (BTreeSet<String>, Vec<String>) {
    let mut held = BTreeSet::new();
    let mut seen: Vec<String> = Vec::new();
    let listed = ec2(router, "DescribeNetworkInterfaces", &[]).await;
    for id in elements(&listed, "networkInterfaceId") {
        // One interface at a time: an ec2Query answer nests `<item>` lists inside each
        // interface, so a reader that split the whole answer would tear one into several.
        let described = ec2(
            router,
            "DescribeNetworkInterfaces",
            &[("NetworkInterfaceId.1", id.as_str())],
        )
        .await;
        let description = opt_element(&described, "description").unwrap_or_default();
        let address = opt_element(&described, "privateIpAddress").unwrap_or_default();
        let subnet = opt_element(&described, "subnetId").unwrap_or_default();
        seen.push(format!("{id} in {subnet}: {description:?} at {address}"));
        if description.contains(FUNCTION) {
            held.insert(address);
        }
    }
    (held, seen)
}

/// Run `commands` on the cache's published endpoint from INSIDE the VPC, through the function
/// attached to it, and answer the replies it reported.
async fn issued(
    router: &MultiServiceRouter,
    case: &str,
    host: &str,
    port: &str,
    commands: &[&[&str]],
) -> Value {
    let payload = json!({
        "host": host,
        "port": port.parse::<u64>().unwrap_or_default(),
        "commands": commands,
    });
    let (status, headers, report) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
        payload.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocation must be served, got {status} with {report}"
    );
    assert_eq!(
        headers.get("x-amz-function-error").map(|_| "raised"),
        None,
        "case {case:?}: the handler must run to completion, got {report}"
    );
    assert_eq!(
        report["ok"],
        json!(true),
        "case {case:?}: the handler must reach the address the cache published, got {report}"
    );
    report
}

/// The records the destination log group holds, parsed as the configuration's `json` `LogFormat`
/// renders them.
async fn delivered_records(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let answer = logs(
        router,
        "FilterLogEvents",
        json!({ "logGroupName": LOG_GROUP }),
        case,
    )
    .await;
    answer["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|event| {
            let message = event["message"].as_str()?;
            Some(serde_json::from_str(message).unwrap_or_else(|error| {
                panic!("case {case:?}: a record delivered as JSON parses as one, got {error} in {message:?}")
            }))
        })
        .collect()
}

/// Poll the destination group until it carries a record naming `command`, and answer it.
async fn awaited_record(router: &MultiServiceRouter, case: &str, command: &str) -> Value {
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        let records = delivered_records(router, case).await;
        if let Some(found) = records
            .iter()
            .find(|record| record["Command"].as_str() == Some(command))
        {
            return found.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the group must carry a record naming {command:?}, got {records:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The `(address, port)` of the client a record names, as `ClientAddress` states one.
fn client_of(record: &Value, case: &str) -> (String, u16) {
    let stated = record["ClientAddress"].as_str().unwrap_or_default();
    let (address, port) = stated.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: ClientAddress must be <address>:<port>, got {stated:?}")
    });
    let port = port.parse::<u16>().unwrap_or_else(|_| {
        panic!("case {case:?}: ClientAddress must carry a port, got {stated:?}")
    });
    (address.to_string(), port)
}

#[tokio::test]
async fn every_arm_of_a_slow_log_delivery_is_observable_from_the_caches_own_vpc() {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request.
    router.set_request_authentication(false);

    let network = ec2_network(&router).await;
    let created = created_cache(&router, &network).await;
    deployed_probe(&router, &network).await;

    // The TRANSIENT pair the create answers with: the cluster is coming up, and the delivery it
    // asked for is being set up. A client that polls starts from here.
    assert_eq!(
        opt_element(&created, "CacheClusterStatus").as_deref(),
        Some(CREATING),
        "the create must answer the status a cluster coming up is in, got {created}"
    );
    assert_eq!(
        configuration_status(&created).as_deref(),
        Some(ENABLING),
        "the create must answer the status a newly asked-for delivery is in, got {created}"
    );

    // ... and both reach their terminal value, which is what makes the flow gradable at all.
    let settled = awaited(
        &router,
        "a cache whose slow-log delivery was asked for at the create",
        "the cluster must reach available with its slow-log delivery active",
        |body| {
            opt_element(body, "CacheClusterStatus").as_deref() == Some(AVAILABLE)
                && configuration_status(body).as_deref() == Some(ACTIVE)
        },
    )
    .await;
    let configuration = block_of(&settled, "LogDeliveryConfigurations")
        .unwrap_or_else(|| panic!("the settled cluster must report its configuration, got {settled}"));
    assert_eq!(
        (
            opt_element(configuration, "LogType"),
            opt_element(configuration, "DestinationType"),
            opt_element(configuration, "LogGroup"),
            opt_element(configuration, "LogFormat"),
        ),
        (
            Some("slow-log".to_string()),
            Some("cloudwatch-logs".to_string()),
            Some(LOG_GROUP.to_string()),
            Some("json".to_string()),
        ),
        "the settled configuration must report what the create asked for, got {configuration}"
    );
    let nodes = block_of(&settled, "CacheNodes")
        .unwrap_or_else(|| panic!("an available cluster must report its node, got {settled}"));
    let endpoint = block_of(nodes, "Endpoint")
        .unwrap_or_else(|| panic!("the node must publish an endpoint, got {nodes}"));
    let (host, port) = (element(endpoint, "Address"), element(endpoint, "Port"));

    // WHO the client is, as Amazon EC2 holds it: the private addresses of the interfaces Lambda
    // stood up for the function in the cache's own subnets.
    let client_addresses = function_interface_addresses(&router, &network).await;
    for address in &client_addresses {
        assert!(
            address.starts_with("10.37."),
            "the function's interfaces must carry addresses of {VPC_CIDR}, got {client_addresses:?}"
        );
    }

    // ARM ONE: an ACTIVE delivery carries the command the only client of this cache issued.
    let active_arm = "an active delivery";
    issued(
        &router,
        active_arm,
        &host,
        &port,
        &[&["SET", KEY, VALUE], &["GETRANGE", KEY, "0", "-1"]],
    )
    .await;
    let delivered = awaited_record(
        &router,
        active_arm,
        &format!("GETRANGE {KEY} 0 -1"),
    )
    .await;
    for member in RECORD_MEMBERS {
        assert!(
            delivered.get(*member).is_some(),
            "case {active_arm:?}: a delivered record carries {member:?}, got {delivered}"
        );
    }
    let (address, client_port) = client_of(&delivered, active_arm);
    assert!(
        client_addresses.contains(&address),
        "case {active_arm:?}: the record must name an address the client reached the cache \
         from ({client_addresses:?}), got {delivered}"
    );
    assert!(
        client_port > 0,
        "case {active_arm:?}: the record must name the port the client reached the cache from, \
         got {delivered}"
    );
    assert_eq!(
        (
            delivered["CacheClusterId"].as_str(),
            delivered["CacheNodeId"].as_str(),
            delivered["ClientName"].as_str(),
        ),
        (Some(CLUSTER), Some("0001"), Some("")),
        "case {active_arm:?}: the record must name the node that executed the command, and no \
         client name for a client that set none, got {delivered}"
    );

    // ARM TWO: a delivery the client asks for no longer stops carrying records AT ONCE, and the
    // control plane reports it off `active` for a client that polls.
    let withdrawn_arm = "a delivery being withdrawn";
    let mut disable = params(&[("CacheClusterId", CLUSTER), ("ApplyImmediately", "true")]);
    disable.extend(asked_configuration("false"));
    elasticache(&router, "ModifyCacheCluster", &disable)
        .await
        .served(withdrawn_arm);
    awaited(
        &router,
        withdrawn_arm,
        "the slow-log configuration must stop reporting active",
        |body| configuration_status(body).as_deref() != Some(ACTIVE),
    )
    .await;
    issued(&router, withdrawn_arm, &host, &port, &[&["STRLEN", KEY]]).await;

    // ARM THREE: a delivery asked for again settles active and carries records once more — this
    // one naming the client that named ITSELF.
    let resumed_arm = "a delivery asked for again";
    let mut enable = params(&[("CacheClusterId", CLUSTER), ("ApplyImmediately", "true")]);
    enable.extend(asked_configuration("true"));
    elasticache(&router, "ModifyCacheCluster", &enable)
        .await
        .served(resumed_arm);
    awaited(
        &router,
        resumed_arm,
        "the slow-log configuration must report active again",
        |body| configuration_status(body).as_deref() == Some(ACTIVE),
    )
    .await;
    issued(
        &router,
        resumed_arm,
        &host,
        &port,
        &[&["CLIENT", "SETNAME", CLIENT_NAME], &["TYPE", KEY]],
    )
    .await;
    let resumed = awaited_record(&router, resumed_arm, &format!("TYPE {KEY}")).await;
    let (address, _port) = client_of(&resumed, resumed_arm);
    assert!(
        client_addresses.contains(&address),
        "case {resumed_arm:?}: the record must name an address the client reached the cache \
         from ({client_addresses:?}), got {resumed}"
    );
    assert_eq!(
        resumed["ClientName"].as_str(),
        Some(CLIENT_NAME),
        "case {resumed_arm:?}: the record must name the client that named itself, got {resumed}"
    );

    // And the command issued while the delivery was being withdrawn reached the destination
    // NEVER — asserted only now that a LATER arm's record has arrived, so "no record" is never
    // just "not yet".
    let records = delivered_records(&router, withdrawn_arm).await;
    let withdrawn: Vec<&Value> = records
        .iter()
        .filter(|record| record["Command"].as_str() == Some(format!("STRLEN {KEY}").as_str()))
        .collect();
    assert!(
        withdrawn.is_empty(),
        "case {withdrawn_arm:?}: a delivery the client asked for no longer carries no record of \
         the commands issued while it was going, got {withdrawn:?}"
    );
}
