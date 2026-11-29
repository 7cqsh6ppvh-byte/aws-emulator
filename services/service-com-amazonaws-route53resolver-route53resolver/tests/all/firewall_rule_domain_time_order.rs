// SPDX-License-Identifier: CC0-1.0

//! `ListFirewallRuleDomains` orders an AutoAllowlist rule's domains by the INSTANT each
//! `AddedTime` names.
//!
//! RULE: `QueryOptions$SortBy` `TIME_ADDED` — the attribute the operation sorts by when the
//! request names none — orders the reported domains by the point in time their `AddedTime`
//! states, descending unless `SortOrder` says `ASC`, with the order DNS Firewall recorded them
//! in deciding between two domains added at the same instant. A timestamp is rendered with only
//! as many fractional digits as its instant needs, so two stored timestamps of unequal precision
//! must still compare as instants: the text that spells one is not its order.
//!
//! That is what a client sees as "newest first". It cannot be pinned from the wire alone, because
//! the instants a recording call stamps are the host clock's and the digits they render with are
//! whatever those instants need; so each row here RECORDS its domains over the wire and then sets
//! the stored `AddedTime` of each to a timestamp it chose, through the one store the handler
//! reads. The read under test stays the wire's.
//!
//! The rows differ along what the rule generalises over: fractional parts of unequal length, a
//! whole second beside a fraction of one, instants across a minute and an hour boundary, and
//! domains sharing one instant — where the recorded order is the whole answer. The first two rows
//! are the ones a lexicographic comparison gets wrong (`…:00.861Z` sorts above `…:00.86128Z`
//! character by character while naming the EARLIER instant), which is the defect this suite
//! pins against.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_route53resolver_route53resolver::state::{
    firewall_domain_canonical, service_state,
};

use super::harness::{emulator_on, ok, string_member, Emulator};

/// One row: the case, and the domains it records in the order it records them, each with the
/// `AddedTime` the store is then set to carry for it.
struct Row {
    case: &'static str,
    /// `(domain, AddedTime)`, in the order the row records them.
    recorded: &'static [(&'static str, &'static str)],
    /// The domains the default (descending) read must report, in order — read off the instants
    /// the row's timestamps name, newest first, the recorded order breaking a tie.
    newest_first: &'static [&'static str],
}

const ROWS: &[Row] = &[
    // `…T00:00:00.861Z` names an EARLIER instant than `…T00:00:00.86128Z`, and a character-by
    // -character comparison puts it after it (`Z` is greater than `2`), so a text sort reports
    // this row exactly backwards.
    Row {
        case: "fractional parts of unequal length",
        recorded: &[
            ("first.alpha.example.test", "2026-01-01T00:00:00.861Z"),
            ("second.alpha.example.test", "2026-01-01T00:00:00.86128Z"),
            ("third.alpha.example.test", "2026-01-01T00:00:00.8612Z"),
        ],
        newest_first: &[
            "second.alpha.example.test.",
            "third.alpha.example.test.",
            "first.alpha.example.test.",
        ],
    },
    // A whole second renders with no fractional part at all, which a text sort puts above every
    // fraction of that same second (`Z` is greater than `.`).
    Row {
        case: "a whole second beside a fraction of one",
        recorded: &[
            ("one.beta.example.test", "2026-03-04T05:06:01Z"),
            ("two.beta.example.test", "2026-03-04T05:06:01.5Z"),
            ("three.beta.example.test", "2026-03-04T05:06:02Z"),
        ],
        newest_first: &[
            "three.beta.example.test.",
            "two.beta.example.test.",
            "one.beta.example.test.",
        ],
    },
    Row {
        case: "instants across a minute and an hour boundary",
        recorded: &[
            ("early.gamma.example.test", "2026-07-08T00:00:59.9Z"),
            ("later.gamma.example.test", "2026-07-08T00:01:00Z"),
            ("latest.gamma.example.test", "2026-07-08T01:00:00Z"),
        ],
        newest_first: &[
            "latest.gamma.example.test.",
            "later.gamma.example.test.",
            "early.gamma.example.test.",
        ],
    },
    // One instant for all three: "where two domains carry the same key, the order they were
    // recorded in decides", so a descending read reports the one recorded LAST first.
    Row {
        case: "domains sharing one instant",
        recorded: &[
            ("one.delta.example.test", "2026-09-10T11:12:13Z"),
            ("two.delta.example.test", "2026-09-10T11:12:13Z"),
            ("three.delta.example.test", "2026-09-10T11:12:13Z"),
        ],
        newest_first: &[
            "three.delta.example.test.",
            "two.delta.example.test.",
            "one.delta.example.test.",
        ],
    },
];

/// Create one rule group and answer the id DNS Firewall minted for it.
async fn rule_group(emulator: &Emulator, case: &str) -> String {
    let created = ok(
        emulator,
        "CreateFirewallRuleGroup",
        json!({ "CreatorRequestId": format!("group-{case}"), "Name": "time-order" }),
    )
    .await;
    string_member(
        created
            .get("FirewallRuleGroup")
            .unwrap_or_else(|| panic!("case {case:?}: the create answers a FirewallRuleGroup")),
        "Id",
    )
}

