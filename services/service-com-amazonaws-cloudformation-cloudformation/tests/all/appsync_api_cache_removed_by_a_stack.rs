// SPDX-License-Identifier: CC0-1.0

//! What a stack's REMOVAL of an `AWS::AppSync::ApiCache` leaves behind in AWS AppSync, read back
//! over that service's own wire.
//!
//! RULE: CloudFormation's removal of a resource it created is complete only once the owning
//! service has nothing of that resource left to remove. AppSync words the absence of an API's
//! cache two ways — one asks a caller to RE-CREATE a cache a teardown took down and is answered
//! while that teardown is still AppSync's to carry out (`DeleteApiCache` still answers it rather
//! than refusing it), the other says the cache does not exist and is the state of an API that
//! holds none at all. So once a stack has taken an API's cache away, `GetApiCache` on that API
//! is refused 404 `NotFoundException` with the second sentence: the API is reported exactly as
//! one whose cache was never created.
//!
//! The rows differ along what the rule generalises over: HOW the removal is asked for (the
//! cache's own stack is deleted, the cache is dropped from the template of the stack that holds
//! it, the whole stack is deleted while a `DeletionPolicy` keeps the API that held the cache),
//! the language the template is written in, and what the cache was created with — both published
//! bounds of the documented TTL window, two instance types and both caching behaviours.
//!
//! No expected value is read out of the answer being checked: the cache's settings are the ones
//! the row's own template declares, and each refusal sentence is the one the OWNING service
//! words, read from that crate so this suite cannot drift from it. Everything goes over the wire
//! each service speaks through the one router `harness.rs` builds — the CloudFormation calls over
//! its awsQuery wire, the AppSync reads over that service's own `restJson1` wire.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_event_and_merged_api_resources::appsync;
use crate::harness::{call, create_stack, member, router, settled_stack, xml_text, REGION};

/// How long one poll waits before the next, and how many are made, for a wait on work a stack
/// still owes the owning service.
///
/// The transitions are owed on the services' own clocks, so each wait is for the STATE rather
/// than for a span, with a deadline generous enough for a loaded host running every suite of the
/// workspace beside this one.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// See [`POLL_INTERVAL`].
const POLLS: usize = 2_400;

/// The documented bounds of an API cache's TTL window: "Valid values are 1–3,600 seconds"
/// (`CreateApiCache$ttl`).
const TTL_MIN: i64 = 1;
const TTL_MAX: i64 = 3_600;

/// The sentence AppSync words the absence of a cache in for an API that holds none at all, which
/// is what a stack's removal of the cache must leave behind.
///
/// Read from the owning crate, so this suite states no copy of a sentence that service words.
fn absent_cache_sentence() -> String {
    service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state::cache_not_found_message(
        service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state::CacheCall::Get,
    )
}

/// The URI `GetApiCache` is bound to for one API — the only address AppSync publishes for a
/// cache, the API being all that identifies one.
fn api_caches_uri(api_id: &str) -> String {
    format!("/v1/apis/{api_id}/ApiCaches")
}

/// The cache a row declares, as `GetApiCache` must report it while the stack holds it.
struct Cache {
    ttl: i64,
    instance_type: &'static str,
    behavior: &'static str,
}

/// HOW the row asks CloudFormation to take the cache away.
#[derive(Debug, PartialEq, Eq)]
enum Removal {
    /// The cache is declared by a stack OF ITS OWN, on an API another stack created, and that
    /// cache's stack is deleted.
    ItsOwnStackIsDeleted,
    /// The cache is declared beside the API, and an UPDATE of that stack drops the declaration.
    DroppedByAnUpdate,
    /// The cache is declared beside the API, whose `DeletionPolicy` keeps it, and the whole
    /// stack is deleted — so the API outlives the cache it held.
    TheStackIsDeletedAndTheApiKept,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The stack that creates the API (and, for the rows that declare it there, the cache).
    stack: &'static str,
    /// The name the API is created under.
    api_name: &'static str,
    /// The stack the cache is declared by, for the row that gives it one of its own.
    cache_stack: &'static str,
    cache: Cache,
    removal: Removal,
    /// Whether the row's templates are written in YAML rather than JSON.
    yaml: bool,
}

/// The table: the class the rule covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cache in a stack of its own, at the TTL window's lower bound, deleted with \
                   that stack",
            stack: "appsync-cache-owner-api",
            api_name: "cache-owner-api",
            cache_stack: "appsync-cache-of-its-own",
            cache: Cache {
                ttl: TTL_MIN,
                instance_type: "SMALL",
                behavior: "FULL_REQUEST_CACHING",
            },
            removal: Removal::ItsOwnStackIsDeleted,
            yaml: false,
        },
        Row {
            case: "a cache at the TTL window's upper bound, dropped from the template of the \
                   stack that holds it",
            stack: "appsync-cache-dropped-by-an-update",
            api_name: "cache-dropped-api",
            cache_stack: "",
            cache: Cache {
                ttl: TTL_MAX,
                instance_type: "LARGE_2X",
                behavior: "PER_RESOLVER_CACHING",
            },
            removal: Removal::DroppedByAnUpdate,
            yaml: false,
        },
        Row {
            case: "a cache inside a YAML stack whose deletion keeps the API that held it",
            stack: "appsync-cache-with-a-kept-api",
            api_name: "cache-kept-api",
            cache_stack: "",
            cache: Cache {
                ttl: 300,
                instance_type: "MEDIUM",
                behavior: "FULL_REQUEST_CACHING",
            },
            removal: Removal::TheStackIsDeletedAndTheApiKept,
            yaml: true,
        },
    ]
}

