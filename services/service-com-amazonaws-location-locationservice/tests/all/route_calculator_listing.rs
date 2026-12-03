// SPDX-License-Identifier: CC0-1.0

//! What `ListRouteCalculators` reports, end to end over the wire.
//!
//! RULE: the listing reports one entry per route calculator the account holds, in
//! calculator-name order, a page at a time — a page carries at most the request's
//! `MaxResults` entries and a `NextToken` exactly when a further calculator follows
//! it — and every entry repeats what the create call PERSISTED.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: what the listing reports it read
//! out of the store, it did not echo back inside one request.
//!
//! The tables span what the rule generalises over: the number of calculators held,
//! the page size (one entry per page, a non-divisor of the collection size, the exact
//! size, the modelled maximum and no `MaxResults` at all), the order the calculators
//! were created in against the order they are listed in, the optional members of the
//! create request, the punctuation a `ResourceName` admits (`^[-._\w]+$`), and the
//! shapes an unusable `NextToken` can take.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, millis_of, next_token, Answer};

/// The members a route calculator listing entry must carry, and only these: the
/// entry shape's members (`smithy_query(query="shape",
/// shape="ListRouteCalculatorsResponseEntry")`), every one of which the service
/// populates.
const ENTRY_MEMBERS: &[&str] = &[
    "CalculatorName",
    "CreateTime",
    "DataSource",
    "Description",
    "PricingPlan",
    "UpdateTime",
];

/// The sentence a `NextToken` this service never minted is refused with, written out
/// as a fixed string so a drift in the wording fails here.
const NEXT_TOKEN_NOT_VALID: &str = "'NextToken' must be a valid token.";

/// One calculator to create. The rows differ along the optional members of the
/// create request, the data provider, the tag map and the punctuation the name
/// carries; they are written in an order that is NOT name order, so a listing that
/// reported insertion order would fail.
struct CalculatorCase {
    name: &'static str,
    data_source: &'static str,
    /// `None` leaves the member out of the request: the read then reports the empty
    /// string, because the entry shape models `Description` as required.
    description: Option<&'static str>,
    tags: &'static [(&'static str, &'static str)],
}

/// The create table, in creation order.
fn calculator_cases() -> &'static [CalculatorCase] {
    &[
        CalculatorCase {
            name: "zulu.calculator_9",
            data_source: "Grab",
            description: Some("created first, listed last"),
            tags: &[("team", "logistics")],
        },
        CalculatorCase {
            name: "Alpha-Calculator",
            data_source: "Here",
            description: None,
            tags: &[],
        },
        CalculatorCase {
            name: "mike_3",
            data_source: "Esri",
            description: Some(""),
            tags: &[("env", "staging"), ("owner", "routing")],
        },
        CalculatorCase {
            name: "bravo.2",
            data_source: "Here",
            description: Some("the second of the name order"),
            tags: &[],
        },
        CalculatorCase {
            name: "november-7",
            data_source: "Esri",
            description: Some("a described calculator"),
            tags: &[("cost-center", "42")],
        },
    ]
}

/// What one stored calculator must read back as, whichever page it is served on.
struct Stored {
    name: &'static str,
    data_source: &'static str,
    description: &'static str,
    create_time: i64,
}

fn create_body(case: &CalculatorCase) -> Value {
    let mut body = serde_json::Map::new();
    body.insert("CalculatorName".to_string(), json!(case.name));
    body.insert("DataSource".to_string(), json!(case.data_source));
    if let Some(description) = case.description {
        body.insert("Description".to_string(), json!(description));
    }
    if !case.tags.is_empty() {
        body.insert(
            "Tags".to_string(),
            Value::Object(
                case.tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect(),
            ),
        );
    }
    Value::Object(body)
}

async fn create_calculator(router: &MultiServiceRouter, case: &CalculatorCase) -> i64 {
    let created = call(router, "POST", "/routes/v0/calculators", Some(create_body(case))).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateRouteCalculator must succeed, got {} {:?}",
        case.name, created.status, created.body
    );
    millis_of(&created.json(), "CreateTime")
}

