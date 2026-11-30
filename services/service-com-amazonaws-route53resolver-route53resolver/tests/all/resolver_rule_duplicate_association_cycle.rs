// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the whole duplicate-association cycle of
//! `AssociateResolverRule`: the refusal of a rule/VPC pair the store already
//! holds an association for, what that refusal leaves behind, and the associate
//! of the very same pair once its association has been taken out again.
//!
//! The rule these span: a Resolver rule is associated with one VPC at most once,
//! so an associate naming a pair the store already holds an association for is
//! refused with this service's coded sentence for a resource that already
//! exists, whose ONLY variable parts are the rule and the VPC the REQUEST named;
//! nothing is written; and the pair becomes associable again as soon as that
//! association is disassociated. Neither the wording nor the outcome varies with
//! anything outside the pair — not the association's `Name`, not the status the
//! association has reached, not how many other VPCs the rule is associated with,
//! and not the id of the association already in place, which the sentence never
//! names.
//!
//! [`super::resolver_rule_error_bodies`] asserts that sentence over the form and
//! the length of the VPC id; this suite is the cycle around it and the
//! dimensions that sit OUTSIDE the pair.
//!
//! Every case goes over the wire the service actually speaks (awsJson1_1,
//! `POST /` with `X-Amz-Target: Route53Resolver.<OperationName>`), through the
//! same router the emulator mounts, so what is asserted is the HTTP behaviour
//! and not a handler called directly. The transport helpers are the shared ones
//! in [`super::harness`] and the rule fixtures the ones in
//! [`super::resolver_rule_deletion`].

use serde_json::{json, Value};

use super::harness::{
    call, emulator, error_type, ok, settled_rule_association, string_member, without_status,
    Emulator,
};
use super::resolver_rule_deletion::{forward_rule, outbound_endpoint};

/// The Route 53 Resolver service error code of the `ResourceExistsException`
/// `AssociateResolverRule` answers for a rule and a VPC that are already
/// associated with each other, from the recorded body of that refusal.
const CODE_ASSOCIATION_EXISTS: &str = "RSLVR-00704";

/// One row of the duplicate table: what differs about the association already in
/// place and about the request that duplicates it — none of which the refusal
/// may vary with, because none of it is part of the pair.
struct DuplicateCase {
    case: &'static str,
    /// The VPC the pair under test is made with.
    vpc: &'static str,
    /// The `Name` the associate that made the pair carried, when it carried one.
    first_name: Option<&'static str>,
    /// The `Name` the duplicate carries, when it carries one.
    duplicate_name: Option<&'static str>,
    /// Whether the association already in place is waited out to the status the
    /// clock owes it before the duplicate is made.
    settled: bool,
    /// Other VPCs the same rule is associated with when the duplicate is made.
    other_vpcs: &'static [&'static str],
}

const DUPLICATE_CASES: &[DuplicateCase] = &[
    DuplicateCase {
        case: "the pair's association is still provisioning",
        vpc: "vpc-00000000000000071",
        first_name: None,
        duplicate_name: None,
        settled: false,
        other_vpcs: &[],
    },
    DuplicateCase {
        case: "the pair's association has settled",
        vpc: "vpc-00000000000000072",
        first_name: None,
        duplicate_name: None,
        settled: true,
        other_vpcs: &[],
    },
    DuplicateCase {
        case: "the duplicate names a different association Name",
        vpc: "vpc-00000000000000073",
        first_name: Some("first-association"),
        duplicate_name: Some("second-association"),
        settled: false,
        other_vpcs: &[],
    },
    DuplicateCase {
        case: "the duplicate carries no Name where the first one did",
        vpc: "vpc-00000000000000074",
        first_name: Some("named-association"),
        duplicate_name: None,
        settled: false,
        other_vpcs: &[],
    },
    DuplicateCase {
        case: "the rule is associated with two other VPCs as well",
        vpc: "vpc-00000000000000075",
        first_name: None,
        duplicate_name: None,
        settled: false,
        other_vpcs: &["vpc-00000000000000076", "vpc-00000000000000077"],
    },
];

