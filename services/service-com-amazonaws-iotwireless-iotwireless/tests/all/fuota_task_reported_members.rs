// SPDX-License-Identifier: CC0-1.0

//! The members a FUOTA-task read reports beside the task's own settings, end to end over
//! HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded request:
//!
//! * a read of a FUOTA task reports the protocol family the task was created for, named by
//!   the technology member its own record carries, and that member belongs to the task read
//!   rather than to every body that happens to carry a technology member — the
//!   multicast-group read carries its own `LoRaWAN` settings and no protocol family;
//! * a resource's creation time is reported at the whole-second precision this service stamps
//!   it with, over every resource kind whose reader reports one, so a strict parser of the
//!   shape the service answers reads it;
//! * both are reported out of what the create persisted: the read answers them whichever
//!   optional members the create carried, and a task read twice reports the same values.
//!
//! The wire harness is the one the sibling destination/device suite already has:
//! `tests/all/*.rs` are modules of ONE test target, so `router` and `call` are shared from
//! there rather than copied.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::destination_and_wireless_device_lifecycle::{call, router};

/// `SupportedRfRegion`'s modelled values — the model-generated constant, so the suite and the
/// service cannot drift apart.
const RF_REGIONS: &[&str] =
    service_com_amazonaws_iotwireless_iotwireless::ops::types::SUPPORTED_RF_REGION_VALUES;

/// The member a FUOTA-task read reports the protocol family under.
const PROTOCOL_TYPE: &str = "ProtocolType";

/// The member every reader reports a resource's creation time under.
/// Source: `smithy_query(query="shape", shape="CreatedAt")` — a timestamp with no
/// `@timestampFormat`, so it reaches a restJson1 wire as an epoch-seconds number.
const CREATED_AT: &str = "CreatedAt";

/// The protocol family a LoRaWAN FUOTA task reports: the only technology member the model
/// binds over a FUOTA task (`smithy_query(query="shape", shape="CreateFuotaTaskRequest")`).
const LORAWAN: &str = "LoRaWAN";

/// An S3 URI and a role the cases reuse for `CreateFuotaTask`'s two required members.
const IMAGE: &str = "s3://fuota-images/firmware-v1.bin";
const ROLE: &str = "arn:aws:iam::000000000000:role/iotwireless-fuota";

/// Create a FUOTA task and answer the `Id` it minted.
async fn create_task(router: &MultiServiceRouter, case: &str, body: Value) -> String {
    let (status, created) = call(router, Method::POST, "/fuota-tasks", Some(body)).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "case {case:?}: expected 201 from CreateFuotaTask, got {status} {created}"
    );
    created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the created task must carry an Id: {created}"))
        .to_string()
}

/// Read a FUOTA task back.
async fn get_task(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, fetched) = call(router, Method::GET, &format!("/fuota-tasks/{id}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: expected 200 from GetFuotaTask, got {status} {fetched}"
    );
    fetched
}

/// A task create body carrying `members` on top of the two required ones.
fn task_body(members: Value) -> Value {
    let mut body = json!({ "FirmwareUpdateImage": IMAGE, "FirmwareUpdateRole": ROLE });
    if let Some(members) = members.as_object() {
        for (member, value) in members {
            body[member] = value.clone();
        }
    }
    body
}

/// RULE: a read of a FUOTA task reports the protocol family the task was created for, over a
/// set of creates differing in the band the settings name, in whether the settings are
/// carried at all, and in which optional members the create pinned.
#[tokio::test]
async fn a_fuota_task_read_reports_the_protocol_family_it_was_created_for() {
    let router = router();

    // (case, the members the create carries beside the two required ones)
    let mut rows: Vec<(String, Value)> = vec![
        (
            "no settings at all, so the band is the service's own".to_string(),
            json!({}),
        ),
        (
            "a named task with a description".to_string(),
            json!({ "Name": "firmware-rollout", "Description": "the summer rollout" }),
        ),
        (
            "a task pinning its whole fragmentation plan".to_string(),
            json!({
                "LoRaWAN": { "RfRegion": "US915" },
                "RedundancyPercent": 50,
                "FragmentSizeBytes": 128,
                "FragmentIntervalMS": 1000,
                "Descriptor": "QUJDRA==",
            }),
        ),
    ];
    // One row per band the model's catalog declares, so the family is asserted across the
    // whole set of settings a task can be created with and not for one recorded band.
    rows.extend(RF_REGIONS.iter().map(|region| {
        (
            format!("a task in {region}"),
            json!({ "LoRaWAN": { "RfRegion": region } }),
        )
    }));

    for (case, members) in rows {
        let id = create_task(&router, &case, task_body(members)).await;
        let fetched = get_task(&router, &case, &id).await;
        assert_eq!(
            fetched[PROTOCOL_TYPE].as_str(),
            Some(LORAWAN),
            "case {case:?}: expected {PROTOCOL_TYPE} = {LORAWAN:?}, got {fetched}"
        );
        // The member is reported BESIDE the task's own settings, not instead of them.
        assert!(
            fetched[LORAWAN].is_object(),
            "case {case:?}: expected the task's own settings reported too, got {fetched}"
        );
        assert_eq!(
            fetched["Id"].as_str(),
            Some(id.as_str()),
            "case {case:?}: expected the task that was read back, got {fetched}"
        );

        // A read changes nothing: the second read reports the same family and the same
        // creation time as the first.
        let again = get_task(&router, &case, &id).await;
        assert_eq!(
            again[PROTOCOL_TYPE], fetched[PROTOCOL_TYPE],
            "case {case:?}: expected the family stable across reads, got {again}"
        );
        assert_eq!(
            again[CREATED_AT], fetched[CREATED_AT],
            "case {case:?}: expected the creation time stable across reads, got {again}"
        );
    }
}

