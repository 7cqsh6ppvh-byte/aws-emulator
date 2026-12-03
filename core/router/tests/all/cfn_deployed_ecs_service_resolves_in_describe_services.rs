// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack of the ordinary ECS-behind-an-Application-Load-Balancer shape — an
//! Amazon ECS cluster, a Fargate task definition, an `ip` target group whose deregistration
//! delay the declaration configures, the listener that forwards to it and the service that
//! `DependsOn` that listener — deploys, and the service it reports created is the service
//! Amazon ECS RESOLVES, however a later read addresses it.
//!
//! RULE: **a resource a stack reports created exists in the service that owns it under the
//! identity the stack published, so `DescribeServices` on that cluster answers every spelling
//! of that identity — the short name or the full ARN, and the two together, which name ONE
//! service — with exactly one entry under `services`, carrying its own ARN, its `PRIMARY`
//! deployment, the group its declaration bound it to and the count that declaration asked for;
//! and it answers an identifier no service of the cluster carries under `failures`, with the
//! ARN of the resource that identifier names and `reason` `MISSING`, never as an entry under
//! `services` and never by failing the call.**
//!
//! The grounds. `DescribeServices` "describes the specified services running in your cluster",
//! taking each one as "a list of services to describe" against the cluster named by "the short
//! name or full Amazon Resource Name (ARN)", and answers `services`, "the list of services
//! described", beside `failures`, "any failures associated with the call", each a `Failure`
//! whose `arn` is "the Amazon Resource Name (ARN) of the failed resource" and whose `reason` is
//! "the reason for the failure" — the `MISSING` code Amazon ECS's batch reads report an
//! identifier that names nothing with (`smithy_query(query="operation",operation="DescribeServices")`
//! and `smithy_query(query="shape",shape="Failure")`). So the two answers partition the request:
//! an identifier is either described or reported, and an empty `services` for a service the
//! account holds is neither. `AWS::ECS::Service`'s `Ref` "returns the Amazon Resource Name
//! (ARN)" of the service and its `Name` attribute returns that service's name, which is why
//! both spellings a stack publishes have to resolve. And a stack reaches `CREATE_COMPLETE` only
//! once every resource it declares was created, so a stack of this estate that rolls back is a
//! resource of it that no service accepted.
//!
//! Four crates have to agree for that to hold, which is why this suite lives here:
//! CloudFormation makes every create call and reports the stack's walk, Amazon EC2 owns the
//! network the load balancer and the tasks are placed in, Elastic Load Balancing v2 holds the
//! group, its configured drain and the listener in front of it, and Amazon ECS owns the
//! cluster, the service, the task set its scheduler places and the resolution under test.
//! Everything is driven through the real operations on ONE engine, so every assertion is about
//! what each service persisted.
//!
//! What the siblings leave open, and why this suite is not one of them.
//! [`crate::cfn_deployed_ecs_alb_stack_routes_traffic_to_its_task`] deploys this estate to send
//! a request through the address it published and reads the service only to wait on its
//! rollout; [`crate::cfn_deployed_ecs_service_task_reaches_a_launch_state`] deploys a service
//! with no load balancer in front of it and measures the launch state of its task. Neither asks
//! what `DescribeServices` answers for the identity the stack PUBLISHED, in either spelling, or
//! for an identifier the cluster carries no service for — the partition between `services` and a
//! `MISSING` failure is the rule no suite held.
//!
//! The rows span what the rule generalises over: the SPELLING of the identity the read
//! addresses (the published short name, the published ARN, and both at once), and whether the
//! identifier NAMES a service of the cluster (a name none carries, the ARN form of such a name,
//! and the deployed service asked about beside one) — and the two deployments vary the COUNT the
//! declaration asks for, which is what the resolved entry reports.
//!
//! Every clock-owed move — the stack's walk and the task set the service's scheduler places — is
//! POLLED for until it holds, never slept for, and each deadline is generous: a row asserts that
//! the move HAPPENS, not how fast this host runs.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder, element readers, keyed-list pairing and output reader this test
// crate keeps for awsQuery suites (`all/query_wire.rs`: "Nothing new should write another one —
// call this module").
use crate::query_wire::{elements, form_encode, opt_element, outputs_of, pairs_of};

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The API versions a CloudFormation and an Elastic Load Balancing v2 request carry.
const CFN_API_VERSION: &str = "2010-05-15";
const ELB_API_VERSION: &str = "2015-12-01";

