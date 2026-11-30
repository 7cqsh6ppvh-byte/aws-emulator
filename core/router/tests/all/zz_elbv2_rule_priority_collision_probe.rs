// SPDX-License-Identifier: CC0-1.0

//! The rule-priority namespace of a deployed listener, and the address the load balancer
//! published, probed on the emulator a client STARTS: the built binary, on its own port, with
//! request authentication on — the estate deployed through CloudFormation's own wire, the
//! priorities moved through Elastic Load Balancing's, and the answers read at the address the
//! stack published.
//!
//! RULE: a listener's rule priorities are ONE namespace per listener, so a request that asks for
//! a priority another rule of that listener holds is REFUSED under the modelled code with
//! nothing moved, while a move onto a free priority is applied and decides, from the next request
//! on, which rule answers a path both of them match — and the address answers out of the rules
//! then in force whichever of its two ends the request arrived at: dialled as the control plane
//! published it, or stated as the host of a request to this emulator's own endpoint.
//!
//! Why on the started binary: the per-resource socket is a socket only a running process accepts
//! connections on, while the host-addressed end is served by the data port of that same process,
//! so an estate that answers at one end and not at the other leaves a client that reached the
//! emulator the other way with no answer at all. The sibling suite
//! [`crate::elbv2_stack_rule_priority_move_is_served_as_settled`] drives the same namespace
//! through a stack UPDATE and spans the priorities a move can target; this one probes the
//! service's own refusal underneath that deployment, and both ends of the published address. The
//! estate, the spans every wait here uses and the reading of one exchange are all that suite's,
//! so the two legs cannot drift onto different estates, timeouts or judgements of an address that
//! answers nothing.
//!
//! The MESSAGE the refusal carries is deliberately not asserted here, for the reason
//! `zz_elbv2_stack_probe.rs` records: which sentence it carries is the subject of open issues of
//! its own. What a client branches on — the status and the modelled code — is asserted.

use std::time::Instant;

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::elbv2_stack_rule_priority_move_is_served_as_settled::{
    dialling_client, exchange, reasons, settled, template, CREATED_BODY, CREATED_PRIORITY,
    CREATE_COMPLETE, LOOK, PATH, SETTLE_DEADLINE, SIBLING_BODY,
};
use crate::query_wire::{elements, opt_element, outputs_of};

/// The stack this suite deploys.
const STACK: &str = "started-rule-priority-namespace";

/// The priority the sibling rule holds throughout: above the moved rule's, so the body the
/// created rule renders is what the shared path is answered with until a move changes the order.
const SIBLING_PRIORITY: i64 = 20;

/// The priority the accepted move targets — the highest a rule may evaluate at (`RulePriority`
/// range 1..50000, `smithy_query(query="operation",operation="CreateRule")`) — which no rule
/// holds, and which puts the moved rule BELOW its sibling in evaluation order.
const FREE_PRIORITY: i64 = 50_000;

/// The code Elastic Load Balancing refuses a priority another rule holds under, and the status
/// that refusal carries (`PriorityInUseException`, awsQueryError code `PriorityInUse`, HTTP
/// 400).
const PRIORITY_IN_USE: &str = "PriorityInUse";
const REFUSED_STATUS: u16 = 400;

/// A path NO rule of the listener matches, which its default action answers — the status and
/// body the template declares for it.
const UNMATCHED_PATH: &str = "/elsewhere";
const DEFAULT_STATUS: u16 = 404;
const DEFAULT_BODY: &str = "no rule matched";

/// The exchange ADDRESSED by the published name instead of dialled: a request to this emulator's
/// own endpoint, carrying no credential and stating the published address as its host — the
/// position a client that routes every URL it is handed through the endpoint it already talks to
/// is in. The DIALLED half is the sibling suite's `exchange`.
fn addressed(emulator: &Started, published: &str, path: &str) -> (u16, String) {
    emulator.unsigned(published, "GET", path, &[], Vec::new())
}

/// Assert BOTH ends of the published address answer `expected` at `path`, having looked again
/// until the dialled end does — which is the one wait this suite makes.
fn assert_both_ends(
    emulator: &Started,
    case: &str,
    published: &str,
    path: &str,
    expected: (u16, &str),
) {
    let expected = (expected.0, expected.1.to_string());
    let client = dialling_client(case, published);
    let started = Instant::now();
    loop {
        let answered = exchange(&client, published, path);
        if answered == expected {
            break;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: expected the dialled address {published} to answer {expected:?} at \
             {path:?}, and the last answer was {answered:?}"
        );
        std::thread::sleep(LOOK);
    }
    assert_eq!(
        addressed(emulator, published, path),
        expected,
        "case {case:?}: expected the published address, stated as the host of a request to this \
         emulator's own endpoint, to answer {path:?} with what dialling it answers"
    );
}

