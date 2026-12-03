// SPDX-License-Identifier: CC0-1.0

//! What every operation of this service that READS a `ruleNumber` answers for a number
//! outside the range the numbered rule set it names runs over — driven over the wire the
//! service actually speaks (`ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness).
//!
//! RULE: a rule number outside the range its numbered rule set publishes is a VALUE the
//! parameter cannot take, so the call is refused with HTTP 400 `InvalidParameterValue` and
//! the one sentence EC2 words such a number with — the value the REQUEST sent, the member as
//! the wire spells it (`ruleNumber`) and the bounds of that set — with nothing of the stored
//! rule set changed; a number AT either published bound is served.
//!
//! This service holds two kinds of numbered rule set — a network ACL's two sets of entries
//! ("each network ACL has a set of numbered ingress rules and a separate set of numbered
//! egress rules", `CreateNetworkAclEntry`) and a Traffic Mirror filter's rules ("the rules are
//! processed in ascending order by rule number",
//! `CreateTrafficMirrorFilterRuleRequest$RuleNumber`) — and five operations that read a number
//! into one of them. The rows below differ along what the rule generalises over: WHICH set the
//! number is meant for, WHICH operation reads it (a create, a replace, a modify, a delete),
//! which side of the set's range it falls on, and its magnitude and sign — the zero a
//! `clientOptional` integer carries, one step past either bound, and a long way past either.
//! No single row is the specification: the sentence each row expects is built from the set's
//! OWN published bounds, so the table is about the rule rather than about one range.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, indexed};
use super::network_acl_entries::{acl_body, reported_entries, vpc_and_acl};
use super::wire::{param, Param};

/// The Region every call here is signed for — the one the sibling network ACL suites use, so
/// the ACL fixture is created and read in one Region. Neither a network ACL entry nor a
/// Traffic Mirror filter rule carries a Region member, so the Region only selects the
/// envelope.
const REGION: &str = "us-east-1";

/// The numbers a network ACL's entries run over: "Constraints: Positive integer from 1 to
/// 32766" (`CreateNetworkAclEntryRequest$RuleNumber`), from the crate's one definition of it.
const ACL_RULE_NUMBERS: ::std::ops::RangeInclusive<i32> =
    ec2::state::NETWORK_ACL_ENTRY_RULE_NUMBERS;

/// The floor of the numbers a Traffic Mirror filter's rules run over, from the crate's one
/// definition of it.
const MIRROR_MIN: i32 = ec2::state::MIN_TRAFFIC_MIRROR_FILTER_RULE_NUMBER;

/// The ceiling of that same range, from the crate's one definition of it.
const MIRROR_MAX: i32 = ec2::state::MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER;

/// The IPv4 range every network ACL entry below matches, and the protocol it matches it over:
/// the rows are about the NUMBER, so every other member is held still.
const ACL_CIDR: &str = ec2::state::ALL_IPV4_ADDRESSES;
/// See [`ACL_CIDR`].
const ACL_PROTOCOL: &str = ec2::state::ALL_IP_PROTOCOLS;

/// The CIDR block the VPC the ACL fixture lives in is created with.
const VPC_CIDR: &str = "10.40.0.0/16";

/// The destination and source blocks every Traffic Mirror rule below is created with.
const MIRROR_DESTINATION: &str = "10.41.0.0/16";
/// See [`MIRROR_DESTINATION`].
const MIRROR_SOURCE: &str = "10.42.0.0/16";

/// The number the Traffic Mirror rule fixture is created at: inside the range, and not one of
/// the bounds the rows below assign, so no row collides with the fixture's own number.
const MIRROR_FIXTURE_NUMBER: i32 = 100;

/// Which numbered rule set a row's number is meant for — and so which published bounds the
/// sentence that refuses it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    NetworkAcl,
    TrafficMirrorFilter,
}

impl Set {
    /// The bounds this set's rule numbers run over, from the crate's own constants.
    fn bounds(self) -> (i32, i32) {
        match self {
            Self::NetworkAcl => (*ACL_RULE_NUMBERS.start(), *ACL_RULE_NUMBERS.end()),
            Self::TrafficMirrorFilter => (MIRROR_MIN, MIRROR_MAX),
        }
    }

