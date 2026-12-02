// SPDX-License-Identifier: CC0-1.0

//! WHICH action of a rule is performed LAST, driven over the wire exactly as a client drives
//! it.
//!
//! The rule, from `Action`'s own documentation
//! (`smithy_query(query="doc",shape="Action")`): "Each rule must include exactly one of the
//! following routing actions: `forward`, `fixed-response`, or `redirect`, and it must be the
//! last action to be performed." WHICH action that is, is decided by `Action$Order` — "[t]he
//! action with the lowest value for order is performed first. This value is required for
//! rules with multiple actions" — so a rule whose routing action does not carry an order above
//! every other action's would perform an action after the one that routes the request: the
//! modelled `InvalidLoadBalancerActionException` (awsQuery code
//! `InvalidLoadBalancerAction`, HTTP 400), stating the type of the routing action whose order
//! has to be raised. For a list that carries no order to go by, the position the request
//! listed the actions at decides instead.
//!
//! Asserted over a TABLE spanning what the rule generalises over: which routing action the
//! rule ends with (each of the three the sentence names), how the two orders compare (above,
//! equal, below), and a list that carries no order at all in either position.

use crate::authentication_action_listener_protocol::{
    authentication_action, deployment, path_pattern, INVALID_ACTION,
};
use crate::listener_rules::{create_rule, Form};
use crate::provisioning_loop::p;
use crate::trust_store_lifecycle::message;
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::routing_action_order_message;

/// The three routing action types a rule may end with, read off `Action`'s own documentation
/// (quoted in this suite's module docs) — the catalogue these rows span.
const ROUTING_ACTION_TYPES: [&str; 3] = ["forward", "fixed-response", "redirect"];

/// The `Actions.member.<index>` fields of one routing action of `kind`, at `order` when the
/// row gives one.
fn routing_action(index: usize, kind: &str, order: Option<i32>, target_group: &str) -> Form {
    let member = format!("Actions.member.{index}");
    let mut fields = vec![p(&format!("{member}.Type"), kind)];
    if let Some(order) = order {
        fields.push(p(&format!("{member}.Order"), &order.to_string()));
    }
    match kind {
        "forward" => fields.push(p(&format!("{member}.TargetGroupArn"), target_group)),
        "fixed-response" => fields.push(p(
            &format!("{member}.FixedResponseConfig.StatusCode"),
            "200",
        )),
        "redirect" => {
            fields.push(p(&format!("{member}.RedirectConfig.StatusCode"), "HTTP_301"));
            fields.push(p(&format!("{member}.RedirectConfig.Host"), "moved.example.com"));
        }
        other => panic!("no routing action is spelled for the type {other:?}"),
    }
    fields
}

/// The authentication action this suite guards each routing action with, at `order` when the
/// row gives one.
fn guard(order: Option<i32>) -> Form {
    let mut fields = authentication_action(1, "authenticate-oidc");
    fields.retain(|(key, _)| key != "Actions.member.1.Order");
    if let Some(order) = order {
        fields.push(p("Actions.member.1.Order", &order.to_string()));
    }
    fields
}

/// RULE: the routing action of a rule carries an order above every other action's, and a rule
/// whose orders would perform another action after it is refused naming that routing type.
#[tokio::test]
async fn a_rules_routing_action_must_carry_the_highest_order() {
    let field = deployment("routing-action-order").await;
    let router = &field.router;
    let target_group = field.target_group.clone();

    // (case, the guard's order, the routing action's order, whether the rule is served)
    let orders: [(&str, Option<i32>, Option<i32>, bool); 4] = [
        ("the routing action above the guard", Some(1), Some(2), true),
        ("the routing action below the guard", Some(2), Some(1), false),
        ("the two actions at one order", Some(1), Some(1), false),
        // No order to go by, so the position the request listed them at decides, and the
        // routing action is listed last.
        ("no order on either action", None, None, true),
    ];

    let mut priority = 1;
    for kind in ROUTING_ACTION_TYPES {
        for (case, guard_order, routing_order, served) in orders {
            let mut fields = path_pattern(&format!("/order-{priority}"));
            fields.extend(guard(guard_order));
            fields.extend(routing_action(2, kind, routing_order, &target_group));
            let reply = create_rule(router, &field.https, &priority.to_string(), &fields).await;
            priority += 1;

            if served {
                assert_eq!(
                    reply.status, 200,
                    "case {kind:?} with {case}: expected the rule to be created, got {} {}",
                    reply.status, reply.body
                );
                continue;
            }
            assert_eq!(
                (reply.status, reply.error_code(), message(&reply).as_str()),
                (
                    400,
                    INVALID_ACTION.to_string(),
                    routing_action_order_message(kind).as_str()
                ),
                "case {kind:?} with {case}: expected the modelled refusal naming the routing \
                 action, got {} {}",
                reply.status,
                reply.body
            );
        }
    }
}

/// RULE, the other way round: with the orders given, they decide which action runs last, so a
/// rule listing its routing action FIRST at the higher order is served — and one carrying no
/// order at all is judged on the position instead, so the same list is refused.
#[tokio::test]
async fn the_order_decides_what_runs_last_and_the_position_decides_without_one() {
    let field = deployment("routing-action-position").await;
    let router = &field.router;

    // (case, the guard's order, the routing action's order, whether the rule is served)
    let rows: [(&str, Option<i32>, Option<i32>, bool); 2] = [
        (
            "the routing action listed first at the higher order",
            Some(1),
            Some(2),
            true,
        ),
        (
            "the routing action listed first with no order to go by",
            None,
            None,
            false,
        ),
    ];

    for (index, (case, guard_order, routing_order, served)) in rows.into_iter().enumerate() {
        let priority = i32::try_from(index + 50).expect("a rule priority");
        let mut fields = path_pattern(&format!("/position-{index}"));
        // The routing action at member 1 and the guard at member 2: the LIST is the mirror of
        // the order the rule performs them in.
        fields.extend(routing_action(1, "fixed-response", routing_order, ""));
        fields.extend(
            guard(guard_order)
                .into_iter()
                .map(|(key, value)| (key.replace("member.1", "member.2"), value)),
        );
        let reply = create_rule(router, &field.https, &priority.to_string(), &fields).await;
        if served {
            assert_eq!(
                reply.status, 200,
                "case {case}: expected the rule to be created, got {} {}",
                reply.status, reply.body
            );
            continue;
        }
        assert_eq!(
            (reply.status, reply.error_code()),
            (400, INVALID_ACTION.to_string()),
            "case {case}: expected the modelled refusal, got {} {}",
            reply.status,
            reply.body
        );
        assert!(
            message(&reply).contains("last action of a rule"),
            "case {case}: expected the refusal to state which action a rule ends with, got {}",
            reply.body
        );
    }
}