/// Move one rule to `priority` through Elastic Load Balancing's own wire, answered with the
/// status and the body.
fn set_priority(emulator: &Started, rule_arn: &str, priority: i64) -> (u16, String) {
    emulator.form_call(
        "elasticloadbalancing",
        "2015-12-01",
        "SetRulePriorities",
        &[
            ("RulePriorities.member.1.RuleArn", rule_arn),
            ("RulePriorities.member.1.Priority", &priority.to_string()),
        ],
    )
}

/// The `Priority` one rule reports, read by the ARN the stack published — one rule per read, so
/// no value can be taken from a neighbouring rule's description.
fn reported_priority(emulator: &Started, case: &str, rule_arn: &str) -> String {
    let (code, body) = emulator.form_call(
        "elasticloadbalancing",
        "2015-12-01",
        "DescribeRules",
        &[("RuleArns.member.1", rule_arn)],
    );
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from DescribeRules on {rule_arn}, got {code} with {body}"
    );
    opt_element(&body, "Priority").unwrap_or_default()
}

/// RULE: a priority another rule of the listener holds is refused with nothing moved; a free one
/// is applied and decides which rule answers the shared path; and both ends of the published
/// address answer out of the rules in force.
#[test]
fn a_deployed_listeners_priorities_are_one_namespace_and_both_ends_answer_from_them() {
    let emulator = Started::start();
    let case = "the estate a stack deployed";
    let (code, body) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", STACK),
            (
                "TemplateBody",
                &template(CREATED_PRIORITY, CREATED_BODY, SIBLING_PRIORITY),
            ),
        ],
    );
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from CreateStack, got {code} with {body}"
    );
    let described = settled(&emulator, case, STACK);
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: the create must complete; its reasons were {:?}; the emulator's log:\n{}",
        reasons(&emulator, STACK),
        emulator.log()
    );
    let published = outputs_of(&described)
        .get("AlbDns")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no AlbDns"));
    let moved_arn = outputs_of(&described)
        .get("MovedRuleArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no MovedRuleArn"));
    let sibling_arn = outputs_of(&described)
        .get("SiblingRuleArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no SiblingRuleArn"));

    // The rule the listener evaluates FIRST at the shared path renders the body both ends answer
    // with, and a path no rule is written for is the listener's own default action.
    assert_both_ends(&emulator, case, &published, PATH, (200, CREATED_BODY));
    assert_both_ends(
        &emulator,
        case,
        &published,
        UNMATCHED_PATH,
        (DEFAULT_STATUS, DEFAULT_BODY),
    );

    // The priority the sibling holds is refused, under the code a client branches on, and
    // nothing moves — so the address goes on answering exactly what it answered.
    let case = "the move onto the priority the sibling holds";
    let (code, refused) = set_priority(&emulator, &moved_arn, SIBLING_PRIORITY);
    assert_eq!(
        code, REFUSED_STATUS,
        "case {case:?}: expected {REFUSED_STATUS} from SetRulePriorities, got {code} with \
         {refused}"
    );
    assert_eq!(
        elements(&refused, "Code"),
        vec![PRIORITY_IN_USE.to_string()],
        "case {case:?}: expected the refusal to carry the modelled {PRIORITY_IN_USE} code, got \
         {refused}"
    );
    assert_eq!(
        (
            reported_priority(&emulator, case, &moved_arn),
            reported_priority(&emulator, case, &sibling_arn)
        ),
        (CREATED_PRIORITY.to_string(), SIBLING_PRIORITY.to_string()),
        "case {case:?}: a refused request moves no rule at all"
    );
    assert_both_ends(&emulator, case, &published, PATH, (200, CREATED_BODY));

    // ...while a priority no rule holds is applied, and from the next request on the sibling is
    // the rule the listener evaluates first at the shared path.
    let case = "the move onto a priority no rule holds";
    let (code, applied) = set_priority(&emulator, &moved_arn, FREE_PRIORITY);
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from SetRulePriorities, got {code} with {applied}"
    );
    assert_eq!(
        reported_priority(&emulator, case, &moved_arn),
        FREE_PRIORITY.to_string(),
        "case {case:?}: expected the moved rule to report the priority the call placed it at"
    );
    assert_both_ends(&emulator, case, &published, PATH, (200, SIBLING_BODY));
    assert_both_ends(
        &emulator,
        case,
        &published,
        UNMATCHED_PATH,
        (DEFAULT_STATUS, DEFAULT_BODY),
    );
}