    /// The operations that read a rule number INTO this set, each named by the action a client
    /// sends.
    fn operations(self) -> &'static [&'static str] {
        match self {
            Self::NetworkAcl => &[
                "CreateNetworkAclEntry",
                "ReplaceNetworkAclEntry",
                "DeleteNetworkAclEntry",
            ],
            Self::TrafficMirrorFilter => &[
                "CreateTrafficMirrorFilterRule",
                "ModifyTrafficMirrorFilterRule",
            ],
        }
    }
}

/// One row of the refusal table: which set the number is meant for, and the number itself.
#[derive(Debug)]
struct Row {
    case: &'static str,
    set: Set,
    number: i32,
}

/// The sentence a rule number outside `bounds` has to be refused with: the value the request
/// sent, the member as the wire spells it, and the bounds of the set the number was meant for.
fn expected_message(number: i32, bounds: (i32, i32)) -> String {
    let (first, last) = bounds;
    format!(
        "Value ({number}) for parameter ruleNumber is invalid. Rulenumber must be \
         in range {first}..{last}"
    )
}

/// The ids every row addresses: one network ACL, and one Traffic Mirror filter carrying one
/// rule.
struct Fixtures {
    network_acl_id: String,
    traffic_mirror_filter_id: String,
    traffic_mirror_rule_id: String,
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

/// The form fields of a network ACL entry write: the ACL, the number, the direction and the
/// members a stored entry needs.
fn acl_entry_params(network_acl_id: &str, number: i32, egress: bool) -> Vec<Param> {
    vec![
        param("NetworkAclId", network_acl_id),
        param("RuleNumber", &number.to_string()),
        param("Egress", &egress.to_string()),
        param("RuleAction", ec2::state::RULE_ACTION_ALLOW),
        param("Protocol", ACL_PROTOCOL),
        param("CidrBlock", ACL_CIDR),
    ]
}

/// The form fields of a `CreateTrafficMirrorFilterRule` on `filter_id` at `number`.
fn mirror_rule_params(filter_id: &str, number: i32) -> Vec<Param> {
    vec![
        param("TrafficMirrorFilterId", filter_id),
        param("TrafficDirection", ec2::state::TRAFFIC_DIRECTION_INGRESS),
        param("RuleNumber", &number.to_string()),
        param(
            "RuleAction",
            ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES[0],
        ),
        param("DestinationCidrBlock", MIRROR_DESTINATION),
        param("SourceCidrBlock", MIRROR_SOURCE),
    ]
}

/// The request `action` sends for the rule number `number`, with every other member held
/// still: the rows are about the NUMBER, so only it varies between them.
fn request(fixtures: &Fixtures, action: &str, number: i32) -> Vec<Param> {
    match action {
        "CreateNetworkAclEntry" | "ReplaceNetworkAclEntry" => {
            acl_entry_params(&fixtures.network_acl_id, number, false)
        }
        "DeleteNetworkAclEntry" => vec![
            param("NetworkAclId", &fixtures.network_acl_id),
            param("RuleNumber", &number.to_string()),
            param("Egress", "false"),
        ],
        "CreateTrafficMirrorFilterRule" => {
            mirror_rule_params(&fixtures.traffic_mirror_filter_id, number)
        }
        "ModifyTrafficMirrorFilterRule" => vec![
            param(
                "TrafficMirrorFilterRuleId",
                &fixtures.traffic_mirror_rule_id,
            ),
            param("RuleNumber", &number.to_string()),
        ],
        other => panic!("no request is written for {other}"),
    }
}

/// One network ACL, and one Traffic Mirror filter carrying one rule.
async fn fixtures(router: &MultiServiceRouter) -> Fixtures {
    let (_vpc_id, network_acl_id) = vpc_and_acl(router, VPC_CIDR).await;
    let filter = ok("the fixtures", router, "CreateTrafficMirrorFilter", &[]).await;
    let traffic_mirror_filter_id = element(&filter, "trafficMirrorFilterId")
        .unwrap_or_else(|| panic!("the create must report the filter's id: {filter}"));
    let rule = ok(
        "the fixtures",
        router,
        "CreateTrafficMirrorFilterRule",
        &mirror_rule_params(&traffic_mirror_filter_id, MIRROR_FIXTURE_NUMBER),
    )
    .await;
    let traffic_mirror_rule_id = element(&rule, "trafficMirrorFilterRuleId")
        .unwrap_or_else(|| panic!("the create must report the rule's id: {rule}"));
    Fixtures {
        network_acl_id,
        traffic_mirror_filter_id,
        traffic_mirror_rule_id,
    }
}

/// The rule numbers the Traffic Mirror filter `filter_id` holds, in the order
/// `DescribeTrafficMirrorFilterRules` reports them.
async fn mirror_rule_numbers(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeTrafficMirrorFilterRules",
        &[param("TrafficMirrorFilterId", filter_id)],
    )
    .await;
    elements(&body, "ruleNumber")
}

