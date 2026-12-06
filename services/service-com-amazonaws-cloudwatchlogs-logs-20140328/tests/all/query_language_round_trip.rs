// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the query LANGUAGE a `DescribeQueries` listing reports its records
//! under, and for what its `queryLanguage` member selects.
//!
//! The rules under test:
//!
//! * `DescribeQueries$queryLanguage` "limits the returned queries to only the ones using the
//!   specified query language": a language the service RECOGNISES — one the model's
//!   `QueryLanguage` enum declares (`smithy_query(query="shape",shape="QueryLanguage")`) —
//!   selects the queries that used it, and one it does not recognise is no language it can
//!   select on, so the listing reports what it would have reported without it.
//! * That same member is the language the listing is OF: every query a request naming a
//!   language reports is reported under THAT language, and only a request naming none reports
//!   each query under the language it was started with (`QueryInfo$queryLanguage`, "the query
//!   language used for this query"). Recorded AWS behaviour: one query started in Logs
//!   Insights QL is reported under the language each listing asks for, including a language the
//!   service does not recognise.
//! * The language itself is a per-query property everywhere else: `GetQueryResults` reports the
//!   language its query was started with, whatever any listing was asked for, so no listing
//!   changes what a later caller sees.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a value a
//! handler does not actually compute from the store cannot pass.
//!
//! The tables span what the rules generalise over: queries started in each language the model's
//! enum declares and in none at all, and listings asking for each of those languages, for a
//! language outside the enum, for a declared value spelled in another case, and for none.

use serde_json::{json, Value};

use crate::harness::{now_ms, Logs};

/// The operations under test.
const START: &str = "StartQuery";
const DESCRIBE: &str = "DescribeQueries";
const RESULTS: &str = "GetQueryResults";

/// The language a query whose start named none runs in, as this service's default — the value
/// the model's `QueryLanguage` enum spells Logs Insights QL with.
const DEFAULT_QUERY_LANGUAGE: &str = "CWLI";

/// The languages the model's `QueryLanguage` enum declares, which are the ones this listing
/// RECOGNISES as a filter. Source: `smithy_query(query="shape",shape="QueryLanguage")`.
const DECLARED_LANGUAGES: [&str; 3] = ["CWLI", "SQL", "PPL"];

/// One started query: what it varies, the `queryLanguage` its start named (`None` for a start
/// that named none), the query string in that language, and the language it was started with.
struct Started {
    case: &'static str,
    named: Option<&'static str>,
    query_string: String,
    language: &'static str,
}

/// The log group the queries read, and the window they are started over, in the epoch SECONDS
/// `StartQuery` documents for its range.
async fn group_with_window(logs: &Logs, group: &str) -> (i64, i64) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    let now_secs = now_ms() / 1_000 + 1;
    (now_secs - 60 * 60, now_secs)
}

/// One query per row, started over the wire: the `queryId` each was minted, beside the row.
async fn start_each(logs: &Logs, group: &str, rows: Vec<Started>) -> Vec<(Started, String)> {
    let (start_time, end_time) = group_with_window(logs, group).await;
    let mut started = Vec::new();
    for row in rows {
        let mut body = json!({
            "startTime": start_time,
            "endTime": end_time,
            "queryString": row.query_string,
        });
        // The SQL language names the log groups it reads in its own statement; the pipelined
        // languages name them in the request.
        if row.named != Some("SQL") {
            body["logGroupNames"] = json!([group]);
        }
        if let Some(named) = row.named {
            body["queryLanguage"] = json!(named);
        }
        let (status, answer) = logs.call(START, &body).await;
        assert_eq!(
            status, 200,
            "case {}: expected HTTP 200 for a start in a language the service runs, got {status} \
             with body {answer}",
            row.case
        );
        let id = answer["queryId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {}: a started query is minted an id, got {answer}", row.case)
            })
            .to_string();
        started.push((row, id));
    }
    started
}

