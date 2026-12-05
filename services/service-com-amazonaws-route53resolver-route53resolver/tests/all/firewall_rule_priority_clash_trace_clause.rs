// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CLAUSE the refusal of a DNS Firewall rule write closes
//! with when the `Priority` it asks for is one another rule of the same rule group
//! already holds.
//!
//! RULE: the refusal states the service-coded sentence for that fault — the code,
//! the fault naming the rule group THE REQUEST named, and the sentence that says
//! what to send instead — and closes it with the trace clause of the request:
//! ` Trace Id: "<Root>"`, where `<Root>` is the trace the request's
//! `X-Amzn-Trace-Id` header named and one the service minted for the request where
//! the caller named none. Route 53 Resolver terminates this refusal with that
//! clause whichever operation makes the write, so the message a create is refused
//! with and the message an update is refused with differ in nothing.
//!
//! The table spans what the rule generalises over: the operation that asks for the
//! held priority (`CreateFirewallRule`, which adds a rule, and
//! `UpdateFirewallRule`, which moves one), the priority asked for, and the tracing
//! header the request carries (none, a chain the caller started, and a header that
//! names no trace at all).
//!
//! The trace id's VALUE is a per-run one, so what is pinned is the fixed text, the
//! FORM of the clause, that a chain the caller started is reported under that
//! chain's own root, and that a trace the service mints is the request's own and
//! never repeated for another. The SENTENCE is the one
//! [`super::firewall_rule_priority_uniqueness`] writes out, shared rather than
//! copied, so the wording lives in one place.
//!
//! Every case goes over the wire the service actually speaks (awsJson1_1, `POST /`
//! with `X-Amz-Target: Route53Resolver.<OperationName>`), through the same router
//! the emulator mounts. The transport helpers are the shared ones in
//! [`super::harness`].

use serde_json::{json, Value};

use super::firewall_rule_priority_uniqueness::expected_message;
use super::harness::{
    call_tracing, emulator, error_type, ok, string_member, traced_message, tracing_chain, Emulator,
};

