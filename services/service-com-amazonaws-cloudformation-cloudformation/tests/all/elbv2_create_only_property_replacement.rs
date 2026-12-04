// SPDX-License-Identifier: CC0-1.0

//! What a stack does with a CHANGED declaration of an Elastic Load Balancing v2 resource's
//! create-only property — the ones the resource and property types reference publishes with
//! "Update requires: `Replacement`".
//!
//! The rule under test: **a declaration that states a property the resource that exists cannot
//! take a new value for REPLACES that resource — the stack creates the resource the new
//! declaration asks for, publishes the identifier Elastic Load Balancing minted for it,
//! reports the change on the logical resource as an UPDATE, and leaves what becomes of the
//! superseded physical resource to its `UpdateReplacePolicy` — while a declaration that
//! changes anything else is applied to the resource that exists, which keeps its identity.**
//!
//! It is pinned over the whole class rather than on one type, because the two halves of the
//! class are told apart by different values: a load balancer and a target group are created
//! under a NAME, so a replacement of one is a resource created under a name of its own, while a
//! listener and a rule are created under no name at all and are identified only by the parent
//! they are made on — so a declaration re-pointing one at another parent asks for a replacement
//! no renaming could express. `elbv2_stack_update_lifecycle.rs` beside this suite pins the
//! in-place half of an update over the same estate; the last two rows here are that half's
//! control, so one run says which of the two a change is.

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::stack_lifecycle::{
    call, create_stack, elbv2, member, output_value, resource_event_reason,
    resource_event_statuses, router, settled_stack, xml_text, xml_texts,
};

/// The values the template DECLARES, so a case can deploy one template and then update the
/// stack with the same template carrying one changed value.
#[derive(Clone, Copy, Debug)]
struct Declared {
    /// The load balancer under test's `Scheme` — a property Elastic Load Balancing cannot
    /// change on the load balancer that exists.
    scheme: &'static str,
    /// The target group under test's `Port` — a property that service cannot change on the
    /// group that exists either.
    target_port: &'static str,
    /// The logical id of the load balancer the listener under test is created ON.
    listener_balancer: &'static str,
    /// The logical id of the listener the rule under test is created ON.
    rule_listener: &'static str,
    /// The `MessageBody` of the listener's fixed-response default action — a property
    /// `ModifyListener` takes, so a change to it reaches the listener that exists.
    listener_body: &'static str,
    /// The path the rule under test matches — `ModifyRule`'s to change.
    rule_path: &'static str,
    /// The body the rule's own action renders — `ModifyRule`'s to change as well.
    rule_body: &'static str,
}

/// What every case deploys first: a network with an internet gateway, two load balancers, a
/// target group, a listener on the second load balancer and a rule on that load balancer's
/// other listener. Nothing references the load balancer or the target group under test, so a
/// row that replaces one replaces that resource alone.
const BASE: Declared = Declared {
    scheme: "internal",
    target_port: "80",
    listener_balancer: "SecondBalancer",
    rule_listener: "SecondListener",
    listener_body: "listener revision one",
    rule_path: "/one",
    rule_body: "rule revision one",
};

/// The whole template for `declared`. Every Elastic Load Balancing resource carries
/// `UpdateReplacePolicy: Retain`, so a replacement must leave the resource it superseded in
/// that service.
fn template(declared: &Declared) -> String {
    let Declared {
        scheme,
        target_port,
        listener_balancer,
        rule_listener,
        listener_body,
        rule_path,
        rule_body,
    } = declared;
    format!(
        "Resources:
  Vpc:
    Type: AWS::EC2::VPC
    Properties:
      CidrBlock: 10.19.0.0/16
  SubnetA:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.19.1.0/24
      AvailabilityZone: us-east-1a
  SubnetB:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.19.2.0/24
      AvailabilityZone: us-east-1b
  Igw:
    Type: AWS::EC2::InternetGateway
  Attachment:
    Type: AWS::EC2::VPCGatewayAttachment
    Properties:
      VpcId: !Ref Vpc
      InternetGatewayId: !Ref Igw
  Sg:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group the load balancers are placed in
      VpcId: !Ref Vpc
  Balancer:
    Type: AWS::ElasticLoadBalancingV2::LoadBalancer
    UpdateReplacePolicy: Retain
    Properties:
      Type: application
      Scheme: {scheme}
      Subnets:
        - !Ref SubnetA
        - !Ref SubnetB
      SecurityGroups:
        - !Ref Sg
  SecondBalancer:
    Type: AWS::ElasticLoadBalancingV2::LoadBalancer
    UpdateReplacePolicy: Retain
    Properties:
      Type: application
      Scheme: internal
      Subnets:
        - !Ref SubnetA
        - !Ref SubnetB
      SecurityGroups:
        - !Ref Sg
  TargetGroup:
    Type: AWS::ElasticLoadBalancingV2::TargetGroup
    UpdateReplacePolicy: Retain
    Properties:
      Port: {target_port}
      Protocol: HTTP
      VpcId: !Ref Vpc
      HealthCheckPath: /
  Listener:
    Type: AWS::ElasticLoadBalancingV2::Listener
    UpdateReplacePolicy: Retain
    Properties:
      LoadBalancerArn: !Ref {listener_balancer}
      Port: 8080
      Protocol: HTTP
      DefaultActions:
        - Type: fixed-response
          FixedResponseConfig:
            StatusCode: \"503\"
            ContentType: text/plain
            MessageBody: {listener_body}
  SecondListener:
    Type: AWS::ElasticLoadBalancingV2::Listener
    UpdateReplacePolicy: Retain
    Properties:
      LoadBalancerArn: !Ref SecondBalancer
      Port: 9090
      Protocol: HTTP
      DefaultActions:
        - Type: fixed-response
          FixedResponseConfig:
            StatusCode: \"503\"
            ContentType: text/plain
            MessageBody: second listener
  Rule:
    Type: AWS::ElasticLoadBalancingV2::ListenerRule
    UpdateReplacePolicy: Retain
    Properties:
      ListenerArn: !Ref {rule_listener}
      Priority: 10
      Conditions:
        - Field: path-pattern
          Values:
            - {rule_path}
      Actions:
        - Type: fixed-response
          FixedResponseConfig:
            StatusCode: \"200\"
            ContentType: text/plain
            MessageBody: {rule_body}
Outputs:
  BalancerArn:
    Value: !Ref Balancer
  SecondBalancerArn:
    Value: !Ref SecondBalancer
  TargetGroupArn:
    Value: !Ref TargetGroup
  ListenerArn:
    Value: !Ref Listener
  SecondListenerArn:
    Value: !Ref SecondListener
  RuleArn:
    Value: !Ref Rule
"
    )
}

