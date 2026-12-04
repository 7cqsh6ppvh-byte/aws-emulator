// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for HOW MANY filters one event source mapping's `FilterCriteria` may
//! hold — `CreateEventSourceMapping` and `UpdateEventSourceMapping`.
//!
//! RULE: `FilterCriteria` is "an object that contains the filters for an event source" and
//! `FilterCriteria$Filters` is "a list of filters"
//! (`smithy_query(query="shape", shape="FilterCriteria,FilterList")`, which declares a plain
//! list of `Filter` and so no length bound of its own), and Lambda evaluates at most five of
//! them for one mapping. A request whose criteria carry more filters than that is therefore
//! refused `InvalidParameterValueException` (HTTP 400) with the fixed sentence stating the
//! ceiling, and nothing is written: a refused create leaves no mapping at all and a refused
//! update leaves the criteria the mapping already carried. A set at or under the ceiling is
//! accepted, and an entry carrying no `Pattern` states no filter, so it does not count
//! towards it — the same reading that makes criteria carrying only such entries no criteria
//! at all.
//!
//! Every row drives real HTTP requests through the router and reads the outcome back —
//! through `ListEventSourceMappings` for a refused create and `GetEventSourceMapping` for a
//! refused update — so a refusal that nevertheless wrote, and an acceptance that did not,
//! fail here. The rows differ along what the rule generalises over: how many filters the
//! criteria carry (none, one, each count up to the ceiling, one past it, and far past it) and
//! whether the entries counted carry a pattern at all.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    call, create_function, create_mapping, create_request, get_mapping, given_enabled_mapping,
    list_mappings, refusal_message, router_on, Answer, MAPPINGS_URI, QUEUE_SOURCE,
};

/// The wire error code of the modelled 400.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// How many filters one mapping's criteria may hold, from Lambda's published ceiling on the
/// member — the figure the service crate states once
/// (`crate::state::MAX_FILTER_CRITERIA_FILTERS`) and this suite asserts the wire against.
const CEILING: usize = 5;

