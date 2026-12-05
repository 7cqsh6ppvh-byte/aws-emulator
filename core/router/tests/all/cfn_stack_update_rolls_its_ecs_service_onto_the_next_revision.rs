// SPDX-License-Identifier: CC0-1.0

//! A stack update that restates a CREATE-ONLY property of an `AWS::ECS::TaskDefinition` rolls
//! the `AWS::ECS::Service` that references it onto the next revision of the family, and the
//! tasks the service was running are replaced.
//!
//! RULE under test: **a declaration that restates a property the owning service fixes when it
//! makes the resource asks for a NEW resource, so CloudFormation creates it and re-points every
//! declaration that reads it at the identity that service really minted — and the resource
//! reading it is then updated through its own service's update API with that identity.** For an
//! Amazon ECS task-definition revision that identity is the revision itself ("the revision is a
//! version number of a task definition in a family… each time that you register a new revision
//! of a task definition in the same family, the revision value always increases by one"), and
//! the update it drives is `UpdateService$taskDefinition`, whose own member states what the
//! service then does: "if you modify the task definition with `UpdateService`, Amazon ECS spawns
//! a task with the new version of the task definition and then stops an old task after the new
//! version is running. This parameter triggers a new service deployment." So after such a stack
//! update the service reports the NEXT revision of the same family and the set of its `RUNNING`
//! task ARNs is disjoint from the set it reported before — none of the old tasks is still the
//! workload being served.
//!
//! The BOUNDARY is the member whose own doc says the opposite: `UpdateService$desiredCount` is
//! "the number of instantiations of the task to place and keep running in your service. This
//! parameter doesn't trigger a new service deployment." A stack update that restates only the
//! service's `DesiredCount` registers no revision and replaces no task — the tasks already
//! running keep running, and the service holds the new count beside them.
//!
//! Sources: `smithy_query(query="doc",shape="TaskDefinition",member="revision")`,
//! `smithy_query(query="doc",shape="UpdateServiceRequest",member="taskDefinition")` and
//! `smithy_query(query="doc",shape="UpdateServiceRequest",member="desiredCount")` for the three
//! sentences above; `smithy_query(query="operation",operation="ListTasks")` for the
//! `desiredStatus` filter the task sets below are read under;
//! `smithy_query(query="operation",operation="DescribeServices")` for `Service$taskDefinition`
//! and `Service$runningCount`. AWS's CloudFormation resource reference for
//! `AWS::ECS::TaskDefinition` publishes every property of the type with "Update requires:
//! `Replacement`" — a revision is immutable, and `RegisterTaskDefinition` is the only call that
//! states a configuration — which is what makes each row's changed property a create-only one.
//!
//! The rows differ along what the rule generalises over: WHICH create-only property the update
//! restates (the tag inside the container's image reference, the task's `Cpu` and `Memory` pair,
//! and the value of a container environment entry — a scalar nested in a list, a pair of
//! top-level scalars, and a scalar nested two levels down) and HOW MANY tasks the service holds
//! while it rolls (one, and two, so the assertion is about a SET rather than a single ARN).
//!
//! Four crates have to agree for that to hold, which is why this suite lives here:
//! CloudFormation makes every create and update call and decides which of them is a
//! replacement, IAM holds the execution role the revision names, Amazon EC2 owns the network the
//! tasks are placed in, and Amazon ECS owns the family, its revisions, the service and the tasks
//! the rollout replaces. Nothing reaches into a store: every fact asserted is read back through
//! the owning service's own API.
//!
//! Every clock-owed move (the stack's resources coming up, a task's placement and start, the
//! rollout's own steps) is POLLED for until it holds, never slept for, and each deadline is only
//! here so a failure is a failure rather than a hang: nothing asserts how long anything took.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder, element readers and output reader this test crate keeps for
// awsQuery suites (`all/query_wire.rs`: "Nothing new should write another one — call this
// module").
use crate::query_wire::{elements, form_encode, opt_element, outputs_of};

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The API versions a CloudFormation and an ec2Query request carry.
const CFN_API_VERSION: &str = "2010-05-15";
const EC2_API_VERSION: &str = "2016-11-15";

