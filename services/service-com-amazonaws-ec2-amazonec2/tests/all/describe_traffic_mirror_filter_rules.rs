// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DescribeTrafficMirrorFilterRules`, driven over the wire the service
//! actually speaks — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: this read reports the Traffic Mirror filter rules the account's stored
//! filters hold, each projected from the ONE stored record, narrowed by the ids and the EC2
//! filters the request names, paged in rule-id order — and an id it is given that resolves to
//! nothing is refused rather than answered as an absent row.
//!
//! The rows differ along what that generalises over: which member a rule carries, which
//! direction's set holds it, how many filters the rules are spread over, which documented EC2
//! filter narrows the answer, which id is unresolvable and how (never minted, deleted, another
//! resource's), and how large a page the walk asks for.

use std::collections::BTreeMap;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, filters, indexed, tag_specification};
use super::wire::{document, set_items};

/// The Region every call here is signed for. A Traffic Mirror filter rule's modelled shape
/// names no Region, so the Region only selects the envelope.
const REGION: &str = "us-west-2";

/// The `ResourceType` a Traffic Mirror filter rule's tags are assigned under, from the crate's
/// one definition of it.
const TAGGABLE_RESOURCE: &str = ec2::state::TRAFFIC_MIRROR_FILTER_RULE_TAGGABLE_RESOURCE;

/// The set member a described rule is reported inside: the `xmlName` of
/// `DescribeTrafficMirrorFilterRulesResult$TrafficMirrorFilterRules`
/// (`smithy_query(query="operation",operation="DescribeTrafficMirrorFilterRules")`).
const RULE_SET: &str = "trafficMirrorFilterRuleSet";

/// The documented EC2 filter names this read answers, from
/// `DescribeTrafficMirrorFilterRulesRequest$Filters`
/// (`smithy_query(query="doc",shape="DescribeTrafficMirrorFilterRulesRequest",member="Filters")`):
/// `traffic-mirror-filter-rule-id`, `traffic-mirror-filter-id`, `rule-number`, `rule-action`,
/// `traffic-direction`, `protocol`, `source-cidr-block`, `destination-cidr-block` and
/// `description`.
const DOCUMENTED_FILTERS: &[&str] = &[
    "description",
    "destination-cidr-block",
    "protocol",
    "rule-action",
    "rule-number",
    "source-cidr-block",
    "traffic-direction",
    "traffic-mirror-filter-id",
    "traffic-mirror-filter-rule-id",
];

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One reported rule: its id, and its scalar members keyed by the `xmlName` each is reported
/// under.
type ReportedRule = (String, BTreeMap<String, String>);

/// One rule the store was seeded with: its id, the filter that holds it, and the spec its
/// create was driven from.
type SeededRule = (String, String, RuleSpec);

/// One row of the narrowing table: the case, the request parameters, and the ids expected.
type NarrowingRow = (String, Vec<(String, String)>, Vec<String>);

/// One row of the unresolvable-id table: the case, and the id the request names.
type IdRow = (String, String);

/// One row of the EC2-filter table: the filter name, the value it carries, and the ids
/// expected.
type FilterRow<'a> = (&'a str, &'a str, Vec<String>);

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One call of `action` that has to succeed, and the body it answered.
async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One Traffic Mirror filter, and the id it was minted with.
async fn created_filter(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateTrafficMirrorFilter", &[]).await;
    element(&body, "trafficMirrorFilterId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the filter's id: {body}"))
}

/// The rule one row of a table asks for, as the create's own members spell it.
#[derive(Clone, Debug)]
struct RuleSpec {
    traffic_direction: &'static str,
    rule_number: i32,
    rule_action: &'static str,
    protocol: Option<i32>,
    description: Option<&'static str>,
    destination_cidr_block: &'static str,
    source_cidr_block: &'static str,
}

