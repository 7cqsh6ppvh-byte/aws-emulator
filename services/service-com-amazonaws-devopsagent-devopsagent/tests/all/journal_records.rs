// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the journal of one execution: `ListJournalRecords`
//! (POST `/journal/agent-space/{agentSpaceId}/journalRecords`) over the records the
//! chat plane writes about a chat execution (`CreateChat`, `UpdateChat`).
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! 1. An execution's journal is the record of what this service recorded about
//!    that execution: creating it opens the journal, and each change that applies
//!    appends one record carrying the members it set — while a call that changes
//!    nothing records nothing. Every record names the space and execution it
//!    belongs to, its own identifier, its type, its instant and the identity whose
//!    request caused it.
//! 2. `recordType` filters the listing, and the empty string returns all types; a
//!    type nothing wrote selects no record rather than being refused.
//! 3. `order` sorts the records by timestamp: `ASC` oldest first, `DESC` newest
//!    first, and a request that names no order is served the modelled `DESC`.
//! 4. `limit` bounds a page, a `nextToken` is issued only while records follow the
//!    page just served, and walking the pages of a listing reports every record it
//!    selects exactly once, in its order, whatever the page size.
//! 5. A `nextToken` this service did not issue is refused with HTTP 400
//!    `ValidationException` in the words the service words that refusal in, and
//!    the listing is unchanged by it.
//! 6. A listing addressed to a journal INSIDE an agent space authorises the caller
//!    against that space first, so an `agentSpaceId` that resolves to no space
//!    fails CLOSED with HTTP 403 `AccessDeniedException`; inside a space the caller
//!    reached, an `executionId` nothing has recorded anything under is served an
//!    empty page rather than refused.
//! 7. Listing a journal changes nothing a later caller sees.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    ACCESS_DENIED_MESSAGE, JOURNAL_INVALID_PAGINATION_TOKEN_MESSAGE,
    JOURNAL_RECORD_TYPE_EXECUTION_CREATED, JOURNAL_RECORD_TYPE_EXECUTION_UPDATED,
    JOURNAL_USER_TYPE_IAM, ORDER_ASC, ORDER_DESC,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which
/// is how the router resolves which service claims a request. Signature
/// verification is switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The published bounds of `ListJournalRecordsRequest$limit` (`@range(min: 1, max:
/// 100)`, `@default(100)`), from `smithy_query(query="operation",
/// operation="ListJournalRecords")`.
const LIMIT_MIN: i64 = 1;
const LIMIT_MAX: i64 = 100;

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(Arc::new(
            engine::InMemoryEngine::new(),
        )),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an
/// empty body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Create an agent space and return its id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(status, 201, "case {name:?}: expected 201, got {status}");
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// Create a chat execution and return its minted `executionId`.
async fn create_chat(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    let uri = format!("/agents/agent-space/{space}/chat/create");
    let (status, body) = call(router, "POST", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CreateChat, got {status}: {body}"
    );
    body["executionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no executionId in {body}"))
        .to_string()
}

/// `UpdateChat` for one chat execution, with the body the case supplies.
async fn update_chat(
    router: &MultiServiceRouter,
    space: &str,
    execution: &str,
    body: Value,
) -> (u16, Value) {
    let uri = format!("/agents/agent-space/{space}/chat/{execution}");
    call(router, "PATCH", &uri, Some(body)).await
}

/// Apply one `UpdateChat` the case expects to be accepted.
async fn apply_update(
    router: &MultiServiceRouter,
    space: &str,
    execution: &str,
    body: Value,
    case: &str,
) {
    let (status, answer) = update_chat(router, space, execution, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateChat, got {status}: {answer}"
    );
}

/// `ListJournalRecords` with the body the case supplies.
async fn list_journal(router: &MultiServiceRouter, space: &str, body: Value) -> (u16, Value) {
    let uri = format!("/journal/agent-space/{space}/journalRecords");
    call(router, "POST", &uri, Some(body)).await
}

