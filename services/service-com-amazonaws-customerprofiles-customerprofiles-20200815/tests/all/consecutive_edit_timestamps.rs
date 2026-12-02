// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the edit timestamp a write of a stored record reports.
//!
//! The rule under test: the instant a record reports for its most recent edit moves
//! FORWARD on every successful edit of that record — the value a client reads back after a
//! write is strictly later than the one the record reported before it — while the instant
//! it reports for its creation never moves. This service reports a `timestamp` at
//! whole-second granularity, so the rule holds for edits that land in the SAME wall-clock
//! second as the write before them: nothing here waits for the clock.
//!
//! It is one rule for the whole service rather than one operation's, so the rows below
//! sweep every write this service serves that re-stamps a record a read reports an edit
//! timestamp for — `UpdateDomain`, `PutProfileObjectType` and `PutIntentDefinition`
//! (`CreatedAt`/`LastUpdatedAt`, both `timestamp` members, from
//! `smithy_query(query="operation", operation="UpdateDomain,PutProfileObjectType,PutIntentDefinition")`)
//! — and differ along the resource edited, the number of consecutive edits, and which
//! members each edit carries (a scalar at a published bound, a string, a map, a nested
//! structure, a replaced list, and no member at all).
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::INTENT_DOMAIN_DEFAULT;

use crate::domain_profile_lifecycle::Emulator;

/// One row: the case name, the request that CREATES the record, and the consecutive edits
/// to apply to it. Every edit is a `PUT` of the record's own path, which is what each of
/// these three writes is bound to.
struct EditCase {
    case: &'static str,
    create_method: &'static str,
    path: String,
    create_body: Value,
    /// The consecutive edits, each as `(what it changes, the body it sends)`.
    edits: Vec<(&'static str, Value)>,
}

/// The `timestamp` member a read of one of these records reports its creation under.
const CREATED_AT: &str = "CreatedAt";

/// The `timestamp` member a read of one of these records reports its most recent edit
/// under.
const LAST_UPDATED_AT: &str = "LastUpdatedAt";

/// One timestamp member of a response, as the number the wire carried.
fn stamp(case: &str, label: &str, body: &Value, member: &str) -> f64 {
    body.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?} ({label}): no {member} in {body:?}"))
}

/// An object-type body: the member `PutProfileObjectType` requires, plus the
/// configuration an edit of one changes.
fn object_type(description: &str, expiration_days: Option<i64>) -> Value {
    let mut body = json!({
        "Description": description,
        "AllowProfileCreation": true,
        "Fields": {
            "email": {
                "ContentType": "EMAIL_ADDRESS",
                "Source": "_source.email",
                "Target": "_profile.EmailAddress",
            },
        },
    });
    if let Some(days) = expiration_days {
        body["ExpirationDays"] = json!(days);
    }
    body
}

/// One entry of a `PutIntentDefinition` request's `Intents` list: the union member that
/// configures one intent type, carrying the one required member every configuration
/// declares.
fn intents(member: &str, enabled: bool) -> Value {
    json!({ "Intents": [{ member: { "Enabled": enabled } }] })
}

/// The rows: one per record kind this service re-stamps, with the consecutive edits each
/// is driven through.
fn cases() -> Vec<EditCase> {
    vec![
        EditCase {
            case: "a domain's configuration",
            create_method: "POST",
            path: "/domains/editstamp".to_string(),
            create_body: json!({ "DefaultExpirationDays": 90 }),
            edits: vec![
                // The published minimum of `DefaultExpirationDays` (range 1..1098).
                ("the retention at its minimum", json!({ "DefaultExpirationDays": 1 })),
                // The published maximum of the same range.
                ("the retention at its maximum", json!({ "DefaultExpirationDays": 1098 })),
                (
                    "an encryption key, as a string",
                    json!({ "DefaultEncryptionKey": "arn:aws:kms:us-east-1:111122223333:key/edit" }),
                ),
                ("a tag map", json!({ "Tags": { "env": "prod" } })),
                (
                    "a nested matching configuration",
                    json!({ "Matching": { "Enabled": true } }),
                ),
                // A successful call with nothing to change is still an edit of the record.
                ("no member at all", json!({})),
            ],
        },
        EditCase {
            case: "a profile object type",
            create_method: "PUT",
            path: "/domains/editstamp/object-types/Contact_Record".to_string(),
            create_body: object_type("a contact record", None),
            edits: vec![
                (
                    "a new description",
                    object_type("a contact record, edited", None),
                ),
                (
                    "a retention at the published minimum",
                    object_type("a contact record, edited", Some(1)),
                ),
                (
                    "a retention at the published maximum",
                    object_type("a contact record, edited", Some(1098)),
                ),
            ],
        },
        EditCase {
            case: "an intent definition",
            create_method: "PUT",
            path: format!("/domains/editstamp/intents/{INTENT_DOMAIN_DEFAULT}"),
            create_body: intents("PriceSensitivityConfig", true),
            edits: vec![
                (
                    "another intent type",
                    intents("WebSessionSummaryConfig", true),
                ),
                (
                    "a type the stored list did not configure",
                    intents("UpgradeUpsellPropensityConfig", true),
                ),
                (
                    "the configuration turned off",
                    json!({
                        "Intents": [
                            { "WebSessionSummaryConfig": { "Enabled": false } },
                            { "PriceSensitivityConfig": { "Enabled": true } },
                        ],
                    }),
                ),
            ],
        },
    ]
}

