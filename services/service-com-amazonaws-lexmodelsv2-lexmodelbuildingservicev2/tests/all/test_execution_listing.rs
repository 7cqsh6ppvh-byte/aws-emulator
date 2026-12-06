// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListTestExecutions`.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator serves on
//! its socket, so the restJson1 routing, the modelled constraints and the error envelopes
//! are exercised exactly as a client sees them. The harness is the other suites', reused
//! rather than copied.
//!
//! The executions a listing reports are the records the store holds. The operation that
//! STARTS one is still a scaffold, so the records this suite lists are written into the
//! store directly — the same way the export suite ages a stored record — which is what makes
//! these assertions about the LISTING rather than about a create.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * a listing reports one entry per stored execution, every member of it read off that
//!   record;
//! * the listing is ordered by the modelled attribute the request names, with the
//!   `testExecutionId` as the tiebreak, and `Descending` reverses that order;
//! * the listing is paged: a page holds no more than `maxResults` entries and `nextToken`
//!   resumes the same total order without losing or repeating an entry;
//! * an account holding no execution lists none, and listing changes nothing a later caller
//!   sees;
//! * a page size, token or sort the model or this operation does not accept is refused with
//!   the modelled `ValidationException`, and a `nextToken` this service did not issue is
//!   refused with the one sentence this service states for it, whichever listing it was
//!   sent to.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::ops::types::{
    BotAliasTestExecutionTarget, TestExecutionTarget,
};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{
    call, create_bot, create_body, emulator_with_engine, error_code, member, seconds, text,
};

/// `ListTestExecutions`'s URI: `POST /testexecutions`
/// (`smithy_query(query="operation",operation="ListTestExecutions")`).
const LISTING_URI: &str = "/testexecutions";

/// The locale the targets of this suite name, which [`state::SUPPORTED_LOCALES`] carries.
const LOCALE_ID: &str = "en_US";

/// One stored test execution, as this suite seeds it: the row the listing is asserted over.
///
/// The members are the ones a `TestExecutionSummary` reports
/// (`smithy_query(query="shape",shape="TestExecutionSummary")`), so every assertion below
/// compares an entry against the record it was read from.
struct Row {
    execution_id: &'static str,
    test_set_id: &'static str,
    test_set_name: &'static str,
    status: &'static str,
    api_mode: &'static str,
    modality: Option<&'static str>,
    /// How long before the seeding the execution was created, which is what the
    /// `CreationDateTime` order sorts by.
    created_ago: Duration,
}

/// The executions every ordering and paging case of this suite runs over.
///
/// The rows differ along what the rule generalises over: the test set each ran (including
/// TWO executions of a set under the same name, which is what makes the `testExecutionId`
/// tiebreak observable), the instant each was created, the status each is in, the API mode
/// each was started under and whether a modality was asked for at all. Each status, API mode
/// and modality is a member of the modelled enum that declares it
/// (`smithy_query(query="shape",shape="TestExecutionStatus")`: Pending | Waiting |
/// InProgress | Completed | Failed | Stopping | Stopped;
/// `TestExecutionApiMode`: Streaming | NonStreaming; `TestExecutionModality`: Text | Audio).
fn rows() -> [Row; 5] {
    [
        Row {
            execution_id: "EXEC000001",
            test_set_id: "TESTSET001",
            test_set_name: "AlphaSet",
            status: "Completed",
            api_mode: "NonStreaming",
            modality: Some("Text"),
            created_ago: Duration::from_secs(5 * 60),
        },
        Row {
            execution_id: "EXEC000002",
            test_set_id: "TESTSET002",
            test_set_name: "BetaSet",
            status: "InProgress",
            api_mode: "Streaming",
            modality: Some("Audio"),
            created_ago: Duration::from_secs(4 * 60),
        },
        Row {
            execution_id: "EXEC000003",
            test_set_id: "TESTSET003",
            test_set_name: "CharlieSet",
            status: "Failed",
            api_mode: "NonStreaming",
            modality: None,
            created_ago: Duration::from_secs(3 * 60),
        },
        Row {
            execution_id: "EXEC000004",
            test_set_id: "TESTSET004",
            test_set_name: "AlphaSet",
            status: "Stopped",
            api_mode: "Streaming",
            modality: Some("Text"),
            created_ago: Duration::from_secs(2 * 60),
        },
        Row {
            execution_id: "EXEC000005",
            test_set_id: "TESTSET005",
            test_set_name: "DeltaSet",
            status: "Pending",
            api_mode: "NonStreaming",
            modality: None,
            created_ago: Duration::from_secs(60),
        },
    ]
}

