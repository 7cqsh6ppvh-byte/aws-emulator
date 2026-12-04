// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteImageBuilder` over the wire.
//!
//! Every case drives the awsJson1_1 front door through the shared
//! [`Emulator`](crate::stack_fleet_lifecycle::Emulator) harness, so what is exercised is the
//! dispatch → deserialize → handle → serialize walk.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than over one recorded
//! request:
//!
//! * "deletes the specified image builder and releases the capacity": the delete takes the
//!   builder away, so a later `DescribeImageBuilders` no longer reports it and a second
//!   delete of the same name is refused;
//! * the delete reports the builder it took away, in `DELETING` — the state of a builder
//!   being removed — while every other member it reports is the record as it stood;
//! * a name this account holds no builder under is `ResourceNotFoundException` (HTTP 404)
//!   with AWS's sentence for that refusal class, and nothing else in the store moves;
//! * whatever state the builder is in — still coming up, up, or stopped — the delete takes
//!   it away: nothing in the store survives it.

use serde_json::{json, Value};

use crate::images::catalog;
use crate::not_found_refusal_status::REFUSAL_STATUS;
use crate::refusal_messages::{not_found_sentence, refusal};
use crate::stack_fleet_lifecycle::Emulator;

/// The words AWS's refusal sentences use for an image builder, read from the crate so the
/// test tracks the constant rather than a copy of its value.
const BUILDER_KIND: &str =
    service_com_amazonaws_appstream_photonadminproxyservice::state::IMAGE_BUILDER_KIND;

/// The `ImageBuilderState` a delete reports the builder it removed in, and the one a freshly
/// created builder is still in — read from the crate for the same reason.
const STATE_DELETING: &str =
    service_com_amazonaws_appstream_photonadminproxyservice::state::IMAGE_BUILDER_STATE_DELETING;
const STATE_PENDING: &str =
    service_com_amazonaws_appstream_photonadminproxyservice::state::IMAGE_BUILDER_STATE_PENDING;

/// The name of one image the seeded catalog holds, which a builder is launched from.
async fn an_image(emulator: &Emulator) -> String {
    catalog(emulator)
        .await
        .first()
        .and_then(|image| image["Name"].as_str().map(ToString::to_string))
        .expect("the seeded catalog publishes at least one base image")
}

/// Create one builder and answer the record the create reported.
async fn create(emulator: &Emulator, case: &str, name: &str, image: &str, instance: &str) -> Value {
    let created = emulator
        .ok(
            case,
            "CreateImageBuilder",
            json!({ "Name": name, "ImageName": image, "InstanceType": instance }),
        )
        .await;
    created
        .get("ImageBuilder")
        .unwrap_or_else(|| panic!("case {case:?}: expected an ImageBuilder, got {created}"))
        .clone()
}

/// The builders one `DescribeImageBuilders` of the whole store reports, by name.
async fn held(emulator: &Emulator, case: &str) -> Vec<String> {
    let payload = emulator.ok(case, "DescribeImageBuilders", json!({})).await;
    payload
        .get("ImageBuilders")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|builder| builder["Name"].as_str().map(ToString::to_string))
        .collect()
}

/// One row: a builder name, the instance type it is launched on, and what is done to it
/// before the delete — the rows differ along the state the builder is in when the delete
/// reaches it, and along the shape of the name.
struct Row {
    case: &'static str,
    name: &'static str,
    instance_type: &'static str,
    /// The operation driven between the create and the delete, where the row drives one:
    /// `StopImageBuilder` leaves the builder on its way to having no instance.
    before: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a builder still coming up",
            name: "builder",
            instance_type: "stream.standard.small",
            before: None,
        },
        Row {
            case: "a builder whose instance is being terminated",
            name: "Mixed.Case_builder-9",
            instance_type: "stream.compute.xlarge",
            before: Some("StopImageBuilder"),
        },
        Row {
            case: "a builder whose name is digits alone",
            name: "0123456789",
            instance_type: "stream.memory.2xlarge",
            before: None,
        },
    ]
}