impl RuleSpec {
    /// A rule carrying only what `CreateTrafficMirrorFilterRule` requires.
    fn new(
        traffic_direction: &'static str,
        rule_number: i32,
        rule_action: &'static str,
        destination_cidr_block: &'static str,
        source_cidr_block: &'static str,
    ) -> Self {
        Self {
            traffic_direction,
            rule_number,
            rule_action,
            protocol: None,
            description: None,
            destination_cidr_block,
            source_cidr_block,
        }
    }

    fn with_protocol(mut self, protocol: i32) -> Self {
        self.protocol = Some(protocol);
        self
    }

    fn with_description(mut self, description: &'static str) -> Self {
        self.description = Some(description);
        self
    }

    /// The form fields the create carries for this rule on `filter_id`.
    fn params(&self, filter_id: &str) -> Vec<(String, String)> {
        let mut params = vec![
            p("TrafficMirrorFilterId", filter_id),
            p("TrafficDirection", self.traffic_direction),
            p("RuleNumber", self.rule_number.to_string()),
            p("RuleAction", self.rule_action),
            p("DestinationCidrBlock", self.destination_cidr_block),
            p("SourceCidrBlock", self.source_cidr_block),
        ];
        if let Some(protocol) = self.protocol {
            params.push(p("Protocol", protocol.to_string()));
        }
        if let Some(description) = self.description {
            params.push(p("Description", description));
        }
        params
    }

    /// The members this rule has to read back with, keyed by the `xmlName` the wire reports
    /// each one under (`smithy_query(query="shape",shape="TrafficMirrorFilterRule")`).
    fn expected_members(&self, filter_id: &str) -> BTreeMap<String, String> {
        let mut expected = BTreeMap::new();
        expected.insert("trafficMirrorFilterId".to_string(), filter_id.to_string());
        expected.insert(
            "trafficDirection".to_string(),
            self.traffic_direction.to_string(),
        );
        expected.insert("ruleNumber".to_string(), self.rule_number.to_string());
        expected.insert("ruleAction".to_string(), self.rule_action.to_string());
        expected.insert(
            "destinationCidrBlock".to_string(),
            self.destination_cidr_block.to_string(),
        );
        expected.insert(
            "sourceCidrBlock".to_string(),
            self.source_cidr_block.to_string(),
        );
        if let Some(protocol) = self.protocol {
            expected.insert("protocol".to_string(), protocol.to_string());
        }
        if let Some(description) = self.description {
            expected.insert("description".to_string(), description.to_string());
        }
        expected
    }
}

/// One rule of `spec` on `filter_id`, and the id the create minted for it.
async fn created_rule(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    spec: &RuleSpec,
) -> String {
    let body = ok(
        case,
        router,
        "CreateTrafficMirrorFilterRule",
        &spec.params(filter_id),
    )
    .await;
    element(&body, "trafficMirrorFilterRuleId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the rule's id: {body}"))
}

/// Every rule `body` reports, as `(ruleId, members)` pairs in the order they were reported —
/// each rule's own scalar members, read through the XML parser so a nested shape's member is
/// never taken for the rule's.
fn reported_rules(case: &str, body: &str) -> Vec<ReportedRule> {
    let parsed = document(case, body);
    set_items(parsed.root_element(), RULE_SET)
        .into_iter()
        .map(|item| {
            let members: BTreeMap<String, String> = item
                .children()
                .filter(|node| node.is_element())
                .filter_map(|node| {
                    node.text()
                        .map(|text| (node.tag_name().name().to_string(), text.to_string()))
                })
                .collect();
            let rule_id = members
                .get("trafficMirrorFilterRuleId")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: a reported rule must carry its id: {body}"));
            (rule_id, members)
        })
        .collect()
}

/// The ids of every rule `body` reports, in the order they were reported.
fn reported_ids(case: &str, body: &str) -> Vec<String> {
    reported_rules(case, body)
        .into_iter()
        .map(|(rule_id, _)| rule_id)
        .collect()
}

/// The ids `DescribeTrafficMirrorFilterRules` reports for `params`, which has to succeed.
async fn described_ids(
    case: &str,
    router: &MultiServiceRouter,
    params: &[(String, String)],
) -> Vec<String> {
    let body = ok(case, router, "DescribeTrafficMirrorFilterRules", params).await;
    reported_ids(case, &body)
}

