// SPDX-License-Identifier: CC0-1.0

//! SELECTING from the Classic Elastic Load Balancing sample-policy catalogue, as the WHOLE
//! router serves it: `DescribeLoadBalancerPolicies` with no `LoadBalancerName` and a
//! `PolicyNames` list.
//!
//! The rule under test is the second half of the sentence the sibling suite
//! `elb_classic_sample_policy_catalog.rs` pins the first half of
//! (`smithy_query(query="doc",shape="DescribeLoadBalancerPolicies")`: "the action returns
//! descriptions of the specified sample policies, or descriptions of all sample policies"):
//! a `PolicyNames` list SELECTS from the predefined set — whatever it names, in whatever
//! order and however often — and a name that set does not carry is refused
//! `PolicyNotFoundException`, which the model binds to the awsQuery error code
//! `PolicyNotFound` at HTTP 400
//! (`smithy_query(query="operation",operation="DescribeLoadBalancerPolicies")`).
//!
//! A selection FILTERS the catalogue rather than re-projecting it, so each description a
//! selection reports is the description the unfiltered catalogue reports for that policy —
//! which is what the rows below compare it against.
//!
//! The rows differ along what the rule generalises over: how many policies a request names,
//! which of them, in which order, whether it repeats one, and whether the set carries the
//! name at all — rather than along one recorded request. They run against the production
//! router, over the shared `elasticloadbalancing` front door, through that sibling suite's
//! harness.

use std::collections::{BTreeMap, BTreeSet};

use crate::elb_classic_sample_policy_catalog::{describe, first, reported, with_router, Reported};

/// One row: the policy names the request carries, in the order it carries them, and what the
/// answer must be.
struct Row {
    case: &'static str,
    policy_names: &'static [&'static str],
    expected: Expected,
}

enum Expected {
    /// Exactly these policies, in any order.
    Describes(&'static [&'static str]),
    /// Refused `PolicyNotFound` (HTTP 400), its message naming this policy.
    NotFound(&'static str),
}

/// The selection table.
///
/// The names are the predefined configurations the documentation publishes under the
/// `ELBSample-` prefix; each row is checked against the unfiltered catalogue first, so a row
/// naming a policy the service does not predefine fails as a missing policy rather than
/// quietly passing.
const SELECTIONS: &[Row] = &[
    Row {
        case: "one predefined policy",
        policy_names: &["ELBSample-ELBSecurityPolicy-2014-01"],
        expected: Expected::Describes(&["ELBSample-ELBSecurityPolicy-2014-01"]),
    },
    Row {
        case: "three predefined policies, named in another order than the catalogue reports",
        policy_names: &[
            "ELBSample-OpenSSLDefaultCipherPolicy",
            "ELBSample-ELBSecurityPolicy-2011-08",
            "ELBSample-ELBSecurityPolicy-2015-03",
        ],
        expected: Expected::Describes(&[
            "ELBSample-ELBSecurityPolicy-2011-08",
            "ELBSample-ELBSecurityPolicy-2015-03",
            "ELBSample-OpenSSLDefaultCipherPolicy",
        ]),
    },
    Row {
        case: "one predefined policy named twice",
        policy_names: &[
            "ELBSample-ELBDefaultCipherPolicy",
            "ELBSample-ELBDefaultCipherPolicy",
        ],
        expected: Expected::Describes(&["ELBSample-ELBDefaultCipherPolicy"]),
    },
    Row {
        case: "a name the catalogue does not carry",
        policy_names: &["ELBSample-NoSuchPolicy"],
        expected: Expected::NotFound("ELBSample-NoSuchPolicy"),
    },
    Row {
        case: "a predefined policy beside a name carrying no sample prefix",
        policy_names: &[
            "ELBSample-ELBSecurityPolicy-2016-08",
            "ELBSecurityPolicy-2016-08",
        ],
        expected: Expected::NotFound("ELBSecurityPolicy-2016-08"),
    },
];

#[test]
fn a_sample_policy_selection_is_served_out_of_the_same_predefined_catalogue() {
    with_router(|router, runtime| {
        let (status, body) = runtime.block_on(describe(router, &[]));
        assert_eq!(
            status, 200,
            "the unfiltered catalogue must be served, got {status} with {body}"
        );
        let whole: BTreeMap<String, Reported> = reported(&body)
            .into_iter()
            .map(|policy| (policy.policy_name.clone(), policy))
            .collect();
        assert!(
            !whole.is_empty(),
            "the unfiltered catalogue must describe the predefined policies, got {body}"
        );

        for row in SELECTIONS {
            let case = row.case;
            if let Expected::Describes(expected) = row.expected {
                for name in expected {
                    assert!(
                        whole.contains_key(*name),
                        "case {case:?}: the unfiltered catalogue must report {name:?}, got \
                         {:?}",
                        whole.keys().collect::<Vec<_>>()
                    );
                }
            }
            let (status, body) = runtime.block_on(describe(router, row.policy_names));
            match row.expected {
                Expected::Describes(expected) => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: a selection of predefined policies must succeed, got \
                         {status} with {body}"
                    );
                    let selected = reported(&body);
                    let names: BTreeSet<&str> = selected
                        .iter()
                        .map(|policy| policy.policy_name.as_str())
                        .collect();
                    let expected: BTreeSet<&str> = expected.iter().copied().collect();
                    assert_eq!(
                        names, expected,
                        "case {case:?}: the answer must describe exactly the policies the \
                         request named, got {names:?}"
                    );
                    for policy in &selected {
                        let name = policy.policy_name.as_str();
                        let catalogued = whole
                            .get(name)
                            .unwrap_or_else(|| panic!("case {case:?}: {name:?} is catalogued"));
                        assert_eq!(
                            policy.policy_type_name, catalogued.policy_type_name,
                            "case {case:?}: {name:?} must be reported under the same policy \
                             type as in the whole catalogue, got {:?}",
                            policy.policy_type_name
                        );
                        assert_eq!(
                            policy.attribute_names, catalogued.attribute_names,
                            "case {case:?}: {name:?} must be described by the same attribute \
                             set as in the whole catalogue, got {:?}",
                            policy.attribute_names
                        );
                        assert_eq!(
                            policy.values, catalogued.values,
                            "case {case:?}: {name:?} must carry the same attribute values as \
                             in the whole catalogue, got {:?}",
                            policy.values
                        );
                    }
                }
                Expected::NotFound(policy_name) => {
                    assert_eq!(
                        status, 400,
                        "case {case:?}: a policy the catalogue does not carry must be \
                         refused, got {status} with {body}"
                    );
                    let code = first(&body, "Code");
                    assert_eq!(
                        code, "PolicyNotFound",
                        "case {case:?}: the refusal must carry the modelled awsQuery error \
                         code, got {status} with {body}"
                    );
                    let message = first(&body, "Message");
                    assert_eq!(
                        message,
                        format!("There is no policy with name {policy_name}."),
                        "case {case:?}: the refusal must name the policy the request asked \
                         for, got {message:?}"
                    );
                }
            }
        }
    });
}