/// The delete takes the builder away and reports the record it removed, whatever state the
/// builder was in — and the store holds nothing under that name afterwards.
#[tokio::test]
async fn delete_removes_the_builder_and_reports_the_record_it_took_away() {
    for row in rows() {
        let emulator = Emulator::new();
        let image = an_image(&emulator).await;
        let case = row.case;
        let created = create(&emulator, case, row.name, &image, row.instance_type).await;
        if let Some(operation) = row.before {
            emulator
                .ok(case, operation, json!({ "Name": row.name }))
                .await;
        }

        let deleted = emulator
            .ok(case, "DeleteImageBuilder", json!({ "Name": row.name }))
            .await;
        let reported = deleted
            .get("ImageBuilder")
            .unwrap_or_else(|| panic!("case {case:?}: expected an ImageBuilder, got {deleted}"));
        assert_eq!(
            reported["Name"].as_str(),
            Some(row.name),
            "case {case:?}: expected the deleted builder's own name, got {reported}"
        );
        assert_eq!(
            reported["State"].as_str(),
            Some(STATE_DELETING),
            "case {case:?}: expected the removed builder reported {STATE_DELETING}, got {reported}"
        );
        // Everything but the state is the record as it stood: the ARN, the image it was
        // launched from, the instance type and the platform the create resolved.
        for member in ["Arn", "ImageArn", "InstanceType", "Platform"] {
            assert_eq!(
                reported[member], created[member],
                "case {case:?}: expected {member} unchanged by the delete, got {reported}"
            );
        }

        assert!(
            held(&emulator, case).await.is_empty(),
            "case {case:?}: expected no builder left in the store, got {:?}",
            held(&emulator, case).await
        );
        let message = refusal(
            &emulator,
            case,
            "DescribeImageBuilders",
            json!({ "Names": [row.name] }),
            REFUSAL_STATUS,
            "ResourceNotFoundException",
        )
        .await;
        assert_eq!(
            message,
            not_found_sentence(BUILDER_KIND, row.name),
            "case {case:?}: expected AWS's not-found sentence for the removed builder"
        );
    }
}

/// A name no builder is held under is refused, and the delete changes nothing: the builders
/// the store does hold are all still there.
#[tokio::test]
async fn a_name_no_builder_is_held_under_is_refused_and_removes_nothing() {
    let emulator = Emulator::new();
    let image = an_image(&emulator).await;
    let case = "a sibling builder stays";
    create(&emulator, case, "kept", &image, "stream.standard.small").await;

    // The rows differ along the shape of the name asked for: one never created, one that
    // differs from the held name only in case, and one already deleted.
    for absent in ["absent", "KEPT", "kept.2"] {
        let message = refusal(
            &emulator,
            absent,
            "DeleteImageBuilder",
            json!({ "Name": absent }),
            REFUSAL_STATUS,
            "ResourceNotFoundException",
        )
        .await;
        assert_eq!(
            message,
            not_found_sentence(BUILDER_KIND, absent),
            "case {absent:?}: expected AWS's not-found sentence for an absent builder"
        );
        assert_eq!(
            held(&emulator, absent).await,
            vec!["kept".to_string()],
            "case {absent:?}: expected the refusal to remove nothing"
        );
    }

    // And the builder that IS held is still the record the create left: the refusals above
    // moved nothing on it.
    let payload = emulator
        .ok(case, "DescribeImageBuilders", json!({ "Names": ["kept"] }))
        .await;
    assert_eq!(
        payload.pointer("/ImageBuilders/0/State").and_then(Value::as_str),
        Some(STATE_PENDING),
        "case {case:?}: expected the held builder still coming up, got {payload}"
    );

    // A second delete of a name the first delete took away is the same refusal.
    emulator
        .ok(case, "DeleteImageBuilder", json!({ "Name": "kept" }))
        .await;
    let message = refusal(
        &emulator,
        case,
        "DeleteImageBuilder",
        json!({ "Name": "kept" }),
        REFUSAL_STATUS,
        "ResourceNotFoundException",
    )
    .await;
    assert_eq!(
        message,
        not_found_sentence(BUILDER_KIND, "kept"),
        "case {case:?}: expected the second delete of one name to be the not-found refusal"
    );
}