/// Create the first `count` rows of the table, answering what each must read back as,
/// in NAME order — the order the listing has to report them in.
async fn create_all(router: &MultiServiceRouter, count: usize) -> Vec<Stored> {
    let mut stored = Vec::new();
    for case in calculator_cases().iter().take(count) {
        let create_time = create_calculator(router, case).await;
        stored.push(Stored {
            name: case.name,
            data_source: case.data_source,
            description: case.description.unwrap_or(""),
            create_time,
        });
    }
    stored.sort_by(|left, right| left.name.cmp(right.name));
    stored
}

/// One `ListRouteCalculators` call.
async fn list_calculators(
    router: &MultiServiceRouter,
    max_results: Option<u32>,
    token: Option<&str>,
) -> Answer {
    let mut body = serde_json::Map::new();
    if let Some(limit) = max_results {
        body.insert("MaxResults".to_string(), json!(limit));
    }
    if let Some(cursor) = token {
        body.insert("NextToken".to_string(), json!(cursor));
    }
    call(
        router,
        "POST",
        "/routes/v0/list-calculators",
        Some(Value::Object(body)),
    )
    .await
}

/// The `Entries` of one served page.
fn page_entries(case: &str, answer: &Answer) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: ListRouteCalculators must be served, got {} {:?}",
        answer.status, answer.body
    );
    let body = answer.json();
    body.get("Entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Entries list, got {body}"))
        .clone()
}

/// Every entry of the listing, walked across pages of `max_results`, asserting on the
/// way that no page is longer than the request allows.
async fn walk_pages(router: &MultiServiceRouter, max_results: Option<u32>) -> Vec<Value> {
    let mut entries = Vec::new();
    let mut token: Option<String> = None;
    // A generous ceiling on the walk, so a cursor that never advances fails here
    // instead of looping forever.
    for page in 0..=(calculator_cases().len() + 2) {
        let case = format!("{max_results:?}/page {page}");
        let answer = list_calculators(router, max_results, token.as_deref()).await;
        let served = page_entries(&case, &answer);
        if let Some(limit) = max_results {
            assert!(
                served.len() <= limit as usize,
                "case {case:?}: a page must carry at most {limit} entries, got {}",
                served.len()
            );
        }
        entries.extend(served);
        token = next_token(&answer);
        match &token {
            Some(cursor) => assert!(
                !cursor.is_empty(),
                "case {case:?}: a served cursor must be a usable token, got {cursor:?}"
            ),
            None => return entries,
        }
    }
    panic!("case {max_results:?}: the token chain did not end");
}