/// A duplicate associate is refused with the coded sentence that names the pair
/// the REQUEST sent and nothing else, and the association already in place is
/// left exactly as it was.
#[tokio::test]
async fn the_duplicate_sentence_names_only_the_pair() {
    let router = emulator();
    let endpoint = outbound_endpoint(&router, "endpoint-duplicate-cycle-table").await;
    let rule_id = forward_rule(
        &router,
        "rule-duplicate-cycle-table",
        "duplicate-cycle.example.com",
        &endpoint,
    )
    .await;

    for row in DUPLICATE_CASES {
        let case = row.case;
        let existing = associate(&router, &rule_id, row.vpc, row.first_name, case).await;
        for other in row.other_vpcs {
            associate(&router, &rule_id, other, None, case).await;
        }
        if row.settled {
            settled_rule_association(&router, &existing, case).await;
        }
        let before = pair_associations(&router, &rule_id, row.vpc).await;
        assert_eq!(
            before.len(),
            1,
            "case {case:?}: the pair must hold exactly one association before the duplicate, got \
             {before:?}"
        );

        let (status, parsed) = call(
            &router,
            "AssociateResolverRule",
            associate_request(&rule_id, row.vpc, row.duplicate_name),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the duplicate must be refused with HTTP 400, got {status}: {parsed}"
        );
        assert!(
            error_type(&parsed).contains("ResourceExistsException"),
            "case {case:?}: expected ResourceExistsException, got {parsed}"
        );
        let expected = format!(
            r#"[{CODE_ASSOCIATION_EXISTS}] Resolver rule "{rule_id}" is already associated with VPC "{vpc}"."#,
            vpc = row.vpc
        );
        let message = string_member(&parsed, "Message");
        assert_eq!(
            message, expected,
            "case {case:?}: expected Message {expected:?}, got {message:?}"
        );
        assert_eq!(
            string_member(&parsed, "ResourceType"),
            "ResolverRuleAssociation",
            "case {case:?}: expected the association's resource type, got {parsed}"
        );

        // Nothing outside the pair the request named is reported back: neither
        // the association already in place, nor any other VPC the rule is
        // associated with, nor the `Name` either request carried.
        assert!(
            !message.contains(&existing),
            "case {case:?}: the sentence must not name the association already in place, got \
             {message:?}"
        );
        for other in row.other_vpcs {
            assert!(
                !message.contains(other),
                "case {case:?}: the sentence must name only the requested VPC, got {message:?}"
            );
        }
        for name in [row.first_name, row.duplicate_name].into_iter().flatten() {
            assert!(
                !message.contains(name),
                "case {case:?}: the sentence must not name the association's Name, got {message:?}"
            );
        }

        // The refused associate wrote nothing: the pair still holds the one
        // association it held, with the id and the `Name` the associate that
        // made it reported.
        let after = pair_associations(&router, &rule_id, row.vpc).await;
        assert_eq!(
            after, before,
            "case {case:?}: the refused associate must write nothing"
        );
        let read = ok(
            &router,
            "GetResolverRuleAssociation",
            json!({ "ResolverRuleAssociationId": existing.clone() }),
        )
        .await;
        let association = read
            .get("ResolverRuleAssociation")
            .unwrap_or_else(|| panic!("case {case:?}: the read answers an association, got {read}"));
        assert_eq!(
            string_member(association, "Id"),
            existing,
            "case {case:?}: the association already in place must survive, got {read}"
        );
        // Asserted as the MEMBER and not as a string, so a `Name` the
        // association never carried is told apart from an empty one.
        assert_eq!(
            association.get("Name").and_then(Value::as_str),
            row.first_name,
            "case {case:?}: the refused duplicate must not rename the association, got {read}"
        );
    }
}