/// The criteria every update row starts from, so a refused update that nevertheless wrote is
/// visible as moved criteria.
fn seeded_criteria() -> Value {
    json!({ "Filters": [{ "Pattern": r#"{"eventName":["REMOVE"]}"# }] })
}

/// `FilterCriteria` carrying `patterns` distinct filters, plus `empty` entries that carry no
/// `Pattern` at all.
fn criteria(patterns: usize, empty: usize) -> Value {
    let filters: Vec<Value> = (0..patterns)
        .map(|index| json!({ "Pattern": format!(r#"{{"eventName":["EVENT-{index}"]}}"# ) }))
        .chain((0..empty).map(|_| json!({})))
        .collect();
    json!({ "Filters": filters })
}

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// One row: how many filters carry a pattern, how many entries carry none, and whether the
/// rule refuses the set.
struct Row {
    case: String,
    patterns: usize,
    empty: usize,
    refused: bool,
}

/// The table: every count up to the ceiling, each side of it, and the counts that are made up
/// of entries stating no filter.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = (0..=CEILING + 1)
        .map(|patterns| Row {
            case: format!("{patterns} filter(s)"),
            patterns,
            empty: 0,
            refused: patterns > CEILING,
        })
        .collect();
    rows.push(Row {
        case: format!("far past the ceiling, at {}", CEILING * 4),
        patterns: CEILING * 4,
        empty: 0,
        refused: true,
    });
    rows.push(Row {
        case: format!("the ceiling of {CEILING} beside entries stating no filter"),
        patterns: CEILING,
        empty: CEILING,
        refused: false,
    });
    rows.push(Row {
        case: format!("{} entries, all of them stating no filter", CEILING + 1),
        patterns: 0,
        empty: CEILING + 1,
        refused: false,
    });
    rows
}

/// The sentence the refusal carries: fixed text stating the requirement and the ceiling,
/// never the number of filters sent.
const TOO_MANY_FILTERS_MESSAGE: &str = "Maximum number of filters in FilterCriteria is 5";

/// Assert that `answer` is the modelled 400 carrying exactly that sentence.
fn assert_refused(case: &str, operation: &str, answer: &Answer) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: expected 400 from {operation}, got {} {}",
        answer.status,
        answer.text()
    );
    let code = answer.error_code();
    assert!(
        code.contains(INVALID_PARAMETER),
        "case {case:?}: expected {INVALID_PARAMETER} from {operation}, got {code:?}"
    );
    let message = refusal_message(answer);
    assert_eq!(
        message.as_deref(),
        Some(TOO_MANY_FILTERS_MESSAGE),
        "case {case:?}: expected {operation} to answer {TOO_MANY_FILTERS_MESSAGE:?}, got \
         {message:?}"
    );
}

/// The `FilterCriteria` the mapping `uuid` holds, read back through `GetEventSourceMapping`.
async fn held_criteria(router: &MultiServiceRouter, case: &str, uuid: &str) -> Option<Value> {
    let reading = get_mapping(router, uuid).await;
    assert_eq!(
        reading.status,
        200,
        "case {case:?}: expected 200 from GetEventSourceMapping, got {} {}",
        reading.status,
        reading.text()
    );
    reading.json().get("FilterCriteria").cloned()
}

/// A create whose criteria carry more filters than one mapping may hold is refused and
/// creates nothing; one at or under the ceiling is created with exactly the criteria it
/// stated.
#[tokio::test]
async fn a_create_refuses_more_filters_than_a_mapping_may_hold() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case.as_str();
        let function = format!("esm-filter-count-create-{index}");
        create_function(&router, &function).await;
        let stated = criteria(row.patterns, row.empty);
        let created = create_mapping(
            &router,
            &create_request(
                &function,
                Some(QUEUE_SOURCE),
                &json!({ "FilterCriteria": stated.clone() }),
            ),
        )
        .await;

        if row.refused {
            assert_refused(case, "CreateEventSourceMapping", &created);
            let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
            assert_eq!(
                listed.mappings().len(),
                0,
                "case {case:?}: a refused create stores no mapping, got {}",
                listed.text()
            );
            continue;
        }

        assert_eq!(
            created.status,
            202,
            "case {case:?}: expected 202 from CreateEventSourceMapping, got {} {}",
            created.status,
            created.text()
        );
        // Round trip: criteria made only of entries stating no filter are no criteria, so
        // such a mapping reports the member not at all; every other accepted set is reported
        // as it was stated.
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        let held = held_criteria(&router, case, &uuid).await;
        let expected = (row.patterns > 0).then(|| criteria(row.patterns, row.empty));
        assert_eq!(
            held, expected,
            "case {case:?}: expected the mapping to hold {expected:?}, got {held:?}"
        );
    }
}

/// An update whose criteria carry more filters than one mapping may hold is refused and
/// leaves the criteria the mapping carried; one at or under the ceiling replaces them.
#[tokio::test]
async fn an_update_refuses_more_filters_than_a_mapping_may_hold() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case.as_str();
        let function = format!("esm-filter-count-update-{index}");
        create_function(&router, &function).await;
        let uuid = given_enabled_mapping(
            &router,
            case,
            &create_request(
                &function,
                Some(QUEUE_SOURCE),
                &json!({ "FilterCriteria": seeded_criteria() }),
            ),
        )
        .await;

        let stated = criteria(row.patterns, row.empty);
        let updated = update_mapping(&router, &uuid, &json!({ "FilterCriteria": stated })).await;

        if row.refused {
            assert_refused(case, "UpdateEventSourceMapping", &updated);
            let held = held_criteria(&router, case, &uuid).await;
            assert_eq!(
                held,
                Some(seeded_criteria()),
                "case {case:?}: a refused update must leave the stored criteria as they \
                 stood, got {held:?}"
            );
            continue;
        }

        assert_eq!(
            updated.status,
            202,
            "case {case:?}: expected 202 from UpdateEventSourceMapping, got {} {}",
            updated.status,
            updated.text()
        );
        // "To delete the filter criteria, specify an empty FilterCriteria object": a set made
        // only of entries stating no filter removes the criteria the mapping carried.
        let held = held_criteria(&router, case, &uuid).await;
        let expected = (row.patterns > 0).then(|| criteria(row.patterns, row.empty));
        assert_eq!(
            held, expected,
            "case {case:?}: expected the mapping to hold {expected:?}, got {held:?}"
        );
    }
}
