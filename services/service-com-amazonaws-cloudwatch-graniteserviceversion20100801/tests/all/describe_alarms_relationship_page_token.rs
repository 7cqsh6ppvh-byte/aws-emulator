// SPDX-License-Identifier: CC0-1.0

//! What `DescribeAlarms` answers a `NextToken` it can read no position out of when the request
//! asks for a composite alarm's RELATIONSHIPS.
//!
//! THE RULE: a continuation token names a POSITION the enumeration already reached — "The token
//! returned by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token that marks the start of the next batch of
//! returned results." (`DescribeAlarmsOutput$NextToken`) — so a value no position of this
//! enumeration can be read out of is a continuation this read, which refuses no token, can place
//! nowhere inside the selection: it names the END of it, so the answer is the empty final page,
//! with every list the read reports present and empty and no token. WHICH selection the request
//! names is no part of that
//! decision, so the rule holds for the relationship selections too — "the operation returns
//! information about the \"children\" alarms of the alarm you specify"
//! (`DescribeAlarmsInput$ChildrenOfAlarmName`) and "the composite alarms that have AlarmRule
//! parameters that reference the alarm named in ParentsOfAlarmName"
//! (`DescribeAlarmsInput$ParentsOfAlarmName`) — which carry a `NextToken` and a `MaxRecords` and
//! nothing else.
//!
//! What a client gets from it: a walker of a composite alarm's tree that replays a stale,
//! truncated, logged or rewritten token is told the walk is over rather than being handed the
//! related alarms it already has, so its paginator terminates instead of looping.
//!
//! The rows span what the rule generalises over: WHICH relationship the request asks for and how
//! many alarms of which kinds it holds (a composite alarm's two metric children and its composite
//! one, a composite alarm's single child, a metric alarm with two composite parents, a metric
//! alarm with one, and a composite alarm's own parent) crossed with the page size asked for (the
//! member left out, each published bound of `MaxRecords` — range 1..100 — and a size that cuts
//! the selection) and with the FORM the unreadable value takes (a word, a hexadecimal cursor whose
//! bytes are no text, an opaque blob of another service's form, a long opaque value, a cursor this
//! listing minted with its last character cut off, and one with text appended). Beside them, the
//! empty member, which is no continuation at all and asks for the first page, and a cursor this
//! listing really minted, which still resumes where it points through a relationship walk.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, merged, metric_alarm_request, ok};

/// The prefix every alarm of this suite is named under, so no other suite's alarm can appear in
/// one of its relationships.
const PREFIX: &str = "rel-token-";

/// Every reported list a relationship answer divides its page over, in output order: a child may
/// be a metric or a composite alarm, and a parent is always a composite one.
const MEMBERS: [&str; 3] = ["MetricAlarms", "CompositeAlarms", "LogAlarms"];

/// The alarm the suite's rules reference under `name`.
fn alarm(name: &str) -> String {
    format!("{PREFIX}{name}")
}

/// The alarm names an answer reports, per reported list, in the order it reported them.
fn listed(answered: &Value) -> Vec<(&'static str, Vec<String>)> {
    MEMBERS
        .iter()
        .map(|member| {
            let names = answered
                .get(member)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect();
            (*member, names)
        })
        .collect()
}

