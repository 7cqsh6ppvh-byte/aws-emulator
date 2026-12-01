// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SHAPE of every `timestamp` this service puts on the wire.
//!
//! The rule under test: this service's `timestamp` shape carries no `@timestampFormat`, so
//! under restJson1 every member targeting it is serialized as EPOCH SECONDS, at
//! whole-second granularity — a JSON number with no sub-second fraction, reporting the
//! second the stored instant falls in. It is one rule for the whole service rather than one
//! operation's: the cases below sweep the member names this service reports a timestamp
//! under (`CreatedAt`, `LastUpdatedAt`, `CompletedAt`, `ValidUntil`, from
//! `smithy_query(query="operation", operation="GetDomain,PutProfileObjectType,GetUploadJob,GetUploadJobPath")`),
//! across a create, an update, a read, a listing and a clock-owed completion, and in both
//! top-level and list-element positions.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::{Emulator, REGION};
use crate::upload_job_processing::{create_job, field, settled_job, start_job, upload_file};

/// The member names this service reports a `timestamp` under in the responses these tests
/// read: the members of `GetDomainResponse`, `PutProfileObjectTypeResponse`,
/// `GetUploadJobResponse` and `GetUploadJobPathResponse` that target the service's
/// `timestamp` shape.
const TIMESTAMP_MEMBERS: &[&str] = &["CreatedAt", "LastUpdatedAt", "CompletedAt", "ValidUntil"];

/// The epoch SECOND the start of 2020 falls in. Every instant this emulator reports is
/// after it, so a reported value below it is not an epoch-seconds reading.
const EARLIEST_PLAUSIBLE_SECOND: i64 = 1_577_836_800;

/// The epoch SECOND the start of 2100 falls in. A reported value at or above it is not an
/// epoch-seconds reading either — an instant of this decade expressed in milliseconds is
/// about a thousand times larger than one expressed in seconds.
const LATEST_PLAUSIBLE_SECOND: i64 = 4_102_444_800;

/// Every timestamp member one response carries, as `(json pointer, value)` pairs, found
/// wherever it sits — a member of the body, of a nested structure, or of a list element.
fn timestamps(body: &Value) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    collect("", body, &mut found);
    found
}

/// Walk `value`, collecting every member named in [`TIMESTAMP_MEMBERS`].
fn collect(path: &str, value: &Value, found: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                let child = format!("{path}/{name}");
                if TIMESTAMP_MEMBERS.contains(&name.as_str()) {
                    found.push((child.clone(), member.clone()));
                }
                collect(&child, member, found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                collect(&format!("{path}/{index}"), item, found);
            }
        }
        _ => {}
    }
}

/// Assert every timestamp `body` carries is an epoch-seconds number with no sub-second
/// fraction, and that the members `expected` names are among them.
///
/// The fraction is asserted on the SERIALIZED number: `as_i64` answers for a JSON integer
/// and for nothing else, so a value carrying fractional digits fails here exactly as it
/// would in a client that deserializes the member as whole seconds.
fn assert_whole_seconds(case: &str, body: &Value, expected: &[&str]) {
    let found = timestamps(body);
    for member in expected {
        assert!(
            found.iter().any(|(path, _)| path.ends_with(member)),
            "case {case:?}: expected {member} to be reported, got {body:?}"
        );
    }
    for (path, value) in &found {
        let seconds = value.as_i64().unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected {path} to be a whole-second epoch number, got \
                 {value:?}"
            )
        });
        assert!(
            (EARLIEST_PLAUSIBLE_SECOND..LATEST_PLAUSIBLE_SECOND).contains(&seconds),
            "case {case:?}: expected {path} in epoch SECONDS \
             ({EARLIEST_PLAUSIBLE_SECOND}..{LATEST_PLAUSIBLE_SECOND}), got {seconds}"
        );
    }
}

/// An object type body: the one member `PutProfileObjectType` requires, beside a field map
/// of the form `ObjectTypeField` declares.
fn object_type(description: &str) -> Value {
    json!({
        "Description": description,
        "AllowProfileCreation": true,
        "Fields": {
            "email": {
                "ContentType": "EMAIL_ADDRESS",
                "Source": "_source.email",
                "Target": "_profile.EmailAddress",
            },
        },
    })
}