/// The member names of a JSON object.
fn members(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

/// Assert one listing against what the creates persisted.
fn assert_listing(case: &str, entries: &[Value], stored: &[Stored]) {
    assert_eq!(
        entries.len(),
        stored.len(),
        "case {case:?}: expected {} entries, got {entries:?}",
        stored.len()
    );
    let expected_members: BTreeSet<String> = ENTRY_MEMBERS
        .iter()
        .map(|member| (*member).to_string())
        .collect();
    for (entry, want) in entries.iter().zip(stored.iter()) {
        let row = format!("{case}/{}", want.name);
        assert_eq!(
            members(entry),
            expected_members,
            "case {row:?}: expected the entry members {expected_members:?}, got {entry}"
        );
        assert_eq!(
            entry.get("CalculatorName").and_then(Value::as_str),
            Some(want.name),
            "case {row:?}: the listing must report the calculators in name order, got {entry}"
        );
        assert_eq!(
            entry.get("DataSource").and_then(Value::as_str),
            Some(want.data_source),
            "case {row:?}: expected the stored DataSource {:?}, got {entry}",
            want.data_source
        );
        assert_eq!(
            entry.get("Description").and_then(Value::as_str),
            Some(want.description),
            "case {row:?}: expected the stored Description {:?}, got {entry}",
            want.description
        );
        // `ListRouteCalculatorsResponseEntry$PricingPlan` doc: "Always returns
        // RequestBasedUsage".
        assert_eq!(
            entry.get("PricingPlan").and_then(Value::as_str),
            Some("RequestBasedUsage"),
            "case {row:?}: PricingPlan must always be RequestBasedUsage, got {entry}"
        );
        // `millis_of` fails unless the member is an ISO 8601 date-time STRING, so this
        // pins the wire form as well as the instant.
        assert_eq!(
            millis_of(entry, "CreateTime"),
            want.create_time,
            "case {row:?}: expected the CreateTime the create call reported, got {entry}"
        );
        assert_eq!(
            millis_of(entry, "UpdateTime"),
            want.create_time,
            "case {row:?}: a never-updated calculator's UpdateTime must equal its \
             CreateTime {}, got {entry}",
            want.create_time
        );
    }
}

/// RULE: the listing reports every stored calculator, in name order, however the pages
/// are cut.
#[tokio::test]
async fn a_listing_reports_every_stored_calculator_on_every_page_size() {
    let total = calculator_cases().len();
    // Collection sizes spanning none held, one held, and the whole table.
    for held in [0, 1, total] {
        let router = emulator();
        let stored = create_all(&router, held).await;

        // Page sizes spanning one entry per page, a non-divisor of the collection
        // size, the exact size, the modelled maximum (`MaxResults` is `range 1..100`)
        // and no MaxResults at all.
        for max_results in [
            Some(1),
            Some(2),
            Some(u32::try_from(total).expect("the table fits")),
            Some(100),
            None,
        ] {
            let entries = walk_pages(&router, max_results).await;
            let case = format!("{held} held/{max_results:?}");
            assert_listing(&case, &entries, &stored);
        }
    }
}

/// RULE: a page carries a `NextToken` exactly when a further calculator follows it.
#[tokio::test]
async fn a_cursor_is_served_exactly_while_calculators_remain() {
    let router = emulator();
    let stored = create_all(&router, calculator_cases().len()).await;

    // One entry per page: every page but the last names the next one.
    let mut token: Option<String> = None;
    for (index, want) in stored.iter().enumerate() {
        let case = format!("entry {index}");
        let answer = list_calculators(&router, Some(1), token.as_deref()).await;
        let entries = page_entries(&case, &answer);
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: expected one entry per page, got {entries:?}"
        );
        assert_eq!(
            entries[0].get("CalculatorName").and_then(Value::as_str),
            Some(want.name),
            "case {case:?}: expected the page to start at {:?}, got {:?}",
            want.name,
            entries[0]
        );
        token = next_token(&answer);
        let last = index + 1 == stored.len();
        assert_eq!(
            token.is_none(),
            last,
            "case {case:?}: a cursor must be served exactly while calculators remain, got \
             {token:?}"
        );
    }

    // The whole collection in one page: nothing follows it, so no cursor.
    let whole = list_calculators(&router, Some(100), None).await;
    assert_eq!(
        next_token(&whole),
        None,
        "case \"one page holding everything\": expected no NextToken, got {:?}",
        whole.body
    );

    // Nothing held at all: an empty page and no cursor.
    let empty = emulator();
    let answer = list_calculators(&empty, None, None).await;
    let entries = page_entries("an empty account", &answer);
    assert!(
        entries.is_empty(),
        "case \"an empty account\": expected no entries, got {entries:?}"
    );
    assert_eq!(
        next_token(&answer),
        None,
        "case \"an empty account\": expected no NextToken, got {:?}",
        answer.body
    );
}

