// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the identifiers a Lake Formation request has to state with content:
//! the cross-operation half of the rule `catalog_identifier_validation.rs` states for one
//! filter listing's `Table`.
//!
//! RULE: every identifier a request names a catalog, a database, a table, a filter or a tag
//! with targets a string shape the model bounds below by one character — `CatalogIdString`
//! and `NameString` are `@length(min: 1, max: 255)`
//! (`smithy_query(query="shape",shape="CatalogIdString")`) — so a member the request SUPPLIES
//! with no content holds no value that shape admits and identifies nothing. Lake Formation
//! answers such a request with the modelled `InvalidInputException` (errorKind client,
//! httpError 400, `smithy_query(query="operation",operation="GetLFTag")`), carrying the
//! sentence that names the offending member. A member the request LEAVES OUT is a different
//! thing: it takes whatever default the model documents for it, which for a `CatalogId` is
//! "the account ID of the caller".
//!
//! The emulated boundary already refuses the EMPTY string against those `@length` bounds, but
//! the same shapes carry `@pattern "^[\u0020-\uD7FF\uE000-\uFFFD\uD800\uDC00-\uDBFF\uDFFF
//! \t]*$"`, which admits the space and the tab — so a value of those alone passes every
//! constraint the model can express and is the service's own to refuse. The rows below are
//! blank in those ways.
//!
//! The rows span the class the rule generalises over: which OPERATION takes the identifier
//! (the twelve that take a `CatalogId` of their own, the data cells filter calls that take
//! the four members one is identified by, and the writes and reads that take a `Resource`),
//! which MEMBER is blank, and which blank FORM it carries. Each is paired with the served
//! counterpart — the same call with the member left out, which takes its documented default
//! instead of being refused.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::glue_catalog::{
    account_catalog, emulator, error_code, lake_formation as call, member_states_nothing,
};

/// The blank forms a request can state an identifier with and still get past every modelled
/// constraint: the values `CatalogIdString`'s and `NameString`'s own `@pattern` admits that
/// hold no content.
const BLANK_FORMS: [(&str, &str); 3] = [
    ("one space", " "),
    ("several spaces", "   "),
    ("one tab", "\t"),
];

/// Assert `request` is refused as the rule states: HTTP 400, the modelled
/// `InvalidInputException` named in the error envelope, and the sentence naming `member`.
async fn refused(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
    member: &str,
) {
    let (status, payload) = call(router, operation, request).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {operation} to answer 400, got {status} {payload:?}"
    );
    let code = error_code(&payload);
    assert_eq!(
        code, "InvalidInputException",
        "case {case:?}: expected {operation} to answer InvalidInputException, got {code:?} \
         {payload:?}"
    );
    let expected = member_states_nothing(member);
    let actual = payload.get("Message").and_then(Value::as_str);
    assert_eq!(
        actual,
        Some(expected.as_str()),
        "case {case:?}: expected {operation} to answer Message {expected:?}, got {actual:?}"
    );
}

/// Assert `request` is NOT refused for a blank identifier: whatever the call answers, it is
/// not this rule's sentence about `member`.
///
/// The counterpart of [`refused`], for the request that LEAVES the member out: the member
/// then takes the default the model documents for it, so the call is served, or refused for
/// something else entirely — never told the member states nothing.
async fn not_refused_for(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
    member: &str,
) {
    let (status, payload) = call(router, operation, request).await;
    let unexpected = member_states_nothing(member);
    let message = payload.get("Message").and_then(Value::as_str);
    assert_ne!(
        message,
        Some(unexpected.as_str()),
        "case {case:?}: expected {operation} not to refuse the absent {member} as stating \
         nothing, got {status} {payload:?}"
    );
}

