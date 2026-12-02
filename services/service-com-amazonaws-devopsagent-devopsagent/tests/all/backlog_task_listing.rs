// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListBacklogTasks` (POST
//! `/backlog/agent-space/{agentSpaceId}/tasks/list`) over the tasks
//! `CreateBacklogTask` (POST `/backlog/agent-space/{agentSpaceId}/tasks`) stored.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! 1. The listing reports the tasks the named agent space HOLDS, each rendered as
//!    the task its own read reports, and nothing of any other space; listing them
//!    changes nothing a later caller sees.
//! 2. A listing addressed INSIDE an agent space authorises the caller against that
//!    space first, so an `agentSpaceId` that resolves to no space fails CLOSED with
//!    HTTP 403 `AccessDeniedException` and the fixed wording, whatever the request
//!    names inside it — while a `nextToken` whose FORM this service never issued is
//!    refused for the token before any space is resolved, which discloses no more
//!    than the fail-closed refusal does.
//! 3. Every member of `filter` narrows the listing to the tasks it names, and a
//!    member it omits narrows nothing: `priority`, `status` and `taskType` select
//!    the tasks whose own value the filter names, `createdAfter` bounds the window
//!    inclusively and `createdBefore` exclusively, and `primaryTaskId` selects the
//!    tasks linked to the primary task it names.
//! 4. `sortField` and `order` order the selected tasks: by creation instant unless
//!    the request names `PRIORITY`, ascending only when `order` is `ASC` — `DESC`
//!    being the member's modelled default — and the order is total, so tasks of one
//!    priority keep one order.
//! 5. `limit` bounds a page, a `nextToken` is issued only while a task follows the
//!    page just served, and walking the pages reports every selected task exactly
//!    once in the listing's order, whatever the page size; a `nextToken` this
//!    service did not issue is refused with HTTP 400 `ValidationException` in the
//!    words the service words that refusal in, and the listing is unchanged by it.
//! 6. The filter and sort combinations the request's own documentation says this
//!    listing does not serve are refused with HTTP 400 `ValidationException`, while
//!    every combination it does serve is served.
//!
//! The tables span the classes the rules generalise over rather than one recorded
//! row: each filter member is exercised over every value the seeded tasks carry and
//! over one no task carries, the instant bounds over both their own boundary
//! instants and bounds outside every task's, the orders over both sort fields and
//! both directions with a priority deliberately shared by two tasks, and the page
//! sizes from one task per page up to past the whole listing.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    ACCESS_DENIED_MESSAGE, INVALID_PAGINATION_TOKEN_MESSAGE,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which
/// is how the router resolves which service claims a request. Signature
/// verification is switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The `Priority` levels, most urgent first, from `smithy_query(query="shape",
/// shape="Priority")` — the enum is documented "from highest to lowest urgency".
const PRIORITIES_MOST_URGENT_FIRST: [&str; 5] = ["CRITICAL", "HIGH", "MEDIUM", "LOW", "MINIMAL"];

/// The `TaskStatus` value a created task carries, and two it does not, from
/// `smithy_query(query="shape", shape="TaskStatus")`: a task created through this
/// plane is "awaiting triage analysis", and nothing in this service moves it on.
const STATUS_OF_A_CREATED_TASK: &str = "PENDING_TRIAGE";
const STATUS_IN_PROGRESS: &str = "IN_PROGRESS";
const STATUS_COMPLETED: &str = "COMPLETED";

/// The published bounds of `ListBacklogTasksRequest$limit` (`@range(min: 1, max:
/// 1000)`, `@default(100)`), from `smithy_query(query="operation",
/// operation="ListBacklogTasks")`.
const LIMIT_MIN: i64 = 1;
const LIMIT_MAX: i64 = 1000;

/// The wordings the three restrictions `ListBacklogTasksRequest`'s `filter` and
/// `sortField` state are refused in, written out here rather than read from the
/// service so the test pins the text itself.
const PRIORITY_AND_STATUS_WITHOUT_TYPE_MESSAGE: &str =
    "Filtering by priority and status at the same time when not filtering by type is not permitted";
const SORT_BY_PRIORITY_WITH_TIMESTAMPS_MESSAGE: &str =
    "Sorting by priority is not supported when using timestamp filters";
const SORT_BY_PRIORITY_WITH_FILTER_MESSAGE: &str =
    "Only sorting on createdAt is supported when using priority or status filters alone";

