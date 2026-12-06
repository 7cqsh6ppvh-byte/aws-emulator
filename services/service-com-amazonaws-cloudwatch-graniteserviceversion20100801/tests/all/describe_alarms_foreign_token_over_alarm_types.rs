// SPDX-License-Identifier: CC0-1.0

//! What `DescribeAlarms` answers a `NextToken` it can read no position out of, for EVERY kind of
//! alarm it reports.
//!
//! THE RULE: a continuation token names a position the enumeration already REACHED — "The token
//! returned by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token that marks the start of the next batch of
//! returned results." (`DescribeAlarmsOutput$NextToken`) — so a value no position of this
//! enumeration can be read out of is a continuation this read, which refuses no token, can place
//! nowhere inside the selection: it names the END of it, so the answer is the empty final page,
//! with every list the read reports present and empty and no token. The alarm KIND is no part
//! of that decision:
//! one enumeration carries the alarms of every type the request asked for
//! (`DescribeAlarmsInput$AlarmTypes`), so one page is cut out of it and one position is resumed
//! from however the three reported lists divide it up.
//!
//! What a client gets from it: a paginator that passes a stale or foreign token through is told
//! the walk is over rather than being handed the alarms it already has.
//!
//! The rows span what the rule generalises over: which alarm TYPES the request selects (the
//! default, each type on its own, two together, all three, and all three narrowed by a name prefix
//! or by a name list) crossed with the page size asked for (none at all, each
//! published bound of `MaxRecords` — range 1..100 — and a size between them that cuts the
//! selection) and with the form the unreadable value takes (a word, a hexadecimal cursor whose
//! bytes are no text, an opaque blob of another service's form, a cursor this listing minted with
//! a character cut off, and one with text appended). Beside them, the empty member, which is no
//! token at all and asks for the first page, and a cursor this listing really minted, which still
//! resumes where it points across a selection holding all three kinds — which is what makes those
//! empty pages an answer to the UNREADABLE value and not to every token.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, merged, ok, AlarmKind};

/// The prefix the alarms of this suite share, so the listings below hold exactly what it wrote.
const PREFIX: &str = "typed-token-";

/// The name the `index`th alarm of `kind` is written under.
fn alarm_name(kind: AlarmKind, index: usize) -> String {
    format!("{PREFIX}{}-{index:03}", kind.alarm_type().to_lowercase())
}

/// Every alarm kind `DescribeAlarms` reports, as the reported lists are ordered in the output.
const KINDS: [AlarmKind; 3] = [AlarmKind::Metric, AlarmKind::Composite, AlarmKind::Log];

/// The alarm names an answer reports, per reported list, in the order it reported them.
fn listed(described: &Value) -> Vec<(&'static str, Vec<String>)> {
    KINDS
        .iter()
        .map(|kind| {
            let member = kind.member();
            let names = described
                .get(member)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect();
            (member, names)
        })
        .collect()
}

