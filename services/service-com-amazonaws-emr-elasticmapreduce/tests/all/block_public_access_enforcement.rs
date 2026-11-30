// SPDX-License-Identifier: CC0-1.0

//! Amazon EMR block public access, ENFORCED at a cluster launch, end to end over the wire.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<Op>` and an `awsJson1_1` body — through the router's
//! `dispatch`, and the security groups a launch names are created, and their rules authorized,
//! in Amazon EC2 itself. Nothing reaches into either service's state struct.
//!
//! THE RULE: "when `BlockPublicSecurityGroupRules` is set to `true`, Amazon EMR prevents cluster
//! creation if one of the cluster's security groups has a rule that allows inbound traffic from
//! 0.0.0.0/0 or ::/0 on a port, unless the port is specified as an exception using
//! `PermittedPublicSecurityGroupRuleRanges`" (`BlockPublicAccessConfiguration` doc,
//! `smithy_query(query="shape", shape="BlockPublicAccessConfiguration")`). A prevented cluster is
//! accepted and then settles `TERMINATED_WITH_ERRORS` with `Status.StateChangeReason.Code`
//! `VALIDATION_ERROR` and the sentence naming the rule that blocked it, having launched no Amazon
//! EC2 instance; a cluster no rule blocks comes up.
//!
//! The rows span what the rule generalises over: WHICH of the cluster's security-group members
//! carries the rule (the primary's managed group, an additional primary group, the core/task
//! group, an additional core/task group, the service-access group), the SOURCE the rule admits
//! (every IPv4 address, every IPv6 address, a narrower CIDR, another security group), the
//! PROTOCOL and port shape (one port, a span, every protocol, the ICMP family that opens no
//! port), and the exception list in force (the account default, a range a caller put, a range
//! stated by its lower bound alone, an empty list, the guardrail switched off) — including each
//! published bound of a permitted range and one port past it.

use serde_json::{json, Value};

// The wire harness, the identities every launch names, the fixtures that read a cluster back and
// the poll that waits for a clock-owed settlement, shared with the suite that drives the OTHER
// failure of a launch's own validation rather than copied per suite.
use crate::launch_reference_validation::{
    cluster_in, describe, emr, harness, identities, instances_of, launch, subnet, Harness,
    READY_STATES, SERVICE_ROLE, TERMINAL_STATES, VALIDATION_ERROR,
};

/// The instance type every collection below asks for.
const INSTANCE_TYPE: &str = "m5.xlarge";

/// The source a rule open to every IPv4 address names, which is one of the two the rule is
/// stated in terms of.
const PUBLIC_IPV4: &str = "0.0.0.0/0";

/// The same for every IPv6 address.
const PUBLIC_IPV6: &str = "::/0";

/// A source that is NOT public: the CIDR of the VPC the cluster runs in.
const PRIVATE_IPV4: &str = "10.0.0.0/16";

/// The port the account default permits publicly: "By default, Port 22, which is used for SSH
/// access to the cluster Amazon EC2 instances, is in the list of
/// `PermittedPublicSecurityGroupRuleRanges`."
/// (`BlockPublicAccessConfiguration$PermittedPublicSecurityGroupRuleRanges` doc.)
const DEFAULT_PERMITTED_PORT: i32 = 22;

/// The published bounds of a range a caller may except: `PortRange$MinRange` and `$MaxRange`
/// both target `com.amazonaws.emr#Port`, `range { min: -1, max: 65535 }`
/// (`smithy_query(query="shape", shape="PortRange")`).
const HIGHEST_PORT: i32 = 65535;

/// The ends of the one multi-port exception these rows put, so a row may name each bound of it
/// and the port just past it.
const EXCEPTED_FROM: i32 = 8000;
const EXCEPTED_TO: i32 = 9000;

/// Which of the members a launch names its security groups under carries the row's rule.
#[derive(Debug, Clone, Copy)]
enum Member {
    /// `JobFlowInstancesConfig$EmrManagedMasterSecurityGroup`.
    EmrManagedMaster,
    /// `$AdditionalMasterSecurityGroups`.
    AdditionalMaster,
    /// `$EmrManagedSlaveSecurityGroup`.
    EmrManagedSlave,
    /// `$AdditionalSlaveSecurityGroups`.
    AdditionalSlave,
    /// `$ServiceAccessSecurityGroup`.
    ServiceAccess,
}