/// One seeded task: the title it is created under, its `taskType` and its
/// `priority`. The types span `TaskType`'s whole value set
/// (`smithy_query(query="shape", shape="TaskType")`), the priorities span
/// `Priority`'s, and two tasks deliberately share one priority so a sort by
/// priority is held to a TOTAL order rather than to the levels alone.
const SEED: [(&str, &str, &str); 6] = [
    ("task-zero", "INVESTIGATION", "MEDIUM"),
    ("task-one", "EVALUATION", "CRITICAL"),
    ("task-two", "RELEASE_TESTING", "MINIMAL"),
    ("task-three", "INVESTIGATION", "MEDIUM"),
    ("task-four", "RELEASE_READINESS_REVIEW", "HIGH"),
    ("task-five", "CODE_CHANGE_RISK_ANALYSIS", "LOW"),
];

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

/// The `message` of an error response.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {status}: {body}"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// Create one backlog task and return the task the create reported.
async fn create_task(
    router: &MultiServiceRouter,
    space: &str,
    title: &str,
    task_type: &str,
    priority: &str,
) -> Value {
    let uri = format!("/backlog/agent-space/{space}/tasks");
    let (status, body) = call(
        router,
        "POST",
        &uri,
        Some(json!({"title": title, "taskType": task_type, "priority": priority})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {title:?}: expected 201 from CreateBacklogTask, got {status}: {body}"
    );
    body["task"].clone()
}

/// Create [`SEED`] in order in `space` and return the tasks the creates reported,
/// in creation order.
async fn seed_tasks(router: &MultiServiceRouter, space: &str) -> Vec<Value> {
    let mut created = Vec::new();
    for (title, task_type, priority) in SEED {
        created.push(create_task(router, space, title, task_type, priority).await);
    }
    created
}

/// `ListBacklogTasks` with the body the case supplies.
async fn list_tasks(router: &MultiServiceRouter, space: &str, body: Value) -> (u16, Value) {
    let uri = format!("/backlog/agent-space/{space}/tasks/list");
    call(router, "POST", &uri, Some(body)).await
}

/// The request body of one listing: only the members the case names are sent, so an
/// absent member is really absent on the wire.
fn request(
    filter: Option<Value>,
    sort_field: Option<&str>,
    order: Option<&str>,
    limit: Option<i64>,
    next_token: Option<&str>,
) -> Value {
    let mut body = json!({});
    if let Some(filter) = filter {
        body["filter"] = filter;
    }
    if let Some(sort_field) = sort_field {
        body["sortField"] = json!(sort_field);
    }
    if let Some(order) = order {
        body["order"] = json!(order);
    }
    if let Some(limit) = limit {
        body["limit"] = json!(limit);
    }
    if let Some(token) = next_token {
        body["nextToken"] = json!(token);
    }
    body
}

/// One accepted listing: the tasks it reported and the `nextToken` it issued.
async fn page(
    router: &MultiServiceRouter,
    space: &str,
    body: Value,
    case: &str,
) -> (Vec<Value>, Option<String>) {
    let (status, answer) = list_tasks(router, space, body.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListBacklogTasks {body}, got {status}: {answer}"
    );
    let tasks = answer["tasks"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no tasks list in {answer}"))
        .clone();
    let next = answer["nextToken"].as_str().map(str::to_string);
    (tasks, next)
}

/// One string member of a reported task.
fn member<'a>(case: &str, task: &'a Value, name: &str) -> &'a str {
    task[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no {name} in {task}"))
}

/// The titles of a page, in the order it reported them.
fn titles(case: &str, tasks: &[Value]) -> Vec<String> {
    tasks
        .iter()
        .map(|task| member(case, task, "title").to_string())
        .collect()
}

/// The `taskId`s of a page, in the order it reported them.
fn ids(case: &str, tasks: &[Value]) -> Vec<String> {
    tasks
        .iter()
        .map(|task| member(case, task, "taskId").to_string())
        .collect()
}

/// Every task one listing selects, collected by walking its pages, with each page
/// held to `limit`: a page before the last carries exactly `limit` tasks and issues
/// a token, and the last page issues none.
async fn walk_pages(
    router: &MultiServiceRouter,
    space: &str,
    filter: Option<Value>,
    sort_field: Option<&str>,
    order: Option<&str>,
    limit: i64,
    case: &str,
) -> Vec<Value> {
    let mut collected: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // One page per task plus the request that finds no more, so a listing that never
    // stops issuing tokens fails here instead of looping.
    let rounds = SEED.len() + 2;
    for round in 0..rounds {
        let body = request(
            filter.clone(),
            sort_field,
            order,
            Some(limit),
            token.as_deref(),
        );
        let (tasks, next) = page(router, space, body, case).await;
        assert!(
            tasks.len() <= limit as usize,
            "case {case:?} page {round}: a page of limit {limit} reported {} tasks",
            tasks.len()
        );
        if next.is_some() {
            assert_eq!(
                tasks.len(),
                limit as usize,
                "case {case:?} page {round}: a token was issued after a page short of limit {limit}: {} tasks",
                tasks.len()
            );
        }
        collected.extend(tasks);
        match next {
            None => return collected,
            Some(next) => token = Some(next),
        }
    }
    panic!("case {case:?}: the listing issued a nextToken for {rounds} pages running");
}

/// RULE 1: the listing reports what the space holds, as its own read reports it, and
/// nothing of another space; and listing changes nothing.
#[tokio::test]
async fn a_listing_reports_the_tasks_the_space_holds() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing").await;
    let other = create_space(&router, "backlog-listing-other").await;
    let empty = create_space(&router, "backlog-listing-empty").await;

    let created = seed_tasks(&router, &space).await;
    let elsewhere = create_task(&router, &other, "task-elsewhere", "INVESTIGATION", "HIGH").await;

    let (tasks, token) = page(&router, &space, request(None, None, None, None, None), "all").await;
    assert_eq!(
        ids("all", &tasks).into_iter().collect::<BTreeSet<_>>(),
        ids("all", &created).into_iter().collect::<BTreeSet<_>>(),
        "case {:?}: the listing must report exactly the tasks the space holds",
        "all"
    );
    assert!(
        token.is_none(),
        "case {:?}: a nextToken was issued for a listing that holds every task: {token:?}",
        "all"
    );
    let elsewhere_id = member("elsewhere", &elsewhere, "taskId").to_string();
    assert!(
        !ids("all", &tasks).contains(&elsewhere_id),
        "case {:?}: the listing reported a task of another space",
        "all"
    );

    // Each reported task is the task its own read reports: the listing renders the
    // stored record rather than a second projection of it.
    for task in &tasks {
        let task_id = member("read back", task, "taskId");
        let (status, read) = call(
            &router,
            "GET",
            &format!("/backlog/agent-space/{space}/tasks/{task_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {task_id:?}: expected 200 from GetBacklogTask, got {status}: {read}"
        );
        assert_eq!(
            &read["task"], task,
            "case {task_id:?}: the listing and the read disagree about one task"
        );
    }

    // The other space reports its own task alone, and a space holding none reports an
    // empty list rather than someone else's tasks.
    let (others, _) = page(
        &router,
        &other,
        request(None, None, None, None, None),
        "other space",
    )
    .await;
    assert_eq!(
        ids("other space", &others),
        vec![elsewhere_id],
        "case {:?}: the listing must report only that space's task",
        "other space"
    );
    let (none, token) = page(
        &router,
        &empty,
        request(None, None, None, None, None),
        "empty space",
    )
    .await;
    assert!(
        none.is_empty() && token.is_none(),
        "case {:?}: expected an empty page with no token, got {} tasks and {token:?}",
        "empty space",
        none.len()
    );

    // Listing is a report: a second listing of each space answers the same.
    for (case, space_id) in [("all again", space.as_str()), ("other again", other.as_str())] {
        let (first, _) = page(&router, space_id, request(None, None, None, None, None), case).await;
        let (second, _) = page(&router, space_id, request(None, None, None, None, None), case).await;
        assert_eq!(
            first, second,
            "case {case:?}: two listings of one space disagree"
        );
    }
}

/// RULE 2: an `agentSpaceId` that resolves to no space fails closed, whatever the
/// request names inside it.
#[tokio::test]
async fn an_agent_space_that_resolves_to_nothing_fails_closed() {
    let router = new_router();
    let present = create_space(&router, "backlog-listing-fail-closed").await;
    let created = seed_tasks(&router, &present).await;

    // The rows differ in length, character class and form across
    // `AgentSpaceIdentifier`'s 1..2048 bound (which carries no pattern), and include
    // both of its published length bounds and a space that was deleted.
    let deleted = create_space(&router, "backlog-listing-deleted").await;
    create_task(&router, &deleted, "task-of-a-deleted-space", "INVESTIGATION", "LOW").await;
    let (status, body) = call(
        &router,
        "DELETE",
        &format!("/v1/agentspaces/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {:?}: expected 204 from DeleteAgentSpace, got {status}: {body}",
        "delete"
    );

    let rows = [
        "a".to_string(),
        "7".to_string(),
        "as-0000000000000000".to_string(),
        "Mixed-Case-Agent-Space-42".to_string(),
        "---".to_string(),
        "as_0000000000000000.v2".to_string(),
        "z".repeat(2048),
        deleted.clone(),
    ];
    for space_id in rows {
        assert_ne!(
            space_id, present,
            "the table must not name the space that exists"
        );
        // Whatever the request names inside the space — a filter, a sort, a page
        // size — nothing about its contents is reported.
        for (case, body) in [
            ("bare", request(None, None, None, None, None)),
            (
                "filtered and sorted",
                request(
                    Some(json!({"priority": ["HIGH"]})),
                    Some("CREATED_AT"),
                    Some("ASC"),
                    Some(LIMIT_MIN),
                    None,
                ),
            ),
        ] {
            let (status, answer) = list_tasks(&router, &space_id, body).await;
            assert_eq!(
                status, 403,
                "case {case} in {space_id:?}: expected 403, got {status}: {answer}"
            );
            assert_eq!(
                error_code(&answer),
                "AccessDeniedException",
                "case {case} in {space_id:?}: expected AccessDeniedException, got {answer}"
            );
            assert_eq!(
                message(&answer),
                ACCESS_DENIED_MESSAGE,
                "case {case} in {space_id:?}: expected the fixed access-denied wording, got {:?}",
                message(&answer)
            );
            assert!(
                !message(&answer).contains(space_id.as_str()),
                "case {case} in {space_id:?}: the refusal must disclose no identifier, got {:?}",
                message(&answer)
            );
        }
    }

    // The space that does exist is still served, so the arm is decided from the store.
    let (tasks, _) = page(
        &router,
        &present,
        request(None, None, None, None, None),
        "the space that exists",
    )
    .await;
    assert_eq!(
        tasks.len(),
        created.len(),
        "case {:?}: expected the seeded tasks, got {}",
        "the space that exists",
        tasks.len()
    );

    // A `nextToken` that is not one this service issued is refused for the TOKEN,
    // whatever space the request names: the token's form is judged before any space
    // is resolved, so the refusal discloses nothing about which spaces exist either.
    let case = "a made-up token in a space that resolves to nothing";
    let (status, answer) = list_tasks(
        &router,
        "as-0000000000000000",
        request(None, None, None, None, Some("not-a-token")),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 for a token this service never issued, got {status}: {answer}"
    );
    assert_eq!(
        message(&answer),
        INVALID_PAGINATION_TOKEN_MESSAGE,
        "case {case:?}: expected the token wording, got {:?}",
        message(&answer)
    );
}

/// RULE 3 for the value filters: each selects the tasks whose own value it names,
/// and a member the filter omits narrows nothing.
#[tokio::test]
async fn a_value_filter_narrows_the_listing_to_the_tasks_it_names() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-filters").await;
    seed_tasks(&router, &space).await;
    let all: Vec<String> = SEED.iter().map(|(title, _, _)| title.to_string()).collect();

    /// The titles of the seeded tasks whose `priority` is `level`.
    fn by_priority(level: &str) -> Vec<String> {
        SEED.iter()
            .filter(|(_, _, priority)| *priority == level)
            .map(|(title, _, _)| title.to_string())
            .collect()
    }

    /// The titles of the seeded tasks whose `taskType` is `kind`.
    fn by_type(kind: &str) -> Vec<String> {
        SEED.iter()
            .filter(|(_, task_type, _)| *task_type == kind)
            .map(|(title, _, _)| title.to_string())
            .collect()
    }

    let mut rows: Vec<(String, Value, Vec<String>)> = vec![
        ("no filter at all".to_string(), json!({}), all.clone()),
        (
            "the status every created task carries".to_string(),
            json!({"status": [STATUS_OF_A_CREATED_TASK]}),
            all.clone(),
        ),
        (
            "a status no task carries".to_string(),
            json!({"status": [STATUS_IN_PROGRESS]}),
            Vec::new(),
        ),
        (
            "another status no task carries".to_string(),
            json!({"status": [STATUS_COMPLETED]}),
            Vec::new(),
        ),
        (
            "a priority and the type of the tasks carrying it".to_string(),
            json!({"priority": ["MEDIUM"], "taskType": ["INVESTIGATION"]}),
            by_priority("MEDIUM"),
        ),
        (
            "a priority and a type no task pairs it with".to_string(),
            json!({"priority": ["MEDIUM"], "taskType": ["RELEASE_TESTING"]}),
            Vec::new(),
        ),
        (
            "a primary task nothing is linked to".to_string(),
            json!({"primaryTaskId": "task-0000000000000001"}),
            Vec::new(),
        ),
    ];
    // Every level of `Priority` and every value of `TaskType` the seed carries, so no
    // row is the one the listing was written against.
    for level in PRIORITIES_MOST_URGENT_FIRST {
        rows.push((
            format!("priority {level}"),
            json!({"priority": [level]}),
            by_priority(level),
        ));
    }
    for (_, kind, _) in SEED {
        rows.push((
            format!("taskType {kind}"),
            json!({"taskType": [kind]}),
            by_type(kind),
        ));
    }

    for (case, filter, expected) in rows {
        let (tasks, token) = page(
            &router,
            &space,
            request(Some(filter.clone()), None, None, None, None),
            &case,
        )
        .await;
        let reported: BTreeSet<String> = titles(&case, &tasks).into_iter().collect();
        let wanted: BTreeSet<String> = expected.iter().cloned().collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: filter {filter} selected {reported:?}, expected {wanted:?}"
        );
        assert!(
            token.is_none(),
            "case {case:?}: a nextToken was issued for a page holding every selected task: {token:?}"
        );
    }
}