/// A request each operation that takes a `CatalogId` of its own is answered, with the other
/// members it needs beside that one: the catalog the row varies is written in afterwards.
fn catalog_id_requests() -> Vec<(&'static str, Value)> {
    vec![
        ("CreateLFTag", json!({ "TagKey": "env", "TagValues": ["dev"] })),
        ("GetLFTag", json!({ "TagKey": "env" })),
        (
            "UpdateLFTag",
            json!({ "TagKey": "env", "TagValuesToAdd": ["prod"] }),
        ),
        ("DeleteLFTag", json!({ "TagKey": "env" })),
        ("ListLFTags", json!({})),
        ("GetDataLakeSettings", json!({})),
        (
            "PutDataLakeSettings",
            json!({
                "DataLakeSettings": {
                    "DataLakeAdmins": [
                        { "DataLakePrincipalIdentifier": "arn:aws:iam::111122223333:user/admin" },
                    ],
                },
            }),
        ),
        (
            "GrantPermissions",
            json!({
                "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                "Resource": { "Database": { "Name": "sales" } },
                "Permissions": ["ALL"],
            }),
        ),
        (
            "RevokePermissions",
            json!({
                "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                "Resource": { "Database": { "Name": "sales" } },
                "Permissions": ["ALL"],
            }),
        ),
        (
            "ListPermissions",
            json!({ "Resource": { "Database": { "Name": "sales" } } }),
        ),
        (
            "BatchGrantPermissions",
            json!({
                "Entries": [{
                    "Id": "one",
                    "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                    "Resource": { "Database": { "Name": "sales" } },
                    "Permissions": ["ALL"],
                }],
            }),
        ),
        (
            "BatchRevokePermissions",
            json!({
                "Entries": [{
                    "Id": "one",
                    "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                    "Resource": { "Database": { "Name": "sales" } },
                    "Permissions": ["ALL"],
                }],
            }),
        ),
    ]
}

#[tokio::test]
async fn an_operation_that_takes_a_catalog_id_refuses_one_that_states_nothing() {
    let router = crate::glue_catalog::emulator_with_catalog(&[("sales", &["orders"])]).await;

    for (operation, body) in catalog_id_requests() {
        for (form, blank) in BLANK_FORMS {
            let mut request = body.clone();
            request["CatalogId"] = json!(blank);
            let case = format!("{operation} with a CatalogId of {form}");
            refused(&router, &case, operation, &request, "CatalogId").await;
        }

        // The same call with the member LEFT OUT takes the documented account-id default,
        // so it is never told the catalog states nothing.
        let case = format!("{operation} with no CatalogId");
        not_refused_for(&router, &case, operation, &body, "CatalogId").await;
    }
}

#[tokio::test]
async fn a_data_cells_filter_call_refuses_an_identity_member_that_states_nothing() {
    let catalog = account_catalog();
    let router = emulator();

    // The filter the reads and the delete address, stored first so a refusal below cannot be
    // the absence of the filter itself.
    let stored = json!({
        "TableCatalogId": catalog,
        "DatabaseName": "sales",
        "TableName": "orders",
        "Name": "eu-only",
        "ColumnNames": ["order_id"],
        "RowFilter": { "AllRowsWildcard": {} },
    });
    let (status, payload) =
        call(&router, "CreateDataCellsFilter", &json!({ "TableData": stored })).await;
    assert_eq!(
        status, 200,
        "case \"seed\": expected the create to answer 200, got {status} {payload:?}"
    );

    // The four members ONE filter is identified by, every one of which has to state
    // something: `DataCellsFilter`'s own members are all `@required`
    // (`smithy_query(query="shape",shape="DataCellsFilter")`).
    let identity = ["TableCatalogId", "DatabaseName", "TableName", "Name"];

    for member in identity {
        for (form, blank) in BLANK_FORMS {
            // The write takes the whole filter in one `TableData` member …
            let mut table_data = json!({
                "TableCatalogId": catalog,
                "DatabaseName": "sales",
                "TableName": "orders",
                "Name": "new-filter",
                "ColumnNames": ["order_id"],
                "RowFilter": { "AllRowsWildcard": {} },
            });
            table_data[member] = json!(blank);
            for operation in ["CreateDataCellsFilter", "UpdateDataCellsFilter"] {
                let case = format!("{operation} whose TableData states {member} as {form}");
                refused(
                    &router,
                    &case,
                    operation,
                    &json!({ "TableData": table_data }),
                    member,
                )
                .await;
            }

            // … and the read and the delete take the same four as request members of their
            // own.
            let mut addressed = json!({
                "TableCatalogId": catalog,
                "DatabaseName": "sales",
                "TableName": "orders",
                "Name": "eu-only",
            });
            addressed[member] = json!(blank);
            for operation in ["GetDataCellsFilter", "DeleteDataCellsFilter"] {
                let case = format!("{operation} stating {member} as {form}");
                refused(&router, &case, operation, &addressed, member).await;
            }
        }
    }

    // And the filter the blanks addressed is still there, read back through the operation
    // that reports one: nothing above was served as a write or a delete.
    let addressed = json!({
        "TableCatalogId": catalog,
        "DatabaseName": "sales",
        "TableName": "orders",
        "Name": "eu-only",
    });
    let (status, payload) = call(&router, "GetDataCellsFilter", &addressed).await;
    assert_eq!(
        status, 200,
        "case \"the stored filter after the refusals\": expected 200, got {status} {payload:?}"
    );
    let reported = payload
        .get("DataCellsFilter")
        .and_then(|filter| filter.get("Name"))
        .and_then(Value::as_str);
    assert_eq!(
        reported,
        Some("eu-only"),
        "case \"the stored filter after the refusals\": expected the stored filter, got \
         {payload:?}"
    );
}