impl Member {
    /// The capacity a row's launch states, naming `group_id` under this member.
    fn instances(self, group_id: &str) -> Value {
        let mut instances = json!({
            "InstanceCount": 2,
            "MasterInstanceType": INSTANCE_TYPE,
            "SlaveInstanceType": INSTANCE_TYPE,
            "KeepJobFlowAliveWhenNoSteps": true,
        });
        let (member, value) = match self {
            Member::EmrManagedMaster => ("EmrManagedMasterSecurityGroup", json!(group_id)),
            Member::AdditionalMaster => ("AdditionalMasterSecurityGroups", json!([group_id])),
            Member::EmrManagedSlave => ("EmrManagedSlaveSecurityGroup", json!(group_id)),
            Member::AdditionalSlave => ("AdditionalSlaveSecurityGroups", json!([group_id])),
            Member::ServiceAccess => ("ServiceAccessSecurityGroup", json!(group_id)),
        };
        instances[member] = value;
        instances
    }
}

/// The ingress one row authorizes on its own security group, in the terms Amazon EC2 takes it.
#[derive(Debug, Clone, Copy)]
struct Ingress {
    /// `IpPermission$IpProtocol`.
    protocol: &'static str,
    /// `$FromPort` and `$ToPort`, absent for a protocol that takes none.
    ports: Option<(i32, i32)>,
    /// The IPv4 CIDR the rule admits, where it admits one.
    ipv4: Option<&'static str>,
    /// The IPv6 CIDR the rule admits, where it admits one.
    ipv6: Option<&'static str>,
    /// Whether the rule admits the security group it is written on, rather than an address
    /// range.
    from_itself: bool,
}

impl Ingress {
    /// A rule admitting every IPv4 address on one TCP port.
    const fn public_tcp_port(port: i32) -> Self {
        Self {
            protocol: "tcp",
            ports: Some((port, port)),
            ipv4: Some(PUBLIC_IPV4),
            ipv6: None,
            from_itself: false,
        }
    }
}

/// The `IpPermission` `ingress` describes, for the group `group_id`.
fn permission(ingress: Ingress, group_id: &str) -> ::aws_sdk_ec2::types::IpPermission {
    let mut builder = ::aws_sdk_ec2::types::IpPermission::builder().ip_protocol(ingress.protocol);
    if let Some((from_port, to_port)) = ingress.ports {
        builder = builder.from_port(from_port).to_port(to_port);
    }
    if let Some(cidr_ip) = ingress.ipv4 {
        builder = builder.ip_ranges(
            ::aws_sdk_ec2::types::IpRange::builder()
                .cidr_ip(cidr_ip)
                .build(),
        );
    }
    if let Some(cidr_ipv6) = ingress.ipv6 {
        builder = builder.ipv6_ranges(
            ::aws_sdk_ec2::types::Ipv6Range::builder()
                .cidr_ipv6(cidr_ipv6)
                .build(),
        );
    }
    if ingress.from_itself {
        builder = builder.user_id_group_pairs(
            ::aws_sdk_ec2::types::UserIdGroupPair::builder()
                .group_id(group_id)
                .build(),
        );
    }
    builder.build()
}

/// The VPC the subnet `subnet_id` sits in, read in the service that owns subnets.
async fn vpc_of(harness: &Harness, subnet_id: &str) -> String {
    let answer = harness
        .ec2
        .describe_subnets()
        .subnet_ids(subnet_id)
        .send()
        .await
        .expect("EC2 must describe the subnet it minted");
    answer
        .subnets()
        .first()
        .and_then(::aws_sdk_ec2::types::Subnet::vpc_id)
        .expect("the subnet names the VPC that holds it")
        .to_string()
}

/// One security group of `vpc_id`, created the way a client creates one, carrying `ingress`
/// where the row names any.
async fn security_group(
    harness: &Harness,
    vpc_id: &str,
    name: &str,
    ingress: Option<Ingress>,
) -> String {
    let created = harness
        .ec2
        .create_security_group()
        .group_name(name)
        .description(name)
        .vpc_id(vpc_id)
        .send()
        .await
        .unwrap_or_else(|error| panic!("EC2 must create the group {name}: {error:?}"));
    let group_id = created
        .group_id()
        .expect("CreateSecurityGroup reports the group it minted")
        .to_string();
    if let Some(ingress) = ingress {
        harness
            .ec2
            .authorize_security_group_ingress()
            .group_id(&group_id)
            .ip_permissions(permission(ingress, &group_id))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("EC2 must authorize {ingress:?} on {group_id}: {error:?}")
            });
    }
    group_id
}