/// The queries one listing reports, as `(queryId, queryLanguage)` pairs.
async fn described(logs: &Logs, case: &str, filter: &Value) -> Vec<(String, String)> {
    let page = logs.ok(DESCRIBE, filter).await;
    page["queries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: {DESCRIBE} reports a queries list, got {page}"))
        .iter()
        .map(|query| {
            (
                query["queryId"].as_str().unwrap_or_default().to_string(),
                query["queryLanguage"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The rows: a start naming no language, and one naming each language the model's enum
/// declares.
fn rows(group: &str) -> Vec<Started> {
    vec![
        Started {
            case: "a start naming no language",
            named: None,
            query_string: "fields @message".to_string(),
            language: DEFAULT_QUERY_LANGUAGE,
        },
        Started {
            case: "a start naming Logs Insights QL",
            named: Some("CWLI"),
            query_string: "fields @timestamp, @message".to_string(),
            language: "CWLI",
        },
        Started {
            case: "a start naming OpenSearch PPL",
            named: Some("PPL"),
            query_string: "stats count() as n".to_string(),
            language: "PPL",
        },
        Started {
            case: "a start naming OpenSearch SQL",
            named: Some("SQL"),
            query_string: format!("SELECT svc FROM `{group}`"),
            language: "SQL",
        },
    ]
}

/// A listing that names NO language reports every query under the language it was started
/// with, and `GetQueryResults` reports the same for each of them.
#[tokio::test]
async fn a_listing_naming_no_language_reports_each_query_under_its_own() {
    let logs = Logs::new();
    const GROUP: &str = "languages/unfiltered";
    let started = start_each(&logs, GROUP, rows(GROUP)).await;

    let listed = described(&logs, "no language named", &json!({})).await;
    for (row, id) in &started {
        let reported = listed
            .iter()
            .find(|(listed_id, _)| listed_id == id)
            .map(|(_, language)| language.clone());
        assert_eq!(
            reported.as_deref(),
            Some(row.language),
            "case {}: expected the query to be reported under {:?}, got {reported:?} from \
             {listed:?}",
            row.case,
            row.language
        );

        // The language is the query's own property: the reader of its results reports the same
        // one, whatever any listing was asked for.
        let answer = logs.ok(RESULTS, &json!({"queryId": id})).await;
        assert_eq!(
            answer["queryLanguage"].as_str(),
            Some(row.language),
            "case {}: {RESULTS} reports the language the query was started with, got {answer}",
            row.case
        );
    }
}

/// A listing that names a language the service RECOGNISES selects the queries that used it —
/// and no others — and reports them under it.
#[tokio::test]
async fn a_listing_of_a_declared_language_selects_the_queries_that_used_it() {
    let logs = Logs::new();
    const GROUP: &str = "languages/declared";
    let started = start_each(&logs, GROUP, rows(GROUP)).await;

    for wanted in DECLARED_LANGUAGES {
        let case = format!("a listing of {wanted}");
        let listed = described(&logs, &case, &json!({"queryLanguage": wanted})).await;
        let expected: Vec<String> = started
            .iter()
            .filter(|(row, _)| row.language == wanted)
            .map(|(_, id)| id.clone())
            .collect();
        for id in &expected {
            assert!(
                listed.iter().any(|(listed_id, _)| listed_id == id),
                "case {case}: the query started in {wanted:?} is selected, got {listed:?}"
            );
        }
        for (listed_id, language) in &listed {
            assert!(
                expected.contains(listed_id),
                "case {case}: only the queries of {wanted:?} are selected, got {listed_id} too"
            );
            assert_eq!(
                language, wanted,
                "case {case}: the listing reports its queries under {wanted:?}, got {language:?} \
                 for {listed_id}"
            );
        }
    }
}

/// A listing that names a language the service does NOT recognise selects nothing out — and
/// reports every query it lists under the language it was asked for, which is what the service
/// answers for a value outside the set the model enumerates.
#[tokio::test]
async fn a_listing_of_an_unrecognised_language_narrows_nothing_and_reports_it() {
    let logs = Logs::new();
    const GROUP: &str = "languages/unrecognised";
    let started = start_each(&logs, GROUP, rows(GROUP)).await;
    let every_id: Vec<String> = started.iter().map(|(_, id)| id.clone()).collect();

    // The rows differ in the FORM of the unrecognised value: a plausible language name, a
    // declared value spelled in another case, and a word that is no language at all.
    for wanted in ["KQL", "cwli", "NOT_A_LANGUAGE"] {
        let case = format!("a listing of {wanted:?}");
        let listed = described(&logs, &case, &json!({"queryLanguage": wanted})).await;
        let ids: Vec<String> = listed.iter().map(|(id, _)| id.clone()).collect();
        for id in &every_id {
            assert!(
                ids.contains(id),
                "case {case}: a language the service does not recognise narrows nothing, so \
                 every query is still reported, got {ids:?}"
            );
        }
        for (id, language) in &listed {
            assert_eq!(
                language, wanted,
                "case {case}: the listing reports its queries under the language it was asked \
                 for, got {language:?} for {id}"
            );
        }
    }

    // And no listing CHANGED any query: each one's own language is what the results reader
    // still reports.
    for (row, id) in &started {
        let answer = logs.ok(RESULTS, &json!({"queryId": id})).await;
        assert_eq!(
            answer["queryLanguage"].as_str(),
            Some(row.language),
            "case {}: a listing leaves the query's own language alone, got {answer}",
            row.case
        );
    }
}
