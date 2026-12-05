// SPDX-License-Identifier: CC0-1.0

//! What a telemetry query may read, and what a run of one answers.

use std::collections::HashMap;

use super::*;
use crate::state::{ComAmazonawsCloudwatchomniCloudwatchomnifrontendState as State, StoredView};

/// Why `store` would not run `query_string`, or `None` when it runs it.
fn rejection(store: &State, query_string: &str) -> Option<String> {
    store.admit_telemetry_query(query_string).err()
}

/// A stored view named `name` defined by `definition`, as `CreateView` persists one.
fn stored_view(seq: u64, name: &str, definition: &str) -> StoredView {
    let at = ::aws_smithy_types::DateTime::from_secs(1_767_225_600 + seq as i64);
    StoredView {
        seq,
        name: name.to_string(),
        view_id: format!("00000000-0000-4000-8000-{seq:012}"),
        arn: format!("arn:aws:cloudwatch:us-east-1:000000000000:view/{name}"),
        r#type: crate::state::VIEW_TYPE_USER.to_string(),
        definition: definition.to_string(),
        description: None,
        created_at: at,
        updated_at: at,
        tags: HashMap::new(),
    }
}

/// A store holding `views`, keyed by name the way the handlers key them.
fn store_of(views: Vec<StoredView>) -> State {
    let mut store = State::default();
    for view in views {
        store.views.insert(view.name.clone(), view);
    }
    store
}

/// A window every row can carry, so a row only ever fails on what it reads.
const WINDOW: &str = "WHERE t BETWEEN '2026-01-01' AND '2026-01-02'";