/// The entries the network ACL `network_acl_id` holds, as a reported set.
async fn acl_entries(
    case: &str,
    router: &MultiServiceRouter,
    network_acl_id: &str,
) -> Vec<super::network_acl_entries::ReportedEntry> {
    let body = acl_body(router, case, network_acl_id).await;
    reported_entries(case, &body)
}

/// RULE: every operation that reads a rule number refuses one outside its set's published
/// range in ONE sentence — naming the member and the value the request sent, beside the bounds
/// of that set — and writes nothing.
#[tokio::test]
async fn every_operation_refuses_a_rule_number_outside_its_set_in_one_sentence() {
    let rows = [
        Row {
            case: "the zero a request can send for a numbered rule",
            set: Set::NetworkAcl,
            number: 0,
        },
        Row {
            case: "the same zero, in a Traffic Mirror filter's rules",
            set: Set::TrafficMirrorFilter,
            number: 0,
        },
        Row {
            case: "one step below the floor of a network ACL's entries",
            set: Set::NetworkAcl,
            number: *ACL_RULE_NUMBERS.start() - 1,
        },
        Row {
            case: "one step below the floor of a Traffic Mirror filter's rules",
            set: Set::TrafficMirrorFilter,
            number: MIRROR_MIN - 1,
        },
        Row {
            case: "a negative number a long way below either floor",
            set: Set::NetworkAcl,
            number: -32_767,
        },
        Row {
            case: "the same negative number, in a Traffic Mirror filter's rules",
            set: Set::TrafficMirrorFilter,
            number: -32_767,
        },
        Row {
            case: "one step past the ceiling of a network ACL's entries",
            set: Set::NetworkAcl,
            number: *ACL_RULE_NUMBERS.end() + 1,
        },
        Row {
            case: "one step past the ceiling of a Traffic Mirror filter's rules",
            set: Set::TrafficMirrorFilter,
            number: MIRROR_MAX + 1,
        },
        Row {
            case: "a number a long way past either ceiling",
            set: Set::NetworkAcl,
            number: 1_000_000,
        },
        Row {
            case: "the same number a long way past it, in a Traffic Mirror filter's rules",
            set: Set::TrafficMirrorFilter,
            number: MIRROR_MAX * 2,
        },
    ];

    let (router, _engine) = super::ec2_query::emulator();
    let fixtures = fixtures(&router).await;
    let acl_before = acl_entries("the fixtures", &router, &fixtures.network_acl_id).await;
    let mirror_before = mirror_rule_numbers(
        "the fixtures",
        &router,
        &fixtures.traffic_mirror_filter_id,
    )
    .await;

    for Row { case, set, number } in rows {
        let expected = expected_message(number, set.bounds());
        for action in set.operations() {
            let (status, body) = invoke(&router, action, &request(&fixtures, action, number)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: {action} must refuse the number with HTTP 400, got {status} \
                 with body {body}"
            );
            let answered_code = error_code(&body);
            assert_eq!(
                answered_code,
                ec2::state::INVALID_PARAMETER_VALUE,
                "case {case:?}: {action} must answer the code for a value the parameter \
                 cannot take, got {answered_code:?} in {body}"
            );
            let answered_message = error_message(&body);
            assert_eq!(
                answered_message, expected,
                "case {case:?}: {action} must word the refusal {expected:?}, got \
                 {answered_message:?}"
            );
        }
    }

    // A refused call writes nothing: both stored rule sets are what they were before the rows
    // above, so none of those refusals displaced, added or removed a rule.
    let acl_after = acl_entries("after the refusals", &router, &fixtures.network_acl_id).await;
    assert_eq!(
        acl_after, acl_before,
        "a refused rule number writes nothing to a network ACL, expected {acl_before:?}, got \
         {acl_after:?}"
    );
    let mirror_after = mirror_rule_numbers(
        "after the refusals",
        &router,
        &fixtures.traffic_mirror_filter_id,
    )
    .await;
    assert_eq!(
        mirror_after, mirror_before,
        "a refused rule number writes nothing to a Traffic Mirror filter, expected \
         {mirror_before:?}, got {mirror_after:?}"
    );
}

