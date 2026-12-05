// SPDX-License-Identifier: CC0-1.0

//! What an AppSync operation does with the value it is ADDRESSED by, end to end over HTTP:
//! an identifier bound to the URI, an ARN bound to the tag route, a page size bound to the
//! query string, and a query value that cannot be read at all.
//!
//! Four rules are asserted here, each over a TABLE spanning the class it generalises over
//! rather than the one request that exposed the defect:
//!
//! 1. a member that only ADDRESSES an existing resource is a LOOKUP KEY: the modelled
//!    identifier form (`ResourceName`'s `@length` 1..65536 and `@pattern`
//!    `^[_A-Za-z][_0-9A-Za-z]*$`, `smithy_query(query="shape", shape="ResourceName")`) is
//!    not enforced in front of the lookup, so a value outside it resolves to no resource and
//!    is answered with the operation's modelled `NotFoundException` (404) carrying that
//!    lookup's own sentence — never a 400 constraint report under a `ValidationException`
//!    the appsync model binds to no operation. The rows span the character class broken and
//!    where it sits, and every read/delete operation addressed by such a label;
//! 2. WHICH absence a resolver lookup reports follows the API's own type system: the type is
//!    the outer lookup of `/v1/apis/{apiId}/types/{typeName}/resolvers/{fieldName}`, so a
//!    type the API's installed schema does not declare is reported as the missing TYPE
//!    whatever that name's characters are, while a declared type leaves the resolver's own
//!    absence as the answer — and so does an API with no type system at all, which can say
//!    nothing about whether a name is a type of it;
//! 3. the resource an operation's label addresses is resolved BEFORE a query member is
//!    weighed: `GetDataSourceIntrospection` answers the absent introspection for an
//!    `introspectionId` it holds no record for whatever the `maxResults` beside it is, and
//!    weighs that page size only once the record is in hand (`MaxResults`'s `@range` 0..25,
//!    `smithy_query(query="shape", shape="MaxResults")`);
//! 4. a query value that cannot become the modelled type of its member leaves the request
//!    unreadable — it never becomes an operation's input — so it is answered with
//!    `BadRequestException` (400) and this service's fixed could-not-parse sentence, with
//!    nothing of the submitted value in it and no unmodelled error shape;
//! 5. the tagging surface reads its `resourceArn` as an ADDRESS: an ARN of the form this
//!    service publishes for a taggable resource is resolved whatever its WIDTH (the member's
//!    `@length` 70..75 and the 26 characters its expression fixes the api id at are not read
//!    server-side), so one naming no resource is the absent resource, while a value of no
//!    such form at all stays a bad request.
//!
//! Every assertion goes through the router the production emulator mounts, so these exercise
//! routing, the `@httpLabel` and `@httpQuery` bindings, restJson1 (de)serialization, the
//! boundary validator, the handlers and the shared engine together. The harness (`router`,
//! `call`, `create_api`, the label encoder, the schema-creation poll and the tag-route
//! calls) is the sibling suites' own, reused rather than copied.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_key_version_and_tagging_refusals::tagging_calls;
use crate::error_contract::{call, create_api, router, Answer};
use crate::resource_tags::{encode_label, ACCOUNT};
use crate::schema_creation::{await_creation, start_creation};

/// The status and error shape every lookup below answers an absent resource with
/// (`smithy_query(query="operation", operation="DeleteDataSource")` — `NotFoundException`,
/// `httpError` 404).
const NOT_FOUND: (u16, &str) = (404, "NotFoundException");

/// The status and error shape every refusal below carries: the one client error these
/// operations model (`BadRequestException`, `httpError` 400).
const BAD_REQUEST: (u16, &str) = (400, "BadRequestException");

/// The error code the framework names a constraint refusal with — a shape the appsync model
/// binds to no operation, so no answer below may carry it.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// AppSync's fixed text for a field that carries no resolver. Written out here rather than
/// read off the service's own constant, so a change of wording is caught rather than
/// followed.
const NO_RESOLVER: &str = "No resolver found.";

