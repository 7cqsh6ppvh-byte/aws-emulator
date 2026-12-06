// SPDX-License-Identifier: CC0-1.0

//! Two rules of the DataZone emulator, driven end to end over HTTP.
//!
//! 1. A metadata generation run the domain addressed does not hold is a miss worded with
//!    the service's own fixed sentence for its metadata-generation surface, whatever the
//!    store holds elsewhere: a run is a resource OF one domain, so an identifier that
//!    names a run of ANOTHER domain, or that differs from a held run's id in any
//!    character, names no run here — and every operation that resolves a run by id
//!    answers the same 404, the sentence carrying no variable part.
//! 2. A time series form's `content` is an INSTANCE of the form type the form names, so a
//!    post carrying a member that form type does not declare is refused with
//!    `ValidationException` (HTTP 400) naming the form's schema node and an undeclared
//!    member, and the refused call reserves NOTHING — neither the offending form, nor the
//!    other forms the same post listed, nor the idempotency token it carried.
//!
//! The rows differ along what each rule generalises over: for the first, which domain the
//! call is made in, whether the identifier names a run of another domain or is a held id
//! altered, and which operation resolves it; for the second, how many forms the post lists,
//! how many members of the document are undeclared, and whether the post carries a
//! `clientToken`.

use crate::harness::{Answer, Emulator};
use crate::metadata_generation_runs::{asset, cancel, start};
use serde_json::{json, Value};

/// The sentence the service answers a metadata generation run it cannot find with,
/// recorded from AWS: fixed text with no variable part, so it is written out rather than
/// built from the case.
const RECORDED_PREDICTION_MISS: &str = "Requested prediction cannot be found in domain";

/// The form type the SERVICE defines for data quality, whose declared members are
/// `passingPercentage`, `evaluationsCount` and `evaluations`.
const DATA_QUALITY_TYPE: &str = "amazon.datazone.DataQualityResultFormType";

/// The node a data quality form's content document sits at in the schema, as the refusal
/// names it: the form type's name without the `Type` suffix a form TYPE carries over the
/// form's.
const DATA_QUALITY_SCHEMA_NODE: &str = "DataQualityResultForm";

/// The instant the first point of every case carries.
const BASE_INSTANT: i64 = 1_767_225_600;

/// The refusal a content document carrying an undeclared member is due, as AWS words it:
/// `$.`, the schema node, `.`, the member path, then the fixed clause.
fn undeclared_member_message(schema_node: &str, member_path: &str) -> String {
    format!(
        "$.{schema_node}.{member_path}: is not defined in the schema and the schema does not allow additional properties"
    )
}

/// One domain holding one metadata generation run, with the run's minted id.
struct RunDomain {
    domain: String,
    run: String,
}

/// A settled domain with a project, a generated asset and one started run.
async fn domain_with_a_run(dz: &Emulator, name: &str) -> RunDomain {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, &format!("{name} owner")).await;
    let target = asset(
        dz,
        &domain,
        &project,
        "generated asset",
        "amazon.datazone.GlueTableAssetType",
    )
    .await;
    let target_id = target
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let started = start(
        dz,
        &domain,
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": target_id },
            "types": ["BUSINESS_NAMES"],
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's run in {name:?}: expected 200, got {} {:?}",
        started.status, started.body
    );
    RunDomain {
        domain,
        run: started.s("id"),
    }
}

/// `id` with every ASCII letter in the other case: a different identifier of the same
/// shape, since a run is addressed by its id exactly.
fn flipped_case(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else if c.is_ascii_uppercase() {
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect()
}

/// Read one run back.
async fn read_run(dz: &Emulator, domain: &str, run: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/metadata-generation-runs/{run}"),
        None,
    )
    .await
}

