// SPDX-License-Identifier: CC0-1.0

//! The identifiers of this control plane that only ADDRESS or REFERENCE a resource, asserted
//! end to end over the restJson1 wire.
//!
//! RULE: an identifier a request uses to NAME something that already exists — a function's
//! id, a resolver's type, a function's or a resolver's data source, a listing's resumption
//! token — is RESOLVED rather than pattern-checked: no stored resource can carry a value
//! outside the form its shape declares (`ResourceName`, `@pattern`
//! `^[_A-Za-z][_0-9A-Za-z]*$`, `@length` 1..65536, and `PaginationToken`, `@pattern`
//! `^[\S]+$` — `smithy_query(query="shape", shape="ResourceName,PaginationToken")`), so such
//! a value matches nothing and the operation answers the ABSENCE it found (its modelled
//! `NotFoundException` at 404, or the token reader's own refusal) instead of a constraint
//! report naming the member and its expression. Two members are read differently, each in
//! the service's own words: a value LONGER than any identifier of this service could be is
//! malformed input (`BadRequestException` naming the identifier as invalid), and a
//! resolver's `fieldName` — which NAMES the field the resolver is attached to rather than
//! addressing it — is refused in the sentence that names that member.
//!
//! The tables span what the rule generalises over: the MEMBER (`functionId`,
//! `dataSourceName`, `typeName`, `fieldName`, `nextToken`), the OPERATION carrying it, the
//! CLASS of value (a character the expression admits nowhere, at the start and inside the
//! value; a value of the declared form that simply matches nothing; a value past the length
//! this service admits, on the bound and past it), and the kind of answer the rule produces.
//!
//! Every assertion goes through the router the production emulator mounts, so these exercise
//! routing, the `@httpLabel` and `@httpQuery` bindings, the boundary validator, the handlers
//! and the shared engine together. The harness is the error-contract suite's
//! `call`/`router`/`create_api`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, create_api, router, Answer};
use crate::resource_tags::encode_label;

/// The status and error shape an absence takes on these operations
/// (`smithy_query(query="operation", operation="CreateFunction,CreateResolver")` —
/// `NotFoundException`, `@httpError` 404).
const NOT_FOUND: (u16, &str) = (404, "NotFoundException");

/// The status and error shape a malformed request takes: the one client error these
/// operations model (`BadRequestException`, `@httpError` 400).
const BAD_REQUEST: (u16, &str) = (400, "BadRequestException");

/// The error code the framework would name a constraint refusal with — a shape no operation
/// of this service models, which is why no answer below may carry it.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ResourceName`'s modelled maximum length, and the longest value this service ADMITS,
/// which is one character short of it: recorded behaviour refuses a value of exactly the
/// declared ceiling. Source: `smithy_query(query="shape", shape="ResourceName")`.
const RESOURCE_NAME_MAX_LEN: usize = 65_536;
const ADMITTED_NAME_MAX_LEN: usize = RESOURCE_NAME_MAX_LEN - 1;

/// AppSync's fixed sentences for the absences these rows produce. Written out here rather
/// than read off the service's own constants, so a change of wording is caught rather than
/// followed.
const DATA_SOURCE_NOT_FOUND: &str = "Data source not found.";
const TYPE_NOT_FOUND: &str = "Type not found.";
const INVALID_PAGINATION_TOKEN: &str = "Invalid pagination token given.";

/// AppSync's sentences for the two members it reads rather than resolves.
const INVALID_DATA_SOURCE: &str =
    "The DataSource is invalid. Please refer to the documentation for more details.";
const INVALID_FIELD_NAME: &str =
    "The field name name is invalid. Please refer to the documentation for more details.";
const FIELD_NAME_NOT_SPECIFIED: &str = "Field name not specified.";

/// The characters the declared expression admits NOWHERE, each at a position it can sit:
/// what makes a value one no stored resource could carry.
const MALFORMED: &[(&str, &str)] = &[
    ("a hyphen inside the value", "orders-table"),
    ("a leading digit", "9orders"),
    ("a dot", "orders.table"),
    ("a space", "order table"),
    ("a leading hyphen", "-orders"),
    ("a non-ASCII letter", "cliënts"),
];

/// One GraphQL API with one data source on it, as (apiId, the data source's name).
async fn fixture(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let api_id = create_api(router, name).await;
    let data_source = "orders".to_string();
    let created = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": data_source, "type": "NONE"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"seed the data source\": expected 200, got {created:?}"
    );
    (api_id, data_source)
}

/// A `CreateFunction` body naming `data_source`, well formed in every other member.
fn function_body(name: &str, data_source: &str) -> Value {
    json!({
        "name": name,
        "dataSourceName": data_source,
        "functionVersion": "2018-05-29",
        "requestMappingTemplate": "{}",
        "responseMappingTemplate": "$util.toJson($ctx.result)",
    })
}

