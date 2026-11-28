// SPDX-License-Identifier: CC0-1.0

//! WHICH security groups the Amazon EC2 instances of a cluster are launched BEHIND, end to
//! end over the wire.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<Op>` and an `awsJson1_1` body — through the router's
//! `dispatch`, and reads the membership back out of Amazon EC2 with `DescribeInstances`.
//! Nothing reaches into either service's state struct: what is asserted is what the service
//! that OWNS instances reports of the instance Amazon EMR launched.
//!
//! THE RULE: a launch names its security groups PER ROLE — the primary group and the
//! additional primary groups for the master node
//! (`JobFlowInstancesConfig$EmrManagedMasterSecurityGroup`,
//! `$AdditionalMasterSecurityGroups`), the core/task group and the additional core/task groups
//! for the core and task nodes (`$EmrManagedSlaveSecurityGroup`,
//! `$AdditionalSlaveSecurityGroups`) — so every instance Amazon EMR launches for a cluster is
//! a member of exactly the groups its own role names, whether its capacity came from an
//! instance group or an instance fleet, and `ec2:DescribeInstances` on that instance lists
//! them. A role whose launch named no group at all leaves Amazon EC2 to apply the default
//! group of the VPC the instance is placed in.
//!
//! Amazon EC2 is mounted BESIDE Amazon EMR on one engine, exactly as the assembled router
//! mounts them.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The zone the subnet every cluster here is placed in lives in.
const ZONE: &str = "us-west-2a";

/// The roles a launch names.
const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// The release every launch here names.
const RELEASE_LABEL: &str = "emr-7.9.0";

/// The instance type every collection here provisions.
const INSTANCE_TYPE: &str = "m5.2xlarge";

/// The name a VPC's own default security group carries (Amazon VPC User Guide, "Default
/// security groups for your VPCs"), which is how the group a launch naming none falls back to
/// is found.
const DEFAULT_GROUP_NAME: &str = "default";

/// How long a wait for a cluster's instances looks for them before giving up.
///
/// Deliberately far above what the condition needs — the launch is made as the cluster is
/// created — so a host running every test of the workspace at once still reaches it. The case
/// ends as soon as the condition holds, so the generous bound costs nothing when it does.
const WAIT_DEADLINE: Duration = Duration::from_secs(240);

/// One look inside that deadline.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Amazon EMR and Amazon EC2 on one engine, plus an EC2 client over the router's own
/// in-process callback — the seam this suite reads the membership back through.
struct Emulator {
    router: MultiServiceRouter,
    ec2: ::aws_sdk_ec2::Client,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_emr_elasticmapreduce::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    Emulator {
        router,
        ec2: ::aws_sdk_ec2::Client::from_conf(config),
    }
}