/// The two-filter store every narrowing row reads: `(filter ids, rule ids, specs)`, each rule
/// paired with the filter it lives on.
///
/// The rules differ along direction, number, action, protocol, description and both address
/// ranges, so a reader that reported one rule's members for another, or a fixed value, fails.
async fn seeded(case: &str, router: &MultiServiceRouter) -> (Vec<String>, Vec<SeededRule>) {
    let spread: [(usize, RuleSpec); 4] = [
        (
            0,
            RuleSpec::new("ingress", 100, "accept", "10.2.0.0/16", "10.1.0.0/16")
                .with_protocol(6)
                .with_description("the first ingress rule"),
        ),
        (
            0,
            RuleSpec::new("egress", 200, "reject", "10.4.0.0/16", "10.3.0.0/16")
                .with_protocol(17),
        ),
        (
            0,
            RuleSpec::new("ingress", 300, "reject", "10.6.0.0/16", "10.5.0.0/16"),
        ),
        (
            1,
            RuleSpec::new("egress", 100, "accept", "10.8.0.0/16", "10.7.0.0/16")
                .with_protocol(1)
                .with_description("the other filter's rule"),
        ),
    ];
    let mut filter_ids = Vec::new();
    for _ in 0..2 {
        filter_ids.push(created_filter(case, router).await);
    }
    let mut rules = Vec::new();
    for (filter, spec) in spread {
        let filter_id = filter_ids[filter].clone();
        let rule_id = created_rule(case, router, &filter_id, &spec).await;
        rules.push((rule_id, filter_id, spec));
    }
    (filter_ids, rules)
}

/// Every rule the account holds is reported, with the members its create wrote — whichever
/// filter holds it and whichever direction's set it lives in.
#[tokio::test]
async fn every_stored_rule_is_reported_with_the_members_it_was_created_with() {
    let case = "the whole store";
    let router = emulator();
    let (_, rules) = seeded(case, &router).await;

    let body = ok(case, &router, "DescribeTrafficMirrorFilterRules", &[]).await;
    let reported = reported_rules(case, &body);
    let reported_ids: Vec<String> = reported.iter().map(|(id, _)| id.clone()).collect();
    let mut expected_ids: Vec<String> = rules.iter().map(|(id, _, _)| id.clone()).collect();
    expected_ids.sort();
    assert_eq!(
        reported_ids, expected_ids,
        "case {case:?}: expected every stored rule in id order, got {reported_ids:?} in {body}"
    );

    for (rule_id, filter_id, spec) in &rules {
        let members = reported
            .iter()
            .find(|(id, _)| id == rule_id)
            .map(|(_, members)| members.clone())
            .unwrap_or_else(|| panic!("case {case:?}: {rule_id} must be reported: {body}"));
        for (member, value) in spec.expected_members(filter_id) {
            let actual = members.get(&member);
            assert_eq!(
                actual,
                Some(&value),
                "case {case:?}: expected {rule_id}'s {member} to be {value:?}, got {actual:?} \
                 in {body}"
            );
        }
        // A member the create never named is reported by nobody: a rule created without a
        // description must not read back with one.
        if spec.description.is_none() {
            let described = members.get("description");
            assert_eq!(
                described, None,
                "case {case:?}: {rule_id} carries no description, got {described:?} in {body}"
            );
        }
    }
}