/// RULE 3 for the instant bounds: `createdAfter` is closed and `createdBefore` is
/// open, so the window reported for a pair of bounds is `[after, before)`.
#[tokio::test]
async fn a_timestamp_window_is_closed_at_its_start_and_open_at_its_end() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-window").await;
    let created = seed_tasks(&router, &space).await;

    // The `createdAt` of the task the seed created at `index`, as the service
    // reported it: a bound taken from the listing itself rather than from a literal.
    let instant = |index: usize| -> String {
        member("window", &created[index], "createdAt").to_string()
    };
    // The titles the seed created from `index` on, in creation order.
    let from = |index: usize| -> Vec<String> {
        SEED[index..]
            .iter()
            .map(|(title, _, _)| title.to_string())
            .collect()
    };
    // The titles the seed created before `index`, in creation order.
    let upto = |index: usize| -> Vec<String> {
        SEED[..index]
            .iter()
            .map(|(title, _, _)| title.to_string())
            .collect()
    };

    let all = from(0);
    let last = SEED.len() - 1;
    let rows: Vec<(String, Value, Vec<String>)> = vec![
        (
            "createdAfter before every task".to_string(),
            json!({"createdAfter": "1970-01-01T00:00:00Z"}),
            all.clone(),
        ),
        (
            "createdAfter after every task".to_string(),
            json!({"createdAfter": "2999-12-31T23:59:59Z"}),
            Vec::new(),
        ),
        (
            "createdAfter at the first task's own instant".to_string(),
            json!({"createdAfter": instant(0)}),
            all.clone(),
        ),
        (
            "createdAfter at the last task's own instant".to_string(),
            json!({"createdAfter": instant(last)}),
            from(last),
        ),
        (
            "createdAfter at a middle task's own instant".to_string(),
            json!({"createdAfter": instant(3)}),
            from(3),
        ),
        (
            "createdBefore before every task".to_string(),
            json!({"createdBefore": "1970-01-01T00:00:00Z"}),
            Vec::new(),
        ),
        (
            "createdBefore after every task".to_string(),
            json!({"createdBefore": "2999-12-31T23:59:59Z"}),
            all.clone(),
        ),
        (
            "createdBefore at the first task's own instant".to_string(),
            json!({"createdBefore": instant(0)}),
            Vec::new(),
        ),
        (
            "createdBefore at a middle task's own instant".to_string(),
            json!({"createdBefore": instant(3)}),
            upto(3),
        ),
        (
            "both bounds around one task".to_string(),
            json!({"createdAfter": instant(2), "createdBefore": instant(3)}),
            vec![SEED[2].0.to_string()],
        ),
        (
            "both bounds around the middle of the listing".to_string(),
            json!({"createdAfter": instant(1), "createdBefore": instant(4)}),
            SEED[1..4]
                .iter()
                .map(|(title, _, _)| title.to_string())
                .collect(),
        ),
        (
            "a window that closes before it opens".to_string(),
            json!({"createdAfter": instant(4), "createdBefore": instant(1)}),
            Vec::new(),
        ),
        (
            "a bound crossed with a value filter".to_string(),
            json!({"createdAfter": instant(1), "taskType": ["INVESTIGATION"]}),
            vec![SEED[3].0.to_string()],
        ),
    ];

    for (case, filter, expected) in rows {
        let (tasks, _) = page(
            &router,
            &space,
            request(Some(filter.clone()), None, None, None, None),
            &case,
        )
        .await;
        let reported: BTreeSet<String> = titles(&case, &tasks).into_iter().collect();
        let wanted: BTreeSet<String> = expected.iter().cloned().collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: filter {filter} selected {reported:?}, expected {wanted:?}"
        );
    }
}

