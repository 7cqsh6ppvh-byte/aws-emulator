// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE each of these Glue surfaces answers its refusal with:
//! the crawler schedule write, the two calls on a crawl, the tag read, the connection-type
//! registration and the data quality starts and listings that take a `DataSource`.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! RULE under test: a refusal's `Message` is the sentence the service words for THAT surface
//! and error class — its fixed text exactly, with only the request's and the store's own
//! values in its variable parts — so a surface never borrows another's sentence, a tag read
//! words a miss as the surface that owns the addressed resource type words it, and a surface
//! several operations share answers one and the same sentence from each of them.
//!
//! Each suite is a table whose rows differ along what the rule generalises over — the name's
//! value, length, case and character set, which operation of a shared surface asks, and which
//! kind of resource an ARN addresses. The expected strings are written out here as literals
//! rather than read from the service's own constants, so these suites pin the wording instead
//! of restating it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::resource_tagging::resource_arn;
use crate::wire::{call, emulator, error_code, error_message, ok, ACCOUNT_ID};

/// The IAM role the resources these suites create are created with. A role is
/// account-global, so one backs every resource here.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/AWSGlueServiceRole-wording";

/// A crawler this account DOES hold, so every miss below is answered beside a crawler that
/// does resolve.
const PRESENT_CRAWLER: &str = "wording-present-crawler";

/// Bounds of `NameString`, the shape every crawler-name member below targets: `length 1..255`
/// with a pattern that admits a space, a tab and non-ASCII letters (source:
/// `smithy_query(query="operation",operation="StopCrawler,UpdateCrawlerSchedule")`).
const NAME_MIN: usize = 1;
const NAME_MAX: usize = 255;

/// The names every crawler row below addresses: absent, and spanning the length bounds, the
/// characters the name shape admits, and how close the name is to one the store does hold.
fn absent_crawler_names() -> Vec<(String, String)> {
    vec![
        ("never created".to_string(), "absent-crawler".to_string()),
        (
            "the shortest name the model admits".to_string(),
            "x".repeat(NAME_MIN),
        ),
        (
            "the longest name the model admits".to_string(),
            "l".repeat(NAME_MAX),
        ),
        (
            "a name with a space".to_string(),
            "absent crawler".to_string(),
        ),
        (
            "a name with a tab".to_string(),
            "absent\tcrawler".to_string(),
        ),
        (
            "a non-ASCII name".to_string(),
            "crawler-ausgeführt-日本".to_string(),
        ),
        (
            "differs from a stored crawler only in case".to_string(),
            PRESENT_CRAWLER.to_uppercase(),
        ),
    ]
}

/// Create the crawler the store holds, scheduled, so the misses below are answered by a
/// populated store.
async fn given_present_crawler(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateCrawler",
        &json!({
            "Name": PRESENT_CRAWLER,
            "Role": ROLE_ARN,
            "DatabaseName": "analytics",
            "Targets": { "S3Targets": [{ "Path": "s3://crawler-bucket/data/" }] },
            "Schedule": "cron(15 12 * * ? *)",
        }),
    )
    .await;
}

/// Assert one refusal: 400, the expected error class, and the expected `Message` verbatim.
async fn assert_refusal(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
    expected_code: &str,
    expected_message: &str,
) {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        status, 400,
        "case {case}: expected {operation} to answer 400, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with(expected_code),
        "case {case}: expected {expected_code}, got {}",
        error_code(&body)
    );
    assert_eq!(
        error_message(&body),
        expected_message,
        "case {case}: expected Message {expected_message:?}, got {:?}",
        error_message(&body)
    );
}

// ---------------------------------------------------------------------------
// The crawler schedule WRITE
// ---------------------------------------------------------------------------