/// The outputs the template declares, which is the map a client reads the deployment's
/// identifiers out of.
const OUTPUT_KEYS: &[&str] = &[
    "BalancerArn",
    "SecondBalancerArn",
    "TargetGroupArn",
    "ListenerArn",
    "SecondListenerArn",
    "RuleArn",
];

/// One row: the declared value a case changes, the logical resource that change acts on, the
/// output carrying that resource's identifier, and the Elastic Load Balancing read that
/// resolves one of its identifiers.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `BASE` with one value changed — the template the stack is UPDATED with.
    updated: Declared,
    /// The logical id the change acts on.
    logical_id: &'static str,
    /// The output carrying that resource's physical identifier.
    output: &'static str,
    /// The read that resolves an identifier of that type: the action and the request member
    /// naming the resource.
    read: (&'static str, &'static str),
    /// `Some(reported)`: the change is applied in place, and this element of the read's answer
    /// must carry this text afterwards. `None`: the change replaces the resource.
    in_place: Option<(&'static str, &'static str)>,
}

/// The rows: a replacement of each of the four types — the two created under a name, where the
/// changed property is NOT that name, and the two created under none, where the change
/// re-points the resource at another parent — and the in-place control over both of those
/// halves.
const ROWS: &[Row] = &[
    Row {
        case: "the load balancer a listener is on",
        stack: "elbv2-replace-listener-balancer",
        updated: Declared {
            listener_balancer: "Balancer",
            ..BASE
        },
        logical_id: "Listener",
        output: "ListenerArn",
        read: ("DescribeListeners", "ListenerArns.member.1"),
        in_place: None,
    },
    Row {
        case: "the listener a rule is on",
        stack: "elbv2-replace-rule-listener",
        updated: Declared {
            rule_listener: "Listener",
            ..BASE
        },
        logical_id: "Rule",
        output: "RuleArn",
        read: ("DescribeRules", "RuleArns.member.1"),
        in_place: None,
    },
    Row {
        case: "a load balancer's scheme",
        stack: "elbv2-replace-balancer-scheme",
        updated: Declared {
            scheme: "internet-facing",
            ..BASE
        },
        logical_id: "Balancer",
        output: "BalancerArn",
        read: ("DescribeLoadBalancers", "LoadBalancerArns.member.1"),
        in_place: None,
    },
    Row {
        case: "a target group's port",
        stack: "elbv2-replace-group-port",
        updated: Declared {
            target_port: "8081",
            ..BASE
        },
        logical_id: "TargetGroup",
        output: "TargetGroupArn",
        read: ("DescribeTargetGroups", "TargetGroupArns.member.1"),
        in_place: None,
    },
    Row {
        case: "a listener's fixed-response default action, which ModifyListener takes",
        stack: "elbv2-in-place-listener-body",
        updated: Declared {
            listener_body: "listener revision two",
            ..BASE
        },
        logical_id: "Listener",
        output: "ListenerArn",
        read: ("DescribeListeners", "ListenerArns.member.1"),
        in_place: Some(("MessageBody", "listener revision two")),
    },
    Row {
        case: "a rule's conditions and actions, which ModifyRule takes",
        stack: "elbv2-in-place-rule",
        updated: Declared {
            rule_path: "/two",
            rule_body: "rule revision two",
            ..BASE
        },
        logical_id: "Rule",
        output: "RuleArn",
        read: ("DescribeRules", "RuleArns.member.1"),
        in_place: Some(("MessageBody", "rule revision two")),
    },
];