/// AppSync's fixed text for a `typeName` the API holds no type under.
const TYPE_NOT_FOUND: &str = "Type not found.";

/// AppSync's fixed text for an `introspectionId` no introspection was created for.
const NO_INTROSPECTION: &str = "No introspection was found that matches the supplied ID.";

/// AppSync's fixed text for a request it could not read into an operation's input.
const UNREADABLE_REQUEST: &str = "Request can't be parsed";

/// AppSync's fixed text for a `resourceArn` that names no resource this account holds.
const RESOURCE_NOT_FOUND: &str = "Resource was not found";

/// AppSync's fixed text for a value that is no resource ARN of this service at all.
const INVALID_RESOURCE_ARN: &str = "Invalid input resource arn";

/// The Region every call of this suite is addressed to, which is the Region a tagging ARN
/// has to name — the one the shared harness signs for
/// (`crate::error_contract`), written out here because a refusal states it.
const REGION: &str = "eu-west-1";

/// The data source every API here is seeded with, whose name is INSIDE the declared form.
const SEEDED_DATA_SOURCE: &str = "orders";

/// The type the schema below declares, and the one field it declares on it.
const DECLARED_TYPE: &str = "Query";
const DECLARED_FIELD: &str = "greeting";

/// A type name the schema below does NOT declare, inside the identifier form.
const UNDECLARED_TYPE: &str = "Mutation";

/// `MaxResults`'s modelled bounds. Source: `smithy_query(query="shape",
/// shape="MaxResults")` — `@range` min 0, max 25.
const MAX_RESULTS_MIN: i64 = 0;
const MAX_RESULTS_MAX: i64 = 25;

/// The sentence this service states a page size outside those bounds in, written out here
/// rather than read off the service's own constant.
fn page_size_sentence() -> String {
    format!(
        "maxResults must be greater than {MAX_RESULTS_MIN} and less than or equal to \
         {MAX_RESULTS_MAX}."
    )
}

/// Values OUTSIDE the form `ResourceName` declares: each class of character the expression
/// does not admit, at each position it can sit. Every one of them can travel as a
/// percent-encoded path label, which is how it reaches a handler at all.
fn malformed_identifiers() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a leading digit", "1orders"),
        ("a hyphen inside the name", "bad-name"),
        ("a dot", "orders.table"),
        ("a space", "order table"),
        ("a colon at the end", "orders:"),
        ("a non-ASCII letter", "cliënts"),
        ("an emoji", "orders🎉"),
        ("a slash, which is also a path separator", "orders/table"),
    ]
}

/// Create one data source named `name` under `api_id`.
async fn create_data_source(router: &MultiServiceRouter, api_id: &str, name: &str) {
    let created = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": name, "type": "NONE"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case seed the data source {name:?}: expected 200, got {created:?}"
    );
}

/// The SDL the APIs that carry a type system here are created with: one type, one field.
fn schema_document() -> String {
    format!("type {DECLARED_TYPE} {{ {DECLARED_FIELD}: String }}")
}

/// Create one API holding an installed schema, and report its id.
async fn api_with_a_type_system(router: &MultiServiceRouter, name: &str) -> String {
    let api_id = create_api(router, name).await;
    let started = start_creation(router, &api_id, schema_document().as_bytes()).await;
    assert_eq!(
        started.status, 200,
        "case {name}: expected StartSchemaCreation 200, got {started:?}"
    );
    await_creation(router, &api_id, name).await;
    api_id
}

/// Assert `answer` is the modelled not-found carrying `expected`, and that nothing of the
/// framework's constraint report reached it.
fn assert_not_found(case: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        (
            answer.status,
            answer.error_type.as_str(),
            answer.message.as_str()
        ),
        (NOT_FOUND.0, NOT_FOUND.1, expected),
        "case {case}: expected {} {} {expected:?}, got {answer:?}",
        NOT_FOUND.0,
        NOT_FOUND.1
    );
    assert!(
        !answer.message.contains("validation error") && !answer.message.contains("constraint"),
        "case {case}: expected no constraint report, got {answer:?}"
    );
    assert_ne!(
        answer.error_type, VALIDATION_EXCEPTION,
        "case {case}: expected a code this operation models, got {answer:?}"
    );
}