/// The request body of one journal listing: only the members the case names are
/// sent, so an absent member is really absent on the wire.
fn journal_request(
    execution: &str,
    order: Option<&str>,
    record_type: Option<&str>,
    limit: Option<i64>,
    next_token: Option<&str>,
) -> Value {
    let mut body = json!({"executionId": execution});
    if let Some(order) = order {
        body["order"] = json!(order);
    }
    if let Some(record_type) = record_type {
        body["recordType"] = json!(record_type);
    }
    if let Some(limit) = limit {
        body["limit"] = json!(limit);
    }
    if let Some(token) = next_token {
        body["nextToken"] = json!(token);
    }
    body
}

/// One accepted journal listing.
async fn journal_page(
    router: &MultiServiceRouter,
    space: &str,
    body: Value,
    case: &str,
) -> (Vec<Value>, Option<String>) {
    let (status, answer) = list_journal(router, space, body.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListJournalRecords{body}, got {status}: {answer}"
    );
    let records = answer["records"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no records list in {answer}"))
        .clone();
    let next = answer["nextToken"].as_str().map(str::to_string);
    (records, next)
}

/// The `recordId`s of a page, in the order it reported them.
fn record_ids(case: &str, records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| member(case, record, "recordId").to_string())
        .collect()
}

/// One string member of a reported record.
fn member<'a>(case: &str, record: &'a Value, name: &str) -> &'a str {
    record[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no {name} in {record}"))
}

/// The epoch-seconds instant a record carries. A journal timestamp renders as
/// restJson1's default epoch seconds, so a case can order two records by reading
/// them as numbers.
fn instant(case: &str, record: &Value) -> f64 {
    record["createdAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: no createdAt instant in {record}"))
}

/// Every record the listing selects, collected by walking its pages, with each
/// page held to `limit`.
async fn walk_pages(
    router: &MultiServiceRouter,
    space: &str,
    execution: &str,
    order: Option<&str>,
    record_type: Option<&str>,
    limit: Option<i64>,
    case: &str,
) -> Vec<Value> {
    let mut collected: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let body = journal_request(execution, order, record_type, limit, next.as_deref());
        let (page, token) = journal_page(router, space, body, case).await;
        if let Some(limit) = limit {
            assert!(
                page.len() <= limit as usize,
                "case {case:?}: page of {} records exceeds limit {limit}",
                page.len()
            );
        }
        if token.is_some() {
            assert!(
                !page.is_empty(),
                "case {case:?}: a nextToken was issued for an empty page"
            );
        }
        collected.extend(page);
        next = token;
        pages += 1;
        assert!(
            pages < 64,
            "case {case:?}: the listing issued a nextToken for {pages} pages without ending"
        );
        if next.is_none() {
            return collected;
        }
    }
}

/// The `content` members of a record, as a sorted list of pairs, so a case can
/// state what the event carried without depending on member order.
fn content_members(case: &str, record: &Value) -> Vec<(String, String)> {
    let content = record["content"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: content is not a set of members in {record}"));
    let mut members: Vec<(String, String)> = content
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: content.{name} is not a string"))
                    .to_string(),
            )
        })
        .collect();
    members.sort();
    members
}

/// What a case expects of one record: its type and the members its content
/// carries.
fn assert_record(
    case: &str,
    record: &Value,
    space: &str,
    execution: &str,
    record_type: &str,
    content: &[(&str, &str)],
) {
    assert_eq!(
        member(case, record, "agentSpaceId"),
        space,
        "case {case:?}: record names agentSpaceId {:?}, not the space {space} it was listed from",
        record["agentSpaceId"]
    );
    assert_eq!(
        member(case, record, "executionId"),
        execution,
        "case {case:?}: record names executionId {:?}, not the execution {execution} it belongs to",
        record["executionId"]
    );
    assert_eq!(
        member(case, record, "recordType"),
        record_type,
        "case {case:?}: record reports recordType {:?}, not {record_type}",
        record["recordType"]
    );
    let mut expected: Vec<(String, String)> = content
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    expected.sort();
    assert_eq!(
        content_members(case, record),
        expected,
        "case {case:?}: record content is {:?}, not the members the event carried {expected:?}",
        record["content"]
    );
}