/// The ids the request names narrow the answer, and so does the filter id: each narrowing
/// selects exactly the rules it names, and the two together intersect.
#[tokio::test]
async fn the_ids_a_request_names_narrow_the_answer() {
    let case = "the narrowings";
    let router = emulator();
    let (filter_ids, rules) = seeded(case, &router).await;

    // Rows: no narrowing, each filter on its own, one rule id, a pair of rule ids spanning
    // both filters, and a rule id together with the filter that holds it and with the one
    // that does not.
    let all: Vec<String> = {
        let mut ids: Vec<String> = rules.iter().map(|(id, _, _)| id.clone()).collect();
        ids.sort();
        ids
    };
    let on_filter = |filter_id: &str| -> Vec<String> {
        let mut ids: Vec<String> = rules
            .iter()
            .filter(|(_, held_by, _)| held_by == filter_id)
            .map(|(id, _, _)| id.clone())
            .collect();
        ids.sort();
        ids
    };
    let first_rule = rules[0].0.clone();
    let other_rule = rules[3].0.clone();
    let rows: Vec<NarrowingRow> = vec![
        ("no narrowing at all".to_string(), Vec::new(), all.clone()),
        (
            format!("the rules of {}", filter_ids[0]),
            vec![p("TrafficMirrorFilterId", filter_ids[0].clone())],
            on_filter(&filter_ids[0]),
        ),
        (
            format!("the rules of {}", filter_ids[1]),
            vec![p("TrafficMirrorFilterId", filter_ids[1].clone())],
            on_filter(&filter_ids[1]),
        ),
        (
            format!("one rule id, {first_rule}"),
            indexed("TrafficMirrorFilterRuleId", &[first_rule.as_str()]),
            vec![first_rule.clone()],
        ),
        (
            "two rule ids across both filters".to_string(),
            indexed(
                "TrafficMirrorFilterRuleId",
                &[other_rule.as_str(), first_rule.as_str()],
            ),
            {
                let mut ids = vec![first_rule.clone(), other_rule.clone()];
                ids.sort();
                ids
            },
        ),
        (
            "a rule id and the filter that holds it".to_string(),
            [
                indexed("TrafficMirrorFilterRuleId", &[first_rule.as_str()]),
                vec![p("TrafficMirrorFilterId", filter_ids[0].clone())],
            ]
            .concat(),
            vec![first_rule.clone()],
        ),
        (
            "a rule id and the filter that does not hold it".to_string(),
            [
                indexed("TrafficMirrorFilterRuleId", &[first_rule.as_str()]),
                vec![p("TrafficMirrorFilterId", filter_ids[1].clone())],
            ]
            .concat(),
            Vec::new(),
        ),
    ];

    for (row, params, expected) in rows {
        let reported = described_ids(&row, &router, &params).await;
        assert_eq!(
            reported, expected,
            "case {row:?}: expected {expected:?}, got {reported:?}"
        );
    }
}

