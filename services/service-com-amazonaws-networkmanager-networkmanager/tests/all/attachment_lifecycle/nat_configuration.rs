// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of an attachment's NAT CONFIGURATION
//! (`UpdateAttachmentNatConfiguration`, `ListAttachmentNatConfigurations`), driven over HTTP.
//!
//! Every call goes through the real `MultiServiceRouter`, so the restJson1 routes and the
//! label bindings are exercised as a client hits them. Nothing reaches into `crate::state`: a
//! configuration is only ever observed through the operations — the listing, and the
//! attachment's own reader, which reports `NatGatewaySupport` and `NatSystemRouteSupport`.
//!
//! The harness is the one `crate::global_network_lifecycle` defines, and the core network and
//! attachment helpers are `crate::attachment_lifecycle`'s.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_networkmanager_networkmanager::state::{
    ATTACHMENT_KIND, FIELD_CORE_NETWORK_ID, FIELD_FILTERS, FIELD_NAT_GATEWAY_RULES,
    FIELD_NAT_GATEWAY_SUPPORT, MAX_NAT_FILTER_VALUES, NAT_RULE_ACTIVATED, NAT_RULE_ACTIVATING,
    NAT_RULE_CREATING, NAT_RULE_DEACTIVATED, NAT_RULE_DEACTIVATING, NAT_RULE_DELETING,
    NAT_RULE_MODIFYING, NAT_SUPPORT_DISABLED, NAT_SUPPORT_DISABLING, NAT_SUPPORT_ENABLED,
    NAT_SUPPORT_ENABLING, STATE_AVAILABLE, STATE_PENDING_ATTACHMENT_ACCEPTANCE,
};

use crate::attachment_acceptance::{accept, core_network_with, read_vpc};
use crate::attachment_lifecycle::{
    attachment_id, core_network_at, create_vpc_attachment, subnet_arn, vpc_arn,
};
use crate::delete_attachment::requires_acceptance;
use crate::global_network_lifecycle::{error_code, Emulator};

/// How long a wait for a transition the clock owes may take before the suite gives up, and
/// how long it waits between looks.
///
/// Every wait here is on a CONDITION — a change reaching the state the clock owes it — so the
/// suite looks again until that state holds rather than sleeping for a span: the deadline is
/// generous, so a loaded or a faster host changes nothing about what is asserted.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The Region the core networks here configure an edge in, and so the Region of every
/// attachment they hold.
const EDGE: &str = "us-west-2";

