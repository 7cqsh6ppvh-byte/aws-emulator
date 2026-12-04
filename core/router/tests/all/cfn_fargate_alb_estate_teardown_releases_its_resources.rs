// SPDX-License-Identifier: CC0-1.0

//! Deleting a CloudFormation stack that owns a Fargate Amazon ECS estate behind an INTERNAL
//! Application Load Balancer reaches `DELETE_COMPLETE`, and the resources it owned are released in
//! the services that owned them.
//!
//! RULE: **a resource whose removal the service that owns it has only ACCEPTED — it is still
//! applying it, and its own read says so — is not gone, so a stack's deletion is held open until
//! that service reports the removal settled, and the resources that removal depends on are asked
//! for only then; a stack delete therefore converges on `DELETE_COMPLETE` with every resource it
//! owned released, instead of failing on one the owning service was about to let go of.**
//!
//! The case this suite is about is a cluster's CAPACITY-PROVIDER ASSOCIATION: removing it is
//! `PutClusterCapacityProviders` with nothing associated, which leaves
//! `Cluster$attachmentsStatus` `UPDATE_IN_PROGRESS` ("the available capacity or capacity providers
//! are updating"), and in that state Amazon ECS refuses every further mutation of the cluster —
//! `DeleteCluster` included, with `UpdateInProgressException` "The specified cluster is in a busy
//! state. Cluster attachments must be in UPDATE_COMPLETE or UPDATE_FAILED state before they can be
//! deleted." A deletion that asks for the cluster inside that window is refused the very resource
//! the association was on, and the whole estate is then stranded behind it.
//!
//! A stack that reached `DELETE_COMPLETE` is gone from `DescribeStacks` under its NAME ("deleted
//! stacks don't show up in the `DescribeStacks` operation if the deletion has been completed
//! successfully"), a further `DeleteStack` on that name is a clean no-op, and each resource is
//! released as the service that owns it releases it: an Amazon ECS cluster reads `INACTIVE`
//! ("`INACTIVE` — the cluster has been deleted"), a deleted load balancer is refused with
//! `LoadBalancerNotFound`, and a task-definition revision a stack delete DEREGISTERED stays
//! describable as `INACTIVE` (only `DeleteTaskDefinitions` removes a revision).
//!
//! Six crates have to agree for that to hold, which is why this suite lives here: CloudFormation
//! makes every delete call, Amazon EC2 owns the network the load balancer and the tasks were placed
//! in, Amazon ECS owns the cluster, its capacity-provider association, the revisions and the
//! services, Elastic Load Balancing v2 owns the load balancer, its target groups and its listeners,
//! CloudWatch Logs owns the groups, and IAM owns the roles.
//!
//! The rows span what the rule generalises over — the SHAPE of the estate behind the deletion: the
//! recorded estate (an isolated VPC with no internet path, two security groups, two roles, a cluster
//! whose two Fargate capacity providers are attached by an association resource of their own, two
//! revisions, an internal load balancer with two target groups and two listeners, two services and
//! two log groups), the same estate with those providers declared on the cluster's own property
//! instead, the same estate with ONE of each (the shallower chain), and one whose services ask for
//! a RUNNING task rather than the recorded desired count of zero, so the teardown has placed tasks,
//! registered targets and network interfaces to release as well.
//!
//! Every clock-owed move is POLLED for until it holds, never slept for, and the deadline is
//! generous: a row asserts that the deletion REACHES its verdict, not how fast this host runs.

use std::time::Duration;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element};

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The API versions a CloudFormation and an Elastic Load Balancing v2 request carry.
const CFN_API_VERSION: &str = "2010-05-15";
const ELB_API_VERSION: &str = "2015-12-01";

/// The `X-Amz-Target` prefix of the awsJson service this suite reads the cluster and the revisions
/// through.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// How a wait for a clock-owed move looks again, and when it gives up. Generous on purpose: the
/// deadline is only here so a condition nothing will ever satisfy reads as a failure instead of a
/// hang.
const POLL: Duration = Duration::from_millis(200);
const DEADLINE: Duration = Duration::from_secs(240);