/// Each documented EC2 filter selects the rules whose member matches its value, and nothing
/// when no stored rule carries that value.
#[tokio::test]
async fn each_documented_filter_selects_on_its_own_member() {
    let case = "the documented filters";
    let router = emulator();
    let (filter_ids, rules) = seeded(case, &router).await;
    let rule_id = |index: usize| rules[index].0.clone();

    // One row per documented filter name, each with a value one rule carries and a value no
    // rule carries — including `rule-number`, which two rules of different filters share.
    let rows: Vec<FilterRow<'_>> = vec![
        (
            "description",
            "the first ingress rule",
            vec![rule_id(0)],
        ),
        ("description", "no rule says this", Vec::new()),
        (
            "destination-cidr-block",
            "10.4.0.0/16",
            vec![rule_id(1)],
        ),
        ("destination-cidr-block", "192.168.0.0/24", Vec::new()),
        ("protocol", "6", vec![rule_id(0)]),
        ("protocol", "47", Vec::new()),
        ("rule-action", "accept", {
            let mut ids = vec![rule_id(0), rule_id(3)];
            ids.sort();
            ids
        }),
        ("rule-number", "100", {
            let mut ids = vec![rule_id(0), rule_id(3)];
            ids.sort();
            ids
        }),
        ("rule-number", "400", Vec::new()),
        ("source-cidr-block", "10.5.0.0/16", vec![rule_id(2)]),
        ("traffic-direction", "egress", {
            let mut ids = vec![rule_id(1), rule_id(3)];
            ids.sort();
            ids
        }),
        ("traffic-mirror-filter-id", filter_ids[1].as_str(), vec![rule_id(3)]),
        (
            "traffic-mirror-filter-rule-id",
            rules[2].0.as_str(),
            vec![rule_id(2)],
        ),
    ];

    for (name, value, expected) in rows {
        assert!(
            DOCUMENTED_FILTERS.contains(&name),
            "case {name:?}: every row must name a filter from {DOCUMENTED_FILTERS:?}"
        );
        let row = format!("the filter {name}={value}");
        let reported = described_ids(&row, &router, &filters(&[(name, &[value])])).await;
        assert_eq!(
            reported, expected,
            "case {row:?}: expected {expected:?}, got {reported:?}"
        );
    }

    // Every documented name is ANSWERED, whether or not a rule matches: a name this read
    // answers is never refused.
    for name in DOCUMENTED_FILTERS {
        let row = format!("the filter {name} on a value no rule carries");
        let reported = described_ids(
            &row,
            &router,
            &filters(&[(name, &["sim2real-nothing-carries-this"])]),
        )
        .await;
        assert!(
            reported.is_empty(),
            "case {row:?}: expected no rule, got {reported:?}"
        );
    }

    // A name this read does not document is refused rather than read as "no results".
    let (status, body) = call(
        &router,
        REGION,
        "DescribeTrafficMirrorFilterRules",
        &filters(&[("sim2real-not-a-real-filter", &["anything"])]),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: an undocumented filter name must be refused, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValue",
        "case {case:?}: expected InvalidParameterValue, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "The filter 'sim2real-not-a-real-filter' is invalid",
        "case {case:?}: unexpected wording in {body}"
    );
}

/// An id this read is given that resolves to no rule of the account is refused — whichever way
/// it fails to resolve.
#[tokio::test]
async fn an_id_that_resolves_to_nothing_is_refused() {
    let case = "the unresolvable ids";
    let router = emulator();
    let (filter_ids, rules) = seeded(case, &router).await;

    // A rule id taken OUT of the store by its delete stops resolving here too.
    let deleted = rules[2].0.clone();
    ok(
        case,
        &router,
        "DeleteTrafficMirrorFilterRule",
        &[p("TrafficMirrorFilterRuleId", deleted.clone())],
    )
    .await;

    // Rows: a never-minted id of the rule's own form, the id of a rule a delete removed, the
    // id of ANOTHER resource of this family, and a value of no id form at all.
    let rule_rows: Vec<IdRow> = vec![
        (
            "a never-minted rule id".to_string(),
            "tmfr-fffffffffffffffff".to_string(),
        ),
        ("the id of a deleted rule".to_string(), deleted.clone()),
        (
            "the id of the filter that held it".to_string(),
            filter_ids[0].clone(),
        ),
        (
            "a value of no id form".to_string(),
            "not-a-traffic-mirror-rule".to_string(),
        ),
    ];
    for (row, id) in rule_rows {
        let (status, body) = call(
            &router,
            REGION,
            "DescribeTrafficMirrorFilterRules",
            &indexed("TrafficMirrorFilterRuleId", &[id.as_str()]),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400 for {id}, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidTrafficMirrorFilterRuleId.NotFound",
            "case {row:?}: unexpected code for {id} in {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("{id} does not exist"),
            "case {row:?}: unexpected wording for {id} in {body}"
        );
    }

    // The FILTER id the request narrows by is refused the same way, under that resource's own
    // code: rows for a never-minted filter id and for a rule's id used as one.
    let filter_rows: Vec<IdRow> = vec![
        (
            "a never-minted filter id".to_string(),
            "tmf-fffffffffffffffff".to_string(),
        ),
        ("a rule's id used as a filter id".to_string(), rules[0].0.clone()),
    ];
    for (row, id) in filter_rows {
        let (status, body) = call(
            &router,
            REGION,
            "DescribeTrafficMirrorFilterRules",
            &[p("TrafficMirrorFilterId", id.clone())],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400 for {id}, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidTrafficMirrorFilterId.NotFound",
            "case {row:?}: unexpected code for {id} in {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("{id} does not exist"),
            "case {row:?}: unexpected wording for {id} in {body}"
        );
    }

    // The rules the delete left behind are still reported, so a refusal above is about the id
    // it names and nothing else.
    let surviving = described_ids(case, &router, &[]).await;
    let mut expected: Vec<String> = rules
        .iter()
        .map(|(id, _, _)| id.clone())
        .filter(|id| id != &deleted)
        .collect();
    expected.sort();
    assert_eq!(
        surviving, expected,
        "case {case:?}: expected {expected:?} after the delete, got {surviving:?}"
    );
}