/// `UpdateCrawlerSchedule` for a `CrawlerName` no crawler in this account has states the
/// crawler's ACCOUNT-QUALIFIED identity: the account the crawler was looked for in, then the
/// requested name, between the fixed text of the sentence.
///
/// The rows span the name axis of [`absent_crawler_names`] and both shapes of the request —
/// one carrying a cron expression and one carrying none — because identity is settled before
/// the schedule is judged either way.
#[tokio::test]
async fn the_schedule_write_states_the_crawlers_account_qualified_identity() {
    let router = emulator();
    given_present_crawler(&router).await;

    for (case, name) in absent_crawler_names() {
        for (shape, schedule) in [
            ("with an expression", Some("cron(0 1 * * ? *)")),
            ("with none", None),
        ] {
            let mut request = json!({ "CrawlerName": &name });
            if let Some(schedule) = schedule {
                request["Schedule"] = json!(schedule);
            }
            assert_refusal(
                &router,
                &format!("{case} {shape}"),
                "UpdateCrawlerSchedule",
                &request,
                "EntityNotFoundException",
                &format!("Crawler {ACCOUNT_ID}:{name} not found."),
            )
            .await;

            // The refused write created nothing under that name.
            let (status, body) = call(&router, "GetCrawler", &json!({ "Name": &name })).await;
            assert_eq!(
                status, 400,
                "case {case} {shape}: a refused write must create no crawler, got {status} with \
                 {body}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The two calls on a CRAWL
// ---------------------------------------------------------------------------

/// `StartCrawler` and `StopCrawler` act on one and the same thing — whether a crawl of the
/// named crawler is under way — so they word a `Name` no crawler has with one and the same
/// sentence, which is neither the crawler-definition reads' nor the schedule write's.
///
/// The rows span the name axis of [`absent_crawler_names`] and both operations.
#[tokio::test]
async fn the_two_calls_on_a_crawl_word_an_absent_crawler_alike() {
    let router = emulator();
    given_present_crawler(&router).await;

    for (case, name) in absent_crawler_names() {
        for operation in ["StartCrawler", "StopCrawler"] {
            assert_refusal(
                &router,
                &format!("{case} / {operation}"),
                operation,
                &json!({ "Name": &name }),
                "EntityNotFoundException",
                &format!("Crawler with name {name} does not exist"),
            )
            .await;
        }

        // The crawler-definition read and the schedule write word the SAME absence their own
        // way, so neither sentence is the crawl calls'.
        assert_refusal(
            &router,
            &format!("{case} / GetCrawler"),
            "GetCrawler",
            &json!({ "Name": &name }),
            "EntityNotFoundException",
            &format!("Crawler entry with name {name} does not exist"),
        )
        .await;
        assert_refusal(
            &router,
            &format!("{case} / UpdateCrawlerSchedule"),
            "UpdateCrawlerSchedule",
            &json!({ "CrawlerName": &name }),
            "EntityNotFoundException",
            &format!("Crawler {ACCOUNT_ID}:{name} not found."),
        )
        .await;
    }
}

// ---------------------------------------------------------------------------
// The tag READ
// ---------------------------------------------------------------------------

/// The job a trigger's action names: a trigger's action has to name a job of the Region the
/// create is served in, so that job is registered before the trigger.
const TRIGGER_TARGET_JOB: &str = "wording-trigger-target-job";

/// Create the job every trigger row's action names.
async fn given_trigger_target_job(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateJob",
        &json!({
            "Name": TRIGGER_TARGET_JOB,
            "Role": ROLE_ARN,
            "Command": { "Name": "glueetl", "ScriptLocation": "s3://etl-scripts/etl.py" },
        }),
    )
    .await;
}

/// `GetTags` resolves its `ResourceArn` through the surface that OWNS the resource type the
/// ARN names, so its miss carries that surface's own sentence: a trigger ARN that names no
/// trigger this endpoint holds is worded as every trigger lookup words one, and not as the
/// generic absent-entity sentence the kinds with no sentence of their own keep.
///
/// The rows differ along WHY the trigger is absent — one nothing ever created, one a delete
/// removed, and one whose name differs from a stored trigger's only in case — and the trigger
/// rows are asserted beside a job ARN and a workflow ARN, two kinds whose own sentences
/// differ from the trigger's and from each other's.
#[tokio::test]
async fn a_tag_read_words_a_miss_as_the_surface_owning_the_kind_does() {
    let router = emulator();
    given_trigger_target_job(&router).await;

    // A trigger that IS there, so every miss below is answered beside one that resolves, and
    // one that was there and was deleted.
    for name in ["wording-present-trigger", "wording-deleted-trigger"] {
        ok(
            &router,
            "CreateTrigger",
            &json!({
                "Name": name,
                "Type": "ON_DEMAND",
                "Actions": [{ "JobName": TRIGGER_TARGET_JOB }],
                "Tags": { "owner": "wording" },
            }),
        )
        .await;
    }
    ok(
        &router,
        "DeleteTrigger",
        &json!({ "Name": "wording-deleted-trigger" }),
    )
    .await;

    for (case, name) in [
        ("a trigger nothing created", "wording-never-created-trigger"),
        ("a trigger a delete removed", "wording-deleted-trigger"),
        (
            "a name differing from a stored trigger only in case",
            "WORDING-PRESENT-TRIGGER",
        ),
    ] {
        assert_refusal(
            &router,
            case,
            "GetTags",
            &json!({ "ResourceArn": resource_arn("trigger", name) }),
            "EntityNotFoundException",
            "Trigger not found.",
        )
        .await;

        // The surface that owns the kind words that very miss the same way, which is where
        // the tag read's sentence comes from.
        assert_refusal(
            &router,
            case,
            "GetTrigger",
            &json!({ "Name": name }),
            "EntityNotFoundException",
            "Trigger not found.",
        )
        .await;
    }

    // Two other kinds, whose owning surfaces word the same absence differently: the tag read
    // renders each of them, so no one sentence is served for every kind.
    for (case, segment, expected) in [
        ("a job ARN", "job", "Job not found."),
        ("a workflow ARN", "workflow", "Entity not found"),
    ] {
        assert_refusal(
            &router,
            case,
            "GetTags",
            &json!({ "ResourceArn": resource_arn(segment, "wording-never-created") }),
            "EntityNotFoundException",
            expected,
        )
        .await;
    }

    // The trigger that is still there reads its tags back, so the refusals above are about
    // the absent triggers alone.
    let read = ok(
        &router,
        "GetTags",
        &json!({ "ResourceArn": resource_arn("trigger", "wording-present-trigger") }),
    )
    .await;
    assert_eq!(
        read["Tags"]["owner"].as_str(),
        Some("wording"),
        "the stored trigger must still report the tags its create carried, got {read}"
    );
}

// ---------------------------------------------------------------------------
// The connection-type REGISTRATION
// ---------------------------------------------------------------------------

/// The sentence `RegisterConnectionType` refuses a name it will not register a custom
/// connection type under with: fixed text stating the whole grammar such a name has — the
/// prefix, that it is in upper case throughout, and the characters it may be built from.
const INVALID_CONNECTION_TYPE: &str = "Invalid connection type. ConnectionType must start with \
                                       REST- prefix, be in all uppercase, and contain only \
                                       alphanumeric characters and hyphens.";

/// A registration body naming every `@required` member, under the name `connection_type`.
///
/// The property, authentication and REST sections are the smallest well-formed ones the
/// registration suite drives (`crate::connection_type_registration`), so what these rows
/// vary is the NAME alone.
fn registration_body(connection_type: &str) -> Value {
    json!({
        "ConnectionType": connection_type,
        "IntegrationType": "REST",
        "ConnectionProperties": {
            "Url": {
                "Name": "ENDPOINT",
                "Required": true,
                "PropertyType": "USER_INPUT",
                "DefaultValue": "https://api.example.test",
                "PropertyLocation": "PATH",
            },
        },
        "ConnectorAuthenticationConfiguration": {
            "AuthenticationTypes": ["BASIC"],
            "BasicAuthenticationProperties": {
                "Username": {
                    "Name": "Username",
                    "Required": true,
                    "PropertyType": "USER_INPUT",
                },
                "Password": {
                    "Name": "Password",
                    "Required": true,
                    "PropertyType": "SECRET",
                },
            },
        },
        "RestConfiguration": {
            "GlobalSourceConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1",
                "ResponseConfiguration": { "ResultPath": "$.records" },
            },
            "ValidationEndpointConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1/ping",
                "ResponseConfiguration": { "ResultPath": "$.status" },
            },
        },
    })
}

/// A `ConnectionType` the registration will not take is refused with the one sentence that
/// states the whole grammar of such a name, whichever part of that grammar the value broke,
/// and nothing is registered under it.
///
/// The rows differ along the spelling of the name: the prefix absent, in the wrong case, with
/// the wrong separator, as the bare word, offset by a space, and the name of a connector the
/// service itself ships.
#[tokio::test]
async fn a_name_the_registration_will_not_take_states_the_whole_grammar() {
    let router = emulator();

    for (case, name) in [
        ("no prefix", "MyConnector"),
        ("lowercase prefix", "rest-source"),
        ("mixed case prefix", "Rest-source"),
        ("underscore separator", "REST_source"),
        ("bare word", "REST"),
        ("leading space", " REST-source"),
        ("a shipped connector", "SALESFORCE"),
    ] {
        assert_refusal(
            &router,
            case,
            "RegisterConnectionType",
            &registration_body(name),
            "InvalidInputException",
            INVALID_CONNECTION_TYPE,
        )
        .await;
    }

    // A name the registration does take is registered, so the refusals above are about the
    // name alone.
    let registered = ok(
        &router,
        "RegisterConnectionType",
        &registration_body("REST-WORDING-SOURCE"),
    )
    .await;
    assert!(
        registered["ConnectionTypeArn"]
            .as_str()
            .is_some_and(|arn| arn.ends_with("connectionType/REST-WORDING-SOURCE")),
        "a name the registration takes must answer the registered type's ARN, got {registered}"
    );
}

// ---------------------------------------------------------------------------
// The data quality `DataSource`
// ---------------------------------------------------------------------------

/// The sentence every data quality surface that takes a `DataSource` refuses one addressing
/// neither kind of table with: fixed text naming the two members the model spells, under the
/// prefix the service groups this error class by.
const INVALID_DATA_SOURCE: &str =
    "Invalid DataSource: Must contain either GlueTable or DataQualityGlueTable";

/// A `DataSource` that addresses neither kind of Glue table is refused with one and the same
/// sentence by every surface that takes one — the two run STARTS and the run LISTINGS that
/// filter by a data source — because the sentence belongs to the error class and not to one
/// operation.
///
/// The rows differ along which operation takes the data source, where in the request it sits
/// (the start's own member, an additional data source of a start, a listing's filter), and
/// what the empty data source carries: nothing at all, or a member of neither table form.
#[tokio::test]
async fn a_data_source_naming_neither_table_is_refused_alike_everywhere() {
    let router = emulator();

    // Every shape of a `DataSource` that addresses no table: both members of `DataSource` are
    // optional, so a document carrying neither addresses nothing.
    for (shape, data_source) in [
        ("an empty data source", json!({})),
        (
            "a data source naming neither table form",
            json!({ "AdditionalOptions": { "sampleRatio": "1.0" } }),
        ),
    ] {
        for (case, operation, request) in [
            (
                "the recommendation run start",
                "StartDataQualityRuleRecommendationRun",
                json!({ "DataSource": data_source.clone(), "Role": ROLE_ARN }),
            ),
            (
                "the evaluation run start",
                "StartDataQualityRulesetEvaluationRun",
                json!({
                    "DataSource": data_source.clone(),
                    "Role": ROLE_ARN,
                    "RulesetNames": ["wording-ruleset"],
                }),
            ),
            (
                "the recommendation run listing's filter",
                "ListDataQualityRuleRecommendationRuns",
                json!({ "Filter": { "DataSource": data_source.clone() } }),
            ),
            (
                "the evaluation run listing's filter",
                "ListDataQualityRulesetEvaluationRuns",
                json!({ "Filter": { "DataSource": data_source.clone() } }),
            ),
            (
                "the result listing's filter",
                "ListDataQualityResults",
                json!({ "Filter": { "DataSource": data_source.clone() } }),
            ),
        ] {
            assert_refusal(
                &router,
                &format!("{case} with {shape}"),
                operation,
                &request,
                "InvalidInputException",
                INVALID_DATA_SOURCE,
            )
            .await;
        }
    }
}