/// The status a deletion that went through settles in.
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The suffix of every status a stack operation is still in flight in.
const IN_PROGRESS_SUFFIX: &str = "_IN_PROGRESS";

/// The capability a create has to acknowledge for a template that declares an IAM resource
/// (`CreateStackInput$Capabilities`).
const CAPABILITY_IAM: &str = "CAPABILITY_IAM";

/// The service principal Amazon ECS retrieves a task's execution resources as.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";

/// The network every estate below declares: an ISOLATED VPC (no internet gateway, no NAT gateway,
/// no endpoint) and the two subnets its load balancer and its tasks are placed in.
const VPC_CIDR: &str = "10.60.0.0/16";
const SUBNET_A_CIDR: &str = "10.60.1.0/24";
const SUBNET_B_CIDR: &str = "10.60.2.0/24";

/// How an estate attaches its Fargate capacity providers to its cluster — the two ways a template
/// can, both of which end in the one `PutClusterCapacityProviders` call on the cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Providers {
    /// On the cluster's own `AWS::ECS::Cluster` `CapacityProviders` property.
    OnTheCluster,
    /// As an `AWS::ECS::ClusterCapacityProviderAssociations` resource of their own, which is a
    /// resource the stack then has to take down BEFORE the cluster it configures.
    AsTheirOwnResource,
}

/// One estate the teardown is measured over: the names its resources take, how many of each the
/// template declares, how its capacity providers are attached, and the desired count its services
/// ask for.
struct Estate {
    case: &'static str,
    stack_name: &'static str,
    /// How many load-balanced services, target groups, listeners, revisions and log groups the
    /// template declares. Two is the recorded estate's shape.
    pairs: usize,
    /// `DesiredCount` of each declared service: zero in the recorded estate, which is a service
    /// with no task placed.
    desired: u64,
    providers: Providers,
    /// What the estate's own resources are named after, so two estates never collide in the
    /// services that hold them.
    prefix: &'static str,
}

const ROWS: &[Estate] = &[
    Estate {
        case: "the recorded estate: two of each, desired count zero, providers of their own",
        stack_name: "fargate-teardown-recorded",
        pairs: 2,
        desired: 0,
        providers: Providers::AsTheirOwnResource,
        prefix: "ftr",
    },
    Estate {
        case: "the same estate with the providers on the cluster's own property",
        stack_name: "fargate-teardown-on-cluster",
        pairs: 2,
        desired: 0,
        providers: Providers::OnTheCluster,
        prefix: "ftc",
    },
    Estate {
        case: "the same estate with one of each, which is the shallower chain",
        stack_name: "fargate-teardown-single",
        pairs: 1,
        desired: 0,
        providers: Providers::AsTheirOwnResource,
        prefix: "fts",
    },
    Estate {
        case: "an estate whose service asks for a running task, so the teardown releases placements",
        stack_name: "fargate-teardown-running",
        pairs: 1,
        desired: 1,
        providers: Providers::AsTheirOwnResource,
        prefix: "ftn",
    },
];

/// The emulator this suite drives: EVERY service, on one engine, exactly as
/// `aws_emulator_router::build_router` assembles the one the binary serves — a teardown calls into
/// whichever service owns each resource, so the estate's deletion is only the deletion a client
/// gets when all of them are mounted.
fn build_router() -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one operation on a service whose model declares awsQuery, answered with its status and XML
/// body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(String, String)],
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

/// One CloudFormation call, answered with its status and XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    query(router, "cloudformation", CFN_API_VERSION, action, members).await
}

/// One Elastic Load Balancing v2 call, answered with its status and XML body.
async fn elbv2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    query(
        router,
        "elasticloadbalancing",
        ELB_API_VERSION,
        action,
        members,
    )
    .await
}

/// One Amazon ECS call over its awsJson1_1 wire, answered with its status and payload.
async fn ecs(
    router: &MultiServiceRouter,
    operation: &str,
    request: &serde_json::Value,
) -> (u16, serde_json::Value) {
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
    let payload: serde_json::Value =
        serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null);
    (status, payload)
}

