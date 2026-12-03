// SPDX-License-Identifier: CC0-1.0

//! What `ModifyTrafficMirrorFilterRule` accepts, what it refuses and what it answers about the
//! rule it changed — driven over the wire the service actually speaks (`ec2Query`, through the
//! crate's shared [`super::ec2_query`] harness).
//!
//! [`super::modify_traffic_mirror_filter_rule`] covers what one modification leaves behind.
//! The rules under test here are the two the modify keeps beside that:
//!
//! 1. a value this call ASSIGNS has to lie inside the space its member publishes — a protocol
//!    number is one byte, a port is one of the port space's, a rule number lies inside the
//!    range that member publishes, and an address range is an address prefix — so a value at
//!    a published bound is committed and one past it is refused with the EC2 code for a
//!    parameter it could not read, in the sentence EC2 words for that class of value, leaving
//!    the stored rule exactly as it was;
//! 2. a rule the modify answered is reported identically by BOTH reads that report a Traffic
//!    Mirror filter rule (`DescribeTrafficMirrorFilterRules` and the direction sets of
//!    `DescribeTrafficMirrorFilters`), and the answer alone leaves the rule's tags out —
//!    "Tags are not returned for ModifyTrafficMirrorFilterRule"
//!    (`ModifyTrafficMirrorFilterRuleResult$TrafficMirrorFilterRule`) — while the rule KEEPS
//!    the tags it was created with.
//!
//! The rows of [`every_published_bound_of_an_assigned_value_is_honoured`] differ along what
//! rule 1 generalises over: which member carries the value, what type it has (a number, one
//! half of a port range, a whole range, an address prefix), which address family it belongs
//! to, and which side of the member's bound it falls on — each bound is driven at its own edge
//! and one step past it, so no single row is the specification.

use std::collections::BTreeMap;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message, tag_specification};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for. A Traffic Mirror filter rule's modelled shape
/// names no Region, so the Region only selects the envelope.
const REGION: &str = "us-west-2";

/// The floor a numbered Traffic Mirror rule set starts at — "the rules are processed in
/// ascending order by rule number" (`ModifyTrafficMirrorFilterRuleRequest$RuleNumber`) — from
/// the crate's one definition of it.
const MIN_RULE_NUMBER: i32 = ec2::state::MIN_TRAFFIC_MIRROR_FILTER_RULE_NUMBER;

/// The ceiling of that same numbered rule set — "Enter a priority between 1 and 32766" — from
/// the crate's one definition of it: the two bounds are what the refusal of a number outside
/// them names ([`rule_number_out_of_range_message`]).
const MAX_RULE_NUMBER: i32 = ec2::state::MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER;

/// The largest IP protocol number: "the protocol, for example TCP, to assign to the Traffic
/// Mirror rule" (`ModifyTrafficMirrorFilterRuleRequest$Protocol`) is an IANA protocol number,
/// which occupies a single byte — from the crate's one definition of that bound.
const MAX_PROTOCOL: i32 = ec2::state::MAX_PROTOCOL_NUMBER;

/// The largest port of the port space, for "the first port in the Traffic Mirror port range"
/// and the last (`TrafficMirrorPortRangeRequest$FromPort`/`$ToPort`) — from the crate's one
/// definition of that bound.
const MAX_PORT: i32 = ec2::state::MAX_PORT;

/// The `ResourceType` a Traffic Mirror filter rule's tags are assigned under, from the crate's
/// one definition of it.
const TAGGABLE_RESOURCE: &str = ec2::state::TRAFFIC_MIRROR_FILTER_RULE_TAGGABLE_RESOURCE;

/// The destination block every rule here is created with.
const DESTINATION_CIDR: &str = "10.2.0.0/16";

/// The source block every rule here is created with.
const SOURCE_CIDR: &str = "10.1.0.0/16";

/// The number every rule here is created at.
const RULE_NUMBER: i32 = 100;