/// The `X-Amz-Target` prefix of the awsJson service this suite reads through.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The stack statuses a create is still in flight in, and the one it finishes in.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const ROLLBACK_IN_PROGRESS: &str = "ROLLBACK_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// `Deployment$status` of the deployment a client reading a service finds its rollout under.
const PRIMARY: &str = "PRIMARY";

/// `Failure$reason` for an identifier that names no resource the account holds.
const MISSING: &str = "MISSING";

/// The network every stack below declares: the block its VPC takes, and the two subnets its
/// load balancer and its tasks are placed in.
const VPC_CIDR: &str = "10.52.0.0/16";
const SUBNET_A_CIDR: &str = "10.52.1.0/24";
const SUBNET_B_CIDR: &str = "10.52.2.0/24";

/// The one container of every task definition below, and the port it listens on — the
/// `ContainerPort` the revision declares, the port the service's binding names and the target
/// group's own.
const CONTAINER: &str = "app";
const PORT: u16 = 80;

/// The attribute the declaration configures on its target group, and the value it states: "the
/// amount of time for Elastic Load Balancing to wait before changing the state of a
/// deregistering target from draining to unused", which is a group attribute
/// `ModifyTargetGroupAttributes` sets rather than a member of the group itself.
const DRAIN_ATTRIBUTE: &str = "deregistration_delay.timeout_seconds";
const DRAIN_SECONDS: &str = "30";

/// How long a wait for a clock-owed move gives up after, and how often it looks again.
/// Generous on purpose: the deadline is only here so a condition nothing will ever satisfy
/// reads as a failure instead of a hang, and every wait below looks for its CONDITION rather
/// than for a span to pass.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(100);

/// One deployment: how many tasks its service declares, and the names its own resources take so
/// two deployments never collide in the services that hold them.
struct Deployment {
    case: &'static str,
    desired: u64,
    stack_name: &'static str,
    /// The load balancer's and the target group's names, which must be unique per account.
    load_balancer: &'static str,
    target_group: &'static str,
    /// The cluster, the task-definition family and the service's own name.
    cluster: &'static str,
    family: &'static str,
    service: &'static str,
}

/// The recorded shape: a declaration asking for one task.
const ONE_TASK: Deployment = Deployment {
    case: "a stack whose service declares one task",
    desired: 1,
    stack_name: "resolves-one",
    load_balancer: "resolves-one-alb",
    target_group: "resolves-one-tg",
    cluster: "resolves-one-cluster",
    family: "resolvesonetask",
    service: "resolves-one-service",
};

/// The same declaration asking for two, which is the count the resolved entry reports.
const TWO_TASKS: Deployment = Deployment {
    case: "a stack whose service declares two tasks",
    desired: 2,
    stack_name: "resolves-two",
    load_balancer: "resolves-two-alb",
    target_group: "resolves-two-tg",
    cluster: "resolves-two-cluster",
    family: "resolvestwotask",
    service: "resolves-two-service",
};

/// A name no service of either cluster carries, and a second one, so a row asking about two
/// unresolved identifiers is not asking about one twice.
const ABSENT_SERVICE: &str = "resolves-no-such-service";
const OTHER_ABSENT_SERVICE: &str = "resolves-also-no-such-service";

/// How one row SPELLS the identifiers it asks `DescribeServices` about.
#[derive(Debug, Clone, Copy)]
enum Spelling {
    /// The short name the stack's `Name` attribute published.
    Name,
    /// The full ARN the stack published as the resource's physical id.
    Arn,
    /// Both spellings of the same service, which name ONE service.
    NameAndArn,
    /// A short name no service of the cluster carries.
    AbsentName,
    /// The ARN form of such a name — an identifier of this cluster that resolves to nothing.
    AbsentArn,
    /// The deployed service asked about beside a name no service carries.
    NameAndAbsentName,
    /// Two names no service carries, so neither is described and each is reported.
    TwoAbsentNames,
}