/// Paging walks every rule exactly once, in rule-id order, whatever page size is asked for —
/// and a token this service did not issue is refused.
#[tokio::test]
async fn paging_walks_every_rule_once() {
    let case = "the walk";
    let router = emulator();
    let filter_id = created_filter(case, &router).await;

    // More rules than the smallest page the modelled `MaxResults` range allows
    // (`TrafficMirroringMaxResults`, `range 5..1000`), spread over both directions so the walk
    // crosses the filter's two rule sets.
    let mut expected = Vec::new();
    for index in 0..7 {
        let traffic_direction = if index % 2 == 0 { "ingress" } else { "egress" };
        let spec = RuleSpec::new(
            traffic_direction,
            10 * (index + 1),
            "accept",
            "10.2.0.0/16",
            "10.1.0.0/16",
        );
        expected.push(created_rule(case, &router, &filter_id, &spec).await);
    }
    expected.sort();

    // Page sizes: the published floor of the modelled range, one that does not divide the
    // rule count, the published ceiling, and no size at all.
    let sizes: [Option<i32>; 4] = [Some(5), Some(6), Some(1000), None];
    for size in sizes {
        let row = format!("a walk in pages of {size:?}");
        let mut walked: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        // Bounded by one page per rule plus the final empty-token page, so a walk that
        // never finishes fails instead of looping.
        for _ in 0..=expected.len() {
            let mut params = Vec::new();
            if let Some(size) = size {
                params.push(p("MaxResults", size.to_string()));
            }
            if let Some(token) = next_token.clone() {
                params.push(p("NextToken", token));
            }
            let body = ok(&row, &router, "DescribeTrafficMirrorFilterRules", &params).await;
            let page = reported_ids(&row, &body);
            if let Some(limit) = size {
                let limit = usize::try_from(limit).unwrap_or_default();
                assert!(
                    page.len() <= limit,
                    "case {row:?}: a page must hold at most {limit} rules, got {page:?}"
                );
            }
            walked.extend(page);
            next_token = element(&body, "nextToken");
            if next_token.is_none() {
                break;
            }
        }
        assert_eq!(
            next_token, None,
            "case {row:?}: the walk must end with no token, got {next_token:?}"
        );
        assert_eq!(
            walked, expected,
            "case {row:?}: expected every rule once in id order, got {walked:?}"
        );
    }

    // A token this service never issued is refused, with EC2's own sentence for that code.
    for token in ["not-a-token", "AAAAAAAAAAAA"] {
        let row = format!("the token {token:?}");
        let (status, body) = call(
            &router,
            REGION,
            "DescribeTrafficMirrorFilterRules",
            &[p("NextToken", token)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidPaginationToken",
            "case {row:?}: unexpected code in {body}"
        );
    }
}

/// A `DryRun` asks whether the request would have succeeded: nothing is reported, and the
/// store is unchanged.
#[tokio::test]
async fn a_dry_run_reports_no_rule() {
    let case = "the dry run";
    let router = emulator();
    let (_, rules) = seeded(case, &router).await;

    let (status, body) = call(
        &router,
        REGION,
        "DescribeTrafficMirrorFilterRules",
        &[p("DryRun", "true")],
    )
    .await;
    assert_eq!(
        status, 412,
        "case {case:?}: expected HTTP 412 for a dry run, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "DryRunOperation",
        "case {case:?}: unexpected code in {body}"
    );

    let reported = described_ids(case, &router, &[]).await;
    let mut expected: Vec<String> = rules.iter().map(|(id, _, _)| id.clone()).collect();
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: the dry run must change nothing, expected {expected:?}, got {reported:?}"
    );
}