/// RULE 1: a label that only ADDRESSES a resource is resolved rather than refused for its
/// characters, on every read and delete addressed by one.
#[tokio::test]
async fn a_lookup_label_outside_the_identifier_form_reports_the_resource_absent() {
    let router = router();
    let api_id = create_api(&router, "Api_addressed_identifiers").await;
    create_data_source(&router, &api_id, SEEDED_DATA_SOURCE).await;

    for (class, value) in malformed_identifiers() {
        let label = encode_label(value);
        // (operation, method, path, the sentence that lookup states)
        //
        // This API holds no type system, so the resolver rows report the resolver's own
        // absence whatever the type they name; WHICH absence a type system makes reportable
        // is rule 2's own table.
        let rows: Vec<(&str, &str, String, String)> = vec![
            (
                "DeleteDataSource",
                "DELETE",
                format!("/v1/apis/{api_id}/datasources/{label}"),
                format!("Data source {value} not found"),
            ),
            (
                "GetDataSource",
                "GET",
                format!("/v1/apis/{api_id}/datasources/{label}"),
                format!("Data source {value} not found"),
            ),
            (
                "DeleteResolver addressed by its type",
                "DELETE",
                format!("/v1/apis/{api_id}/types/{label}/resolvers/{DECLARED_FIELD}"),
                NO_RESOLVER.to_string(),
            ),
            (
                "DeleteResolver addressed by its field",
                "DELETE",
                format!("/v1/apis/{api_id}/types/{DECLARED_TYPE}/resolvers/{label}"),
                NO_RESOLVER.to_string(),
            ),
            (
                "GetResolver addressed by its type",
                "GET",
                format!("/v1/apis/{api_id}/types/{label}/resolvers/{DECLARED_FIELD}"),
                NO_RESOLVER.to_string(),
            ),
            (
                "GetResolver addressed by its field",
                "GET",
                format!("/v1/apis/{api_id}/types/{DECLARED_TYPE}/resolvers/{label}"),
                NO_RESOLVER.to_string(),
            ),
            (
                "DeleteType",
                "DELETE",
                format!("/v1/apis/{api_id}/types/{label}"),
                TYPE_NOT_FOUND.to_string(),
            ),
            (
                "GetType",
                "GET",
                format!("/v1/apis/{api_id}/types/{label}?format=SDL"),
                TYPE_NOT_FOUND.to_string(),
            ),
        ];

        for (operation, method, path, expected) in rows {
            let answer = call(&router, method, &path, None).await;
            assert_not_found(&format!("{operation} with {class}"), &answer, &expected);
            assert!(
                !answer.message.contains("^[_A-Za-z]"),
                "case {operation} with {class}: expected no modelled expression recited, got \
                 {answer:?}"
            );
        }
    }

    // The resource whose name IS inside the form is still served, so the answers above are
    // about the value naming nothing rather than about the route.
    let served = call(
        &router,
        "GET",
        &format!("/v1/apis/{api_id}/datasources/{SEEDED_DATA_SOURCE}"),
        None,
    )
    .await;
    assert_eq!(
        (served.status, served.body["dataSource"]["name"].clone()),
        (200, json!(SEEDED_DATA_SOURCE)),
        "case the seeded data source: expected it still served, got {served:?}"
    );
}