/// RULE 4: the field and the direction the request names order the listing, and the
/// order is total.
#[tokio::test]
async fn a_listing_is_ordered_by_the_field_and_direction_the_request_names() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-order").await;
    seed_tasks(&router, &space).await;

    let creation_order: Vec<String> = SEED.iter().map(|(title, _, _)| title.to_string()).collect();
    let mut newest_first = creation_order.clone();
    newest_first.reverse();
    // By priority, least urgent first, with the two tasks of one level in creation
    // order: the sort field first, then the creation instant, which is what makes the
    // order total.
    let mut by_priority: Vec<String> = creation_order.clone();
    by_priority.sort_by_key(|title| {
        let (_, _, priority) = SEED
            .iter()
            .find(|(seeded, _, _)| seeded == title)
            .expect("every title is seeded");
        let rank = PRIORITIES_MOST_URGENT_FIRST
            .iter()
            .position(|level| level == priority)
            .expect("every seeded priority is a modelled level");
        let created = SEED
            .iter()
            .position(|(seeded, _, _)| seeded == title)
            .expect("every title is seeded");
        // `PRIORITIES_MOST_URGENT_FIRST` is most urgent first, so its position
        // counts DOWN the urgency a sort by priority counts up.
        (PRIORITIES_MOST_URGENT_FIRST.len() - rank, created)
    });
    let mut by_priority_desc = by_priority.clone();
    by_priority_desc.reverse();

    // One ordering case: what it names `sortField` and `order`, and the titles the
    // listing must report, in order.
    struct Ordering<'a> {
        case: &'a str,
        sort_field: Option<&'a str>,
        order: Option<&'a str>,
        expected: &'a [String],
    }
    let rows = [
        Ordering {
            case: "neither member named",
            sort_field: None,
            order: None,
            expected: &newest_first,
        },
        Ordering {
            case: "order DESC alone",
            sort_field: None,
            order: Some("DESC"),
            expected: &newest_first,
        },
        Ordering {
            case: "order ASC alone",
            sort_field: None,
            order: Some("ASC"),
            expected: &creation_order,
        },
        Ordering {
            case: "sortField CREATED_AT alone",
            sort_field: Some("CREATED_AT"),
            order: None,
            expected: &newest_first,
        },
        Ordering {
            case: "sortField CREATED_AT ascending",
            sort_field: Some("CREATED_AT"),
            order: Some("ASC"),
            expected: &creation_order,
        },
        Ordering {
            case: "sortField PRIORITY ascending",
            sort_field: Some("PRIORITY"),
            order: Some("ASC"),
            expected: &by_priority,
        },
        Ordering {
            case: "sortField PRIORITY descending",
            sort_field: Some("PRIORITY"),
            order: Some("DESC"),
            expected: &by_priority_desc,
        },
    ];

    for row in rows {
        let case = row.case;
        let (tasks, _) = page(
            &router,
            &space,
            request(None, row.sort_field, row.order, None, None),
            case,
        )
        .await;
        assert_eq!(
            titles(case, &tasks),
            row.expected,
            "case {case:?}: the listing reported the wrong order"
        );
    }
}