/// A `CreateResolver` body for `type_name`/`field_name` on the API's own data source.
fn resolver_body(type_name: &str, field_name: &str, data_source: &str) -> Value {
    json!({
        "typeName": type_name,
        "fieldName": field_name,
        "dataSourceName": data_source,
        "requestMappingTemplate": "{}",
        "responseMappingTemplate": "$util.toJson($ctx.result)",
    })
}

/// `CreateResolver` for one type and field.
async fn create_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    type_name: &str,
    field_name: &str,
    data_source: &str,
) -> Answer {
    call(
        router,
        "POST",
        &format!(
            "/v1/apis/{api_id}/types/{}/resolvers",
            encode_label(type_name)
        ),
        Some(resolver_body(type_name, field_name, data_source)),
    )
    .await
}

/// RULE: a `dataSourceName` no data source of the API carries is the ABSENT data source,
/// whatever characters it holds — the value is looked up, not pattern-checked.
#[tokio::test]
async fn a_data_source_reference_is_looked_up_rather_than_read() {
    let router = router();
    let (api_id, data_source) = fixture(&router, "Api_data_source_reference").await;

    let mut rows: Vec<(String, String)> = MALFORMED
        .iter()
        .map(|(case, value)| ((*case).to_string(), (*value).to_string()))
        .collect();
    rows.push((
        "a value of the declared form the API does not hold".to_string(),
        "absent_source".to_string(),
    ));
    rows.push((
        format!("a value on the longest length this service admits ({ADMITTED_NAME_MAX_LEN})"),
        "d".repeat(ADMITTED_NAME_MAX_LEN),
    ));

    for (case, named) in &rows {
        for (operation, path, body, expected) in [
            (
                "CreateFunction",
                format!("/v1/apis/{api_id}/functions"),
                function_body("resolve_orders", named),
                DATA_SOURCE_NOT_FOUND.to_string(),
            ),
            (
                "CreateResolver",
                format!("/v1/apis/{api_id}/types/Query/resolvers"),
                resolver_body("Query", "orders", named),
                // A resolver states the REFERENCE it could not resolve, which is the one
                // sentence of this surface that names the value it was handed.
                format!("No data source found named {named}"),
            ),
        ] {
            let case = format!("{operation} naming {case}");
            let answer = call(&router, "POST", &path, Some(body)).await;
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (NOT_FOUND.0, NOT_FOUND.1, expected.as_str()),
                "case {case:?}: expected {} {} {expected:?}, got {answer:?}",
                NOT_FOUND.0,
                NOT_FOUND.1
            );
            assert_ne!(
                answer.error_type, VALIDATION_EXCEPTION,
                "case {case:?}: expected a code this operation models, got {answer:?}"
            );
            assert!(
                !answer.message.contains("constraint")
                    && !answer.message.contains("validation error"),
                "case {case:?}: expected the absence rather than a constraint report, got \
                 {answer:?}"
            );
        }
    }

    // The data source the API DOES hold is resolved through the same member, so the answers
    // above are about the lookup rather than about the operation.
    let served = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(function_body("resolve_orders", &data_source)),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case \"the data source the API holds\": expected the create to be served, got \
         {served:?}"
    );
}

/// RULE's other half: a `dataSourceName` LONGER than any identifier of this service could be
/// is malformed input, stated as the invalid identifier it is — so a client can tell a
/// malformed request from a missing resource.
///
/// The rows sit on the declared ceiling and past it; the row one character BELOW it is the
/// absence asserted above, which is what makes this the bound.
#[tokio::test]
async fn an_over_long_data_source_reference_is_an_invalid_identifier() {
    let router = router();
    let (api_id, _) = fixture(&router, "Api_data_source_over_long").await;

    for (case, length) in [
        ("the declared ceiling itself", RESOURCE_NAME_MAX_LEN),
        ("one character past the ceiling", RESOURCE_NAME_MAX_LEN + 1),
        ("far past the ceiling", RESOURCE_NAME_MAX_LEN * 2),
    ] {
        let named = "d".repeat(length);
        for (operation, path, body) in [
            (
                "CreateFunction",
                format!("/v1/apis/{api_id}/functions"),
                function_body("resolve_orders", &named),
            ),
            (
                "CreateResolver",
                format!("/v1/apis/{api_id}/types/Query/resolvers"),
                resolver_body("Query", "orders", &named),
            ),
        ] {
            let case = format!("{operation} naming {case}");
            let answer = call(&router, "POST", &path, Some(body)).await;
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, INVALID_DATA_SOURCE),
                "case {case:?}: expected {} {} {INVALID_DATA_SOURCE:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }
    }
}

