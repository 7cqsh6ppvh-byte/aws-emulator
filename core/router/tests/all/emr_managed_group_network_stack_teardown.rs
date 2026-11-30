// SPDX-License-Identifier: CC0-1.0

//! Tearing a CloudFormation network stack down after the Amazon EMR cluster that ran behind
//! the security groups it declared: the groups' owner revokes the ingress Amazon EMR wrote
//! onto them, the cluster is shut down, and `DeleteStack` then takes the stack all the way to
//! `DELETE_COMPLETE`.
//!
//! THE RULE under test: **a stack's deletion waits for a resource whose holder is ITSELF being
//! released, and fails only on a refusal that outlives that release.** The service that owns a
//! resource refuses to delete it while something of its own still holds it — "if you attempt
//! to delete a security group that is associated with an instance or network interface … the
//! operation fails with `DependencyViolation`" (`DeleteSecurityGroup`), and the same for the
//! subnet an instance is still in ("you must terminate all running instances in the subnet
//! before you can delete the subnet", `DeleteSubnet`) — and the instances a workload has just
//! released are exactly such a holder: they are on their way out. `DELETE_IN_PROGRESS` is the
//! status a stack's deletion sits in while that is going on, and `DELETE_FAILED` is the status
//! of a resource the owning service would not delete, not of one it had not let go of yet. So
//! a client that releases a workload and then deletes the stack that declared its network
//! reaches `DELETE_COMPLETE`, whether or not it waited for the release first.
//!
//! The ingress Amazon EMR authorized onto the groups a launch handed it is the owner's to
//! remove (Amazon EMR Management Guide, "Control network traffic with security groups"), which
//! is why the teardown below revokes it first — a rule of a group that is not going anywhere
//! is a dependency that never clears. What this suite pins is the CONVERGENCE of the whole
//! documented teardown: revoke, shut the cluster down, delete the stack — once.
//!
//! Only a cross-service suite can pin this, which is why it lives here: CloudFormation makes
//! the creates and the deletes, Amazon EC2 holds the VPC, the subnet, the groups and the
//! instances, IAM holds the roles the launch names, and Amazon EMR is asked for nothing but
//! what it reports.
//!
//! The rows differ along what the rule generalises over: how the cluster's capacity was asked
//! for (instance fleets, instance groups), how the cluster ended (a `TerminateJobFlows` call,
//! or a transient cluster that shuts itself down) and WHEN the stack is deleted — after the
//! cluster has reported a terminal state, or straight after the call that shuts it down, while
//! its instances are still being released.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, items_of, opt_element, outputs_of};

/// The Region every request below is signed for, and the zone the stack's subnet lives in.
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";

/// The API versions each awsQuery request below carries.
const CFN_VERSION: &str = "2010-05-15";
const EC2_VERSION: &str = "2016-11-15";
const IAM_VERSION: &str = "2010-05-08";

/// The roles every launch names, created in IAM before any cluster names them.
const SERVICE_ROLE: &str = "EMR_DefaultRole";
const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";

/// The release and the instance type every launch here names.
const RELEASE_LABEL: &str = "emr-5.36.1";
const INSTANCE_TYPE: &str = "m5.2xlarge";

/// The protocol of the ONE rule the template declares on each group: "all traffic", whose only
/// source is the sibling group ("-1" is "all protocols", `IpPermission$IpProtocol`). Every
/// inbound rule beside these is one Amazon EMR authorized.
const ALL_TRAFFIC: &str = "-1";

