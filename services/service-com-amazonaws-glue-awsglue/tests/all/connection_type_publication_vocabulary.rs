// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VOCABULARY a connection type is published in: the vendor id of
//! its connector and the category tokens a caller filters the listing by.
//!
//! The rule under test: a connection type's publication is the catalog's own data about that
//! type, in the form the catalog publishes it — `Vendor` is the vendor id of the connector,
//! which for every connector the service itself ships is the connection type's own name, and
//! each entry of `Categories` ("categories help users filter and find appropriate connection
//! types based on their use cases", `ConnectionTypeBrief$Categories`) is one TOKEN of the
//! catalog's filtering vocabulary rather than a rendered label, so it is one word of
//! upper-case text. A listing of the types and a read of ONE type publish the same values,
//! because both are composed from that one catalog record.
//!
//! The suites are tables whose rows differ along what the rule generalises over: the family a
//! type is reached by (a SaaS source read over the vendor's REST API, a relational engine
//! reached over JDBC, a store reached by a JDBC URL the caller writes, a document store, a
//! record stream, a file transfer endpoint, an Amazon Web Services service, a VPC path that
//! reaches no source, a connector the customer subscribes to, and the two engines a catalog
//! view's SQL is validated against), and they span types the issue that filed this rule cited
//! and types it did not. The vocabulary assertions then run over EVERY type the service
//! serves, which is where a type with a hand-written row of its own cannot hide.
//!
//! Members read: `ConnectionTypeBrief$Vendor` and `$Categories` of `ListConnectionTypes`, and
//! the same two of a `DescribeConnectionType` read
//! (`smithy_query shape=ConnectionTypeBrief`).

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::ops::types::CONNECTION_TYPE_VALUES;
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok, string_list};

/// One row of the vocabulary table: a connection type and the category token the way it is
/// reached puts it in.
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The type read.
    connection_type: &'static str,
    /// The one category token both reads must publish for it.
    category: &'static str,
}

/// One row per family the catalog reaches a source by, each a type of that family: the two
/// the recorded listing was filed about (a SaaS source) and one of every other kind.
const ROWS: &[Row] = &[
    Row {
        case: "a SaaS source read over the vendor's REST API",
        connection_type: "SAPODATA",
        category: "SAAS",
    },
    Row {
        case: "another SaaS source, reached with a vendor token",
        connection_type: "DATADOG",
        category: "SAAS",
    },
    Row {
        case: "a relational engine reached over JDBC by host, port and database",
        connection_type: "POSTGRESQL",
        category: "DATABASE",
    },
    Row {
        case: "a store reached by a JDBC connection URL the caller writes out",
        connection_type: "JDBC",
        category: "DATABASE",
    },
    Row {
        case: "a document store reached by its connection URL",
        connection_type: "MONGODB",
        category: "DATABASE",
    },
    Row {
        case: "a record stream reached by its bootstrap servers",
        connection_type: "KAFKA",
        category: "STREAM",
    },
    Row {
        case: "a file transfer endpoint reached by host and port",
        connection_type: "SFTP",
        category: "FILE_TRANSFER",
    },
    Row {
        case: "an Amazon Web Services service reached with the caller's own identity",
        connection_type: "TIMESTREAM",
        category: "AWS",
    },
    Row {
        case: "a VPC path that carries no data source of its own",
        connection_type: "NETWORK",
        category: "NETWORK",
    },
    Row {
        case: "a connector the customer subscribes to, which brings its own driver",
        connection_type: "MARKETPLACE",
        category: "CUSTOM",
    },
    Row {
        case: "the engine a view's Amazon Redshift dialect is validated against",
        connection_type: "VIEW_VALIDATION_REDSHIFT",
        category: "VIEW_VALIDATION",
    },
    Row {
        case: "the engine a view's Athena dialect is validated against",
        connection_type: "VIEW_VALIDATION_ATHENA",
        category: "VIEW_VALIDATION",
    },
];