/// The `X-Amz-Target` prefix of the awsJson service this suite drives.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The one container of every revision below, and the environment entry whose value one row
/// restates.
const CONTAINER: &str = "app";
const ENV_NAME: &str = "DEPLOYED_RELEASE";

/// The capability a create has to acknowledge for a template that creates IAM resources
/// (`CreateStack$Capabilities`).
const IAM_CAPABILITY: &str = "CAPABILITY_IAM";

/// The stack statuses a deployment is still in flight in, and the two it finishes a create and
/// an update in.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_COMPLETE_CLEANUP: &str = "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS";
const ROLLBACK_IN_PROGRESS: &str = "ROLLBACK_IN_PROGRESS";
const UPDATE_ROLLBACK_IN_PROGRESS: &str = "UPDATE_ROLLBACK_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// `Task$lastStatus` and the `ListTasks$desiredStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The managed policy AWS publishes for a task execution role
/// (`AmazonECSTaskExecutionRolePolicy`, the task execution role of the Amazon ECS Developer
/// Guide), which is what the declared role's permissions are.
const MANAGED_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The segment an Amazon ECS task-definition ARN carries its family and revision after
/// (`arn:<partition>:ecs:<region>:<account>:task-definition/<family>:<revision>`).
const TASK_DEFINITION_SEGMENT: &str = "task-definition/";

/// How long each wait below looks for its CONDITION, and how often it looks again. Many times
/// the span the moves it waits on take: the deadline is only here so a failure is a failure
/// rather than a hang.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(100);

/// The registry and repository every row's container image addresses: the public gallery's
/// mirror of an official image whose releases this emulator holds
/// (`service_com_amazonaws_ecrpublic_spencerfrontendservice::state::published_images`, the
/// catalogue of mirrored repositories and their published tags).
const IMAGE_REPOSITORY: &str = "public.ecr.aws/docker/library/busybox";

/// Two tags that repository publishes, which is what the image-tag row rolls between. Both are
/// entries of that same catalogue's tag list for the repository, so each names a release the
/// mirror really serves.
const FIRST_IMAGE_TAG: &str = "1.36";
const ROLLED_IMAGE_TAG: &str = "1.37";

/// The parameter values ONE deployment of the row's template carries. Every one of them reaches
/// a property AWS's resource reference publishes with "Update requires: `Replacement`" except
/// `desired`, which is the service's own `DesiredCount`.
struct Deployment {
    image_tag: &'static str,
    /// A Fargate task size pair the service offers: "512 (0.5 GB), 1024 (1 GB), 2048 (2 GB) -
    /// Available cpu values: 256 (.25 vCPU)" and "1024 (1 GB), 2048 (2 GB), … - Available cpu
    /// values: 512 (.5 vCPU)" (the task CPU and memory table of the Amazon ECS Developer Guide,
    /// which `RegisterTaskDefinition` holds a registration to).
    cpu: &'static str,
    memory: &'static str,
    env: &'static str,
    desired: u64,
}

/// The pair of deployments one row makes, and the names its own resources take so no two rows
/// collide in the services that hold them.
struct Row {
    case: &'static str,
    stack: &'static str,
    cluster: &'static str,
    family: &'static str,
    service: &'static str,
    first: Deployment,
    second: Deployment,
}

/// The deployment every row starts from, which the row's `second` then restates one part of.
const BASE: Deployment = Deployment {
    image_tag: FIRST_IMAGE_TAG,
    cpu: "256",
    memory: "512",
    env: "first",
    desired: 1,
};

/// The rows whose update restates a CREATE-ONLY property of the task definition, which is what
/// must roll the service onto the next revision.
const ROLLING_ROWS: &[Row] = &[
    Row {
        // The recorded shape: a deployment that moves the tag the container's image names.
        case: "the tag inside the container's image reference",
        stack: "rolledrevision-tag",
        cluster: "rolledrevisiontag",
        family: "rolledrevisiontagtask",
        service: "rolledrevisiontagsvc",
        first: BASE,
        second: Deployment {
            image_tag: ROLLED_IMAGE_TAG,
            ..BASE
        },
    },
    Row {
        // Two TOP-LEVEL scalars of the type at once, on a service holding more than one task:
        // the assertion is about the SET the service runs, not about one ARN.
        case: "the task's cpu and memory, on a service holding two tasks",
        stack: "rolledrevision-size",
        cluster: "rolledrevisionsize",
        family: "rolledrevisionsizetask",
        service: "rolledrevisionsizesvc",
        first: Deployment {
            desired: 2,
            ..BASE
        },
        second: Deployment {
            cpu: "512",
            memory: "1024",
            desired: 2,
            ..BASE
        },
    },
    Row {
        // A scalar two levels down: one container environment entry's value, with the image and
        // the task size left exactly as they were.
        case: "the value of a container environment entry",
        stack: "rolledrevision-env",
        cluster: "rolledrevisionenv",
        family: "rolledrevisionenvtask",
        service: "rolledrevisionenvsvc",
        first: BASE,
        second: Deployment {
            env: "second",
            ..BASE
        },
    },
];

