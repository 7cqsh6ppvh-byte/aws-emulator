// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 instances an Amazon EMR instance group holds follow its TARGET, over the
//! whole assembled router, with every reference the launch names resolved in the service that
//! owns it.
//!
//! THE RULE under test: **whatever moves a non-primary instance group's target instance count
//! — a `ModifyInstanceGroups` resize ("the input parameters include the new target instance
//! count for the group", `ModifyInstanceGroups` doc) or a managed scaling activity inside the
//! policy's `ComputeLimits` ("the upper boundary of Amazon EC2 units … managed scaling
//! activities are not allowed beyond this boundary", `ComputeLimits$MaximumCapacityUnits`) —
//! Amazon EMR provisions the group up to that target and releases what is past it:
//! `InstanceGroup$RequestedInstanceCount` ("the target number of instances for the instance
//! group") reports the new target, `ListInstances` reports one live `Instance$Ec2InstanceId`
//! per instance up to it — keeping every id the group already held and adding brand-new ones
//! — `InstanceGroup$RunningInstanceCount` ("the number of instances currently running in this
//! instance group") catches up, each added id is an instance Amazon EC2 itself reports running
//! with the group's `InstanceType` in the cluster's `Ec2SubnetId`, and the group that runs the
//! primary node, which "cannot be scaled after initial configuration" (`ComputeLimits` doc),
//! keeps the capacity it launched with.**
//!
//! Only a cross-service suite can pin this, which is why it lives here: IAM holds the service
//! role and the instance profile the launch names, Amazon EC2 holds the private subnet the
//! nodes are placed in and the instances themselves, and Amazon EMR is asked for nothing but
//! what it reports. Every added instance is resolved with Amazon EC2's own `DescribeInstances`
//! — never through anything this suite handed Amazon EMR — so a group that reports capacity it
//! never provisioned cannot pass. It therefore runs against the WHOLE `build_router` service
//! set, with every call made the way a client makes it.
//!
//! The rows differ along what the rule generalises over: WHAT moved the target (a caller's
//! resize, a managed scaling activity), the DIRECTION of the move (up, down, and a ceiling the
//! cluster already holds, which moves nothing), and the SIZE of it (one instance, several).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the zone the subnet lives in.
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";

/// The roles a launch names: the role Amazon EMR acts under and the instance profile its
/// nodes run as, both created in IAM before any cluster names them.
const SERVICE_ROLE: &str = "emr-capacity-service-role";
const INSTANCE_PROFILE: &str = "emr-capacity-ec2-role";

/// The release every launch here names, and the type every collection provisions.
const RELEASE_LABEL: &str = "emr-6.15.0";
const INSTANCE_TYPE: &str = "m5.xlarge";

/// The `InstanceState` values a client asks `ListInstances` for when it wants the nodes that
/// are not gone — "AWAITING_FULFILLMENT", "PROVISIONING", "BOOTSTRAPPING" and "RUNNING" of
/// `com.amazonaws.emr#InstanceState`, spelled out here rather than imported from the service
/// crate so a wrong constant in the implementation cannot make this suite pass.
const LIVE_STATES: [&str; 4] = [
    "AWAITING_FULFILLMENT",
    "PROVISIONING",
    "BOOTSTRAPPING",
    "RUNNING",
];

/// The states Amazon EC2 reports for an instance that is up, and for one it has released
/// (`InstanceState$Name`: `pending | running | shutting-down | terminated | stopping |
/// stopped`).
const EC2_UP: [&str; 2] = ["pending", "running"];
const EC2_GONE: [&str; 2] = ["shutting-down", "terminated"];

/// How long a poll looks for a condition before giving up, and how often it looks.
///
/// Deliberately far above what any condition here needs — a cluster's whole launch is a
/// handful of seconds and a moved target is settled in under one — so a host running the
/// whole workspace at once still reaches it. Every wait is on the CONDITION: a row ends as
/// soon as its condition holds, so nothing here depends on how fast the host runs.
const DEADLINE: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many steps a row queues when it needs the cluster to be carrying submitted work: the
/// demand a managed scaling activity reads. Each one's failure is its own
/// (`ActionOnFailure: CONTINUE`), so the cluster stays up whatever its queue comes to, and
/// there are several so the queue still holds work while the row reads the capacity it asks
/// for.
const QUEUED_WORK: usize = 8;