/// The identity a record attributes its event to.
fn assert_user_reference(case: &str, record: &Value) -> String {
    let reference = record
        .get("userReference")
        .unwrap_or_else(|| panic!("case {case:?}: no userReference in {record}"));
    assert_eq!(
        member(case, reference, "userType"),
        JOURNAL_USER_TYPE_IAM,
        "case {case:?}: record attributes its event to userType {:?}, not {JOURNAL_USER_TYPE_IAM}",
        reference["userType"]
    );
    let user_id = member(case, reference, "userId").to_string();
    assert!(
        !user_id.is_empty(),
        "case {case:?}: record attributes its event to an empty userId"
    );
    user_id
}

/// One accepted change to a chat execution, and the content members of the journal
/// record it appends.
type UpdateRow = (
    &'static str,
    Value,
    &'static [(&'static str, &'static str)],
);

/// RULE 1: the journal of an execution holds what the service recorded about it —
/// the creation, then one record per change that applied — and a call that changes
/// nothing records nothing.
#[tokio::test]
async fn journal_records_follow_the_events_recorded_for_the_execution() {
    let router = new_router();
    let space = create_space(&router, "journal-events").await;
    let execution = create_chat(&router, &space, "creation opens the journal").await;

    let opened = walk_pages(
        &router,
        &space,
        &execution,
        Some(ORDER_ASC),
        None,
        None,
        "creation opens the journal",
    )
    .await;
    assert_eq!(
        opened.len(),
        1,
        "case {:?}: a created execution's journal holds {} records, not the one that opens it: {opened:?}",
        "creation opens the journal",
        opened.len()
    );
    assert_record(
        "creation opens the journal",
        &opened[0],
        &space,
        &execution,
        JOURNAL_RECORD_TYPE_EXECUTION_CREATED,
        &[("archiveStatus", "ACTIVE")],
    );
    let caller = assert_user_reference("creation opens the journal", &opened[0]);

    // The rows differ along what the rule generalises over: which members an
    // accepted change carries, and therefore what the record it appends reports.
    // Each row is applied in turn to the same execution, so each is also a change
    // to the state the row before it left.
    let rows: [UpdateRow; 5] = [
        (
            "summary set",
            json!({"summary": "first look at the alarm"}),
            &[("summary", "first look at the alarm")],
        ),
        (
            "summary replaced",
            json!({"summary": "root cause found"}),
            &[("summary", "root cause found")],
        ),
        (
            "archived",
            json!({"archiveStatus": "ARCHIVED"}),
            &[("archiveStatus", "ARCHIVED")],
        ),
        (
            "unarchived with a new summary",
            json!({"summary": "reopened", "archiveStatus": "ACTIVE"}),
            &[("summary", "reopened"), ("archiveStatus", "ACTIVE")],
        ),
        (
            "summary set to the same value again",
            json!({"summary": "reopened"}),
            &[("summary", "reopened")],
        ),
    ];

    let mut expected_count = 1usize;
    let mut minted: BTreeSet<String> = BTreeSet::new();
    minted.insert(member("creation opens the journal", &opened[0], "recordId").to_string());
    for (case, body, content) in rows {
        apply_update(&router, &space, &execution, body, case).await;
        expected_count += 1;

        let records = walk_pages(
            &router,
            &space,
            &execution,
            Some(ORDER_ASC),
            None,
            None,
            case,
        )
        .await;
        assert_eq!(
            records.len(),
            expected_count,
            "case {case:?}: the journal holds {} records, not the {expected_count} events recorded for the execution",
            records.len()
        );
        let newest = records
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the journal reported no record"));
        assert_record(
            case,
            newest,
            &space,
            &execution,
            JOURNAL_RECORD_TYPE_EXECUTION_UPDATED,
            content,
        );
        assert_eq!(
            assert_user_reference(case, newest),
            caller,
            "case {case:?}: the same caller's event is attributed to another userId"
        );
        assert!(
            minted.insert(member(case, newest, "recordId").to_string()),
            "case {case:?}: recordId {} was minted twice",
            member(case, newest, "recordId")
        );
        assert!(
            instant(case, newest) >= instant(case, &records[0]),
            "case {case:?}: the newest record is stamped before the oldest one"
        );
    }

    // A call that changes nothing records nothing: a request naming no member, and
    // a repeat carrying the `clientToken` of an update already applied, are both
    // accepted and leave the journal as it was.
    apply_update(
        &router,
        &space,
        &execution,
        json!({}),
        "an update naming nothing",
    )
    .await;
    apply_update(
        &router,
        &space,
        &execution,
        json!({"summary": "idempotent", "clientToken": "token-1"}),
        "the first update carrying a token",
    )
    .await;
    expected_count += 1;
    apply_update(
        &router,
        &space,
        &execution,
        json!({"summary": "idempotent", "clientToken": "token-1"}),
        "a repeat carrying the token already applied",
    )
    .await;

    let records = walk_pages(
        &router,
        &space,
        &execution,
        Some(ORDER_ASC),
        None,
        None,
        "changes that applied nothing",
    )
    .await;
    assert_eq!(
        records.len(),
        expected_count,
        "case {:?}: the journal holds {} records, not the {expected_count} changes that applied",
        "changes that applied nothing",
        records.len()
    );
}

