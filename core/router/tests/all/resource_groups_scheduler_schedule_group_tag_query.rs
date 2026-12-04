// SPDX-License-Identifier: CC0-1.0

//! A Resource Groups tag query really selects the EventBridge Scheduler schedule
//! groups the account holds, asserted over the production service set
//! (`aws_emulator_router::build_router` on one engine, exactly as the binary
//! assembles it).
//!
//! The RULE pinned here: the resources a `TAG_FILTERS_1_0` query selects are the
//! TAGGED resources of the account in the query's Region, whichever service owns
//! them — so a schedule group carrying the tags a query filters on is selected by
//! `SearchResources` and is a member of a group created with that query, reported
//! under the ARN EventBridge Scheduler minted for it and the CloudFormation-style
//! type that ARN names (`AWS::Scheduler::ScheduleGroup`), while a schedule group
//! tagged with another value of the same key is not. `SearchResources` and
//! `ListGroupResources` both name the resource-tagging read among their required
//! permissions ("tag:GetResources"), which is that account-wide view.
//!
//! Three crates have to agree for this to hold — EventBridge Scheduler, which owns
//! the schedule group and its tags, the resource-tagging API, which projects the
//! account's tagged resources, and Resource Groups, which resolves a membership out
//! of that projection — so the suite lives here rather than in any of them.
//!
//! The rows differ along what the rule generalises over: how many values one tag key
//! names, a key named with no value at all, a value nothing carries, which types the
//! query admits (the schedule-group type, another service's type, the wildcard that
//! admits every type, no type element at all), and the case of a tag value. The same
//! table is asserted through `SearchResources` (the query a request carries) and
//! through `ListGroupResources` (the stored query of a group), since one resolution
//! serves both. Nothing waits on the wall clock: a deletion is polled until it
//! settles.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and so the Region the schedule
/// groups and the resource groups live in.
const REGION: &str = "us-west-2";

/// The URIs the model binds the Resource Groups operations this suite drives to
/// (`smithy_query(query="operation",operation="CreateGroup,ListGroupResources,SearchResources")`).
const CREATE_GROUP: &str = "/groups";
const LIST: &str = "/list-group-resources";
const SEARCH: &str = "/resources/search";

/// The CloudFormation-style type an EventBridge Scheduler schedule group's ARN
/// names, from the AWS CloudFormation resource and property types reference — the
/// vocabulary `ResourceIdentifier$ResourceType` is documented in
/// (`smithy_query(query="shape",shape="ResourceIdentifier")`) — beside another
/// service's type, for the row that admits a type no schedule group is.
const SCHEDULE_GROUP_TYPE: &str = "AWS::Scheduler::ScheduleGroup";
const QUEUE_TYPE: &str = "AWS::SQS::Queue";

/// The `ResourceTypeFilters` value that names no limit at all: it makes a query
/// "match resources of any resource type that also match the query"
/// (`smithy_query(query="doc",shape="ResourceQuery",member="Query")`).
const ALL_SUPPORTED: &str = "AWS::AllSupported";

/// The tag key the queries below filter on, and the two values the account's
/// schedule groups carry for it.
const TAG_KEY: &str = "app";
const ALPHA: &str = "alpha";
const BETA: &str = "beta";

/// How long a wait for a clock-owed deletion to settle may run before the suite
/// calls it a failure. The span EventBridge Scheduler owes a deletion is far
/// shorter; this is a safety net, generous enough that a loaded host cannot decide
/// the outcome, and nothing here is asserted about elapsed time.
const SETTLED_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition that is not satisfied yet.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The whole emulator over one engine, exactly as the binary assembles it, so which
/// service claims each call is decided by the production mount.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern: the `Authorization`
    // header below is what routes a request and tells a handler its Region.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` in [`REGION`].
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One `restJson1` request, as its status and parsed body.
async fn dispatch(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", "application/json")
        .body(match body {
            Some(body) => Bytes::from(body.to_string()),
            None => Bytes::new(),
        })
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge Scheduler call that must answer the modelled 200.
async fn scheduler_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Value {
    let (status, parsed) = dispatch(router, "scheduler", method, uri, body).await;
    assert_eq!(
        status, 200,
        "case {case}: expected HTTP 200 from {method} {uri}, got {status} with {parsed}"
    );
    parsed
}

/// One Resource Groups call over its restJson1 wire, as its status and parsed body.
async fn resource_groups(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    dispatch(router, "resource-groups", "POST", path, Some(body)).await
}

/// One Resource Groups call that must answer the modelled 200.
async fn resource_groups_ok(
    router: &MultiServiceRouter,
    case: &str,
    path: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = resource_groups(router, path, body).await;
    assert_eq!(
        status, 200,
        "case {case}: expected HTTP 200 from POST {path}, got {status} with {parsed}"
    );
    parsed
}

/// An ARN as one non-greedy `@httpLabel` segment: the delimiters of the ARN travel
/// percent-encoded, as a client's own serializer writes them.
fn label(arn: &str) -> String {
    arn.replace(':', "%3A").replace('/', "%2F")
}

/// A schedule group created through EventBridge Scheduler's own API
/// (`POST /schedule-groups/{Name}`) carrying `tags`, as the ARN that service minted
/// for it.
///
/// The create names the `ClientToken` that service requires of it, the way every SDK client
/// supplies that `@idempotencyToken` member.
async fn schedule_group(router: &MultiServiceRouter, name: &str, tags: &Value) -> String {
    let created = scheduler_ok(
        router,
        name,
        "POST",
        &format!("/schedule-groups/{name}"),
        Some(&json!({ "Tags": tags, "ClientToken": "rg-create-token" })),
    )
    .await;
    created["ScheduleGroupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name}: expected a ScheduleGroupArn, got {created}"))
        .to_string()
}