/// The whole emulator over one engine, exactly as `core/router/src/lib.rs` assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: the router above runs with authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One Amazon EMR call (`awsJson1_1`, `ElasticMapReduce.<Operation>`) that must be served.
async fn emr(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("elasticmapreduce.{REGION}.amazonaws.com"))
        .header("authorization", authorization("elasticmapreduce"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("ElasticMapReduce.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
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

/// One `awsQuery` call (IAM, Amazon EC2) that must be served, as the text it answered.
async fn query(router: &MultiServiceRouter, case: &str, service: &str, body: &str) -> String {
    let host = if service == "iam" {
        "iam.amazonaws.com".to_string()
    } else {
        format!("{service}.{REGION}.amazonaws.com")
    };
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("authorization", authorization(service))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body.to_owned()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {service}, got {status} with {text}"
    );
    text
}

/// The text of the first `<name>…</name>` element of an `awsQuery` answer.
fn element(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].to_string())
}

/// A trust policy admitting `principal` and nothing else, in the form an `awsQuery` form body
/// carries it: its quotes and spaces percent-encoded.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
    .replace('"', "%22")
    .replace(' ', "%20")
}

/// The IAM role Amazon EMR acts under and the instance profile its nodes run as, each created
/// through the service that owns it — so the launches below name references that really
/// resolve.
async fn roles(router: &MultiServiceRouter) {
    let case = "setup";
    query(
        router,
        case,
        "iam",
        &format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={SERVICE_ROLE}\
             &AssumeRolePolicyDocument={}",
            trust_policy("elasticmapreduce.amazonaws.com")
        ),
    )
    .await;
    query(
        router,
        case,
        "iam",
        &format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={INSTANCE_PROFILE}\
             &AssumeRolePolicyDocument={}",
            trust_policy("ec2.amazonaws.com")
        ),
    )
    .await;
    query(
        router,
        case,
        "iam",
        &format!(
            "Action=CreateInstanceProfile&Version=2010-05-08\
             &InstanceProfileName={INSTANCE_PROFILE}&Path=/"
        ),
    )
    .await;
    query(
        router,
        case,
        "iam",
        &format!(
            "Action=AddRoleToInstanceProfile&Version=2010-05-08\
             &InstanceProfileName={INSTANCE_PROFILE}&RoleName={INSTANCE_PROFILE}"
        ),
    )
    .await;
}

/// A private Amazon VPC with one subnet and the Amazon S3 gateway endpoint a cluster with no
/// route out reaches the object store through, all minted by the service that owns them. The
/// subnet is what every launch below places its nodes in.
async fn private_subnet(router: &MultiServiceRouter) -> String {
    let case = "setup";
    let answered = query(
        router,
        case,
        "ec2",
        "Action=CreateVpc&Version=2016-11-15&CidrBlock=10.0.0.0%2F16",
    )
    .await;
    let vpc_id = element(&answered, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc reports the VPC it minted"));
    let answered = query(
        router,
        case,
        "ec2",
        &format!(
            "Action=CreateSubnet&Version=2016-11-15&VpcId={vpc_id}\
             &CidrBlock=10.0.1.0%2F24&AvailabilityZone={ZONE}"
        ),
    )
    .await;
    let subnet_id = element(&answered, "subnetId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubnet reports the subnet it minted"));
    query(
        router,
        case,
        "ec2",
        &format!(
            "Action=CreateVpcEndpoint&Version=2016-11-15&VpcId={vpc_id}\
             &ServiceName=com.amazonaws.{REGION}.s3&VpcEndpointType=Gateway"
        ),
    )
    .await;
    subnet_id
}

/// One instance group configuration: `role` provisioned as `count` instances of
/// [`INSTANCE_TYPE`].
fn group(role: &str, count: i64) -> Value {
    json!({
        "Name": format!("{role}-group"),
        "InstanceRole": role,
        "InstanceType": INSTANCE_TYPE,
        "InstanceCount": count,
    })
}

