// SPDX-License-Identifier: CC0-1.0

//! The SDK DIAGNOSTIC a failed resource's quoted handler message carries, over three resource
//! types of ONE owning service.
//!
//! RULE under test: **a failed resource's `ResourceStatusReason` quotes the exception the SDK
//! client of the PROVIDER THAT MADE THE REFUSED CALL raised — the owning service's own sentence
//! and then that client's diagnostic of the call: the SDK's name for the service, the HTTP
//! status it answered, the id of the call, and the attempt count where that client words one —
//! so the diagnostic travels with the provider rather than being derived from the service, and
//! each call's id is that call's own.**
//!
//! Why it matters: clients and IaC tooling read `ResourceStatusReason` structurally to learn
//! WHICH service refused a resource and with WHAT HTTP status — that is how a 400 validation
//! refusal is told from a throttle or a 5xx. A reason that stops at the service's sentence
//! matches no such parser, which either misreports the failure or leaves the reason as
//! unstructured prose; a reason wording a shape the provider never words sends a parser looking
//! for fields that are not there.
//!
//! The rows differ along what the rule generalises over: WHICH provider of the one service made
//! the refused call (the load balancer's, the target group's, the listener rule's), what that
//! service refused the call for (a value outside a closed enum, a pairing of members no
//! resource can hold, a place another resource already occupies) and so which error code and
//! `HandlerErrorCode` class the failure carries — while the refusing service and the status it
//! answered stay the same, which is what makes the differing SHAPES the providers' own.

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
// The schemes a load balancer may be given, and the one port a GENEVE target group's targets
// receive traffic on with the sentence that service refuses any other port with: read from the
// owning service's own model-backed catalogue rather than restated here.
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::ops::types::LOAD_BALANCER_SCHEME_ENUM_VALUES as SCHEMES;
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::{
    protocol_port_message, GENEVE_PORT, GENEVE_PROTOCOL,
};

use crate::elbv2_resource_provisioning::NETWORK;
use crate::harness::{
    assert_sdk_diagnostic, assert_sdk_diagnostic_with_attempts, failed_resource_reason,
    is_a_request_id, quoted_and_class,
};
use crate::stack_lifecycle::{create_stack, router, settled_stack, xml_text, REGION};

/// The SDK's own name for Elastic Load Balancing v2, as the exception its clients raise states
/// it — that model's `awsService.cloudFormationName` (`smithy_query(query="service_info")`) —
/// and the HTTP status that service answers a call it will not carry out with.
const ELBV2_SDK_NAME: &str = "ElasticLoadBalancingV2";
const REFUSED_STATUS: u16 = 400;

/// The field an SDK client that counts its attempts states past the envelope.
const ATTEMPT_COUNT: &str = "SDK Attempt Count";

/// Where the envelope states the id of the call, which is what a row reads back out of it.
const REQUEST_ID: &str = "Request ID: ";

/// Where the diagnostic opens, which is what separates it from the sentence ahead of it.
const DIAGNOSTIC_OPENS: &str = " (Service: ";

/// The shape of the parenthesis the provider's SDK client appends to the service's sentence.
#[derive(Debug, PartialEq, Eq)]
enum Shape {
    /// `(Service: …, Status Code: …, Request ID: …) (SDK Attempt Count: …)` — the envelope and
    /// how many attempts that client made at the call.
    Attempts,
    /// `(Service: …, Status Code: …, Request ID: …)` and nothing after it: such a client words
    /// no attempt count at all.
    Envelope,
}

/// What a row declares, which is also what the owning service refuses.
#[derive(Debug)]
enum Declared {
    /// A load balancer whose `Scheme` is outside the set `CreateLoadBalancer$Scheme` admits,
    /// refused by that member's own constraint.
    SchemeOutsideTheSet(&'static str),
    /// A target group carrying the GENEVE protocol on a port that protocol does not support
    /// ("if the protocol is GENEVE, the supported port is 6081",
    /// `smithy_query(query="operation",operation="CreateTargetGroup")`): a pairing of two
    /// members each admitted on its own.
    GeneveTargetGroupOnPort(u16),
    /// Two rules of one listener asking for one priority, the second refused for a place the
    /// first already occupies.
    RulesCollidingAt(i64),
}

/// One refused declaration: the stack to deploy, the resource whose create the owning service
/// refuses, and the shape and class its provider reports that refusal in.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The logical id of the resource the deployment fails on.
    logical_id: &'static str,
    declared: Declared,
    /// The `HandlerErrorCode` class the provider files the failure under — one of the model's
    /// own `HandlerErrorCode` values.
    class: &'static str,
    shape: Shape,
}