/// The tracing header a request carries, and what the clause of its refusal has to
/// report.
enum Tracing {
    /// The caller sends no tracing header, so the service reports the refusal
    /// under a trace it minted for the request.
    Absent,
    /// The caller starts a chain, named by the index
    /// [`super::harness::tracing_chain`] writes one under: that chain's own `Root`
    /// is what the clause must report.
    Chain(u32),
    /// The caller sends a header that names no trace at all, which leaves the
    /// service as much to go on as sending none.
    NoTrace(&'static str),
}

/// One row of the table: the operation that asks for a priority the group already
/// holds, the priority it asks for, and the tracing header the request carries.
struct Clash {
    case: &'static str,
    /// The operation that makes the write.
    operation: &'static str,
    /// The priority the rule already in the group holds, which the row asks for
    /// again.
    priority: i64,
    tracing: Tracing,
}

/// Create one rule group and answer the id Route 53 Resolver minted for it.
async fn rule_group(router: &Emulator, name: &str) -> String {
    let created = ok(
        router,
        "CreateFirewallRuleGroup",
        json!({ "CreatorRequestId": format!("clash-group-{name}"), "Name": name }),
    )
    .await;
    string_member(
        created
            .get("FirewallRuleGroup")
            .unwrap_or_else(|| panic!("the create answers a rule group, got {created}")),
        "Id",
    )
}

/// Create one domain list and answer the id Route 53 Resolver minted for it.
async fn domain_list(router: &Emulator, name: &str) -> String {
    let created = ok(
        router,
        "CreateFirewallDomainList",
        json!({ "CreatorRequestId": format!("clash-list-{name}"), "Name": name }),
    )
    .await;
    string_member(
        created
            .get("FirewallDomainList")
            .unwrap_or_else(|| panic!("the create answers a domain list, got {created}")),
        "Id",
    )
}

/// Create one rule of `group` matching against `list` at `priority`.
async fn rule(router: &Emulator, group: &str, list: &str, name: &str, priority: i64) {
    ok(
        router,
        "CreateFirewallRule",
        json!({
            "CreatorRequestId": format!("clash-rule-{name}"),
            "FirewallRuleGroupId": group,
            "FirewallDomainListId": list,
            "Name": name,
            "Priority": priority,
            "Action": "ALLOW",
        }),
    )
    .await;
}

/// EITHER write of a DNS Firewall rule refuses a priority the group already holds
/// with the one coded sentence naming that group, closed with the trace clause of
/// the REQUEST: the `Root` the caller's `X-Amzn-Trace-Id` named, and one minted for
/// the request where the caller named none.
#[tokio::test]
async fn either_write_closes_the_refusal_with_the_trace_of_the_request() {
    let rows = [
        Clash {
            case: "a create with no tracing header at all",
            operation: "CreateFirewallRule",
            priority: 100,
            tracing: Tracing::Absent,
        },
        Clash {
            case: "a create continuing the chain the caller started",
            operation: "CreateFirewallRule",
            priority: 9_900,
            tracing: Tracing::Chain(0x2203),
        },
        Clash {
            case: "a create whose header names no trace",
            operation: "CreateFirewallRule",
            priority: 1,
            tracing: Tracing::NoTrace("Sampled=0"),
        },
        Clash {
            case: "an update with no tracing header at all",
            operation: "UpdateFirewallRule",
            priority: 250,
            tracing: Tracing::Absent,
        },
        Clash {
            case: "an update continuing the chain the caller started",
            operation: "UpdateFirewallRule",
            priority: 7_000,
            tracing: Tracing::Chain(0x2204),
        },
        Clash {
            case: "an update whose header names no trace",
            operation: "UpdateFirewallRule",
            priority: 2_147_483_647,
            tracing: Tracing::NoTrace("Self=1-6b100000-000000000000000000000000"),
        },
    ];

    let router = emulator();
    // The traces the service MINTED, so no two rows can be answered under one.
    let mut minted: Vec<String> = Vec::new();

    for Clash {
        case,
        operation,
        priority,
        tracing,
    } in rows
    {
        // A rule group and two match sources per row, so the clash each row
        // asserts is the one it set up.
        let slug = case.replace(' ', "-");
        let group = rule_group(&router, &slug).await;
        let held_list = domain_list(&router, &format!("held-{slug}")).await;
        let asked_list = domain_list(&router, &format!("asked-{slug}")).await;
        rule(
            &router,
            &group,
            &held_list,
            &format!("held-{slug}"),
            priority,
        )
        .await;

        let asked: Value = if operation == "CreateFirewallRule" {
            // A SECOND rule of the group, asking for the priority the first holds.
            json!({
                "CreatorRequestId": format!("clash-asked-{slug}"),
                "FirewallRuleGroupId": group,
                "FirewallDomainListId": asked_list,
                "Name": format!("asked-{slug}"),
                "Priority": priority,
                "Action": "ALLOW",
            })
        } else {
            // A rule the group holds at another priority, MOVED onto the held one.
            rule(
                &router,
                &group,
                &asked_list,
                &format!("moved-{slug}"),
                priority - 1,
            )
            .await;
            json!({
                "FirewallRuleGroupId": group,
                "FirewallDomainListId": asked_list,
                "Priority": priority,
            })
        };

        let (header, named_root) = match tracing {
            Tracing::Absent => (None, None),
            Tracing::Chain(index) => {
                let (header, root) = tracing_chain(index);
                (Some(header), Some(root))
            }
            Tracing::NoTrace(header) => (Some(header.to_string()), None),
        };
        let (status, refusal) = call_tracing(&router, operation, asked, header.as_deref()).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the write must answer HTTP 400, got {status}: {refusal}"
        );
        let answered = error_type(&refusal);
        assert!(
            answered.contains("ValidationException"),
            "case {case:?}: the write must answer ValidationException, got {answered:?}: {refusal}"
        );

        let message = string_member(&refusal, "Message");
        // The clause is read back through the one reading of X-Ray's own form the
        // services share, so a message closing with anything else is no clause at
        // all.
        let (stated, trace) = traced_message(&message).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the message to close with the trace clause of the \
                 request, got {message:?}"
            )
        });
        assert_eq!(
            stated,
            expected_message(&group),
            "case {case:?}: expected the coded sentence naming the rule group the request named, \
             got {stated:?}"
        );
        match named_root {
            Some(root) => assert_eq!(
                trace, root,
                "case {case:?}: expected the clause to report the chain the caller started, \
                 got {trace:?}"
            ),
            None => {
                if let Some(sent) = header.as_deref() {
                    assert!(
                        !message.contains(sent),
                        "case {case:?}: a header that names no trace is not echoed into the \
                         refusal, got {message:?}"
                    );
                }
                minted.push(trace.to_string());
            }
        }
    }

    let mut distinct = minted.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "a trace the service mints is this request's own, so no two minted clauses may repeat, \
         got {minted:?}"
    );
}
