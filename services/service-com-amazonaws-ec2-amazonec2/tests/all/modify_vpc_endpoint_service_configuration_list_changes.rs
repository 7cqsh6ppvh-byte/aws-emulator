// SPDX-License-Identifier: CC0-1.0

//! The `Add…`/`Remove…` pairs of `ModifyVpcEndpointServiceConfiguration` as SET changes,
//! driven over `ec2Query` (README.md / OPERATIONS.md "Wire protocol") and read back through
//! `DescribeVpcEndpointServiceConfigurations`.
//!
//! The rule under test: each `Add…`/`Remove…` pair of a modify asks for a SET of values on the
//! stored configuration — a value named more than once in one list is asked for once, a value
//! the configuration already holds is not held a second time, a removal naming a value it does
//! not hold changes nothing, and what it holds keeps its order with anything added following it —
//! so the same modify applied again leaves the configuration exactly as the first one left it.
//!
//! Each row is a distinct input along what that rule generalises over: WHICH list member is
//! changed (the load balancers behind the service, the address types it is reached over, the
//! Regions it is offered from), whether the list is added to or taken from, how many values the
//! list names, whether a value repeats within one list, and whether it is one the configuration
//! already holds.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::indexed;
use super::wire::{Param, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The emulator the tests drive. The store is reached only through the wire here, so the engine
/// handle is not needed.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = super::ec2_query::call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The ARN of the Network Load Balancer `name` — a resource of another service, so only ever a
/// well-formed ARN here: what this crate stores is the ARN the request named.
fn network_load_balancer_arn(name: &str) -> String {
    format!(
        "arn:aws:elasticloadbalancing:{REGION}:{account}:loadbalancer/net/{name}/0123456789abcdef",
        account = engine::emulator_account_id(),
    )
}

/// A list member one modify can add to and remove from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Member {
    /// The Network Load Balancers behind the service.
    NetworkLoadBalancerArn,
    /// The IP address types the service is reached over.
    SupportedIpAddressType,
    /// The Regions the service is offered from.
    SupportedRegion,
}

impl Member {
    /// The form field a value is ADDED under, as ec2Query flattens the list into indexed keys.
    fn add_prefix(self) -> &'static str {
        match self {
            Member::NetworkLoadBalancerArn => "AddNetworkLoadBalancerArn",
            Member::SupportedIpAddressType => "AddSupportedIpAddressType",
            Member::SupportedRegion => "AddSupportedRegion",
        }
    }

    /// The form field a value is REMOVED under.
    fn remove_prefix(self) -> &'static str {
        match self {
            Member::NetworkLoadBalancerArn => "RemoveNetworkLoadBalancerArn",
            Member::SupportedIpAddressType => "RemoveSupportedIpAddressType",
            Member::SupportedRegion => "RemoveSupportedRegion",
        }
    }

    /// The set of a described configuration the member is reported in.
    fn set_name(self) -> &'static str {
        match self {
            Member::NetworkLoadBalancerArn => "networkLoadBalancerArnSet",
            Member::SupportedIpAddressType => "supportedIpAddressTypeSet",
            Member::SupportedRegion => "supportedRegionSet",
        }
    }

    /// The wire value the row's short `value` stands for: a load balancer is named by its ARN,
    /// an address type and a Region by themselves.
    fn wire(self, value: &str) -> String {
        match self {
            Member::NetworkLoadBalancerArn => network_load_balancer_arn(value),
            Member::SupportedIpAddressType | Member::SupportedRegion => value.to_string(),
        }
    }

    /// Every value of the row's list, as the wire spells them.
    fn wire_all(self, values: &[&str]) -> Vec<String> {
        values.iter().map(|value| self.wire(value)).collect()
    }
}

/// The values the described configuration reports for `member`, in the order it reports them.
///
/// Read through the XML parser, so the items of ONE set are never confused with the identically
/// shaped items of another: a supported Region is a structure whose `region` is the value, the
/// other two sets carry the value as the item's own text.
async fn reported(
    case: &str,
    router: &MultiServiceRouter,
    service_id: &str,
    member: Member,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeVpcEndpointServiceConfigurations",
        &[param("ServiceId.1", service_id)],
    )
    .await;
    let parsed = document(case, &body);
    let Some(set) = parsed
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == member.set_name())
    else {
        return Vec::new();
    };
    set.children()
        .filter(|item| item.is_element())
        .filter_map(|item| match member {
            Member::SupportedRegion => child_text(item, "region"),
            Member::NetworkLoadBalancerArn | Member::SupportedIpAddressType => {
                Some(item.text().unwrap_or_default().to_string())
            }
        })
        .collect()
}

