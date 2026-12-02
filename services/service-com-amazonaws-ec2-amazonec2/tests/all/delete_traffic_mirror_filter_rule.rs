// SPDX-License-Identifier: CC0-1.0

//! `DeleteTrafficMirrorFilterRule`, driven over the wire the service actually speaks
//! (`ec2Query`, through the crate's shared [`super::ec2_query`] harness).
//!
//! The rule under test: a delete named by a resource id reads the REQUEST first, then resolves
//! that id against the store, answers a `DryRun` probe with the outcome the real call would
//! have had without writing anything, and — when it does succeed — takes exactly the named
//! record OUT of the store and reports the id the store held, so that id resolves for no later
//! operation while every sibling record is reported exactly as before. Four consequences, one
//! table each:
//!
//! 1. `TrafficMirrorFilterRuleId` is `@required` but modelled `clientOptional`
//!    (`smithy_query(query="operation",operation="DeleteTrafficMirrorFilterRule")`), so a
//!    request carrying no usable value for it is the missing parameter it is, under a `DryRun`
//!    probe as well as without one, and nothing of the account changes;
//! 2. an id this account holds no rule for is refused
//!    `InvalidTrafficMirrorFilterRuleId.NotFound` whatever the id looks like, because an id
//!    this service never minted names no rule whether or not it reads like one — and the probe
//!    reports that same refusal, since it reports what the real call would have answered;
//! 3. a probe naming a rule the delete WOULD have removed is answered `DryRunOperation` and the
//!    rule is reported exactly as before, however much it carries, so the delete without the
//!    flag is what removes it;
//! 4. the delete reports the id the store held, the rule leaves its direction's set on the
//!    filter, every sibling rule — in that direction and in the other — stays reported in
//!    ascending rule-number order, and the removed id resolves for nothing afterwards.
//!
//! Each row is one input along what the rule generalises over — which parameter is at fault,
//! what shape the unresolvable id has, which direction the rule sat in, what the rule carried,
//! and how many siblings each direction held — so no single row is the specification. The
//! recorded unit this operation was filed from is the plain delete of a rule the filter holds
//! on its own, which is ONE row of the table in
//! [`a_deleted_rule_leaves_its_siblings_and_its_id_stops_resolving`].

use ec2::state::{
    DRY_RUN_OPERATION, DRY_RUN_OPERATION_MESSAGE, DRY_RUN_OPERATION_STATUS,
    INVALID_TRAFFIC_MIRROR_FILTER_RULE_ID_NOT_FOUND, MISSING_PARAMETER, TRAFFIC_DIRECTION_EGRESS,
    TRAFFIC_DIRECTION_INGRESS,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for. A Traffic Mirror filter rule's modelled shape
/// names no Region, so the Region only selects the envelope.
const REGION: &str = "us-west-2";

/// The rule actions the model declares
/// (`crate::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES` is `accept | reject`).
const RULE_ACTIONS: &[&str] = ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES;

/// The destination block every rule here is created with.
const DESTINATION_CIDR: &str = "10.2.0.0/16";

/// The source block every rule here is created with.
const SOURCE_CIDR: &str = "10.1.0.0/16";

/// The element the direction's rule set is written under for a rule that filters traffic INTO
/// the mirrored source (`TrafficMirrorFilter$IngressFilterRules`, as ec2Query spells it).
const INGRESS_SET: &str = "ingressFilterRuleSet";

/// The element the other direction's rule set is written under
/// (`TrafficMirrorFilter$EgressFilterRules`).
const EGRESS_SET: &str = "egressFilterRuleSet";

/// The sentence a request carrying no usable `TrafficMirrorFilterRuleId` is refused with,
/// naming the member as the MODEL declares it. Spelled out here independently of the service,
/// so the suite pins the WIRE text rather than whatever the crate happens to build.
const MISSING_RULE_ID_MESSAGE: &str = "The request must include the TrafficMirrorFilterRuleId \
     parameter. Add the required parameter and retry the request.";

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One call of `action` that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Pin that `action` refused `params` with HTTP `status`, `code` and `message`.
async fn refused(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
    status: u16,
    code: &str,
    message: &str,
) {
    let (answered, body) = invoke(router, action, params).await;
    assert_eq!(
        answered, status,
        "case {case:?}: expected HTTP {status} from {action}, got {answered} with body {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, code,
        "case {case:?}: expected the code {code} from {action}, got {answered_code:?} in {body}"
    );
    let answered_message = error_message(&body);
    assert_eq!(
        answered_message, message,
        "case {case:?}: expected the message {message:?} from {action}, got {answered_message:?}"
    );
}

/// Create one Traffic Mirror filter and answer its id.
async fn created_filter(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateTrafficMirrorFilter", &[]).await;
    element(&body, "trafficMirrorFilterId")
        .unwrap_or_else(|| panic!("case {case:?}: no <trafficMirrorFilterId> in {body}"))
}

/// Create one rule on `filter_id`, in `direction` at `rule_number`, with `extra` beyond the
/// members the create requires, and answer the id it was minted under.
async fn created_rule(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    direction: &str,
    rule_number: i32,
    extra: &[Param],
) -> String {
    let mut params = vec![
        param("TrafficMirrorFilterId", filter_id),
        param("TrafficDirection", direction),
        param("RuleNumber", &rule_number.to_string()),
        param("RuleAction", RULE_ACTIONS[0]),
        param("DestinationCidrBlock", DESTINATION_CIDR),
        param("SourceCidrBlock", SOURCE_CIDR),
    ];
    params.extend_from_slice(extra);
    let body = ok(case, router, "CreateTrafficMirrorFilterRule", &params).await;
    element(&body, "trafficMirrorFilterRuleId")
        .unwrap_or_else(|| panic!("case {case:?}: the created rule must carry an id: {body}"))
}

/// The `(rule id, rule number)` pairs the filter `filter_id` reports in the direction `set`
/// names, in the order the filter reports them.
///
/// A rule lives in its direction's set on the filter that holds it
/// (`TrafficMirrorFilter$IngressFilterRules`/`$EgressFilterRules`), so the filter's own
/// describe is the reader a delete has to be visible through.
async fn reported_rules(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    set: &str,
) -> Vec<(String, String)> {
    let body = ok(
        case,
        router,
        "DescribeTrafficMirrorFilters",
        &[param("TrafficMirrorFilterId.1", filter_id)],
    )
    .await;
    let parsed = document(case, &body);
    let Some(filter) = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "trafficMirrorFilterId").is_some())
    else {
        panic!("case {case:?}: no filter (no <trafficMirrorFilterId>) in {body}");
    };
    set_items(filter, set)
        .into_iter()
        .map(|rule| {
            (
                child_text(rule, "trafficMirrorFilterRuleId").unwrap_or_default(),
                child_text(rule, "ruleNumber").unwrap_or_default(),
            )
        })
        .collect()
}