/// RULES 2 and 3: `recordType` selects which records are served (the empty string
/// every type), and `order` sorts them by timestamp, with `DESC` the default a
/// request that names no order is served.
#[tokio::test]
async fn journal_listing_filters_by_record_type_and_sorts_by_order() {
    let router = new_router();
    let space = create_space(&router, "journal-order").await;
    let execution = create_chat(&router, &space, "filter and order").await;
    for summary in ["one", "two", "three"] {
        apply_update(
            &router,
            &space,
            &execution,
            json!({"summary": summary}),
            summary,
        )
        .await;
    }

    let oldest_first = walk_pages(
        &router,
        &space,
        &execution,
        Some(ORDER_ASC),
        None,
        None,
        "ASC",
    )
    .await;
    let ascending = record_ids("ASC", &oldest_first);
    assert_eq!(
        ascending.len(),
        4,
        "case {:?}: the journal holds {} records, not the creation and three changes",
        "ASC",
        ascending.len()
    );
    let mut descending = ascending.clone();
    descending.reverse();
    for (index, record) in oldest_first.iter().enumerate().skip(1) {
        assert!(
            instant("ASC", record) >= instant("ASC", &oldest_first[index - 1]),
            "case {:?}: record {index} is stamped before the record ahead of it",
            "ASC"
        );
    }

    // The rows differ along the ordering the request asks for, including the one it
    // does not ask for at all: `order` carries `@default(\"DESC\")`, so an absent
    // member is served newest first. The values are the model's enum
    // (`smithy_query(query="shape", shape="OrderType")`).
    let order_rows: [(&str, Option<&str>, &Vec<String>); 3] = [
        ("order absent", None, &descending),
        ("order DESC", Some(ORDER_DESC), &descending),
        ("order ASC", Some(ORDER_ASC), &ascending),
    ];
    for (case, order, expected) in order_rows {
        let records = walk_pages(&router, &space, &execution, order, None, None, case).await;
        assert_eq!(
            &record_ids(case, &records),
            expected,
            "case {case:?}: the listing reported {:?}, not {expected:?}",
            record_ids(case, &records)
        );
    }

    // The rows differ along the type the filter names: a type the journal holds
    // records of, the empty string the model documents as every type, and a type
    // nothing wrote.
    let type_rows: [(&str, Option<&str>, usize, Option<&str>); 5] = [
        ("recordType absent", None, 4, None),
        ("recordType empty", Some(""), 4, None),
        (
            "recordType of the creation",
            Some(JOURNAL_RECORD_TYPE_EXECUTION_CREATED),
            1,
            Some(JOURNAL_RECORD_TYPE_EXECUTION_CREATED),
        ),
        (
            "recordType of the changes",
            Some(JOURNAL_RECORD_TYPE_EXECUTION_UPDATED),
            3,
            Some(JOURNAL_RECORD_TYPE_EXECUTION_UPDATED),
        ),
        ("recordType nothing wrote", Some("NO_SUCH_RECORD_TYPE"), 0, None),
    ];
    for (case, record_type, expected, only) in type_rows {
        let records = walk_pages(
            &router,
            &space,
            &execution,
            Some(ORDER_ASC),
            record_type,
            None,
            case,
        )
        .await;
        assert_eq!(
            records.len(),
            expected,
            "case {case:?}: the filter selected {} records, not {expected}",
            records.len()
        );
        if let Some(only) = only {
            for record in &records {
                assert_eq!(
                    member(case, record, "recordType"),
                    only,
                    "case {case:?}: the filter served a record of type {:?}",
                    record["recordType"]
                );
            }
        }
    }
}