/// One read: how it spells what it asks about, whether the deployed service must come back
/// under `services`, and the names whose ARNs must come back under `failures`.
struct Row {
    case: &'static str,
    spelling: Spelling,
    resolves: bool,
    missing: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "the short name the stack published",
        spelling: Spelling::Name,
        resolves: true,
        missing: &[],
    },
    Row {
        case: "the full ARN the stack published",
        spelling: Spelling::Arn,
        resolves: true,
        missing: &[],
    },
    Row {
        case: "both spellings of the one service the stack created",
        spelling: Spelling::NameAndArn,
        resolves: true,
        missing: &[],
    },
    Row {
        case: "a short name no service of the cluster carries",
        spelling: Spelling::AbsentName,
        resolves: false,
        missing: &[ABSENT_SERVICE],
    },
    Row {
        case: "the ARN form of a name no service of the cluster carries",
        spelling: Spelling::AbsentArn,
        resolves: false,
        missing: &[ABSENT_SERVICE],
    },
    Row {
        case: "the deployed service beside a name no service carries",
        spelling: Spelling::NameAndAbsentName,
        resolves: true,
        missing: &[ABSENT_SERVICE],
    },
    Row {
        case: "two names no service of the cluster carries",
        spelling: Spelling::TwoAbsentNames,
        resolves: false,
        missing: &[ABSENT_SERVICE, OTHER_ABSENT_SERVICE],
    },
];

/// The emulator this suite drives: the four services that have to agree, over ONE engine,
/// exactly as `core/router/src/lib.rs` mounts them — the CLASSIC Elastic Load Balancing front
/// door included, since the two Elastic Load Balancing models share one endpoint and one
/// signing name there.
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
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::EmulatedService::new(
            engine,
        ),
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

/// Call one operation on a service whose model declares awsQuery, answered with its status and
/// XML body.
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

/// One CloudFormation call that must be served, answered with its XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, "cloudformation", CFN_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with body \
         {body}"
    );
    body
}

/// One Elastic Load Balancing v2 call that must be served, answered with its XML body.
async fn elbv2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(
        router,
        "elasticloadbalancingv2",
        ELB_API_VERSION,
        action,
        members,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ElasticLoadBalancingV2 {action}, got {status} \
         with body {body}"
    );
    body
}

/// Call one Amazon ECS operation, answered with its status and parsed body.
async fn ecs_call(
    router: &MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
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
    (status, parsed)
}