/// RULE 5: `limit` bounds a page and the tokens walk the whole listing exactly once,
/// whatever the page size, the sort field and the direction.
#[tokio::test]
async fn walking_the_pages_reports_every_task_exactly_once_in_order() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-pages").await;
    seed_tasks(&router, &space).await;

    // Page sizes from one task per page, through sizes that divide and do not divide
    // the listing, to the published maximum — which is past every stored task.
    let sizes = [LIMIT_MIN, 2, 3, 4, SEED.len() as i64, LIMIT_MAX];
    let orderings: [(Option<&str>, Option<&str>); 4] = [
        (None, None),
        (None, Some("ASC")),
        (Some("PRIORITY"), Some("ASC")),
        (Some("PRIORITY"), Some("DESC")),
    ];
    for (sort_field, order) in orderings {
        // What the listing reports in one page is what its pages must add up to.
        let case = format!("whole listing {sort_field:?}/{order:?}");
        let (whole, token) = page(
            &router,
            &space,
            request(None, sort_field, order, Some(LIMIT_MAX), None),
            &case,
        )
        .await;
        assert!(
            token.is_none(),
            "case {case:?}: a nextToken was issued for a page holding every task: {token:?}"
        );
        for limit in sizes {
            let case = format!("limit {limit} {sort_field:?}/{order:?}");
            let walked =
                walk_pages(&router, &space, None, sort_field, order, limit, &case).await;
            assert_eq!(
                ids(&case, &walked),
                ids(&case, &whole),
                "case {case:?}: walking the pages did not report the listing exactly once"
            );
        }
    }

    // A filtered listing pages the same way: the token resumes the FILTERED order.
    let filter = json!({"taskType": ["INVESTIGATION"]});
    let case = "a filtered listing, one task per page";
    let walked = walk_pages(
        &router,
        &space,
        Some(filter.clone()),
        None,
        Some("ASC"),
        LIMIT_MIN,
        case,
    )
    .await;
    assert_eq!(
        titles(case, &walked),
        vec![SEED[0].0.to_string(), SEED[3].0.to_string()],
        "case {case:?}: the pages of a filtered listing reported the wrong tasks"
    );
}

