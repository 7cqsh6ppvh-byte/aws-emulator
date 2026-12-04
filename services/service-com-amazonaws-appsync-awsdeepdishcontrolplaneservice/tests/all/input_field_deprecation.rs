// SPDX-License-Identifier: CC0-1.0

//! The deprecation an INPUT FIELD carries in the JSON a read of its type answers with, end
//! to end over HTTP.
//!
//! One rule is asserted here, over a TABLE spanning the input fields it generalises over
//! rather than the one request that exposed the defect: every member document of a type a
//! read reports in the `JSON` format states its deprecation — a field, an enum value and an
//! input field each carry `isDeprecated`, and the reason beside it when the member is
//! deprecated — so a client reads one deprecation member wherever a type's members are
//! reported, and never has to tell an undeprecated member from one whose deprecation was
//! left out.
//!
//! The rows differ along what the rule generalises over: an input field that carries no
//! directive at all, one carrying an unrelated directive, one deprecated with no reason
//! (which carries GraphQL's own default reason, the one a deprecated field and a deprecated
//! enum value report), one deprecated with a reason, and one that also states a default
//! value — over the type-reference forms an input field names (a name, a non-null name and
//! a list).
//!
//! The deprecation of a FIELD and of an ENUM VALUE is the rule's other half and is pinned
//! by `type_json_rendering`; this suite is the input field's own. Every assertion goes
//! through the router the production emulator mounts.

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;

// The router, the API-creating helper and the type calls are the crate's shared test
// harness, reused rather than copied.
use super::graphql_api_lifecycle::router;
use super::graphql_types::{create_api, create_type, get_type};

/// GraphQL's own reason for a `@deprecated` that states none, which every deprecated
/// member reports.
///
/// Source: the GraphQL specification's `@deprecated(reason: String = "No longer supported")`
/// default, which this service reports for a field and an enum value alike.
const DEFAULT_REASON: &str = "No longer supported";

/// One row: an input field as the definition writes it, and the document the read reports
/// for it.
#[derive(Debug)]
struct Row {
    /// What the row covers, named in every assertion of it.
    label: &'static str,
    /// The input field as the definition writes it.
    stated: &'static str,
    /// The document the read must report for that field.
    reported: Value,
}

/// The table: the directive forms an input field can carry, over the type-reference forms
/// it can name.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "an input field carrying no directive",
            stated: "plain: String",
            reported: json!({
                "name": "plain",
                "type": {"name": "String"},
                "isDeprecated": false,
            }),
        },
        Row {
            label: "a non-null input field carrying an unrelated directive",
            stated: "guarded: ID! @aws_iam",
            reported: json!({
                "name": "guarded",
                "type": {"kind": state::NON_NULL_KIND, "ofType": {"name": "ID"}},
                "isDeprecated": false,
            }),
        },
        Row {
            label: "an input field deprecated with no reason",
            stated: "legacy: Int @deprecated",
            reported: json!({
                "name": "legacy",
                "type": {"name": "Int"},
                "isDeprecated": true,
                "deprecationReason": DEFAULT_REASON,
            }),
        },
        Row {
            label: "a list input field deprecated with a reason",
            stated: "tags: [String] @deprecated(reason: \"use labels\")",
            reported: json!({
                "name": "tags",
                "type": {"kind": state::LIST_KIND, "ofType": {"name": "String"}},
                "isDeprecated": true,
                "deprecationReason": "use labels",
            }),
        },
        Row {
            label: "a deprecated input field that also states a default value",
            stated: "limit: Int = 10 @deprecated(reason: \"use first\")",
            reported: json!({
                "name": "limit",
                "type": {"name": "Int"},
                "defaultValue": "10",
                "isDeprecated": true,
                "deprecationReason": "use first",
            }),
        },
    ]
}

#[tokio::test]
async fn every_input_field_states_its_deprecation() {
    let router = router();
    let api_id = create_api(&router, "input-field-deprecation").await;

    // One input object declaring every row's field, so one read reports them all in the
    // order the definition writes them.
    let fields: Vec<&str> = rows().iter().map(|row| row.stated).collect();
    let definition = format!("input Filter {{\n  {}\n}}\n", fields.join("\n  "));
    let created = create_type(&router, &api_id, &definition, state::SDL_FORMAT).await;
    assert_eq!(
        created.status, 200,
        "case the fixture: expected CreateType 200 for {definition:?}, got {created:?}"
    );

    let read = get_type(&router, &api_id, "Filter", state::JSON_FORMAT).await;
    assert_eq!(
        read.status, 200,
        "case the fixture: expected GetType 200, got {read:?}"
    );
    let document: Value = serde_json::from_str(
        read.body["type"]["definition"]
            .as_str()
            .unwrap_or_default(),
    )
    .unwrap_or_else(|error| {
        panic!("case the fixture: expected a JSON document, got {read:?} ({error})")
    });

    for (index, row) in rows().iter().enumerate() {
        let reported = document["inputFields"][index].clone();
        assert_eq!(
            reported, row.reported,
            "case {:?}: expected {:?}, got {reported:?}",
            row.label, row.reported
        );
    }

    // And the member set is exactly the rows': nothing is reported twice and nothing is
    // dropped.
    assert_eq!(
        document["inputFields"].as_array().map(Vec::len),
        Some(rows().len()),
        "case the whole input object: expected {} input fields, got {:?}",
        rows().len(),
        document["inputFields"]
    );
}

#[tokio::test]
async fn an_undeprecated_input_field_reports_no_reason() {
    let router = router();
    let api_id = create_api(&router, "input-field-deprecation-absent").await;

    let created = create_type(
        &router,
        &api_id,
        "input Plain { name: String }\n",
        state::SDL_FORMAT,
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case the fixture: expected CreateType 200, got {created:?}"
    );

    let read = get_type(&router, &api_id, "Plain", state::JSON_FORMAT).await;
    let document: Value = serde_json::from_str(
        read.body["type"]["definition"]
            .as_str()
            .unwrap_or_default(),
    )
    .unwrap_or_else(|error| {
        panic!("case the fixture: expected a JSON document, got {read:?} ({error})")
    });
    let field = document["inputFields"][0].clone();
    assert_eq!(
        field["isDeprecated"],
        json!(false),
        "case an undeprecated input field: expected isDeprecated false, got {field:?}"
    );
    assert!(
        field["deprecationReason"].is_null(),
        "case an undeprecated input field: expected no reason beside it, got {field:?}"
    );
}