/// One `awsJson1_1` Amazon EMR call, answered however the service answers it.
async fn emr_call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("elasticmapreduce.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("ElasticMapReduce.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20261109/{REGION}/\
                 elasticmapreduce/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// One `awsJson1_1` Amazon EMR call, which must be served.
async fn emr(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, payload) = emr_call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// A VPC and a subnet of it, both minted by the service that owns them.
async fn network(emulator: &Emulator) -> (String, String) {
    let vpc = emulator
        .ec2
        .create_vpc()
        .cidr_block("10.0.0.0/16")
        .send()
        .await
        .expect("EC2 must create the VPC");
    let vpc_id = vpc
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .expect("CreateVpc reports the VPC it minted")
        .to_string();
    let created = emulator
        .ec2
        .create_subnet()
        .vpc_id(&vpc_id)
        .cidr_block("10.0.1.0/24")
        .availability_zone(ZONE)
        .send()
        .await
        .expect("EC2 must create the subnet");
    let subnet_id = created
        .subnet()
        .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
        .expect("CreateSubnet reports the subnet it minted")
        .to_string();
    (vpc_id, subnet_id)
}

/// One security group of `vpc_id`, as a caller (or a CloudFormation template) creates it.
async fn security_group(emulator: &Emulator, vpc_id: &str, name: &str) -> String {
    emulator
        .ec2
        .create_security_group()
        .vpc_id(vpc_id)
        .group_name(name)
        .description(format!("{name} for an Amazon EMR cluster"))
        .send()
        .await
        .expect("EC2 must create the security group")
        .group_id()
        .expect("CreateSecurityGroup reports the group it minted")
        .to_string()
}

/// The group `vpc_id` automatically comes with, which an instance whose launch named no group
/// is placed behind.
async fn default_group_of(emulator: &Emulator, vpc_id: &str) -> String {
    emulator
        .ec2
        .describe_security_groups()
        .send()
        .await
        .expect("EC2 must describe the groups of the account")
        .security_groups()
        .iter()
        .find(|group| {
            group.vpc_id() == Some(vpc_id) && group.group_name() == Some(DEFAULT_GROUP_NAME)
        })
        .and_then(|group| group.group_id())
        .expect("a VPC comes with a default security group")
        .to_string()
}

/// A cluster launched with `instances`, answering its id.
async fn launch(emulator: &Emulator, name: &str, instances: Value) -> String {
    let request = json!({
        "Name": name,
        "ReleaseLabel": RELEASE_LABEL,
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Instances": instances,
    });
    emr(&emulator.router, "RunJobFlow", request).await["JobFlowId"]
        .as_str()
        .expect("RunJobFlow answers a JobFlowId")
        .to_string()
}

/// The Amazon EC2 instance ids `ListInstances` reports for the `role` nodes of `cluster_id`,
/// waited for until the cluster has at least one of them.
async fn ec2_instance_ids(
    emulator: &Emulator,
    case: &str,
    cluster_id: &str,
    role: &str,
    fleets: bool,
) -> Vec<String> {
    let mut request = json!({ "ClusterId": cluster_id });
    if fleets {
        request["InstanceFleetType"] = json!(role);
    } else {
        request["InstanceGroupTypes"] = json!([role]);
    }
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        let found: Vec<String> = emr(&emulator.router, "ListInstances", request.clone()).await
            ["Instances"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|instance| instance["Ec2InstanceId"].as_str().map(str::to_string))
            .collect();
        if !found.is_empty() {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: ListInstances must report an Ec2InstanceId for the {role} nodes, \
             got none"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The security groups Amazon EC2 reports for the instance `ec2_instance_id`.
async fn groups_of_instance(emulator: &Emulator, ec2_instance_id: &str) -> BTreeSet<String> {
    emulator
        .ec2
        .describe_instances()
        .instance_ids(ec2_instance_id)
        .send()
        .await
        .expect("EC2 must describe the instance Amazon EMR launched")
        .reservations()
        .iter()
        .flat_map(|reservation| reservation.instances())
        .filter(|instance| instance.instance_id() == Some(ec2_instance_id))
        .flat_map(|instance| instance.security_groups())
        .filter_map(|group| group.group_id().map(str::to_string))
        .collect()
}

/// The instance type Amazon EC2 reports for the instance `ec2_instance_id`, beside the subnet
/// it was placed in — the facts the membership sits alongside.
async fn shape_of_instance(emulator: &Emulator, ec2_instance_id: &str) -> (String, String) {
    let described = emulator
        .ec2
        .describe_instances()
        .instance_ids(ec2_instance_id)
        .send()
        .await
        .expect("EC2 must describe the instance Amazon EMR launched");
    let instance = described
        .reservations()
        .iter()
        .flat_map(|reservation| reservation.instances())
        .find(|instance| instance.instance_id() == Some(ec2_instance_id))
        .expect("DescribeInstances reports the instance it was asked for")
        .clone();
    (
        instance
            .instance_type()
            .map(|kind| kind.as_str().to_string())
            .unwrap_or_default(),
        instance.subnet_id().unwrap_or_default().to_string(),
    )
}

/// How many groups a role's launch names, beside the managed one.
///
/// A role is named either by the one group Amazon EMR manages for it, by additional groups, by
/// both, or by nothing at all — which is what the table's rows vary.
#[derive(Clone, Copy)]
struct Named {
    managed: bool,
    additional: usize,
}

/// One row of the table: the collection form the cluster is launched with, and which groups
/// each of its roles is named.
struct Case {
    label: &'static str,
    /// Whether the cluster's capacity comes from instance FLEETS rather than instance groups.
    fleets: bool,
    /// Whether the cluster has a TASK collection beside its primary and core ones.
    task: bool,
    master: Named,
    slave: Named,
    /// Whether ONE group is named for both the primary and the core/task role.
    one_group_for_both_roles: bool,
}

/// The ids a role's launch names, in the order the launch states them: the managed group
/// first, then its additions.
fn named_ids(named: Named, managed: &str, additional: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if named.managed {
        ids.push(managed.to_string());
    }
    for id in additional.iter().take(named.additional) {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

/// THE RULE over the ways a launch can name the groups its nodes run behind, and over both
/// forms a cluster's capacity comes in.
///
/// The rows differ along what the rule generalises over: the collection form (instance groups,
/// instance fleets), the roles present (primary and core, with a task collection beside them),
/// how a role is named (the managed group alone, the managed group with one and with two
/// additions, additions with no managed group, nothing at all), and whether one group fills
/// both node roles.
#[tokio::test]
async fn a_cluster_launches_each_node_behind_the_groups_its_role_names() {
    let cases = [
        Case {
            label: "instance fleets, the managed group of each role",
            fleets: true,
            task: false,
            master: Named {
                managed: true,
                additional: 0,
            },
            slave: Named {
                managed: true,
                additional: 0,
            },
            one_group_for_both_roles: false,
        },
        Case {
            label: "instance groups with a task group, the managed group of each role",
            fleets: false,
            task: true,
            master: Named {
                managed: true,
                additional: 0,
            },
            slave: Named {
                managed: true,
                additional: 0,
            },
            one_group_for_both_roles: false,
        },
        Case {
            label: "instance groups, the managed group plus additions on both roles",
            fleets: false,
            task: true,
            master: Named {
                managed: true,
                additional: 1,
            },
            slave: Named {
                managed: true,
                additional: 2,
            },
            one_group_for_both_roles: false,
        },
        Case {
            label: "instance fleets, additional groups and no managed group",
            fleets: true,
            task: true,
            master: Named {
                managed: false,
                additional: 2,
            },
            slave: Named {
                managed: false,
                additional: 1,
            },
            one_group_for_both_roles: false,
        },
        Case {
            label: "instance groups, one group named for both node roles",
            fleets: false,
            task: false,
            master: Named {
                managed: true,
                additional: 0,
            },
            slave: Named {
                managed: true,
                additional: 0,
            },
            one_group_for_both_roles: true,
        },
        Case {
            label: "instance fleets, a launch that names no group at all",
            fleets: true,
            task: false,
            master: Named {
                managed: false,
                additional: 0,
            },
            slave: Named {
                managed: false,
                additional: 0,
            },
            one_group_for_both_roles: false,
        },
    ];

    for case in cases {
        let label = case.label;
        let emulator = emulator();
        let (vpc_id, subnet_id) = network(&emulator).await;
        let fallback = default_group_of(&emulator, &vpc_id).await;
        let primary = security_group(&emulator, &vpc_id, "emr-primary").await;
        let core = if case.one_group_for_both_roles {
            primary.clone()
        } else {
            security_group(&emulator, &vpc_id, "emr-core").await
        };
        let mut extra_master: Vec<String> = Vec::new();
        for index in 0..case.master.additional {
            extra_master.push(security_group(&emulator, &vpc_id, &format!("emr-extra-master-{index}")).await);
        }
        let mut extra_slave: Vec<String> = Vec::new();
        for index in 0..case.slave.additional {
            extra_slave.push(security_group(&emulator, &vpc_id, &format!("emr-extra-slave-{index}")).await);
        }

        let mut instances = json!({ "KeepJobFlowAliveWhenNoSteps": true });
        if case.master.managed {
            instances["EmrManagedMasterSecurityGroup"] = json!(primary);
        }
        if case.slave.managed {
            instances["EmrManagedSlaveSecurityGroup"] = json!(core);
        }
        if !extra_master.is_empty() {
            instances["AdditionalMasterSecurityGroups"] = json!(extra_master);
        }
        if !extra_slave.is_empty() {
            instances["AdditionalSlaveSecurityGroups"] = json!(extra_slave);
        }
        let mut roles = vec!["MASTER", "CORE"];
        if case.task {
            roles.push("TASK");
        }
        if case.fleets {
            instances["Ec2SubnetIds"] = json!([subnet_id]);
            instances["InstanceFleets"] = json!(roles
                .iter()
                .map(|role| json!({
                    "Name": format!("{role} fleet"),
                    "InstanceFleetType": role,
                    "TargetOnDemandCapacity": 1,
                    "InstanceTypeConfigs": [{ "InstanceType": INSTANCE_TYPE }],
                }))
                .collect::<Vec<Value>>());
        } else {
            instances["Ec2SubnetId"] = json!(subnet_id);
            instances["InstanceGroups"] = json!(roles
                .iter()
                .map(|role| json!({
                    "Name": format!("{role} group"),
                    "InstanceRole": role,
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 1,
                }))
                .collect::<Vec<Value>>());
        }
        let cluster_id = launch(&emulator, label, instances).await;

        for role in roles {
            // The groups the launch named for this role, in the order it stated them — and,
            // for a role it named none for, the group the VPC itself comes with.
            let named = if role == "MASTER" {
                named_ids(case.master, &primary, &extra_master)
            } else {
                named_ids(case.slave, &core, &extra_slave)
            };
            let expected: BTreeSet<String> = if named.is_empty() {
                [fallback.clone()].into_iter().collect()
            } else {
                named.iter().cloned().collect()
            };
            let ids = ec2_instance_ids(&emulator, label, &cluster_id, role, case.fleets).await;
            for ec2_instance_id in &ids {
                let found = groups_of_instance(&emulator, ec2_instance_id).await;
                assert_eq!(
                    found, expected,
                    "case {label:?}: the {role} node {ec2_instance_id} must be a member of \
                     {expected:?}, got {found:?}"
                );
                let (instance_type, placed_in) =
                    shape_of_instance(&emulator, ec2_instance_id).await;
                assert_eq!(
                    (instance_type.as_str(), placed_in.as_str()),
                    (INSTANCE_TYPE, subnet_id.as_str()),
                    "case {label:?}: the {role} node {ec2_instance_id} must be the requested \
                     type in the requested subnet, got ({instance_type:?}, {placed_in:?})"
                );
            }
        }
    }
}

/// The most security groups one role of a launch may name: a node is a member of at most as
/// many groups as AWS publishes per network interface (Amazon VPC quotas, "Security groups per
/// network interface"), which is also as many as the service that owns instances launches one
/// with.
const MAX_SECURITY_GROUPS_PER_NODE: usize = 16;

/// THE BOUND on the rule: a role may name as many groups as a node may belong to, and a
/// launch naming one more is refused with Amazon EMR's own ceiling sentence, having written no
/// cluster.
///
/// Both published ends are driven: a role naming exactly the maximum has every one of those
/// groups on its node, and a role naming the maximum plus one is refused.
#[tokio::test]
async fn a_role_names_at_most_the_groups_a_node_may_belong_to() {
    let emulator = emulator();
    let (vpc_id, subnet_id) = network(&emulator).await;
    let core = security_group(&emulator, &vpc_id, "emr-core").await;
    // One group more than a node may belong to, so the case AT the bound and the case one
    // past it name groups that all exist.
    let mut primary_groups: Vec<String> = Vec::new();
    for index in 0..=MAX_SECURITY_GROUPS_PER_NODE {
        primary_groups.push(security_group(&emulator, &vpc_id, &format!("emr-primary-{index}")).await);
    }
    let launch = |additional: &[String]| -> Value {
        json!({
            "Name": "the primary role names its groups",
            "ReleaseLabel": RELEASE_LABEL,
            "JobFlowRole": INSTANCE_PROFILE,
            "ServiceRole": SERVICE_ROLE,
            "Instances": {
                "KeepJobFlowAliveWhenNoSteps": true,
                "Ec2SubnetId": subnet_id,
                "EmrManagedMasterSecurityGroup": primary_groups[0],
                "EmrManagedSlaveSecurityGroup": core,
                "AdditionalMasterSecurityGroups": additional,
                "InstanceGroups": [
                    {
                        "Name": "primary",
                        "InstanceRole": "MASTER",
                        "InstanceType": INSTANCE_TYPE,
                        "InstanceCount": 1,
                    },
                    {
                        "Name": "core",
                        "InstanceRole": "CORE",
                        "InstanceType": INSTANCE_TYPE,
                        "InstanceCount": 1,
                    },
                ],
            },
        })
    };

    // AT the bound: the managed group and the additions together are as many as a node may
    // belong to, and the node is a member of all of them.
    let at_the_bound = &primary_groups[1..MAX_SECURITY_GROUPS_PER_NODE];
    let cluster_id = emr(&emulator.router, "RunJobFlow", launch(at_the_bound)).await["JobFlowId"]
        .as_str()
        .expect("RunJobFlow answers a JobFlowId")
        .to_string();
    let expected: BTreeSet<String> = primary_groups[..MAX_SECURITY_GROUPS_PER_NODE]
        .iter()
        .cloned()
        .collect();
    let case = format!("a primary role naming {MAX_SECURITY_GROUPS_PER_NODE} groups");
    for ec2_instance_id in ec2_instance_ids(&emulator, &case, &cluster_id, "MASTER", false).await {
        let found = groups_of_instance(&emulator, &ec2_instance_id).await;
        assert_eq!(
            found, expected,
            "case {case:?}: the primary node {ec2_instance_id} must be a member of every group \
             its role names, got {found:?}"
        );
    }

    // One PAST it: the launch is refused, and no cluster is written for it.
    let past_the_bound = &primary_groups[1..=MAX_SECURITY_GROUPS_PER_NODE];
    let (status, payload) = emr_call(&emulator.router, "RunJobFlow", launch(past_the_bound)).await;
    let case = format!(
        "a primary role naming {} groups",
        MAX_SECURITY_GROUPS_PER_NODE + 1
    );
    assert_eq!(
        status, 400,
        "case {case:?}: the launch must be refused with HTTP 400, got {status} with {payload}"
    );
    let kind = payload["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        kind, "ValidationException",
        "case {case:?}: the refusal must be a ValidationException, got {payload}"
    );
    let said = payload["message"]
        .as_str()
        .or_else(|| payload["Message"].as_str())
        .unwrap_or_default();
    assert_eq!(
        said,
        format!(
            "AdditionalMasterSecurityGroups carries {} security groups; a node is launched with \
             at most {MAX_SECURITY_GROUPS_PER_NODE}",
            MAX_SECURITY_GROUPS_PER_NODE + 1
        ),
        "case {case:?}: wrong refusal sentence, got {payload}"
    );
    let clusters = emr(&emulator.router, "ListClusters", json!({})).await["Clusters"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .len();
    assert_eq!(
        clusters, 1,
        "case {case:?}: a refused launch must write no cluster, got {clusters} in all"
    );
}

/// The groups a node runs behind are the ones the launch named for ITS role: a cluster whose
/// two roles name different groups has no node in the other role's group.
///
/// The membership is read per role rather than as a set over the cluster, so a launch that
/// applied one role's groups to every node — or every role's groups to every node — fails
/// here even though each named group is attached to something.
#[tokio::test]
async fn a_node_is_not_a_member_of_the_other_role_s_groups() {
    let emulator = emulator();
    let (vpc_id, subnet_id) = network(&emulator).await;
    let primary = security_group(&emulator, &vpc_id, "emr-primary").await;
    let core = security_group(&emulator, &vpc_id, "emr-core").await;
    let extra_master = security_group(&emulator, &vpc_id, "emr-extra-master").await;
    let extra_slave = security_group(&emulator, &vpc_id, "emr-extra-slave").await;
    let cluster_id = launch(
        &emulator,
        "roles name different groups",
        json!({
            "KeepJobFlowAliveWhenNoSteps": true,
            "Ec2SubnetId": subnet_id,
            "EmrManagedMasterSecurityGroup": primary,
            "EmrManagedSlaveSecurityGroup": core,
            "AdditionalMasterSecurityGroups": [extra_master],
            "AdditionalSlaveSecurityGroups": [extra_slave],
            "InstanceGroups": [
                {
                    "Name": "primary",
                    "InstanceRole": "MASTER",
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 1,
                },
                {
                    "Name": "core",
                    "InstanceRole": "CORE",
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 2,
                },
            ],
        }),
    )
    .await;

    for (role, mine, theirs) in [
        ("MASTER", [&primary, &extra_master], [&core, &extra_slave]),
        ("CORE", [&core, &extra_slave], [&primary, &extra_master]),
    ] {
        let case = format!("the {role} nodes");
        let ids = ec2_instance_ids(&emulator, &case, &cluster_id, role, false).await;
        for ec2_instance_id in &ids {
            let found = groups_of_instance(&emulator, ec2_instance_id).await;
            for group_id in mine {
                assert!(
                    found.contains(group_id),
                    "case {case:?}: {ec2_instance_id} must be a member of its own role's \
                     group {group_id}, got {found:?}"
                );
            }
            for group_id in theirs {
                assert!(
                    !found.contains(group_id),
                    "case {case:?}: {ec2_instance_id} must not be a member of the other \
                     role's group {group_id}, got {found:?}"
                );
            }
        }
    }
}