/// The API declaration every row deploys, publishing the id AppSync minted for it.
fn api_template(row: &Row, kept: bool) -> String {
    if row.yaml {
        let retain = if kept {
            "\u{20}\u{20}\u{20}\u{20}DeletionPolicy: Retain\n"
        } else {
            ""
        };
        return format!(
            "Resources:\n\
             \u{20}\u{20}Api:\n\
             \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::GraphQLApi\n\
             {retain}\
             \u{20}\u{20}\u{20}\u{20}Properties:\n\
             \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Name: {}\n\
             \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}AuthenticationType: API_KEY\n\
             Outputs:\n\
             \u{20}\u{20}ApiIdOut:\n\
             \u{20}\u{20}\u{20}\u{20}Value: !GetAtt Api.ApiId\n",
            row.api_name
        );
    }
    let mut api = json!({
        "Type": "AWS::AppSync::GraphQLApi",
        "Properties": {"Name": row.api_name, "AuthenticationType": "API_KEY"},
    });
    if kept {
        api["DeletionPolicy"] = json!("Retain");
    }
    json!({
        "Resources": {"Api": api},
        "Outputs": {"ApiIdOut": {"Value": {"Fn::GetAtt": ["Api", "ApiId"]}}},
    })
    .to_string()
}

/// The same declaration with the row's cache beside it, on the API the stack itself creates.
fn api_and_cache_template(row: &Row, kept: bool) -> String {
    let Cache {
        ttl,
        instance_type,
        behavior,
    } = &row.cache;
    if row.yaml {
        let mut template = api_template(row, kept);
        let outputs = template
            .find("Outputs:")
            .expect("the API template publishes the id it minted");
        template.insert_str(
            outputs,
            &format!(
                "\u{20}\u{20}Cache:\n\
                 \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::ApiCache\n\
                 \u{20}\u{20}\u{20}\u{20}Properties:\n\
                 \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiId: !GetAtt Api.ApiId\n\
                 \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiCachingBehavior: {behavior}\n\
                 \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Ttl: {ttl}\n\
                 \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Type: {instance_type}\n"
            ),
        );
        return template;
    }
    let mut document: Value = serde_json::from_str(&api_template(row, kept))
        .expect("the API template is a JSON document");
    document["Resources"]["Cache"] = json!({
        "Type": "AWS::AppSync::ApiCache",
        "Properties": {
            "ApiId": {"Fn::GetAtt": ["Api", "ApiId"]},
            "ApiCachingBehavior": behavior,
            "Ttl": ttl,
            "Type": instance_type,
        },
    });
    document.to_string()
}

/// A stack declaring the row's cache ALONE, on the API id another stack published.
fn cache_only_template(row: &Row, api_id: &str) -> String {
    let Cache {
        ttl,
        instance_type,
        behavior,
    } = &row.cache;
    json!({
        "Resources": {
            "Cache": {
                "Type": "AWS::AppSync::ApiCache",
                "Properties": {
                    "ApiId": api_id,
                    "ApiCachingBehavior": behavior,
                    "Ttl": ttl,
                    "Type": instance_type,
                },
            },
        },
    })
    .to_string()
}

/// The `ApiIdOut` the settled stack published.
fn published_api_id(case: &str, described: &str) -> String {
    let settled = xml_text(described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled, "CREATE_COMPLETE",
        "case {case:?}: expected the API's stack to be created, got {described}"
    );
    let value = crate::harness::xml_texts(described, "OutputValue")
        .into_iter()
        .next();
    value.unwrap_or_else(|| {
        panic!("case {case:?}: expected the stack to publish the API's id, got {described}")
    })
}

/// The cache AppSync reports on `api_id`, asserted to be the one the row's template declared.
async fn assert_declared_cache(
    router: &MultiServiceRouter,
    api_id: &str,
    cache: &Cache,
    case: &str,
) {
    let (status, read) = appsync(router, &api_caches_uri(api_id)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetApiCache on the id the stack published \
         ({api_id:?}), got {status} with body {read}"
    );
    let reported = read.get("apiCache").cloned().unwrap_or(Value::Null);
    assert_eq!(
        reported.get("ttl").and_then(Value::as_i64),
        Some(cache.ttl),
        "case {case:?}: expected the declared TTL, got {reported}"
    );
    assert_eq!(
        reported.get("type").and_then(Value::as_str),
        Some(cache.instance_type),
        "case {case:?}: expected the declared instance type, got {reported}"
    );
    assert_eq!(
        reported.get("apiCachingBehavior").and_then(Value::as_str),
        Some(cache.behavior),
        "case {case:?}: expected the declared caching behaviour, got {reported}"
    );
}