/// The identifiers a described stack publishes.
fn identifiers(described: &str) -> Vec<(&'static str, String)> {
    OUTPUT_KEYS
        .iter()
        .map(|key| (*key, output_value(described, key).unwrap_or_default()))
        .collect()
}

/// The value one output carries.
fn identifier(case: &str, described: &str, key: &str) -> String {
    output_value(described, key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key:?} output, got {described}"))
}

/// RULE: a changed declaration of a property Elastic Load Balancing cannot give the resource
/// that exists a new value for replaces that resource — reported as an update of the logical
/// resource, under a new identifier, with the superseded resource kept by its
/// `UpdateReplacePolicy` — while a change to any other property is applied to the resource that
/// exists and keeps every identifier the stack published.
#[tokio::test]
async fn a_create_only_property_change_replaces_the_load_balancing_resource_it_names() {
    for row in ROWS {
        let case = row.case;
        // One router — so one engine — per row: a row's estate is its own, and the names its
        // template declares are account-unique in the service that holds them.
        let router = router();
        let (status_code, body) = create_stack(&router, row.stack, &template(&BASE), &[]).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
        );
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        // The target's one waiter: what the case waits for is the CONDITION — a status that is
        // no longer an operation in flight — which it polls for under the shared deadline.
        let described = settled_stack(&router, case, &stack_id).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the stack must reach CREATE_COMPLETE, got {described}"
        );
        let before = identifiers(&described);
        let superseded = identifier(case, &described, row.output);

        let (status_code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", &stack_id),
                member("TemplateBody", &template(&row.updated)),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: UpdateStack must answer 200, got {status_code} {body}"
        );
        let described = settled_stack(&router, case, &stack_id).await;
        let refused = resource_event_reason(
            &router,
            &stack_id,
            row.logical_id,
            resource_status::UPDATE_FAILED,
        )
        .await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: the stack must reach UPDATE_COMPLETE; {} reported {refused:?}, got \
             {described}",
            row.logical_id
        );

        // The change is announced on the LOGICAL resource as an update either way: a
        // replacement is an update of the resource the template declares, whatever becomes of
        // the physical resource underneath it.
        let statuses = resource_event_statuses(&router, case, &stack_id, row.logical_id).await;
        for expected in [
            resource_status::UPDATE_IN_PROGRESS,
            resource_status::UPDATE_COMPLETE,
        ] {
            assert!(
                statuses.iter().any(|status| status == expected),
                "case {case:?}: {} must report {expected} among its events, got {statuses:?}",
                row.logical_id
            );
        }

        let (action, request_member) = row.read;
        let published = identifier(case, &described, row.output);
        match row.in_place {
            // A change the owning service's own modify call takes: the resource keeps its
            // identity, every identifier the stack published stands, and that service reports
            // the new value.
            Some((element, value)) => {
                assert_eq!(
                    identifiers(&described),
                    before,
                    "case {case:?}: an in-place update must keep every identifier the stack \
                     published"
                );
                let (status_code, answered) =
                    elbv2(&router, action, &[member(request_member, &published)]).await;
                assert_eq!(
                    status_code, 200,
                    "case {case:?}: {action} on {published:?} must answer 200, got {status_code} \
                     {answered}"
                );
                let held = xml_texts(&answered, element);
                assert!(
                    held.iter().any(|reported| reported == value),
                    "case {case:?}: expected {action} to report {element} {value:?}, got {held:?} \
                     in {answered}"
                );
            }
            // A property that service fixes when it creates the resource: the stack publishes
            // the identifier of the resource it created in its place...
            None => {
                assert_ne!(
                    published, superseded,
                    "case {case:?}: a replacement must publish the identifier of the resource the \
                     stack created, got the superseded {superseded:?}"
                );
                let (status_code, answered) =
                    elbv2(&router, action, &[member(request_member, &published)]).await;
                assert_eq!(
                    status_code, 200,
                    "case {case:?}: {action} on the replacement {published:?} must answer 200, \
                     got {status_code} {answered}"
                );
                // ...and `UpdateReplacePolicy: Retain` "keeps the resource without deleting" it,
                // so the one the replacement superseded is still there.
                let (status_code, answered) =
                    elbv2(&router, action, &[member(request_member, &superseded)]).await;
                assert_eq!(
                    status_code, 200,
                    "case {case:?}: UpdateReplacePolicy Retain must leave the superseded \
                     {superseded:?} in Elastic Load Balancing, but {action} answered \
                     {status_code} {answered}"
                );
                // Every OTHER resource of the estate keeps the identity a client already holds:
                // only the resource whose declaration changed is replaced.
                let moved: Vec<&str> = before
                    .iter()
                    .zip(identifiers(&described))
                    .filter(|((_, was), (_, now))| was != now)
                    .map(|((key, _), _)| *key)
                    .collect();
                assert_eq!(
                    moved,
                    vec![row.output],
                    "case {case:?}: only {:?} may move, got {moved:?}",
                    row.output
                );
            }
        }
    }
}