/// The ids of [`rows`] in the order a listing by `TestSetName` ascending returns them: by the
/// set's name, and for the two executions of a set sharing a name by the execution id.
const BY_TEST_SET_NAME: [&str; 5] = [
    "EXEC000001",
    "EXEC000004",
    "EXEC000002",
    "EXEC000003",
    "EXEC000005",
];

/// The same, by `CreationDateTime` ascending: the oldest execution first.
const BY_CREATION_DATE_TIME: [&str; 5] = [
    "EXEC000001",
    "EXEC000002",
    "EXEC000003",
    "EXEC000004",
    "EXEC000005",
];

/// An emulator holding one bot, with [`rows`] recorded as executions against that bot's
/// test alias, and the instant they were seeded at.
///
/// The bot is created through the API, so the target every execution names is a bot this
/// store really holds.
async fn seeded() -> (MultiServiceRouter, SystemTime) {
    let (router, engine) = emulator_with_engine();
    let bot_id = create_bot(&router, &create_body("TestExecutionBot", 300, json!({}))).await;
    let now = SystemTime::now();
    {
        let state = state::service_state(&*engine).expect("the Lex Models V2 store is there");
        let mut store = state.lock();
        for row in rows() {
            let created = now - row.created_ago;
            store.test_executions.insert(
                row.execution_id.to_string(),
                state::TestExecution {
                    test_execution_id: row.execution_id.to_string(),
                    test_set_id: row.test_set_id.to_string(),
                    test_set_name: row.test_set_name.to_string(),
                    target: TestExecutionTarget {
                        bot_alias_target: Some(BotAliasTestExecutionTarget {
                            bot_id: bot_id.clone(),
                            bot_alias_id: state::TEST_BOT_ALIAS_ID.to_string(),
                            locale_id: LOCALE_ID.to_string(),
                        }),
                    },
                    api_mode: row.api_mode.to_string(),
                    test_execution_modality: row.modality.map(str::to_string),
                    test_execution_status: row.status.to_string(),
                    creation_date_time: created,
                    last_updated_date_time: created + Duration::from_secs(30),
                },
            );
        }
    }
    (router, now)
}

/// List the test executions; `body` carries the paging and sorting members.
async fn list(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    call(router, "POST", LISTING_URI, Some(body)).await
}