#[tokio::test]
async fn a_call_whose_resource_states_a_blank_identifier_is_refused() {
    let catalog = account_catalog();
    let router = crate::glue_catalog::emulator_with_catalog(&[("sales", &["orders"])]).await;

    // (case, the member the refusal must name, the `Resource` the request names). One per
    // kind of resource the twelve-way choice carries an identifier for, so the rule is not
    // read as being about tables alone.
    let resources: Vec<(&str, &str, Value)> = vec![
        (
            "a table whose catalog states nothing",
            "CatalogId",
            json!({ "Table": { "CatalogId": " ", "DatabaseName": "sales", "Name": "orders" } }),
        ),
        (
            "a table whose database states nothing",
            "DatabaseName",
            json!({ "Table": { "CatalogId": catalog, "DatabaseName": "\t", "Name": "orders" } }),
        ),
        (
            "a database whose name states nothing",
            "Name",
            json!({ "Database": { "CatalogId": catalog, "Name": " " } }),
        ),
        (
            "a catalog whose id states nothing",
            "Id",
            json!({ "Catalog": { "Id": "  " } }),
        ),
        (
            "columns of a table whose name states nothing",
            "Name",
            json!({
                "TableWithColumns": {
                    "CatalogId": catalog,
                    "DatabaseName": "sales",
                    "Name": " ",
                    "ColumnNames": ["order_id"],
                },
            }),
        ),
        (
            "an LF-tag whose key states nothing",
            "TagKey",
            json!({ "LFTag": { "CatalogId": catalog, "TagKey": " ", "TagValues": ["dev"] } }),
        ),
        (
            "a data location whose ARN states nothing",
            "ResourceArn",
            json!({ "DataLocation": { "CatalogId": catalog, "ResourceArn": " " } }),
        ),
        (
            "a filter whose table states nothing",
            "TableName",
            json!({
                "DataCellsFilter": {
                    "TableCatalogId": catalog,
                    "DatabaseName": "sales",
                    "TableName": " ",
                    "Name": "eu-only",
                },
            }),
        ),
    ];

    for (case, member, resource) in &resources {
        // Every operation that takes a `Resource` reads it the same way: the writes, the
        // listing that narrows by one, and the analysis of what a principal holds on one.
        for (operation, body) in [
            (
                "GrantPermissions",
                json!({
                    "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                    "Resource": resource,
                    "Permissions": ["ALL"],
                }),
            ),
            (
                "RevokePermissions",
                json!({
                    "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                    "Resource": resource,
                    "Permissions": ["ALL"],
                }),
            ),
            ("ListPermissions", json!({ "Resource": resource })),
            (
                "AnalyzeAccess",
                json!({
                    "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
                    "Resource": resource,
                }),
            ),
        ] {
            let case = format!("{operation} on {case}");
            refused(&router, &case, operation, &body, member).await;
        }
    }

    // The served counterpart: a table named WITHOUT a catalog takes the documented
    // account-id default on these operations, so the grant is recorded and the listing
    // reports it under the caller's own catalog.
    let on_table = json!({ "Table": { "DatabaseName": "sales", "Name": "orders" } });
    let (status, payload) = call(
        &router,
        "GrantPermissions",
        &json!({
            "Principal": { "DataLakePrincipalIdentifier": "IAM_ALLOWED_PRINCIPALS" },
            "Resource": on_table,
            "Permissions": ["SELECT"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a grant on a table named without a catalog\": expected 200, got {status} \
         {payload:?}"
    );
    let (status, payload) = call(
        &router,
        "ListPermissions",
        &json!({
            "Resource": {
                "Table": { "CatalogId": catalog, "DatabaseName": "sales", "Name": "orders" },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the grant read back under the caller's catalog\": expected 200, got {status} \
         {payload:?}"
    );
    let holds_select = payload
        .get("PrincipalResourcePermissions")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry
                    .get("Permissions")
                    .and_then(Value::as_array)
                    .is_some_and(|permissions| permissions.iter().any(|held| held == "SELECT"))
            })
        });
    assert!(
        holds_select,
        "case \"the grant read back under the caller's catalog\": expected the SELECT grant \
         to be reported, got {payload:?}"
    );
}
