// SPDX-License-Identifier: CC0-1.0

//! What a stack reports for an `AWS::ElasticLoadBalancingV2::ListenerRule` whose create
//! Elastic Load Balancing REFUSED, whichever of its own exceptions answered.
//!
//! RULE under test: **a resource provider relays the refusal the owning service answered in
//! full — that service's own sentence followed by the diagnostic its SDK appends to it (the
//! SDK's name for the service, the HTTP status it answered and the id of the call), inside the
//! quoted handler message — and classifies the failure under the `HandlerErrorCode` class the
//! answered error CODE falls in, where a place another resource of the same parent already
//! holds falls in the already-exists class rather than in the transient-conflict one its code's
//! own wording reads as.**
//!
//! Why it matters: a client triages a rolled-back deployment by parsing the reason for the
//! service that refused the call and the status it answered, and branches on the
//! `HandlerErrorCode` to decide whether to retry. A reason without that diagnostic leaves
//! automation nothing to attribute the failure to, and a taken place reported as a transient
//! conflict makes a client retry a deployment that can never succeed.
//!
//! `elbv2_rule_priority_collision.rs` beside this suite pins the PRIORITY namespace itself (the
//! priorities a listener's rules may take, and the stack that runs into it); this one spans the
//! refusals of one rule's create by the error CODE that answered, which is what the class and
//! the relayed envelope are decided by: a priority another rule of the listener holds
//! (`PriorityInUse`), a target group the account does not hold (`TargetGroupNotFound`) and a
//! configuration that service will not accept at all (`InvalidLoadBalancerAction`) — with a
//! rule it accepts as the control.

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_resource_provisioning::{output, outputs_of, NETWORK};
use crate::harness::{assert_sdk_diagnostic, failed_resource_reason, quoted_and_class};
use crate::stack_lifecycle::{
    create_stack, elbv2, member, resource_event_reason, router, settled_stack, xml_text, xml_texts,
    ACCOUNT_ID, REGION,
};

/// The logical id of the rule every template below declares last — the one under test.
const RULE: &str = "Rule";

/// The logical id of the rule a row declares AHEAD of it, where the row needs the place the
/// rule under test asks for to be taken already.
const HELD_RULE: &str = "HeldRule";

/// The SDK's own name for Elastic Load Balancing v2 in the diagnostic it appends to a refused
/// call's message: that model's `awsService.cloudFormationName`
/// (`smithy_query(query="service_info")`: `sdkId: "Elastic Load Balancing v2"`,
/// `cloudFormationName: ElasticLoadBalancingV2`).
const ELBV2_SERVICE: &str = "ElasticLoadBalancingV2";

/// The HTTP status Elastic Load Balancing answers every refusal of a `CreateRule` with: each of
/// that operation's modelled errors carries `httpError: 400`
/// (`smithy_query(query="operation",operation="CreateRule")`).
const REFUSED_STATUS: u16 = 400;

/// The `HandlerErrorCode` classes these rows fall in — values of the model's own
/// `HandlerErrorCode` enum (`smithy_query(query="shape",shape="HandlerErrorCode")`): a place a
/// resource already holds, a resource that is not there, and a request the owning service will
/// not carry out.
const ALREADY_EXISTS: &str = "AlreadyExists";
const NOT_FOUND: &str = "NotFound";
const INVALID_REQUEST: &str = "InvalidRequest";

/// Which refusal of the rule's create a row drives Elastic Load Balancing into.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// The priority the rule asks for is one another rule of that listener already holds
    /// (`PriorityInUse`).
    PriorityTaken,
    /// The rule forwards to a target group the account does not hold
    /// (`TargetGroupNotFound`).
    TargetGroupAbsent,
    /// The rule's action sends the client back to where it already is
    /// (`InvalidLoadBalancerAction`).
    RedirectLoop,
    /// Nothing is wrong with the declaration: the control row, which deploys.
    Nothing,
}

/// The target group ARN a row forwards to when it asks for one the account does not hold: an
/// identifier of the FORM Elastic Load Balancing assigns, in this Region and account, that no
/// resource of this estate was ever created under.
fn absent_target_group() -> String {
    format!(
        "arn:aws:elasticloadbalancing:{REGION}:{ACCOUNT_ID}:targetgroup/absent-targets/\
         0123456789abcdef"
    )
}

/// One row: the stack it deploys, the priority the rule under test asks for, the priority a
/// rule declared ahead of it holds (where the row needs one), and the refusal it runs into.
struct Row {
    case: &'static str,
    /// The stack's name, which is also the stem of the load balancer's and target group's.
    stack: &'static str,
    /// The priority a rule declared AHEAD of the one under test holds, where the row needs the
    /// place to be taken already.
    held_priority: Option<i64>,
    priority: i64,
    refused: Refused,
}

