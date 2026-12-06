// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the WORDING of `CreatePlacementGroup`'s strategy-scoped parameter
//! refusal, driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=CreatePlacementGroup`,
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a member the model documents as valid only with ONE placement strategy
//! — `PartitionCount` is "valid only when Strategy is set to partition", `ParentGroupId` "valid
//! only when Strategy is set to cluster", and `SpreadLevel` "determines how placement groups
//! spread instances" — that arrives with any other strategy is refused HTTP 400
//! `InvalidParameterValue` with a sentence that states the RULE and nothing of the request:
//! `<parameter> is only available with the '<strategy>' strategy.`, the parameter named in the
//! hyphenated spelling EC2 uses for it. The refused call creates nothing, and the same member
//! carried WITH its own strategy is served.
//!
//! The rows differ along what that generalises over: the MEMBER (all three the operation
//! scopes to a strategy), the strategy the request asked for (every other published strategy),
//! and the VALUE the member carried — two different values per row, which must produce the
//! IDENTICAL sentence, because the sentence is fixed text.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message, filters};
use super::wire::{param, Param};

/// The Region every call here is signed for: a placement group's ARN names it, and the
/// ec2Query envelope is selected by the credential scope.
const REGION: &str = "us-east-1";

/// The strategies a request may ask for here, from this crate's own catalog of the modelled
/// `PlacementStrategy` members — the three a strategy-scoped member is scoped to, so the table
/// cannot drift from the catalog the handler reads.
const STRATEGIES: [&str; 3] = [
    ec2::state::PLACEMENT_STRATEGY_CLUSTER,
    ec2::state::PLACEMENT_STRATEGY_PARTITION,
    ec2::state::PLACEMENT_STRATEGY_SPREAD,
];

/// One strategy-scoped member: the field the REQUEST names it through, the parameter EC2's
/// sentence names it by, two values a caller might send, and the strategy it belongs to.
struct ScopedMember {
    request_field: &'static str,
    parameter: &'static str,
    values: [&'static str; 2],
    valid_for: &'static str,
}

/// Every member `CreatePlacementGroup` scopes to one strategy, with the parameter spelling the
/// refusal names it by taken from the handler's own constants.
fn scoped_members() -> Vec<ScopedMember> {
    vec![
        ScopedMember {
            request_field: "PartitionCount",
            parameter: ec2::ops::create_placement_group::PARTITION_COUNT_PARAMETER,
            values: ["3", "7"],
            valid_for: ec2::state::PLACEMENT_STRATEGY_PARTITION,
        },
        ScopedMember {
            request_field: "SpreadLevel",
            parameter: ec2::ops::create_placement_group::SPREAD_LEVEL_PARAMETER,
            values: [ec2::state::SPREAD_LEVEL_RACK, "host"],
            valid_for: ec2::state::PLACEMENT_STRATEGY_SPREAD,
        },
        ScopedMember {
            request_field: "ParentGroupId",
            parameter: ec2::ops::create_placement_group::PARENT_GROUP_ID_PARAMETER,
            values: ["pg-00000000000000001", "pg-0a1b2c3d"],
            valid_for: ec2::state::PLACEMENT_STRATEGY_CLUSTER,
        },
    ]
}

/// The form fields of one create naming `field` with `value` under `strategy`.
fn create_params(group_name: &str, strategy: &str, field: &str, value: &str) -> Vec<Param> {
    vec![
        param("GroupName", group_name),
        param("Strategy", strategy),
        param(field, value),
    ]
}

/// The group names `DescribePlacementGroups` reports for the `group-name` filter `group_name`.
async fn described_names(router: &MultiServiceRouter, group_name: &str) -> Vec<String> {
    let (status, body) = super::ec2_query::call(
        router,
        REGION,
        "DescribePlacementGroups",
        &filters(&[("group-name", &[group_name])]),
    )
    .await;
    assert_eq!(
        status, 200,
        "describing {group_name:?}: expected HTTP 200, got {status} with body {body}"
    );
    elements(&body, "groupName")
}

#[tokio::test]
async fn a_strategy_scoped_parameter_outside_its_strategy_is_refused_in_aws_wording() {
    let (router, _engine) = super::ec2_query::emulator();

    for member in scoped_members() {
        let expected = format!(
            "{parameter} is only available with the '{valid_for}' strategy.",
            parameter = member.parameter,
            valid_for = member.valid_for,
        );
        for strategy in STRATEGIES {
            if strategy == member.valid_for {
                continue;
            }
            for value in member.values {
                let case = format!(
                    "{field}={value} on a {strategy} group",
                    field = member.request_field
                );
                let group_name = format!(
                    "{field}-{value}-{strategy}",
                    field = member.request_field
                );
                let (status, body) = super::ec2_query::call(
                    &router,
                    REGION,
                    "CreatePlacementGroup",
                    &create_params(&group_name, strategy, member.request_field, value),
                )
                .await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with body {body}"
                );
                assert_eq!(
                    error_code(&body),
                    ec2::state::INVALID_PARAMETER_VALUE,
                    "case {case:?}: expected {code}, got {body}",
                    code = ec2::state::INVALID_PARAMETER_VALUE
                );
                let message = error_message(&body);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
                // The sentence is the RULE: neither the value the member carried nor the
                // strategy the request asked for is written into it.
                assert!(
                    !message.contains(value) && !message.contains(strategy),
                    "case {case:?}: the sentence must carry no request value, got {message:?}"
                );
                // A refused create created nothing.
                let reported = described_names(&router, &group_name).await;
                assert!(
                    reported.is_empty(),
                    "case {case:?}: a refused create must leave no group, got {reported:?}"
                );
            }
        }

        // The member carried WITH the strategy it belongs to is served, so every row above is
        // refused for the pairing and not for the member. `ParentGroupId` names a group that
        // has to exist, so its own row creates one first.
        let group_name = format!("{field}-served", field = member.request_field);
        let value = if member.request_field == "ParentGroupId" {
            let parent = super::ec2_query::call(
                &router,
                REGION,
                "CreatePlacementGroup",
                &[
                    param("GroupName", "the-parent-group"),
                    param("Strategy", "cluster"),
                ],
            )
            .await;
            assert_eq!(
                parent.0, 200,
                "the parent group must be created, got {status} with body {body}",
                status = parent.0,
                body = parent.1
            );
            element(&parent.1, "groupId")
                .unwrap_or_else(|| panic!("the parent group reported no groupId: {}", parent.1))
        } else {
            member.values[0].to_string()
        };
        let (status, body) = super::ec2_query::call(
            &router,
            REGION,
            "CreatePlacementGroup",
            &create_params(&group_name, member.valid_for, member.request_field, &value),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {field:?} with its own strategy: expected HTTP 200, got {status} with body \
             {body}",
            field = member.request_field
        );
        assert_eq!(
            element(&body, "strategy").as_deref(),
            Some(member.valid_for),
            "case {field:?} with its own strategy: expected the strategy it asked for, got \
             {body}",
            field = member.request_field
        );
    }
}
