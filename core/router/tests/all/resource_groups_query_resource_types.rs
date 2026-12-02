// SPDX-License-Identifier: CC0-1.0

//! Which RESOURCE TYPES a Resource Groups resource query may name, end to end over
//! the production service set (`aws_emulator_router::build_router` on one engine,
//! exactly as the binary assembles it).
//!
//! The RULE pinned here: a resource query may only name resource types the service
//! supports, so a query whose `ResourceTypeFilters` names any type it does not is
//! refused `BadRequestException` (HTTP 400) with the fixed sentence `Query not
//! valid: One or more resource types are not valid: ` followed by the unsupported
//! entries OF THE REQUEST — each once, in the order the request lists them — by
//! every operation that takes a `ResourceQuery`, and nothing is stored, while a
//! query naming only supported types is stored and read back verbatim. A group
//! whose query named a type nothing can ever be would be a group that can never
//! hold anything, which is why the mistake belongs at the call that sent it.
//!
//! The types the service supports are the ones it RESOLVES resources of: the
//! CloudFormation-style names its ARN-to-type table carries (the vocabulary
//! `ResourceIdentifier$ResourceType` is documented in — "such as
//! `AWS::EC2::Instance`" — whose names come from the AWS CloudFormation resource and
//! property types reference), beside the `AWS::AllSupported` wildcard, which names
//! no type of its own. EventBridge Scheduler is the worked example either way: a
//! schedule GROUP is a resource this service resolves and a query may name it, while
//! the individual schedule type is not.
//!
//! The rows differ along what the rule generalises over: how many unsupported types
//! a document names and where they sit among supported ones, a type repeated, the
//! CASE of a supported type's name, a near-miss spelling of one, the element spelled
//! as a single string rather than as the documented array, and the query's own
//! `Type` (a tag query and a stack query, since the element "applies to all
//! `ResourceQuery` objects of either `Type`").

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The URIs the model binds the operations this suite drives to
/// (`smithy_query(query="operation",operation="CreateGroup,GetGroup,GetGroupQuery,UpdateGroupQuery,SearchResources,StartTagSyncTask")`).
const CREATE_GROUP: &str = "/groups";
const GET_GROUP: &str = "/get-group";
const GET_GROUP_QUERY: &str = "/get-group-query";
const UPDATE_GROUP_QUERY: &str = "/update-group-query";
const SEARCH: &str = "/resources/search";
const START_TAG_SYNC_TASK: &str = "/start-tag-sync-task";

/// The two values the modelled `QueryType` declares
/// (`smithy_query(query="shape",shape="QueryType")`).
const TAG_QUERY: &str = "TAG_FILTERS_1_0";
const STACK_QUERY: &str = "CLOUDFORMATION_STACK_1_0";

/// The fixed part of the message a query naming unsupported resource types is
/// refused with, before the type names that failed the validation.
const TYPES_NOT_VALID: &str = "Query not valid: One or more resource types are not valid: ";

/// The message every operation answers for an identifier that names no group.
const GROUP_NOT_FOUND: &str = "The specified group does not exist";

/// A role ARN shaped like the modelled `StartTagSyncTaskInput$RoleArn`
/// (`^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`).
const ROLE: &str = "arn:aws:iam::000000000000:role/ResourceGroupsTagSync";

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern: the `Authorization`
    // header below is what routes a request and tells a handler its Region.
    router.set_request_authentication(false);
    router
}

/// One Resource Groups call over its restJson1 wire, as its status and parsed body.
async fn call(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", format!("resource-groups.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/resource-groups/\
                 aws4_request, SignedHeaders=host, \
                 Signature=0000000000000000000000000000000000000000000000000000000000000000"
            ),
        )
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_string()))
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

/// One Resource Groups call that must answer the modelled 200.
async fn ok(router: &MultiServiceRouter, case: &str, path: &str, body: &Value) -> Value {
    let (status, parsed) = call(router, path, body).await;
    assert_eq!(
        status, 200,
        "case {case}: expected HTTP 200 from POST {path}, got {status} with {parsed}"
    );
    parsed
}

/// The error code (`__type`) a failure response carries.
fn error_code(body: &Value) -> &str {
    body.get("__type").and_then(Value::as_str).unwrap_or("<none>")
}

/// Assert a response is `BadRequestException` (400) carrying exactly `message`.
fn assert_bad_request(case: &str, status: u16, body: &Value, message: &str) {
    assert_eq!(
        (status, error_code(body)),
        (400, "BadRequestException"),
        "case {case}: expected 400 BadRequestException, got {status} {body}"
    );
    assert_eq!(
        body["Message"].as_str(),
        Some(message),
        "case {case}: expected the message {message:?}, got {body}"
    );
}