/// What a row expects of its modification.
enum Outcome {
    /// The modification is COMMITTED, and the rule then reports these members: `None` for one
    /// that must be absent, keyed by the `xmlName` the member is reported under
    /// (`smithy_query(query="shape",shape="TrafficMirrorFilterRule")`).
    Committed(Vec<(&'static str, Option<String>)>),
    /// The modification is REFUSED with this EC2 code, and its message names each of these —
    /// what EC2's sentence for that class of value names: the member the value was assigned
    /// to and the value itself, or, where the sentence names neither, the whole sentence.
    Refused(&'static str, Vec<String>),
}

/// One row of the bounds table: what the modify request carries beyond the rule's id, and what
/// the call must then do.
struct BoundCase {
    case: &'static str,
    assigned: Vec<Param>,
    outcome: Outcome,
}

/// The sentence EC2 words a value that is no IP protocol with, built from the value the
/// request assigned — the whole message rather than a fragment of it, because a protocol is a
/// number and the member it was assigned to is not what the sentence names.
fn unknown_protocol_message(protocol: i32) -> String {
    format!("Invalid value '{protocol}' for IP protocol. Unknown protocol.")
}

/// The sentence EC2 words a rule number outside the range a numbered Traffic Mirror rule set
/// publishes with — the whole message rather than a fragment of it, because this class names
/// the member and the range it publishes beside the number the REQUEST sent. Built from the
/// crate's own bounds and that number, the same way [`super::wire_accepted_value_refusals`]
/// pins it for both calls that write a rule number (`state::rule_number_out_of_range_message`).
fn rule_number_out_of_range_message(number: i32) -> String {
    format!(
        "Value ({number}) for parameter ruleNumber is invalid. Rulenumber must be in range \
         {MIN_RULE_NUMBER}..{MAX_RULE_NUMBER}"
    )
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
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

/// One Traffic Mirror filter, and the id it was minted with.
async fn created_filter(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateTrafficMirrorFilter", &[]).await;
    super::ec2_query::element(&body, "trafficMirrorFilterId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the filter's id: {body}"))
}

/// Create one filter and one ingress rule on it, with `extra` beyond the members the create
/// requires, and answer `(filter id, rule id)`.
async fn created_rule(
    case: &str,
    router: &MultiServiceRouter,
    extra: Vec<Param>,
) -> (String, String) {
    let filter_id = created_filter(case, router).await;
    let mut params = vec![
        param("TrafficMirrorFilterId", &filter_id),
        param("TrafficDirection", ec2::state::TRAFFIC_DIRECTION_INGRESS),
        param("RuleNumber", &RULE_NUMBER.to_string()),
        param("RuleAction", ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES[0]),
        param("DestinationCidrBlock", DESTINATION_CIDR),
        param("SourceCidrBlock", SOURCE_CIDR),
    ];
    params.extend(extra);
    let body = ok(case, router, "CreateTrafficMirrorFilterRule", &params).await;
    let rule_id = rule_members(case, &body, None)
        .get("trafficMirrorFilterRuleId")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the created rule must carry an id: {body}"));
    (filter_id, rule_id)
}

/// The members of one reported Traffic Mirror filter rule, keyed by the `xmlName` each is
/// reported under: a scalar member as its text, a port range as `<from>-<to>`, and the tag set
/// as `<key>=<value>` entries joined by `,` — so two reports of one rule compare as a whole.
///
/// `rule_id` selects WHICH rule, for a body that carries more than one (a describe's set); a
/// body that carries exactly one (a create's or a modify's answer) is read with `None`.
fn rule_members(case: &str, body: &str, rule_id: Option<&str>) -> BTreeMap<String, String> {
    let document = document(case, body);
    let rule = document
        .descendants()
        .filter(|node| node.is_element() && child(*node, "trafficMirrorFilterRuleId").is_some())
        .find(|node| {
            rule_id.is_none_or(|wanted| {
                child_text(*node, "trafficMirrorFilterRuleId").as_deref() == Some(wanted)
            })
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no Traffic Mirror filter rule {rule_id:?} in {body}")
        });

    let mut members = BTreeMap::new();
    for member in rule.children().filter(roxmltree::Node::is_element) {
        let name = member.tag_name().name().to_string();
        let value = match name.as_str() {
            // A SET, so its entries are compared as one: sorted here, and sorted by the
            // caller that states what the rule's tags must be, so neither comparison is
            // about the order a response happens to list them in.
            "tagSet" => {
                let mut tags: Vec<String> = set_items(rule, "tagSet")
                    .into_iter()
                    .map(|item| {
                        format!(
                            "{key}={value}",
                            key = child_text(item, "key").unwrap_or_default(),
                            value = child_text(item, "value").unwrap_or_default(),
                        )
                    })
                    .collect();
                tags.sort();
                tags.join(",")
            }
            "destinationPortRange" | "sourcePortRange" => format!(
                "{from}-{to}",
                from = child_text(member, "fromPort").unwrap_or_default(),
                to = child_text(member, "toPort").unwrap_or_default(),
            ),
            _ => member.text().unwrap_or_default().to_string(),
        };
        members.insert(name, value);
    }
    members
}

/// The rule `rule_id` as `DescribeTrafficMirrorFilterRules` reports it.
async fn described_through_the_rules_read(
    case: &str,
    router: &MultiServiceRouter,
    rule_id: &str,
) -> BTreeMap<String, String> {
    let body = ok(
        case,
        router,
        "DescribeTrafficMirrorFilterRules",
        &[param("TrafficMirrorFilterRuleId.1", rule_id)],
    )
    .await;
    rule_members(case, &body, Some(rule_id))
}

/// The rule `rule_id` as the direction sets of `DescribeTrafficMirrorFilters` report it.
async fn described_through_the_filters_read(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    rule_id: &str,
) -> BTreeMap<String, String> {
    let body = ok(
        case,
        router,
        "DescribeTrafficMirrorFilters",
        &[param("TrafficMirrorFilterId.1", filter_id)],
    )
    .await;
    rule_members(case, &body, Some(rule_id))
}

/// The rule `rule_id` as BOTH reads report it, which has to be the one rule: the reads project
/// the SAME stored record, so a difference between them is a difference the store cannot hold.
async fn stored_rule(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    rule_id: &str,
) -> BTreeMap<String, String> {
    let through_rules = described_through_the_rules_read(case, router, rule_id).await;
    let through_filters =
        described_through_the_filters_read(case, router, filter_id, rule_id).await;
    assert_eq!(
        through_rules, through_filters,
        "case {case:?}: both reads report one stored rule, expected \
         {through_rules:?}, got {through_filters:?}"
    );
    through_rules
}

/// RULE 1: a value the modify ASSIGNS has to lie inside the space its member publishes, so a
/// value at a published bound is committed and one past it is refused with the EC2 code for a
/// parameter the service could not read — in the sentence EC2 words for that class of value —
/// with the stored rule left exactly as it was.
#[tokio::test]
async fn every_published_bound_of_an_assigned_value_is_honoured() {
    let port_space = format!("0-{MAX_PORT}");
    let cases = vec![
        BoundCase {
            case: "a rule number at the floor of a numbered rule set",
            assigned: vec![param("RuleNumber", &MIN_RULE_NUMBER.to_string())],
            outcome: Outcome::Committed(vec![(
                "ruleNumber",
                Some(MIN_RULE_NUMBER.to_string()),
            )]),
        },
        BoundCase {
            case: "a rule number one below that floor",
            assigned: vec![param("RuleNumber", &(MIN_RULE_NUMBER - 1).to_string())],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![rule_number_out_of_range_message(MIN_RULE_NUMBER - 1)],
            ),
        },
        BoundCase {
            case: "a negative rule number",
            assigned: vec![param("RuleNumber", "-5")],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![rule_number_out_of_range_message(-5)],
            ),
        },
        BoundCase {
            case: "a rule number at the ceiling of that set",
            assigned: vec![param("RuleNumber", &MAX_RULE_NUMBER.to_string())],
            outcome: Outcome::Committed(vec![(
                "ruleNumber",
                Some(MAX_RULE_NUMBER.to_string()),
            )]),
        },
        BoundCase {
            case: "a rule number one past the ceiling of the set",
            assigned: vec![param("RuleNumber", &(MAX_RULE_NUMBER + 1).to_string())],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![rule_number_out_of_range_message(MAX_RULE_NUMBER + 1)],
            ),
        },
        BoundCase {
            case: "a protocol at the bottom of the protocol space",
            assigned: vec![param("Protocol", "0")],
            outcome: Outcome::Committed(vec![("protocol", Some("0".to_string()))]),
        },
        BoundCase {
            case: "a protocol at the top of the protocol space",
            assigned: vec![param("Protocol", &MAX_PROTOCOL.to_string())],
            outcome: Outcome::Committed(vec![("protocol", Some(MAX_PROTOCOL.to_string()))]),
        },
        BoundCase {
            case: "a protocol one past the top of the protocol space",
            assigned: vec![param("Protocol", &(MAX_PROTOCOL + 1).to_string())],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![unknown_protocol_message(MAX_PROTOCOL + 1)],
            ),
        },
        BoundCase {
            case: "a negative protocol",
            assigned: vec![param("Protocol", "-1")],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![unknown_protocol_message(-1)],
            ),
        },
        BoundCase {
            case: "a port range spanning the whole port space",
            assigned: vec![
                param("DestinationPortRange.FromPort", "0"),
                param("DestinationPortRange.ToPort", &MAX_PORT.to_string()),
            ],
            outcome: Outcome::Committed(vec![(
                "destinationPortRange",
                Some(port_space.clone()),
            )]),
        },
        BoundCase {
            case: "a port one past the top of the port space",
            assigned: vec![
                param("SourcePortRange.FromPort", "0"),
                param("SourcePortRange.ToPort", &(MAX_PORT + 1).to_string()),
            ],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![
                    "sourcePortRange.toPort".to_string(),
                    (MAX_PORT + 1).to_string(),
                ],
            ),
        },
        BoundCase {
            case: "a port range whose first port is above its last",
            assigned: vec![
                param("DestinationPortRange.FromPort", "200"),
                param("DestinationPortRange.ToPort", "100"),
            ],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec![
                    "destinationPortRange".to_string(),
                    "200".to_string(),
                    "100".to_string(),
                ],
            ),
        },
        BoundCase {
            case: "half a port range",
            assigned: vec![param("SourcePortRange.FromPort", "80")],
            outcome: Outcome::Refused(
                ec2::state::MISSING_PARAMETER,
                vec!["sourcePortRange.toPort".to_string()],
            ),
        },
        BoundCase {
            case: "a destination block that is no address prefix at all",
            assigned: vec![param("DestinationCidrBlock", "not-a-cidr")],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec!["destinationCidrBlock".to_string(), "not-a-cidr".to_string()],
            ),
        },
        BoundCase {
            case: "a source block whose prefix length is past the address space",
            assigned: vec![param("SourceCidrBlock", "10.1.0.0/33")],
            outcome: Outcome::Refused(
                ec2::state::INVALID_PARAMETER_VALUE,
                vec!["sourceCidrBlock".to_string(), "10.1.0.0/33".to_string()],
            ),
        },
        BoundCase {
            case: "both blocks moved to the other address family",
            assigned: vec![
                param("DestinationCidrBlock", "2001:db8:2::/64"),
                param("SourceCidrBlock", "2001:db8:1::/64"),
            ],
            outcome: Outcome::Committed(vec![
                (
                    "destinationCidrBlock",
                    Some("2001:db8:2::/64".to_string()),
                ),
                ("sourceCidrBlock", Some("2001:db8:1::/64".to_string())),
            ]),
        },
    ];

    for BoundCase {
        case,
        assigned,
        outcome,
    } in cases
    {
        let (router, _engine) = super::ec2_query::emulator();
        let (filter_id, rule_id) = created_rule(case, &router, Vec::new()).await;
        let before = stored_rule(case, &router, &filter_id, &rule_id).await;

        let mut params = vec![param("TrafficMirrorFilterRuleId", &rule_id)];
        params.extend(assigned);
        let (status, body) = invoke(&router, "ModifyTrafficMirrorFilterRule", &params).await;

        match outcome {
            Outcome::Committed(expected) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a value inside its member's space is committed, got \
                     HTTP {status} with body {body}"
                );
                let mut answered = rule_members(case, &body, Some(&rule_id));
                let mut stored = stored_rule(case, &router, &filter_id, &rule_id).await;
                // The tag set is the ONE member the answer and the reads are allowed to
                // disagree about — "Tags are not returned for ModifyTrafficMirrorFilterRule"
                // (`ModifyTrafficMirrorFilterRuleResult$TrafficMirrorFilterRule`) — and that
                // is what [`the_answer_omits_the_tags_the_rule_keeps`] is about.
                answered.remove("tagSet");
                stored.remove("tagSet");
                assert_eq!(
                    answered, stored,
                    "case {case:?}: the answer is what every later read reports, expected \
                     {stored:?}, got {answered:?}"
                );
                for (member, value) in expected {
                    assert_eq!(
                        stored.get(member).cloned(),
                        value,
                        "case {case:?}: expected {member} to be {value:?}, got {stored:?}"
                    );
                }
            }
            Outcome::Refused(code, named) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a value past its member's bound is refused with HTTP 400, \
                     got {status} with body {body}"
                );
                let answered_code = error_code(&body);
                assert_eq!(
                    answered_code, code,
                    "case {case:?}: expected the code {code}, got {answered_code:?} in {body}"
                );
                let message = error_message(&body);
                for needle in &named {
                    assert!(
                        message.contains(needle.as_str()),
                        "case {case:?}: the refusal must name {needle:?}, got {message:?}"
                    );
                }
                let after = stored_rule(case, &router, &filter_id, &rule_id).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused modification writes nothing, expected \
                     {before:?}, got {after:?}"
                );
            }
        }
    }
}

