// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a BATCH read answers when some — or none — of the ids it was
//! given resolve, driven over the wire through the same router the emulator boots.
//!
//! TWO RULES ARE UNDER TEST.
//!
//! 1. The per-entry REASON of a partial answer. Every batch read of this service reports an
//!    id it could not resolve under its own entry, and that entry's `ErrorMessage` is the
//!    service's wording for a resource of that kind not being found: the resource's noun, a
//!    space, the id or name exactly as the request carried it, and ` was not found`. It is
//!    the wording of the ENTRY, independent of how the refusal of a single-resource call
//!    naming the same id is worded — a saved query's single-resource refusal states that the
//!    query does not exist, and its batch entry still reads `NamedQuery <id> was not found`.
//!
//! 2. A batch of query executions must name a SET of ids that resolves something. Two
//!    refusals guard it, and they are decided one before the other: a list that names the
//!    same id more than once asks for one execution twice, which is the request itself being
//!    wrong whatever the ids resolve to, so it is refused before any id is looked up, naming
//!    the input member to correct; and a list of distinct ids in which not one names an
//!    execution is refused as naming no execution at all. Both are HTTP 400
//!    `InvalidRequestException` under the class of a bad request, carried under both names
//!    the wire gives a refusal's code, and both partition nothing. The same batch with one
//!    resolvable id in it is answered. `BatchGetNamedQuery` does NOT share the all-unknown
//!    requirement: a batch of saved-query ids that resolves none of them is still answered,
//!    with every id reported as unprocessed.
//!
//! Each rule is asserted over a TABLE rather than one request: the rows differ along the
//! resource kind, the form and the size of the id that resolves to nothing (inside the
//! constraints the model declares on it, read with
//! `smithy_query(query="shape",shape="NamedQueryId,QueryExecutionId,StatementName")`), how
//! many ids the batch carries (one, several, and the most the modelled list admits), and
//! where the resolvable id sits in the batch.

use serde_json::{json, Map, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    duplicate_batch_keys, ERROR_CODE_INVALID_INPUT, ERROR_CODE_NAMED_QUERY_NOT_FOUND,
    ERROR_CODE_QUERY_EXECUTION_NOT_FOUND, ERROR_CODE_STATEMENT_NAME_NOT_FOUND,
    NO_VALID_QUERY_EXECUTION_ID, QUERY_EXECUTION_IDS_MEMBER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, create_work_group, router, start};

/// Where the query this suite starts writes its results: what matters is that the query HAS
/// a location, so the start is accepted and really mints an id.
const OUTPUT_LOCATION: &str = "s3://athena-results/batch-partial-failure/";

/// The workgroup the prepared statement of this suite belongs to: a prepared statement is
/// addressed within one workgroup.
const WORK_GROUP: &str = "batch-partial-failure";

/// The most ids one batch may carry: the maximum of the modelled `NamedQueryIdList` and
/// `QueryExecutionIdList` `@length` (1 to 50).
const MAX_BATCH_IDS: usize = 50;

/// One batch read of this suite: the operation, its members, the noun its reasons name the
/// resource with, the class a miss carries, and what this account holds for it.
struct BatchRead {
    /// What the batch read resolves, for the case name an assertion reports.
    kind: &'static str,
    /// The operation's name, as a suite names it.
    operation: &'static str,
    /// The input member listing the ids to resolve.
    ids_member: &'static str,
    /// The output member the resolved resources come back in.
    found_member: &'static str,
    /// The output member an unresolved id is reported in.
    unprocessed_member: &'static str,
    /// The member that echoes the id, in both halves of the answer.
    id_member: &'static str,
    /// Any other required input member (the workgroup a prepared statement is addressed in).
    extra: Value,
    /// The class a well-formed id this account resolves nothing under is reported under.
    class: &'static str,
    /// The noun this service's reasons name the resource kind with.
    noun: &'static str,
    /// An id this account really holds.
    held: String,
    /// The ids that resolve to nothing: `(case, id)`.
    misses: Vec<(&'static str, String)>,
}

impl BatchRead {
    /// The request that asks this batch read for `ids`.
    fn request(&self, ids: &[String]) -> Value {
        let mut request = Map::new();
        request.insert(self.ids_member.to_string(), json!(ids));
        for (member, value) in self.extra.as_object().into_iter().flatten() {
            request.insert(member.clone(), value.clone());
        }
        Value::Object(request)
    }

