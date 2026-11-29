// SPDX-License-Identifier: CC0-1.0

//! A tiering selection's transition day count outside the published span is refused with
//! this service's OWN sentence.
//!
//! The rule under test: `TieringDownSettingsInDays` must fall inside the span the model
//! declares for it (`@range` 60..=36500, "must be a positive integer between 60 and 36500
//! days"), and a body carrying one outside that span — on either side, in any selection of
//! the list, on the create or on the update — is refused with HTTP 400
//! `InvalidParameterValueException` carrying ONE fixed sentence that names the member and
//! the span's two limits and nothing of the request: no member PATH inside the request and
//! no echo of the submitted value. Nothing is stored or rewritten either way, so the name
//! stays unknown to the read after a refused create and keeps its stored body after a
//! refused update.
//!
//! Every case drives real HTTP through the router; the harness is the shared one in
//! `vault_and_backup_job.rs` and the tiering request builders are
//! `tiering_configuration.rs`'s.

use serde_json::{json, Value};

use crate::tiering_configuration::{
    create_body, create_tiering, get_tiering, selection, MAX_TIERING_DAYS, MIN_TIERING_DAYS,
    NOT_FOUND,
};
use crate::tiering_configuration_update::{read_configuration, update_body, update_tiering};
use crate::vault_and_backup_job::{create_vault, error_code, router, string_at};

/// The sentence this service states for a day count outside the span: fixed text naming the
/// member and the two limits, with no request path and no submitted value — which is why it
/// can be asserted verbatim.
const DAYS_MESSAGE: &str = "Invalid TieringDownSettingsInDays. Days must be between 60 and 36500";

/// The vault the configurations in this suite apply to.
const VAULT: &str = "tiering-span-vault";

/// Day counts outside the published span: each end stepped one past, the value the recorded
/// client sent, zero and a negative count.
fn outside_the_span() -> Vec<(&'static str, i64)> {
    vec![
        ("one day below the floor", MIN_TIERING_DAYS - 1),
        ("half the floor", MIN_TIERING_DAYS / 2),
        ("no days at all", 0),
        ("a negative day count", -60),
        ("one day past the ceiling", MAX_TIERING_DAYS + 1),
        ("far past the ceiling", 1_000_000),
    ]
}

/// A create carrying a day count outside the span is refused with the fixed sentence, and
/// stores nothing: the read of the name it asked for still answers the not-found refusal.
#[tokio::test]
async fn a_create_outside_the_span_is_refused_and_stores_nothing() {
    let mut answers: Vec<(&str, u16, Value)> = Vec::new();
    for (case, days) in outside_the_span() {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let name = "tier_outside_span";
        let (status, refused) = create_tiering(
            &router,
            &create_body(name, VAULT, json!([selection(json!(["*"]), days)])),
        )
        .await;
        assert_refusal(case, status, &refused);
        assert!(
            !string_at(&refused, "Message").contains("tieringConfiguration."),
            "case {case:?}: the refusal must not quote a path inside the request, got \
             {refused:?}"
        );

        let (status, read) = get_tiering(&router, name).await;
        assert_eq!(
            (status, error_code(&read).as_str(), string_at(&read, "Message").as_str()),
            (400, "ResourceNotFoundException", NOT_FOUND),
            "case {case:?}: a refused create must store nothing, got {status} {read:?}"
        );
        answers.push((case, status, refused));
    }

    // One sentence for the whole class: every row answers the same bytes.
    let (first_case, _, first_body) = &answers[0];
    for (case, _, body) in &answers[1..] {
        assert_eq!(
            body, first_body,
            "case {case:?}: every day-count refusal must answer what {first_case:?} answered, \
             got {body:?}"
        );
    }
}

/// The same rule on the UPDATE: the refusal is the same sentence, and the configuration the
/// name already addresses keeps the body it was stored with.
#[tokio::test]
async fn an_update_outside_the_span_is_refused_and_rewrites_nothing() {
    for (case, days) in outside_the_span() {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let name = "tier_update_span";
        let stored_selections = json!([selection(json!(["*"]), MIN_TIERING_DAYS)]);
        let (status, created) = create_tiering(
            &router,
            &create_body(name, VAULT, stored_selections.clone()),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup {case:?}: CreateTieringConfiguration must succeed, got {status} {created:?}"
        );
        let (_, before) = read_configuration(&router, name).await;

        let (status, refused) = update_tiering(
            &router,
            name,
            &update_body(VAULT, json!([selection(json!(["*"]), days)])),
        )
        .await;
        assert_refusal(case, status, &refused);

        let (_, after) = read_configuration(&router, name).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused update must leave the stored configuration standing, got \
             {after:?} after {before:?}"
        );
    }
}

/// A list of selections is judged as a whole: a day count outside the span in ANY position
/// of it earns the same refusal, so the refusal cannot depend on which selection carried it.
#[tokio::test]
async fn any_selection_of_the_list_earns_the_same_refusal() {
    let bucket = "arn:aws:s3:::demo-bucket";
    let other = "arn:aws:s3:::other-bucket";
    let rows: Vec<(&str, Value)> = vec![
        (
            "the first of two selections",
            json!([
                selection(json!([bucket]), MIN_TIERING_DAYS - 1),
                selection(json!([other]), MIN_TIERING_DAYS),
            ]),
        ),
        (
            "the second of two selections",
            json!([
                selection(json!([bucket]), MAX_TIERING_DAYS),
                selection(json!([other]), MAX_TIERING_DAYS + 1),
            ]),
        ),
        (
            "both selections",
            json!([
                selection(json!([bucket]), 1),
                selection(json!([other]), MAX_TIERING_DAYS + 10),
            ]),
        ),
    ];

    for (case, selections) in rows {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );
        let (status, refused) =
            create_tiering(&router, &create_body("tier_positions", VAULT, selections)).await;
        assert_refusal(case, status, &refused);
    }
}

/// The positive control: a day count ON either published end, and one inside, are stored and
/// read back — so the refusal is the span's and not a blanket answer.
#[tokio::test]
async fn a_day_count_inside_the_span_is_stored() {
    for (case, days) in [
        ("the floor of the span", MIN_TIERING_DAYS),
        ("the ceiling of the span", MAX_TIERING_DAYS),
        ("a day count inside the span", 365),
    ] {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let name = "tier_inside_span";
        let (status, stored) = create_tiering(
            &router,
            &create_body(name, VAULT, json!([selection(json!(["*"]), days)])),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create must be accepted, got {status} {stored:?}"
        );
        let (status, read) = read_configuration(&router, name).await;
        assert_eq!(
            (
                status,
                read.get("ResourceSelection")
                    .and_then(Value::as_array)
                    .and_then(|selections| selections.first())
                    .and_then(|first| first.get("TieringDownSettingsInDays"))
                    .and_then(Value::as_i64),
            ),
            (200, Some(days)),
            "case {case:?}: expected the stored day count read back, got {read:?}"
        );
    }
}

/// Assert one refusal: the status, the wire error code and the sentence, which is fixed text
/// and so asserted verbatim.
fn assert_refusal(case: &str, status: u16, body: &Value) {
    assert_eq!(
        (
            status,
            error_code(body).as_str(),
            string_at(body, "Message").as_str()
        ),
        (400, "InvalidParameterValueException", DAYS_MESSAGE),
        "case {case:?}: expected 400 InvalidParameterValueException with the member's own \
         sentence, got {status} {body:?}"
    );
}