/// A queue of steps for a cluster to hold: the submitted work a managed scaling activity reads
/// as the demand on its core and task capacity.
fn submitted_work() -> Value {
    Value::Array(
        (0..QUEUED_WORK)
            .map(|ordinal| {
                json!({
                    "Name": format!("submitted-work-{ordinal}"),
                    "ActionOnFailure": "CONTINUE",
                    "HadoopJarStep": {
                        "Jar": "command-runner.jar",
                        "Args": ["spark-submit", "s3://emr-capacity/work.py"],
                    },
                })
            })
            .collect(),
    )
}

/// A cluster launched into `subnet_id` with `groups`, carrying the top-level members `extra`
/// names, answering the id Amazon EMR minted for it.
async fn launch(
    router: &MultiServiceRouter,
    case: &str,
    subnet_id: &str,
    groups: Vec<Value>,
    extra: Value,
) -> String {
    let mut request = json!({
        "Name": case,
        "ReleaseLabel": RELEASE_LABEL,
        "Applications": [{ "Name": "Hadoop" }],
        "ServiceRole": SERVICE_ROLE,
        "JobFlowRole": INSTANCE_PROFILE,
        "Instances": {
            // The cluster stays up with no step still to run, so every row reads a live
            // cluster: "the cluster transitions to the WAITING state rather than shutting
            // down after the steps have completed" (`RunJobFlow` doc).
            "KeepJobFlowAliveWhenNoSteps": true,
            "Ec2SubnetId": subnet_id,
            "InstanceGroups": groups,
        },
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    let launched = emr(router, case, "RunJobFlow", request).await;
    launched["JobFlowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: RunJobFlow answers a JobFlowId, got {launched}"))
        .to_string()
}

/// What one instance group of a cluster reports: its id, its target and what it runs.
#[derive(Debug, Clone)]
struct Group {
    id: String,
    requested: i64,
    running: i64,
}

/// The instance groups of `cluster_id`, by `InstanceGroupType`.
async fn groups_by_role(
    router: &MultiServiceRouter,
    case: &str,
    cluster_id: &str,
) -> BTreeMap<String, Group> {
    emr(
        router,
        case,
        "ListInstanceGroups",
        json!({ "ClusterId": cluster_id }),
    )
    .await["InstanceGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|reported| {
            (
                reported["InstanceGroupType"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                Group {
                    id: reported["Id"].as_str().unwrap_or_default().to_string(),
                    requested: reported["RequestedInstanceCount"].as_i64().unwrap_or(-1),
                    running: reported["RunningInstanceCount"].as_i64().unwrap_or(-1),
                },
            )
        })
        .collect()
}

/// The `Ec2InstanceId`s `ListInstances` reports for `group_id` in a state that is not gone —
/// the listing a client waiting for a resize reads, filtered exactly as one filters it:
/// "InstanceGroupId — the unique identifier of the instance group for which to list the
/// instances" and `InstanceStates` (`ListInstances` doc).
async fn live_ids(
    router: &MultiServiceRouter,
    case: &str,
    cluster_id: &str,
    group_id: &str,
) -> Vec<String> {
    emr(
        router,
        case,
        "ListInstances",
        json!({
            "ClusterId": cluster_id,
            "InstanceGroupId": group_id,
            "InstanceStates": LIVE_STATES,
        }),
    )
    .await["Instances"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|instance| instance["Ec2InstanceId"].as_str().map(str::to_string))
        .collect()
}

/// Look until `role`'s group holds `expected` live ids and reports them as running, answering
/// them. A row ends as soon as that holds.
async fn settled_ids(
    router: &MultiServiceRouter,
    case: &str,
    cluster_id: &str,
    role: &str,
    expected: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let groups = groups_by_role(router, case, cluster_id).await;
        let group = groups
            .get(role)
            .unwrap_or_else(|| panic!("case {case:?}: the cluster carries a {role} group"));
        let ids = live_ids(router, case, cluster_id, &group.id).await;
        if ids.len() == expected && group.running == expected as i64 {
            return ids;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the {role} group to hold {expected} live instances and to \
             report {expected} running, got {} live ({ids:?}) and {group:?}",
            ids.len()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look until `cluster_id` reports `state`, which is a move the clock owes once the launch has
/// been accepted.
async fn settled_cluster(router: &MultiServiceRouter, case: &str, cluster_id: &str, state: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emr(
            router,
            case,
            "DescribeCluster",
            json!({ "ClusterId": cluster_id }),
        )
        .await;
        let reported = described["Cluster"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if reported == state {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the cluster in {state}, got {reported} ({})",
            described["Cluster"]["Status"]
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What Amazon EC2 itself holds for `ec2_instance_id`: its state, its type and its subnet —
/// resolved in the service that OWNS instances, through its own `DescribeInstances`.
async fn held_in_ec2(
    router: &MultiServiceRouter,
    case: &str,
    ec2_instance_id: &str,
) -> (String, String, String) {
    let answered = query(
        router,
        case,
        "ec2",
        &format!("Action=DescribeInstances&Version=2016-11-15&InstanceId.1={ec2_instance_id}"),
    )
    .await;
    let state = element(&answered, "instanceState")
        .and_then(|state| element(&state, "name"))
        .unwrap_or_default();
    (
        state,
        element(&answered, "instanceType").unwrap_or_default(),
        element(&answered, "subnetId").unwrap_or_default(),
    )
}

/// Look until Amazon EC2 reports `ec2_instance_id` in one of `states`, which is how an
/// instance it has just launched or just released settles.
async fn settled_in_ec2(
    router: &MultiServiceRouter,
    case: &str,
    ec2_instance_id: &str,
    states: &[&str],
) -> (String, String, String) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = held_in_ec2(router, case, ec2_instance_id).await;
        if states.contains(&held.0.as_str()) {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected Amazon EC2 to report {ec2_instance_id} in one of \
             {states:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the resize table: the capacity the core group launches with and the target a
/// caller then asks it for.
struct Resize {
    case: &'static str,
    launched: i64,
    target: i64,
}

/// THE RULE for the target a CALLER moves: `ModifyInstanceGroups` "modifies the number of
/// nodes … of an instance group. The input parameters include the new target instance count
/// for the group and the instance group ID", so the group is provisioned up to that target —
/// adding brand-new Amazon EC2 instances beside the ones it already held — or released down to
/// it, while the primary group keeps the capacity it launched with.
///
/// The rows differ along the direction and the size of the move: one instance more, several
/// more, and several fewer.
#[tokio::test]
async fn a_resized_core_group_provisions_the_instances_its_new_target_asks_for() {
    let rows = [
        Resize {
            case: "one core instance more",
            launched: 1,
            target: 2,
        },
        Resize {
            case: "three core instances more",
            launched: 1,
            target: 4,
        },
        Resize {
            case: "two core instances fewer",
            launched: 3,
            target: 1,
        },
    ];

    let router = router();
    roles(&router).await;
    let subnet_id = private_subnet(&router).await;

    // Every row's cluster is launched before any of them is read, so the clock walks them
    // together rather than one launch after another.
    let mut launched: Vec<(&Resize, String)> = Vec::new();
    for row in &rows {
        let cluster_id = launch(
            &router,
            row.case,
            &subnet_id,
            vec![group("MASTER", 1), group("CORE", row.launched)],
            json!({}),
        )
        .await;
        launched.push((row, cluster_id));
    }

    for (row, cluster_id) in &launched {
        let case = row.case;
        settled_cluster(&router, case, cluster_id, "WAITING").await;
        let before = groups_by_role(&router, case, cluster_id).await;
        let core = before["CORE"].clone();
        let primary = before["MASTER"].clone();
        let held = settled_ids(
            &router,
            case,
            cluster_id,
            "CORE",
            usize::try_from(row.launched).unwrap_or_default(),
        )
        .await;
        let primary_ids = settled_ids(&router, case, cluster_id, "MASTER", 1).await;

        emr(
            &router,
            case,
            "ModifyInstanceGroups",
            json!({
                "ClusterId": cluster_id,
                "InstanceGroups": [{ "InstanceGroupId": &core.id, "InstanceCount": row.target }],
            }),
        )
        .await;

        // The target the caller asked for is what the group now reports, and what it holds
        // converges on it.
        let after = settled_ids(
            &router,
            case,
            cluster_id,
            "CORE",
            usize::try_from(row.target).unwrap_or_default(),
        )
        .await;
        let reported = groups_by_role(&router, case, cluster_id).await;
        assert_eq!(
            reported["CORE"].requested, row.target,
            "case {case:?}: the core group must request {} instances, got {:?}",
            row.target, reported["CORE"]
        );

        // A resize ADDS nodes rather than replacing them: a growth keeps every id the group
        // already held, and a shrink keeps the ids it did not release.
        let kept: Vec<&String> = held.iter().filter(|id| after.contains(id)).collect();
        let expected_kept = usize::try_from(row.launched.min(row.target)).unwrap_or_default();
        assert_eq!(
            kept.len(),
            expected_kept,
            "case {case:?}: the group must keep the {expected_kept} id(s) it already held, held \
             {held:?} and now reports {after:?}"
        );

        // Every instance the group reports exists in the service that OWNS instances, as an
        // instance of the group's type in the subnet the launch named.
        for id in &after {
            let (state, instance_type, subnet) = settled_in_ec2(&router, case, id, &EC2_UP).await;
            assert!(
                EC2_UP.contains(&state.as_str()),
                "case {case:?}: Amazon EC2 must hold {id} up, got {state:?}"
            );
            assert_eq!(
                instance_type, INSTANCE_TYPE,
                "case {case:?}: Amazon EC2 must hold {id} as an {INSTANCE_TYPE}, got \
                 {instance_type:?}"
            );
            assert_eq!(
                subnet, subnet_id,
                "case {case:?}: Amazon EC2 must hold {id} in {subnet_id}, got {subnet:?}"
            );
        }

        // And whatever the lowered target released is gone in that same service.
        for id in held.iter().filter(|id| !after.contains(id)) {
            let (state, _, _) = settled_in_ec2(&router, case, id, &EC2_GONE).await;
            assert!(
                EC2_GONE.contains(&state.as_str()),
                "case {case:?}: Amazon EC2 must have released {id}, got {state:?}"
            );
        }

        // "The master node cannot be scaled after initial configuration" (`ComputeLimits`
        // doc): the primary group is untouched by a resize of another group, and the node it
        // holds is none of the core group's.
        let primary_now = groups_by_role(&router, case, cluster_id).await["MASTER"].clone();
        assert_eq!(
            (primary_now.requested, primary_now.running),
            (primary.requested, primary.running),
            "case {case:?}: the primary group must keep the capacity it launched with, got \
             {primary_now:?} after {primary:?}"
        );
        assert_eq!(
            primary_ids,
            settled_ids(&router, case, cluster_id, "MASTER", 1).await,
            "case {case:?}: the primary group must hold the one node it launched with"
        );
        for id in &primary_ids {
            assert!(
                !after.contains(id),
                "case {case:?}: the primary node {id} is none of the core group's, got {after:?}"
            );
        }
    }
}

/// THE RULE for the target a MANAGED SCALING activity moves: the policy's compute limits are
/// where the activity stops — "the upper boundary of Amazon EC2 units … managed scaling
/// activities are not allowed beyond this boundary … applies to the core and task nodes"
/// (`ComputeLimits$MaximumCapacityUnits` and `ManagedScalingPolicy` docs) — so a cluster whose
/// ceiling equals the capacity it already holds grows by nothing however much work it is
/// carrying, and the same work makes it target more core and task capacity once
/// `PutManagedScalingPolicy` raises that ceiling. The capacity it then targets is really
/// provisioned, and the primary group is never part of it.
#[tokio::test]
async fn a_raised_managed_scaling_ceiling_is_what_lets_an_activity_add_real_instances() {
    let case = "a ceiling clamped to the provisioned capacity, then raised";
    /// The ceiling the cluster launches with: exactly the core and task instances it is
    /// provisioned with, so no activity may add to it.
    const CLAMPED: i64 = 2;
    /// The ceiling the policy is then raised to.
    const RAISED: i64 = 5;

    let router = router();
    roles(&router).await;
    let subnet_id = private_subnet(&router).await;
    let cluster_id = launch(
        &router,
        case,
        &subnet_id,
        vec![group("MASTER", 1), group("CORE", 1), group("TASK", 1)],
        json!({
            "ManagedScalingPolicy": {
                "ComputeLimits": {
                    "UnitType": "Instances",
                    "MinimumCapacityUnits": 1,
                    "MaximumCapacityUnits": CLAMPED,
                },
            },
            "Steps": submitted_work(),
        }),
    )
    .await;

    // A cluster that is up with work still in its queue reports `RUNNING`, and that is the
    // state its capacity is read in: the queue holds the demand an activity reads, and every
    // activity the clock owed while the cluster came up has been applied by then.
    settled_cluster(&router, case, &cluster_id, "RUNNING").await;
    let policy = emr(
        &router,
        case,
        "GetManagedScalingPolicy",
        json!({ "ClusterId": &cluster_id }),
    )
    .await;
    assert_eq!(
        policy["ManagedScalingPolicy"]["ComputeLimits"]["MaximumCapacityUnits"].as_i64(),
        Some(CLAMPED),
        "case {case:?}: the policy the launch attached must report its own ceiling, got {policy}"
    );

    let clamped = groups_by_role(&router, case, &cluster_id).await;
    let targeted = |groups: &BTreeMap<String, Group>| -> i64 {
        groups["CORE"].requested + groups["TASK"].requested
    };
    assert_eq!(
        targeted(&clamped),
        CLAMPED,
        "case {case:?}: a ceiling equal to the provisioned capacity adds nothing, got {clamped:?}"
    );
    let core_before = settled_ids(&router, case, &cluster_id, "CORE", 1).await;
    let task_before = settled_ids(&router, case, &cluster_id, "TASK", 1).await;

    emr(
        &router,
        case,
        "PutManagedScalingPolicy",
        json!({
            "ClusterId": &cluster_id,
            "ManagedScalingPolicy": {
                "ComputeLimits": {
                    "UnitType": "Instances",
                    "MinimumCapacityUnits": 1,
                    "MaximumCapacityUnits": RAISED,
                },
            },
        }),
    )
    .await;

    // The same pending work now takes the core and task collections above the old ceiling and
    // no further than the new one.
    let deadline = Instant::now() + DEADLINE;
    let grown = loop {
        let groups = groups_by_role(&router, case, &cluster_id).await;
        if targeted(&groups) > CLAMPED {
            break groups;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the raised ceiling must let the activity target more core and task \
             capacity, got {groups:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert!(
        targeted(&grown) <= RAISED,
        "case {case:?}: the activity must stay inside the ceiling it published, got {grown:?}"
    );
    assert_eq!(
        grown["MASTER"].requested, 1,
        "case {case:?}: the primary group is never scaled, got {grown:?}"
    );

    // And the capacity it targeted is really provisioned: each collection holds that many live
    // instances, every id it already had is still one of them, and each added id is an
    // instance Amazon EC2 itself holds.
    let core_after = settled_ids(
        &router,
        case,
        &cluster_id,
        "CORE",
        usize::try_from(grown["CORE"].requested).unwrap_or_default(),
    )
    .await;
    let task_after = settled_ids(
        &router,
        case,
        &cluster_id,
        "TASK",
        usize::try_from(grown["TASK"].requested).unwrap_or_default(),
    )
    .await;
    for (role, before, after) in [
        ("CORE", &core_before, &core_after),
        ("TASK", &task_before, &task_after),
    ] {
        for id in before {
            assert!(
                after.contains(id),
                "case {case:?}: the {role} group keeps the node it already held, got {after:?}"
            );
        }
    }
    assert!(
        core_after.len() + task_after.len() > usize::try_from(CLAMPED).unwrap_or_default(),
        "case {case:?}: the cluster must hold more non-primary nodes than the clamp allowed, \
         got {core_after:?} and {task_after:?}"
    );
    for id in core_after.iter().chain(&task_after) {
        let (state, instance_type, subnet) = settled_in_ec2(&router, case, id, &EC2_UP).await;
        assert!(
            EC2_UP.contains(&state.as_str()),
            "case {case:?}: Amazon EC2 must hold {id} up, got {state:?}"
        );
        assert_eq!(
            instance_type, INSTANCE_TYPE,
            "case {case:?}: Amazon EC2 must hold {id} as an {INSTANCE_TYPE}, got {instance_type:?}"
        );
        assert_eq!(
            subnet, subnet_id,
            "case {case:?}: Amazon EC2 must hold {id} in {subnet_id}, got {subnet:?}"
        );
    }
}