/// Every timestamp this service reports is a whole-second epoch number — over a sweep of
/// the operations that report one and the member names they report it under.
#[tokio::test]
async fn every_reported_timestamp_is_a_whole_second_epoch_number() {
    let emulator = Emulator::new();

    // (case, the response, the timestamp members it must carry).
    let mut cases: Vec<(String, Value, Vec<&str>)> = Vec::new();

    let created = emulator.create_domain("stampdom", 90).await;
    cases.push((
        "CreateDomain".to_string(),
        created,
        vec!["CreatedAt", "LastUpdatedAt"],
    ));

    let (status, read) = emulator.send("GET", "/domains/stampdom", None).await;
    assert_eq!(status, 200, "GetDomain: expected 200, got {status} {read:?}");
    cases.push((
        "GetDomain".to_string(),
        read,
        vec!["CreatedAt", "LastUpdatedAt"],
    ));

    let (status, updated) = emulator
        .send(
            "PUT",
            "/domains/stampdom",
            Some(json!({ "DefaultExpirationDays": 30 })),
        )
        .await;
    assert_eq!(
        status, 200,
        "UpdateDomain: expected 200, got {status} {updated:?}"
    );
    cases.push((
        "UpdateDomain".to_string(),
        updated,
        vec!["CreatedAt", "LastUpdatedAt"],
    ));

    // A second domain, so the listing reports a timestamp in a LIST element and does so for
    // more than one record.
    emulator.create_domain("stampdom2", 90).await;
    let (status, listed) = emulator.send("GET", "/domains", None).await;
    assert_eq!(status, 200, "ListDomains: expected 200, got {status} {listed:?}");
    cases.push((
        "ListDomains".to_string(),
        listed,
        vec!["/Items/0/CreatedAt", "/Items/1/LastUpdatedAt"],
    ));

    let (status, put_type) = emulator
        .send(
            "PUT",
            "/domains/stampdom/object-types/Contact_Record",
            Some(object_type("a contact record")),
        )
        .await;
    assert_eq!(
        status, 200,
        "PutProfileObjectType: expected 200, got {status} {put_type:?}"
    );
    cases.push((
        "PutProfileObjectType".to_string(),
        put_type,
        vec!["CreatedAt", "LastUpdatedAt"],
    ));

    let (status, got_type) = emulator
        .send("GET", "/domains/stampdom/object-types/Contact_Record", None)
        .await;
    assert_eq!(
        status, 200,
        "GetProfileObjectType: expected 200, got {status} {got_type:?}"
    );
    cases.push((
        "GetProfileObjectType".to_string(),
        got_type,
        vec!["CreatedAt", "LastUpdatedAt"],
    ));

    let job_id = create_job(
        &emulator,
        "stampdom",
        json!({
            "DisplayName": "stamps.csv",
            "Fields": { "email": field("email", "EMAIL_ADDRESS", "_profile.EmailAddress") },
            "UniqueKey": "email",
        }),
    )
    .await;

    let (status, path) = emulator.get_upload_job_path("stampdom", &job_id).await;
    assert_eq!(
        status, 200,
        "GetUploadJobPath: expected 200, got {status} {path:?}"
    );
    cases.push(("GetUploadJobPath".to_string(), path, vec!["ValidUntil"]));

    let (status, job) = emulator.get_upload_job("stampdom", &job_id).await;
    assert_eq!(status, 200, "GetUploadJob: expected 200, got {status} {job:?}");
    cases.push((
        "GetUploadJob before the start".to_string(),
        job,
        vec!["CreatedAt"],
    ));

    // A completion is owed by the clock, so this case also covers the one timestamp a
    // caller only sees once a span has fallen due.
    upload_file(
        &emulator,
        "stampdom",
        &job_id,
        "email\nada@example.com\ngrace@example.com\n",
    )
    .await;
    let (status, answer) = start_job(&emulator, "stampdom", &job_id).await;
    assert_eq!(
        status, 200,
        "StartUploadJob: expected 200, got {status} {answer:?}"
    );
    let settled = settled_job(&emulator, "stampdom", &job_id).await;
    cases.push((
        "GetUploadJob once its processing has fallen due".to_string(),
        settled,
        vec!["CreatedAt", "CompletedAt"],
    ));

    for (case, body, expected) in &cases {
        assert_whole_seconds(case, body, expected);
    }
}

/// The reported second is the second the STORED instant falls in: the value comes from the
/// record, truncated to the granularity the wire carries, and two reads of an unchanged
/// resource report the same number.
#[tokio::test]
async fn a_reported_timestamp_is_the_second_the_stored_instant_falls_in() {
    use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::service_state;
    use std::time::{Duration, SystemTime};

    let emulator = Emulator::new();
    emulator.create_domain("truncdom", 90).await;

    // Instants whose sub-second part is what a serializer could leak: none, a tenth, half a
    // second, and a nanosecond short of the next whole second.
    let fractions = [
        ("no fraction at all", Duration::ZERO),
        ("a tenth of a second", Duration::from_millis(100)),
        ("half a second", Duration::from_millis(500)),
        ("a nanosecond short of the next second", Duration::new(0, 999_999_999)),
    ];
    for (case, fraction) in fractions {
        let whole = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("an instant after the epoch")
            .as_secs();
        let stored = SystemTime::UNIX_EPOCH + Duration::from_secs(whole) + fraction;
        {
            let state = service_state(&*emulator.engine).expect("this service's store");
            let mut store = state.lock();
            let domain = store
                .domain_mut(REGION, "truncdom")
                .expect("the stored domain");
            domain.created_at = stored;
            domain.last_updated_at = stored;
        }

        let (status, body) = emulator.send("GET", "/domains/truncdom", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetDomain 200, got {status} {body:?}"
        );
        let whole = i64::try_from(whole).expect("an epoch second");
        for member in ["CreatedAt", "LastUpdatedAt"] {
            assert_eq!(
                body.get(member).and_then(Value::as_i64),
                Some(whole),
                "case {case:?}: expected {member} to report the second {whole} the stored \
                 instant falls in, got {:?}",
                body.get(member)
            );
        }

        let (_, again) = emulator.send("GET", "/domains/truncdom", None).await;
        assert_eq!(
            again.get("CreatedAt"),
            body.get("CreatedAt"),
            "case {case:?}: expected two reads of an unchanged domain to agree, got {:?} \
             after {:?}",
            again.get("CreatedAt"),
            body.get("CreatedAt")
        );
    }
}