/// Configure one endpoint service behind the Network Load Balancers `names` and answer the
/// `ServiceId` the create minted.
async fn create_service(case: &str, router: &MultiServiceRouter, names: &[&str]) -> String {
    let arns: Vec<String> = names.iter().map(|name| network_load_balancer_arn(name)).collect();
    let mut params = indexed(
        "NetworkLoadBalancerArn",
        &arns.iter().map(String::as_str).collect::<Vec<&str>>(),
    );
    params.push(param("AcceptanceRequired", "true"));
    let body = ok(
        case,
        router,
        "CreateVpcEndpointServiceConfiguration",
        &params,
    )
    .await;
    super::ec2_query::element(&body, "serviceId")
        .unwrap_or_else(|| panic!("case {case:?}: no <serviceId> in {body}"))
}

/// One modify of `service_id` carrying `member`'s `add` and `remove` lists, which has to succeed.
async fn modify(
    case: &str,
    router: &MultiServiceRouter,
    service_id: &str,
    member: Member,
    add: &[&str],
    remove: &[&str],
) {
    let added = member.wire_all(add);
    let removed = member.wire_all(remove);
    let mut params = vec![param("ServiceId", service_id)];
    params.extend(indexed(
        member.add_prefix(),
        &added.iter().map(String::as_str).collect::<Vec<&str>>(),
    ));
    params.extend(indexed(
        member.remove_prefix(),
        &removed.iter().map(String::as_str).collect::<Vec<&str>>(),
    ));
    let body = ok(
        case,
        router,
        "ModifyVpcEndpointServiceConfiguration",
        &params,
    )
    .await;
    assert_eq!(
        super::ec2_query::element(&body, "return").as_deref(),
        Some("true"),
        "case {case:?}: expected <return>true</return>, got {body}"
    );
}

/// One row: the list the modify changes, what the configuration holds before it, and what it
/// must hold after.
struct ListCase {
    case: &'static str,
    member: Member,
    /// The Network Load Balancers the service is created behind — what the `NetworkLoadBalancerArn`
    /// rows start from, and what every other row leaves alone.
    created_behind: &'static [&'static str],
    /// Values added by a preparatory modify, so the row starts from a configuration that holds
    /// more than a create leaves it holding.
    setup: &'static [&'static str],
    /// What the configuration must report for `member` before the row's own modify.
    held: &'static [&'static str],
    /// The `Add…` list the row's modify carries, exactly as written — a value may repeat.
    add: &'static [&'static str],
    /// The `Remove…` list the row's modify carries.
    remove: &'static [&'static str],
    /// What the configuration must then report for `member`, in order.
    expected: &'static [&'static str],
}