/// RULE: the listing reads the store, so a calculator created after a page was served
/// is listed by the next call and a deleted one is listed by none.
#[tokio::test]
async fn the_listing_follows_creates_and_deletes() {
    let router = emulator();
    let stored = create_all(&router, 3).await;
    let first: Vec<String> = walk_pages(&router, None)
        .await
        .iter()
        .filter_map(|entry| {
            entry
                .get("CalculatorName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let mut expected: Vec<String> = stored.iter().map(|row| row.name.to_string()).collect();
    assert_eq!(
        first, expected,
        "case \"the first listing\": expected {expected:?}, got {first:?}"
    );

    // A calculator created after that listing.
    let added = CalculatorCase {
        name: "added-after",
        data_source: "Esri",
        description: Some("created after the first listing"),
        tags: &[],
    };
    create_calculator(&router, &added).await;
    expected.push(added.name.to_string());
    expected.sort();

    let after_create: Vec<String> = walk_pages(&router, Some(2))
        .await
        .iter()
        .filter_map(|entry| {
            entry
                .get("CalculatorName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert_eq!(
        after_create, expected,
        "case \"after the create\": expected {expected:?}, got {after_create:?}"
    );

    // Deleting each calculator in turn takes it out of the listing and leaves the
    // rest where they were.
    while let Some(gone) = expected.first().cloned() {
        let deleted = call(
            &router,
            "DELETE",
            &format!("/routes/v0/calculators/{gone}"),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {gone:?}: DeleteRouteCalculator must succeed, got {} {:?}",
            deleted.status, deleted.body
        );
        expected.remove(0);

        let remaining: Vec<String> = walk_pages(&router, Some(1))
            .await
            .iter()
            .filter_map(|entry| {
                entry
                    .get("CalculatorName")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(
            remaining, expected,
            "case \"after deleting {gone}\": expected {expected:?}, got {remaining:?}"
        );
    }
}

/// RULE: a `NextToken` this service did not mint is refused as a bad member rather
/// than read as a page key, so a client is never silently handed the wrong page.
#[tokio::test]
async fn a_token_this_service_never_issued_is_refused() {
    let router = emulator();
    create_all(&router, calculator_cases().len()).await;

    for (case, token) in [
        ("a client-invented token", "cm91dGUtY2FsY3VsYXRvcnM"),
        ("a bare calculator name", "bravo.2"),
        (
            "a cursor of another resource kind",
            "geofence-collections:bravo.2",
        ),
        ("a cursor of the tracker listing", "trackers:bravo.2"),
        ("a cursor of the position history", "device-positions:0"),
        ("a cursor tag with no key", "route-calculators:"),
        ("a cursor tag with no separator", "route-calculatorsbravo.2"),
    ] {
        let refused = list_calculators(&router, Some(2), Some(token)).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected a 400 refusal, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?} ({:?})",
            refused.error_code(),
            refused.body
        );
        assert_eq!(
            refused.message(),
            NEXT_TOKEN_NOT_VALID,
            "case {case:?}: expected message {NEXT_TOKEN_NOT_VALID:?}, got {:?}",
            refused.message()
        );
        let body = refused.json();
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("FieldValidationFailed"),
            "case {case:?}: expected reason FieldValidationFailed, got {body}"
        );
        assert_eq!(
            body.get("fieldList")
                .and_then(Value::as_array)
                .map(|entries| entries
                    .iter()
                    .map(|entry| (
                        entry.get("name").and_then(Value::as_str).unwrap_or_default(),
                        entry
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                    ))
                    .collect::<Vec<_>>()),
            Some(vec![("NextToken", NEXT_TOKEN_NOT_VALID)]),
            "case {case:?}: fieldList must name NextToken and repeat the sentence, got {body}"
        );
    }
}

/// RULE: the listing is a report, so reading it changes nothing a later caller sees.
#[tokio::test]
async fn listing_does_not_change_what_a_later_caller_sees() {
    let router = emulator();
    let stored = create_all(&router, calculator_cases().len()).await;

    let first = list_calculators(&router, None, None).await.json();
    for round in 1..=3 {
        // A full walk in small pages between the repeats, so a cursor cannot be what
        // moves the store on.
        let walked = walk_pages(&router, Some(2)).await;
        assert_listing(&format!("walk {round}"), &walked, &stored);

        let again = list_calculators(&router, None, None).await;
        assert_eq!(
            again.json(),
            first,
            "round {round}: the listing must report the same page every time, got {:?}",
            again.body
        );
    }

    // And the describe read of each calculator still reports what the create stored.
    for want in &stored {
        let described = call(
            &router,
            "GET",
            &format!("/routes/v0/calculators/{}", want.name),
            None,
        )
        .await;
        assert_eq!(
            described.status, 200,
            "case {:?}: DescribeRouteCalculator must still succeed, got {} {:?}",
            want.name, described.status, described.body
        );
        let described = described.json();
        assert_eq!(
            millis_of(&described, "CreateTime"),
            want.create_time,
            "case {:?}: the listing must not change the stored CreateTime, got {described}",
            want.name
        );
        assert_eq!(
            millis_of(&described, "UpdateTime"),
            want.create_time,
            "case {:?}: the listing must not change the stored UpdateTime, got {described}",
            want.name
        );
    }
}