/// The other half of the rule: a number AT either published bound of a set is SERVED by every
/// operation that reads one — so the refusals above are about the range rather than about the
/// member or the operation.
#[tokio::test]
async fn a_rule_number_at_either_published_bound_is_served() {
    let (router, _engine) = super::ec2_query::emulator();
    let fixtures = fixtures(&router).await;
    let (acl_floor, acl_ceiling) = Set::NetworkAcl.bounds();

    // A network ACL's entries: the floor is written and then taken away again, and the ceiling
    // is written and then replaced — each bound read by every operation that takes a number.
    for (case, action, number) in [
        (
            "the floor of a network ACL's entries",
            "CreateNetworkAclEntry",
            acl_floor,
        ),
        (
            "the same floor, taken away again",
            "DeleteNetworkAclEntry",
            acl_floor,
        ),
        (
            "the ceiling of a network ACL's entries",
            "CreateNetworkAclEntry",
            acl_ceiling,
        ),
        (
            "the same ceiling, replaced",
            "ReplaceNetworkAclEntry",
            acl_ceiling,
        ),
    ] {
        ok(case, &router, action, &request(&fixtures, action, number)).await;
    }
    let entries = acl_entries("the bounds the ACL kept", &router, &fixtures.network_acl_id).await;
    let numbers: Vec<&str> = entries
        .iter()
        .map(|entry| entry.rule_number.as_str())
        .collect();
    assert!(
        numbers.contains(&acl_ceiling.to_string().as_str()),
        "the entry written at the ceiling must be stored, got {numbers:?}"
    );
    assert!(
        !numbers.contains(&acl_floor.to_string().as_str()),
        "the entry at the floor was deleted, so the ACL must not report it, got {numbers:?}"
    );

    // A Traffic Mirror filter's rules: a rule is created at the floor, and the fixture's own
    // rule is modified to the ceiling.
    let (mirror_floor, mirror_ceiling) = Set::TrafficMirrorFilter.bounds();
    let created = ok(
        "the floor of a Traffic Mirror filter's rules",
        &router,
        "CreateTrafficMirrorFilterRule",
        &request(&fixtures, "CreateTrafficMirrorFilterRule", mirror_floor),
    )
    .await;
    assert_eq!(
        element(&created, "ruleNumber").as_deref(),
        Some(mirror_floor.to_string().as_str()),
        "the created rule must carry the number the request asked for, got {created}"
    );
    let modified = ok(
        "the ceiling of a Traffic Mirror filter's rules",
        &router,
        "ModifyTrafficMirrorFilterRule",
        &request(&fixtures, "ModifyTrafficMirrorFilterRule", mirror_ceiling),
    )
    .await;
    assert_eq!(
        element(&modified, "ruleNumber").as_deref(),
        Some(mirror_ceiling.to_string().as_str()),
        "the modified rule must carry the number the request asked for, got {modified}"
    );
    let numbers = mirror_rule_numbers(
        "the bounds the filter kept",
        &router,
        &fixtures.traffic_mirror_filter_id,
    )
    .await;
    for bound in [mirror_floor, mirror_ceiling] {
        assert!(
            numbers.contains(&bound.to_string()),
            "the filter must report the rule stored at {bound}, got {numbers:?}"
        );
    }
    assert!(
        !numbers.contains(&MIRROR_FIXTURE_NUMBER.to_string()),
        "the modified rule left the number it was created at, got {numbers:?}"
    );

    // The one call that resolves nothing, so the table above is not satisfied by an
    // operation that serves every number it is given: a number inside the range that names no
    // entry of the ACL is refused for the ENTRY, not for the number.
    let (status, body) = invoke(
        &router,
        "DeleteNetworkAclEntry",
        &request(&fixtures, "DeleteNetworkAclEntry", acl_floor),
    )
    .await;
    assert_eq!(
        status, 400,
        "a number naming no entry must still be refused, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_ne!(
        code,
        ec2::state::INVALID_PARAMETER_VALUE,
        "a number INSIDE the range is not a parameter-value fault, got {code:?} in {body}"
    );
    // The reads above went through the ACL's own report, so the id the rows addressed is the
    // ACL the service stored.
    let described = ok(
        "the ACL the rows addressed",
        &router,
        "DescribeNetworkAcls",
        &indexed("NetworkAclId", &[fixtures.network_acl_id.as_str()]),
    )
    .await;
    assert!(
        described.contains(fixtures.network_acl_id.as_str()),
        "the ACL's own report must name it, got {described}"
    );
}