/// Wait until AppSync reports `api_id` as an API that holds no cache at all, asking the stack
/// about itself in between: a reporting call is what advances work the stack still owes.
async fn assert_no_cache_left(
    router: &MultiServiceRouter,
    stack: &str,
    api_id: &str,
    case: &str,
) {
    let expected = absent_cache_sentence();
    let mut answered = 0;
    let mut last = Value::Null;
    for _ in 0..POLLS {
        let (status, read) = appsync(router, &api_caches_uri(api_id)).await;
        if status == 404 && read.get("message").and_then(Value::as_str) == Some(expected.as_str())
        {
            return;
        }
        answered = status;
        last = read;
        let _ = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: expected GetApiCache on {api_id:?} to be refused 404 with \
         {expected:?} once the stack had taken the cache away, got {answered} with body {last}"
    );
}

/// The API itself, asserted to be the one the refusal above was about: a cache reported absent on
/// an API AppSync no longer holds would be a refusal about the API instead.
async fn assert_api_is_still_held(router: &MultiServiceRouter, api_id: &str, case: &str) {
    let (status, read) = appsync(router, &format!("/v1/apis/{api_id}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the API {api_id:?} to outlive the cache's removal, got {status} \
         with body {read}"
    );
}

/// Every row: the stack's cache is the one AppSync reports, and once the stack has taken it away
/// AppSync reports the API as one that holds no cache at all.
#[tokio::test]
async fn a_stack_that_removes_an_api_cache_leaves_an_api_with_no_cache() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let kept = row.removal == Removal::TheStackIsDeletedAndTheApiKept;
        // The stack the API lives in — with the cache beside it for every row but the one that
        // gives the cache a stack of its own.
        let template = match row.removal {
            Removal::ItsOwnStackIsDeleted => api_template(&row, kept),
            _ => api_and_cache_template(&row, kept),
        };
        let (status, body) = create_stack(&router, row.stack, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let api_id = published_api_id(case, &described);

        // ...and the cache of the row that declares one in a stack of its own.
        if row.removal == Removal::ItsOwnStackIsDeleted {
            let template = cache_only_template(&row, &api_id);
            let (status, body) = create_stack(&router, row.cache_stack, &template, &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from CreateStack for the cache's own stack, got \
                 {status} with body {body}"
            );
            let described = settled_stack(case, &router, REGION, row.cache_stack).await;
            assert_eq!(
                xml_text(&described, "StackStatus").unwrap_or_default(),
                "CREATE_COMPLETE",
                "case {case:?}: expected the cache's own stack to be created, got {described}"
            );
        }

        assert_declared_cache(&router, &api_id, &row.cache, case).await;

        // ...and then the removal the row asks for.
        let (removing, removed_by) = match row.removal {
            Removal::ItsOwnStackIsDeleted => (
                row.cache_stack,
                call(
                    &router,
                    "DeleteStack",
                    &[member("StackName", row.cache_stack)],
                )
                .await,
            ),
            Removal::DroppedByAnUpdate => (
                row.stack,
                call(
                    &router,
                    "UpdateStack",
                    &[
                        member("StackName", row.stack),
                        member("TemplateBody", &api_template(&row, kept)),
                    ],
                )
                .await,
            ),
            Removal::TheStackIsDeletedAndTheApiKept => (
                row.stack,
                call(&router, "DeleteStack", &[member("StackName", row.stack)]).await,
            ),
        };
        let (status, body) = removed_by;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the call that removes the cache, got {status} \
             with body {body}"
        );

        assert_no_cache_left(&router, removing, &api_id, case).await;
        assert_api_is_still_held(&router, &api_id, case).await;
    }
}

/// The same sentence, on the API that never had a cache at all: what a stack's removal leaves
/// behind is this state, not a second wording of its own.
#[tokio::test]
async fn an_api_whose_stack_declares_no_cache_is_reported_the_same_way() {
    let case = "an API created by a stack that declares no cache";
    let router = router();
    let row = Row {
        case,
        stack: "appsync-api-with-no-cache",
        api_name: "no-cache-api",
        cache_stack: "",
        cache: Cache {
            ttl: TTL_MIN,
            instance_type: "SMALL",
            behavior: "FULL_REQUEST_CACHING",
        },
        removal: Removal::DroppedByAnUpdate,
        yaml: true,
    };
    let (status, body) = create_stack(&router, row.stack, &api_template(&row, false), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let described = settled_stack(case, &router, REGION, row.stack).await;
    let api_id = published_api_id(case, &described);

    let (status, read) = appsync(&router, &api_caches_uri(&api_id)).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected GetApiCache on an API with no cache to be refused 404, got \
         {status} with body {read}"
    );
    assert_eq!(
        read.get("message").and_then(Value::as_str),
        Some(absent_cache_sentence().as_str()),
        "case {case:?}: expected AppSync's own sentence for a cache that does not exist, got \
         {read}"
    );
}