/// A configuration a row puts: the flag and the ports it excepts, each stated as the
/// `PortRange` a caller sends.
fn configuration(blocking: bool, ranges: &[(i32, Option<i32>)]) -> Value {
    let ranges: Vec<Value> = ranges
        .iter()
        .map(|(min_range, max_range)| match max_range {
            Some(max_range) => json!({ "MinRange": min_range, "MaxRange": max_range }),
            None => json!({ "MinRange": min_range }),
        })
        .collect();
    json!({
        "BlockPublicSecurityGroupRules": blocking,
        "PermittedPublicSecurityGroupRuleRanges": ranges,
    })
}

/// `PutBlockPublicAccessConfiguration` with `configuration`, which must be accepted.
async fn put(harness: &Harness, configuration: &Value) {
    emr(
        &harness.router,
        "PutBlockPublicAccessConfiguration",
        json!({ "BlockPublicAccessConfiguration": configuration }),
    )
    .await;
}

/// `Status.StateChangeReason.Message` a prevented cluster carries, spelled out here rather than
/// imported from the service crate so a wrong sentence in the implementation cannot make this
/// suite pass. The fixed text states the rule the model documents; the variable parts are the
/// group Amazon EC2 holds the rule on, the public source that rule admits, the first port of it
/// the account permits no public access on, and the exceptions the account's configuration
/// really states — which the recorded refusal names, so a caller can act on it.
fn prevented_message(group_id: &str, source_cidr: &str, port: i32, exceptions: &str) -> String {
    format!(
        "Amazon EMR block public access prevented cluster creation: security group {group_id} \
         has a rule that allows inbound traffic from {source_cidr} on port {port}, which is not \
         among the ports PermittedPublicSecurityGroupRuleRanges excepts: {exceptions}."
    )
}