/// RULE: a `typeName` no type of the API could be DECLARED under names no type of it, so the
/// write answers the absent type and attaches nothing.
#[tokio::test]
async fn a_resolver_type_name_no_schema_could_declare_is_the_absent_type() {
    let router = router();
    let (api_id, data_source) = fixture(&router, "Api_resolver_type_name").await;

    for (case, type_name) in MALFORMED {
        let answer = create_resolver(&router, &api_id, type_name, "orders", &data_source).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (NOT_FOUND.0, NOT_FOUND.1, TYPE_NOT_FOUND),
            "case {case:?}: expected {} {} {TYPE_NOT_FOUND:?}, got {answer:?}",
            NOT_FOUND.0,
            NOT_FOUND.1
        );

        // Nothing was attached under the name the request named.
        let read = call(
            &router,
            "GET",
            &format!(
                "/v1/apis/{api_id}/types/{}/resolvers/orders",
                encode_label(type_name)
            ),
            None,
        )
        .await;
        assert_eq!(
            read.status, NOT_FOUND.0,
            "case {case:?}: expected no resolver attached, got {read:?}"
        );
    }
}

/// RULE: a resolver's `fieldName` NAMES the field the resolver is attached to, so AppSync
/// refuses a value outside the declared form in its own sentence for that member — and an
/// EMPTY one as the member NOT SPECIFIED, which supplies no field name at all.
///
/// The rows differ along the character outside the expression and where it sits, and along
/// the LENGTH: on the declared ceiling (refused) and one character below it (served), which
/// is what makes the admitted window the window.
#[tokio::test]
async fn a_resolver_field_name_is_refused_in_the_services_own_sentence() {
    let router = router();
    let (api_id, data_source) = fixture(&router, "Api_resolver_field_name").await;

    let mut rows: Vec<(String, String, &str)> = MALFORMED
        .iter()
        .map(|(case, value)| ((*case).to_string(), (*value).to_string(), INVALID_FIELD_NAME))
        .collect();
    rows.push((
        "the declared ceiling itself".to_string(),
        "f".repeat(RESOURCE_NAME_MAX_LEN),
        INVALID_FIELD_NAME,
    ));
    rows.push((
        "one character past the declared ceiling".to_string(),
        "f".repeat(RESOURCE_NAME_MAX_LEN + 1),
        INVALID_FIELD_NAME,
    ));
    rows.push((
        "an empty field name".to_string(),
        String::new(),
        FIELD_NAME_NOT_SPECIFIED,
    ));

    for (case, field_name, expected) in &rows {
        let answer = create_resolver(&router, &api_id, "Query", field_name, &data_source).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, *expected),
            "case {case:?}: expected {} {} {expected:?}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1
        );
        assert!(
            !answer.message.contains("constraint")
                && (field_name.is_empty() || !answer.message.contains(field_name)),
            "case {case:?}: expected neither a constraint report nor the submitted name, got \
             {answer:?}"
        );
    }

    // A field name on the longest length this service admits is SERVED, so the two rows on
    // the ceiling above are about that bound.
    let admitted = "f".repeat(ADMITTED_NAME_MAX_LEN);
    let answer = create_resolver(&router, &api_id, "Query", &admitted, &data_source).await;
    assert_eq!(
        answer.status, 200,
        "case \"a field name on the longest length admitted\": expected the create to be \
         served, got {} {}",
        answer.status, answer.error_type
    );
}

/// RULE: a `nextToken` this service did not write is not a resumption point but a payload its
/// token reader cannot read, so the listing answers the reader's own refusal rather than the
/// member's modelled expression.
///
/// The rows differ along the OPERATION paging a collection, and along what makes the token
/// unreadable: whitespace inside it (which the member's `@pattern` rules out), text that is
/// no payload at all, and a payload of the right alphabet carrying another schema.
#[tokio::test]
async fn an_unreadable_pagination_token_is_the_readers_own_refusal() {
    let router = router();
    let (api_id, _) = fixture(&router, "Api_pagination_token").await;

    let tokens: &[(&str, &str)] = &[
        ("a token holding a space", "page%20two"),
        ("a token holding a tab", "page%09two"),
        ("text that is no payload at all", "not-a-valid-token"),
        ("a payload of the right alphabet", "AAAAAAAA"),
    ];
    let listings: Vec<(&str, String)> = vec![
        ("ListApiKeys", format!("/v1/apis/{api_id}/apikeys")),
        ("ListDataSources", format!("/v1/apis/{api_id}/datasources")),
        ("ListFunctions", format!("/v1/apis/{api_id}/functions")),
        ("ListTypes?format=SDL", format!("/v1/apis/{api_id}/types?format=SDL")),
        ("ListGraphqlApis", "/v1/apis".to_string()),
        ("ListDomainNames", "/v1/domainnames".to_string()),
    ];

    for (operation, path) in &listings {
        for (case, token) in tokens {
            let separator = if path.contains('?') { '&' } else { '?' };
            let answer = call(
                &router,
                "GET",
                &format!("{path}{separator}nextToken={token}"),
                None,
            )
            .await;
            let case = format!("{operation} resuming from {case}");
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, INVALID_PAGINATION_TOKEN),
                "case {case:?}: expected {} {} {INVALID_PAGINATION_TOKEN:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }

        // The same listing with no token at all starts at the beginning, so the refusals
        // above are about the token rather than about the call.
        let served = call(&router, "GET", path, None).await;
        assert_eq!(
            served.status, 200,
            "case {operation:?} with no token: expected the listing to be served, got \
             {served:?}"
        );
    }
}