/// The BOUNDARY row: the update restates only the service's `DesiredCount`, which "doesn't
/// trigger a new service deployment".
const SCALING_ROW: Row = Row {
    case: "the service's desired count alone",
    stack: "rolledrevision-count",
    cluster: "rolledrevisioncount",
    family: "rolledrevisioncounttask",
    service: "rolledrevisioncountsvc",
    first: BASE,
    second: Deployment {
        desired: 2,
        ..BASE
    },
};

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: this router runs with request authentication
/// off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one operation of a service whose model declares a form-encoded query wire, answered
/// with its status and XML body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One CloudFormation call that must succeed, answered with its XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
    case: &str,
) -> String {
    let (status, body) = query(router, "cloudformation", CFN_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CloudFormation {action}, got {status} with body {body}"
    );
    body
}

/// One Amazon EC2 call that must succeed, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
    case: &str,
) -> String {
    let (status, body) = query(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from EC2 {action}, got {status} with body {body}"
    );
    body
}

/// One Amazon ECS call that must succeed, answered with its parsed body.
async fn ecs(router: &MultiServiceRouter, operation: &str, request: Value, case: &str) -> Value {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ecs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{ECS_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("ecs"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ECS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// The account's own default VPC and one of its default subnets, read out of Amazon EC2 itself:
/// the network a deployment that creates none of its own places its workload in.
async fn default_network(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let described = ec2(
        router,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
        case,
    )
    .await;
    let vpcs = elements(&described, "vpcId");
    assert!(
        !vpcs.is_empty(),
        "case {case:?}: the account must hold a default VPC, got {described}"
    );
    let described = ec2(
        router,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
        case,
    )
    .await;
    let subnets = elements(&described, "subnetId");
    assert!(
        !subnets.is_empty(),
        "case {case:?}: the default VPC must hold a default subnet, got {described}"
    );
    (vpcs[0].clone(), subnets[0].clone())
}

/// The template one deployment of a row carries: a security group of the default VPC, the
/// execution role the revision names, and the cluster, Fargate revision and service that place
/// the tasks. Only the members `deployment` states differ between a row's two deployments.
fn template(row: &Row, deployment: &Deployment, vpc: &str, subnet: &str) -> String {
    format!(
        r#"Parameters:
  VpcId:
    Type: AWS::EC2::VPC::Id
    Default: {vpc}
  SubnetId:
    Type: AWS::EC2::Subnet::Id
    Default: {subnet}
Resources:
  ServiceSecurityGroup:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group of the rolled service
      VpcId: !Ref VpcId
      SecurityGroupEgress:
        - IpProtocol: "-1"
          CidrIp: 0.0.0.0/0
  ExecutionRole:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Action: sts:AssumeRole
            Principal:
              Service: ecs-tasks.amazonaws.com
      ManagedPolicyArns:
        - {MANAGED_EXECUTION_POLICY}
  Cluster:
    Type: AWS::ECS::Cluster
    Properties:
      ClusterName: {cluster}
  Task:
    Type: AWS::ECS::TaskDefinition
    Properties:
      Family: {family}
      Cpu: "{cpu}"
      Memory: "{memory}"
      NetworkMode: awsvpc
      RequiresCompatibilities:
        - FARGATE
      ExecutionRoleArn: !GetAtt ExecutionRole.Arn
      ContainerDefinitions:
        - Name: {CONTAINER}
          Image: {IMAGE_REPOSITORY}:{image_tag}
          Essential: true
          Command:
            - "sleep"
            - "3600"
          Environment:
            - Name: {ENV_NAME}
              Value: {env}
  Service:
    Type: AWS::ECS::Service
    Properties:
      ServiceName: {service}
      Cluster: !Ref Cluster
      TaskDefinition: !Ref Task
      DesiredCount: {desired}
      LaunchType: FARGATE
      NetworkConfiguration:
        AwsvpcConfiguration:
          AssignPublicIp: ENABLED
          Subnets:
            - !Ref SubnetId
          SecurityGroups:
            - !Ref ServiceSecurityGroup
Outputs:
  ClusterOut:
    Value: !Ref Cluster
  ServiceOut:
    Value: !GetAtt Service.Name
"#,
        cluster = row.cluster,
        family = row.family,
        service = row.service,
        cpu = deployment.cpu,
        memory = deployment.memory,
        image_tag = deployment.image_tag,
        env = deployment.env,
        desired = deployment.desired,
    )
}

/// The stack as `DescribeStacks` reports it once the deployment in flight on it has SETTLED:
/// looked at again until its status is terminal, or the deadline passes.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cloudformation(router, "DescribeStacks", &[("StackName", stack)], case).await;
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        let in_flight = [
            CREATE_IN_PROGRESS,
            UPDATE_IN_PROGRESS,
            UPDATE_COMPLETE_CLEANUP,
            ROLLBACK_IN_PROGRESS,
            UPDATE_ROLLBACK_IN_PROGRESS,
        ]
        .contains(&reported.as_str());
        if !in_flight || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Every `ResourceStatusReason` one stack's event stream carries, which is where the refusal a
/// failing resource earned is reported.
async fn stack_failures(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
    let body = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)], case).await;
    elements(&body, "ResourceStatusReason")
}