/// A `ResourceQuery` carrying `document` as its `Query`. The model carries the query
/// document as a JSON STRING inside the structure
/// (`smithy_query(query="shape",shape="ResourceQuery")`).
fn query(query_type: &str, document: &Value) -> Value {
    json!({ "Type": query_type, "Query": document.to_string() })
}

/// One row of the refusal table: the query it sends and the type names the refusal
/// must name, in order.
struct Refused {
    label: &'static str,
    query_type: &'static str,
    document: Value,
    unsupported: &'static [&'static str],
}

/// Documents whose `ResourceTypeFilters` names types this service supports none of.
///
/// The unsupported entries are a near-miss spelling, another casing of a supported
/// name, and a type of a service whose OTHER resource type this service does resolve
/// (an EventBridge Scheduler schedule, beside the schedule GROUP it supports) — the
/// three ways a client "mis-spells or guesses" a type.
fn refused_queries() -> Vec<Refused> {
    vec![
        Refused {
            label: "one unsupported type alone",
            query_type: TAG_QUERY,
            document: json!({
                "ResourceTypeFilters": ["AWS::Scheduler::Schedule"],
                "TagFilters": [{ "Key": "app", "Values": ["alpha"] }]
            }),
            unsupported: &["AWS::Scheduler::Schedule"],
        },
        Refused {
            label: "an unsupported type beside the supported type of the same service",
            query_type: TAG_QUERY,
            document: json!({
                "ResourceTypeFilters": ["AWS::Scheduler::ScheduleGroup", "AWS::Scheduler::Schedule"]
            }),
            unsupported: &["AWS::Scheduler::Schedule"],
        },
        Refused {
            label: "two unsupported types, reported in request order",
            query_type: TAG_QUERY,
            document: json!({
                "ResourceTypeFilters": ["AWS::Logs::LogStream", "AWS::Scheduler::Schedule"]
            }),
            unsupported: &["AWS::Logs::LogStream", "AWS::Scheduler::Schedule"],
        },
        Refused {
            label: "an unsupported type repeated, reported once",
            query_type: TAG_QUERY,
            document: json!({
                "ResourceTypeFilters": [
                    "AWS::SQS::Queues",
                    "AWS::S3::Bucket",
                    "AWS::SQS::Queues"
                ]
            }),
            unsupported: &["AWS::SQS::Queues"],
        },
        Refused {
            label: "a supported type spelled in another case",
            query_type: TAG_QUERY,
            document: json!({ "ResourceTypeFilters": ["AWS::S3::bucket"] }),
            unsupported: &["AWS::S3::bucket"],
        },
        Refused {
            label: "the element spelled as a single string naming an unsupported type",
            query_type: TAG_QUERY,
            document: json!({ "ResourceTypeFilters": "AWS::Scheduler::Schedule" }),
            unsupported: &["AWS::Scheduler::Schedule"],
        },
        Refused {
            label: "a stack query limited to an unsupported type",
            query_type: STACK_QUERY,
            document: json!({
                "StackIdentifier": "demo-stack",
                "ResourceTypeFilters": ["AWS::Scheduler::Schedule"]
            }),
            unsupported: &["AWS::Scheduler::Schedule"],
        },
    ]
}

/// Documents whose `ResourceTypeFilters` names only supported types: the other side
/// of the same rule.
///
/// The rows name the schedule-group type the issue's own example admits, a type of
/// another service entirely, two types at once, the `AWS::AllSupported` wildcard, no
/// type element at all, and the single-string spelling of the element.
fn served_queries() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "the schedule-group type",
            TAG_QUERY,
            json!({
                "ResourceTypeFilters": ["AWS::Scheduler::ScheduleGroup"],
                "TagFilters": [{ "Key": "app", "Values": ["alpha"] }]
            }),
        ),
        (
            "a state-machine type the example does not name",
            TAG_QUERY,
            json!({ "ResourceTypeFilters": ["AWS::StepFunctions::StateMachine"] }),
        ),
        (
            "two supported types at once",
            TAG_QUERY,
            json!({ "ResourceTypeFilters": ["AWS::SQS::Queue", "AWS::S3::Bucket"] }),
        ),
        (
            "the wildcard beside a supported type",
            TAG_QUERY,
            json!({ "ResourceTypeFilters": ["AWS::AllSupported", "AWS::EC2::Instance"] }),
        ),
        (
            "no type element at all",
            TAG_QUERY,
            json!({ "TagFilters": [{ "Key": "app" }] }),
        ),
        (
            "the element spelled as a single supported type",
            TAG_QUERY,
            json!({ "ResourceTypeFilters": "AWS::Logs::LogGroup" }),
        ),
        (
            "a stack query limited to a supported type",
            STACK_QUERY,
            json!({
                "StackIdentifier": "demo-stack",
                "ResourceTypeFilters": ["AWS::Scheduler::ScheduleGroup"]
            }),
        ),
    ]
}