/// One Amazon ECS call that must be served, answered with its parsed body.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value) -> Value {
    let (status, parsed) = ecs_call(router, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ECS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// The template one deployment declares: the network and the two security groups that place it,
/// the load balancer with its configured target group and the listener in front of it, and the
/// ECS cluster, Fargate task definition and service behind that listener.
fn template(deployment: &Deployment) -> String {
    format!(
        r#"Resources:
  Vpc:
    Type: AWS::EC2::VPC
    Properties:
      CidrBlock: {VPC_CIDR}
  SubnetA:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: {SUBNET_A_CIDR}
      AvailabilityZone: {REGION}a
  SubnetB:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: {SUBNET_B_CIDR}
      AvailabilityZone: {REGION}b
  Gateway:
    Type: AWS::EC2::InternetGateway
  GatewayAttachment:
    Type: AWS::EC2::VPCGatewayAttachment
    Properties:
      VpcId: !Ref Vpc
      InternetGatewayId: !Ref Gateway
  Routes:
    Type: AWS::EC2::RouteTable
    Properties:
      VpcId: !Ref Vpc
  DefaultRoute:
    Type: AWS::EC2::Route
    DependsOn: GatewayAttachment
    Properties:
      RouteTableId: !Ref Routes
      DestinationCidrBlock: 0.0.0.0/0
      GatewayId: !Ref Gateway
  SubnetARoutes:
    Type: AWS::EC2::SubnetRouteTableAssociation
    Properties:
      SubnetId: !Ref SubnetA
      RouteTableId: !Ref Routes
  SubnetBRoutes:
    Type: AWS::EC2::SubnetRouteTableAssociation
    Properties:
      SubnetId: !Ref SubnetB
      RouteTableId: !Ref Routes
  AlbSecurityGroup:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group of the load balancer
      VpcId: !Ref Vpc
      SecurityGroupIngress:
        - IpProtocol: tcp
          FromPort: {PORT}
          ToPort: {PORT}
          CidrIp: 0.0.0.0/0
  TaskSecurityGroup:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group of the tasks
      VpcId: !Ref Vpc
      SecurityGroupIngress:
        - IpProtocol: tcp
          FromPort: {PORT}
          ToPort: {PORT}
          SourceSecurityGroupId: !GetAtt AlbSecurityGroup.GroupId
  Alb:
    Type: AWS::ElasticLoadBalancingV2::LoadBalancer
    Properties:
      Name: {load_balancer}
      Scheme: internet-facing
      SecurityGroups:
        - !GetAtt AlbSecurityGroup.GroupId
      Subnets:
        - !Ref SubnetA
        - !Ref SubnetB
  TargetGroup:
    Type: AWS::ElasticLoadBalancingV2::TargetGroup
    Properties:
      Name: {target_group}
      Port: {PORT}
      Protocol: HTTP
      TargetType: ip
      VpcId: !Ref Vpc
      HealthCheckProtocol: HTTP
      HealthCheckPath: /
      TargetGroupAttributes:
        - Key: {DRAIN_ATTRIBUTE}
          Value: "{DRAIN_SECONDS}"
  Listener:
    Type: AWS::ElasticLoadBalancingV2::Listener
    Properties:
      LoadBalancerArn: !Ref Alb
      Port: {PORT}
      Protocol: HTTP
      DefaultActions:
        - Type: forward
          TargetGroupArn: !Ref TargetGroup
  Cluster:
    Type: AWS::ECS::Cluster
    Properties:
      ClusterName: {cluster}
  Task:
    Type: AWS::ECS::TaskDefinition
    Properties:
      Family: {family}
      Cpu: "256"
      Memory: "512"
      NetworkMode: awsvpc
      RequiresCompatibilities:
        - FARGATE
      ContainerDefinitions:
        - Name: {CONTAINER}
          Image: public.ecr.aws/nginx/nginx:latest
          Essential: true
          PortMappings:
            - ContainerPort: {PORT}
              Protocol: tcp
  Service:
    Type: AWS::ECS::Service
    DependsOn: Listener
    Properties:
      ServiceName: {service}
      Cluster: !Ref Cluster
      TaskDefinition: !Ref Task
      DesiredCount: {desired}
      LaunchType: FARGATE
      HealthCheckGracePeriodSeconds: 120
      NetworkConfiguration:
        AwsvpcConfiguration:
          AssignPublicIp: ENABLED
          SecurityGroups:
            - !GetAtt TaskSecurityGroup.GroupId
          Subnets:
            - !Ref SubnetA
            - !Ref SubnetB
      LoadBalancers:
        - ContainerName: {CONTAINER}
          ContainerPort: {PORT}
          TargetGroupArn: !Ref TargetGroup
Outputs:
  ServiceName:
    Value: !GetAtt Service.Name
  ServiceArn:
    Value: !Ref Service
  TargetGroupArn:
    Value: !Ref TargetGroup
"#,
        load_balancer = deployment.load_balancer,
        target_group = deployment.target_group,
        cluster = deployment.cluster,
        family = deployment.family,
        service = deployment.service,
        desired = deployment.desired,
    )
}

/// The stack as `DescribeStacks` reports it once the create in flight on it has SETTLED: looked
/// at again until its status is terminal, or the deadline passes.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cloudformation(router, case, "DescribeStacks", &[("StackName", stack_name)]).await;
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        let in_flight = reported == CREATE_IN_PROGRESS || reported == ROLLBACK_IN_PROGRESS;
        if !in_flight || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Every `ResourceStatusReason` one stack's event stream carries, which is where the refusal a
/// failing resource earned is reported.
async fn stack_failures(router: &MultiServiceRouter, case: &str, stack_name: &str) -> Vec<String> {
    let body =
        cloudformation(router, case, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    elements(&body, "ResourceStatusReason")
}

/// Deploy one stack and answer the outputs it published, having asserted it reached
/// `CREATE_COMPLETE` and that each identity a later read addresses the service by carries a
/// value.
async fn deployed(router: &MultiServiceRouter, deployment: &Deployment) -> BTreeMap<String, String> {
    let case = deployment.case;
    let body = template(deployment);
    cloudformation(
        router,
        case,
        "CreateStack",
        &[("StackName", deployment.stack_name), ("TemplateBody", &body)],
    )
    .await;

    let described = settled_stack(router, case, deployment.stack_name).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: expected the stack to settle at {CREATE_COMPLETE}; the reasons its events \
         recorded were {:?} and its own were {:?}",
        stack_failures(router, case, deployment.stack_name).await,
        elements(&described, "StackStatusReason"),
    );

    let outputs = outputs_of(&described);
    for key in ["ServiceName", "ServiceArn", "TargetGroupArn"] {
        assert!(
            outputs.get(key).is_some_and(|value| !value.is_empty()),
            "case {case:?}: the output {key} must carry a value, got {outputs:?}"
        );
    }
    assert_eq!(
        outputs.get("ServiceName").map(String::as_str),
        Some(deployment.service),
        "case {case:?}: the stack must publish the name of the service it created, got \
         {outputs:?}"
    );
    outputs
}

/// One value an output must carry, panicking with the whole map when it does not.
fn output(outputs: &BTreeMap<String, String>, case: &str, key: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {outputs:?}"))
}

/// The ARN an identifier of this cluster that names `name` would carry, built from the ARN the
/// stack published for the service it DID create — so the account and Region come from what the
/// owning service minted rather than from a value written here.
fn sibling_arn(service_arn: &str, name: &str) -> String {
    let (prefix, _) = service_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("the published service ARN {service_arn:?} ends in its name"));
    format!("{prefix}/{name}")
}