/// RULE 4: `limit` bounds a page and a `nextToken` is issued only while records
/// follow it, so walking the pages of a listing reports every record it selects
/// exactly once, in its order, whatever the page size.
#[tokio::test]
async fn journal_listing_pages_through_every_record_it_selects() {
    let router = new_router();
    let space = create_space(&router, "journal-paging").await;
    let execution = create_chat(&router, &space, "paging").await;
    for step in 0..6 {
        apply_update(
            &router,
            &space,
            &execution,
            json!({"summary": format!("step {step}")}),
            "paging",
        )
        .await;
    }
    let total = 7;

    // The rows differ along the page size — including each published bound of
    // `limit` and the sizes either side of the record count — crossed with the two
    // orderings and with a filter that selects a subset.
    let limits: [Option<i64>; 7] = [
        None,
        Some(LIMIT_MIN),
        Some(2),
        Some(3),
        Some(total as i64 - 1),
        Some(total as i64),
        Some(LIMIT_MAX),
    ];
    for order in [ORDER_ASC, ORDER_DESC] {
        let whole = record_ids(
            order,
            &walk_pages(&router, &space, &execution, Some(order), None, None, order).await,
        );
        assert_eq!(
            whole.len(),
            total,
            "case {order:?}: the journal holds {} records, not {total}",
            whole.len()
        );
        for limit in limits {
            let case = format!("order {order}, limit {limit:?}");
            let walked = record_ids(
                &case,
                &walk_pages(
                    &router,
                    &space,
                    &execution,
                    Some(order),
                    None,
                    limit,
                    &case,
                )
                .await,
            );
            assert_eq!(
                walked, whole,
                "case {case:?}: walking the pages reported {walked:?}, not the whole listing {whole:?}"
            );
            let unique: BTreeSet<&String> = walked.iter().collect();
            assert_eq!(
                unique.len(),
                walked.len(),
                "case {case:?}: walking the pages reported a record twice: {walked:?}"
            );

            // A filter and a page size apply together: the pages of a filtered
            // listing carry exactly the records the filter selects.
            let filtered_case = format!("{case}, only the changes");
            let filtered = walk_pages(
                &router,
                &space,
                &execution,
                Some(order),
                Some(JOURNAL_RECORD_TYPE_EXECUTION_UPDATED),
                limit,
                &filtered_case,
            )
            .await;
            assert_eq!(
                filtered.len(),
                total - 1,
                "case {filtered_case:?}: the filtered listing reported {} records, not {}",
                filtered.len(),
                total - 1
            );
            for record in &filtered {
                assert_eq!(
                    member(&filtered_case, record, "recordType"),
                    JOURNAL_RECORD_TYPE_EXECUTION_UPDATED,
                    "case {filtered_case:?}: the filtered listing served {:?}",
                    record["recordType"]
                );
            }
        }
    }

    // The last page of a listing carries no token, and a page that does carry one
    // is followed by records: a single-record page over a journal of seven records
    // is followed six times.
    let (first, token) = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, Some(1), None),
        "the first page of one",
    )
    .await;
    assert_eq!(
        first.len(),
        1,
        "case {:?}: a page of limit 1 carries {} records",
        "the first page of one",
        first.len()
    );
    assert!(
        token.is_some(),
        "case {:?}: no nextToken was issued while six records still follow",
        "the first page of one"
    );
    let (last, token) = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, Some(LIMIT_MAX), None),
        "the whole journal in one page",
    )
    .await;
    assert_eq!(
        last.len(),
        total,
        "case {:?}: the page carries {} records, not {total}",
        "the whole journal in one page",
        last.len()
    );
    assert!(
        token.is_none(),
        "case {:?}: a nextToken was issued for the last page: {token:?}",
        "the whole journal in one page"
    );
}