/// One tag pair in the `Tag` form EventBridge Scheduler models (`Key`/`Value`, both
/// required: `smithy_query(query="shape",shape="Tag")`).
fn tag(key: &str, value: &str) -> Value {
    json!([{ "Key": key, "Value": value }])
}

/// A `ResourceQuery` carrying `document` as its `Query`. The model carries the query
/// document as a JSON STRING inside the structure
/// (`smithy_query(query="shape",shape="ResourceQuery")`).
fn tag_query(document: &Value) -> Value {
    json!({ "Type": "TAG_FILTERS_1_0", "Query": document.to_string() })
}

/// The `(ARN, ResourceType)` pairs `SearchResources` reports for `document`, in the
/// order it reports them, asserting the call raised no `QueryErrors` (a tag query
/// runs over the account's resources with nothing left to report).
async fn searched(
    router: &MultiServiceRouter,
    case: &str,
    document: &Value,
) -> Vec<(String, Option<String>)> {
    let answered = resource_groups_ok(
        router,
        case,
        SEARCH,
        &json!({ "ResourceQuery": tag_query(document) }),
    )
    .await;
    assert_eq!(
        answered["QueryErrors"].as_array(),
        Some(&Vec::new()),
        "case {case}: expected a tag search to raise no QueryErrors, got {answered}"
    );
    identifiers(case, answered["ResourceIdentifiers"].clone())
}

/// The `(ARN, ResourceType)` pairs of a `ResourceIdentifier` list.
fn identifiers(case: &str, list: Value) -> Vec<(String, Option<String>)> {
    list.as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a ResourceIdentifier list, got {list}"))
        .iter()
        .map(|identifier| {
            (
                identifier["ResourceArn"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case}: expected a ResourceArn, got {identifier}")
                    })
                    .to_string(),
                identifier["ResourceType"].as_str().map(str::to_string),
            )
        })
        .collect()
}

/// The membership `ListGroupResources` reports for `group`, as `(ARN, ResourceType)`
/// pairs read off `Resources`.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> Vec<(String, Option<String>)> {
    let page = resource_groups_ok(router, case, LIST, &json!({ "Group": group })).await;
    let members: Vec<Value> = page["Resources"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected Resources, got {page}"))
        .iter()
        .map(|item| item["Identifier"].clone())
        .collect();
    identifiers(case, Value::Array(members))
}

/// The schedule-group row a selection must report for `arn`.
fn member(arn: &str) -> (String, Option<String>) {
    (arn.to_string(), Some(SCHEDULE_GROUP_TYPE.to_string()))
}

/// `rows` in ARN order, which is the order a selection reports them in.
fn sorted(rows: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    let mut sorted = rows;
    sorted.sort();
    sorted
}

/// The account every case runs over: three schedule groups of EventBridge
/// Scheduler's own, two of them tagged with different values of one key and the
/// third carrying no tag at all.
struct Account {
    router: MultiServiceRouter,
    /// The group tagged `app=alpha`.
    alpha: String,
    /// The group tagged `app=beta`.
    beta: String,
    /// The group that carries no tag, so nothing selects it.
    untagged: String,
}

impl Account {
    async fn new() -> Self {
        let router = router();
        let alpha = schedule_group(&router, "rg-sched-alpha", &tag(TAG_KEY, ALPHA)).await;
        let beta = schedule_group(&router, "rg-sched-beta", &tag(TAG_KEY, BETA)).await;
        let untagged = schedule_group(&router, "rg-sched-plain", &json!([])).await;
        Self {
            router,
            alpha,
            beta,
            untagged,
        }
    }
}

/// How many rows the query table holds.
const QUERY_ROWS: usize = 8;

/// The `Query` document of row `index`.
fn query_document(index: usize) -> Value {
    match index {
        // The documented shape of such a query: one type, one tag key, one value.
        0 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": [ALPHA] }]
        }),
        1 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": [BETA] }]
        }),
        // The values of one key widen.
        2 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": [ALPHA, BETA] }]
        }),
        // A filter naming a key with no value is satisfied by carrying the key.
        3 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY }]
        }),
        // A value nothing carries selects nothing, and tag values are
        // case-sensitive, so neither does another casing of one that is carried.
        4 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": ["gamma"] }]
        }),
        5 => json!({
            "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": ["ALPHA"] }]
        }),
        // A type limit that admits no schedule group selects none of them, and the
        // wildcard — like no type element at all — admits every type.
        6 => json!({
            "ResourceTypeFilters": [QUEUE_TYPE],
            "TagFilters": [{ "Key": TAG_KEY, "Values": [ALPHA] }]
        }),
        7 => json!({
            "ResourceTypeFilters": [ALL_SUPPORTED],
            "TagFilters": [{ "Key": TAG_KEY, "Values": [ALPHA] }]
        }),
        other => panic!("the query table has no row {other}"),
    }
}