/// A query naming an unsupported resource type is refused by EVERY operation that
/// takes a `ResourceQuery`, with the fixed sentence followed by the request's own
/// unsupported entries — and the create that was refused stored nothing, so a
/// following read answers 404.
#[tokio::test]
async fn an_unsupported_resource_type_is_refused_everywhere_and_stores_nothing() {
    let router = router();
    // The group an update and a task are applied to: it keeps the query it was
    // created with through every refusal below.
    let kept = query(
        TAG_QUERY,
        &json!({ "TagFilters": [{ "Key": "app", "Values": ["alpha"] }] }),
    );
    ok(
        &router,
        "the kept group",
        CREATE_GROUP,
        &json!({ "Name": "queried", "ResourceQuery": kept }),
    )
    .await;
    let stored = ok(
        &router,
        "the kept query",
        GET_GROUP_QUERY,
        &json!({ "Group": "queried" }),
    )
    .await;

    for (index, row) in refused_queries().into_iter().enumerate() {
        let name = format!("refused-{index}");
        let sent = query(row.query_type, &row.document);
        let expected = format!("{TYPES_NOT_VALID}{}", row.unsupported.join(", "));
        let calls = [
            (
                "CreateGroup",
                CREATE_GROUP,
                json!({ "Name": &name, "ResourceQuery": sent }),
            ),
            (
                "UpdateGroupQuery",
                UPDATE_GROUP_QUERY,
                json!({ "Group": "queried", "ResourceQuery": sent }),
            ),
            ("SearchResources", SEARCH, json!({ "ResourceQuery": sent })),
            (
                "StartTagSyncTask",
                START_TAG_SYNC_TASK,
                json!({ "Group": "queried", "RoleArn": ROLE, "ResourceQuery": sent }),
            ),
        ];
        for (operation, path, body) in calls {
            let case = format!("{operation} with {}", row.label);
            let (status, answered) = call(&router, path, &body).await;
            assert_bad_request(&case, status, &answered, &expected);
        }
        // The refused create stored nothing: the group it would have created does
        // not exist.
        let (status, read) = call(&router, GET_GROUP, &json!({ "Group": &name })).await;
        assert_eq!(
            (status, error_code(&read), read["Message"].as_str()),
            (404, "NotFoundException", Some(GROUP_NOT_FOUND)),
            "case {}: expected the refused create to have stored no group, got {status} \
             {read}",
            row.label
        );
    }
    // The refused updates left the stored query exactly as it was.
    assert_eq!(
        ok(
            &router,
            "the kept query after the refusals",
            GET_GROUP_QUERY,
            &json!({ "Group": "queried" })
        )
        .await,
        stored,
        "expected the refusals to leave the stored query alone"
    );
}

/// A query naming only supported types is stored and read back verbatim, and served
/// by the other takers of a query, so the refusals above are about the type names and
/// not about the operation.
#[tokio::test]
async fn a_query_naming_supported_types_is_stored_and_read_back() {
    let router = router();
    for (index, (label, query_type, document)) in served_queries().into_iter().enumerate() {
        let name = format!("served-{index}");
        let sent = query(query_type, &document);
        let created = ok(
            &router,
            label,
            CREATE_GROUP,
            &json!({ "Name": &name, "ResourceQuery": sent }),
        )
        .await;
        assert_eq!(
            created["ResourceQuery"], sent,
            "case {label}: expected the create to report the query it stored, got {created}"
        );
        // Read back through an implemented reader: the round trip is what proves the
        // document was stored rather than echoed.
        let read = ok(&router, label, GET_GROUP_QUERY, &json!({ "Group": &name })).await;
        assert_eq!(
            read["GroupQuery"]["ResourceQuery"], sent,
            "case {label}: expected GetGroupQuery to report the stored query, got {read}"
        );
        // And accepted by a search and a tag-sync task, the other takers of a query.
        let searched = ok(&router, label, SEARCH, &json!({ "ResourceQuery": sent })).await;
        assert!(
            searched["ResourceIdentifiers"].is_array(),
            "case {label}: expected the search to be answered, got {searched}"
        );
        let started = ok(
            &router,
            label,
            START_TAG_SYNC_TASK,
            &json!({ "Group": &name, "RoleArn": ROLE, "ResourceQuery": sent }),
        )
        .await;
        assert!(
            started["TaskArn"].is_string(),
            "case {label}: expected the task to be started, got {started}"
        );
    }
}