/// Read one connection type, which must be answered.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Every brief of the listing, walked page by page so the whole catalog is read however
/// large a page the service serves.
///
/// The walk is BOUNDED: a listing that handed back a continuation token for ever would
/// otherwise hang the suite instead of failing it, so the walk takes at most one call per
/// type the service can serve plus a handful of pages.
async fn listed_briefs(router: &MultiServiceRouter) -> Vec<Value> {
    let mut briefs: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut calls_allowed = CONNECTION_TYPE_VALUES.len() + 16;
    loop {
        let request = match token {
            Some(ref next) => json!({ "NextToken": next }),
            None => json!({}),
        };
        let page = ok(router, "ListConnectionTypes", &request).await;
        briefs.extend(
            page["ConnectionTypes"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
        calls_allowed = calls_allowed.saturating_sub(1);
        assert!(
            calls_allowed > 0,
            "the listing must come to an end: it handed back a continuation token on every one \
             of the calls this walk allows, after {} brief(s)",
            briefs.len()
        );
    }
    briefs
}

/// Whether `category` is written as a token of the catalog's filtering vocabulary: one word
/// of upper-case text, the form the recorded listing publishes (`SAAS`).
fn is_category_token(category: &str) -> bool {
    !category.is_empty()
        && category
            .chars()
            .all(|character| character.is_ascii_uppercase() || character == '_')
}

/// Each row's type is published under the category token of the family it is reached by, and
/// under the vendor id of its connector, by the listing and by the read of that one type
/// alike.
#[tokio::test]
async fn a_types_vendor_and_categories_are_published_in_the_catalogs_own_vocabulary() {
    let router = emulator();
    let briefs = listed_briefs(&router).await;
    for row in ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let brief = briefs
            .iter()
            .find(|brief| brief["ConnectionType"].as_str() == Some(row.connection_type))
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: {} must be listed, got {briefs:?}",
                    row.connection_type
                )
            });
        for (surface, body) in [("the listing", brief), ("the read", &read)] {
            assert_eq!(
                body.get("Vendor").and_then(Value::as_str),
                Some(row.connection_type),
                "case {case}: {surface} publishes the vendor id of the connector, which for a \
                 connector the service ships is the type's own name, got {body}"
            );
            assert_eq!(
                string_list(body, "Categories"),
                vec![row.category.to_string()],
                "case {case}: {surface} publishes the category token of the family the type is \
                 reached by, got {body}"
            );
        }
    }
}

/// And the vocabulary holds for EVERY type the service serves: each brief publishes a vendor
/// id equal to the type's own name and at least one category, every category is a token, and
/// a read of that type publishes the same two values.
#[tokio::test]
async fn every_listed_type_publishes_token_categories_and_its_connectors_vendor_id() {
    let router = emulator();
    let briefs = listed_briefs(&router).await;
    assert!(
        briefs.len() > 1,
        "the listing must report the types the service serves, got {briefs:?}"
    );
    for brief in &briefs {
        let connection_type = brief["ConnectionType"].as_str().unwrap_or_default();
        let case = connection_type;
        assert_eq!(
            brief.get("Vendor").and_then(Value::as_str),
            Some(connection_type),
            "case {case}: a brief publishes the vendor id of its connector, got {brief}"
        );
        let categories = string_list(brief, "Categories");
        assert!(
            !categories.is_empty(),
            "case {case}: a brief publishes the categories the type belongs to, got {brief}"
        );
        for category in &categories {
            assert!(
                is_category_token(category),
                "case {case}: a category is one token of the catalog's vocabulary, got \
                 {category:?} in {brief}"
            );
        }
        let read = describe(&router, connection_type).await;
        assert_eq!(
            read.get("Vendor").and_then(Value::as_str),
            brief.get("Vendor").and_then(Value::as_str),
            "case {case}: the listing and the read publish one vendor id, got {read}"
        );
        assert_eq!(
            string_list(&read, "Categories"),
            categories,
            "case {case}: the listing and the read publish one set of categories, got {read}"
        );
    }
}

/// A type an account REGISTERED is published in the same vocabulary: it is categorised by the
/// way its source is reached, in token form, like a connector the service ships.
#[tokio::test]
async fn a_registered_types_categories_are_published_in_the_same_vocabulary() {
    let case = "a registered REST connection type";
    let router = emulator();
    let registered = "REST-vocabulary-probe";
    ok(
        &router,
        "RegisterConnectionType",
        &json!({
            "ConnectionType": registered,
            "IntegrationType": "REST",
            "Description": "A probe connector registered by this suite.",
            "ConnectionProperties": {
                "Url": {
                    "Name": "Instance URL",
                    "Required": true,
                    "PropertyType": "USER_INPUT",
                    "DefaultValue": "https://api.example.test",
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
            },
        }),
    )
    .await;
    let read = describe(&router, registered).await;
    let categories = string_list(&read, "Categories");
    assert!(
        !categories.is_empty(),
        "case {case}: a registered type is categorised by the way its source is reached, got \
         {read}"
    );
    for category in &categories {
        assert!(
            is_category_token(category),
            "case {case}: a category is one token of the catalog's vocabulary, got {category:?} \
             in {read}"
        );
    }
}