/// One row of either table: the configuration in force, which member carries the group, and the
/// ingress on it.
struct Row {
    case: &'static str,
    /// The configuration to put before the launch, or `None` to leave the account's own default
    /// in place — which only the FIRST row of a table may ask for, since a put replaces it for
    /// every row after.
    configuration: Option<Value>,
    member: Member,
    /// The ingress the row's group carries, or `None` for a group with no inbound rule at all.
    ingress: Option<Ingress>,
    /// For a blocked row, the public source and the port the sentence must name.
    blocked_on: Option<(&'static str, i32)>,
}

/// The exceptions the sentence must state for the configuration a row put, derived here from
/// that configuration itself rather than from the service crate: each range as the single port
/// it covers or as its two bounds, in ascending order, and `none` for a configuration that
/// excepts nothing. A row that put no configuration leaves the account's own default in place,
/// which excepts the one documented port.
fn expected_exceptions(configuration: Option<&Value>) -> String {
    let Some(configuration) = configuration else {
        return DEFAULT_PERMITTED_PORT.to_string();
    };
    let mut ranges: Vec<(i64, i64)> = configuration["PermittedPublicSecurityGroupRuleRanges"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|range| {
            let min = range["MinRange"]
                .as_i64()
                .unwrap_or_else(|| panic!("every range of {configuration} states MinRange"));
            let max = range["MaxRange"].as_i64().unwrap_or(min);
            (min.min(max), min.max(max))
        })
        .collect();
    if ranges.is_empty() {
        return "none".to_string();
    }
    ranges.sort_unstable();
    ranges
        .iter()
        .map(|(min, max)| {
            if min == max {
                min.to_string()
            } else {
                format!("{min}-{max}")
            }
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// Launch one cluster per row, after putting the configuration that row is about, and answer the
/// group and cluster each row got — so every row's settlement is waited for ONCE, in parallel
/// with the others, rather than one span per row.
async fn launched(
    harness: &Harness,
    rows: &[Row],
    subnet_id: &str,
    vpc_id: &str,
) -> Vec<(String, String)> {
    let mut launches = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        if let Some(configuration) = row.configuration.as_ref() {
            put(harness, configuration).await;
        }
        let group_id = security_group(
            harness,
            vpc_id,
            &format!("emr-block-public-access-{index}"),
            row.ingress,
        )
        .await;
        let cluster_id = launch(
            harness,
            row.case,
            subnet_id,
            SERVICE_ROLE,
            row.member.instances(&group_id),
            None,
        )
        .await;
        // The call itself is ACCEPTED, whatever the guardrail then does to the cluster: asked
        // straight after this row's own launch, which is what makes a prevented cluster's
        // settlement asynchronous rather than a refusal of the request.
        let case = row.case;
        let accepted = describe(harness, &cluster_id).await;
        assert!(
            !TERMINAL_STATES.contains(&accepted["Status"]["State"].as_str().unwrap_or_default()),
            "case {case:?}: the launch is accepted and the cluster starts, got {accepted}"
        );
        launches.push((group_id, cluster_id));
    }
    launches
}

/// The rows whose cluster the guardrail prevents.
fn prevented_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the account's own default configuration, the primary's managed group on tcp/1234",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(1234)),
            blocked_on: Some((PUBLIC_IPV4, 1234)),
        },
        Row {
            case: "an additional primary group on tcp/1234",
            configuration: None,
            member: Member::AdditionalMaster,
            ingress: Some(Ingress::public_tcp_port(1234)),
            blocked_on: Some((PUBLIC_IPV4, 1234)),
        },
        Row {
            case: "the core and task nodes' managed group on tcp/3389",
            configuration: None,
            member: Member::EmrManagedSlave,
            ingress: Some(Ingress::public_tcp_port(3389)),
            blocked_on: Some((PUBLIC_IPV4, 3389)),
        },
        Row {
            case: "an additional core and task group on udp/5000",
            configuration: None,
            member: Member::AdditionalSlave,
            ingress: Some(Ingress {
                protocol: "udp",
                ports: Some((5000, 5000)),
                ipv4: Some(PUBLIC_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            blocked_on: Some((PUBLIC_IPV4, 5000)),
        },
        Row {
            case: "the service-access group on tcp/8088",
            configuration: None,
            member: Member::ServiceAccess,
            ingress: Some(Ingress::public_tcp_port(8088)),
            blocked_on: Some((PUBLIC_IPV4, 8088)),
        },
        Row {
            case: "a rule admitting every IPv6 address on tcp/1234",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "tcp",
                ports: Some((1234, 1234)),
                ipv4: None,
                ipv6: Some(PUBLIC_IPV6),
                from_itself: false,
            }),
            blocked_on: Some((PUBLIC_IPV6, 1234)),
        },
        Row {
            case: "a rule naming every protocol, which carries no port range",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "-1",
                ports: None,
                ipv4: Some(PUBLIC_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            // Such a rule reaches every port, so the lowest one the account permits no public
            // access on is the first port there is.
            blocked_on: Some((PUBLIC_IPV4, 0)),
        },
        Row {
            case: "a span straddling the one port the default excepts",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "tcp",
                ports: Some((DEFAULT_PERMITTED_PORT - 2, DEFAULT_PERMITTED_PORT + 1)),
                ipv4: Some(PUBLIC_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            blocked_on: Some((PUBLIC_IPV4, DEFAULT_PERMITTED_PORT - 2)),
        },
        Row {
            case: "the highest port there is, which the default does not except",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(HIGHEST_PORT)),
            blocked_on: Some((PUBLIC_IPV4, HIGHEST_PORT)),
        },
        Row {
            case: "one port above a range the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(EXCEPTED_TO + 1)),
            blocked_on: Some((PUBLIC_IPV4, EXCEPTED_TO + 1)),
        },
        Row {
            case: "one port below a range the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(EXCEPTED_FROM - 1)),
            blocked_on: Some((PUBLIC_IPV4, EXCEPTED_FROM - 1)),
        },
        Row {
            case: "the port the default excepted, after a put that excepts nothing",
            configuration: Some(configuration(true, &[])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(DEFAULT_PERMITTED_PORT)),
            blocked_on: Some((PUBLIC_IPV4, DEFAULT_PERMITTED_PORT)),
        },
    ]
}

/// The rows whose cluster no rule blocks.
fn served_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the port the account's own default excepts",
            configuration: None,
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(DEFAULT_PERMITTED_PORT)),
            blocked_on: None,
        },
        Row {
            case: "a port inside a range the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port((EXCEPTED_FROM + EXCEPTED_TO) / 2)),
            blocked_on: None,
        },
        Row {
            case: "the lower bound of a range the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedSlave,
            ingress: Some(Ingress::public_tcp_port(EXCEPTED_FROM)),
            blocked_on: None,
        },
        Row {
            case: "the upper bound of a range the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(EXCEPTED_TO)),
            blocked_on: None,
        },
        Row {
            case: "a range stated by its lower bound alone, which excepts that one port",
            configuration: Some(configuration(true, &[(1234, None)])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(1234)),
            blocked_on: None,
        },
        Row {
            case: "a span every port of which the account excepted",
            configuration: Some(configuration(true, &[(EXCEPTED_FROM, Some(EXCEPTED_TO))])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "tcp",
                ports: Some((EXCEPTED_FROM, EXCEPTED_FROM + 10)),
                ipv4: Some(PUBLIC_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            blocked_on: None,
        },
        Row {
            case: "an unexcepted public port with the guardrail switched off",
            configuration: Some(configuration(false, &[])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress::public_tcp_port(1234)),
            blocked_on: None,
        },
        Row {
            case: "an unexcepted port admitted from another security group rather than publicly",
            configuration: Some(configuration(true, &[])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "tcp",
                ports: Some((1234, 1234)),
                ipv4: None,
                ipv6: None,
                from_itself: true,
            }),
            blocked_on: None,
        },
        Row {
            case: "an unexcepted port admitted from a narrower CIDR than the whole internet",
            configuration: Some(configuration(true, &[])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "tcp",
                ports: Some((1234, 1234)),
                ipv4: Some(PRIVATE_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            blocked_on: None,
        },
        Row {
            case: "a public ICMP rule, whose two numbers are a message type and code",
            configuration: Some(configuration(true, &[])),
            member: Member::EmrManagedMaster,
            ingress: Some(Ingress {
                protocol: "icmp",
                ports: Some((-1, -1)),
                ipv4: Some(PUBLIC_IPV4),
                ipv6: None,
                from_itself: false,
            }),
            blocked_on: None,
        },
        Row {
            case: "a group carrying no inbound rule at all",
            configuration: Some(configuration(true, &[])),
            member: Member::EmrManagedMaster,
            ingress: None,
            blocked_on: None,
        },
    ]
}

#[tokio::test]
async fn an_unexcepted_public_rule_on_a_cluster_group_prevents_the_cluster() {
    let harness = harness();
    identities(&harness).await;
    let subnet_id = subnet(&harness).await;
    let vpc_id = vpc_of(&harness, &subnet_id).await;

    let rows = prevented_rows();
    let launches = launched(&harness, &rows, &subnet_id, &vpc_id).await;

    for (row, (group_id, cluster_id)) in rows.iter().zip(launches.iter()) {
        let case = row.case;
        let (source_cidr, port) = row
            .blocked_on
            .unwrap_or_else(|| panic!("case {case:?}: a prevented row names the blocked rule"));

        let settled = cluster_in(&harness, case, cluster_id, &["TERMINATED_WITH_ERRORS"]).await;
        assert_eq!(
            settled["Status"]["StateChangeReason"]["Code"].as_str(),
            Some(VALIDATION_ERROR),
            "case {case:?}: the settled cluster must carry the validation reason, got {settled}"
        );
        let expected = prevented_message(
            group_id,
            source_cidr,
            port,
            &expected_exceptions(row.configuration.as_ref()),
        );
        assert_eq!(
            settled["Status"]["StateChangeReason"]["Message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the sentence {expected:?}, got {settled}"
        );

        // Nothing was provisioned for a cluster the guardrail prevented.
        let reported = instances_of(&harness, cluster_id).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: no instance is launched, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_cluster_no_public_rule_blocks_comes_up() {
    let harness = harness();
    identities(&harness).await;
    let subnet_id = subnet(&harness).await;
    let vpc_id = vpc_of(&harness, &subnet_id).await;

    let rows = served_rows();
    let launches = launched(&harness, &rows, &subnet_id, &vpc_id).await;

    for (row, (_, cluster_id)) in rows.iter().zip(launches.iter()) {
        let case = row.case;
        let up = cluster_in(&harness, case, cluster_id, &READY_STATES).await;
        assert!(
            up["Status"]["StateChangeReason"].is_null(),
            "case {case:?}: a cluster that came up carries no state-change reason, got {up}"
        );
        let reported = instances_of(&harness, cluster_id).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: the cluster's capacity is provisioned, got {reported:?}"
        );
    }
}