/// The rows. A created configuration stands behind the Network Load Balancers the create named
/// and supports `ipv4` alone, and is offered from no Region other than the one hosting it, so a
/// row needing more than that adds it in `setup` first.
fn list_cases() -> &'static [ListCase] {
    &[
        ListCase {
            case: "one load balancer named twice in one list",
            member: Member::NetworkLoadBalancerArn,
            created_behind: &["alpha"],
            setup: &[],
            held: &["alpha"],
            add: &["beta", "beta"],
            remove: &[],
            expected: &["alpha", "beta"],
        },
        ListCase {
            case: "a load balancer already behind the service added again",
            member: Member::NetworkLoadBalancerArn,
            created_behind: &["alpha", "beta"],
            setup: &[],
            held: &["alpha", "beta"],
            add: &["alpha"],
            remove: &[],
            expected: &["alpha", "beta"],
        },
        ListCase {
            case: "a load balancer that is not behind the service removed",
            member: Member::NetworkLoadBalancerArn,
            created_behind: &["alpha", "beta"],
            setup: &[],
            held: &["alpha", "beta"],
            add: &[],
            remove: &["gamma"],
            expected: &["alpha", "beta"],
        },
        ListCase {
            case: "one load balancer taken away while another is put behind it",
            member: Member::NetworkLoadBalancerArn,
            created_behind: &["alpha", "beta", "gamma"],
            setup: &[],
            held: &["alpha", "beta", "gamma"],
            add: &["delta"],
            remove: &["beta"],
            expected: &["alpha", "gamma", "delta"],
        },
        ListCase {
            case: "one address type named twice in one list",
            member: Member::SupportedIpAddressType,
            created_behind: &["alpha"],
            setup: &[],
            held: &["ipv4"],
            add: &["ipv6", "ipv6"],
            remove: &[],
            expected: &["ipv4", "ipv6"],
        },
        ListCase {
            case: "an address type the service already supports added again",
            member: Member::SupportedIpAddressType,
            created_behind: &["alpha"],
            setup: &["ipv6"],
            held: &["ipv4", "ipv6"],
            add: &["ipv4"],
            remove: &[],
            expected: &["ipv4", "ipv6"],
        },
        ListCase {
            case: "an address type the service does not support removed",
            member: Member::SupportedIpAddressType,
            created_behind: &["alpha"],
            setup: &[],
            held: &["ipv4"],
            add: &[],
            remove: &["ipv6"],
            expected: &["ipv4"],
        },
        ListCase {
            // The Regions are the catalog `emulator_telemetry::policy::KNOWN_REGIONS` narrowed to
            // one partition (`state::is_catalog_region`), none of them the Region this suite's
            // calls are signed for.
            case: "one Region named twice beside another",
            member: Member::SupportedRegion,
            created_behind: &["alpha"],
            setup: &[],
            held: &[],
            add: &["us-east-1", "us-east-1", "eu-west-1"],
            remove: &[],
            expected: &["us-east-1", "eu-west-1"],
        },
        ListCase {
            case: "a Region already offered added again beside a new one, and one not offered \
                   removed",
            member: Member::SupportedRegion,
            created_behind: &["alpha"],
            setup: &["us-east-1", "eu-west-1"],
            held: &["us-east-1", "eu-west-1"],
            add: &["eu-west-1", "eu-central-1"],
            remove: &["ap-southeast-1"],
            expected: &["us-east-1", "eu-west-1", "eu-central-1"],
        },
        ListCase {
            case: "one of the Regions offered taken away",
            member: Member::SupportedRegion,
            created_behind: &["alpha"],
            setup: &["us-east-1", "eu-west-1"],
            held: &["us-east-1", "eu-west-1"],
            add: &[],
            remove: &["us-east-1"],
            expected: &["eu-west-1"],
        },
    ]
}

/// Every row is applied to the stored configuration, read back through the describe, and then
/// applied a SECOND time: a list change asks for a set of values, so the second call leaves the
/// configuration exactly as the first one left it.
#[tokio::test]
async fn a_list_change_asks_for_a_set_of_values_and_repeats_to_the_same_configuration() {
    for row in list_cases() {
        let case = row.case;
        let router = emulator();
        let service_id = create_service(case, &router, row.created_behind).await;
        if !row.setup.is_empty() {
            modify(case, &router, &service_id, row.member, row.setup, &[]).await;
        }

        let before = reported(case, &router, &service_id, row.member).await;
        assert_eq!(
            before,
            row.member.wire_all(row.held),
            "case {case:?}: expected the configuration to start out holding {held:?}, got \
             {before:?}",
            held = row.held,
        );

        modify(case, &router, &service_id, row.member, row.add, row.remove).await;
        let after = reported(case, &router, &service_id, row.member).await;
        assert_eq!(
            after,
            row.member.wire_all(row.expected),
            "case {case:?}: expected {expected:?} after the modify, got {after:?}",
            expected = row.expected,
        );

        modify(case, &router, &service_id, row.member, row.add, row.remove).await;
        let repeated = reported(case, &router, &service_id, row.member).await;
        assert_eq!(
            repeated, after,
            "case {case:?}: expected the same modify repeated to leave {after:?}, got \
             {repeated:?}"
        );
    }
}