/// The summaries of a listing, in the order the response put them.
fn summaries(response: &Value) -> Vec<Value> {
    member(response, "testExecutions")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `testExecutionId`s of a listing, in the order the response put them.
fn listed_ids(response: &Value) -> Vec<String> {
    summaries(response)
        .iter()
        .map(|entry| text(entry, "testExecutionId"))
        .collect()
}

/// A stored instant as the epoch seconds the wire renders it in.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The sort bodies this suite walks: no sort at all, and each modelled attribute under each
/// modelled order, with the ids the listing must answer in.
fn sorts() -> Vec<(String, Value, Vec<String>)> {
    let mut cases: Vec<(String, Value, Vec<String>)> = vec![(
        "no sort at all".to_string(),
        json!({}),
        BY_TEST_SET_NAME.iter().map(|id| (*id).to_string()).collect(),
    )];
    for attribute in state::TEST_EXECUTION_SORT_ATTRIBUTES {
        let ascending: Vec<String> = if attribute == "TestSetName" {
            BY_TEST_SET_NAME.iter().map(|id| (*id).to_string()).collect()
        } else {
            BY_CREATION_DATE_TIME
                .iter()
                .map(|id| (*id).to_string())
                .collect()
        };
        for order in state::SORT_ORDERS {
            let mut expected = ascending.clone();
            if order == "Descending" {
                expected.reverse();
            }
            cases.push((
                format!("{attribute} {order}"),
                json!({ "sortBy": { "attribute": attribute, "order": order } }),
                expected,
            ));
        }
    }
    cases
}

#[tokio::test]
async fn a_listing_reports_every_stored_execution_read_off_its_record() {
    let (router, seeded_at) = seeded().await;

    let (status, response) = list(&router, json!({})).await;
    assert_eq!(
        status, 200,
        "expected ListTestExecutions to answer 200, got {status} {response:?}"
    );
    assert_eq!(
        member(&response, "nextToken"),
        Value::Null,
        "a listing that fits one page carries no token, got {response:?}"
    );
    assert_eq!(
        listed_ids(&response),
        BY_TEST_SET_NAME.to_vec(),
        "the listing must report every stored execution, got {response:?}"
    );

    let entries = summaries(&response);
    for row in rows() {
        let case = row.execution_id;
        let entry = entries
            .iter()
            .find(|entry| text(entry, "testExecutionId") == case)
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            (
                text(&entry, "testSetId"),
                text(&entry, "testSetName"),
                text(&entry, "testExecutionStatus"),
                text(&entry, "apiMode"),
                member(&entry, "testExecutionModality"),
            ),
            (
                row.test_set_id.to_string(),
                row.test_set_name.to_string(),
                row.status.to_string(),
                row.api_mode.to_string(),
                row.modality.map_or(Value::Null, |modality| json!(modality)),
            ),
            "case {case:?}: every member must be read off the stored record, got {entry:?}"
        );
        let target = member(&member(&entry, "target"), "botAliasTarget");
        assert_eq!(
            (
                text(&target, "botAliasId"),
                text(&target, "localeId"),
                text(&target, "botId").len(),
            ),
            (
                state::TEST_BOT_ALIAS_ID.to_string(),
                LOCALE_ID.to_string(),
                10,
            ),
            "case {case:?}: the target must be the stored one, got {entry:?}"
        );
        let created = epoch_seconds(seeded_at - row.created_ago);
        assert!(
            (seconds(&entry, "creationDateTime") - created).abs() < 1e-2,
            "case {case:?}: expected the stored creationDateTime {created}, got {entry:?}"
        );
        assert!(
            (seconds(&entry, "lastUpdatedDateTime") - (created + 30.0)).abs() < 1e-2,
            "case {case:?}: expected the stored lastUpdatedDateTime, got {entry:?}"
        );
    }

    // Listing again reports the same stored records: the summaries are read off state, not
    // minted per call, so nothing a caller sees moves because it looked.
    let (_, again) = list(&router, json!({})).await;
    assert_eq!(
        summaries(&again),
        entries,
        "a second listing must report the same stored executions, got {again:?}"
    );
}