/// RULE: the protocol family belongs to the FUOTA-task read. Another body carrying a
/// technology member — the multicast-group read, which reports its own `LoRaWAN` settings —
/// reports no protocol family.
#[tokio::test]
async fn another_body_carrying_settings_reports_no_protocol_family() {
    let router = router();

    let (status, group) = call(
        &router,
        Method::POST,
        "/multicast-groups",
        Some(json!({ "Name": "ReportedGroup", "LoRaWAN": { "RfRegion": "US915", "DlClass": "ClassB" } })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "expected 201 from CreateMulticastGroup, got {status} {group}"
    );
    let group_id = group["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the created group must carry an Id: {group}"))
        .to_string();
    let (status, fetched) = call(
        &router,
        Method::GET,
        &format!("/multicast-groups/{group_id}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expected the group to read back, got {status} {fetched}"
    );
    assert!(
        fetched[LORAWAN].is_object(),
        "expected the group's own settings reported, got {fetched}"
    );
    assert!(
        fetched.get(PROTOCOL_TYPE).is_none(),
        "expected no {PROTOCOL_TYPE} on the group read, got {fetched}"
    );

    // The CREATE of a task answers an Arn/Id pair rather than a task body, so it reports no
    // family either.
    let (status, created) = call(
        &router,
        Method::POST,
        "/fuota-tasks",
        Some(task_body(json!({ "Name": "CreatedTask" }))),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "expected 201 from CreateFuotaTask, got {status} {created}"
    );
    assert!(
        created.get(PROTOCOL_TYPE).is_none(),
        "expected no {PROTOCOL_TYPE} on the create's answer, got {created}"
    );
}

/// RULE: a creation time is reported at the whole-second precision this service stamps it
/// with — a number with no sub-second part — over every resource kind whose reader reports
/// one.
#[tokio::test]
async fn a_creation_time_is_reported_at_whole_second_precision() {
    let router = router();

    // (case, the create's method and target, its body, the read's target prefix)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a FUOTA task",
            "/fuota-tasks",
            task_body(json!({ "Name": "StampedTask" })),
            "/fuota-tasks",
        ),
        (
            "a FUOTA task with no settings",
            "/fuota-tasks",
            task_body(json!({})),
            "/fuota-tasks",
        ),
        (
            "a multicast group",
            "/multicast-groups",
            json!({ "Name": "StampedGroup", "LoRaWAN": { "RfRegion": "US915", "DlClass": "ClassC" } }),
            "/multicast-groups",
        ),
        (
            "a multicast group in another band",
            "/multicast-groups",
            json!({ "Name": "StampedGroup2", "LoRaWAN": { "RfRegion": "EU868", "DlClass": "ClassB" } }),
            "/multicast-groups",
        ),
    ];

    for (case, create_target, body, read_prefix) in rows {
        let (status, created) = call(&router, Method::POST, create_target, Some(body)).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {case:?}: expected 201, got {status} {created}"
        );
        let id = created["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create must mint an Id: {created}"))
            .to_string();
        let (status, fetched) =
            call(&router, Method::GET, &format!("{read_prefix}/{id}"), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {case:?}: expected the resource to read back, got {status} {fetched}"
        );
        let stamped = &fetched[CREATED_AT];
        assert!(
            stamped.is_u64(),
            "case {case:?}: expected {CREATED_AT} as a whole-second epoch number, got {stamped}"
        );
    }
}