/// The stack statuses a create and a delete are still in flight in, and the ones each must
/// finish in.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// How long a look for a clock-owed move keeps looking, and how often it looks. Generous and
/// only here so a failure is a failure rather than a hang: every wait below is on the
/// CONDITION, so a loaded host delays a row instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(240);
const POLL: Duration = Duration::from_millis(100);

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// One form body: the action, the version and the parameters.
fn form(action: &str, version: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// Send one form-encoded request to the service `signing_name` addresses, answering its status
/// and body.
async fn send(router: &MultiServiceRouter, signing_name: &str, body: String) -> (u16, String) {
    let host = if signing_name == "iam" {
        "iam.amazonaws.com".to_string()
    } else {
        format!("{signing_name}.{REGION}.amazonaws.com")
    };
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/\
                 {signing_name}/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One awsQuery action of `signing_name` that must be served.
async fn query(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = send(router, signing_name, form(action, version, params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One CloudFormation action that must be served.
async fn cfn(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(router, case, "cloudformation", CFN_VERSION, action, params).await
}

/// One Amazon EC2 action that must be served.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(router, case, "ec2", EC2_VERSION, action, params).await
}

/// One Amazon EC2 action, answering its status and body — for the calls whose REFUSAL is what
/// a row reads.
async fn try_ec2(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    send(router, "ec2", form(action, EC2_VERSION, params)).await
}

/// One Amazon EMR call (`awsJson1_1`, `ElasticMapReduce.<Operation>`) that must be served.
async fn emr(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("elasticmapreduce.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("ElasticMapReduce.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/\
                 elasticmapreduce/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {payload}"
    );
    payload
}

/// A trust policy admitting `principal` and nothing else.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// The role Amazon EMR acts under and the instance profile its nodes run as, each created
/// through the service that owns it — so every launch below names references that resolve.
async fn roles(router: &MultiServiceRouter, case: &str) {
    for (role, principal) in [
        (SERVICE_ROLE, "elasticmapreduce.amazonaws.com"),
        (INSTANCE_PROFILE, "ec2.amazonaws.com"),
    ] {
        query(
            router,
            case,
            "iam",
            IAM_VERSION,
            "CreateRole",
            &[
                ("RoleName", role),
                ("AssumeRolePolicyDocument", &trust_policy(principal)),
            ],
        )
        .await;
    }
    query(
        router,
        case,
        "iam",
        IAM_VERSION,
        "CreateInstanceProfile",
        &[("InstanceProfileName", INSTANCE_PROFILE), ("Path", "/")],
    )
    .await;
    query(
        router,
        case,
        "iam",
        IAM_VERSION,
        "AddRoleToInstanceProfile",
        &[
            ("InstanceProfileName", INSTANCE_PROFILE),
            ("RoleName", INSTANCE_PROFILE),
        ],
    )
    .await;
}

/// The network stack: a VPC, one private subnet, the two groups the cluster is handed to manage
/// and the ONE all-traffic rule each of them declares for its sibling — the shape an
/// infrastructure template takes for an Amazon EMR cluster, with the cross rules declared as
/// resources of their own because two groups cannot reference each other inline.
fn template() -> String {
    format!(
        r#"Resources:
  Vpc:
    Type: AWS::EC2::VPC
    Properties:
      CidrBlock: 10.0.0.0/16
  Subnet:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.0.1.0/24
      AvailabilityZone: {ZONE}
  PrimarySg:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the primary node of the cluster
      VpcId: !Ref Vpc
  CoreSg:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the core and task nodes of the cluster
      VpcId: !Ref Vpc
  PrimaryIngress:
    Type: AWS::EC2::SecurityGroupIngress
    Properties:
      GroupId: !Ref PrimarySg
      IpProtocol: "{ALL_TRAFFIC}"
      SourceSecurityGroupId: !Ref CoreSg
  CoreIngress:
    Type: AWS::EC2::SecurityGroupIngress
    Properties:
      GroupId: !Ref CoreSg
      IpProtocol: "{ALL_TRAFFIC}"
      SourceSecurityGroupId: !Ref PrimarySg
Outputs:
  SubnetId:
    Value: !Ref Subnet
  PrimarySgId:
    Value: !Ref PrimarySg
  CoreSgId:
    Value: !Ref CoreSg
  VpcId:
    Value: !Ref Vpc
"#
    )
}

/// The stack as `DescribeStacks` reports it once the operation in flight on it has SETTLED:
/// read again until its status is no longer one of `in_flight`, or the deadline passes.
async fn settled_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    in_flight: &[&str],
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cfn(router, case, "DescribeStacks", &[("StackName", stack)]).await;
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !in_flight.contains(&reported.as_str()) || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Every `ResourceStatusReason` one stack's event stream carries — where the refusal a resource
/// earned is reported, which is what a failed teardown is quoted by.
async fn stack_reasons(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
    let body = cfn(router, case, "DescribeStackEvents", &[("StackName", stack)]).await;
    elements(&body, "ResourceStatusReason")
}

/// One inbound rule of a group as `DescribeSecurityGroupRules` reports it: the rule's own id
/// and the protocol it admits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Rule {
    id: String,
    protocol: String,
}

/// Every inbound rule Amazon EC2 holds for `group_id`, read through the operation that reports
/// each rule's own id.
async fn inbound_rules(router: &MultiServiceRouter, case: &str, group_id: &str) -> Vec<Rule> {
    let body = ec2(
        router,
        case,
        "DescribeSecurityGroupRules",
        &[
            ("Filter.1.Name", "group-id"),
            ("Filter.1.Value.1", group_id),
        ],
    )
    .await;
    let mut found: Vec<Rule> = items_of(&body)
        .into_iter()
        .filter(|item| opt_element(item, "isEgress").as_deref() != Some("true"))
        .filter_map(|item| {
            Some(Rule {
                id: opt_element(item, "securityGroupRuleId")?,
                protocol: opt_element(item, "ipProtocol").unwrap_or_default(),
            })
        })
        .collect();
    found.sort();
    found
}

/// The inbound rules of `group_id` that Amazon EMR authorized: every one that is not the single
/// all-traffic rule the template itself declared.
async fn emr_authored_rules(
    router: &MultiServiceRouter,
    case: &str,
    group_id: &str,
) -> Vec<Rule> {
    inbound_rules(router, case, group_id)
        .await
        .into_iter()
        .filter(|rule| rule.protocol != ALL_TRAFFIC)
        .collect()
}

/// Revoke `rules` from `group_id` by the ids Amazon EC2 minted for them — "you can specify
/// rules using either rule IDs or security group rule properties"
/// (`RevokeSecurityGroupIngress`) — answering how many rules the revoke reported removing.
async fn revoke(
    router: &MultiServiceRouter,
    case: &str,
    group_id: &str,
    rules: &[Rule],
) -> usize {
    let mut params: Vec<(String, String)> = vec![("GroupId".to_string(), group_id.to_string())];
    for (ordinal, rule) in rules.iter().enumerate() {
        params.push((
            format!("SecurityGroupRuleId.{}", ordinal + 1),
            rule.id.clone(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let body = ec2(router, case, "RevokeSecurityGroupIngress", &borrowed).await;
    assert_eq!(
        opt_element(&body, "return").as_deref(),
        Some("true"),
        "case {case:?}: the revoke of {group_id} must report success, got {body}"
    );
    elements(&body, "securityGroupRuleId").len()
}

/// The `Cluster$Status.State` Amazon EMR reports for `cluster_id`.
async fn cluster_state(router: &MultiServiceRouter, case: &str, cluster_id: &str) -> String {
    emr(
        router,
        case,
        "DescribeCluster",
        json!({ "ClusterId": cluster_id }),
    )
    .await["Cluster"]["Status"]["State"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look until `cluster_id` reports a state `wanted` accepts, answering the state it reached.
async fn cluster_reaches<Wanted>(
    router: &MultiServiceRouter,
    case: &str,
    cluster_id: &str,
    wanted: Wanted,
) -> String
where
    Wanted: Fn(&str) -> bool,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        let state = cluster_state(router, case, cluster_id).await;
        if wanted(&state) || Instant::now() >= deadline {
            return state;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// How a row asks for the cluster's capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capacity {
    /// Instance fleets, as the recorded stack's cluster asks for them.
    Fleets,
    /// Instance groups, the other collection type a launch can name.
    Groups,
}

/// One row: how the capacity is asked for, whether the cluster is shut down by a call (as
/// against shutting itself down), whether the teardown WAITS for the cluster to report a
/// terminal state before deleting the stack, and the stack name the row deploys under.
struct Row {
    case: &'static str,
    capacity: Capacity,
    terminated_by_a_call: bool,
    waits_for_termination: bool,
    stack: &'static str,
}

/// The `Instances` member of a row's launch, naming the two managed groups and the stack's
/// subnet.
fn instances(row: &Row, subnet_id: &str, primary: &str, core: &str) -> Value {
    let mut instances = json!({
        "KeepJobFlowAliveWhenNoSteps": row.terminated_by_a_call,
        "EmrManagedMasterSecurityGroup": primary,
        "EmrManagedSlaveSecurityGroup": core,
    });
    match row.capacity {
        Capacity::Fleets => {
            instances["Ec2SubnetIds"] = json!([subnet_id]);
            instances["InstanceFleets"] = json!([
                {
                    "Name": "primary",
                    "InstanceFleetType": "MASTER",
                    "TargetOnDemandCapacity": 1,
                    "InstanceTypeConfigs": [{ "InstanceType": INSTANCE_TYPE }],
                },
                {
                    "Name": "core",
                    "InstanceFleetType": "CORE",
                    "TargetOnDemandCapacity": 1,
                    "InstanceTypeConfigs": [{ "InstanceType": INSTANCE_TYPE }],
                },
            ]);
        }
        Capacity::Groups => {
            instances["Ec2SubnetId"] = json!(subnet_id);
            instances["InstanceGroups"] = json!([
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
            ]);
        }
    }
    instances
}

/// Deploy one row's stack, run a cluster behind the groups it declared, tear the groups' rules
/// down the way the documented teardown does and then delete the stack ONCE.
async fn converges(row: &Row) {
    let case = row.case;
    let router = router();
    roles(&router, case).await;

    let created = cfn(
        &router,
        case,
        "CreateStack",
        &[("StackName", row.stack), ("TemplateBody", &template())],
    )
    .await;
    // The stack's own ID, which is how a stack is read once it has been DELETED: "deleted
    // stacks … you must specify the unique stack ID" (`DescribeStacks$StackName`).
    let stack_id = element(&created, "StackId");
    let described = settled_stack(&router, case, &stack_id, &[CREATE_IN_PROGRESS]).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: the network stack must complete; it recorded {:?}",
        stack_reasons(&router, case, &stack_id).await,
    );
    let outputs = outputs_of(&described);
    let output = |key: &str| {
        outputs
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no {key} output, got {outputs:?}"))
    };
    let subnet_id = output("SubnetId");
    let primary = output("PrimarySgId");
    let core = output("CoreSgId");
    let vpc_id = output("VpcId");

    // The cluster the stack's network is for, launched behind the two groups the stack
    // declared.
    let launched = emr(
        &router,
        case,
        "RunJobFlow",
        json!({
            "Name": row.stack,
            "ReleaseLabel": RELEASE_LABEL,
            "Applications": [{ "Name": "Spark" }],
            "ServiceRole": SERVICE_ROLE,
            "JobFlowRole": INSTANCE_PROFILE,
            "Instances": instances(row, &subnet_id, &primary, &core),
        }),
    )
    .await;
    let cluster_id = launched["JobFlowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: RunJobFlow answers a JobFlowId, got {launched}"))
        .to_string();

    if row.terminated_by_a_call {
        let state = cluster_reaches(&router, case, &cluster_id, |state| state == "WAITING").await;
        assert_eq!(
            state, "WAITING",
            "case {case:?}: the cluster must come up and stay up, got {state:?}"
        );

        // While it is up, the groups the launch handed Amazon EMR carry ingress BEYOND the one
        // rule the template declared on each: the paths Amazon EMR authorizes for the cluster
        // it manages.
        for group_id in [&primary, &core] {
            let authored = emr_authored_rules(&router, case, group_id).await;
            assert!(
                !authored.is_empty(),
                "case {case:?}: Amazon EMR must have authorized ingress onto {group_id}, which \
                 holds only {:?}",
                inbound_rules(&router, case, group_id).await
            );
        }

        // And while they are there they hold the groups they reference undeletable, which is
        // what makes the revoke the first step of the teardown.
        let (status, body) = try_ec2(&router, "DeleteSecurityGroup", &[("GroupId", &primary)]).await;
        assert_eq!(
            (status, opt_element(&body, "Code").unwrap_or_default()),
            (400, "DependencyViolation".to_string()),
            "case {case:?}: {primary} is referenced by rules of a running cluster, so its \
             delete must be refused, got {status} with body {body}"
        );

        emr(
            &router,
            case,
            "TerminateJobFlows",
            json!({ "JobFlowIds": [cluster_id.clone()] }),
        )
        .await;
    }

    // The cluster's own end: a row that waits for it reads a cluster that is gone, and one
    // that does not goes straight on to the teardown while the capacity is still being
    // released.
    let state = cluster_reaches(&router, case, &cluster_id, |state| {
        !row.waits_for_termination || state.starts_with("TERMINATED")
    })
    .await;
    assert!(
        state.starts_with("TERMINATED") || !row.waits_for_termination,
        "case {case:?}: the cluster must reach a terminal state, got {state:?}"
    );

    // The teardown's first step: the groups' OWNER revokes what Amazon EMR wrote, and the
    // revoke reports a non-zero count of removed rules.
    let mut revoked = 0_usize;
    for group_id in [&primary, &core] {
        let authored = emr_authored_rules(&router, case, group_id).await;
        if authored.is_empty() {
            continue;
        }
        let count = revoke(&router, case, group_id, &authored).await;
        assert_eq!(
            count,
            authored.len(),
            "case {case:?}: the revoke of {group_id} must report the {} rules it removed",
            authored.len()
        );
        revoked += count;
    }
    assert!(
        revoked > 0,
        "case {case:?}: Amazon EMR's ingress must have been there to revoke"
    );

    // What is left on each group is exactly the one all-traffic rule the template declared.
    for group_id in [&primary, &core] {
        let remaining: BTreeSet<String> = inbound_rules(&router, case, group_id)
            .await
            .into_iter()
            .map(|rule| rule.protocol)
            .collect();
        assert_eq!(
            remaining,
            [ALL_TRAFFIC.to_string()].into_iter().collect::<BTreeSet<_>>(),
            "case {case:?}: only the template's own rule may be left on {group_id}"
        );
    }

    // And then the stack deletes, in ONE `DeleteStack`: what is left holding the network is
    // the cluster's own capacity, which is being released, so the deletion waits for that
    // release rather than failing on it.
    cfn(&router, case, "DeleteStack", &[("StackName", row.stack)]).await;
    let described = settled_stack(&router, case, &stack_id, &[DELETE_IN_PROGRESS]).await;
    let reported = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, DELETE_COMPLETE,
        "case {case:?}: the stack must delete once Amazon EMR's rules are revoked and the \
         cluster has been shut down, got {reported:?}; it recorded {:?}",
        stack_reasons(&router, case, &stack_id).await,
    );

    // ...and the resources it declared are gone from the service that owned them.
    for (action, params) in [
        ("DescribeSecurityGroups", ("GroupId.1", primary.as_str())),
        ("DescribeSecurityGroups", ("GroupId.1", core.as_str())),
        ("DescribeSubnets", ("SubnetId.1", subnet_id.as_str())),
        ("DescribeVpcs", ("VpcId.1", vpc_id.as_str())),
    ] {
        let (status, body) = try_ec2(&router, action, &[params]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: {} must no longer resolve in Amazon EC2 after the stack is gone, \
             got {status} with body {body}",
            params.1
        );
    }
}

/// The recorded shape: instance fleets, shut down by a `TerminateJobFlows` call.
#[tokio::test]
async fn a_fleet_cluster_leaves_its_stacks_network_deletable_in_one_pass() {
    converges(&Row {
        case: "instance fleets, terminated by a call",
        capacity: Capacity::Fleets,
        terminated_by_a_call: true,
        waits_for_termination: true,
        stack: "emr-managed-groups-fleets",
    })
    .await;
}

/// The same rule where the capacity was asked for as instance GROUPS and the cluster shuts
/// ITSELF down — nothing calls `TerminateJobFlows` for it.
#[tokio::test]
async fn a_transient_instance_group_cluster_leaves_its_stacks_network_deletable() {
    converges(&Row {
        case: "instance groups, a transient cluster",
        capacity: Capacity::Groups,
        terminated_by_a_call: false,
        waits_for_termination: true,
        stack: "emr-managed-groups-transient",
    })
    .await;
}

/// The shape of the recorded client: the stack is deleted STRAIGHT AFTER the call that shuts
/// the cluster down, while the capacity it was holding is still being released — the deletion
/// waits for that release instead of failing on it.
#[tokio::test]
async fn a_stack_deleted_while_the_clusters_capacity_is_still_being_released() {
    converges(&Row {
        case: "instance fleets, deleted right after the terminate call",
        capacity: Capacity::Fleets,
        terminated_by_a_call: true,
        waits_for_termination: false,
        stack: "emr-managed-groups-impatient",
    })
    .await;
}