/// RULE 2: which absence a resolver lookup reports follows the API's own type system.
#[tokio::test]
async fn which_absence_a_resolver_lookup_reports_follows_the_apis_type_system() {
    let router = router();
    let with_schema = api_with_a_type_system(&router, "Api_resolver_absence_schema").await;
    create_data_source(&router, &with_schema, SEEDED_DATA_SOURCE).await;
    let without_schema = create_api(&router, "Api_resolver_absence_bare").await;
    create_data_source(&router, &without_schema, SEEDED_DATA_SOURCE).await;

    // (case, api, typeName, whether the name is inside the identifier form, the sentence
    // the pair's absence takes)
    let rows: Vec<(&str, &str, String, bool, &str)> = vec![
        (
            "a type the installed schema declares, carrying no resolver",
            with_schema.as_str(),
            DECLARED_TYPE.to_string(),
            true,
            NO_RESOLVER,
        ),
        (
            "a type the installed schema does not declare",
            with_schema.as_str(),
            UNDECLARED_TYPE.to_string(),
            true,
            TYPE_NOT_FOUND,
        ),
        (
            "a type name outside the identifier form the model declares",
            with_schema.as_str(),
            "1Query".to_string(),
            false,
            TYPE_NOT_FOUND,
        ),
        (
            "an API with no type system at all",
            without_schema.as_str(),
            DECLARED_TYPE.to_string(),
            true,
            NO_RESOLVER,
        ),
        (
            "an undeclared type on an API with no type system at all",
            without_schema.as_str(),
            UNDECLARED_TYPE.to_string(),
            true,
            NO_RESOLVER,
        ),
        (
            "a type name outside the identifier form on an API with no type system",
            without_schema.as_str(),
            "1Query".to_string(),
            false,
            NO_RESOLVER,
        ),
    ];

    for (case, api, type_name, inside_the_form, expected) in rows {
        let label = encode_label(&type_name);
        let path = format!("/v1/apis/{api}/types/{label}/resolvers/{DECLARED_FIELD}");
        for (operation, method, body) in [
            ("DeleteResolver", "DELETE", None),
            ("GetResolver", "GET", None),
            (
                "UpdateResolver",
                "POST",
                Some(json!({
                    "dataSourceName": SEEDED_DATA_SOURCE,
                    "requestMappingTemplate": "{}",
                    "responseMappingTemplate": "$util.toJson($ctx.result)",
                })),
            ),
        ] {
            // The UPDATE is addressed by the same pair and reports the same absence, but it
            // is a write: its labels keep the boundary's reading of the identifier form (see
            // `crate::data_source_name_form` for the update path that states that form in
            // the service's own words), so only the rows inside the form reach its lookup.
            if operation == "UpdateResolver" && !inside_the_form {
                continue;
            }
            let answer = call(&router, method, &path, body).await;
            assert_not_found(&format!("{operation} on {case}"), &answer, expected);
        }
    }

    // A resolver that IS attached is served through the same route, so the answers above
    // are about the pair addressing nothing.
    let attached = call(
        &router,
        "POST",
        &format!("/v1/apis/{with_schema}/types/{DECLARED_TYPE}/resolvers"),
        Some(json!({
            "typeName": DECLARED_TYPE,
            "fieldName": DECLARED_FIELD,
            "dataSourceName": SEEDED_DATA_SOURCE,
            "requestMappingTemplate": "{}",
            "responseMappingTemplate": "$util.toJson($ctx.result)",
        })),
    )
    .await;
    assert_eq!(
        attached.status, 200,
        "case attach a resolver to the declared field: expected 200, got {attached:?}"
    );
    let read = call(
        &router,
        "GET",
        &format!("/v1/apis/{with_schema}/types/{DECLARED_TYPE}/resolvers/{DECLARED_FIELD}"),
        None,
    )
    .await;
    assert_eq!(
        (read.status, read.body["resolver"]["fieldName"].clone()),
        (200, json!(DECLARED_FIELD)),
        "case the attached resolver: expected it served, got {read:?}"
    );
}

/// The path `GetDataSourceIntrospection` and `StartDataSourceIntrospection` share.
const INTROSPECTIONS_PATH: &str = "/v1/datasources/introspections";

