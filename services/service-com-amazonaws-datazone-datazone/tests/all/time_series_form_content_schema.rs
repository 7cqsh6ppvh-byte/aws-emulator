// SPDX-License-Identifier: CC0-1.0

//! The schema check `PostTimeSeriesDataPoints` applies to a form's `content`.
//!
//! The rule under test: a time series form's content document is an INSTANCE of the form
//! type the form names, so a document carrying a member that form type's model does not
//! declare is refused with `ValidationException` (HTTP 400) naming the form's node of the
//! schema and the offending member, and nothing of the refused post is imported — while a
//! document of declared members only is accepted.
//!
//! The rows differ along what the rule generalises over: which form type the point names
//! (two of the ones the service defines in its own namespace and two a caller created,
//! one of them with the `Type` suffix a form type's name carries over the form's), which
//! member is the undeclared one, where it sits among the declared members, and how many
//! declared members stand beside it.

use crate::harness::Emulator;
use serde_json::{json, Value};
// The emulator's own bound on how many forms one post may list, read from the service so a
// drift between it and the bound the wire applies fails here.
use service_com_amazonaws_datazone_datazone::state::MAX_TIME_SERIES_FORMS_PER_POST;

/// The data quality form type the SERVICE defines, whose declared members are
/// `passingPercentage`, `evaluationsCount` and `evaluations`
/// (`crate::managed_form_types` drives the catalog itself).
const DATA_QUALITY_TYPE: &str = "amazon.datazone.DataQualityResultFormType";

/// Another form type the service defines, so the rule is exercised on a type the issue did
/// not cite: its declared members are `catalogId`, `tableName`, `tableDescription`,
/// `sourceLocation` and `region`.
const GLUE_TABLE_TYPE: &str = "amazon.datazone.GlueTableFormType";

/// A form type the CALLER registers, named without the `Type` suffix, so its schema node
/// is its own name.
const OWN_TYPE: &str = "ReadingsForm";

/// A form type the caller registers WITH the suffix a form type's name carries over the
/// name of the form it declares, so its schema node drops it.
const OWN_SUFFIXED_TYPE: &str = "ReadingsExtraFormType";

/// The instant the control point of every case carries.
const BASE_INSTANT: i64 = 1_767_225_600;

/// The fixed text of the refusal, as AWS words a document whose member the schema does not
/// declare: `$.`, the `.` between the schema node and the member path, and this clause.
fn expected_message(schema_node: &str, member_path: &str) -> String {
    format!(
        "$.{schema_node}.{member_path}: is not defined in the schema and the schema does not allow additional properties"
    )
}

/// A settled domain with a project, an asset and the caller's own form types registered.
struct Fixture {
    domain: String,
    asset: String,
}

impl Fixture {
    fn points(&self) -> String {
        format!(
            "/v2/domains/{}/entities/ASSET/{}/time-series-data-points",
            self.domain, self.asset
        )
    }
}