/// The service as `DescribeServices` reports it.
async fn described_service(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
) -> Value {
    let body = ecs(
        router,
        "DescribeServices",
        json!({ "cluster": cluster, "services": [service] }),
        case,
    )
    .await;
    assert!(
        body["failures"].as_array().is_none_or(Vec::is_empty),
        "case {case:?}: expected Amazon ECS to hold the deployed service, got {body}"
    );
    body["services"][0].clone()
}

/// The `family` and `revision` the service's `taskDefinition` names, read off the handle that
/// member carries ("the `family` and `revision` (`family:revision`) or full ARN of the task
/// definition to run in your service").
fn family_and_revision(reported: &Value, case: &str) -> (String, u32) {
    let handle = reported["taskDefinition"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the service must report a taskDefinition, got {reported}"));
    let tail = handle
        .rsplit_once(TASK_DEFINITION_SEGMENT)
        .map_or(handle, |(_, after)| after);
    let (family, revision) = tail.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: the handle must carry a family and a revision, got {handle:?}")
    });
    let revision = revision.parse::<u32>().unwrap_or_else(|_| {
        panic!("case {case:?}: the revision must be a version number, got {handle:?}")
    });
    (family.to_string(), revision)
}

/// The `RUNNING` task ARNs of one service right now.
async fn running_tasks(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
) -> BTreeSet<String> {
    let listed = ecs(
        router,
        "ListTasks",
        json!({ "cluster": cluster, "serviceName": service, "desiredStatus": RUNNING }),
        case,
    )
    .await;
    listed["taskArns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// Whether every task ARN in `arns` reports `lastStatus` `RUNNING`, which is what makes a task
/// the service is serving from rather than one still coming up.
async fn all_running(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    arns: &BTreeSet<String>,
) -> bool {
    if arns.is_empty() {
        return false;
    }
    let tasks: Vec<&String> = arns.iter().collect();
    let described = ecs(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": tasks }),
        case,
    )
    .await;
    let reported: Vec<&str> = described["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| task["lastStatus"].as_str())
        .collect();
    reported.len() == arns.len() && reported.iter().all(|status| *status == RUNNING)
}

/// Wait for the service to hold `wanted` tasks that are all `RUNNING`, and answer that set.
async fn settled_task_set(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
    wanted: usize,
) -> BTreeSet<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let arns = running_tasks(router, case, cluster, service).await;
        if arns.len() == wanted && all_running(router, case, cluster, &arns).await {
            return arns;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} running task(s) of the service, got {arns:?} with \
             the stopped reasons {:?}",
            stopped_reasons(router, case, cluster, service).await
        );
        tokio::time::sleep(POLL).await;
    }
}