/// An RDS cluster ARN of the form `RdsDataApiConfig$resourceArn` declares
/// (`^arn:[a-z-]*:rds:[a-z0-9-]*:\d{12}:cluster:[0-9A-Za-z_/-]*$`), naming a cluster no
/// create ever made — enough to have an introspection RECORD minted, which is all these
/// rows need.
fn cluster_arn() -> String {
    format!("arn:aws:rds:eu-west-1:{ACCOUNT}:cluster:never-created")
}

/// A Secrets Manager ARN of the form `RdsDataApiConfig$secretArn` declares.
fn secret_arn() -> String {
    format!("arn:aws:secretsmanager:eu-west-1:{ACCOUNT}:secret:never-created")
}

/// Start one introspection and report the `introspectionId` the service minted for it.
async fn start_introspection(router: &MultiServiceRouter) -> String {
    let started = call(
        router,
        "POST",
        INTROSPECTIONS_PATH,
        Some(json!({
            "rdsDataApiConfig": {
                "resourceArn": cluster_arn(),
                "secretArn": secret_arn(),
                "databaseName": "inventory",
            }
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case start an introspection: expected 200, got {started:?}"
    );
    started.body["introspectionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case start an introspection: expected a minted id, got {started:?}"))
        .to_string()
}

/// RULE 3: the introspection the label addresses is resolved before the page size beside it
/// is weighed.
#[tokio::test]
async fn the_introspection_lookup_precedes_the_page_size() {
    let router = router();
    let minted = start_introspection(&router).await;

    // Every page size a request can carry: both published bounds, one past each, a value far
    // outside, and no page size at all.
    let page_sizes: &[(&str, Option<i64>)] = &[
        ("no page size at all", None),
        ("the modelled minimum", Some(MAX_RESULTS_MIN)),
        ("the modelled maximum", Some(MAX_RESULTS_MAX)),
        ("one below the modelled minimum", Some(MAX_RESULTS_MIN - 1)),
        ("one past the modelled maximum", Some(MAX_RESULTS_MAX + 1)),
        ("far past the modelled maximum", Some(1_000)),
    ];

    // An id no introspection was ever created for: the absent record is the answer whatever
    // the page size is.
    for &(case, max_results) in page_sizes {
        let query = max_results.map_or_else(String::new, |value| format!("?maxResults={value}"));
        let answer = call(
            &router,
            "GET",
            &format!("{INTROSPECTIONS_PATH}/0191a5a4-0000-4000-8000-000000000000{query}"),
            None,
        )
        .await;
        assert_not_found(
            &format!("an unminted introspection with {case}"),
            &answer,
            NO_INTROSPECTION,
        );
    }

    // The SAME page sizes against the record that DOES exist: the page size is weighed once
    // the record is in hand, so the ones outside the modelled range are refused there.
    for &(case, max_results) in page_sizes {
        let query = max_results.map_or_else(String::new, |value| format!("?maxResults={value}"));
        let answer = call(
            &router,
            "GET",
            &format!("{INTROSPECTIONS_PATH}/{minted}{query}"),
            None,
        )
        .await;
        let inside =
            max_results.is_none_or(|value| (MAX_RESULTS_MIN..=MAX_RESULTS_MAX).contains(&value));
        if inside {
            assert_eq!(
                answer.status, 200,
                "case the minted introspection with {case}: expected 200, got {answer:?}"
            );
        } else {
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, page_size_sentence().as_str()),
                "case the minted introspection with {case}: expected {} {} {:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1,
                page_size_sentence()
            );
        }
    }
}

