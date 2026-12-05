// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what a REFUSED `CreatePipeline` leaves behind, and for the listing of
//! the account afterwards — with IAM mounted beside this service on one engine, the shape
//! `core/router/src/lib.rs` mounts them in.
//!
//! The RULE asserted below, over every reason a create is refused: a refused create mints
//! nothing, so the account still holds no pipeline, and a paginated listing of an account that
//! holds no pipeline has exactly ONE page — the empty one — which is answered 200 with an
//! empty `Pipelines` list and no `NextToken` whatever pagination inputs the request carries,
//! because there is no position in an empty listing for a token to resume from, to skip or to
//! run past.
//!
//! The rows differ along what the rule generalises over: the reason the create was refused
//! (a role the account holds no record under, a role whose stored trust policy withholds this
//! service, a unit range the service does not accept, a tag key in the namespace AWS keeps for
//! its own tags, and a body that does not read as a pipeline set at all). The pagination
//! inputs each row is listed with are the published `MaxResults` bounds and `NextToken` values
//! this service could not have minted, including the empty one the member's `@length(0, 3000)`
//! admits.
//!
//! The harness — the router with IAM beside this service, the role setup over IAM's own wire
//! and the configuration bodies — is the suite's shared one, in
//! [`crate::configuration_role_validation`], so this suite cannot drift from the two that own
//! the role rule itself.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::configuration_role_validation::{
    call, given_role, new_router, role_arn, sink_role_body, trust, Answer, ACCOUNT,
    INGESTION_PRINCIPAL,
};

/// A body that reads as a pipeline set and names no role at all, so a row that is about
/// something other than a role submits nothing to resolve.
const PLAIN_BODY: &str = "version: \"2\"\nlog-pipeline:\n  source:\n    http:\n      path: \
                          \"/ingest\"\n  sink:\n    - s3:\n        bucket: \"records\"\n";

/// A body that is not a mapping of sub-pipelines, which is not a configuration at all.
const UNSTRUCTURED_BODY: &str = "not-a-pipeline:\n  - one\n  - two\n";

/// Every pagination input the emptied account is listed with: the published `@range(1, 100)`
/// `MaxResults` bounds, the empty `NextToken` the member's `@length(0, 3000)` admits, and
/// tokens of forms no listing of this service could have minted — including the opaque form
/// another service's listing hands a client.
const LISTING_QUERIES: &[&str] = &[
    "",
    "maxResults=1",
    "maxResults=100",
    "nextToken=",
    "nextToken=not-a-cursor",
    "maxResults=1&nextToken=eyJuZXh0IjoicGlwZWxpbmUtMDAxIn0",
];

/// One create the service refuses, and why.
struct Row {
    case: &'static str,
    /// The name the refused create asks for.
    pipeline: &'static str,
    /// The request body, built once the row's IAM setup has run.
    request: fn(&str) -> Value,
    /// A role IAM holds for this row, carrying this trust document, or `None` when the row
    /// names no role IAM holds.
    role: Option<(&'static str, &'static str, &'static str)>,
    /// The role ARN the row's configuration names when IAM holds nothing for it.
    absent_role: Option<&'static str>,
}

/// The request a create of `name` carries for a body, with the unit counts a pipeline is
/// created with.
fn create_request(name: &str, body: &str) -> Value {
    json!({
        "PipelineName": name,
        "MinUnits": 1,
        "MaxUnits": 2,
        "PipelineConfigurationBody": body,
    })
}

async fn create(router: &MultiServiceRouter, request: Value) -> Answer {
    call(
        router,
        "POST",
        "/2022-01-01/osis/createPipeline",
        Some(request),
    )
    .await
}

async fn list_pipelines(router: &MultiServiceRouter, query: &str) -> Answer {
    let path = if query.is_empty() {
        "/2022-01-01/osis/listPipelines".to_string()
    } else {
        format!("/2022-01-01/osis/listPipelines?{query}")
    };
    call(router, "GET", &path, None).await
}

async fn get_pipeline(router: &MultiServiceRouter, name: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/2022-01-01/osis/getPipeline/{name}"),
        None,
    )
    .await
}