impl Row {
    /// The `Actions` block the rule under test declares, which is what decides the refusal:
    /// a forward to the stack's own target group, a forward to one the account does not hold,
    /// or a redirect that modifies no component of the URI the client is sent to.
    fn actions(&self) -> String {
        match self.refused {
            Refused::TargetGroupAbsent => format!(
                "        - Type: forward\n          TargetGroupArn: {}\n",
                absent_target_group()
            ),
            // "You must modify at least one of the following components to avoid a redirect
            // loop: protocol, hostname, port, or path" — a redirect that names none of them
            // keeps every one of them, so it sends the client back to where it already is.
            Refused::RedirectLoop => concat!(
                "        - Type: redirect\n",
                "          RedirectConfig:\n",
                "            StatusCode: HTTP_302\n",
            )
            .to_string(),
            Refused::PriorityTaken | Refused::Nothing => concat!(
                "        - Type: forward\n",
                "          TargetGroupArn: !Ref Targets\n",
            )
            .to_string(),
        }
    }

    /// The sentence Elastic Load Balancing words the refusal in, which the quoted handler
    /// message opens with: its fixed text, and the variable part taken from the REQUEST the
    /// declaration asked for.
    ///
    /// `None` for the control row, which is refused nothing at all.
    fn sentence(&self) -> Option<String> {
        match self.refused {
            // `PriorityInUseException`'s message: the priority of the request, quoted
            // (`Priority '<priority>' is currently in use`).
            Refused::PriorityTaken => {
                Some(format!("Priority '{}' is currently in use", self.priority))
            }
            // `TargetGroupNotFoundException`'s message for a call naming the one target group
            // it acts on: the identifier the request carried, quoted, under the plural noun.
            Refused::TargetGroupAbsent => {
                Some(format!("Target groups '{}' not found", absent_target_group()))
            }
            // The clause the model states for a redirect that modifies nothing, which is the
            // whole of the sentence: the configuration as a whole is what is wrong, so there is
            // no value of the request in it.
            Refused::RedirectLoop => Some(
                "The redirect configuration is not valid because it creates a loop.".to_string(),
            ),
            Refused::Nothing => None,
        }
    }

    /// The `HandlerErrorCode` class the answered error code falls in.
    ///
    /// `None` for the control row: nothing failed, so nothing is classified.
    fn class(&self) -> Option<&'static str> {
        match self.refused {
            // `PriorityInUse` is the place a rule of that listener already holds, which is a
            // failure no retry of the same template clears.
            Refused::PriorityTaken => Some(ALREADY_EXISTS),
            Refused::TargetGroupAbsent => Some(NOT_FOUND),
            Refused::RedirectLoop => Some(INVALID_REQUEST),
            Refused::Nothing => None,
        }
    }
}

const ROWS: &[Row] = &[
    Row {
        case: "a rule asking for a priority another rule of the listener holds",
        stack: "rule-refused-priority",
        held_priority: Some(25),
        priority: 25,
        refused: Refused::PriorityTaken,
    },
    Row {
        case: "a rule forwarding to a target group the account does not hold",
        stack: "rule-refused-targets",
        held_priority: None,
        priority: 30,
        refused: Refused::TargetGroupAbsent,
    },
    Row {
        case: "a rule whose redirect sends the client back to where it already is",
        stack: "rule-refused-redirect",
        held_priority: None,
        priority: 40,
        refused: Refused::RedirectLoop,
    },
    // The control: the same template with a rule that service accepts, which deploys.
    Row {
        case: "a rule the owning service accepts",
        stack: "rule-accepted",
        held_priority: Some(15),
        priority: 45,
        refused: Refused::Nothing,
    },
];

/// The template one row deploys: the network, an application load balancer with a target group
/// and an HTTP listener, the rule the row needs declared ahead (where it needs one), and the
/// rule under test.
fn template_of(row: &Row) -> String {
    let mut template = String::from("Resources:\n");
    template.push_str(NETWORK);
    template.push_str(&format!(
        concat!(
            "  Alb:\n",
            "    Type: AWS::ElasticLoadBalancingV2::LoadBalancer\n",
            "    Properties:\n",
            "      Name: {stack}-alb\n",
            "      Type: application\n",
            "      Subnets:\n",
            "        - !Ref SubnetA\n",
            "        - !Ref SubnetB\n",
            "  Targets:\n",
            "    Type: AWS::ElasticLoadBalancingV2::TargetGroup\n",
            "    Properties:\n",
            "      Name: {stack}-tg\n",
            "      Port: 80\n",
            "      Protocol: HTTP\n",
            "      TargetType: ip\n",
            "      VpcId: !Ref Vpc\n",
            "  Listener:\n",
            "    Type: AWS::ElasticLoadBalancingV2::Listener\n",
            "    Properties:\n",
            "      LoadBalancerArn: !Ref Alb\n",
            "      Port: 80\n",
            "      Protocol: HTTP\n",
            "      DefaultActions:\n",
            "        - Type: forward\n",
            "          TargetGroupArn: !Ref Targets\n",
        ),
        stack = row.stack,
    ));
    if let Some(priority) = row.held_priority {
        template.push_str(&rule_of(
            HELD_RULE,
            priority,
            "/held",
            concat!(
                "        - Type: forward\n",
                "          TargetGroupArn: !Ref Targets\n",
            ),
        ));
    }
    template.push_str(&rule_of(RULE, row.priority, "/under-test", &row.actions()));
    template.push_str(concat!(
        "Outputs:\n",
        "  ListenerArn:\n",
        "    Value: !Ref Listener\n",
    ));
    template
}

