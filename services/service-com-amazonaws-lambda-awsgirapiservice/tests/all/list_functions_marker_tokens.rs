// SPDX-License-Identifier: CC0-1.0

//! The `Marker` `ListFunctions` continues a listing from.
//!
//! RULE: a paginated listing's `Marker` is "the pagination token that's returned by a
//! previous request", so the only values it continues from are the ones it handed back
//! itself: a token this service never issued names no place in the order and is refused
//! `400 InvalidParameterValueException` with the sentence this listing words for a marker it
//! did not issue — the fixed text and the token the request carried — rather than being
//! ignored and answered with the first page.
//!
//! What that costs when the value is ignored: a client that corrupted, truncated or reused a
//! token gets a plausible first page, so it silently re-reads from the beginning and can loop
//! or double-process without ever learning the token was invalid.
//!
//! The rows differ along what the rule generalises over: the ways a value is not a token this
//! listing issued — the wrong alphabet, the right alphabet but no token, a function's own
//! name (which is the position the order runs in), a token mutated after it was issued, one
//! issued by ANOTHER store, and the empty string — beside the token a real page handed back,
//! which must continue the listing exactly where it ended.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, package_bytes, router_on, zip_file, Answer,
    ROLE,
};

/// Where `ListFunctions` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The refusal an unissued marker gets.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const REFUSAL_STATUS: u16 = 400;

/// The sentence this listing words for a marker it did not issue: the fixed text and the
/// token the request carried, exactly as it was sent.
fn invalid_marker_sentence(marker: &str) -> String {
    format!("Invalid marker value: {marker}")
}

/// How many functions the store under test holds, so a page of one leaves several behind.
const HELD: usize = 4;

/// The `message` of a wire error, under either casing the JSON envelopes use.
fn message(answer: &Answer) -> Option<String> {
    answer.string("message").or_else(|| answer.string("Message"))
}

/// The body of an answer, for a failing assertion to report.
fn body_of(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// An emulator holding [`HELD`] functions, every activation already due.
async fn emulator_holding_functions() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter, Vec<String>) {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let mut names = Vec::new();
    for index in 0..HELD {
        let name = format!("marker-fn-{index}");
        let created = create_function(
            &router,
            &json!({
                "FunctionName": name,
                "Role": ROLE,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Code": { "ZipFile": zip_file(&package_bytes(16 + index)) },
            }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "the function {name:?} must be created, got {} {}",
            created.status,
            body_of(&created)
        );
        names.push(name);
    }
    make_activation_due(&engine);
    (engine, router, names)
}

/// `ListFunctions` with the query string `query`.
async fn list(router: &MultiServiceRouter, query: &str) -> Answer {
    json_call(router, "GET", &format!("{FUNCTIONS_URI}{query}"), &Value::Null).await
}

/// The names one page reported, in the order it reported them.
fn listed(answer: &Answer) -> Vec<String> {
    answer.json()["Functions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["FunctionName"].as_str().map(str::to_string))
        .collect()
}

/// RULE (above): a `Marker` this listing did not issue is refused, and nothing of the listing
/// is answered for it.
#[tokio::test]
async fn a_marker_list_functions_did_not_issue_is_refused() {
    let (_engine, router, names) = emulator_holding_functions().await;

    // A token issued by ANOTHER store, which is what a token reused across emulator
    // processes, accounts or regions is: minted by a listing of its own, and no position in
    // this one's order.
    let (_other_engine, other_router, _other_names) = emulator_holding_functions().await;
    let foreign = list(&other_router, "?MaxItems=1")
        .await
        .string("NextMarker")
        .unwrap_or_else(|| panic!("the other store's first page must carry a NextMarker"));

    // The token THIS listing issued, which the control below pages from.
    let first = list(&router, "?MaxItems=1").await;
    assert_eq!(
        first.status,
        200,
        "expected 200 from the first page, got {} {}",
        first.status,
        body_of(&first)
    );
    let minted = first
        .string("NextMarker")
        .unwrap_or_else(|| panic!("a truncated page must carry a NextMarker, got {}", body_of(&first)));

    // (case, the marker)
    let refused: Vec<(&str, String)> = vec![
        ("not a token at all", "not-a-marker".to_string()),
        ("the right alphabet but no token", "deadbeef".to_string()),
        (
            "the position the order runs in, bare",
            names.first().cloned().unwrap_or_default(),
        ),
        ("a token mutated after it was issued", format!("{minted}00")),
        (
            "a token with its first digit replaced",
            {
                let (head, tail) = minted.split_at(1);
                let replaced = if head == "0" { "1" } else { "0" };
                format!("{replaced}{tail}")
            },
        ),
        ("a token another store issued", foreign),
        ("the empty value", String::new()),
    ];

    for (case, marker) in refused {
        let answer = list(&router, &format!("?MaxItems=1&Marker={marker}")).await;
        assert_eq!(
            answer.status,
            REFUSAL_STATUS,
            "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
            answer.status,
            body_of(&answer)
        );
        assert!(
            answer.error_code().contains(INVALID_PARAMETER),
            "case {case:?}: expected {INVALID_PARAMETER}, got {:?}",
            answer.error_code()
        );
        let worded = message(&answer);
        let expected = invalid_marker_sentence(&marker);
        assert_eq!(
            worded.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {worded:?}"
        );
        assert!(
            answer.json()["Functions"].is_null(),
            "case {case:?}: a refused listing must report no page at all, got {}",
            body_of(&answer)
        );
    }

    // The control: the token the first page issued continues the listing where it ended.
    let second = list(&router, &format!("?MaxItems=1&Marker={minted}")).await;
    assert_eq!(
        second.status,
        200,
        "the minted token must be accepted, got {} {}",
        second.status,
        body_of(&second)
    );
    assert_eq!(
        listed(&second),
        names.get(1..2).unwrap_or_default().to_vec(),
        "expected the page after the first entry, got {}",
        body_of(&second)
    );
}

/// RULE (above), the other half: every token the listing issues is one it continues from, so
/// a walk of the whole listing a page at a time reports every function exactly once in order.
#[tokio::test]
async fn the_tokens_list_functions_issues_walk_the_whole_listing() {
    let (_engine, router, names) = emulator_holding_functions().await;

    // One row per page size the walk is driven with, including one larger than the listing.
    for page_size in [1_usize, 2, 3, HELD, HELD + 1] {
        let mut seen: Vec<String> = Vec::new();
        let mut marker: Option<String> = None;
        // At most one page per function, plus one: a listing that handed back a token
        // forever would otherwise walk without end.
        for _ in 0..=HELD {
            let query = match &marker {
                Some(token) => format!("?MaxItems={page_size}&Marker={token}"),
                None => format!("?MaxItems={page_size}"),
            };
            let page = list(&router, &query).await;
            assert_eq!(
                page.status,
                200,
                "case page size {page_size}: expected 200, got {} {}",
                page.status,
                body_of(&page)
            );
            let reported = listed(&page);
            assert!(
                reported.len() <= page_size,
                "case page size {page_size}: a page must hold at most {page_size} entries, \
                 got {reported:?}"
            );
            seen.extend(reported);
            match page.string("NextMarker") {
                Some(token) => marker = Some(token),
                None => break,
            }
        }
        assert_eq!(
            seen, names,
            "case page size {page_size}: expected every function once in name order, got \
             {seen:?}"
        );
    }
}