/// Whatever the create was refused for, the account is left holding no pipeline, and every
/// listing of it is the one empty page.
#[tokio::test]
async fn a_refused_create_leaves_the_account_as_one_empty_page() {
    let rows = [
        Row {
            case: "a configuration naming a role the account holds no record under",
            pipeline: "refused-absent-role",
            request: |arn| create_request("refused-absent-role", &sink_role_body(arn)),
            role: None,
            absent_role: Some("osis-listing-absent-role"),
        },
        Row {
            case: "a configuration naming a held role whose trust withholds this service",
            pipeline: "refused-withheld-role",
            request: |arn| create_request("refused-withheld-role", &sink_role_body(arn)),
            role: Some((
                "osis-listing-withheld-role",
                "Allow",
                "lambda.amazonaws.com",
            )),
            absent_role: None,
        },
        Row {
            case: "a minimum capacity above the maximum",
            pipeline: "refused-unit-range",
            request: |_| {
                json!({
                    "PipelineName": "refused-unit-range",
                    "MinUnits": 5,
                    "MaxUnits": 1,
                    "PipelineConfigurationBody": PLAIN_BODY,
                })
            },
            role: None,
            absent_role: None,
        },
        Row {
            case: "a tag key in the namespace AWS keeps for its own tags",
            pipeline: "refused-reserved-tag",
            request: |_| {
                json!({
                    "PipelineName": "refused-reserved-tag",
                    "MinUnits": 1,
                    "MaxUnits": 1,
                    "PipelineConfigurationBody": PLAIN_BODY,
                    "Tags": [{ "Key": "aws:owner", "Value": "someone" }],
                })
            },
            role: None,
            absent_role: None,
        },
        Row {
            case: "a body that does not read as a pipeline set",
            pipeline: "refused-unstructured-body",
            request: |_| create_request("refused-unstructured-body", UNSTRUCTURED_BODY),
            role: None,
            absent_role: None,
        },
    ];

    for row in rows {
        let router = new_router();
        let arn = match (row.role, row.absent_role) {
            (Some((name, effect, principal)), _) => {
                given_role(&router, row.case, name, &trust(effect, principal)).await
            }
            (None, Some(name)) => role_arn(ACCOUNT, name),
            (None, None) => String::new(),
        };

        let refused = create(&router, (row.request)(&arn)).await;
        assert_eq!(
            refused.status, 400,
            "case {:?}: expected 400, got {} / {:?}",
            row.case, refused.status, refused.body
        );
        assert!(
            !refused.message().is_empty(),
            "case {:?}: a refusal states why, got {:?}",
            row.case,
            refused.body
        );

        // Nothing was minted: the name resolves to no pipeline.
        let read = get_pipeline(&router, row.pipeline).await;
        assert_eq!(
            read.status, 404,
            "case {:?}: a refused create persists nothing, GetPipeline answered {} / {:?}",
            row.case, read.status, read.body
        );

        // And the listing of the account is the one empty page, whatever pagination inputs
        // the request carries: the refused create seeded no record for a token to be
        // resolved against.
        for query in LISTING_QUERIES {
            let listed = list_pipelines(&router, query).await;
            assert_eq!(
                listed.status, 200,
                "case {:?} / {query:?}: an empty account listing is a success, got {} / {:?}",
                row.case, listed.status, listed.body
            );
            assert_eq!(
                listed.body["Pipelines"].as_array().map(Vec::len),
                Some(0),
                "case {:?} / {query:?}: expected an empty Pipelines list, got {:?}",
                row.case,
                listed.body["Pipelines"]
            );
            assert!(
                listed.body.get("NextToken").is_none_or(Value::is_null),
                "case {:?} / {query:?}: the one empty page is the last, got {:?}",
                row.case,
                listed.body["NextToken"]
            );
        }
    }
}

/// The same listing rule holds across a create that WAS served and then undone: a pipeline the
/// account holds takes the listing off the empty page, and deleting it puts it back on — so
/// the empty answer follows from what the account holds and not from what a call once asked
/// for.
#[tokio::test]
async fn the_empty_page_follows_the_account_rather_than_the_calls_made_to_it() {
    let case = "a served create, then its delete";
    let router = new_router();
    let trusted = given_role(
        &router,
        case,
        "osis-listing-trusted-role",
        &trust("Allow", INGESTION_PRINCIPAL),
    )
    .await;

    let created = create(
        &router,
        create_request("listing-served-pipeline", &sink_role_body(&trusted)),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreatePipeline answered {} / {:?}",
        created.status, created.body
    );

    let listed = list_pipelines(&router, "").await;
    assert_eq!(
        listed.body["Pipelines"].as_array().map(Vec::len),
        Some(1),
        "case {case:?}: the account holds the created pipeline, got {:?}",
        listed.body["Pipelines"]
    );

    let deleted = call(
        &router,
        "DELETE",
        "/2022-01-01/osis/deletePipeline/listing-served-pipeline",
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: setup DeletePipeline answered {} / {:?}",
        deleted.status, deleted.body
    );

    for query in LISTING_QUERIES {
        let listed = list_pipelines(&router, query).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?} / {query:?}: an empty account listing is a success, got {} / {:?}",
            listed.status, listed.body
        );
        assert_eq!(
            listed.body["Pipelines"].as_array().map(Vec::len),
            Some(0),
            "case {case:?} / {query:?}: expected an empty Pipelines list, got {:?}",
            listed.body["Pipelines"]
        );
    }
}