    /// Ask for `ids`: `(status, the whole body)`.
    async fn read(&self, router: &MultiServiceRouter, ids: &[String]) -> (u16, Value) {
        call(router, self.operation, &self.request(ids)).await
    }

    /// The ids answered as resolved resources, in the order answered.
    fn answered(&self, body: &Value) -> Vec<String> {
        body[self.found_member]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|found| {
                found[self.id_member]
                    .as_str()
                    .unwrap_or("<no id>")
                    .to_string()
            })
            .collect()
    }

    /// The entries reported for the ids that resolved to nothing, in order.
    fn unprocessed(&self, body: &Value) -> Vec<Value> {
        body[self.unprocessed_member]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The reason an entry of this batch read must state for `id`: the resource's noun, the
    /// id the request carried, and the fixed text this service's partial answers close with.
    fn expected_reason(&self, id: &str) -> String {
        format!("{} {id} was not found", self.noun)
    }
}

/// `held` with its last character replaced: an id of exactly the form this service holds,
/// which nothing answers to. Built FROM state, so no row is a written-down identifier.
fn flip_last(held: &str) -> String {
    let mut near_miss = held.to_string();
    let last = near_miss.pop().expect("a held id is not empty");
    near_miss.push(if last == 'z' { 'y' } else { 'z' });
    near_miss
}

/// The ids that resolve to nothing for a `NamedQueryId`- or `QueryExecutionId`-shaped id
/// (1 to 128 characters matching `^\S+$`).
fn id_misses(held: &str) -> Vec<(&'static str, String)> {
    vec![
        ("the shortest id the model admits", "x".to_string()),
        ("the longest id the model admits", "x".repeat(128)),
        (
            "a hyphenated UUID nothing was minted under",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string(),
        ),
        (
            "the same UUID in upper case",
            "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE".to_string(),
        ),
        ("an id carrying punctuation", "not/a::resource#id".to_string()),
        ("a held id with its last character changed", flip_last(held)),
    ]
}

/// The names that resolve to nothing for a prepared statement (1 to 256 characters matching
/// `^[a-zA-Z_][a-zA-Z0-9_@:]{1,256}$`).
fn name_misses(held: &str) -> Vec<(&'static str, String)> {
    vec![
        ("the shortest name the pattern admits", "ab".to_string()),
        (
            "the longest name the model admits",
            format!("a{}", "b".repeat(255)),
        ),
        (
            "a name carrying the punctuation the pattern admits",
            "unheld_statement@v1:2".to_string(),
        ),
        ("a held name with its last character changed", flip_last(held)),
    ]
}

/// Save one named query and answer with the id the create minted.
async fn given_named_query(router: &MultiServiceRouter, name: &str) -> String {
    let (status, saved) = call(
        router,
        "CreateNamedQuery",
        &json!({
            "Name": name,
            "Database": "logs",
            "QueryString": "SELECT count(*) FROM requests",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the named query {name} must be created, got {status} with {saved:?}"
    );
    saved["NamedQueryId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNamedQuery must mint an id, got {saved:?}"))
        .to_string()
}

/// Every batch read this service serves, each beside one resource this account really holds.
async fn batch_reads(router: &MultiServiceRouter) -> Vec<BatchRead> {
    create_work_group(router, WORK_GROUP).await;

    let named_query_id = given_named_query(router, "held_by_the_partial_failure_suite").await;
    let execution_id = start(
        router,
        &json!({
            "QueryString": "SELECT 1 AS n",
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;

    let statement_name = "held_statement".to_string();
    let (status, created) = call(
        router,
        "CreatePreparedStatement",
        &json!({
            "StatementName": statement_name,
            "WorkGroup": WORK_GROUP,
            "QueryStatement": "SELECT * FROM requests WHERE status = ?",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the prepared statement must be created, got {status} with {created:?}"
    );

    vec![
        BatchRead {
            kind: "a saved query",
            operation: "BatchGetNamedQuery",
            ids_member: "NamedQueryIds",
            found_member: "NamedQueries",
            unprocessed_member: "UnprocessedNamedQueryIds",
            id_member: "NamedQueryId",
            extra: json!({}),
            class: ERROR_CODE_NAMED_QUERY_NOT_FOUND,
            noun: "NamedQuery",
            misses: id_misses(&named_query_id),
            held: named_query_id,
        },
        BatchRead {
            kind: "a query execution",
            operation: "BatchGetQueryExecution",
            ids_member: "QueryExecutionIds",
            found_member: "QueryExecutions",
            unprocessed_member: "UnprocessedQueryExecutionIds",
            id_member: "QueryExecutionId",
            extra: json!({}),
            class: ERROR_CODE_QUERY_EXECUTION_NOT_FOUND,
            noun: "QueryExecution",
            misses: id_misses(&execution_id),
            held: execution_id,
        },
        BatchRead {
            kind: "a prepared statement",
            operation: "BatchGetPreparedStatement",
            ids_member: "PreparedStatementNames",
            found_member: "PreparedStatements",
            unprocessed_member: "UnprocessedPreparedStatementNames",
            id_member: "StatementName",
            extra: json!({ "WorkGroup": WORK_GROUP }),
            class: ERROR_CODE_STATEMENT_NAME_NOT_FOUND,
            noun: "PreparedStatement",
            misses: name_misses(&statement_name),
            held: statement_name,
        },
    ]
}

/// The entry a batch read reports an unresolvable id under states the service's reason for a
/// resource of that kind not being found: the noun, the id the request carried, and the fixed
/// text that closes it — whatever a single-resource call naming the same id is refused with.
#[tokio::test]
async fn an_unresolvable_ids_entry_states_the_resource_was_not_found() {
    let router = router();
    let reads = batch_reads(&router).await;

    for read in &reads {
        for (row, id) in &read.misses {
            let case = format!("{} / {row}", read.kind);
            // Asked for beside an id this account really holds, so the answer is a PARTITION
            // and every batch read of the table is answered rather than refused.
            let (status, body) = read.read(&router, &[read.held.clone(), id.clone()]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {body:?}"
            );
            assert_eq!(
                read.answered(&body),
                vec![read.held.clone()],
                "case {case:?}: expected the held id alone under {}, got {body:?}",
                read.found_member
            );
            let entries = read.unprocessed(&body);
            assert_eq!(
                entries.len(),
                1,
                "case {case:?}: expected exactly one unprocessed entry, got {entries:?}"
            );
            let entry = &entries[0];
            assert_eq!(
                entry[read.id_member].as_str(),
                Some(id.as_str()),
                "case {case:?}: expected the id it was asked for, got {entry:?}"
            );
            assert_eq!(
                entry["ErrorCode"].as_str(),
                Some(read.class),
                "case {case:?}: expected the class {:?}, got {entry:?}",
                read.class
            );
            let expected = read.expected_reason(id);
            assert_eq!(
                entry["ErrorMessage"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the reason {expected:?}, got {entry:?}"
            );
        }
    }

    // The reason is the ENTRY's own: a saved query's single-resource refusal words the same
    // miss differently, and that difference is part of the contract rather than a drift
    // between the two paths.
    let saved = reads
        .iter()
        .find(|read| read.id_member == "NamedQueryId")
        .expect("the saved-query batch read is in the table");
    let absent = flip_last(&saved.held);
    let (status, refused) = call(
        &router,
        "GetNamedQuery",
        &json!({ "NamedQueryId": absent.clone() }),
    )
    .await;
    assert_refusal(
        "a single read of an absent saved query",
        status,
        &refused,
        ERROR_CODE_NAMED_QUERY_NOT_FOUND,
        &format!("NamedQuery: {absent} does not exist"),
    );
    let (status, body) = saved
        .read(&router, &[saved.held.clone(), absent.clone()])
        .await;
    assert_eq!(
        status, 200,
        "the batch read of the same id must be answered, got {status} with {body:?}"
    );
    assert_eq!(
        saved.unprocessed(&body)[0]["ErrorMessage"].as_str(),
        Some(saved.expected_reason(&absent).as_str()),
        "the batch entry states the batch read's own reason, got {body:?}"
    );
}

/// A batch of query executions in which NOT ONE id resolves names no execution at all: the
/// whole call is refused with the class of a bad request and the sentence that states the
/// requirement, and nothing is partitioned.
#[tokio::test]
async fn a_batch_of_query_executions_resolving_nothing_is_refused_whole() {
    let router = router();
    let reads = batch_reads(&router).await;
    let executions = reads
        .iter()
        .find(|read| read.id_member == "QueryExecutionId")
        .expect("the query-execution batch read is in the table");

    // The rows differ along how many ids the batch carries and what form they take: one id,
    // a pair, the forms of the miss table, a repeated id, and the most the modelled list
    // admits.
    let mut rows: Vec<(String, Vec<String>)> = vec![
        (
            "one id that resolves to nothing".to_string(),
            vec![flip_last(&executions.held)],
        ),
        (
            "two ids, neither resolving".to_string(),
            vec![
                flip_last(&executions.held),
                "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string(),
            ],
        ),
        (
            "every form of the miss table at once".to_string(),
            executions
                .misses
                .iter()
                .map(|(_, id)| id.clone())
                .collect(),
        ),
        (
            "the most ids the modelled list admits".to_string(),
            (0..MAX_BATCH_IDS)
                .map(|position| format!("unresolvable-{position}"))
                .collect(),
        ),
    ];
    rows.extend(
        executions
            .misses
            .iter()
            .map(|(row, id)| (format!("alone: {row}"), vec![id.clone()])),
    );

    for (case, ids) in &rows {
        let (status, body) = executions.read(&router, ids).await;
        assert_refusal(
            case,
            status,
            &body,
            ERROR_CODE_INVALID_INPUT,
            NO_VALID_QUERY_EXECUTION_ID,
        );
        assert!(
            body[executions.found_member].is_null()
                && body[executions.unprocessed_member].is_null(),
            "case {case:?}: a refused request partitions nothing, got {body:?}"
        );
    }

    // ONE resolvable id is enough, wherever it sits in the batch: the call is answered, the
    // execution comes back, and every other id is reported as unprocessed.
    let unresolvable: Vec<String> = (0..3)
        .map(|position| format!("still-unresolvable-{position}"))
        .collect();
    for position in 0..=unresolvable.len() {
        let case = format!("the resolvable id at position {position}");
        let mut ids = unresolvable.clone();
        ids.insert(position, executions.held.clone());
        let (status, body) = executions.read(&router, &ids).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch with one resolvable id is answered, got {status} with \
             {body:?}"
        );
        assert_eq!(
            executions.answered(&body),
            vec![executions.held.clone()],
            "case {case:?}: expected the held execution answered, got {body:?}"
        );
        let reported: Vec<String> = executions
            .unprocessed(&body)
            .iter()
            .filter_map(|entry| entry[executions.id_member].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            reported, unresolvable,
            "case {case:?}: expected every other id reported as unprocessed, got {body:?}"
        );
    }

    // The refusals changed nothing: the held execution is still answered afterwards.
    let (status, body) = executions
        .read(&router, std::slice::from_ref(&executions.held))
        .await;
    assert_eq!(
        status, 200,
        "the held execution must still be answered, got {status} with {body:?}"
    );
    assert_eq!(
        executions.answered(&body),
        vec![executions.held.clone()],
        "expected the held execution answered, got {body:?}"
    );
}

/// A batch of query executions whose list names the same id more than once is refused for
/// THAT, before any id is resolved: the refusal names the input member to correct, and it is
/// the refusal a list that both repeats an id and resolves nothing gets.
#[tokio::test]
async fn a_batch_of_query_executions_naming_one_id_twice_is_refused_for_the_duplicate() {
    let router = router();
    let reads = batch_reads(&router).await;
    let executions = reads
        .iter()
        .find(|read| read.id_member == "QueryExecutionId")
        .expect("the query-execution batch read is in the table");

    let held = executions.held.clone();
    let absent = flip_last(&held);
    let expected = duplicate_batch_keys(QUERY_EXECUTION_IDS_MEMBER);

    // The rows differ along WHICH id repeats (one that resolves, one that does not), how many
    // times (twice, three times), where the repeats sit (adjacent, apart), how long the list
    // is, and whether the rest of the list resolves anything at all.
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("a held id listed twice", vec![held.clone(), held.clone()]),
        (
            "an unresolvable id listed twice",
            vec![absent.clone(), absent.clone()],
        ),
        (
            "a held id listed twice around another",
            vec![held.clone(), absent.clone(), held.clone()],
        ),
        (
            "a held id listed three times",
            vec![held.clone(), held.clone(), held.clone()],
        ),
        (
            "one repeat inside a longer list that resolves nothing else",
            vec![
                absent.clone(),
                "unresolvable-a".to_string(),
                absent.clone(),
                "unresolvable-b".to_string(),
            ],
        ),
        (
            "the most ids the modelled list admits, with one repeated",
            (0..MAX_BATCH_IDS)
                .map(|position| {
                    if position == 0 || position == MAX_BATCH_IDS - 1 {
                        held.clone()
                    } else {
                        format!("unresolvable-{position}")
                    }
                })
                .collect(),
        ),
    ];

    for (case, ids) in &rows {
        let (status, body) = executions.read(&router, ids).await;
        assert_refusal(case, status, &body, ERROR_CODE_INVALID_INPUT, &expected);
        assert!(
            body[executions.found_member].is_null()
                && body[executions.unprocessed_member].is_null(),
            "case {case:?}: a refused request partitions nothing, got {body:?}"
        );
        // The duplicate is decided FIRST: a list that also resolves nothing is still refused
        // for the repeat rather than for naming no execution.
        assert_ne!(
            crate::harness::message(&body),
            NO_VALID_QUERY_EXECUTION_ID,
            "case {case:?}: the repeat is what the refusal must state, got {body:?}"
        );
    }

    // The same lists with the repeat dropped are answered: what the refusal objected to is
    // the repeat and nothing else.
    for (case, ids) in &rows {
        let mut seen = std::collections::BTreeSet::new();
        let distinct: Vec<String> = ids
            .iter()
            .filter(|id| seen.insert((*id).clone()))
            .cloned()
            .collect();
        if !distinct.contains(&held) {
            continue;
        }
        let (status, body) = executions.read(&router, &distinct).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the same list without the repeat is answered, got {status} with \
             {body:?}"
        );
        assert_eq!(
            executions.answered(&body),
            vec![held.clone()],
            "case {case:?}: expected the held execution answered, got {body:?}"
        );
    }
}

/// The requirement belongs to the batch read of query executions: a batch of SAVED QUERY ids
/// that resolves none of them is answered, with every id reported as unprocessed.
#[tokio::test]
async fn a_batch_of_saved_queries_resolving_nothing_is_still_answered() {
    let router = router();
    let reads = batch_reads(&router).await;
    let saved = reads
        .iter()
        .find(|read| read.id_member == "NamedQueryId")
        .expect("the saved-query batch read is in the table");

    // The rows differ along how many ids the batch carries: one, the forms of the miss table
    // at once, and the most the modelled list admits.
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("one id that resolves to nothing", vec![flip_last(&saved.held)]),
        (
            "every form of the miss table at once",
            saved.misses.iter().map(|(_, id)| id.clone()).collect(),
        ),
        (
            "the most ids the modelled list admits",
            (0..MAX_BATCH_IDS)
                .map(|position| format!("unresolvable-{position}"))
                .collect(),
        ),
    ];

    for (case, ids) in &rows {
        let (status, body) = saved.read(&router, ids).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch of saved-query ids is answered, got {status} with {body:?}"
        );
        assert!(
            saved.answered(&body).is_empty(),
            "case {case:?}: no unresolvable id may be answered as a saved query, got {body:?}"
        );
        let reported: Vec<String> = saved
            .unprocessed(&body)
            .iter()
            .filter_map(|entry| entry[saved.id_member].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            &reported, ids,
            "case {case:?}: expected every id reported as unprocessed in order, got {body:?}"
        );
        for entry in saved.unprocessed(&body) {
            let id = entry[saved.id_member].as_str().unwrap_or_default();
            let expected = saved.expected_reason(id);
            assert_eq!(
                entry["ErrorMessage"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the reason {expected:?}, got {entry:?}"
            );
        }
    }
}