#[tokio::test]
async fn the_listing_is_ordered_by_the_attribute_the_request_names() {
    let (router, _) = seeded().await;

    for (case, body, expected) in sorts() {
        let (status, response) = list(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {response:?}"
        );
        assert_eq!(
            listed_ids(&response),
            expected,
            "case {case:?}: the listing must be ordered by the attribute asked for, got \
             {response:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_is_paged_by_the_page_size_the_request_asks_for() {
    let (router, _) = seeded().await;

    // Rows differ in the page size — one page per entry, sizes that split the listing, a
    // size larger than it and the published maximum of the modelled range — and in the
    // order the pages are walked in.
    for (case, body, expected) in sorts() {
        for page_size in [1_usize, 2, 3, 5, 9, state::MAX_LIST_PAGE] {
            let case = format!("{case} in pages of {page_size}");
            let mut walked: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let mut body = body.clone();
                body["maxResults"] = json!(page_size);
                if let Some(token) = &token {
                    body["nextToken"] = json!(token);
                }
                let (status, response) = list(&router, body).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200, got {status} {response:?}"
                );
                let page = listed_ids(&response);
                assert!(
                    page.len() <= page_size,
                    "case {case:?}: a page must hold at most {page_size} entries, got {page:?}"
                );
                walked.extend(page);
                pages += 1;
                assert!(
                    pages <= expected.len() + 1,
                    "case {case:?}: paging must terminate, walked {walked:?}"
                );
                match member(&response, "nextToken").as_str() {
                    Some(next) => token = Some(next.to_string()),
                    None => break,
                }
            }
            assert_eq!(
                walked, expected,
                "case {case:?}: paging must walk the listing once, in order, got {walked:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_account_that_has_started_no_execution_lists_none() {
    let (router, _) = emulator_with_engine();

    // Rows differ in what the request asks for: a listing of a store holding no execution
    // answers the empty listing whatever page size or order it is asked for, and carries no
    // token, because there is no further page to resume at.
    let mut bodies: Vec<(String, Value)> = vec![
        ("no member at all".to_string(), json!({})),
        ("the smallest page".to_string(), json!({ "maxResults": 1 })),
        (
            "the published maximum page".to_string(),
            json!({ "maxResults": state::MAX_LIST_PAGE }),
        ),
    ];
    for (case, body, _) in sorts() {
        bodies.push((case, body));
    }

    for (case, body) in bodies {
        let (status, response) = list(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {response:?}"
        );
        assert_eq!(
            listed_ids(&response),
            Vec::<String>::new(),
            "case {case:?}: an account holding no execution lists none, got {response:?}"
        );
        assert_eq!(
            member(&response, "nextToken"),
            Value::Null,
            "case {case:?}: an empty listing carries no token, got {response:?}"
        );
    }
}

#[tokio::test]
async fn a_listing_request_outside_what_the_model_accepts_is_refused() {
    let (router, _) = seeded().await;

    // Rows differ in which member is outside what the model or this operation accepts: the
    // page size one past each published bound of the modelled range 1..1000, a token this
    // operation never issued — in the forms a client can send one — and a sort attribute or
    // order outside the modelled enums
    // (`smithy_query(query="shape",shape="TestExecutionSortAttribute")`: TestSetName |
    // CreationDateTime; `SortOrder`: Ascending | Descending).
    let rows: Vec<(&str, Value)> = vec![
        (
            "a page size below the published minimum",
            json!({ "maxResults": 0 }),
        ),
        (
            "a page size above the published maximum",
            json!({ "maxResults": state::MAX_LIST_PAGE + 1 }),
        ),
        (
            "a token this operation never issued",
            json!({ "nextToken": "not-a-token" }),
        ),
        (
            "a token that is not even opaque text",
            json!({ "nextToken": "ZZZZ" }),
        ),
        (
            "a token carrying no entry to resume at",
            json!({ "nextToken": state::encode_page_token("AlphaSet/") }),
        ),
        (
            "a sort attribute the model does not declare",
            json!({ "sortBy": { "attribute": "TestExecutionStatus", "order": "Ascending" } }),
        ),
        (
            "a sort order the model does not declare",
            json!({ "sortBy": { "attribute": "TestSetName", "order": "Rising" } }),
        ),
    ];

    for (case, body) in &rows {
        let (status, response) = list(&router, body.clone()).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the request must be refused with 400, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {response:?}"
        );
    }

    // Each published bound and each modelled enum member is accepted, which is what makes
    // the rows above a refusal of what lies outside them rather than of the bound itself.
    let mut accepted: Vec<(String, Value)> = vec![
        (
            "the published minimum page size".to_string(),
            json!({ "maxResults": 1 }),
        ),
        (
            "the published maximum page size".to_string(),
            json!({ "maxResults": state::MAX_LIST_PAGE }),
        ),
    ];
    for (case, body, _) in sorts() {
        accepted.push((case, body));
    }
    for (case, body) in accepted {
        let (status, response) = list(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: must be accepted, got {status} {response:?}"
        );
    }
}

#[tokio::test]
async fn an_unissued_token_is_refused_with_the_service_wide_sentence() {
    let (router, _) = seeded().await;

    // The refusal is the service's, not one listing's: the rows differ in the listing the
    // token is sent to — every paginated listing of this service that takes a `nextToken`
    // without scoping it to a resource — and in the form of the token, none of which this
    // service ever issued: text that is not opaque at all, opaque text carrying no entry to
    // resume at, and a token minted by this service's codec for a cursor of another
    // listing.
    let listings = [
        ("ListTestExecutions", LISTING_URI),
        ("ListBots", "/bots"),
        ("ListTestSets", "/testsets"),
        ("ListExports", "/exports"),
        ("ListImports", "/imports"),
    ];
    let tokens = [
        "not-a-token".to_string(),
        "ZZZZ".to_string(),
        state::encode_page_token("AlphaSet/"),
        state::encode_page_token("not-a-cursor-of-this-listing"),
    ];

    for (operation, uri) in listings {
        for token in &tokens {
            let case = format!("{operation} given {token}");
            let (status, response) =
                call(&router, "POST", uri, Some(json!({ "nextToken": token }))).await;
            assert_eq!(
                (status, error_code(&response), text(&response, "message")),
                (
                    400,
                    "ValidationException",
                    "The request contains an invalid next token".to_string()
                ),
                "case {case:?}: expected the service's one invalid-token sentence, got \
                 {status} {response:?}"
            );
        }
    }
}