/// `Task$stoppedReason` of every stopped task of one service, quoted by a wait that did not
/// settle so a failure says why rather than only that nothing happened.
async fn stopped_reasons(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
) -> Vec<String> {
    let listed = ecs(
        router,
        "ListTasks",
        json!({ "cluster": cluster, "serviceName": service, "desiredStatus": STOPPED }),
        case,
    )
    .await;
    let arns: Vec<String> = listed["taskArns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": arns }),
        case,
    )
    .await;
    described["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| task["stoppedReason"].as_str().map(str::to_string))
        .collect()
}

/// Deploy one row's first template, and answer the handles the stack publishes beside the
/// revision the service runs and the task set it holds.
async fn create_estate(
    router: &MultiServiceRouter,
    row: &Row,
    vpc: &str,
    subnet: &str,
) -> (String, String, String, u32, BTreeSet<String>) {
    let case = row.case;
    let body = template(row, &row.first, vpc, subnet);
    cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", IAM_CAPABILITY),
        ],
        case,
    )
    .await;
    let described = settled_stack(router, case, row.stack).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: the stack must complete; the reasons it recorded were {:?}",
        stack_failures(router, case, row.stack).await,
    );
    let outputs = outputs_of(&described);
    let cluster = outputs
        .get("ClusterOut")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no ClusterOut output in {outputs:?}"));
    let service = outputs
        .get("ServiceOut")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no ServiceOut output in {outputs:?}"));

    let wanted = usize::try_from(row.first.desired).expect("a count this host can hold");
    let tasks = settled_task_set(router, case, &cluster, &service, wanted).await;
    let reported = described_service(router, case, &cluster, &service).await;
    let (family, revision) = family_and_revision(&reported, case);
    assert_eq!(
        family, row.family,
        "case {case:?}: the service must run a revision of the declared family, got {reported}"
    );
    assert_eq!(
        revision, 1,
        "case {case:?}: the first registration of a family is revision 1, got {reported}"
    );
    (cluster, service, family, revision, tasks)
}

/// Update one row's stack with its second template, and answer the stack as `DescribeStacks`
/// reports it once that update has settled.
async fn update_estate(
    router: &MultiServiceRouter,
    row: &Row,
    vpc: &str,
    subnet: &str,
) -> String {
    let case = row.case;
    let body = template(row, &row.second, vpc, subnet);
    cloudformation(
        router,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", IAM_CAPABILITY),
        ],
        case,
    )
    .await;
    let described = settled_stack(router, case, row.stack).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(UPDATE_COMPLETE),
        "case {case:?}: the update must complete; the reasons it recorded were {:?}",
        stack_failures(router, case, row.stack).await,
    );
    described
}