/// Create the AutoAllowlist rule of one row in `group`, and answer the id of the managed domain
/// list DNS Firewall maintains for it — the list the row's domains are recorded through and the
/// read under test names.
async fn auto_allowlist_list(emulator: &Emulator, case: &str, group: &str) -> String {
    let created = ok(
        emulator,
        "CreateFirewallRule",
        json!({
            "CreatorRequestId": format!("rule-{case}"),
            "FirewallRuleGroupId": group,
            "Name": "time-order",
            "Priority": 100,
            "Action": "ALLOW",
            "FirewallRuleType": { "AutoAllowlist": { "InitialDataTimeframeHours": 24 } },
        }),
    )
    .await;
    let rule = created
        .get("FirewallRule")
        .unwrap_or_else(|| panic!("case {case:?}: the create answers a FirewallRule"))
        .clone();
    let configuration = rule
        .get("FirewallRuleType")
        .and_then(|rule_type| rule_type.get("AutoAllowlist"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the rule carries FirewallRuleType.AutoAllowlist, got {rule}")
        })
        .clone();
    string_member(&configuration, "AutoAllowlistFirewallDomainListId")
}

/// Set the stored `AddedTime` of each recorded domain to the timestamp the row chose, through the
/// same store the handler reads.
///
/// Matched by DOMAIN rather than by position, so nothing here depends on the order the record
/// happens to hold, and every domain the row names must be on record — a row whose domain the
/// recording call did not put there would otherwise assert nothing.
fn set_added_times(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    list_id: &str,
    recorded: &[(&str, &str)],
) {
    let state = service_state(&**engine).expect("this service's store on the shared engine");
    let mut store = state.lock();
    let facts = store
        .firewall_domain_lists
        .get_mut(list_id)
        .unwrap_or_else(|| panic!("case {case:?}: the managed list {list_id} is on record"))
        .auto_allowlist
        .as_mut()
        .unwrap_or_else(|| panic!("case {case:?}: {list_id} is a managed AutoAllowlist list"));
    for (domain, added_time) in recorded {
        let canonical = firewall_domain_canonical(domain);
        let record = facts
            .domains
            .iter_mut()
            .find(|record| record.domain == canonical)
            .unwrap_or_else(|| {
                panic!("case {case:?}: {canonical} must be on record for the rule")
            });
        record.added_time = (*added_time).to_string();
    }
}

/// The `DomainName`s one query reports, in the order it reported them.
async fn reported_domains(emulator: &Emulator, case: &str, body: Value) -> Vec<String> {
    let page = ok(emulator, "ListFirewallRuleDomains", body).await;
    page.get("Domains")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries Domains, got {page}"))
        .iter()
        .map(|domain| string_member(domain, "DomainName"))
        .collect()
}

/// RULE: the default `TIME_ADDED` order is by the instant each `AddedTime` names — newest first,
/// the recorded order breaking a tie — and `ASC` is that order reversed.
#[tokio::test]
async fn time_added_orders_the_reported_domains_by_their_instant() {
    for row in ROWS {
        let case = row.case;
        // One emulator per row, so one row's rules and domains are never what another row reads,
        // and an engine handle, because the stored timestamps are what the row chooses.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let emulator = emulator_on(Arc::clone(&engine));
        let group = rule_group(&emulator, case).await;
        let list_id = auto_allowlist_list(&emulator, case, &group).await;

        // Recorded one call at a time, so the order DNS Firewall holds them in is the order the
        // row lists them in — which is the tiebreaker the rule names.
        for (domain, _) in row.recorded {
            ok(
                &emulator,
                "UpdateFirewallDomains",
                json!({
                    "FirewallDomainListId": list_id,
                    "Operation": "ADD",
                    "Domains": [domain],
                }),
            )
            .await;
        }
        set_added_times(&engine, case, &list_id, row.recorded);

        let query = json!({
            "FirewallRuleGroupId": group,
            "FirewallDomainListId": list_id,
        });
        let expected: Vec<String> = row.newest_first.iter().map(|name| name.to_string()).collect();
        let defaulted = reported_domains(&emulator, case, query.clone()).await;
        assert_eq!(
            defaulted, expected,
            "case {case:?}: the default order is the instants' order, newest first, got \
             {defaulted:?}"
        );

        // The attribute named outright answers the same order…
        let mut named = query.clone();
        named["QueryOptions"] = json!({ "SortBy": "TIME_ADDED", "SortOrder": "DESC" });
        let named = reported_domains(&emulator, case, named).await;
        assert_eq!(
            named, expected,
            "case {case:?}: TIME_ADDED DESC is the default order, got {named:?}"
        );

        // …and `ASC` is that order reversed, oldest first.
        let mut ascending = query;
        ascending["QueryOptions"] = json!({ "SortBy": "TIME_ADDED", "SortOrder": "ASC" });
        let ascending = reported_domains(&emulator, case, ascending).await;
        let mut oldest_first = expected.clone();
        oldest_first.reverse();
        assert_eq!(
            ascending, oldest_first,
            "case {case:?}: TIME_ADDED ASC is the instants' order, oldest first, got \
             {ascending:?}"
        );
    }
}