async fn fixture(dz: &Emulator) -> Fixture {
    let domain = dz.available_domain("time-series-content-schema").await;
    let project = dz.project(&domain, "content schema owner").await;
    for (name, model) in [
        (
            OWN_TYPE,
            "structure ReadingsForm {\n    reading: Double\n\n    unit: String\n}",
        ),
        (
            OWN_SUFFIXED_TYPE,
            "structure ReadingsExtraFormType {\n    @amazon.datazone#searchable\n    note: String\n}",
        ),
    ] {
        let created = dz
            .call(
                "POST",
                &format!("/v2/domains/{domain}/form-types"),
                Some(json!({
                    "name": name,
                    "model": { "smithy": model },
                    "owningProjectIdentifier": project,
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "the fixture's form type {name:?}: expected 201, got {} {:?}",
            created.status, created.body
        );
    }
    let asset = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "schema checked table",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        asset.status, 201,
        "the fixture's asset: expected 201, got {} {:?}",
        asset.status, asset.body
    );
    Fixture {
        domain,
        asset: asset.s("id"),
    }
}

/// One row: a content document that carries exactly one member its form type does not
/// declare, and the refusal it is due.
struct UndeclaredCase {
    label: &'static str,
    type_identifier: &'static str,
    /// The node of the schema the refusal names, derived from the form type's name.
    schema_node: &'static str,
    /// The content as posted: a document the form type admits, plus the one member it does
    /// not declare.
    content: String,
    /// The same document with that member removed, which the form type does admit.
    accepted_content: String,
    /// The member the refusal must name.
    undeclared: &'static str,
}

fn undeclared_cases() -> Vec<UndeclaredCase> {
    vec![
        UndeclaredCase {
            label: "a stray member beside the data quality members",
            type_identifier: DATA_QUALITY_TYPE,
            schema_node: "DataQualityResultForm",
            content: json!({
                "passingPercentage": 98.5,
                "evaluationsCount": 2,
                "reviewer": "data-steward",
            })
            .to_string(),
            accepted_content: json!({ "passingPercentage": 98.5, "evaluationsCount": 2 })
                .to_string(),
            undeclared: "reviewer",
        },
        UndeclaredCase {
            label: "the only member of the document is undeclared",
            type_identifier: DATA_QUALITY_TYPE,
            schema_node: "DataQualityResultForm",
            content: json!({ "passed": 12 }).to_string(),
            accepted_content: json!({}).to_string(),
            undeclared: "passed",
        },
        UndeclaredCase {
            label: "a declared member spelled with another case",
            type_identifier: DATA_QUALITY_TYPE,
            schema_node: "DataQualityResultForm",
            content: json!({ "EvaluationsCount": 1 }).to_string(),
            accepted_content: json!({ "evaluationsCount": 1 }).to_string(),
            undeclared: "EvaluationsCount",
        },
        UndeclaredCase {
            label: "another form type the service defines",
            type_identifier: GLUE_TABLE_TYPE,
            schema_node: "GlueTableForm",
            content: json!({
                "catalogId": "catalog",
                "tableName": "orders",
                "partitionKeys": "order_date",
            })
            .to_string(),
            accepted_content: json!({ "catalogId": "catalog", "tableName": "orders" }).to_string(),
            undeclared: "partitionKeys",
        },
        UndeclaredCase {
            label: "a form type the caller registered",
            type_identifier: OWN_TYPE,
            schema_node: "ReadingsForm",
            content: json!({ "reading": 1.5, "unit": "C", "sensor": "probe-1" }).to_string(),
            accepted_content: json!({ "reading": 1.5, "unit": "C" }).to_string(),
            undeclared: "sensor",
        },
        UndeclaredCase {
            label: "a caller's form type whose name carries the Type suffix",
            type_identifier: OWN_SUFFIXED_TYPE,
            schema_node: "ReadingsExtraForm",
            content: json!({ "note": "nightly", "author": "ops" }).to_string(),
            accepted_content: json!({ "note": "nightly" }).to_string(),
            undeclared: "author",
        },
    ]
}

/// The data point ids a listing of `form_name` reports, newest first.
async fn listed_ids(dz: &Emulator, points: &str, form_name: &str) -> Vec<String> {
    let listed = dz
        .call("GET", &format!("{points}?formName={form_name}"), None)
        .await;
    assert_eq!(
        listed.status, 200,
        "listing the form {form_name:?}: expected 200, got {} {:?}",
        listed.status, listed.body
    );
    listed
        .body
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Post one form, as a client does.
async fn post(
    dz: &Emulator,
    points: &str,
    form_name: &str,
    type_identifier: &str,
    timestamp: i64,
    content: &str,
) -> crate::harness::Answer {
    dz.call(
        "POST",
        points,
        Some(json!({
            "forms": [{
                "formName": form_name,
                "typeIdentifier": type_identifier,
                "timestamp": timestamp,
                "content": content,
            }],
        })),
    )
    .await
}

#[tokio::test]
async fn a_content_member_the_form_type_does_not_declare_is_refused_and_nothing_is_imported() {
    let dz = Emulator::new();
    let fx = fixture(&dz).await;
    let points = fx.points();

    for (index, case) in undeclared_cases().into_iter().enumerate() {
        let form_name = format!("schema_case_{index}");

        // A control point of the SAME form, whose content the form type admits: it is what
        // the series must still hold after the refusal.
        let control = post(
            &dz,
            &points,
            &form_name,
            case.type_identifier,
            BASE_INSTANT,
            &case.accepted_content,
        )
        .await;
        assert_eq!(
            control.status, 201,
            "case {:?}: a document of declared members only must be accepted, got {} {:?}",
            case.label, control.status, control.body
        );
        let control_ids = listed_ids(&dz, &points, &form_name).await;
        assert_eq!(
            control_ids.len(),
            1,
            "case {:?}: the control post must leave one point in the series, got {control_ids:?}",
            case.label
        );

        // The same post with the undeclared member is refused against the schema.
        let refused = post(
            &dz,
            &points,
            &form_name,
            case.type_identifier,
            BASE_INSTANT + 60,
            &case.content,
        )
        .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code.clone(),
                refused.s("message")
            ),
            (
                400,
                "ValidationException".to_string(),
                expected_message(case.schema_node, case.undeclared)
            ),
            "case {:?}: posting {} must be refused against the schema, got {} {:?}",
            case.label,
            case.content,
            refused.status,
            refused.body
        );

        // The refused post imported NOTHING: the series is the control point alone.
        let after = listed_ids(&dz, &points, &form_name).await;
        assert_eq!(
            after, control_ids,
            "case {:?}: the refused post must import nothing, got {after:?}",
            case.label
        );

        // And the same point with the undeclared member removed is accepted, so the
        // refusal was about that member and not about the post.
        let corrected = post(
            &dz,
            &points,
            &form_name,
            case.type_identifier,
            BASE_INSTANT + 60,
            &case.accepted_content,
        )
        .await;
        assert_eq!(
            corrected.status, 201,
            "case {:?}: the corrected document must be accepted, got {} {:?}",
            case.label, corrected.status, corrected.body
        );
        let corrected_ids = listed_ids(&dz, &points, &form_name).await;
        assert_eq!(
            corrected_ids.len(),
            2,
            "case {:?}: the corrected post must be the second point of the series, got {corrected_ids:?}",
            case.label
        );
    }
}

#[tokio::test]
async fn a_post_lists_at_most_the_forms_the_emulator_resolves_in_one_call() {
    let dz = Emulator::new();
    let fx = fixture(&dz).await;
    let points = fx.points();
    let form_name = "bounded_post";

    // Resolving one form reads its form type's model and parses its content, so how many
    // forms ONE call may list is bounded: the bound itself is accepted, one form past it
    // is refused with the quota error the operation models, and the refused call imports
    // nothing.
    let forms = |count: usize| -> Value {
        json!({
            "forms": (0..count)
                .map(|index| json!({
                    "formName": form_name,
                    "typeIdentifier": DATA_QUALITY_TYPE,
                    "timestamp": BASE_INSTANT + index as i64,
                    "content": json!({ "evaluationsCount": index }).to_string(),
                }))
                .collect::<Vec<Value>>(),
        })
    };

    let refused = dz
        .call("POST", &points, Some(forms(MAX_TIME_SERIES_FORMS_PER_POST + 1)))
        .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (402, "ServiceQuotaExceededException"),
        "one form past the bound must be refused, got {} {:?}",
        refused.status,
        refused.body
    );
    // Nothing was imported: a form the entity has no series for is a miss, not an empty
    // listing.
    let listed = dz
        .call("GET", &format!("{points}?formName={form_name}"), None)
        .await;
    assert_eq!(
        (listed.status, listed.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "the refused post must import nothing, got {} {:?}",
        listed.status,
        listed.body
    );

    let accepted = dz
        .call("POST", &points, Some(forms(MAX_TIME_SERIES_FORMS_PER_POST)))
        .await;
    assert_eq!(
        accepted.status, 201,
        "a post of exactly the bound must be accepted, got {} {:?}",
        accepted.status, accepted.body
    );
    assert_eq!(
        accepted
            .body
            .get("forms")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(MAX_TIME_SERIES_FORMS_PER_POST),
        "the accepted post must report one imported form per form it listed, got {:?}",
        accepted.body
    );
    let listed_after = dz
        .call("GET", &format!("{points}?formName={form_name}"), None)
        .await;
    assert_eq!(
        listed_after.status, 200,
        "the imported series must be listable afterwards, got {} {:?}",
        listed_after.status, listed_after.body
    );
    assert!(
        !listed_ids(&dz, &points, form_name).await.is_empty(),
        "the accepted post must leave points in the series"
    );
}

#[tokio::test]
async fn a_document_the_form_type_declares_is_imported_whatever_subset_it_carries() {
    let dz = Emulator::new();
    let fx = fixture(&dz).await;
    let points = fx.points();

    // The rows differ along how much of the declared member set the document carries: all
    // of it, one member, none at all, and a document that is not an object of members —
    // which this service has no recorded refusal for and so leaves to the rest of the
    // form's resolution.
    let accepted: Vec<(&str, &str, String)> = vec![
        (
            "every declared member",
            DATA_QUALITY_TYPE,
            json!({
                "passingPercentage": 100,
                "evaluationsCount": 3,
                "evaluations": [{ "description": "nulls" }],
            })
            .to_string(),
        ),
        (
            "one declared member",
            DATA_QUALITY_TYPE,
            json!({ "evaluationsCount": 1 }).to_string(),
        ),
        ("no members at all", DATA_QUALITY_TYPE, json!({}).to_string()),
        (
            "both declared members of a caller's own type",
            OWN_TYPE,
            json!({ "reading": 2.5, "unit": "C" }).to_string(),
        ),
        (
            "a content that is not a document of members",
            DATA_QUALITY_TYPE,
            "a reading".to_string(),
        ),
    ];

    for (index, (label, type_identifier, content)) in accepted.into_iter().enumerate() {
        let form_name = format!("accepted_case_{index}");
        let posted = post(
            &dz,
            &points,
            &form_name,
            type_identifier,
            BASE_INSTANT + index as i64,
            &content,
        )
        .await;
        assert_eq!(
            posted.status, 201,
            "case {label:?}: posting {content} must be accepted, got {} {:?}",
            posted.status, posted.body
        );
        let ids = listed_ids(&dz, &points, &form_name).await;
        assert_eq!(
            ids.len(),
            1,
            "case {label:?}: the accepted post must be in the series, got {ids:?}"
        );
    }
}