/// The `services` entries one row asks about, in the spelling that row states.
fn asked_about(row: &Row, deployment: &Deployment, service_arn: &str) -> Vec<String> {
    let name = deployment.service.to_string();
    match row.spelling {
        Spelling::Name => vec![name],
        Spelling::Arn => vec![service_arn.to_string()],
        Spelling::NameAndArn => vec![name, service_arn.to_string()],
        Spelling::AbsentName => vec![ABSENT_SERVICE.to_string()],
        Spelling::AbsentArn => vec![sibling_arn(service_arn, ABSENT_SERVICE)],
        Spelling::NameAndAbsentName => vec![name, ABSENT_SERVICE.to_string()],
        Spelling::TwoAbsentNames => {
            vec![ABSENT_SERVICE.to_string(), OTHER_ABSENT_SERVICE.to_string()]
        }
    }
}

/// The service the deployment's stack created, as `DescribeServices` reports it once the task
/// set its scheduler owes has been PLACED: read again until its `runningCount` is the count the
/// declaration asked for, or the deadline passes.
///
/// `CreateService` answers with the task set placed and nothing running yet — the convergence is
/// owed by the clock — so what is waited for is the CONDITION rather than a span of it.
async fn settled_service(router: &MultiServiceRouter, deployment: &Deployment) -> Value {
    let case = deployment.case;
    let request = json!({ "cluster": deployment.cluster, "services": [deployment.service] });
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs(router, case, "DescribeServices", &request).await;
        let service = described["services"][0].clone();
        if service["runningCount"].as_u64() == Some(deployment.desired)
            || Instant::now() >= deadline
        {
            return service;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The task ARNs `ListTasks` reports for one deployed service, looked at again until the
/// declared count of them appears or the deadline passes.
async fn placed_tasks(router: &MultiServiceRouter, deployment: &Deployment) -> Vec<String> {
    let case = deployment.case;
    let request = json!({ "cluster": deployment.cluster, "serviceName": deployment.service });
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = ecs(router, case, "ListTasks", &request).await;
        let arns: Vec<String> = listed["taskArns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|arn| arn.as_str().map(str::to_string))
            .collect();
        if arns.len() as u64 == deployment.desired || Instant::now() >= deadline {
            return arns;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The names of the services one answer describes, and the (arn, reason) pairs its failures
/// report.
fn described(answer: &Value) -> (Vec<String>, Vec<(String, String)>) {
    let names = answer["services"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|service| {
            service["serviceName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let failures = answer["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|failure| {
            (
                failure["arn"].as_str().unwrap_or_default().to_string(),
                failure["reason"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    (names, failures)
}

/// Every row of [`ROWS`] against one deployed estate: what `DescribeServices` answers for each
/// spelling of the identity the stack published, and for an identifier the cluster carries no
/// service for.
async fn resolution_rows(
    router: &MultiServiceRouter,
    deployment: &Deployment,
    service_arn: &str,
) {
    for row in ROWS {
        let case = format!("{}: {}", deployment.case, row.case);
        let asked = asked_about(row, deployment, service_arn);
        let answer = ecs(
            router,
            &case,
            "DescribeServices",
            &json!({ "cluster": deployment.cluster, "services": asked }),
        )
        .await;
        let (names, failures) = described(&answer);

        let expected_names: Vec<String> = if row.resolves {
            vec![deployment.service.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            names, expected_names,
            "case {case:?}: expected {expected_names:?} under services, got {names:?} from \
             {answer}"
        );

        let expected_failures: Vec<(String, String)> = row
            .missing
            .iter()
            .map(|absent| (sibling_arn(service_arn, absent), MISSING.to_string()))
            .collect();
        assert_eq!(
            failures, expected_failures,
            "case {case:?}: expected {expected_failures:?} under failures, got {failures:?} from \
             {answer}"
        );
    }
}

/// Everything one deployed estate must hold: the stack settled, its configured drain in force on
/// the group it declared, the task set its service placed, and every resolution row.
async fn deploy_and_check(deployment: &Deployment) {
    let router = build_router();
    let case = deployment.case;
    let outputs = deployed(&router, deployment).await;
    let service_arn = output(&outputs, case, "ServiceArn");
    let target_group_arn = output(&outputs, case, "TargetGroupArn");

    // The group's declared attribute really reached Elastic Load Balancing v2, so the estate the
    // rows below read is the one the declaration asked for rather than a default one.
    let attributes = pairs_of(
        &elbv2(
            &router,
            case,
            "DescribeTargetGroupAttributes",
            &[("TargetGroupArn", target_group_arn.as_str())],
        )
        .await,
        "Key",
        "Value",
    );
    assert_eq!(
        attributes.get(DRAIN_ATTRIBUTE).map(String::as_str),
        Some(DRAIN_SECONDS),
        "case {case:?}: expected the declared {DRAIN_ATTRIBUTE} to be in force on the group, got \
         {attributes:?}"
    );

    // The scheduler really maintains the task set the declaration asked for, which is what a
    // client reading the deployed service next goes on to list.
    let service = settled_service(&router, deployment).await;
    let tasks = placed_tasks(&router, deployment).await;
    assert_eq!(
        tasks.len() as u64,
        deployment.desired,
        "case {case:?}: expected {} task(s) listed for the deployed service, got {tasks:?}",
        deployment.desired
    );

    // The entry the identity resolves to is the service the stack published, with its own ARN,
    // its rollout and the group its declaration bound it to.
    assert_eq!(
        service["serviceArn"].as_str(),
        Some(service_arn.as_str()),
        "case {case:?}: the described service must carry the ARN the stack published, got \
         {service}"
    );
    assert_eq!(
        service["desiredCount"].as_u64(),
        Some(deployment.desired),
        "case {case:?}: the described service must report the declared count, got {service}"
    );
    assert!(
        service["deployments"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|deployment| deployment["status"].as_str() == Some(PRIMARY)),
        "case {case:?}: the described service must carry its {PRIMARY} deployment, got {service}"
    );
    assert_eq!(
        service["loadBalancers"][0]["targetGroupArn"].as_str(),
        Some(target_group_arn.as_str()),
        "case {case:?}: the described service must carry the group its declaration bound it to, \
         got {service}"
    );

    resolution_rows(&router, deployment, &service_arn).await;
}

#[tokio::test]
async fn a_one_task_stacks_ecs_service_resolves_in_describe_services() {
    deploy_and_check(&ONE_TASK).await;
}

#[tokio::test]
async fn a_two_task_stacks_ecs_service_resolves_in_describe_services() {
    deploy_and_check(&TWO_TASKS).await;
}