const ROWS: &[Row] = &[
    Row {
        case: "a load balancer whose declared Scheme is outside the set the member admits",
        stack: "elbv2-shape-scheme",
        logical_id: "Alb",
        declared: Declared::SchemeOutsideTheSet("public-facing"),
        class: "InvalidRequest",
        shape: Shape::Attempts,
    },
    Row {
        case: "a GENEVE target group on a port that protocol does not support",
        stack: "elbv2-shape-geneve",
        logical_id: "Targets",
        declared: Declared::GeneveTargetGroupOnPort(80),
        class: "InvalidRequest",
        shape: Shape::Attempts,
    },
    Row {
        case: "the second of two rules of one listener at one priority",
        stack: "elbv2-shape-rule",
        logical_id: "SecondRule",
        declared: Declared::RulesCollidingAt(10),
        class: "AlreadyExists",
        shape: Shape::Envelope,
    },
];

/// The sentence the owning service words for the row's refusal: its fixed text, with the
/// variable parts taken from what the row's own request carried.
fn sentence_of(row: &Row) -> String {
    match row.declared {
        Declared::SchemeOutsideTheSet(scheme) => format!(
            "1 validation error detected: Value '{scheme}' at 'scheme' failed to satisfy \
             constraint: Member must satisfy enum value set:"
        ),
        Declared::GeneveTargetGroupOnPort(_) => protocol_port_message(GENEVE_PROTOCOL, GENEVE_PORT),
        Declared::RulesCollidingAt(priority) => {
            format!("Priority '{priority}' is currently in use")
        }
    }
}

/// The application load balancer the rows that need one declare, in the network above.
fn load_balancer_lines(stack: &str) -> Vec<String> {
    vec![
        "  Alb:".to_string(),
        "    Type: AWS::ElasticLoadBalancingV2::LoadBalancer".to_string(),
        "    Properties:".to_string(),
        format!("      Name: {stack}-alb"),
        "      Type: application".to_string(),
        "      Subnets:".to_string(),
        "        - !Ref SubnetA".to_string(),
        "        - !Ref SubnetB".to_string(),
    ]
}

/// One target group of the network's VPC, on `protocol` and `port`.
fn target_group_lines(stack: &str, protocol: &str, port: u16) -> Vec<String> {
    vec![
        "  Targets:".to_string(),
        "    Type: AWS::ElasticLoadBalancingV2::TargetGroup".to_string(),
        "    Properties:".to_string(),
        format!("      Name: {stack}-tg"),
        format!("      Protocol: {protocol}"),
        format!("      Port: {port}"),
        "      TargetType: ip".to_string(),
        "      VpcId: !Ref Vpc".to_string(),
    ]
}

/// The listener the colliding rules are declared on, forwarding to that target group.
fn listener_lines() -> Vec<String> {
    vec![
        "  Listener:".to_string(),
        "    Type: AWS::ElasticLoadBalancingV2::Listener".to_string(),
        "    Properties:".to_string(),
        "      LoadBalancerArn: !Ref Alb".to_string(),
        "      Port: 80".to_string(),
        "      Protocol: HTTP".to_string(),
        "      DefaultActions:".to_string(),
        "        - Type: forward".to_string(),
        "          TargetGroupArn: !Ref Targets".to_string(),
    ]
}

/// One listener rule at `priority`, matching `path` on that listener.
fn rule_lines(logical_id: &str, priority: i64, path: &str) -> Vec<String> {
    vec![
        format!("  {logical_id}:"),
        "    Type: AWS::ElasticLoadBalancingV2::ListenerRule".to_string(),
        "    Properties:".to_string(),
        "      ListenerArn: !Ref Listener".to_string(),
        format!("      Priority: {priority}"),
        "      Conditions:".to_string(),
        "        - Field: path-pattern".to_string(),
        "          Values:".to_string(),
        format!("            - {path}"),
        "      Actions:".to_string(),
        "        - Type: forward".to_string(),
        "          TargetGroupArn: !Ref Targets".to_string(),
    ]
}

/// The template a row deploys: the network every placement needs, and the declaration the
/// owning service refuses.
fn template_of(row: &Row) -> String {
    let stack = row.stack;
    let mut declared: Vec<String> = Vec::new();
    match row.declared {
        Declared::SchemeOutsideTheSet(scheme) => {
            declared.extend(load_balancer_lines(stack));
            declared.push(format!("      Scheme: {scheme}"));
        }
        Declared::GeneveTargetGroupOnPort(port) => {
            declared.extend(target_group_lines(stack, GENEVE_PROTOCOL, port));
        }
        Declared::RulesCollidingAt(priority) => {
            declared.extend(load_balancer_lines(stack));
            declared.extend(target_group_lines(stack, "HTTP", 80));
            declared.extend(listener_lines());
            declared.extend(rule_lines("FirstRule", priority, "/a"));
            declared.extend(rule_lines("SecondRule", priority, "/b"));
        }
    }
    format!("Resources:\n{NETWORK}{}\n", declared.join("\n"))
}