/// RULE 5: a `nextToken` this service did not issue names no position in the
/// listing, so it is refused rather than read as a resume point — and refusing it
/// changes nothing.
#[tokio::test]
async fn journal_listing_refuses_a_next_token_it_never_issued() {
    let router = new_router();
    let space = create_space(&router, "journal-tokens").await;
    let execution = create_chat(&router, &space, "tokens").await;
    apply_update(
        &router,
        &space,
        &execution,
        json!({"summary": "a change to list"}),
        "tokens",
    )
    .await;

    let before = record_ids(
        "before",
        &walk_pages(
            &router,
            &space,
            &execution,
            Some(ORDER_ASC),
            None,
            None,
            "before",
        )
        .await,
    );

    // The rows differ along HOW the value fails to be a token this service issued:
    // no version marker, a marker with a body that is not hexadecimal, hex of a
    // cursor of the wrong form, and hex of a cursor belonging to another listing
    // (an `executionId`, which is what the chat listing's token carries).
    let rows: [(&str, String); 7] = [
        ("opaque text", "not-a-token".to_string()),
        ("a bare cursor", before[0].clone()),
        ("marker with no body", "v1:".to_string()),
        ("marker with a non-hex body", "v1:zzzz".to_string()),
        (
            "hex of a cursor of the wrong width",
            format!("v1:{}", hex::encode("journal-abc")),
        ),
        (
            "hex of another listing's cursor",
            format!("v1:{}", hex::encode(&execution)),
        ),
        (
            "hex of an unrelated cursor",
            format!("v1:{}", hex::encode("00000000-0000-4000-8000-000000000000")),
        ),
    ];
    for (case, token) in rows {
        let (status, answer) = list_journal(
            &router,
            &space,
            journal_request(&execution, Some(ORDER_ASC), None, None, Some(&token)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for nextToken {token:?}, got {status}: {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answer["__type"]
        );
        let fields = answer["fieldList"].clone();
        assert_eq!(
            answer["message"],
            json!(JOURNAL_INVALID_PAGINATION_TOKEN_MESSAGE),
            "case {case:?}: the refusal reports {:?}, not {JOURNAL_INVALID_PAGINATION_TOKEN_MESSAGE:?}",
            answer["message"]
        );
        assert!(
            fields.is_null(),
            "case {case:?}: the refusal reports a constraint fieldList for a token that violates no modelled constraint: {fields}"
        );
    }

    let after = record_ids(
        "after",
        &walk_pages(
            &router,
            &space,
            &execution,
            Some(ORDER_ASC),
            None,
            None,
            "after",
        )
        .await,
    );
    assert_eq!(
        after, before,
        "case {:?}: the refused tokens changed the listing: {after:?} is not {before:?}",
        "after"
    );

    // A token this listing DID issue resumes it.
    let (_, token) = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, Some(1), None),
        "an issued token",
    )
    .await;
    let token = token.unwrap_or_else(|| panic!("case {:?}: no nextToken issued", "an issued token"));
    let (page, _) = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, Some(1), Some(&token)),
        "an issued token",
    )
    .await;
    assert_eq!(
        record_ids("an issued token", &page),
        vec![before[1].clone()],
        "case {:?}: the issued token resumed at {:?}, not after the page it ended",
        "an issued token",
        record_ids("an issued token", &page)
    );
}