/// One rule declaration of the stack's listener, at `priority`, matching `path` and carrying
/// `actions`.
fn rule_of(logical_id: &str, priority: i64, path: &str, actions: &str) -> String {
    format!(
        concat!(
            "  {logical_id}:\n",
            "    Type: AWS::ElasticLoadBalancingV2::ListenerRule\n",
            "    Properties:\n",
            "      ListenerArn: !Ref Listener\n",
            "      Priority: {priority}\n",
            "      Conditions:\n",
            "        - Field: path-pattern\n",
            "          Values:\n",
            "            - {path}\n",
            "      Actions:\n",
            "{actions}",
        ),
        logical_id = logical_id,
        priority = priority,
        path = path,
        actions = actions,
    )
}

/// The priorities Elastic Load Balancing reports for the rules of the listener `listener_arn`
/// names, which is the one rule store `DescribeRules` walks.
async fn reported_priorities(
    router: &MultiServiceRouter,
    case: &str,
    listener_arn: &str,
) -> Vec<String> {
    let (code, described) = elbv2(
        router,
        "DescribeRules",
        &[member("ListenerArn", listener_arn)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeRules on {listener_arn:?} must answer 200, got {code} {described}"
    );
    xml_texts(&described, "Priority")
}

/// RULE: whichever of its own exceptions Elastic Load Balancing refuses a listener rule's
/// create with, the failed resource reports that service's sentence with its SDK's diagnostic
/// of the call inside the quoted handler message, under the class the answered error code falls
/// in — and a declaration it accepts deploys instead.
#[tokio::test]
async fn a_refused_listener_rule_reports_the_service_the_status_and_the_class() {
    for row in ROWS {
        let case = row.case;
        // One router — so one engine — per row: the names a row's template declares are
        // account-unique in the service that holds them.
        let router = router();
        let (code, body) = create_stack(&router, row.stack, &template_of(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {body}"
        );
        let described = settled_stack(&router, case, row.stack).await;
        let reported = xml_text(&described, "StackStatus").unwrap_or_default();

        let (Some(sentence), Some(class)) = (row.sentence(), row.class()) else {
            // The control: nothing was refused, so the stack completes and the listener
            // evaluates the rule at the priority it declared.
            assert_eq!(
                reported,
                status::CREATE_COMPLETE,
                "case {case:?}: the accepted declaration must deploy, got {described}"
            );
            let values = outputs_of(case, &described);
            let listener_arn = output(case, &values, "ListenerArn");
            let priorities = reported_priorities(&router, case, &listener_arn).await;
            assert!(
                priorities.contains(&row.priority.to_string()),
                "case {case:?}: expected the listener to evaluate a rule at {}, got \
                 {priorities:?}",
                row.priority
            );
            let failed =
                resource_event_reason(&router, row.stack, RULE, resource_status::CREATE_FAILED)
                    .await;
            assert!(
                failed.is_empty(),
                "case {case:?}: expected no refusal of the accepted rule, got {failed:?}"
            );
            continue;
        };

        assert_eq!(
            reported,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: expected the refused rule to roll the stack back, got {described}"
        );
        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            RULE,
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, reported_class) = quoted_and_class(case, &reason);
        assert!(
            quoted.starts_with(&sentence),
            "case {case:?}: expected the quoted message to open with the service's own sentence \
             {sentence:?}, got {quoted:?}"
        );
        // …and then the diagnostic its SDK appends: the service, the status it answered and the
        // id of the call, each of the FORM that SDK words, and nothing past the call itself.
        assert_sdk_diagnostic(case, &quoted, ELBV2_SERVICE, REFUSED_STATUS);
        assert_eq!(
            reported_class, class,
            "case {case:?}: expected the {class} class for {:?}, got {reported_class:?} in \
             {reason:?}",
            row.refused
        );
    }
}