/// RULE 5 for the refusal: a `nextToken` this service did not issue names no
/// position in the listing, so it is refused rather than read as a resume point —
/// and refusing it changes nothing.
#[tokio::test]
async fn a_listing_refuses_a_next_token_it_never_issued() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-tokens").await;
    let created = seed_tasks(&router, &space).await;
    let stored = ids("stored", &created);

    let (before, _) = page(
        &router,
        &space,
        request(None, None, Some("ASC"), None, None),
        "before",
    )
    .await;

    // The rows differ along HOW the value fails to be a token this service issued: no
    // version marker, a marker with no body, a marker with a body that is not
    // hexadecimal, hex of a cursor of the wrong form, hex of a cursor of the right
    // form naming no stored task, and hex of a cursor belonging to another listing of
    // this service.
    let rows: [(&str, String); 8] = [
        ("opaque text", "not-a-token".to_string()),
        ("a bare cursor", stored[0].clone()),
        ("marker with no body", "v1:".to_string()),
        ("marker with a non-hex body", "v1:zzzz".to_string()),
        (
            "hex of a cursor of the wrong width",
            format!("v1:{}", hex::encode("task-abc")),
        ),
        (
            "hex of a cursor naming no stored task",
            format!("v1:{}", hex::encode("task-00000000ffffffff")),
        ),
        (
            "hex of another listing's cursor",
            format!("v1:{}", hex::encode("chat-0000000000000001")),
        ),
        (
            "hex of an unrelated cursor",
            format!("v1:{}", hex::encode("00000000-0000-4000-8000-000000000000")),
        ),
    ];
    for (case, token) in rows {
        let (status, answer) = list_tasks(
            &router,
            &space,
            request(None, None, Some("ASC"), None, Some(&token)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for nextToken {token:?}, got {status}: {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {answer}"
        );
        assert_eq!(
            message(&answer),
            INVALID_PAGINATION_TOKEN_MESSAGE,
            "case {case:?}: the refusal reports {:?}, not the service's wording",
            message(&answer)
        );
        assert!(
            answer["fieldList"].is_null(),
            "case {case:?}: the refusal reports a constraint fieldList for a token that violates no modelled constraint: {}",
            answer["fieldList"]
        );
        assert!(
            !message(&answer).contains(token.as_str()),
            "case {case:?}: the refusal echoes the token back: {:?}",
            message(&answer)
        );
    }

    let (after, _) = page(
        &router,
        &space,
        request(None, None, Some("ASC"), None, None),
        "after",
    )
    .await;
    assert_eq!(
        ids("after", &after),
        ids("before", &before),
        "case {:?}: the refused tokens changed the listing",
        "after"
    );

    // A token this listing DID issue resumes it, so the arm above is a decoding of the
    // token and not a blanket refusal.
    let (first, token) = page(
        &router,
        &space,
        request(None, None, Some("ASC"), Some(LIMIT_MIN), None),
        "an issued token",
    )
    .await;
    let token = token.expect("case \"an issued token\": the first page issued no nextToken");
    let (second, _) = page(
        &router,
        &space,
        request(None, None, Some("ASC"), Some(LIMIT_MIN), Some(&token)),
        "an issued token",
    )
    .await;
    assert_eq!(
        ids("an issued token", &first),
        ids("before", &before)[..1].to_vec(),
        "case {:?}: the first page is not the head of the listing",
        "an issued token"
    );
    assert_eq!(
        ids("an issued token", &second),
        ids("before", &before)[1..2].to_vec(),
        "case {:?}: the issued token did not resume after the page it was issued for",
        "an issued token"
    );
}

/// RULE 6: the filter and sort combinations the request's documentation excludes are
/// refused, and every combination it admits is served.
#[tokio::test]
async fn a_filter_and_sort_combination_the_listing_does_not_serve_is_refused() {
    let router = new_router();
    let space = create_space(&router, "backlog-listing-restrictions").await;
    let created = seed_tasks(&router, &space).await;
    let instant = member("restrictions", &created[1], "createdAt").to_string();

    // Each refused row is one of the three restrictions, crossed with the values and
    // the directions it is stated over, so no row is a single recorded request. Each
    // carries the wording its own restriction is refused in, so a row pins WHICH
    // restriction fired rather than only that a refusal came back.
    let mut refused: Vec<(String, Value, &str)> = Vec::new();
    for level in PRIORITIES_MOST_URGENT_FIRST {
        refused.push((
            format!("priority {level} and a status, with no type"),
            request(
                Some(json!({"priority": [level], "status": [STATUS_OF_A_CREATED_TASK]})),
                None,
                None,
                None,
                None,
            ),
            PRIORITY_AND_STATUS_WITHOUT_TYPE_MESSAGE,
        ));
    }
    for order in [None, Some("ASC"), Some("DESC")] {
        refused.push((
            format!("sorting by priority with a createdAfter bound, order {order:?}"),
            request(
                Some(json!({"createdAfter": instant.clone()})),
                Some("PRIORITY"),
                order,
                None,
                None,
            ),
            SORT_BY_PRIORITY_WITH_TIMESTAMPS_MESSAGE,
        ));
        refused.push((
            format!("sorting by priority with a createdBefore bound, order {order:?}"),
            request(
                Some(json!({"createdBefore": instant.clone()})),
                Some("PRIORITY"),
                order,
                None,
                None,
            ),
            SORT_BY_PRIORITY_WITH_TIMESTAMPS_MESSAGE,
        ));
        refused.push((
            format!("sorting by priority with a priority filter alone, order {order:?}"),
            request(
                Some(json!({"priority": ["HIGH"]})),
                Some("PRIORITY"),
                order,
                None,
                None,
            ),
            SORT_BY_PRIORITY_WITH_FILTER_MESSAGE,
        ));
        refused.push((
            format!("sorting by priority with a status filter alone, order {order:?}"),
            request(
                Some(json!({"status": [STATUS_OF_A_CREATED_TASK]})),
                Some("PRIORITY"),
                order,
                None,
                None,
            ),
            SORT_BY_PRIORITY_WITH_FILTER_MESSAGE,
        ));
    }
    for (case, body, expected) in refused {
        let (status, answer) = list_tasks(&router, &space, body.clone()).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for {body}, got {status}: {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {answer}"
        );
        assert_eq!(
            message(&answer),
            expected,
            "case {case:?}: expected the wording of the restriction that was broken, got {:?}",
            message(&answer)
        );
    }

    // What the same documentation admits is served: a priority and a status TOGETHER
    // WITH a type, a priority sort over a type filter, and a creation-time bound with
    // any sort but priority.
    let served: Vec<(String, Value, usize)> = vec![
        (
            "priority, status and type together".to_string(),
            request(
                Some(json!({
                    "priority": ["MEDIUM"],
                    "status": [STATUS_OF_A_CREATED_TASK],
                    "taskType": ["INVESTIGATION"],
                })),
                None,
                None,
                None,
                None,
            ),
            2,
        ),
        (
            "sorting by priority over a type filter".to_string(),
            request(
                Some(json!({"priority": ["MEDIUM"], "taskType": ["INVESTIGATION"]})),
                Some("PRIORITY"),
                Some("DESC"),
                None,
                None,
            ),
            2,
        ),
        (
            "sorting by priority with no filter at all".to_string(),
            request(None, Some("PRIORITY"), Some("ASC"), None, None),
            SEED.len(),
        ),
        (
            "a creation-time bound sorted by createdAt".to_string(),
            request(
                Some(json!({"createdAfter": instant.clone()})),
                Some("CREATED_AT"),
                Some("ASC"),
                None,
                None,
            ),
            SEED.len() - 1,
        ),
        (
            "a creation-time bound with no sort field".to_string(),
            request(
                Some(json!({"createdBefore": instant.clone()})),
                None,
                None,
                None,
                None,
            ),
            1,
        ),
    ];
    for (case, body, expected) in served {
        let (tasks, _) = page(&router, &space, body, &case).await;
        assert_eq!(
            tasks.len(),
            expected,
            "case {case:?}: expected {expected} tasks, got {:?}",
            titles(&case, &tasks)
        );
    }
}