/// The tag filters EC2 documents for every taggable resource select on the rule's own tags:
/// `tag-key` on the key, `tag:<key>` on that key's value — and `tag:` naming no key is no
/// filter at all.
#[tokio::test]
async fn the_tag_filters_select_on_the_rules_own_tags() {
    let case = "the tag filters";
    let router = emulator();
    let filter_id = created_filter(case, &router).await;

    // Rows differing along which keys a rule carries and how many: one rule tagged on two
    // keys, one sharing a key at a different value, and one carrying no tag at all.
    let tagged: [(&str, &[(&str, &str)]); 3] = [
        ("ingress", &[("env", "prod"), ("team", "network")]),
        ("egress", &[("env", "staging")]),
        ("ingress", &[]),
    ];
    let mut rule_ids = Vec::new();
    for (index, (traffic_direction, tags)) in tagged.iter().enumerate() {
        let spec = RuleSpec::new(
            traffic_direction,
            100 + 10 * i32::try_from(index).unwrap_or_default(),
            "accept",
            "10.2.0.0/16",
            "10.1.0.0/16",
        );
        let params = [
            spec.params(&filter_id),
            tag_specification(TAGGABLE_RESOURCE, tags),
        ]
        .concat();
        let body = ok(case, &router, "CreateTrafficMirrorFilterRule", &params).await;
        rule_ids.push(element(&body, "trafficMirrorFilterRuleId").unwrap_or_else(|| {
            panic!("case {case:?}: the create must report the rule's id: {body}")
        }));
    }

    let rows: Vec<FilterRow<'_>> = vec![
        ("tag-key", "env", {
            let mut ids = vec![rule_ids[0].clone(), rule_ids[1].clone()];
            ids.sort();
            ids
        }),
        ("tag-key", "team", vec![rule_ids[0].clone()]),
        ("tag-key", "owner", Vec::new()),
        ("tag:env", "prod", vec![rule_ids[0].clone()]),
        ("tag:env", "staging", vec![rule_ids[1].clone()]),
        ("tag:env", "retired", Vec::new()),
        ("tag:team", "network", vec![rule_ids[0].clone()]),
        ("tag:owner", "network", Vec::new()),
    ];
    for (name, value, expected) in rows {
        let row = format!("the filter {name}={value}");
        let reported = described_ids(&row, &router, &filters(&[(name, &[value])])).await;
        assert_eq!(
            reported, expected,
            "case {row:?}: expected {expected:?}, got {reported:?}"
        );
    }

    // A `tag:` prefix with no key names no tag, so it is as undocumented as any misspelling.
    let (status, body) = call(
        &router,
        REGION,
        "DescribeTrafficMirrorFilterRules",
        &filters(&[("tag:", &["prod"])]),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a tag filter naming no key must be refused, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValue",
        "case {case:?}: expected InvalidParameterValue, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "The filter 'tag:' is invalid",
        "case {case:?}: unexpected wording in {body}"
    );
}

/// The directions the rows above drive are the members of the modelled `TrafficDirection`
/// enum, so no row names a direction the model does not carry.
#[test]
fn the_rows_name_only_modelled_directions() {
    for traffic_direction in ["ingress", "egress"] {
        assert!(
            ec2::ops::types::TRAFFIC_DIRECTION_VALUES.contains(&traffic_direction),
            "every row must name a member of {:?}, not {traffic_direction:?}",
            ec2::ops::types::TRAFFIC_DIRECTION_VALUES
        );
    }
    for rule_action in ["accept", "reject"] {
        assert!(
            ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES.contains(&rule_action),
            "every row must name a member of {:?}, not {rule_action:?}",
            ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES
        );
    }
}