/// RULE: an update that restates a create-only property of the task definition registers the
/// NEXT revision of the family and rolls the service onto it, so the service reports that
/// revision and the set of its `RUNNING` tasks is disjoint from the set it reported before.
async fn a_changed_create_only_property_rolls_the_service(row: &Row) {
    let router = build_router();
    let case = row.case;
    let (vpc, subnet) = default_network(&router, case).await;
    let (cluster, service, family, first_revision, first_tasks) =
        create_estate(&router, row, &vpc, &subnet).await;

    update_estate(&router, row, &vpc, &subnet).await;

    // The service runs the NEXT revision of the SAME family: "each time that you register a new
    // revision of a task definition in the same family, the revision value always increases by
    // one".
    let wanted = usize::try_from(row.second.desired).expect("a count this host can hold");
    let deadline = Instant::now() + DEADLINE;
    let (rolled_family, rolled_revision, rolled_tasks) = loop {
        let reported = described_service(&router, case, &cluster, &service).await;
        let (rolled_family, rolled_revision) = family_and_revision(&reported, case);
        let rolled_tasks = running_tasks(&router, case, &cluster, &service).await;
        let settled = rolled_revision == first_revision + 1
            && rolled_tasks.len() == wanted
            && rolled_tasks.is_disjoint(&first_tasks)
            && all_running(&router, case, &cluster, &rolled_tasks).await;
        if settled {
            break (rolled_family, rolled_revision, rolled_tasks);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the service to run revision {} on {wanted} task(s) disjoint \
             from {first_tasks:?}, got revision {rolled_revision} on {rolled_tasks:?} with the \
             stopped reasons {:?}",
            first_revision + 1,
            stopped_reasons(&router, case, &cluster, &service).await
        );
        tokio::time::sleep(POLL).await;
    };
    assert_eq!(
        rolled_family, family,
        "case {case:?}: a new revision belongs to the family the declaration states, got \
         {rolled_family:?} after {family:?}"
    );
    assert_eq!(
        rolled_revision,
        first_revision + 1,
        "case {case:?}: expected the next revision of the family, got {rolled_revision}"
    );
    assert!(
        rolled_tasks.is_disjoint(&first_tasks),
        "case {case:?}: expected the service to redeploy onto new tasks, but {:?} persisted",
        rolled_tasks
            .intersection(&first_tasks)
            .cloned()
            .collect::<BTreeSet<String>>()
    );

    // ...and the tasks it replaced are stopped rather than merely unlisted: "Amazon ECS spawns a
    // task with the new version of the task definition and then stops an old task after the new
    // version is running". A task on its way out crosses the lifecycle statuses that service
    // reports before it is `STOPPED`, so the condition is polled for rather than read once.
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs(
            &router,
            "DescribeTasks",
            json!({ "cluster": cluster, "tasks": first_tasks.iter().collect::<Vec<&String>>() }),
            case,
        )
        .await;
        let statuses: Vec<&str> = described["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|task| task["lastStatus"].as_str())
            .collect();
        let stopped = statuses.len() == first_tasks.len()
            && statuses.iter().all(|status| *status == STOPPED);
        if stopped {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: every task the rollout replaced must be stopped, got {statuses:?} for \
             {first_tasks:?}"
        );
        tokio::time::sleep(POLL).await;
    }

    // The service holds the count its declaration asked for, out of the new task set alone.
    let reported = described_service(&router, case, &cluster, &service).await;
    assert_eq!(
        reported["runningCount"].as_u64(),
        Some(row.second.desired),
        "case {case:?}: expected the service to hold the count it was asked for, got {reported}"
    );
}

#[tokio::test]
async fn a_changed_image_tag_rolls_the_service_onto_the_next_revision() {
    a_changed_create_only_property_rolls_the_service(&ROLLING_ROWS[0]).await;
}

#[tokio::test]
async fn a_changed_task_size_rolls_the_services_whole_task_set() {
    a_changed_create_only_property_rolls_the_service(&ROLLING_ROWS[1]).await;
}

#[tokio::test]
async fn a_changed_container_environment_entry_rolls_the_service() {
    a_changed_create_only_property_rolls_the_service(&ROLLING_ROWS[2]).await;
}

/// The BOUNDARY: `desiredCount` "doesn't trigger a new service deployment", so an update that
/// restates only the service's `DesiredCount` registers no revision and replaces no task — the
/// tasks already running keep running, and the service holds the new count beside them.
#[tokio::test]
async fn a_changed_desired_count_alone_registers_no_revision_and_replaces_no_task() {
    let router = build_router();
    let row = &SCALING_ROW;
    let case = row.case;
    let (vpc, subnet) = default_network(&router, case).await;
    let (cluster, service, family, first_revision, first_tasks) =
        create_estate(&router, row, &vpc, &subnet).await;

    update_estate(&router, row, &vpc, &subnet).await;

    let wanted = usize::try_from(row.second.desired).expect("a count this host can hold");
    let scaled = settled_task_set(&router, case, &cluster, &service, wanted).await;
    let reported = described_service(&router, case, &cluster, &service).await;
    let (scaled_family, scaled_revision) = family_and_revision(&reported, case);
    assert_eq!(
        (scaled_family.as_str(), scaled_revision),
        (family.as_str(), first_revision),
        "case {case:?}: a count-only update registers no revision, got {reported}"
    );
    assert!(
        first_tasks.is_subset(&scaled),
        "case {case:?}: expected the tasks already running to keep running, got {scaled:?} after \
         {first_tasks:?}"
    );
    assert_eq!(
        reported["runningCount"].as_u64(),
        Some(row.second.desired),
        "case {case:?}: expected the service to hold the count it was asked for, got {reported}"
    );
}