/// RULE 4: a query value that cannot become its member's modelled type leaves the request
/// unreadable, and is answered as such.
#[tokio::test]
async fn a_query_value_that_cannot_be_read_is_a_request_that_cannot_be_parsed() {
    let router = router();
    let api_id = create_api(&router, "Api_unreadable_query").await;
    let minted = start_introspection(&router).await;

    // Values no conversion can make: a word, a fraction, a number past the modelled width,
    // the empty value, and a boolean word outside the two the wire admits.
    let unreadable: &[(&str, String)] = &[
        ("a word as a page size", format!("{INTROSPECTIONS_PATH}/{minted}?maxResults=abc")),
        ("a fraction as a page size", format!("{INTROSPECTIONS_PATH}/{minted}?maxResults=2.5")),
        (
            "a number past the modelled width",
            format!("{INTROSPECTIONS_PATH}/{minted}?maxResults=2147483648"),
        ),
        ("an empty page size", format!("{INTROSPECTIONS_PATH}/{minted}?maxResults=")),
        (
            "a boolean the wire does not admit",
            format!("{INTROSPECTIONS_PATH}/{minted}?includeModelsSDL=maybe"),
        ),
        // The same unreadable value against an introspection that does not exist, and
        // against another operation of this service that binds a page size to the query
        // string: the request is unreadable before any resource is resolved, so neither the
        // record nor the operation changes the answer.
        (
            "a word as a page size on an unminted introspection",
            format!("{INTROSPECTIONS_PATH}/0191a5a4-0000-4000-8000-000000000000?maxResults=abc"),
        ),
        (
            "a word as a page size on a data-source listing",
            format!("/v1/apis/{api_id}/datasources?maxResults=abc"),
        ),
        (
            "a word as a page size on the API listing",
            "/v2/apis?maxResults=abc".to_string(),
        ),
    ];

    for (case, path) in unreadable {
        let answer = call(&router, "GET", path, None).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, UNREADABLE_REQUEST),
            "case {case}: expected {} {} {UNREADABLE_REQUEST:?}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1
        );
        assert_ne!(
            answer.error_type, VALIDATION_EXCEPTION,
            "case {case}: expected a code this service models, got {answer:?}"
        );
        assert!(
            !answer.message.contains("i32") && !answer.message.contains("abc"),
            "case {case}: expected no parser diagnostic and nothing of the value, got {answer:?}"
        );
    }

    // A value the wire CAN read is read, so the refusals above are about the value rather
    // than about the query string.
    for (case, path) in [
        (
            "a readable page size",
            format!("{INTROSPECTIONS_PATH}/{minted}?maxResults=25"),
        ),
        (
            "a readable boolean",
            format!("{INTROSPECTIONS_PATH}/{minted}?includeModelsSDL=true"),
        ),
    ] {
        let answer = call(&router, "GET", &path, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200, got {answer:?}"
        );
    }
}