/// Look again until `holds` answers true, or [`DEADLINE`] passes.
async fn poll_until<Look, Held>(what: &str, mut holds: Look)
where
    Look: FnMut() -> Held,
    Held: Future<Output = bool>,
{
    let started = Instant::now();
    loop {
        if holds().await {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {what:?}: the condition did not hold within {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `UpdateAttachmentNatConfiguration` on `attachment` with the request body `body`.
async fn update_nat(emulator: &Emulator, attachment: &str, body: Value) -> (u16, Value) {
    emulator
        .patch(&format!("/attachments/{attachment}/nat-configuration"), body)
        .await
}

/// `ListAttachmentNatConfigurations` with the request body `body`.
async fn list_nat(emulator: &Emulator, body: Value) -> (u16, Value) {
    emulator.post("/nat-configurations", body).await
}

/// The `AttachmentNatConfiguration` list of a listing answer.
fn configurations_of(case: &str, body: &Value) -> Vec<Value> {
    body["AttachmentNatConfigurations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no AttachmentNatConfigurations in {body}"))
        .clone()
}

/// The configuration the listing reports for `attachment`, or `None` where it reports none.
async fn configuration_of(emulator: &Emulator, case: &str, attachment: &str) -> Option<Value> {
    let (status, body) = list_nat(emulator, json!({ "AttachmentId": attachment })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListAttachmentNatConfigurations expected 200, got {status} with {body}"
    );
    configurations_of(case, &body).into_iter().next()
}

/// The `NatGatewaySupport` and the (rule number, state) pairs a configuration reports.
fn support_and_rules(configuration: &Value) -> (String, Vec<(i64, String)>) {
    let support = configuration["NatGatewaySupport"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let rules = configuration["NatGatewayRules"]
        .as_array()
        .map(|rules| {
            rules
                .iter()
                .map(|rule| {
                    (
                        rule["RuleNumber"].as_i64().unwrap_or_default(),
                        rule["State"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    (support, rules)
}

/// A VPC attachment of a fresh core network at [`EDGE`], answering the core network and the
/// attachment: `index` keeps the VPCs of two rows apart.
async fn attachment(emulator: &Emulator, case: &str, index: usize) -> (String, String) {
    let (_, core_network) = core_network_at(emulator, case, &[EDGE]).await;
    let id = attachment_in(emulator, case, &core_network, index).await;
    (core_network, id)
}

/// A VPC attachment of `core_network`, settled `AVAILABLE`.
async fn attachment_in(
    emulator: &Emulator,
    case: &str,
    core_network: &str,
    index: usize,
) -> String {
    let (status, created) = create_vpc_attachment(
        emulator,
        json!({
            "CoreNetworkId": core_network,
            "VpcArn": vpc_arn(EDGE, index),
            "SubnetArns": [subnet_arn(EDGE, index)],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpcAttachment expected 200, got {status} with {created}"
    );
    let id = attachment_id(case, &created["VpcAttachment"]);
    poll_until(case, || async {
        read_vpc(emulator, &id).await.1["VpcAttachment"]["Attachment"]["State"].as_str()
            == Some(STATE_AVAILABLE)
    })
    .await;
    id
}

/// The `Attachment` envelope the attachment's own reader reports.
async fn envelope(emulator: &Emulator, case: &str, attachment: &str) -> Value {
    let (status, body) = read_vpc(emulator, attachment).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetVpcAttachment expected 200, got {status} with {body}"
    );
    body["VpcAttachment"]["Attachment"].clone()
}

/// One NAT rule as a request carries it.
fn rule(number: i64, source: &str, nat: &str) -> Value {
    json!({ "RuleNumber": number, "MatchSourceCidr": source, "NatCidr": nat })
}

/// One row of the accepted table: a NAT configuration an update asks for.
struct NatCase {
    /// Names the case in every assertion message.
    name: &'static str,
    /// Whether the update asks for system routes for the NAT blocks.
    system_routes: bool,
    /// The rules the update carries.
    rules: Vec<Value>,
}

/// The accepted configurations, spanning what the rules the model documents generalise over:
/// a NAT block in each of the ranges `NatCidr` names ("the CIDR block must be within a
/// private (RFC 1918) or shared address space (RFC 6598) range": 10.0.0.0/8, 172.16.0.0/12,
/// 192.168.0.0/16 and 100.64.0.0/10), the prefix lengths at the widest and narrowest a block
/// can carry, the rule numbers at each published bound (1 to 32766), several non-overlapping
/// rules at once, and no rule at all.
fn accepted_cases() -> Vec<NatCase> {
    vec![
        NatCase {
            name: "one rule into the RFC 1918 ten-dot range",
            system_routes: true,
            rules: vec![rule(1, "192.0.2.0/24", "10.1.2.0/24")],
        },
        NatCase {
            name: "one rule into the RFC 1918 172.16 range",
            system_routes: false,
            rules: vec![rule(32766, "198.51.100.0/24", "172.20.5.0/24")],
        },
        NatCase {
            name: "one rule into the RFC 1918 192.168 range",
            system_routes: true,
            rules: vec![rule(500, "203.0.113.0/26", "192.168.7.0/26")],
        },
        NatCase {
            name: "one rule into the RFC 6598 shared range",
            system_routes: false,
            rules: vec![rule(2, "192.0.2.128/25", "100.64.3.128/25")],
        },
        NatCase {
            name: "the widest and the narrowest block a rule can carry",
            system_routes: true,
            rules: vec![
                rule(3, "11.0.0.0/8", "10.0.0.0/8"),
                rule(4, "192.0.2.1/32", "172.16.0.1/32"),
            ],
        },
        NatCase {
            name: "several non-overlapping rules",
            system_routes: false,
            rules: vec![
                rule(10, "192.0.2.0/25", "10.2.0.0/25"),
                rule(20, "192.0.2.128/25", "10.3.0.0/25"),
                rule(30, "198.51.100.0/24", "100.100.0.0/24"),
            ],
        },
        NatCase {
            name: "no rule at all",
            system_routes: true,
            rules: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn a_nat_configuration_is_applied_and_read_back_for_every_accepted_rule_set() {
    let emulator = Emulator::new();

    for (index, case) in accepted_cases().into_iter().enumerate() {
        let NatCase {
            name,
            system_routes,
            rules,
        } = case;
        let (core_network, id) = attachment(&emulator, name, index + 1).await;

        // An attachment no update has configured NAT on carries no NAT member at all, and is
        // listed by nothing: the configuration is what the update creates.
        let before = envelope(&emulator, name, &id).await;
        assert_eq!(
            (
                before["NatGatewaySupport"].as_str(),
                before["NatSystemRouteSupport"].as_bool()
            ),
            (None, None),
            "case {name:?}: an unconfigured attachment reports no NAT member, got {before}"
        );
        assert_eq!(
            configuration_of(&emulator, name, &id).await,
            None,
            "case {name:?}: an unconfigured attachment is listed by nothing"
        );

        let (status, applied) = update_nat(
            &emulator,
            &id,
            json!({
                "NatGatewaySupport": "ENABLE",
                "NatSystemRouteSupport": system_routes,
                "NatGatewayRules": rules,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: UpdateAttachmentNatConfiguration expected 200, got {status} with {applied}"
        );
        assert_eq!(
            (
                applied["AttachmentId"].as_str(),
                applied["NatGatewaySupport"].as_str(),
                applied["NatSystemRouteSupport"].as_bool()
            ),
            (Some(id.as_str()), Some(NAT_SUPPORT_ENABLING), Some(system_routes)),
            "case {name:?}: switching support on is ENABLING until the change is applied, got {applied}"
        );
        // Every rule carries what the request gave it, and waits on the support change the
        // update asked for.
        let reported: Vec<Value> = applied["NatGatewayRules"]
            .as_array()
            .unwrap_or_else(|| panic!("case {name:?}: no NatGatewayRules in {applied}"))
            .clone();
        assert_eq!(
            reported.len(),
            rules.len(),
            "case {name:?}: the update must report the rules it stored, got {applied}"
        );
        for (asked, held) in rules.iter().zip(&reported) {
            assert_eq!(
                (
                    held["RuleNumber"].as_i64(),
                    held["MatchSourceCidr"].as_str(),
                    held["NatCidr"].as_str(),
                    held["State"].as_str()
                ),
                (
                    asked["RuleNumber"].as_i64(),
                    asked["MatchSourceCidr"].as_str(),
                    asked["NatCidr"].as_str(),
                    Some(NAT_RULE_ACTIVATING)
                ),
                "case {name:?}: a rule waiting on support being switched on is ACTIVATING, got {held}"
            );
        }

        // The transition is owed by the clock: the suite looks again until support is ENABLED
        // and every rule applied, rather than timing it.
        poll_until(name, || async {
            configuration_of(&emulator, name, &id)
                .await
                .is_some_and(|held| {
                    let (support, states) = support_and_rules(&held);
                    support == NAT_SUPPORT_ENABLED
                        && states.iter().all(|(_, state)| state == NAT_RULE_ACTIVATED)
                })
        })
        .await;

        // The configuration is the attachment's own: its reader reports the two NAT members,
        // and the listing of its core network reports the same configuration.
        let after = envelope(&emulator, name, &id).await;
        assert_eq!(
            (
                after["NatGatewaySupport"].as_str(),
                after["NatSystemRouteSupport"].as_bool(),
                after["State"].as_str()
            ),
            (
                Some(NAT_SUPPORT_ENABLED),
                Some(system_routes),
                Some(STATE_AVAILABLE)
            ),
            "case {name:?}: the attachment must report the configuration it carries, got {after}"
        );
        let (status, listed) = list_nat(&emulator, json!({ "CoreNetworkId": core_network })).await;
        assert_eq!(
            status, 200,
            "case {name:?}: the listing of the core network expected 200, got {status} with {listed}"
        );
        let scoped = configurations_of(name, &listed);
        assert_eq!(
            scoped.len(),
            1,
            "case {name:?}: the core network holds one configured attachment, got {listed}"
        );
        assert_eq!(
            scoped[0],
            configuration_of(&emulator, name, &id)
                .await
                .unwrap_or_else(|| panic!("case {name:?}: the attachment must be listed")),
            "case {name:?}: the two scopes must report the same configuration, got {listed}"
        );
    }
}

/// One row of the refused table: a rule set no attachment can take, and why.
struct RefusedCase {
    name: &'static str,
    rules: Vec<Value>,
}

/// The refused rule sets, one per rule the model documents for a `NatRuleRequest`: a repeated
/// rule number ("each rule number must be unique for the attachment"), a source overlapping
/// the multicast range ("the CIDR block can't overlap with the multicast range
/// (224.0.0.0/4)"), a NAT block of another prefix length ("the prefix length must be the same
/// as the prefix length of MatchSourceCidr"), a NAT block outside the private and shared
/// ranges, two NAT blocks that overlap ("the CIDR blocks of the NAT rules of an attachment
/// can't overlap with each other"), a block named by a host address rather than by the
/// network, and a block that is no IPv4 block at all.
fn refused_cases() -> Vec<RefusedCase> {
    vec![
        RefusedCase {
            name: "a repeated rule number",
            rules: vec![
                rule(7, "192.0.2.0/24", "10.1.0.0/24"),
                rule(7, "198.51.100.0/24", "10.2.0.0/24"),
            ],
        },
        RefusedCase {
            name: "a source inside the multicast range",
            rules: vec![rule(1, "239.0.0.0/8", "10.1.0.0/8")],
        },
        RefusedCase {
            name: "a source that is the multicast range",
            rules: vec![rule(1, "224.0.0.0/4", "10.0.0.0/4")],
        },
        RefusedCase {
            name: "a NAT block of another prefix length",
            rules: vec![rule(1, "192.0.2.0/24", "10.1.0.0/25")],
        },
        RefusedCase {
            name: "a public NAT block",
            rules: vec![rule(1, "192.0.2.0/24", "8.8.8.0/24")],
        },
        RefusedCase {
            name: "a NAT block one bit outside the shared range",
            rules: vec![rule(1, "192.0.2.0/24", "100.128.0.0/24")],
        },
        RefusedCase {
            name: "two overlapping NAT blocks",
            rules: vec![
                rule(1, "192.0.2.0/8", "10.0.0.0/8"),
                rule(2, "198.51.100.0/16", "10.1.0.0/16"),
            ],
        },
        RefusedCase {
            name: "a source named by a host address",
            rules: vec![rule(1, "192.0.2.1/24", "10.1.0.0/24")],
        },
        RefusedCase {
            name: "a NAT block named by a host address",
            rules: vec![rule(1, "192.0.2.0/24", "10.1.0.1/24")],
        },
        RefusedCase {
            name: "an IPv6 block",
            rules: vec![rule(1, "2001:db8::/32", "10.1.0.0/32")],
        },
        RefusedCase {
            name: "a block that is no CIDR at all",
            rules: vec![rule(1, "not-a-block", "10.1.0.0/24")],
        },
    ]
}

#[tokio::test]
async fn a_rule_set_that_cannot_be_applied_is_refused_and_stores_nothing() {
    let emulator = Emulator::new();
    let (_, id) = attachment(&emulator, "refusals", 1).await;

    for case in refused_cases() {
        let RefusedCase { name, rules } = case;
        let (status, refused) = update_nat(
            &emulator,
            &id,
            json!({ "NatGatewaySupport": "ENABLE", "NatGatewayRules": rules }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["Fields"][0]["Name"].as_str()
            ),
            ("ValidationException", Some(FIELD_NAT_GATEWAY_RULES)),
            "case {name:?}: the refusal must name the rules member, got {refused}"
        );
        assert_eq!(
            configuration_of(&emulator, name, &id).await,
            None,
            "case {name:?}: a refused update must have stored nothing"
        );
    }

    // "Specify at least one of NatGatewaySupport, NatSystemRouteSupport, or NatGatewayRules":
    // a request naming none of them asks for no change at all.
    let (status, refused) = update_nat(&emulator, &id, json!({})).await;
    assert_eq!(
        status, 400,
        "no member at all: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        (
            error_code(&refused),
            refused["Fields"][0]["Name"].as_str()
        ),
        ("ValidationException", Some(FIELD_NAT_GATEWAY_SUPPORT)),
        "the refusal must name a member the request could have carried, got {refused}"
    );

    // An attachment id that names nothing stored is the missing-resource answer, whatever the
    // request asks for; the widths span the published bounds of the modelled `AttachmentId`
    // pattern (`^attachment-([0-9a-f]{8,17})$`).
    for unknown in [
        "attachment-0123abcd",
        "attachment-00000000ffff",
        "attachment-0123456789abcdef1",
    ] {
        let (status, body) = update_nat(
            &emulator,
            unknown,
            json!({ "NatGatewaySupport": "ENABLE" }),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {unknown:?}: expected 404, got {status} with {body}"
        );
        assert_eq!(
            (
                error_code(&body),
                body["ResourceType"].as_str(),
                body["ResourceId"].as_str()
            ),
            (
                "ResourceNotFoundException",
                Some(ATTACHMENT_KIND),
                Some(unknown)
            ),
            "case {unknown:?}: the refusal must name the attachment as the missing resource, got {body}"
        );
    }
}

#[tokio::test]
async fn replacing_the_rules_reports_what_each_change_owes_until_it_is_applied() {
    let emulator = Emulator::new();
    let (_, id) = attachment(&emulator, "replacement", 1).await;

    // The first configuration: two rules, support switched on.
    let (status, body) = update_nat(
        &emulator,
        &id,
        json!({
            "NatGatewaySupport": "ENABLE",
            "NatGatewayRules": [
                rule(1, "192.0.2.0/24", "10.1.0.0/24"),
                rule(2, "198.51.100.0/24", "10.2.0.0/24"),
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the first configuration: expected 200, got {status} with {body}"
    );
    poll_until("the first configuration settles", || async {
        configuration_of(&emulator, "settled", &id)
            .await
            .is_some_and(|held| support_and_rules(&held).0 == NAT_SUPPORT_ENABLED)
    })
    .await;

    // "Replace the NAT rules of the attachment": a rule the new list carries unchanged stays
    // as it is, one carried under other blocks is MODIFYING, a number the attachment did not
    // hold is CREATING, and one the list leaves out is DELETING until the change is applied.
    let (status, replaced) = update_nat(
        &emulator,
        &id,
        json!({
            "NatGatewayRules": [
                rule(1, "192.0.2.0/24", "10.1.0.0/24"),
                rule(2, "203.0.113.0/24", "10.5.0.0/24"),
                rule(3, "192.0.2.0/25", "172.16.9.0/25"),
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the replacement: expected 200, got {status} with {replaced}"
    );
    let (support, states) = support_and_rules(&replaced);
    assert_eq!(
        support, NAT_SUPPORT_ENABLED,
        "a replacement that asks nothing of support leaves it as it was, got {replaced}"
    );
    assert_eq!(
        states,
        vec![
            (1, NAT_RULE_ACTIVATED.to_string()),
            (2, NAT_RULE_MODIFYING.to_string()),
            (3, NAT_RULE_CREATING.to_string()),
        ],
        "each rule must report what the replacement did to it, got {replaced}"
    );

    poll_until("the replacement settles", || async {
        configuration_of(&emulator, "replaced", &id)
            .await
            .is_some_and(|held| {
                support_and_rules(&held)
                    .1
                    .iter()
                    .all(|(_, state)| state == NAT_RULE_ACTIVATED)
            })
    })
    .await;

    // A rule the next list leaves out is reported DELETING while the change is in flight and
    // is gone from the configuration once it is applied.
    let (status, shortened) = update_nat(
        &emulator,
        &id,
        json!({ "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.1.0.0/24")] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the shortened list: expected 200, got {status} with {shortened}"
    );
    assert_eq!(
        support_and_rules(&shortened).1,
        vec![
            (1, NAT_RULE_ACTIVATED.to_string()),
            (2, NAT_RULE_DELETING.to_string()),
            (3, NAT_RULE_DELETING.to_string()),
        ],
        "the rules the list leaves out must be reported as being taken out, got {shortened}"
    );
    poll_until("the removal settles", || async {
        configuration_of(&emulator, "shortened", &id)
            .await
            .is_some_and(|held| support_and_rules(&held).1 == vec![(1, NAT_RULE_ACTIVATED.to_string())])
    })
    .await;

    // Switching support off takes every rule out of use with it, and leaves the rules stored:
    // the list the update does not carry is the list that stays.
    let (status, disabled) = update_nat(
        &emulator,
        &id,
        json!({ "NatGatewaySupport": "DISABLE" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "disabling support: expected 200, got {status} with {disabled}"
    );
    assert_eq!(
        support_and_rules(&disabled),
        (
            NAT_SUPPORT_DISABLING.to_string(),
            vec![(1, NAT_RULE_DEACTIVATING.to_string())]
        ),
        "switching support off is DISABLING, and its rules DEACTIVATING, until it is applied, got {disabled}"
    );
    poll_until("the disable settles", || async {
        configuration_of(&emulator, "disabled", &id)
            .await
            .is_some_and(|held| {
                support_and_rules(&held)
                    == (
                        NAT_SUPPORT_DISABLED.to_string(),
                        vec![(1, NAT_RULE_DEACTIVATED.to_string())],
                    )
            })
    })
    .await;
    let envelope = envelope(&emulator, "disabled", &id).await;
    assert_eq!(
        envelope["NatGatewaySupport"].as_str(),
        Some(NAT_SUPPORT_DISABLED),
        "the attachment must report the support state it carries, got {envelope}"
    );
}

#[tokio::test]
async fn the_listing_is_scoped_by_the_request_and_narrowed_by_every_filter_it_carries() {
    let emulator = Emulator::new();
    let (_, core_network) = core_network_at(&emulator, "filters", &[EDGE]).await;
    let enabled = attachment_in(&emulator, "enabled", &core_network, 1).await;
    let disabled = attachment_in(&emulator, "disabled", &core_network, 2).await;
    let unconfigured = attachment_in(&emulator, "unconfigured", &core_network, 3).await;
    let (other_core, other) = attachment(&emulator, "another core network", 4).await;

    // Two configured attachments of one core network, one configured attachment of another,
    // and one attachment nobody configured NAT on.
    for (case, id, support, rules) in [
        (
            "enabled",
            &enabled,
            "ENABLE",
            json!([rule(1, "192.0.2.0/24", "10.1.0.0/24")]),
        ),
        (
            "disabled",
            &disabled,
            "DISABLE",
            json!([rule(2, "198.51.100.0/24", "172.16.4.0/24")]),
        ),
        (
            "another core network",
            &other,
            "ENABLE",
            json!([rule(3, "203.0.113.0/24", "192.168.9.0/24")]),
        ),
    ] {
        let (status, body) = update_nat(
            &emulator,
            id,
            json!({
                "NatGatewaySupport": support,
                "NatSystemRouteSupport": support == "ENABLE",
                "NatGatewayRules": rules,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the configuration: expected 200, got {status} with {body}"
        );
    }
    for id in [&enabled, &disabled, &other] {
        poll_until("every configuration settles", || async {
            configuration_of(&emulator, "settled", id)
                .await
                .is_some_and(|held| {
                    let (support, states) = support_and_rules(&held);
                    [NAT_SUPPORT_ENABLED, NAT_SUPPORT_DISABLED].contains(&support.as_str())
                        && states.iter().all(|(_, state)| {
                            [NAT_RULE_ACTIVATED, NAT_RULE_DEACTIVATED].contains(&state.as_str())
                        })
                })
        })
        .await;
    }

    let ids_of = |case: &str, body: &Value| -> Vec<String> {
        configurations_of(case, body)
            .iter()
            .map(|held| held["AttachmentId"].as_str().unwrap_or_default().to_string())
            .collect()
    };

    // The scope: one core network's configured attachments, one attachment's own, and an
    // attachment nobody configured, which is listed by nothing.
    let mut in_core = vec![enabled.clone(), disabled.clone()];
    in_core.sort();
    for (case, request, expected) in [
        (
            "the core network",
            json!({ "CoreNetworkId": core_network }),
            in_core.clone(),
        ),
        (
            "one attachment",
            json!({ "AttachmentId": enabled }),
            vec![enabled.clone()],
        ),
        (
            "an unconfigured attachment",
            json!({ "AttachmentId": unconfigured }),
            Vec::new(),
        ),
        (
            "the other core network",
            json!({ "CoreNetworkId": other_core }),
            vec![other.clone()],
        ),
        (
            // "If you specify both an attachment ID and a core network ID, the attachment ID
            // is used": the core network is not a second condition the attachment also has to
            // satisfy, so one of ANOTHER core network is still reported.
            "an attachment of another core network, named beside this one",
            json!({ "CoreNetworkId": core_network, "AttachmentId": other }),
            vec![other.clone()],
        ),
        (
            "an attachment named beside the core network that holds it",
            json!({ "CoreNetworkId": core_network, "AttachmentId": enabled }),
            vec![enabled.clone()],
        ),
        (
            // The overridden core network id is not used at all, so one that names nothing
            // stored is not looked up either.
            "an attachment named beside a core network that does not exist",
            json!({
                "CoreNetworkId": "core-network-0123456789abcdef1",
                "AttachmentId": enabled,
            }),
            vec![enabled.clone()],
        ),
    ] {
        let (status, body) = list_nat(&emulator, request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {body}"
        );
        assert_eq!(
            ids_of(case, &body),
            expected,
            "case {case:?}: the listing must report the configurations of its scope, got {body}"
        );
    }

    // Each filter selects on one part of a configuration: the two on the configuration
    // itself, and the four on a rule of it. Every row names the attachments it must select.
    for (case, filters, expected) in [
        (
            "nat-gateway-support matching one",
            json!({ "nat-gateway-support": [NAT_SUPPORT_ENABLED] }),
            vec![enabled.clone()],
        ),
        (
            "nat-gateway-support matching the other",
            json!({ "nat-gateway-support": [NAT_SUPPORT_DISABLED] }),
            vec![disabled.clone()],
        ),
        (
            "nat-gateway-support matching neither",
            json!({ "nat-gateway-support": [NAT_SUPPORT_ENABLING] }),
            Vec::new(),
        ),
        (
            "two values of one filter are joined with OR",
            json!({ "nat-gateway-support": [NAT_SUPPORT_ENABLED, NAT_SUPPORT_DISABLED] }),
            in_core.clone(),
        ),
        (
            "nat-system-route-support",
            json!({ "nat-system-route-support": ["true"] }),
            vec![enabled.clone()],
        ),
        (
            "rule-number",
            json!({ "rule-number": ["2"] }),
            vec![disabled.clone()],
        ),
        (
            "match-source-cidr",
            json!({ "match-source-cidr": ["192.0.2.0/24"] }),
            vec![enabled.clone()],
        ),
        (
            "nat-cidr",
            json!({ "nat-cidr": ["172.16.4.0/24"] }),
            vec![disabled.clone()],
        ),
        (
            "nat-rule-state",
            json!({ "nat-rule-state": [NAT_RULE_DEACTIVATED] }),
            vec![disabled.clone()],
        ),
        (
            "two filters are joined with AND",
            json!({
                "nat-gateway-support": [NAT_SUPPORT_ENABLED],
                "rule-number": ["1"],
            }),
            vec![enabled.clone()],
        ),
        (
            "two filters that select no configuration together",
            json!({
                "nat-gateway-support": [NAT_SUPPORT_ENABLED],
                "rule-number": ["2"],
            }),
            Vec::new(),
        ),
    ] {
        let (status, body) = list_nat(
            &emulator,
            json!({ "CoreNetworkId": core_network, "Filters": filters }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {body}"
        );
        assert_eq!(
            ids_of(case, &body),
            expected,
            "case {case:?}: the filter must select the configurations that carry its value, got {body}"
        );
    }

    // A request that scopes the listing to neither a core network nor an attachment, a filter
    // name that selects on no part of a configuration, and more filter values than the member
    // publishes are each refused.
    for (case, request, member) in [
        ("no scope at all", json!({}), FIELD_CORE_NETWORK_ID),
        (
            "an unknown filter name",
            json!({ "CoreNetworkId": core_network, "Filters": { "nat-gateway": ["ENABLED"] } }),
            FIELD_FILTERS,
        ),
        (
            "one value past the published maximum",
            json!({
                "CoreNetworkId": core_network,
                "Filters": {
                    "rule-number": (1..=MAX_NAT_FILTER_VALUES + 1)
                        .map(|number| number.to_string())
                        .collect::<Vec<String>>(),
                },
            }),
            FIELD_FILTERS,
        ),
    ] {
        let (status, refused) = list_nat(&emulator, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["Fields"][0]["Name"].as_str()
            ),
            ("ValidationException", Some(member)),
            "case {case:?}: the refusal must name the member at fault, got {refused}"
        );
    }

    // An id that names nothing stored is the missing-resource answer, rather than an empty
    // page that would not say which was missing.
    for (case, request, kind, id) in [
        (
            "an unknown core network",
            json!({ "CoreNetworkId": "core-network-0123456789abcdef1" }),
            "core-network",
            "core-network-0123456789abcdef1",
        ),
        (
            "an unknown attachment",
            json!({ "AttachmentId": "attachment-0123456789abcdef1" }),
            ATTACHMENT_KIND,
            "attachment-0123456789abcdef1",
        ),
    ] {
        let (status, refused) = list_nat(&emulator, request).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["ResourceType"].as_str(),
                refused["ResourceId"].as_str()
            ),
            ("ResourceNotFoundException", Some(kind), Some(id)),
            "case {case:?}: the refusal must name the missing resource, got {refused}"
        );
    }

    // One configuration per page: following the tokens walks every configuration of the core
    // network exactly once.
    let mut walked: Vec<String> = Vec::new();
    let mut request = json!({ "CoreNetworkId": core_network, "MaxResults": 1 });
    loop {
        let (status, page) = list_nat(&emulator, request.clone()).await;
        assert_eq!(
            status, 200,
            "the paged listing: expected 200, got {status} with {page}"
        );
        walked.extend(ids_of("the paged listing", &page));
        match page["NextToken"].as_str() {
            Some(token) => {
                request = json!({
                    "CoreNetworkId": core_network,
                    "MaxResults": 1,
                    "NextToken": token,
                });
            }
            None => break,
        }
    }
    assert_eq!(
        walked, in_core,
        "following the tokens must walk every configuration of the core network exactly once"
    );
}

#[tokio::test]
async fn an_attachment_pending_acceptance_stores_its_configuration_until_it_is_accepted() {
    let emulator = Emulator::new();

    // A core network whose policy holds every new attachment for an acceptance: the attachment
    // its create answers is PENDING_ATTACHMENT_ACCEPTANCE, and nothing the clock does moves it.
    let core_network =
        core_network_with(&emulator, "pending acceptance", EDGE, &requires_acceptance()).await;
    let id = {
        let (status, created) = create_vpc_attachment(
            &emulator,
            json!({
                "CoreNetworkId": core_network,
                "VpcArn": vpc_arn(EDGE, 1),
                "SubnetArns": [subnet_arn(EDGE, 1)],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateVpcAttachment expected 200, got {status} with {created}"
        );
        attachment_id("pending acceptance", &created["VpcAttachment"])
    };

    // "If the attachment is pending acceptance, the NAT configuration is stored and is
    // applied after the attachment is accepted": the configuration is taken, and both the
    // support state and every rule report the acceptance they are waiting for.
    let (status, stored) = update_nat(
        &emulator,
        &id,
        json!({
            "NatGatewaySupport": "ENABLE",
            "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.1.0.0/24")],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the configuration of a pending attachment: expected 200, got {status} with {stored}"
    );
    assert_eq!(
        support_and_rules(&stored),
        (
            STATE_PENDING_ATTACHMENT_ACCEPTANCE.to_string(),
            vec![(1, STATE_PENDING_ATTACHMENT_ACCEPTANCE.to_string())]
        ),
        "a configuration waiting for the attachment's acceptance reports that wait, got {stored}"
    );
    let envelope = envelope(&emulator, "pending acceptance", &id).await;
    assert_eq!(
        (
            envelope["State"].as_str(),
            envelope["NatGatewaySupport"].as_str()
        ),
        (
            Some(STATE_PENDING_ATTACHMENT_ACCEPTANCE),
            Some(STATE_PENDING_ATTACHMENT_ACCEPTANCE)
        ),
        "storing a configuration must not start an attachment nobody has accepted, got {envelope}"
    );

    // The acceptance is what starts applying it.
    let (status, accepted) = accept(&emulator, &id).await;
    assert_eq!(
        status, 200,
        "AcceptAttachment expected 200, got {status} with {accepted}"
    );
    poll_until("the configuration is applied once accepted", || async {
        configuration_of(&emulator, "accepted", &id)
            .await
            .is_some_and(|held| {
                support_and_rules(&held)
                    == (
                        NAT_SUPPORT_ENABLED.to_string(),
                        vec![(1, NAT_RULE_ACTIVATED.to_string())],
                    )
            })
    })
    .await;
}

#[tokio::test]
async fn one_client_token_applies_a_single_nat_configuration_change() {
    let emulator = Emulator::new();
    let (_, id) = attachment(&emulator, "idempotency", 1).await;

    // Each row: what the retry changes about the request the token first carried, and the
    // status it must answer — nothing changed is the configuration the first call stored,
    // anything else a conflict.
    let token = "token-for-one-nat-change";
    let body = json!({
        "NatGatewaySupport": "ENABLE",
        "NatSystemRouteSupport": true,
        "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.1.0.0/24")],
        "ClientToken": token,
    });
    let (status, applied) = update_nat(&emulator, &id, body.clone()).await;
    assert_eq!(
        status, 200,
        "the first change under a client token: expected 200, got {status} with {applied}"
    );

    for (case, retried, expected) in [
        ("the same request", body.clone(), 200),
        (
            "another support value",
            json!({
                "NatGatewaySupport": "DISABLE",
                "NatSystemRouteSupport": true,
                "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.1.0.0/24")],
                "ClientToken": token,
            }),
            409,
        ),
        (
            "another rule",
            json!({
                "NatGatewaySupport": "ENABLE",
                "NatSystemRouteSupport": true,
                "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.2.0.0/24")],
                "ClientToken": token,
            }),
            409,
        ),
        (
            "another system-route answer",
            json!({
                "NatGatewaySupport": "ENABLE",
                "NatSystemRouteSupport": false,
                "NatGatewayRules": [rule(1, "192.0.2.0/24", "10.1.0.0/24")],
                "ClientToken": token,
            }),
            409,
        ),
    ] {
        let (status, answer) = update_nat(&emulator, &id, retried).await;
        assert_eq!(
            status, expected,
            "case {case:?}: the token retried: expected {expected}, got {status} with {answer}"
        );
        if expected == 200 {
            assert_eq!(
                answer["NatGatewayRules"], applied["NatGatewayRules"],
                "case {case:?}: the token must answer the configuration it first stored, got {answer}"
            );
        } else {
            assert_eq!(
                (
                    error_code(&answer),
                    answer["ResourceId"].as_str(),
                    answer["ResourceType"].as_str()
                ),
                (
                    "ConflictException",
                    Some(id.as_str()),
                    Some(ATTACHMENT_KIND)
                ),
                "case {case:?}: the conflict must name the attachment the token configured, got {answer}"
            );
        }
    }

    // The first change is the only one that was applied: once it settles the attachment
    // carries exactly the rule that request named.
    poll_until("the change settles", || async {
        configuration_of(&emulator, "settled", &id)
            .await
            .is_some_and(|held| {
                support_and_rules(&held)
                    == (
                        NAT_SUPPORT_ENABLED.to_string(),
                        vec![(1, NAT_RULE_ACTIVATED.to_string())],
                    )
            })
    })
    .await;
    let held = configuration_of(&emulator, "settled", &id)
        .await
        .unwrap_or_else(|| panic!("the attachment must carry its configuration"));
    assert_eq!(
        (
            held["NatSystemRouteSupport"].as_bool(),
            held["NatGatewayRules"][0]["NatCidr"].as_str()
        ),
        (Some(true), Some("10.1.0.0/24")),
        "the refused retries must have changed nothing, got {held}"
    );
}