/// The token an answer owes the page after it, if any.
fn next_token(described: &Value) -> Option<String> {
    described
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// The page an answer delivers, as a client reads it: what each list holds and what comes next.
fn page(described: &Value) -> (Vec<(&'static str, Vec<String>)>, Option<String>) {
    (listed(described), next_token(described))
}

/// Each form a value this listing can read no cursor out of takes, `minted` being a cursor it
/// really issued so the last two are that cursor damaged rather than values written out by hand.
fn unreadable_tokens(minted: &str) -> Vec<(String, String)> {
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

/// The page a selection's FIRST position delivers — what a client is answered with no token at
/// all, and so what the EMPTY member and a value carrying no cursor are answered too.
fn the_first_page(described: &Value) -> (Vec<(&'static str, Vec<String>)>, Option<String>) {
    page(described)
}

/// Two alarms of each kind, every one of them with its actions off so no reading of the listing
/// can deliver anything, and none of them watching a metric any datapoint was published for — so
/// every alarm stays in the `INSUFFICIENT_DATA` it was created in, whatever the clock does, and no
/// row depends on how fast the host runs.
async fn given_alarms_of_every_kind(router: &MultiServiceRouter) {
    for kind in KINDS {
        for index in 0..2 {
            kind.create(router, &alarm_name(kind, index), Some(false))
                .await;
        }
    }
}

/// The request a row reads the listing with: the types it selects, the page size it asks for and
/// the prefix every alarm of this suite shares, so a row answers for this suite's alarms alone.
fn request(types: Option<&[&str]>, max_records: Option<i64>, extra: &Value) -> Value {
    let mut request = json!({"AlarmNamePrefix": PREFIX});
    if let Some(types) = types {
        request["AlarmTypes"] = json!(types);
    }
    if let Some(max_records) = max_records {
        request["MaxRecords"] = json!(max_records);
    }
    merged(request, extra)
}

#[tokio::test]
async fn a_next_token_this_listing_cannot_read_ends_the_walk_for_every_alarm_type() {
    let router = build_router();
    given_alarms_of_every_kind(&router).await;

    // A cursor this listing really minted, so the damaged forms below are that cursor broken.
    let minted = next_token(
        &ok(
            &router,
            "DescribeAlarms",
            &request(Some(&["MetricAlarm", "CompositeAlarm", "LogAlarm"]), Some(1), &json!({})),
        )
        .await,
    )
    .expect("a page of one alarm out of several owes a token");
    let tokens = unreadable_tokens(&minted);

    // (case, the `AlarmTypes` the request selects, anything else it carries)
    //
    // "If you omit this parameter, only metric alarms are returned, even if composite alarms or
    // log alarms exist in the account." (`DescribeAlarmsInput$AlarmTypes`), so the first row reads
    // metric alarms alone and the others name what they want.
    let selections: Vec<(&str, Option<&[&str]>, Value)> = vec![
        ("the default selection", None, json!({})),
        ("metric alarms", Some(&["MetricAlarm"]), json!({})),
        ("composite alarms", Some(&["CompositeAlarm"]), json!({})),
        ("log alarms", Some(&["LogAlarm"]), json!({})),
        (
            "metric and composite alarms",
            Some(&["MetricAlarm", "CompositeAlarm"]),
            json!({}),
        ),
        (
            "every alarm type",
            Some(&["MetricAlarm", "CompositeAlarm", "LogAlarm"]),
            json!({}),
        ),
        (
            "every alarm type narrowed by a name prefix",
            Some(&["MetricAlarm", "CompositeAlarm", "LogAlarm"]),
            json!({"AlarmNamePrefix": format!("{PREFIX}log")}),
        ),
        (
            "every alarm type narrowed by a name list",
            Some(&["MetricAlarm", "CompositeAlarm", "LogAlarm"]),
            // One name of each kind, and the prefix dropped so the list stands on its own:
            // "If this parameter is specified, you cannot specify AlarmNames."
            // (`DescribeAlarmsInput$AlarmNamePrefix`).
            json!({
                "AlarmNamePrefix": null,
                "AlarmNames": KINDS.map(|kind| alarm_name(kind, 0)),
            }),
        ),
    ];

    // The page sizes: none asked for, each published bound of `MaxRecords`
    // (`smithy_query(query="operation",operation="DescribeAlarms")` — range 1..100) and a size
    // between them that cuts this suite's selection in two.
    let page_sizes: [Option<i64>; 4] = [None, Some(1), Some(5), Some(100)];

    for (selection, types, extra) in &selections {
        for max_records in page_sizes {
            let asked = request(*types, max_records, extra);
            // What the request is answered carrying NO token: the first page, which is what the
            // EMPTY member asks for too, since an empty value is no token at all.
            let baseline = ok(&router, "DescribeAlarms", &asked).await;
            let expected = the_first_page(&baseline);
            let answered = ok(
                &router,
                "DescribeAlarms",
                &merged(asked.clone(), &json!({"NextToken": ""})),
            )
            .await;
            assert_eq!(
                page(&answered),
                expected,
                "case {selection:?} in pages of {max_records:?} with the empty member: expected \
                 the first page of that selection {expected:?}, got {answered}"
            );

            for (form, token) in &tokens {
                let case = format!("{selection} in pages of {max_records:?} resumed with {form}");
                let answered = ok(
                    &router,
                    "DescribeAlarms",
                    &merged(asked.clone(), &json!({"NextToken": token})),
                )
                .await;
                for (member, _) in &expected.0 {
                    // The answer is a PAGE, not a refusal: every list the read reports is present,
                    // and at the end of the selection every one of them is empty.
                    assert_eq!(
                        answered.get(member).and_then(Value::as_array),
                        Some(&Vec::new()),
                        "case {case:?}: expected {member} present and empty, got {answered}"
                    );
                }
                assert_eq!(
                    next_token(&answered),
                    None,
                    "case {case:?}: a page at the end of the selection owes no token, got \
                     {answered}"
                );
                // Nothing was consumed: the same request answers the same page again, and the
                // selection is still there to be read without a token.
                let again = ok(
                    &router,
                    "DescribeAlarms",
                    &merged(asked.clone(), &json!({"NextToken": token})),
                )
                .await;
                assert_eq!(
                    next_token(&again),
                    None,
                    "case {case:?}: expected the same empty page twice, got {again}"
                );
            }

            let untouched = ok(&router, "DescribeAlarms", &asked).await;
            assert_eq!(
                page(&untouched),
                expected,
                "case {selection:?} in pages of {max_records:?}: the selection must survive the \
                 readings, got {untouched}"
            );
        }
    }
}

#[tokio::test]
async fn a_cursor_this_listing_minted_resumes_across_the_alarm_types_it_reports() {
    // The other half of the rule: a token that IS readable names a position, so a walk over a
    // selection holding all three kinds advances through it rather than restarting — which is
    // what makes the pages above an answer to the UNREADABLE value and not to every
    // token. Rows differ along the page size the walk uses.
    let router = build_router();
    given_alarms_of_every_kind(&router).await;
    let types = ["MetricAlarm", "CompositeAlarm", "LogAlarm"];

    let whole = ok(
        &router,
        "DescribeAlarms",
        &request(Some(&types), Some(100), &json!({})),
    )
    .await;
    let expected: Vec<String> = listed(&whole)
        .into_iter()
        .flat_map(|(_, names)| names)
        .collect();
    assert!(
        expected.len() >= 6,
        "the suite writes two alarms of each kind, so the whole selection holds at least six: \
         got {expected:?}"
    );

    for page_size in [1_i64, 2, 5] {
        let case = format!("pages of {page_size}");
        let mut delivered: Vec<String> = vec![];
        let mut token: Option<String> = None;
        for _ in 0..=expected.len() {
            let asked = match token.as_deref() {
                Some(token) => merged(
                    request(Some(&types), Some(page_size), &json!({})),
                    &json!({"NextToken": token}),
                ),
                None => request(Some(&types), Some(page_size), &json!({})),
            };
            let answered = ok(&router, "DescribeAlarms", &asked).await;
            let on_this_page: Vec<String> = listed(&answered)
                .into_iter()
                .flat_map(|(_, names)| names)
                .collect();
            assert!(
                on_this_page.len() <= usize::try_from(page_size).unwrap_or_default(),
                "case {case:?}: a page may hold at most {page_size} alarms, got {on_this_page:?}"
            );
            delivered.extend(on_this_page);
            token = next_token(&answered);
            if token.is_none() {
                break;
            }
        }
        // Each list keeps its own order, so the walk delivers the same alarms the whole selection
        // holds, each exactly once.
        let mut delivered_sorted = delivered.clone();
        delivered_sorted.sort();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        assert_eq!(
            delivered_sorted, expected_sorted,
            "case {case:?}: expected the walk to deliver each alarm exactly once, got \
             {delivered:?}"
        );
        assert!(
            token.is_none(),
            "case {case:?}: expected the walk to end with no token, got {token:?}"
        );
    }
}