/// The pair a duplicate is refused for associates again as soon as its
/// association is disassociated, and the refusal comes back for every fresh
/// association made from that same pair: the refusal is conditioned on the
/// association the store HOLDS, and not on the pair ever having been associated.
#[tokio::test]
async fn a_disassociated_pair_associates_again() {
    let router = emulator();
    let endpoint = outbound_endpoint(&router, "endpoint-duplicate-cycle-loop").await;
    let rule_id = forward_rule(
        &router,
        "rule-duplicate-cycle-loop",
        "cycles.example.com",
        &endpoint,
    )
    .await;
    let vpc = "vpc-00000000000000081";
    let expected = format!(
        r#"[{CODE_ASSOCIATION_EXISTS}] Resolver rule "{rule_id}" is already associated with VPC "{vpc}"."#
    );

    // The pair goes round the cycle more than once, so a row is made both from a
    // pair that was never associated and from one whose association was taken
    // out again.
    let mut minted: Vec<String> = Vec::new();
    for cycle in 1..=3u32 {
        let case = format!("cycle {cycle}");
        let made = associate(&router, &rule_id, vpc, None, &case).await;
        assert!(
            !minted.contains(&made),
            "case {case:?}: an associate must mint an association of its own, it reported \
             {made:?} again"
        );
        minted.push(made.clone());

        let (status, parsed) = call(
            &router,
            "AssociateResolverRule",
            associate_request(&rule_id, vpc, None),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the duplicate must be refused with HTTP 400, got {status}: {parsed}"
        );
        let message = string_member(&parsed, "Message");
        assert_eq!(
            message, expected,
            "case {case:?}: expected Message {expected:?}, got {message:?}"
        );

        let held = pair_associations(&router, &rule_id, vpc).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: exactly one association of the pair must survive the duplicate, got \
             {held:?}"
        );

        let gone = ok(
            &router,
            "DisassociateResolverRule",
            json!({ "ResolverRuleId": rule_id.clone(), "VPCId": vpc }),
        )
        .await;
        let association = gone
            .get("ResolverRuleAssociation")
            .unwrap_or_else(|| panic!("case {case:?}: the disassociate answers one, got {gone}"));
        assert_eq!(
            string_member(association, "Id"),
            made,
            "case {case:?}: the disassociate must report the association it took out, got {gone}"
        );
        assert!(
            pair_associations(&router, &rule_id, vpc).await.is_empty(),
            "case {case:?}: the disassociated pair must hold no association"
        );
    }
}

/// The request `AssociateResolverRule` is driven with: the pair, and the `Name`
/// the caller sends when it sends one.
fn associate_request(rule: &str, vpc: &str, name: Option<&str>) -> Value {
    let mut request = json!({ "ResolverRuleId": rule, "VPCId": vpc });
    if let Some(name) = name {
        request["Name"] = json!(name);
    }
    request
}

/// Associate `rule` with `vpc` under `name`, and answer the association's `Id`.
///
/// The association is made WITH a VPC of the caller's account, which
/// `AssociateResolverRule` resolves against the account's own Amazon EC2 store,
/// so the VPC is registered there first.
async fn associate(
    router: &Emulator,
    rule: &str,
    vpc: &str,
    name: Option<&str>,
    case: &str,
) -> String {
    router.hold_vpcs([vpc]);
    let made = ok(
        router,
        "AssociateResolverRule",
        associate_request(rule, vpc, name),
    )
    .await;
    let association = made
        .get("ResolverRuleAssociation")
        .unwrap_or_else(|| panic!("case {case:?}: the associate answers one, got {made}"));
    let id = string_member(association, "Id");
    assert!(
        !id.is_empty(),
        "case {case:?}: the association must report its Id, got {made}"
    );
    id
}

/// The associations `ListResolverRuleAssociations` reports for the pair
/// (`rule`, `vpc`), each with the one member the clock is allowed to move
/// dropped, so two readings of the same store compare equal.
async fn pair_associations(router: &Emulator, rule: &str, vpc: &str) -> Vec<Value> {
    let listed = ok(router, "ListResolverRuleAssociations", json!({})).await;
    listed
        .get("ResolverRuleAssociations")
        .and_then(Value::as_array)
        .map(|associations| {
            associations
                .iter()
                .filter(|association| {
                    string_member(association, "ResolverRuleId") == rule
                        && string_member(association, "VPCId") == vpc
                })
                .map(without_status)
                .collect()
        })
        .unwrap_or_default()
}