/// The ids the filter reports in the direction `set` names, in the order it reports them.
async fn reported_rule_ids(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    set: &str,
) -> Vec<String> {
    reported_rules(case, router, filter_id, set)
        .await
        .into_iter()
        .map(|(rule_id, _)| rule_id)
        .collect()
}

/// RULE: `TrafficMirrorFilterRuleId` is required, so a request that carries no usable value for
/// it is refused as the missing parameter it is — before any id is resolved, before the probe
/// is considered, and without touching the account.
///
/// The rows differ along WHICH way the value is missing and whether the request is a probe.
#[tokio::test]
async fn a_delete_naming_no_rule_is_the_missing_parameter_it_is() {
    for (case, params) in [
        ("no TrafficMirrorFilterRuleId field at all", Vec::new()),
        (
            "an empty TrafficMirrorFilterRuleId",
            vec![param("TrafficMirrorFilterRuleId", "")],
        ),
        (
            "no TrafficMirrorFilterRuleId under a DryRun probe",
            vec![param("DryRun", "true")],
        ),
        (
            "an empty TrafficMirrorFilterRuleId under a DryRun probe",
            vec![
                param("TrafficMirrorFilterRuleId", ""),
                param("DryRun", "true"),
            ],
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let filter_id = created_filter(case, &router).await;
        let rule_id = created_rule(
            case,
            &router,
            &filter_id,
            TRAFFIC_DIRECTION_INGRESS,
            100,
            &[],
        )
        .await;

        refused(
            case,
            &router,
            "DeleteTrafficMirrorFilterRule",
            &params,
            400,
            MISSING_PARAMETER,
            MISSING_RULE_ID_MESSAGE,
        )
        .await;

        let reported = reported_rule_ids(case, &router, &filter_id, INGRESS_SET).await;
        assert_eq!(
            reported,
            vec![rule_id.clone()],
            "case {case:?}: the refusal must leave the account's rules alone, got {reported:?}"
        );
    }
}

/// RULE: an id this account holds no rule for names no rule whatever it looks like, so the
/// delete is refused with this resource's own `NotFound` — and a `DryRun` probe answers that
/// refusal too, because the probe reports what the real call would have answered.
///
/// The rows differ along the SHAPE of the unresolvable id: this resource publishes no pattern
/// (`smithy_query(query="shape",shape="TrafficMirrorFilterRuleIdWithResolver")`), so there is
/// no spelling that makes one id malformed rather than unresolvable.
#[tokio::test]
async fn an_unresolvable_rule_id_is_refused_not_found_whatever_it_looks_like() {
    let (router, _engine) = super::ec2_query::emulator();
    // One rule the account really holds, so the refusals below are about the id the request
    // named rather than about an empty store.
    let filter_id = created_filter("a store holding one rule", &router).await;
    let held = created_rule(
        "a store holding one rule",
        &router,
        &filter_id,
        TRAFFIC_DIRECTION_INGRESS,
        100,
        &[],
    )
    .await;

    for unresolvable in [
        // Well-formed for this resource, never minted by this store.
        "tmfr-0123456789abcdef0",
        "tmfr-00000000000000000",
        // The FILTER's prefix: a filter id names no rule.
        "tmf-0123456789abcdef0",
        // The same characters in the other case, which is a different id.
        "TMFR-0123456789abcdef0",
        // Nothing like an id at all.
        "not-an-id",
        "tmfr-",
        // The member publishes no pattern, so a caller may send a value carrying the
        // characters that are SIGNIFICANT in the XML envelope the refusal is written in.
        // The id is echoed into the message, so these rows are what say it is encoded as
        // content rather than able to end an element or open a section of its own: the
        // reader below parses the document and compares the decoded text, so a value
        // written through raw would either fail to parse or come back altered.
        "tmfr-<rule>&'\"",
        "tmfr-]]></Message>",
    ] {
        for probe in [false, true] {
            let case = format!("{unresolvable:?} with DryRun={probe}");
            let mut params = vec![param("TrafficMirrorFilterRuleId", unresolvable)];
            if probe {
                params.push(param("DryRun", "true"));
            }
            refused(
                &case,
                &router,
                "DeleteTrafficMirrorFilterRule",
                &params,
                400,
                INVALID_TRAFFIC_MIRROR_FILTER_RULE_ID_NOT_FOUND,
                &format!("{unresolvable} does not exist"),
            )
            .await;
        }
    }

    let reported = reported_rule_ids("a store holding one rule", &router, &filter_id, INGRESS_SET)
        .await;
    assert_eq!(
        reported,
        vec![held],
        "case {:?}: none of the refusals may touch the rule the account holds, got {reported:?}",
        "a store holding one rule"
    );
}

/// RULE: a `DryRun` probe answers the outcome the real call would have had and writes nothing,
/// so the rule is reported exactly as before and the delete without the flag is what removes
/// it.
///
/// The rows differ along the direction the rule sits in and how much the rule carries, so the
/// probe is read as a probe of the CALL rather than of one rule's contents.
#[tokio::test]
async fn a_dry_run_probe_answers_what_the_delete_would_have_and_writes_nothing() {
    for (case, direction, set, extra) in [
        (
            "a bare ingress rule",
            TRAFFIC_DIRECTION_INGRESS,
            INGRESS_SET,
            Vec::new(),
        ),
        (
            "an ingress rule carrying a description, a protocol and both port ranges",
            TRAFFIC_DIRECTION_INGRESS,
            INGRESS_SET,
            vec![
                param("Description", "mirrored by the probe"),
                param("Protocol", "6"),
                param("DestinationPortRange.FromPort", "80"),
                param("DestinationPortRange.ToPort", "443"),
                param("SourcePortRange.FromPort", "1024"),
                param("SourcePortRange.ToPort", "2048"),
            ],
        ),
        (
            "a bare egress rule",
            TRAFFIC_DIRECTION_EGRESS,
            EGRESS_SET,
            Vec::new(),
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let filter_id = created_filter(case, &router).await;
        let rule_id = created_rule(case, &router, &filter_id, direction, 100, &extra).await;
        let before = reported_rules(case, &router, &filter_id, set).await;

        refused(
            case,
            &router,
            "DeleteTrafficMirrorFilterRule",
            &[
                param("TrafficMirrorFilterRuleId", &rule_id),
                param("DryRun", "true"),
            ],
            DRY_RUN_OPERATION_STATUS,
            DRY_RUN_OPERATION,
            DRY_RUN_OPERATION_MESSAGE,
        )
        .await;

        let after = reported_rules(case, &router, &filter_id, set).await;
        assert_eq!(
            after, before,
            "case {case:?}: the probe must leave the rule exactly as it was, got {after:?}"
        );

        // The same call without the flag is what removes it.
        let body = ok(
            case,
            &router,
            "DeleteTrafficMirrorFilterRule",
            &[param("TrafficMirrorFilterRuleId", &rule_id)],
        )
        .await;
        assert_eq!(
            element(&body, "trafficMirrorFilterRuleId").as_deref(),
            Some(rule_id.as_str()),
            "case {case:?}: the delete must report the id it removed, got {body}"
        );
        let remaining = reported_rules(case, &router, &filter_id, set).await;
        assert!(
            remaining.is_empty(),
            "case {case:?}: {set} must be empty after the delete, got {remaining:?}"
        );
    }
}

/// RULE: a successful delete takes exactly the named rule out of the filter it lived on and
/// reports the id the store held, so the id resolves for no later operation while every other
/// rule of the filter — in that direction and in the other — is reported exactly as before, in
/// ascending rule-number order.
///
/// The rows differ along the direction the deleted rule sat in and how many siblings each
/// direction held. The siblings are created in DESCENDING number order, so the order the
/// filter reports them in is the store's ascending order rather than the order of creation.
#[tokio::test]
async fn a_deleted_rule_leaves_its_siblings_and_its_id_stops_resolving() {
    for (case, direction, set, other_set, siblings, others) in [
        (
            "the only rule the filter holds",
            TRAFFIC_DIRECTION_INGRESS,
            INGRESS_SET,
            EGRESS_SET,
            &[] as &[i32],
            &[] as &[i32],
        ),
        (
            "one ingress rule of three",
            TRAFFIC_DIRECTION_INGRESS,
            INGRESS_SET,
            EGRESS_SET,
            &[300, 200][..],
            &[][..],
        ),
        (
            "an egress rule beside two ingress ones",
            TRAFFIC_DIRECTION_EGRESS,
            EGRESS_SET,
            INGRESS_SET,
            &[][..],
            &[400, 250][..],
        ),
        (
            "one egress rule of two with an ingress one beside",
            TRAFFIC_DIRECTION_EGRESS,
            EGRESS_SET,
            INGRESS_SET,
            &[500][..],
            &[150][..],
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let filter_id = created_filter(case, &router).await;
        let rule_id = created_rule(case, &router, &filter_id, direction, 100, &[]).await;

        let mut kept: Vec<(i32, String)> = Vec::new();
        for number in siblings {
            let sibling =
                created_rule(case, &router, &filter_id, direction, *number, &[]).await;
            kept.push((*number, sibling));
        }
        let mut other_kept: Vec<(i32, String)> = Vec::new();
        let other_direction = if direction == TRAFFIC_DIRECTION_INGRESS {
            TRAFFIC_DIRECTION_EGRESS
        } else {
            TRAFFIC_DIRECTION_INGRESS
        };
        for number in others {
            let sibling =
                created_rule(case, &router, &filter_id, other_direction, *number, &[]).await;
            other_kept.push((*number, sibling));
        }
        kept.sort_by_key(|(number, _)| *number);
        other_kept.sort_by_key(|(number, _)| *number);

        let body = ok(
            case,
            &router,
            "DeleteTrafficMirrorFilterRule",
            &[param("TrafficMirrorFilterRuleId", &rule_id)],
        )
        .await;
        assert_eq!(
            element(&body, "trafficMirrorFilterRuleId").as_deref(),
            Some(rule_id.as_str()),
            "case {case:?}: the delete must report the id the store held, got {body}"
        );

        let expected: Vec<(String, String)> = kept
            .iter()
            .map(|(number, id)| (id.clone(), number.to_string()))
            .collect();
        let remaining = reported_rules(case, &router, &filter_id, set).await;
        assert_eq!(
            remaining, expected,
            "case {case:?}: {set} must carry only the siblings, in ascending rule-number \
             order, got {remaining:?}"
        );

        let expected_other: Vec<(String, String)> = other_kept
            .iter()
            .map(|(number, id)| (id.clone(), number.to_string()))
            .collect();
        let other_remaining = reported_rules(case, &router, &filter_id, other_set).await;
        assert_eq!(
            other_remaining, expected_other,
            "case {case:?}: {other_set} must be untouched by the delete, got {other_remaining:?}"
        );

        // The removed id resolves for nothing afterwards: a repeat of the delete and a
        // modification of it are both this resource's own `NotFound`, so a caller can tell the
        // deletion it performed from one it did not.
        for action in [
            "DeleteTrafficMirrorFilterRule",
            "ModifyTrafficMirrorFilterRule",
        ] {
            refused(
                case,
                &router,
                action,
                &[
                    param("TrafficMirrorFilterRuleId", &rule_id),
                    param("Description", "never stored"),
                ],
                400,
                INVALID_TRAFFIC_MIRROR_FILTER_RULE_ID_NOT_FOUND,
                &format!("{rule_id} does not exist"),
            )
            .await;
        }
    }
}
