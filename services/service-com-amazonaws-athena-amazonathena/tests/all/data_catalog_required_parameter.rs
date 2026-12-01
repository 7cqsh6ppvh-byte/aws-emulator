// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the sentence Athena refuses a data catalog write with when the
//! `Parameters` map does not SET a key the stated `DataCatalogType` requires.
//!
//! `DataCatalog$Parameters` is "a mapping whose values depend on the catalog type" and
//! names one required key for each of the two types that take a single one
//! (`smithy_query(query="doc",shape="DataCatalog",member="Parameters")`): the
//! metadata function for the `HIVE` type ("The metadata-function parameter is required")
//! and the catalog id for the `GLUE` type ("The GLUE type takes a catalog ID parameter and
//! is required"). A map that carries something but not that key is refused with HTTP 400,
//! the `InvalidRequestException` envelope and one sentence naming the type and the key that
//! is required — and nothing is written, so a read of the name the create addressed is
//! itself a miss and an update leaves the catalog it addressed exactly as it was.
//!
//! The rule is asserted over a TABLE whose rows differ along the type and its required
//! key, how many other keys the map carries and of which form (another type's keys, an
//! optional one, keys this requirement says nothing about), and whether a key that differs
//! from the required one only in spelling — its case, or a separator — stands in for it.
//! Rows that DO set the required key are carried too, so the refusal is seen to turn on
//! that key's absence and on nothing else about the map.
//!
//! Every call goes over the wire (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`)
//! through the same router the emulator boots.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    DATA_CATALOG_TYPE_GLUE, DATA_CATALOG_TYPE_HIVE, DATA_CATALOG_TYPE_LAMBDA,
    ERROR_CODE_INVALID_INPUT,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, router};

/// A Lambda function ARN of the form the parameter values take, named after its role.
fn lambda_arn(role: &str) -> String {
    format!("arn:aws:lambda:us-east-1:111122223333:function:{role}")
}

/// One row of the required-key table: a `Type`, a non-empty `Parameters` map, and the
/// sentence that map is refused with — or `None` where the map does set what the type
/// requires and the write is accepted.
struct Row {
    case: &'static str,
    catalog_type: &'static str,
    parameters: Value,
    refusal: Option<&'static str>,
}

/// The rows, written out rather than computed, so what is asserted is the fixed text
/// itself and not the service's own formatting of it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "HIVE carrying only the optional sdk version",
            catalog_type: DATA_CATALOG_TYPE_HIVE,
            parameters: json!({ "sdk-version": "1.0" }),
            refusal: Some("Hive catalog parameter metadata-function is required, but not set."),
        },
        Row {
            case: "HIVE carrying the other types' keys instead",
            catalog_type: DATA_CATALOG_TYPE_HIVE,
            parameters: json!({
                "record-function": lambda_arn("records"),
                "function": lambda_arn("composite"),
                "catalog-id": "111122223333",
            }),
            refusal: Some("Hive catalog parameter metadata-function is required, but not set."),
        },
        Row {
            case: "HIVE whose key differs from the required one only in case",
            catalog_type: DATA_CATALOG_TYPE_HIVE,
            parameters: json!({ "Metadata-Function": lambda_arn("hms") }),
            refusal: Some("Hive catalog parameter metadata-function is required, but not set."),
        },
        Row {
            case: "GLUE carrying one unrelated key",
            catalog_type: DATA_CATALOG_TYPE_GLUE,
            parameters: json!({ "sdk-version": "1.0" }),
            refusal: Some("Glue catalog parameter catalog-id is required, but not set."),
        },
        Row {
            case: "GLUE carrying the split Lambda form instead",
            catalog_type: DATA_CATALOG_TYPE_GLUE,
            parameters: json!({
                "metadata-function": lambda_arn("metadata"),
                "record-function": lambda_arn("records"),
            }),
            refusal: Some("Glue catalog parameter catalog-id is required, but not set."),
        },
        Row {
            case: "GLUE whose key differs from the required one by its separator",
            catalog_type: DATA_CATALOG_TYPE_GLUE,
            parameters: json!({ "catalog_id": "111122223333" }),
            refusal: Some("Glue catalog parameter catalog-id is required, but not set."),
        },
        Row {
            case: "HIVE setting the key it requires",
            catalog_type: DATA_CATALOG_TYPE_HIVE,
            parameters: json!({ "metadata-function": lambda_arn("hms") }),
            refusal: None,
        },
        Row {
            case: "HIVE setting the key it requires beside the optional sdk version",
            catalog_type: DATA_CATALOG_TYPE_HIVE,
            parameters: json!({
                "metadata-function": lambda_arn("hms"),
                "sdk-version": "1.0",
            }),
            refusal: None,
        },
        Row {
            case: "GLUE setting the key it requires beside keys of its own",
            catalog_type: DATA_CATALOG_TYPE_GLUE,
            parameters: json!({
                "catalog-id": "111122223333",
                "sdk-version": "1.0",
            }),
            refusal: None,
        },
    ]
}