/// RULE 2: "Tags are not returned for ModifyTrafficMirrorFilterRule"
/// (`ModifyTrafficMirrorFilterRuleResult$TrafficMirrorFilterRule`) — the ANSWER leaves the tag
/// set out, while the rule keeps every tag it was created with, so both reads still report
/// them after the modification.
#[tokio::test]
async fn the_answer_omits_the_tags_the_rule_keeps() {
    for (case, tags) in [
        ("one tag", &[("Name", "probe")][..]),
        (
            "two tags, one of them empty-valued",
            &[("Name", "probe"), ("Stage", "")][..],
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let (filter_id, rule_id) =
            created_rule(case, &router, tag_specification(TAGGABLE_RESOURCE, tags)).await;

        let before = stored_rule(case, &router, &filter_id, &rule_id).await;
        let expected_tags = {
            let mut expected: Vec<String> = tags
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            expected.sort();
            expected.join(",")
        };
        assert_eq!(
            before.get("tagSet").cloned(),
            Some(expected_tags.clone()),
            "case {case:?}: the created rule must carry its tags, got {before:?}"
        );

        let body = ok(
            case,
            &router,
            "ModifyTrafficMirrorFilterRule",
            &[
                param("TrafficMirrorFilterRuleId", &rule_id),
                param("Description", "probe accept rule"),
            ],
        )
        .await;
        let answered = rule_members(case, &body, Some(&rule_id));
        assert_eq!(
            answered.get("tagSet"),
            None,
            "case {case:?}: the answer must report no tag set, got {answered:?}"
        );
        assert_eq!(
            answered.get("description").cloned(),
            Some("probe accept rule".to_string()),
            "case {case:?}: the answer must carry the description it assigned, got {answered:?}"
        );

        let after = stored_rule(case, &router, &filter_id, &rule_id).await;
        assert_eq!(
            after.get("tagSet").cloned(),
            Some(expected_tags),
            "case {case:?}: the rule must keep the tags it was created with, got {after:?}"
        );
        assert_eq!(
            after.get("description").cloned(),
            Some("probe accept rule".to_string()),
            "case {case:?}: the description the modify assigned must be stored, got {after:?}"
        );
    }
}