#[tokio::test]
async fn a_run_only_another_domain_holds_is_a_prediction_miss_here() {
    let dz = Emulator::new();
    let first = domain_with_a_run(&dz, "prediction-isolation-one").await;
    let second = domain_with_a_run(&dz, "prediction-isolation-two").await;

    for (label, here, there) in [
        ("the first domain", &first, &second),
        ("the second domain", &second, &first),
    ] {
        let mut rows: Vec<(String, String)> = vec![
            (
                "a run id another domain issued".to_string(),
                there.run.clone(),
            ),
            (
                "a held run's id with one more character".to_string(),
                format!("{}0", here.run),
            ),
        ];
        // A minted id carries letters, so flipping their case names another run id of the
        // same shape; a row is only put when the flip really is another identifier.
        let flipped = flipped_case(&here.run);
        if flipped != here.run {
            rows.push(("a held run's id in the other case".to_string(), flipped));
        }

        for (row, identifier) in rows {
            assert_ne!(
                identifier, here.run,
                "case {label:?}/{row:?}: the row must not name the run this domain holds"
            );
            // Every operation that resolves a run BY ID answers the same miss: the cancel
            // and the read beside it.
            let canceled = cancel(&dz, &here.domain, &identifier).await;
            assert_eq!(
                (
                    canceled.status,
                    canceled.error_code.clone(),
                    canceled.s("message")
                ),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    RECORDED_PREDICTION_MISS.to_string()
                ),
                "case {label:?}/{row:?}: canceling {identifier:?} must answer the recorded miss, got {} {:?}",
                canceled.status,
                canceled.body
            );
            let read = read_run(&dz, &here.domain, &identifier).await;
            assert_eq!(
                (read.status, read.error_code.clone(), read.s("message")),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    RECORDED_PREDICTION_MISS.to_string()
                ),
                "case {label:?}/{row:?}: reading {identifier:?} must answer the recorded miss, got {} {:?}",
                read.status,
                read.body
            );
        }

        // The run this domain DOES hold is still served by its own id, so the misses above
        // are about the identifier and not about a domain refusing every run.
        let held = read_run(&dz, &here.domain, &here.run).await;
        assert_eq!(
            (held.status, held.s("id")),
            (200, here.run.clone()),
            "case {label:?}: the run this domain holds must be served, got {} {:?}",
            held.status,
            held.body
        );
    }
}

/// The managed data quality document as a client sends one: the three members the form type
/// declares, with the nested evaluation the user guide documents.
fn quality_document() -> Value {
    json!({
        "evaluations": [{
            "types": ["Completeness"],
            "description": "order_id carries no nulls",
            "details": {},
            "applicableFields": ["order_id"],
            "status": "PASS",
        }],
        "passingPercentage": 100.0,
        "evaluationsCount": 1,
    })
}

/// The data quality document plus `extra` top-level members, as the posted `content`
/// string.
fn quality_content(extra: &[(&str, Value)]) -> String {
    let mut document = quality_document();
    let members = document
        .as_object_mut()
        .expect("the data quality document is an object of members");
    for (name, value) in extra {
        members.insert((*name).to_string(), value.clone());
    }
    document.to_string()
}

/// One `TimeSeriesDataPointFormInput` of a data quality form.
fn form(form_name: &str, timestamp: i64, content: &str) -> Value {
    json!({
        "formName": form_name,
        "typeIdentifier": DATA_QUALITY_TYPE,
        "timestamp": timestamp,
        "content": content,
    })
}

/// Post `forms`, with `client_token` when the case carries one.
async fn post_forms(
    dz: &Emulator,
    points: &str,
    forms: Vec<Value>,
    client_token: Option<&str>,
) -> Answer {
    let mut body = json!({ "forms": forms });
    if let Some(token) = client_token {
        body.as_object_mut()
            .expect("the request body is an object")
            .insert("clientToken".to_string(), json!(token));
    }
    dz.call("POST", points, Some(body)).await
}

/// List one form's series.
async fn list_form(dz: &Emulator, points: &str, form_name: &str) -> Answer {
    dz.call("GET", &format!("{points}?formName={form_name}"), None)
        .await
}

/// The ids a listing or a post reported, in the order it reported them.
fn reported_ids(body: &Value, member: &str) -> Vec<String> {
    body.get(member)
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A settled domain with an asset to import a time series for, answering the URI its data
/// points are posted to and listed from.
async fn asset_time_series(dz: &Emulator) -> String {
    let domain = dz.available_domain("undeclared-form-content").await;
    let project = dz.project(&domain, "form content owner").await;
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "quality checked table",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "the fixture's asset: expected 201, got {} {:?}",
        created.status, created.body
    );
    format!(
        "/v2/domains/{domain}/entities/ASSET/{}/time-series-data-points",
        created.s("id")
    )
}