/// One member of a request, as the form encoder takes it.
fn member(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The template one estate declares.
fn template(estate: &Estate) -> String {
    let mut text = format!(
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
  RouteTableA:
    Type: AWS::EC2::RouteTable
    Properties:
      VpcId: !Ref Vpc
  RouteTableB:
    Type: AWS::EC2::RouteTable
    Properties:
      VpcId: !Ref Vpc
  SubnetARoutes:
    Type: AWS::EC2::SubnetRouteTableAssociation
    Properties:
      SubnetId: !Ref SubnetA
      RouteTableId: !Ref RouteTableA
  SubnetBRoutes:
    Type: AWS::EC2::SubnetRouteTableAssociation
    Properties:
      SubnetId: !Ref SubnetB
      RouteTableId: !Ref RouteTableB
  AlbSecurityGroup:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group of the internal load balancer
      VpcId: !Ref Vpc
      SecurityGroupIngress:
        - IpProtocol: tcp
          FromPort: 80
          ToPort: 8080
          CidrIp: {VPC_CIDR}
  TaskSecurityGroup:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group of the tasks
      VpcId: !Ref Vpc
      SecurityGroupIngress:
        - IpProtocol: tcp
          FromPort: 80
          ToPort: 8080
          SourceSecurityGroupId: !GetAtt AlbSecurityGroup.GroupId
  ExecutionRole:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Action: sts:AssumeRole
            Principal:
              Service: {ECS_TASKS_PRINCIPAL}
      Policies:
        - PolicyName: awslogs-delivery
          PolicyDocument:
            Version: "2012-10-17"
            Statement:
              - Effect: Allow
                Action:
                  - logs:CreateLogStream
                  - logs:PutLogEvents
                Resource: "*"
  TaskRole:
    Type: AWS::IAM::Role
    Properties:
      AssumeRolePolicyDocument:
        Version: "2012-10-17"
        Statement:
          - Effect: Allow
            Action: sts:AssumeRole
            Principal:
              Service: {ECS_TASKS_PRINCIPAL}
  Cluster:
    Type: AWS::ECS::Cluster
    Properties:
      ClusterName: {prefix}-cluster{cluster_providers}
  Alb:
    Type: AWS::ElasticLoadBalancingV2::LoadBalancer
    Properties:
      Name: {prefix}-alb
      Scheme: internal
      Type: application
      SecurityGroups:
        - !GetAtt AlbSecurityGroup.GroupId
      Subnets:
        - !Ref SubnetA
        - !Ref SubnetB
{associated_providers}"#,
        prefix = estate.prefix,
        cluster_providers = match estate.providers {
            Providers::OnTheCluster => {
                "\n      CapacityProviders:\n        - FARGATE\n        - FARGATE_SPOT"
            }
            Providers::AsTheirOwnResource => "",
        },
        associated_providers = match estate.providers {
            Providers::OnTheCluster => "",
            Providers::AsTheirOwnResource => {
                "  ClusterProviders:
    Type: AWS::ECS::ClusterCapacityProviderAssociations
    Properties:
      Cluster: !Ref Cluster
      CapacityProviders:
        - FARGATE
        - FARGATE_SPOT
      DefaultCapacityProviderStrategy:
        - CapacityProvider: FARGATE
          Weight: 1
          Base: 0
"
            }
        },
    );
    for index in 1..=estate.pairs {
        // One port per pair, so each listener forwards its own port to its own group.
        let port = 79 + index;
        text.push_str(&format!(
            r#"  LogGroup{index}:
    Type: AWS::Logs::LogGroup
    Properties:
      LogGroupName: /ecs/{prefix}-{index}
      RetentionInDays: 7
  Task{index}:
    Type: AWS::ECS::TaskDefinition
    DependsOn: LogGroup{index}
    Properties:
      Family: {prefix}task{index}
      Cpu: "256"
      Memory: "512"
      NetworkMode: awsvpc
      RequiresCompatibilities:
        - FARGATE
      ExecutionRoleArn: !GetAtt ExecutionRole.Arn
      TaskRoleArn: !GetAtt TaskRole.Arn
      ContainerDefinitions:
        - Name: app
          Image: public.ecr.aws/docker/library/nginx:alpine
          Essential: true
          PortMappings:
            - ContainerPort: {port}
              Protocol: tcp
          LogConfiguration:
            LogDriver: awslogs
            Options:
              awslogs-group: !Ref LogGroup{index}
              awslogs-region: {REGION}
              awslogs-stream-prefix: app
  TargetGroup{index}:
    Type: AWS::ElasticLoadBalancingV2::TargetGroup
    Properties:
      Name: {prefix}-tg-{index}
      Port: {port}
      Protocol: HTTP
      TargetType: ip
      VpcId: !Ref Vpc
      HealthCheckProtocol: HTTP
      HealthCheckPath: /
      HealthCheckIntervalSeconds: 5
      HealthyThresholdCount: 2
      UnhealthyThresholdCount: 2
  Listener{index}:
    Type: AWS::ElasticLoadBalancingV2::Listener
    Properties:
      LoadBalancerArn: !Ref Alb
      Port: {port}
      Protocol: HTTP
      DefaultActions:
        - Type: forward
          TargetGroupArn: !Ref TargetGroup{index}
  Service{index}:
    Type: AWS::ECS::Service
    DependsOn: Listener{index}
    Properties:
      ServiceName: {prefix}-service-{index}
      Cluster: !Ref Cluster
      TaskDefinition: !Ref Task{index}
      DesiredCount: {desired}
      LaunchType: FARGATE
      NetworkConfiguration:
        AwsvpcConfiguration:
          AssignPublicIp: DISABLED
          SecurityGroups:
            - !GetAtt TaskSecurityGroup.GroupId
          Subnets:
            - !Ref SubnetA
            - !Ref SubnetB
      LoadBalancers:
        - ContainerName: app
          ContainerPort: {port}
          TargetGroupArn: !Ref TargetGroup{index}
"#,
            prefix = estate.prefix,
            desired = estate.desired,
        ));
    }
    text.push_str(
        r#"Outputs:
  ClusterArn:
    Value: !GetAtt Cluster.Arn
  AlbArn:
    Value: !Ref Alb
  TaskArn:
    Value: !Ref Task1
"#,
    );
    text
}

/// Read a stack until it reports a status that is not an operation in flight, answered with that
/// status and the read's body. A read the service refuses is the stack being GONE, which is a
/// terminal verdict too, and is answered as an empty status.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        let (status, last) =
            cloudformation(router, "DescribeStacks", &[member("StackName", stack)]).await;
        if status != 200 {
            return (String::new(), last);
        }
        let reported = opt_element(&last, "StackStatus").unwrap_or_default();
        if !reported.ends_with(IN_PROGRESS_SUFFIX) {
            return (reported, last);
        }
        if std::time::Instant::now() >= deadline {
            let (_, events) =
                cloudformation(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
            panic!(
                "case {case:?}: expected the stack to reach a terminal status, it rests in \
                 {reported:?}; its events are {events}"
            );
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Deploy one estate and answer its stack id and the body the settled read reported.
async fn deploy(router: &MultiServiceRouter, estate: &Estate) -> (String, String) {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            member("StackName", estate.stack_name),
            member("TemplateBody", template(estate)),
            member("Capabilities.member.1", CAPABILITY_IAM),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from CreateStack, got {status} with body {body}",
        estate.case
    );
    let stack_id = opt_element(&body, "StackId").unwrap_or_else(|| {
        panic!(
            "case {:?}: expected a StackId in the CreateStack answer {body}",
            estate.case
        )
    });
    let (reported, described) = settled(router, estate.case, &stack_id).await;
    assert_eq!(
        reported, "CREATE_COMPLETE",
        "case {:?}: expected the estate to deploy, the stack reports {reported:?} in {described}",
        estate.case
    );
    (stack_id, described)
}

/// The value of one output of a `DescribeStacks` body.
fn output(body: &str, key: &str, case: &str) -> String {
    let keys = elements(body, "OutputKey");
    let values = elements(body, "OutputValue");
    keys.iter()
        .zip(values.iter())
        .find(|(name, _)| name.as_str() == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| panic!("case {case:?}: expected an output {key} in {body}"))
}

/// The rule: the deletion of a stack that owns this estate reaches `DELETE_COMPLETE`, and what it
/// owned is released in the services that owned it.
#[tokio::test]
async fn a_fargate_alb_estate_teardown_releases_every_resource_it_owned() {
    for estate in ROWS {
        let router = build_router();
        let (stack_id, created) = deploy(&router, estate).await;
        let cluster_arn = output(&created, "ClusterArn", estate.case);
        let alb_arn = output(&created, "AlbArn", estate.case);
        let task_arn = output(&created, "TaskArn", estate.case);

        let (status, body) = cloudformation(
            &router,
            "DeleteStack",
            &[member("StackName", estate.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}",
            estate.case
        );

        let (reported, described) = settled(&router, estate.case, &stack_id).await;
        assert_eq!(
            reported, DELETE_COMPLETE,
            "case {:?}: expected the deletion to settle in {DELETE_COMPLETE}, got {reported:?} in \
             {described}",
            estate.case
        );

        // "Deleted stacks don't show up in the DescribeStacks operation if the deletion has been
        // completed successfully": the NAME no longer resolves.
        let (status, body) = cloudformation(
            &router,
            "DescribeStacks",
            &[member("StackName", estate.stack_name)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the deleted stack's name to be refused, got {status} with body \
             {body}",
            estate.case
        );
        let expected = format!("Stack with id {} does not exist", estate.stack_name);
        assert!(
            body.contains("ValidationError") && body.contains(&expected),
            "case {:?}: expected the refusal {expected:?} with code ValidationError, got {body}",
            estate.case
        );

        // ...and so does DescribeStackResources on that name.
        let (status, body) = cloudformation(
            &router,
            "DescribeStackResources",
            &[member("StackName", estate.stack_name)],
        )
        .await;
        assert!(
            status == 400 && body.contains("ValidationError") && body.contains(&expected),
            "case {:?}: expected DescribeStackResources to refuse the deleted name with \
             {expected:?}, got {status} with body {body}",
            estate.case
        );

        // A second delete of a stack that is gone is a clean no-op.
        let (status, body) = cloudformation(
            &router,
            "DeleteStack",
            &[member("StackName", estate.stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected a second DeleteStack to be a no-op success, got {status} with \
             body {body}",
            estate.case
        );

        // "INACTIVE — the cluster has been deleted": the cluster the stack owned reads INACTIVE.
        let (status, payload) = ecs(
            &router,
            "DescribeClusters",
            &serde_json::json!({ "clusters": [cluster_arn.clone()] }),
        )
        .await;
        let cluster_status = payload["clusters"][0]["status"].as_str().unwrap_or_default();
        assert!(
            status == 200 && cluster_status == "INACTIVE",
            "case {:?}: expected the stack's cluster to read INACTIVE, got {status} with \
             {payload}",
            estate.case
        );

        // The load balancer is gone, which Elastic Load Balancing v2 answers as
        // `LoadBalancerNotFound`.
        let (status, body) = elbv2(
            &router,
            "DescribeLoadBalancers",
            &[member("LoadBalancerArns.member.1", alb_arn.clone())],
        )
        .await;
        assert!(
            status == 400 && body.contains("LoadBalancerNotFound"),
            "case {:?}: expected the deleted load balancer to be refused with \
             LoadBalancerNotFound, got {status} with body {body}",
            estate.case
        );

        // A stack delete DEREGISTERS a revision: it stays describable as INACTIVE.
        let (status, payload) = ecs(
            &router,
            "DescribeTaskDefinition",
            &serde_json::json!({ "taskDefinition": task_arn.clone() }),
        )
        .await;
        let revision_status = payload["taskDefinition"]["status"]
            .as_str()
            .unwrap_or_default();
        assert!(
            status == 200 && revision_status == "INACTIVE",
            "case {:?}: expected the deregistered revision to read INACTIVE, got {status} with \
             {payload}",
            estate.case
        );
    }
}