/// RULE 6: the listing authorises the caller against the agent space first; inside
/// a space it reached, an `executionId` nothing has recorded anything under is
/// served an empty page rather than refused.
#[tokio::test]
async fn journal_listing_refuses_an_unreachable_space_and_serves_an_unrecorded_execution() {
    let router = new_router();
    let space = create_space(&router, "journal-refusals").await;
    let other = create_space(&router, "journal-refusals-other").await;
    let execution = create_chat(&router, &space, "refusals").await;
    let foreign = create_chat(&router, &other, "refusals in another space").await;
    apply_update(
        &router,
        &other,
        &foreign,
        json!({"summary": "recorded in the other space"}),
        "refusals in another space",
    )
    .await;

    // The rows differ along the space the listing is addressed to: one that was
    // never created, one whose form is not a minted identifier, and one that was
    // deleted.
    let deleted = create_space(&router, "journal-refusals-deleted").await;
    let (status, answer) = call(
        &router,
        "DELETE",
        &format!("/v1/agentspaces/{deleted}"),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {:?}: expected the space to be deleted, got {status}: {answer}",
        "deleted space"
    );
    let space_rows: [(&str, &str); 3] = [
        ("space that never existed", "00000000-0000-4000-8000-000000000000"),
        ("space identifier of another form", "not-a-space"),
        ("deleted space", &deleted),
    ];
    for (case, addressed) in space_rows {
        let (status, answer) = list_journal(
            &router,
            addressed,
            journal_request(&execution, None, None, None, None),
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected 403, got {status}: {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "AccessDeniedException",
            "case {case:?}: expected AccessDeniedException, got {:?}",
            answer["__type"]
        );
        assert_eq!(
            answer["message"],
            json!(ACCESS_DENIED_MESSAGE),
            "case {case:?}: the refusal reports {:?}, not {ACCESS_DENIED_MESSAGE}",
            answer["message"]
        );
    }

    // The rows differ along the execution named inside a space the caller reached:
    // one whose identifier this emulator never minted, one of the form it does
    // mint, one of the form the journal plane's own identifiers take, and one that
    // exists — with a journal of its own — in ANOTHER space. The journal holds no
    // record under any of them, so each is served an empty page.
    let execution_rows: [(&str, &str); 4] = [
        ("execution that never existed", "no-such-execution"),
        ("unused minted form", "chat-00000000000000ff"),
        (
            "an execution identifier of the journal plane's own form",
            "exec-00000000-0000-4000-8000-000000000000",
        ),
        ("execution of another space", &foreign),
    ];
    for (case, addressed) in execution_rows {
        for order in [None, Some(ORDER_ASC), Some(ORDER_DESC)] {
            let records =
                walk_pages(&router, &space, addressed, order, None, None, case).await;
            assert!(
                records.is_empty(),
                "case {case:?}: the journal of an execution nothing recorded under reported {records:?}"
            );
        }
    }

    // The foreign execution's own journal is unaffected: it is reachable through
    // the space that owns it.
    let records = walk_pages(
        &router,
        &other,
        &foreign,
        Some(ORDER_ASC),
        None,
        None,
        "the other space's own journal",
    )
    .await;
    assert_eq!(
        records.len(),
        2,
        "case {:?}: the journal holds {} records, not the creation and the change recorded for it",
        "the other space's own journal",
        records.len()
    );
}

/// RULE 7: listing a journal changes nothing a later caller sees.
#[tokio::test]
async fn listing_a_journal_changes_nothing() {
    let router = new_router();
    let space = create_space(&router, "journal-reads").await;
    let execution = create_chat(&router, &space, "reads").await;
    apply_update(
        &router,
        &space,
        &execution,
        json!({"summary": "a change to read back"}),
        "reads",
    )
    .await;

    let chat_before = call(
        &router,
        "GET",
        &format!("/agents/agent-space/{space}/chat/get/{execution}"),
        None,
    )
    .await;
    let first = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, None, None),
        "first read",
    )
    .await;

    // Every shape of read, including the paged and filtered ones, then the same
    // listing again.
    for (case, order, record_type, limit) in [
        ("paged", Some(ORDER_ASC), None, Some(1)),
        ("filtered", Some(ORDER_DESC), Some(JOURNAL_RECORD_TYPE_EXECUTION_CREATED), None),
        ("unfiltered", None, Some(""), Some(LIMIT_MAX)),
    ] {
        walk_pages(
            &router,
            &space,
            &execution,
            order,
            record_type,
            limit,
            case,
        )
        .await;
    }

    let again = journal_page(
        &router,
        &space,
        journal_request(&execution, Some(ORDER_ASC), None, None, None),
        "second read",
    )
    .await;
    assert_eq!(
        again, first,
        "case {:?}: the journal reported {again:?} after being read, not {first:?}",
        "second read"
    );
    let chat_after = call(
        &router,
        "GET",
        &format!("/agents/agent-space/{space}/chat/get/{execution}"),
        None,
    )
    .await;
    assert_eq!(
        chat_after, chat_before,
        "case {:?}: reading the journal changed the execution: {chat_after:?} is not {chat_before:?}",
        "second read"
    );
}