/// The `DataCatalog` the registry holds under `name`, or `None` where it holds none —
/// read through `GetDataCatalog`, which is the account of a catalog a create has to be
/// seen through.
async fn held_catalog(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, body) = call(router, "GetDataCatalog", &json!({ "Name": name })).await;
    (status == 200).then(|| body["DataCatalog"].clone())
}

/// A create whose `Parameters` do not set the key its `Type` requires is refused with the
/// sentence naming that type and that key, and registers nothing: the name it addressed
/// reads back as a catalog that was not found. A create that does set the key is accepted.
#[tokio::test]
async fn a_create_lacking_the_key_its_type_requires_names_that_key_and_writes_nothing() {
    let router = router();

    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("required_param_create_{index}");
        let (status, body) = call(
            &router,
            "CreateDataCatalog",
            &json!({
                "Name": name,
                "Type": row.catalog_type,
                "Parameters": row.parameters,
            }),
        )
        .await;

        match row.refusal {
            Some(expected) => {
                assert_refusal(row.case, status, &body, ERROR_CODE_INVALID_INPUT, expected);
                // Refused means nothing registered, so the read is the registry's own miss.
                let (read_status, read) =
                    call(&router, "GetDataCatalog", &json!({ "Name": name })).await;
                assert_refusal(
                    &format!("{} / the read of the name it addressed", row.case),
                    read_status,
                    &read,
                    ERROR_CODE_INVALID_INPUT,
                    &format!("DataCatalog {name} was not found."),
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {:?}: a map that sets the required key must be accepted, got \
                     {status} with {body:?}",
                    row.case
                );
                let held = held_catalog(&router, &name).await;
                assert!(
                    held.is_some(),
                    "case {:?}: the created catalog must be readable, got {held:?}",
                    row.case
                );
            }
        }
    }
}

/// An UPDATE is held to the same rule in the same words, and a refused one leaves the
/// catalog it addressed exactly as it was.
#[tokio::test]
async fn an_update_lacking_the_key_its_type_requires_is_refused_and_changes_nothing() {
    let router = router();
    let name = "required_param_update";
    let (status, created) = call(
        &router,
        "CreateDataCatalog",
        &json!({
            "Name": name,
            "Type": DATA_CATALOG_TYPE_LAMBDA,
            "Description": "the created description",
            "Parameters": { "function": lambda_arn("composite") },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the catalog must be created, got {status} with {created:?}"
    );
    let registered = held_catalog(&router, name)
        .await
        .expect("the created catalog must be readable");

    for row in rows() {
        let Some(expected) = row.refusal else {
            continue;
        };
        let (status, body) = call(
            &router,
            "UpdateDataCatalog",
            &json!({
                "Name": name,
                "Type": row.catalog_type,
                "Parameters": row.parameters,
            }),
        )
        .await;
        assert_refusal(row.case, status, &body, ERROR_CODE_INVALID_INPUT, expected);
        assert_eq!(
            held_catalog(&router, name).await,
            Some(registered.clone()),
            "case {:?}: the refused update must leave {registered:?} standing",
            row.case
        );
    }
}