/// The id of the call the diagnostic states, read out of the quoted exception.
fn request_id_of(case: &str, quoted: &str) -> String {
    let stated = quoted
        .split_once(REQUEST_ID)
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("case {case:?}: expected the id of the call, got {quoted:?}"));
    stated
        .split([')', ','])
        .next()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn each_providers_refusal_carries_the_diagnostic_its_own_sdk_client_words() {
    let mut stated_ids: Vec<String> = Vec::new();
    for row in ROWS {
        let case = row.case;
        let router = router();
        let (code, created) = create_stack(&router, row.stack, &template_of(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );

        // The refused create fails the resource and rolls the whole stack back.
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused create to roll the stack back, got {described}"
        );

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            row.logical_id,
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);

        // The quoted exception OPENS with the sentence the owning service worded…
        let sentence = sentence_of(row);
        assert!(
            quoted.starts_with(&sentence),
            "case {case:?}: expected the quoted exception to open with the service's own \
             sentence {sentence:?}, got {quoted:?}"
        );
        // …and then carries the diagnostic the provider's own SDK client words: the same
        // service and status for every row, and the attempt count only where that client
        // states one.
        match row.shape {
            Shape::Attempts => {
                assert!(
                    quoted.contains(ATTEMPT_COUNT),
                    "case {case:?}: expected the attempts that client made past the envelope, \
                     got {quoted:?}"
                );
                assert_sdk_diagnostic_with_attempts(case, &quoted, ELBV2_SDK_NAME, REFUSED_STATUS);
            }
            Shape::Envelope => {
                assert!(
                    !quoted.contains(ATTEMPT_COUNT),
                    "case {case:?}: expected no attempt count past the envelope, got {quoted:?}"
                );
                assert_sdk_diagnostic(case, &quoted, ELBV2_SDK_NAME, REFUSED_STATUS);
            }
        }
        assert_eq!(
            class, row.class,
            "case {case:?}: expected the {} class, got {class:?} in {reason:?}",
            row.class
        );

        // The id in the envelope is the id of a CALL: of the form that service's answers carry,
        // and this call's own rather than a value shared with another refusal.
        let stated = request_id_of(case, &quoted);
        assert!(
            is_a_request_id(&stated),
            "case {case:?}: expected the call's id in the form that service's answers carry, \
             got {stated:?}"
        );
        assert!(
            !stated_ids.contains(&stated),
            "case {case:?}: expected an id of this call alone, got {stated:?}, which \
             {stated_ids:?} already states"
        );
        stated_ids.push(stated);
    }
}

/// The complement, on the row the shape question is about: the refusal of a value outside a
/// closed enum names every value that member admits, and the diagnostic sits PAST that sentence
/// rather than inside it — so a parser reading the envelope reads the service and the status,
/// and one reading the sentence reads what to fix.
#[tokio::test]
async fn the_diagnostic_follows_the_whole_sentence_the_service_worded() {
    let case = "a load balancer whose declared Scheme is outside the set the member admits";
    let row = Row {
        case,
        stack: "elbv2-shape-sentence",
        logical_id: "Alb",
        declared: Declared::SchemeOutsideTheSet("internet-public"),
        class: "InvalidRequest",
        shape: Shape::Attempts,
    };
    let router = router();
    let (code, created) = create_stack(&router, row.stack, &template_of(&row), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(&router, case, row.stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::ROLLBACK_COMPLETE),
        "case {case:?}: expected the refused create to roll the stack back, got {described}"
    );
    let reason = failed_resource_reason(
        case,
        &router,
        REGION,
        row.stack,
        row.logical_id,
        resource_status::CREATE_FAILED,
    )
    .await;
    let (quoted, _) = quoted_and_class(case, &reason);
    let (sentence, diagnostic) = quoted.split_once(DIAGNOSTIC_OPENS).unwrap_or_else(|| {
        panic!("case {case:?}: expected the diagnostic past the sentence, got {quoted:?}")
    });
    for scheme in SCHEMES {
        assert!(
            sentence.contains(scheme),
            "case {case:?}: expected the sentence to name {scheme:?}, got {sentence:?}"
        );
    }
    assert!(
        diagnostic.starts_with(ELBV2_SDK_NAME),
        "case {case:?}: expected the diagnostic to name the refusing service, got {diagnostic:?}"
    );
    assert!(
        diagnostic.contains(&format!("Status Code: {REFUSED_STATUS}")),
        "case {case:?}: expected the status that service answered, got {diagnostic:?}"
    );
    // And the whole reason is one envelope: the quoted exception, the request's token and the
    // class, which is what a client splits it on.
    assert!(
        reason.ends_with(&format!(", HandlerErrorCode: {})", row.class)),
        "case {case:?}: expected the reason to close with the reported class, got {reason:?}"
    );
}