#[tokio::test]
async fn an_undeclared_content_member_refuses_the_whole_post_and_reserves_nothing() {
    let dz = Emulator::new();
    let points = asset_time_series(&dz).await;
    let declared_only = quality_content(&[]);
    let with_reviewer = quality_content(&[("reviewer", json!("data-steward"))]);
    let reviewer_refusal = undeclared_member_message(DATA_QUALITY_SCHEMA_NODE, "reviewer");

    // A document of the members the form type declares is imported, nested evaluation and
    // all: the schema the type states is what admits it.
    let control = post_forms(
        &dz,
        &points,
        vec![form("quality_control", BASE_INSTANT, &declared_only)],
        None,
    )
    .await;
    assert_eq!(
        control.status, 201,
        "the declared document must be accepted, got {} {:?}",
        control.status, control.body
    );

    // The same document plus one member the form type does not declare is refused against
    // the schema, and the series is the control point alone afterwards.
    let refused = post_forms(
        &dz,
        &points,
        vec![form("quality_control", BASE_INSTANT + 60, &with_reviewer)],
        None,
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
            reviewer_refusal.clone()
        ),
        "a single undeclared member must be refused, got {} {:?}",
        refused.status,
        refused.body
    );
    let listed = list_form(&dz, &points, "quality_control").await;
    assert_eq!(
        reported_ids(&listed.body, "items"),
        reported_ids(&control.body, "forms"),
        "the refused post must leave the control point alone in the series, got {:?}",
        listed.body
    );

    // A post whose OTHER forms are documents the type admits is refused as a whole: the
    // undeclared member is answered before anything is imported, so neither form arrives.
    let mixed = post_forms(
        &dz,
        &points,
        vec![
            form("quality_mixed_ok", BASE_INSTANT, &declared_only),
            form("quality_mixed_bad", BASE_INSTANT, &with_reviewer),
        ],
        None,
    )
    .await;
    assert_eq!(
        (mixed.status, mixed.error_code.clone(), mixed.s("message")),
        (
            400,
            "ValidationException".to_string(),
            reviewer_refusal.clone()
        ),
        "a post listing an undeclared member must be refused as a whole, got {} {:?}",
        mixed.status,
        mixed.body
    );
    for form_name in ["quality_mixed_ok", "quality_mixed_bad"] {
        let after = list_form(&dz, &points, form_name).await;
        assert_eq!(
            (after.status, after.error_code.as_str()),
            (404, "ResourceNotFoundException"),
            "the refused post must import no series for {form_name:?}, got {} {:?}",
            after.status,
            after.body
        );
    }

    // Several undeclared members are one violation: the refusal names an undeclared member
    // of the posted document and nothing else.
    let two_undeclared = quality_content(&[
        ("reviewer", json!("data-steward")),
        ("checkedBy", json!("nightly-job")),
    ]);
    let refused_two = post_forms(
        &dz,
        &points,
        vec![form("quality_two", BASE_INSTANT, &two_undeclared)],
        None,
    )
    .await;
    let named_one = [
        reviewer_refusal.clone(),
        undeclared_member_message(DATA_QUALITY_SCHEMA_NODE, "checkedBy"),
    ];
    assert_eq!(
        (refused_two.status, refused_two.error_code.as_str()),
        (400, "ValidationException"),
        "a document with two undeclared members must be refused, got {} {:?}",
        refused_two.status,
        refused_two.body
    );
    assert!(
        named_one.contains(&refused_two.s("message")),
        "the refusal must name an undeclared member of the document, got {:?}",
        refused_two.body
    );
}

#[tokio::test]
async fn a_post_refused_against_the_schema_reserves_no_idempotency_token() {
    let dz = Emulator::new();
    let points = asset_time_series(&dz).await;
    let declared_only = quality_content(&[]);
    let with_reviewer = quality_content(&[("reviewer", json!("data-steward"))]);
    let token = "retry-after-a-schema-refusal";

    // The refused post stores nothing, which includes the record of its `clientToken`.
    let refused = post_forms(
        &dz,
        &points,
        vec![form("quality_token", BASE_INSTANT, &with_reviewer)],
        Some(token),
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
            undeclared_member_message(DATA_QUALITY_SCHEMA_NODE, "reviewer")
        ),
        "the post carrying a token must still be refused, got {} {:?}",
        refused.status,
        refused.body
    );

    // So the SAME token is free for the corrected document, rather than standing for the
    // post that was never imported.
    let corrected = vec![form("quality_token", BASE_INSTANT, &declared_only)];
    let accepted = post_forms(&dz, &points, corrected.clone(), Some(token)).await;
    assert_eq!(
        accepted.status, 201,
        "the corrected post must be accepted under the same token, got {} {:?}",
        accepted.status, accepted.body
    );
    let imported = reported_ids(&accepted.body, "forms");
    assert_eq!(
        imported.len(),
        1,
        "the accepted post must report the point it imported, got {:?}",
        accepted.body
    );

    // And the token now stands for that post: a replay answers with the point it already
    // imported rather than importing a second one.
    let replay = post_forms(&dz, &points, corrected, Some(token)).await;
    assert_eq!(
        (replay.status, reported_ids(&replay.body, "forms")),
        (201, imported.clone()),
        "the replay must answer with the point already imported, got {} {:?}",
        replay.status,
        replay.body
    );
    let listed = list_form(&dz, &points, "quality_token").await;
    assert_eq!(
        reported_ids(&listed.body, "items"),
        imported,
        "the series must hold the one imported point, got {:?}",
        listed.body
    );
}