/// The token an answer owes the page after it, if any.
fn next_token(answered: &Value) -> Option<String> {
    answered
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// The page an answer delivers, as a client reads it: what each list holds and what comes next.
fn page(answered: &Value) -> (Vec<(&'static str, Vec<String>)>, Option<String>) {
    (listed(answered), next_token(answered))
}

/// Every alarm the relationship rows below read, written once: two metric alarms, a composite
/// alarm over one of them, and a composite alarm over all three — so the tree holds a child of
/// each kind and alarms with one parent and with two.
///
/// No datapoint is published for the metric the metric alarms watch and every alarm's actions are
/// off, so nothing the clock does changes which alarms a rule REFERENCES, and no row depends on
/// how fast the host runs.
async fn given_alarm_tree(router: &MultiServiceRouter) {
    for leaf in ["leaf-a", "leaf-b"] {
        ok(
            router,
            "PutMetricAlarm",
            &merged(
                metric_alarm_request(&alarm(leaf)),
                &json!({"ActionsEnabled": false}),
            ),
        )
        .await;
    }
    ok(
        router,
        "PutCompositeAlarm",
        &json!({
            "AlarmName": alarm("mid"),
            "AlarmRule": format!("ALARM(\"{}\")", alarm("leaf-a")),
            "ActionsEnabled": false,
        }),
    )
    .await;
    ok(
        router,
        "PutCompositeAlarm",
        &json!({
            "AlarmName": alarm("top"),
            "AlarmRule": format!(
                "ALARM(\"{}\") OR ALARM(\"{}\") OR ALARM(\"{}\")",
                alarm("leaf-a"),
                alarm("leaf-b"),
                alarm("mid"),
            ),
            "ActionsEnabled": false,
        }),
    )
    .await;
}

/// Each form a value this listing can read no cursor out of takes, `minted` being a cursor it
/// really issued so two of the rows are that cursor damaged rather than values written by hand.
///
/// Every cursor this listing mints is hexadecimal text, so none of these carries one: a word is no
/// hexadecimal value at all, `fffe` is hexadecimal whose bytes are no text, and the blobs are the
/// forms a token travels in between systems. Each is a CONTINUATION this read can place nowhere
/// inside the relationship it was asked for, so each names its end. The EMPTY member is offered
/// separately below, because it is no continuation at all — `NextToken` declares no constraint, so
/// an empty value satisfies the schema and the only page it can name is the first.
fn carrying_no_cursor(minted: &str) -> Vec<(String, String)> {
    vec![
        ("a word".to_string(), "garbage-not-a-real-token".to_string()),
        (
            "a hexadecimal cursor whose bytes are no text".to_string(),
            "fffe".to_string(),
        ),
        (
            "an opaque blob of another service's form".to_string(),
            "eyJuZXh0IjoiYWxhcm0ifQ==".to_string(),
        ),
        ("a long opaque value".to_string(), "z".repeat(200)),
        (
            "a minted cursor with its last character cut off".to_string(),
            minted
                .get(..minted.len().saturating_sub(1))
                .unwrap_or_default()
                .to_string(),
        ),
        (
            "a minted cursor with text appended".to_string(),
            format!("{minted}zz"),
        ),
    ]
}

/// The relationship request a row reads, at the page size it asks for.
fn request(member: &str, named: &str, page_size: Option<i64>) -> Value {
    let mut request = json!({member: named});
    if let Some(page_size) = page_size {
        request["MaxRecords"] = json!(page_size);
    }
    request
}

#[tokio::test]
async fn a_next_token_a_relationship_read_cannot_place_names_the_end_of_that_relationship() {
    let router = build_router();
    given_alarm_tree(&router).await;

    // A cursor this listing really minted, from a relationship page of one out of three.
    let minted = next_token(
        &ok(
            &router,
            "DescribeAlarms",
            &request("ChildrenOfAlarmName", &alarm("top"), Some(1)),
        )
        .await,
    )
    .expect("a page of one of three children owes a token");
    let tokens = carrying_no_cursor(&minted);

    // (case, the relationship member, the alarm it names, the alarms that relationship holds in
    // the listing's own order)
    let selections: Vec<(&str, &str, String, Vec<String>)> = vec![
        (
            "the children of a composite alarm: two metric alarms and a composite one",
            "ChildrenOfAlarmName",
            alarm("top"),
            vec![alarm("leaf-a"), alarm("leaf-b"), alarm("mid")],
        ),
        (
            "the children of a composite alarm whose rule references one alarm",
            "ChildrenOfAlarmName",
            alarm("mid"),
            vec![alarm("leaf-a")],
        ),
        (
            "the parents of a metric alarm two composite rules reference",
            "ParentsOfAlarmName",
            alarm("leaf-a"),
            vec![alarm("mid"), alarm("top")],
        ),
        (
            "the parents of a metric alarm one composite rule references",
            "ParentsOfAlarmName",
            alarm("leaf-b"),
            vec![alarm("top")],
        ),
        (
            "the parents of a composite alarm",
            "ParentsOfAlarmName",
            alarm("mid"),
            vec![alarm("top")],
        ),
        (
            "the parents of an alarm no rule references",
            "ParentsOfAlarmName",
            alarm("top"),
            vec![],
        ),
    ];

    // The page sizes: the member left out, each published bound of `MaxRecords`
    // (`smithy_query(query="operation",operation="DescribeAlarms")` — range 1..100) and a size
    // that cuts this suite's widest relationship.
    let page_sizes: [Option<i64>; 4] = [None, Some(1), Some(2), Some(100)];

    for (selection, member, named, related) in &selections {
        for page_size in page_sizes {
            let asked = request(member, named, page_size);
            // What the request is answered carrying NO token: the page every row below must be
            // answered too, the token it owes included.
            let baseline = ok(&router, "DescribeAlarms", &asked).await;
            let expected = page(&baseline);
            let delivered: Vec<String> = expected
                .0
                .iter()
                .flat_map(|(_, names)| names.clone())
                .collect();
            let wanted: Vec<String> = related
                .iter()
                .take(
                    page_size
                        .and_then(|size| usize::try_from(size).ok())
                        .unwrap_or(related.len()),
                )
                .cloned()
                .collect();
            assert_eq!(
                delivered, wanted,
                "case {selection:?} in pages of {page_size:?}: expected the first page of the \
                 relationship {wanted:?}, got {baseline}"
            );

            for (form, token) in &tokens {
                let case = format!("{selection} in pages of {page_size:?} resumed with {form}");
                let answered = ok(
                    &router,
                    "DescribeAlarms",
                    &merged(asked.clone(), &json!({"NextToken": token})),
                )
                .await;
                // The answer is a page, not a refusal: every list the read reports is present,
                // and at the end of the relationship every one of them is empty, with no token.
                for member in MEMBERS {
                    assert_eq!(
                        answered.get(member).and_then(Value::as_array),
                        Some(&Vec::new()),
                        "case {case:?}: expected {member} present and empty, got {answered}"
                    );
                }
                assert_eq!(
                    next_token(&answered),
                    None,
                    "case {case:?}: a page at the end of the relationship owes no token, got \
                     {answered}"
                );
            }

            // The EMPTY member is no continuation at all and asks for the FIRST page, which is
            // what makes the empty pages above an answer to a CONTINUATION rather than to every
            // request.
            let empty = ok(
                &router,
                "DescribeAlarms",
                &merged(asked.clone(), &json!({"NextToken": ""})),
            )
            .await;
            assert_eq!(
                page(&empty),
                expected,
                "case {selection:?} in pages of {page_size:?} with the empty member: expected the \
                 first page of the relationship {expected:?}, got {empty}"
            );

            // Nothing those readings consumed: the same request is answered the same page again.
            let untouched = ok(&router, "DescribeAlarms", &asked).await;
            assert_eq!(
                page(&untouched),
                expected,
                "case {selection:?} in pages of {page_size:?}: the relationship must survive the \
                 readings, got {untouched}"
            );
        }
    }
}

#[tokio::test]
async fn a_cursor_a_relationship_read_minted_still_resumes_where_it_points() {
    // The other half of the rule: a token that IS readable names a position, so a relationship
    // walk advances through the alarms it holds rather than restarting — which is what makes the
    // pages above an answer to the UNREADABLE value and not to every token. Rows differ along the
    // relationship walked and the page size it uses.
    let router = build_router();
    given_alarm_tree(&router).await;

    for (member, named, related) in [
        (
            "ChildrenOfAlarmName",
            alarm("top"),
            vec![alarm("leaf-a"), alarm("leaf-b"), alarm("mid")],
        ),
        (
            "ParentsOfAlarmName",
            alarm("leaf-a"),
            vec![alarm("mid"), alarm("top")],
        ),
    ] {
        for page_size in [1_i64, 2] {
            let case = format!("{member} of {named} in pages of {page_size}");
            let mut delivered: Vec<String> = vec![];
            let mut token: Option<String> = None;
            for _ in 0..=related.len() {
                let asked = match token.as_deref() {
                    Some(token) => merged(
                        request(member, &named, Some(page_size)),
                        &json!({"NextToken": token}),
                    ),
                    None => request(member, &named, Some(page_size)),
                };
                let answered = ok(&router, "DescribeAlarms", &asked).await;
                let on_this_page: Vec<String> = listed(&answered)
                    .into_iter()
                    .flat_map(|(_, names)| names)
                    .collect();
                assert!(
                    on_this_page.len() <= usize::try_from(page_size).unwrap_or_default(),
                    "case {case:?}: a page may hold at most {page_size} alarms, got \
                     {on_this_page:?}"
                );
                delivered.extend(on_this_page);
                token = next_token(&answered);
                if token.is_none() {
                    break;
                }
            }
            // One enumeration carries both kinds, so the walk delivers each related alarm exactly
            // once however the pages divide them over the reported lists.
            let mut delivered_sorted = delivered.clone();
            delivered_sorted.sort();
            let mut expected_sorted = related.clone();
            expected_sorted.sort();
            assert_eq!(
                delivered_sorted, expected_sorted,
                "case {case:?}: expected the walk to deliver each related alarm exactly once, got \
                 {delivered:?}"
            );
            assert!(
                token.is_none(),
                "case {case:?}: expected the walk to end with no token, got {token:?}"
            );
        }
    }
}