/// Each successful edit reports an edit timestamp strictly later than the one the record
/// already reported, the creation timestamp never moves, and a read of the record reports
/// exactly what the edit answered. No case waits for the clock: every edit of a row is
/// issued back to back, so each lands in the same wall-clock second as the write before it.
#[tokio::test]
async fn every_edit_reports_a_later_edit_timestamp_than_the_record_already_reported() {
    let emulator = Emulator::new();
    // The domain the object-type and intent-definition rows are nested under, and the
    // record the first row edits.
    emulator.create_domain("editstamp", 90).await;

    for row in cases() {
        let EditCase {
            case,
            create_method,
            path,
            create_body,
            edits,
        } = row;

        let created = if path == "/domains/editstamp" {
            // The domain of this row was created above: its create is the one every row
            // needs, so it is not issued twice.
            let (status, body) = emulator.send("GET", &path, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the created record to read 200, got {status} {body:?}"
            );
            body
        } else {
            let (status, body) = emulator
                .send(create_method, &path, Some(create_body.clone()))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to answer 200, got {status} {body:?}"
            );
            body
        };

        let created_at = stamp(case, "the create", &created, CREATED_AT);
        let mut published = stamp(case, "the create", &created, LAST_UPDATED_AT);
        // Nothing has edited the record yet, so the instant it reports for its most recent
        // edit is the instant it was created at.
        assert_eq!(
            published, created_at,
            "case {case:?}: expected an unedited record to report its creation instant \
             ({created_at}) as its edit instant, got {published}"
        );

        for (label, edit) in &edits {
            let (status, answered) = emulator.send("PUT", &path, Some(edit.clone())).await;
            assert_eq!(
                status, 200,
                "case {case:?} ({label}): expected the edit to answer 200, got {status} \
                 {answered:?}"
            );

            let reported = stamp(case, label, &answered, LAST_UPDATED_AT);
            assert!(
                reported > published,
                "case {case:?} ({label}): expected the edit to report an edit instant later \
                 than the {published} the record already reported, got {reported}"
            );
            assert_eq!(
                stamp(case, label, &answered, CREATED_AT),
                created_at,
                "case {case:?} ({label}): an edit must not move the creation instant \
                 ({created_at}), got {:?}",
                answered.get(CREATED_AT)
            );

            // The edit answered from the record it wrote, so a read of that record reports
            // the same two instants — and reading them again changes neither.
            for pass in ["the first read back", "the second read back"] {
                let (status, read) = emulator.send("GET", &path, None).await;
                assert_eq!(
                    status, 200,
                    "case {case:?} ({label}, {pass}): expected 200, got {status} {read:?}"
                );
                assert_eq!(
                    stamp(case, label, &read, LAST_UPDATED_AT),
                    reported,
                    "case {case:?} ({label}, {pass}): expected the read to report the edit \
                     instant {reported} the edit answered, got {:?}",
                    read.get(LAST_UPDATED_AT)
                );
                assert_eq!(
                    stamp(case, label, &read, CREATED_AT),
                    created_at,
                    "case {case:?} ({label}, {pass}): expected the read to report the \
                     creation instant {created_at}, got {:?}",
                    read.get(CREATED_AT)
                );
            }

            published = reported;
        }
    }
}

/// The edit timestamp a record reports is still a whole-second epoch number after the
/// advance, over a run of consecutive edits: the rule makes the value move forward, it
/// does not make it a different kind of number, and a record nothing edited keeps the
/// instant it was created at.
#[tokio::test]
async fn an_advanced_edit_timestamp_is_still_a_whole_second_epoch_number() {
    let emulator = Emulator::new();
    let created = emulator.create_domain("ticks", 90).await;
    let created_at = stamp("ticks", "the create", &created, CREATED_AT);

    // The counts a row differs along: the advance has to hold for one edit and for a run of
    // them, every edit of a run landing in the same second as the one before it.
    for edits in [1_usize, 2, 8] {
        let domain = format!("ticks{edits}");
        let created = emulator.create_domain(&domain, 90).await;
        let case = format!("{edits} consecutive edits");
        let base = stamp(&case, "the create", &created, LAST_UPDATED_AT);

        let mut reported = base;
        for index in 0..edits {
            let (status, answered) = emulator
                .send(
                    "PUT",
                    &format!("/domains/{domain}"),
                    Some(json!({ "DefaultExpirationDays": 7 + index as i64 })),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected edit {index} to answer 200, got {status} {answered:?}"
            );
            let value = answered.get(LAST_UPDATED_AT).cloned().unwrap_or(Value::Null);
            // Whole-second epoch granularity: `as_i64` answers for a JSON integer and for
            // nothing else, so a value carrying a sub-second fraction fails here.
            let seconds = value.as_i64().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected edit {index} to report a whole-second epoch \
                     number, got {value:?}"
                )
            });
            let next = seconds as f64;
            assert!(
                next > reported,
                "case {case:?}: expected edit {index} to report an instant later than \
                 {reported}, got {next}"
            );
            reported = next;
        }
    }

    // The domain nothing edited still reports the instant it was created at, for both
    // members: the advance is a property of an edit, not of time passing or of a read.
    let (status, unedited) = emulator.send("GET", "/domains/ticks", None).await;
    assert_eq!(
        status, 200,
        "case \"unedited\": expected GetDomain 200, got {status} {unedited:?}"
    );
    assert_eq!(
        (
            stamp("unedited", "a read", &unedited, CREATED_AT),
            stamp("unedited", "a read", &unedited, LAST_UPDATED_AT),
        ),
        (created_at, created_at),
        "case \"unedited\": expected a record nothing edited to report {created_at} for \
         both instants, got {unedited:?}"
    );
}