/// The `(ARN, ResourceType)` rows row `index` must select, in the order a selection
/// reports them.
fn query_expectation(index: usize, account: &Account) -> Vec<(String, Option<String>)> {
    match index {
        0 | 7 => vec![member(&account.alpha)],
        1 => vec![member(&account.beta)],
        2 | 3 => sorted(vec![member(&account.alpha), member(&account.beta)]),
        4..=6 => Vec::new(),
        other => panic!("the query table has no row {other}"),
    }
}

/// A tag query selects the account's tagged schedule groups — through
/// `SearchResources`, which runs the query the request carries, and through
/// `ListGroupResources` on a group created with that same query, which runs the
/// stored one.
#[tokio::test]
async fn a_tag_query_selects_the_tagged_schedule_groups() {
    let account = Account::new().await;
    for row in 0..QUERY_ROWS {
        let document = query_document(row);
        let expected = query_expectation(row, &account);
        let case = format!("row {row} {document}");

        let found = searched(&account.router, &case, &document).await;
        assert_eq!(
            found, expected,
            "case {case}: expected SearchResources to select {expected:?}, got {found:?}"
        );

        let group = format!("sched-derived-{row}");
        resource_groups_ok(
            &account.router,
            &case,
            CREATE_GROUP,
            &json!({ "Name": &group, "ResourceQuery": tag_query(&document) }),
        )
        .await;
        let members = listed(&account.router, &case, &group).await;
        assert_eq!(
            members, expected,
            "case {case}: expected the group's membership {expected:?}, got {members:?}"
        );
        // The untagged group is in no selection: "GetResources does not return
        // untagged resources", and a group's membership is resolved out of that
        // same account-wide view.
        assert!(
            !members.iter().any(|(arn, _)| arn == &account.untagged),
            "case {case}: expected the untagged schedule group to be selected by \
             nothing, got {members:?}"
        );
    }
}

/// The membership is DERIVED, so it follows EventBridge Scheduler's own tags and
/// resources: untagging the schedule group there takes it out of the group,
/// re-tagging it puts it back, and deleting the group there takes it out once that
/// service's own clock-owed deletion has settled, with nothing to keep in step.
#[tokio::test]
async fn a_schedule_group_membership_follows_the_owning_service() {
    let account = Account::new().await;
    let document = json!({
        "ResourceTypeFilters": [SCHEDULE_GROUP_TYPE],
        "TagFilters": [{ "Key": TAG_KEY, "Values": [ALPHA] }]
    });
    resource_groups_ok(
        &account.router,
        "following",
        CREATE_GROUP,
        &json!({ "Name": "sched-following", "ResourceQuery": tag_query(&document) }),
    )
    .await;

    // The tag the group was created with: the schedule group is a member.
    let members = listed(&account.router, "tagged", "sched-following").await;
    assert_eq!(
        members,
        vec![member(&account.alpha)],
        "case tagged: expected the tagged schedule group to be the membership, got \
         {members:?}"
    );

    // `UntagResource` (`DELETE /tags/{ResourceArn}?TagKeys=…`) takes the key away,
    // and with it the membership.
    scheduler_ok(
        &account.router,
        "untagged",
        "DELETE",
        &format!("/tags/{}?TagKeys={TAG_KEY}", label(&account.alpha)),
        None,
    )
    .await;
    let members = listed(&account.router, "untagged", "sched-following").await;
    assert!(
        members.is_empty(),
        "case untagged: expected the untagged schedule group to leave the membership, \
         got {members:?}"
    );

    // `TagResource` (`POST /tags/{ResourceArn}`) writes it back, and so does the
    // membership.
    scheduler_ok(
        &account.router,
        "re-tagged",
        "POST",
        &format!("/tags/{}", label(&account.alpha)),
        Some(&json!({ "Tags": tag(TAG_KEY, ALPHA) })),
    )
    .await;
    let members = listed(&account.router, "re-tagged", "sched-following").await;
    assert_eq!(
        members,
        vec![member(&account.alpha)],
        "case re-tagged: expected the re-tagged schedule group to be the membership \
         again, got {members:?}"
    );

    // And deleting the schedule group there removes it from the membership once that
    // service's own deletion has settled — polled for the CONDITION, never for a
    // span.
    scheduler_ok(
        &account.router,
        "deleted",
        "DELETE",
        &format!("/schedule-groups/{}?clientToken=rg-delete-alpha", "rg-sched-alpha"),
        None,
    )
    .await;
    let deadline = Instant::now() + SETTLED_DEADLINE;
    loop {
        let members = listed(&account.router, "deleted", "sched-following").await;
        if members.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case deleted: expected the deleted schedule group to leave the \
             membership, got {members:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