/// RULE 5: the tagging surface resolves an ARN of the form it publishes whatever its width,
/// and refuses only a value of no such form.
#[tokio::test]
async fn the_tagging_surface_resolves_an_arn_of_its_form_whatever_its_width() {
    let router = router();

    /// An api id of the 26 characters this service mints, which no create here mints.
    const ABSENT_ID: &str = "abcdefghijklmnopqrstuvwxyz";

    // The widths of the fields the issued form varies in, around the member's modelled
    // 70..75 window, with the Region label FIXED at the Region these calls are addressed to
    // (`eu-west-1`, nine characters, which puts an ARN carrying a 26-character id on 70): a
    // value of another Region names a resource of another endpoint, which is a different
    // answer (below), so the width is varied through the api id.
    let absent: Vec<(&str, String)> = vec![
        (
            "an ARN on the modelled minimum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{ABSENT_ID}"),
        ),
        (
            "an ARN on the modelled maximum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{ABSENT_ID}abcde"),
        ),
        (
            "an ARN one character under the modelled minimum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{}", &ABSENT_ID[..25]),
        ),
        (
            "an ARN one character over the modelled maximum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{ABSENT_ID}abcdef"),
        ),
        (
            "an ARN far under the modelled minimum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/a"),
        ),
        (
            "an ARN far over the modelled maximum length",
            format!("arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{ABSENT_ID}{ABSENT_ID}"),
        ),
    ];

    for (case, candidate) in &absent {
        // The length rows are what they say they are, so the window they sit around is the
        // member's published one.
        for (operation, answer) in tagging_calls(&router, candidate).await {
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (NOT_FOUND.0, NOT_FOUND.1, RESOURCE_NOT_FOUND),
                "case {case:?} ({candidate}) on {operation}: expected {} {} \
                 {RESOURCE_NOT_FOUND:?}, got {answer:?}",
                NOT_FOUND.0,
                NOT_FOUND.1
            );
        }
    }

    // A value of NO form this service publishes is still a bad request: what is read is the
    // ARN's structure, not its size.
    let malformed: Vec<(&str, String)> = vec![
        (
            "another resource type",
            format!("arn:aws:appsync:us-west-2:{ACCOUNT}:apis-not/{ABSENT_ID}"),
        ),
        (
            "an account that is not twelve digits",
            format!("arn:aws:appsync:us-west-2:00000000000a:apis/{ABSENT_ID}"),
        ),
        (
            "an id outside the id alphabet",
            format!("arn:aws:appsync:us-west-2:{ACCOUNT}:apis/{}!", &ABSENT_ID[..25]),
        ),
        (
            "no api id at all",
            format!("arn:aws:appsync:us-west-2:{ACCOUNT}:apis/"),
        ),
        ("no ARN at all", "not-an-arn".to_string()),
    ];

    for (case, candidate) in &malformed {
        for (operation, answer) in tagging_calls(&router, candidate).await {
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, INVALID_RESOURCE_ARN),
                "case {case:?} ({candidate}) on {operation}: expected {} {} \
                 {INVALID_RESOURCE_ARN:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }
    }

    // A value of the issued form whose REGION is not the one addressed names a resource of
    // ANOTHER endpoint, so it is refused with the sentence that names the Region expected —
    // whatever its width, which is what tells this refusal apart from the absences above.
    let foreign_region = format!("Invalid input resource arn: expected region {REGION}");
    for (case, candidate) in [
        (
            "another Region at the modelled minimum length",
            format!("arn:aws:appsync:us-west-2:{ACCOUNT}:apis/{ABSENT_ID}"),
        ),
        (
            "another Region one character over the modelled maximum length",
            format!("arn:aws:appsync:eu-west-1-abcde:{ACCOUNT}:apis/{ABSENT_ID}"),
        ),
    ] {
        for (operation, answer) in tagging_calls(&router, &candidate).await {
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, foreign_region.as_str()),
                "case {case:?} ({candidate}) on {operation}: expected {} {} \
                 {foreign_region:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }
    }

    // A resource that DOES exist is still served through the same route, so the answers
    // above are about the ARN rather than about the route.
    let api_id = create_api(&router, "Api_tagging_widths").await;
    let created = call(&router, "GET", &format!("/v1/apis/{api_id}"), None).await;
    let arn = created.body["graphqlApi"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case the created API: expected an ARN, got {created:?}"))
        .to_string();
    let listed = call(&router, "GET", &format!("/v1/tags/{}", encode_label(&arn)), None).await;
    assert_eq!(
        (listed.status, listed.body["tags"].clone()),
        (200, json!({})),
        "case the created API ({arn}): expected its empty tag map, got {listed:?}"
    );
}

/// The two length bounds the rows above sit around really are the member's published ones.
#[test]
fn the_issued_arn_form_spans_the_published_length_window() {
    const ABSENT_ID: &str = "abcdefghijklmnopqrstuvwxyz";
    for (case, region, expected) in [
        ("the modelled minimum", "us-west-2", 70),
        ("the modelled maximum", "eu-west-1-abcd", 75),
    ] {
        let arn = format!("arn:aws:appsync:{region}:{ACCOUNT}:apis/{ABSENT_ID}");
        let length = arn.chars().count();
        assert_eq!(
            length, expected,
            "case {case:?}: expected an ARN of {expected} characters, got {length} ({arn})"
        );
    }
}