#[test]
fn a_query_reads_the_datastore_through_whatever_the_account_holds() {
    let store = store_of(vec![
        stored_view(
            1,
            "view.errors",
            &format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        stored_view(2, "view.of_a_view", "SELECT * FROM view.errors"),
        stored_view(3, "view.no_datastore", "SELECT 1 AS one"),
        stored_view(4, "view.dotted.name", "SELECT * FROM default"),
    ]);
    // Rows differ along WHAT a query reads: the datastore itself, a view over it, a view
    // over that view, a dotted view name, a quoted one, a join and a sub-query of
    // several, a common table expression naming its own source, and each way a reading
    // reaches no datastore — no FROM clause at all, a name nothing holds, and a view the
    // store holds whose own definition reads none.
    for (case, query_string, expected) in [
        (
            "the account's datastore",
            format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"),
            None,
        ),
        (
            "a view the store holds",
            format!("SELECT * FROM view.errors {WINDOW}"),
            None,
        ),
        (
            "a view over a view",
            format!("SELECT * FROM view.of_a_view {WINDOW}"),
            None,
        ),
        (
            "a dotted view name",
            format!("SELECT * FROM view.dotted.name {WINDOW}"),
            None,
        ),
        (
            "a quoted view name",
            format!("SELECT * FROM \"view.errors\" {WINDOW}"),
            None,
        ),
        (
            "a join of the datastore and a view",
            format!("SELECT * FROM {DEFAULT_DATASTORE} JOIN view.errors ON true {WINDOW}"),
            None,
        ),
        (
            "a sub-query naming another view",
            format!(
                "SELECT * FROM view.errors {WINDOW} AND service IN (SELECT service FROM \
                 view.of_a_view)"
            ),
            None,
        ),
        (
            "a common table expression over a view",
            format!(
                "WITH recent AS (SELECT * FROM view.errors {WINDOW}) SELECT count(*) FROM recent"
            ),
            None,
        ),
        (
            "a name the account holds nothing under",
            format!("SELECT * FROM metrics {WINDOW}"),
            Some(table_not_found_message("metrics")),
        ),
        (
            "a view the store holds nothing under",
            format!("SELECT * FROM view.absent {WINDOW}"),
            Some(table_not_found_message("view.absent")),
        ),
        (
            "a view whose definition reads no datastore",
            format!("SELECT * FROM view.no_datastore {WINDOW}"),
            Some(QUERY_MUST_NAME_A_DATASTORE.to_string()),
        ),
        (
            "a query with no FROM clause at all",
            "SELECT 1".to_string(),
            Some(QUERY_MUST_NAME_A_DATASTORE.to_string()),
        ),
        (
            "a statement that is not a query",
            "DELETE FROM default".to_string(),
            Some(QUERY_MUST_BE_A_SELECT_QUERY.to_string()),
        ),
        (
            "two statements",
            format!("SELECT * FROM default {WINDOW}; SELECT * FROM default {WINDOW}"),
            Some(QUERY_MUST_BE_ONE_STATEMENT.to_string()),
        ),
    ] {
        let rejection = rejection(&store, &query_string);
        assert_eq!(
            rejection, expected,
            "case {case:?}: expected {expected:?}, got {rejection:?}"
        );
    }
}

#[test]
fn text_that_is_not_sql_is_refused_with_the_parsers_own_reading_of_it() {
    let store = store_of(vec![]);
    for (case, query_string) in [
        ("a truncated query", "SELECT * FROM"),
        ("an unclosed string", "SELECT * FROM default WHERE level = 'ER"),
        ("an unbalanced parenthesis", "SELECT count(* FROM default"),
        ("prose", "errors from yesterday please"),
        ("a misspelled keyword", "SELEC * FROM default"),
    ] {
        let rejection = rejection(&store, query_string).unwrap_or_default();
        assert!(
            rejection.starts_with(INVALID_SQL) && rejection.len() > INVALID_SQL.len(),
            "case {case:?}: expected the parser's own reading after {INVALID_SQL:?}, got \
             {rejection:?}"
        );
        assert!(
            !rejection.contains("sql parser error:"),
            "case {case:?}: the refusal names the fault rather than the parser, got \
             {rejection:?}"
        );
    }
}

#[test]
fn a_query_that_scans_the_datastore_itself_bounds_the_window_it_reads() {
    let store = store_of(vec![stored_view(
        1,
        "view.errors",
        "SELECT * FROM default WHERE level = 'ERROR'",
    )]);
    // Rows differ along the FORM of the predicate, because the rule is about bounding a
    // range rather than about which field or which operator a caller writes it with.
    for (case, query_string, bounded) in [
        (
            "no predicate at all",
            "SELECT * FROM default".to_string(),
            false,
        ),
        (
            "a predicate that selects without bounding",
            "SELECT * FROM default WHERE level = 'ERROR'".to_string(),
            false,
        ),
        (
            "a lower bound only",
            "SELECT * FROM default WHERE t >= '2026-01-01'".to_string(),
            false,
        ),
        (
            "an upper bound only",
            "SELECT * FROM default WHERE t < '2026-01-02'".to_string(),
            false,
        ),
        (
            "a BETWEEN",
            "SELECT * FROM default WHERE t BETWEEN '2026-01-01' AND '2026-01-02'".to_string(),
            true,
        ),
        (
            "a negated BETWEEN, which excludes a range rather than bounding one",
            "SELECT * FROM default WHERE t NOT BETWEEN '2026-01-01' AND '2026-01-02'".to_string(),
            false,
        ),
        (
            "a pair of comparisons",
            "SELECT * FROM default WHERE t >= '2026-01-01' AND t <= '2026-01-02'".to_string(),
            true,
        ),
        (
            "a pair written with the field on the right",
            "SELECT * FROM default WHERE '2026-01-01' <= t AND '2026-01-02' > t".to_string(),
            true,
        ),
        (
            "a pair on a qualified field",
            "SELECT * FROM default d WHERE d.ts > 1 AND d.ts < 2".to_string(),
            true,
        ),
        (
            "bounds on two different fields",
            "SELECT * FROM default WHERE a >= 1 AND b <= 2".to_string(),
            false,
        ),
        (
            "a bounded window beside another predicate",
            "SELECT * FROM default WHERE level = 'ERROR' AND t > 1 AND t < 2".to_string(),
            true,
        ),
        (
            "a query over a view with no window of its own",
            "SELECT * FROM view.errors".to_string(),
            false,
        ),
        (
            "a query over a view with a window",
            format!("SELECT * FROM view.errors {WINDOW}"),
            true,
        ),
    ] {
        let refused = rejection(&store, &query_string);
        let expected = (!bounded).then(|| time_range_not_bounded_message(DEFAULT_DATASTORE));
        assert_eq!(
            refused, expected,
            "case {case:?}: expected {expected:?}, got {refused:?}"
        );
    }
}

#[test]
fn redefining_a_view_changes_what_a_query_over_it_reads() {
    let mut store = store_of(vec![stored_view(1, "view.errors", "SELECT * FROM default")]);
    let query_string: &str = &format!("SELECT * FROM view.errors {WINDOW}");
    assert_eq!(
        rejection(&store, query_string),
        None,
        "a view over the account's datastore reads one"
    );

    // The rows an update can leave behind: a definition that reads no datastore, one that
    // names what nothing holds, one that reads the datastore again, and one that names
    // the view itself.
    for (case, definition, expected) in [
        (
            "redefined to read no datastore",
            "SELECT 1 AS one",
            Some(QUERY_MUST_NAME_A_DATASTORE.to_string()),
        ),
        (
            "redefined over a name nothing holds",
            "SELECT * FROM spans",
            Some(table_not_found_message("spans")),
        ),
        (
            "redefined over a view nothing holds",
            "SELECT * FROM view.absent",
            Some(table_not_found_message("view.absent")),
        ),
        (
            "redefined over the datastore again",
            "SELECT count(*) FROM default",
            None,
        ),
        (
            "redefined to reference itself",
            "SELECT * FROM view.errors",
            Some(table_not_found_message("view.errors")),
        ),
    ] {
        store
            .views
            .get_mut("view.errors")
            .expect("the view the store holds")
            .definition = definition.to_string();
        let refused = rejection(&store, query_string);
        assert_eq!(
            refused, expected,
            "case {case:?}: expected {expected:?}, got {refused:?}"
        );
    }

    // A deleted view is no longer a queryable table, whatever it was defined over.
    store.views.remove("view.errors");
    assert_eq!(
        rejection(&store, query_string),
        Some(table_not_found_message("view.errors")),
        "a view the store no longer holds is no table to read"
    );
}

#[test]
fn a_scan_of_an_empty_datastore_answers_what_the_statement_folds_it_into() {
    let store = store_of(vec![]);
    // Rows differ along WHAT the statement does with its input, because that is what
    // decides how many rows an empty input answers: a statement that reports records
    // answers none, and one that folds them answers the one row its aggregates have over
    // no records. The column is named as the statement names it, and a column whose value
    // is null over no records carries no entry.
    for (case, query_string, expected) in [
        (
            "records reported",
            format!("SELECT service FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![],
        ),
        (
            "every field reported",
            format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![],
        ),
        (
            "an aliased count",
            format!("SELECT count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![("n", "0")]],
        ),
        (
            "an unaliased count, named as the statement wrote it",
            format!("SELECT count(*) FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![("count(*)", "0")]],
        ),
        (
            "a count of one field",
            format!("SELECT count(service) AS seen FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![("seen", "0")]],
        ),
        (
            "a sum, which has no value over no records",
            format!("SELECT sum(latency) AS total FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![]],
        ),
        (
            "a count beside an aggregate with no value",
            format!("SELECT count(*) AS n, max(latency) AS worst FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![("n", "0")]],
        ),
        (
            "a scalar function over a record's own fields, which reports records",
            format!("SELECT lower(service) AS name FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![],
        ),
        (
            "arithmetic over an aggregate, which is evaluated like any other projection",
            format!("SELECT count(*) + 1 AS n FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![vec![("n", "1")]],
        ),
        (
            "a grouped count, which answers one row per group",
            format!(
                "SELECT service, count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW} GROUP BY service"
            ),
            vec![],
        ),
    ] {
        let scan = store
            .admit_telemetry_query(&query_string)
            .unwrap_or_else(|reason| panic!("case {case:?}: the query is admitted: {reason}"))
            .run();
        let expected_rows: Vec<HashMap<String, String>> = expected
            .iter()
            .map(|row| {
                row.iter()
                    .map(|(column, value)| ((*column).to_string(), (*value).to_string()))
                    .collect()
            })
            .collect();
        assert_eq!(
            scan.rows, expected_rows,
            "case {case:?}: expected {expected_rows:?}, got {:?}",
            scan.rows
        );
        // Nothing in this API ingests a telemetry record, so no scan reads one — and what the
        // run MATCHED is the records it answered as its result.
        assert_eq!(
            (scan.records_scanned, scan.records_matched),
            (0, i64::try_from(scan.rows.len()).unwrap_or(i64::MAX)),
            "case {case:?}: expected the empty scan's counts, got {scan:?}"
        );
    }
}

#[test]
fn one_request_reads_no_more_view_definitions_than_its_budget() {
    // The work a query string can ask for is the PRODUCT of the names it carries and the
    // views behind each of them, so the budget is per REQUEST: a query naming more views
    // than one request may read through is answered from the budget rather than by reading
    // every one of them, and the name it could not afford to read is a name it did not
    // resolve.
    let held = MAX_VIEW_DEFINITIONS_READ + 2;
    let views: Vec<StoredView> = (1..=held)
        .map(|index| {
            stored_view(
                index as u64,
                &format!("view.v{index}"),
                &format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"),
            )
        })
        .collect();
    let store = store_of(views);

    // Rows differ along HOW MANY of those views one query names, around the budget.
    for (case, named, admitted) in [
        ("one view", 1, true),
        ("as many views as the budget allows", MAX_VIEW_DEFINITIONS_READ, true),
        ("more views than the budget allows", held, false),
    ] {
        let sources: Vec<String> = (1..=named).map(|index| format!("view.v{index}")).collect();
        let query_string = format!("SELECT count(*) AS n FROM {}", sources.join(", "));
        let refused = rejection(&store, &query_string);
        assert_eq!(
            refused.is_none(),
            admitted,
            "case {case:?}: expected an admission of {admitted}, got {refused:?}"
        );
        if let Some(reason) = refused {
            assert!(
                reason.starts_with("Error during planning: table 'view.v"),
                "case {case:?}: the reading stopped on a name it could not read, got {reason:?}"
            );
        }
    }
}

#[test]
fn two_names_reading_one_view_each_read_it() {
    // A reading stops on a CYCLE, not on a name it has read before on another path: two
    // views over one third view are both readable, and two views that read each other are
    // not.
    let store = store_of(vec![
        stored_view(
            1,
            "view.shared",
            &format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        stored_view(2, "view.left", "SELECT * FROM view.shared"),
        stored_view(3, "view.right", "SELECT * FROM view.shared"),
        stored_view(4, "view.loop", "SELECT * FROM view.knot"),
        stored_view(5, "view.knot", "SELECT * FROM view.loop"),
    ]);
    assert_eq!(
        rejection(&store, "SELECT * FROM view.left, view.right"),
        None,
        "two names reading one view each read it"
    );
    assert_eq!(
        rejection(&store, "SELECT * FROM view.loop"),
        Some(table_not_found_message("view.loop")),
        "a cycle two views define between them is where the reading stops"
    );
}

/// A query of `owner`, recorded the way `StartTelemetryQuery` records one: the scan this
/// store's datastores answer, and the status that finished run holds.
fn submitted_query(store: &State, seq: u64, owner: &str) -> StoredTelemetryQuery {
    let query_string = format!("SELECT * FROM {DEFAULT_DATASTORE} {WINDOW}");
    let scan = store
        .admit_telemetry_query(&query_string)
        .expect("a bounded query over the account's datastore is admitted")
        .run();
    StoredTelemetryQuery {
        seq,
        query_id: format!("00000000-0000-4000-8000-{seq:012}"),
        session_id: "session".to_string(),
        owner: owner.to_string(),
        query_string,
        submitted_at: ::aws_smithy_types::DateTime::from_secs(1_767_225_600),
        status: QUERY_STATUS_COMPLETE.to_string(),
        rows: scan.rows,
        bytes_scanned: scan.bytes_scanned,
        records_scanned: scan.records_scanned,
        records_matched: scan.records_matched,
    }
}

#[test]
fn a_run_reports_what_its_scan_matched_and_is_complete_when_it_is_recorded() {
    let mut store = State::default();
    let recorded = submitted_query(&store, 1, "mine");
    store.insert_telemetry_query(recorded);
    let held = store
        .telemetry_query("mine", "00000000-0000-4000-8000-000000000001")
        .expect("the query the caller submitted");
    assert_eq!(
        held.status, QUERY_STATUS_COMPLETE,
        "the scan is over when the query is recorded, got {:?}",
        held.status
    );
    assert_eq!(
        held.percent_complete(),
        100,
        "a finished run has done all of its work, got {}",
        held.percent_complete()
    );
    // The datastores of this store hold no telemetry record, so the scan matched none.
    assert_eq!(
        (held.rows.len(), held.records_scanned, held.records_matched),
        (0, 0, 0),
        "expected the empty scan this store's datastores answer, got {held:?}"
    );
}

#[test]
fn a_query_is_the_caller_s_that_submitted_it() {
    let mut store = State::default();
    let mine = submitted_query(&store, 1, "mine");
    let theirs = submitted_query(&store, 2, "theirs");
    store.insert_telemetry_query(mine);
    store.insert_telemetry_query(theirs);
    // Rows differ along who asks for which record, because a query belongs to the
    // principal that submitted it: an id another caller holds and an id nobody holds are
    // the same answer.
    for (case, owner, query_id, held) in [
        (
            "the caller's own query",
            "mine",
            "00000000-0000-4000-8000-000000000001",
            true,
        ),
        (
            "a query another caller submitted",
            "mine",
            "00000000-0000-4000-8000-000000000002",
            false,
        ),
        (
            "an id nobody holds",
            "mine",
            "00000000-0000-4000-8000-000000000009",
            false,
        ),
        (
            "the other caller's own query",
            "theirs",
            "00000000-0000-4000-8000-000000000002",
            true,
        ),
    ] {
        let found = store.telemetry_query(owner, query_id).is_some();
        assert_eq!(
            found, held,
            "case {case:?}: expected a hit of {held}, got {found}"
        );
    }
}

#[test]
fn the_store_keeps_its_bound_by_dropping_the_oldest_query() {
    let mut store = State::default();
    for seq in 1..=u64::try_from(TELEMETRY_QUERY_RETAINED).unwrap_or(u64::MAX) {
        let recorded = submitted_query(&store, seq, "mine");
        store.insert_telemetry_query(recorded);
    }
    assert_eq!(
        store.telemetry_queries.len(),
        TELEMETRY_QUERY_RETAINED,
        "the store holds what it retains"
    );
    // One more submission drops the oldest record rather than growing the store.
    let recorded = submitted_query(
        &store,
        u64::try_from(TELEMETRY_QUERY_RETAINED).unwrap_or(u64::MAX) + 1,
        "mine",
    );
    store.insert_telemetry_query(recorded);
    assert_eq!(
        store.telemetry_queries.len(),
        TELEMETRY_QUERY_RETAINED,
        "a submission past the bound drops a record rather than growing the store"
    );
    assert!(
        store
            .telemetry_query("mine", "00000000-0000-4000-8000-000000000001")
            .is_none(),
        "the record dropped is the oldest one"
    );
}

#[test]
fn a_row_page_token_resumes_only_the_read_it_was_minted_for() {
    let query_id = "00000000-0000-4000-8000-000000000001";
    let another_query = "00000000-0000-4000-8000-000000000002";
    for (case, rows) in [
        ("the first page", 0),
        ("one row in", 1),
        ("a full page in", 1_000),
    ] {
        let token = encode_telemetry_query_row_page_token(query_id, rows);
        assert_eq!(
            decode_telemetry_query_row_page_token(query_id, &token),
            Some(rows),
            "case {case:?}: the token {token:?} must read back as the cursor it carries"
        );
        // The token names the query whose rows it resumes, so it names no resume point in
        // another query's results.
        assert_eq!(
            decode_telemetry_query_row_page_token(another_query, &token),
            None,
            "case {case:?}: a token of one query's results must not resume another's"
        );
    }
    assert_eq!(
        decode_telemetry_query_row_page_token(query_id, &crate::state::encode_view_page_token(1)),
        None,
        "a token minted for another collection must not resume a result read"
    );
}
