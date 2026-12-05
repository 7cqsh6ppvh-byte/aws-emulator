// SPDX-License-Identifier: CC0-1.0

//! The multicast-group lifecycle, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch`
//! with a signed `http::Request` — so what is asserted is what an SDK client sees, not
//! a handler return value.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded
//! request:
//!
//! * `CreateMulticastGroup` persists the group it was given and mints its identity, so
//!   `GetMulticastGroup` reports back every member that was stored, over the modelled
//!   `SupportedRfRegion` and `DlClass` catalogs and both ends of the published
//!   `DefaultSessionParameters` ranges;
//! * a minted `Id` is a fresh uuid and its ARN carries the region the request names;
//! * an `@idempotencyToken` replay with the same parameters returns the first call's
//!   resource, and with different parameters is a 409;
//! * the membership counts a group reports are DERIVED from the devices that name it,
//!   so they follow the device store rather than a tally written at create time;
//! * an `Id` the store does not hold is a 404;
//! * the store is bounded and refuses once full.
//!
//! The wire harness is the one the sibling destination/device suite already has:
//! `tests/all/*.rs` are modules of ONE test target, so `request_signed_for`, `call`,
//! `error_code` and `is_uuid_shaped` are shared from there rather than copied.

use std::sync::Arc;

use http::{Method, StatusCode};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The store ceiling the service enforces, so this suite asserts the bound the
/// implementation declares rather than a number copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, DEFAULT_REGION, MAX_MULTICAST_GROUPS,
};

// The ONE wire harness this crate's suites share, and the region and account its
// signed requests mint ARNs in.
use super::destination_and_wireless_device_lifecycle::{
    call, error_code, is_uuid_shaped, request_signed_for, ACCOUNT, REGION,
};

/// `SupportedRfRegion`'s modelled values — the model-generated constant, so the suite
/// and the service cannot drift apart.
const RF_REGIONS: &[&str] =
    service_com_amazonaws_iotwireless_iotwireless::ops::types::SUPPORTED_RF_REGION_VALUES;

/// `DlClass`'s modelled values, from the same generated source.
const DL_CLASSES: &[&str] =
    service_com_amazonaws_iotwireless_iotwireless::ops::types::DL_CLASS_VALUES;

/// `DefaultSessionParametersMulticast`'s published ranges.
/// Source: `smithy_query(query="shape", shape="DefaultSessionParametersMulticast")`.
const DL_DR_MIN: i64 = 0;
const DL_DR_MAX: i64 = 15;
const DL_FREQ_MIN: i64 = 100_000_000;
const DL_FREQ_MAX: i64 = 1_000_000_000;

/// `ParticipatingGatewaysMulticast.TransmissionInterval`'s published range.
/// Source: `smithy_query(query="shape", shape="ParticipatingGatewaysMulticast")`.
const TRANSMISSION_INTERVAL_MIN: i64 = 0;
const TRANSMISSION_INTERVAL_MAX: i64 = 60_000;

/// `MulticastGroupName`'s published length ceiling.
/// Source: `smithy_query(query="operation", operation="CreateMulticastGroup")`.
const NAME_MAX_LEN: usize = 256;

/// A router plus the shared engine it was built on, so a case can observe the state the
/// handlers read — the engine the router hands every operation, never a second one.
pub(crate) fn router_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iotwireless_iotwireless::EmulatedService::new(engine.clone()),
    );
    (router, engine)
}

fn router() -> MultiServiceRouter {
    router_with_engine().0
}

/// Dispatch one call signed for `scope_region` — `None` leaves it unsigned, so a minted
/// ARN falls back to [`DEFAULT_REGION`] — and return its status plus its parsed JSON
/// body.
pub(crate) async fn call_signed_for(
    router: &MultiServiceRouter,
    scope_region: Option<&str>,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = router
        .dispatch(request_signed_for(scope_region, method, uri, body))
        .await;
    let status = response.status();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

async fn create_group(router: &MultiServiceRouter, body: Value) -> (StatusCode, Value) {
    call(router, Method::POST, "/multicast-groups", Some(body)).await
}

pub(crate) async fn get_group(router: &MultiServiceRouter, id: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        &format!("/multicast-groups/{id}"),
        None,
    )
    .await
}

/// Every member of `sent` must come back from the reader under `member`, unchanged.
pub(crate) fn assert_echoes(case: &str, member: &str, sent: &Value, fetched: &Value) {
    let sent: &Map<String, Value> = sent.as_object().expect("the sent member is an object");
    for (key, value) in sent {
        assert_eq!(
            fetched.get(member).and_then(|found| found.get(key)),
            Some(value),
            "case {case:?}: expected {member}.{key} = {value}, got {:?}",
            fetched.get(member).and_then(|found| found.get(key))
        );
    }
}

/// One create and the read that must report exactly what it stored.
struct Case {
    case: &'static str,
    name: Option<String>,
    description: Option<String>,
    /// The required `LoRaWAN` member the create carries.
    lorawan: Value,
    tags: Option<Value>,
}

fn cases() -> Vec<Case> {
    vec![
        // The whole LoRaWAN member set, every integer at the top of its published range.
        Case {
            case: "full-high-bounds",
            name: Some("MulticastGroup_1".to_string()),
            description: Some("the whole member set".to_string()),
            lorawan: json!({
                "RfRegion": "US915",
                "DlClass": "ClassB",
                "ParticipatingGateways": {
                    "GatewayList": ["gw-one", "gw-two"],
                    "TransmissionInterval": TRANSMISSION_INTERVAL_MAX,
                },
                "DefaultSessionParameters": { "DlDr": DL_DR_MAX, "DlFreq": DL_FREQ_MAX },
            }),
            tags: Some(json!([{ "Key": "stage", "Value": "test" }])),
        },
        // The same member set at the other end of every range, and no name.
        Case {
            case: "full-low-bounds-no-name",
            name: None,
            description: Some(String::new()),
            lorawan: json!({
                "RfRegion": "EU868",
                "DlClass": "ClassC",
                "ParticipatingGateways": {
                    "GatewayList": [],
                    "TransmissionInterval": TRANSMISSION_INTERVAL_MIN,
                },
                "DefaultSessionParameters": { "DlDr": DL_DR_MIN, "DlFreq": DL_FREQ_MIN },
            }),
            tags: None,
        },
        // A catalog entry the issue's units do not cite, with only the region named.
        Case {
            case: "rf-region-only",
            name: Some("AS923 group".to_string()),
            description: None,
            lorawan: json!({ "RfRegion": "AS923-4" }),
            tags: Some(json!([])),
        },
        // The required member present and empty: the group carries no LoRaWAN settings.
        Case {
            case: "lorawan-empty",
            name: Some(String::new()),
            description: Some("x".repeat(16)),
            lorawan: json!({}),
            tags: Some(json!([
                { "Key": "owner", "Value": "fleet-a" },
                { "Key": "stage", "Value": "prod" },
            ])),
        },
        // A name at its published ceiling, and the gateway list without an interval.
        Case {
            case: "name-at-ceiling",
            name: Some("x".repeat(NAME_MAX_LEN)),
            description: None,
            lorawan: json!({
                "RfRegion": "IN865",
                "DlClass": "ClassC",
                "ParticipatingGateways": { "GatewayList": ["only-gw"] },
            }),
            tags: None,
        },
    ]
}

/// The body a case sends to `CreateMulticastGroup`.
fn body_for(case: &Case) -> Value {
    let mut body = json!({ "LoRaWAN": case.lorawan.clone() });
    if let Some(name) = &case.name {
        body["Name"] = json!(name);
    }
    if let Some(description) = &case.description {
        body["Description"] = json!(description);
    }
    if let Some(tags) = &case.tags {
        body["Tags"] = tags.clone();
    }
    body
}

/// A create persists the group and `GetMulticastGroup` reports exactly what was stored,
/// across both presence states of every optional member and both ends of the published
/// integer ranges.
#[tokio::test]
async fn a_multicast_group_round_trips_through_get() {
    let router = router();
    let mut minted: Vec<String> = Vec::new();

    for case in cases() {
        if let Some(region) = case.lorawan.get("RfRegion").and_then(Value::as_str) {
            assert!(
                RF_REGIONS.contains(&region),
                "case {:?}: {region:?} is not in the modelled catalog {RF_REGIONS:?}",
                case.case
            );
        }

        let (status, created) = create_group(&router, body_for(&case)).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {:?}: expected 201, got {status} {created}",
            case.case
        );

        let id = created["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: no Id in {created}", case.case))
            .to_string();
        assert!(
            is_uuid_shaped(&id),
            "case {:?}: expected a uuid Id, got {id:?}",
            case.case
        );
        assert!(
            !minted.contains(&id),
            "case {:?}: Id {id:?} was already minted for another group",
            case.case
        );
        let expected_arn = format!("arn:aws:iotwireless:{REGION}:{ACCOUNT}:MulticastGroup/{id}");
        assert_eq!(
            created["Arn"],
            json!(expected_arn),
            "case {:?}: expected Arn {expected_arn}, got {:?}",
            case.case,
            created["Arn"]
        );
        minted.push(id.clone());

        let (status, fetched) = get_group(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {:?}: expected 200 from GetMulticastGroup, got {status} {fetched}",
            case.case
        );
        assert_eq!(
            fetched["Id"],
            json!(id),
            "case {:?}: expected Id {id:?}, got {:?}",
            case.case,
            fetched["Id"]
        );
        assert_eq!(
            fetched["Arn"],
            json!(expected_arn),
            "case {:?}: GetMulticastGroup Arn must match the created ARN, got {:?}",
            case.case,
            fetched["Arn"]
        );
        assert_eq!(
            fetched.get("Name").cloned(),
            case.name.as_ref().map(|name| json!(name)),
            "case {:?}: expected Name {:?}, got {:?}",
            case.case,
            case.name,
            fetched.get("Name")
        );
        assert_eq!(
            fetched.get("Description").cloned(),
            case.description.as_ref().map(|text| json!(text)),
            "case {:?}: expected Description {:?}, got {:?}",
            case.case,
            case.description,
            fetched.get("Description")
        );
        assert_echoes(case.case, "LoRaWAN", &case.lorawan, &fetched);
        assert!(
            fetched
                .get("CreatedAt")
                .is_some_and(|created_at| !created_at.is_null()),
            "case {:?}: expected a CreatedAt timestamp, got {:?}",
            case.case,
            fetched.get("CreatedAt")
        );
        // A freshly created group has no members, and the counts are reported, not
        // omitted: zero is an answer about state.
        for member in ["NumberOfDevicesRequested", "NumberOfDevicesInGroup"] {
            assert_eq!(
                fetched["LoRaWAN"][member],
                json!(0),
                "case {:?}: expected LoRaWAN.{member} = 0 for a group with no devices, got {:?}",
                case.case,
                fetched["LoRaWAN"][member]
            );
        }
    }
}

/// A minted ARN carries the region the request's SigV4 credential scope names, and
/// falls back to the default region when the request names none.
#[tokio::test]
async fn a_minted_arn_carries_the_region_the_request_names() {
    let router = router();

    for scope_region in [Some("us-east-2"), Some("ap-south-1"), None] {
        let (status, created) = call_signed_for(
            &router,
            scope_region,
            Method::POST,
            "/multicast-groups",
            Some(json!({ "LoRaWAN": { "RfRegion": "EU868" } })),
        )
        .await;
        let case = scope_region.unwrap_or("<unsigned>");
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {case:?}: expected 201, got {status} {created}"
        );
        let id = created["Id"].as_str().unwrap_or_default();
        let expected_region = scope_region.unwrap_or(DEFAULT_REGION);
        assert_eq!(
            created["Arn"],
            json!(format!(
                "arn:aws:iotwireless:{expected_region}:{ACCOUNT}:MulticastGroup/{id}"
            )),
            "case {case:?}: expected the group ARN in {expected_region}, got {:?}",
            created["Arn"]
        );
    }
}

/// Every entry of the modelled `SupportedRfRegion` and `DlClass` catalogs is accepted
/// and read back, and a value outside either catalog is refused.
#[tokio::test]
async fn every_catalog_entry_round_trips_and_an_unmodelled_one_is_refused() {
    let router = router();

    for rf_region in RF_REGIONS {
        for dl_class in DL_CLASSES {
            let (status, created) = create_group(
                &router,
                json!({ "LoRaWAN": { "RfRegion": rf_region, "DlClass": dl_class } }),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::CREATED,
                "case {rf_region}/{dl_class}: expected 201, got {status} {created}"
            );
            let (status, fetched) = get_group(&router, created["Id"].as_str().expect("an Id")).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "case {rf_region}/{dl_class}: expected 200 from the read, got {status} {fetched}"
            );
            assert_eq!(
                fetched["LoRaWAN"]["RfRegion"],
                json!(rf_region),
                "case {rf_region}/{dl_class}: expected RfRegion read back, got {:?}",
                fetched["LoRaWAN"]["RfRegion"]
            );
            assert_eq!(
                fetched["LoRaWAN"]["DlClass"],
                json!(dl_class),
                "case {rf_region}/{dl_class}: expected DlClass read back, got {:?}",
                fetched["LoRaWAN"]["DlClass"]
            );
        }
    }

    for (member, value) in [
        ("RfRegion", "EU868-NOT-A-REGION"),
        ("RfRegion", "eu868"),
        ("DlClass", "ClassA"),
    ] {
        let (status, body) =
            create_group(&router, json!({ "LoRaWAN": { member: value } })).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {member}={value:?}: expected 400, got {status} {body}"
        );
        assert!(
            body.get("Id").is_none(),
            "case {member}={value:?}: a refused create must mint nothing, got {body}"
        );
    }
}

/// `DlDr`, `DlFreq` and `TransmissionInterval` are accepted on each published bound and
/// refused one past either end; an accepted value reads back.
#[tokio::test]
async fn a_session_parameter_outside_its_published_range_is_refused() {
    let router = router();

    // (member path in the LoRaWAN body, value, whether the service accepts it)
    let cases: Vec<(&str, &str, i64, bool)> = vec![
        ("DefaultSessionParameters", "DlDr", DL_DR_MIN, true),
        ("DefaultSessionParameters", "DlDr", DL_DR_MAX, true),
        ("DefaultSessionParameters", "DlDr", DL_DR_MIN - 1, false),
        ("DefaultSessionParameters", "DlDr", DL_DR_MAX + 1, false),
        ("DefaultSessionParameters", "DlFreq", DL_FREQ_MIN, true),
        ("DefaultSessionParameters", "DlFreq", DL_FREQ_MAX, true),
        ("DefaultSessionParameters", "DlFreq", DL_FREQ_MIN - 1, false),
        ("DefaultSessionParameters", "DlFreq", DL_FREQ_MAX + 1, false),
        (
            "ParticipatingGateways",
            "TransmissionInterval",
            TRANSMISSION_INTERVAL_MIN,
            true,
        ),
        (
            "ParticipatingGateways",
            "TransmissionInterval",
            TRANSMISSION_INTERVAL_MAX,
            true,
        ),
        (
            "ParticipatingGateways",
            "TransmissionInterval",
            TRANSMISSION_INTERVAL_MIN - 1,
            false,
        ),
        (
            "ParticipatingGateways",
            "TransmissionInterval",
            TRANSMISSION_INTERVAL_MAX + 1,
            false,
        ),
    ];

    for (parent, member, value, accepted) in cases {
        let body = json!({ "LoRaWAN": { parent: { member: value } } });
        let (status, answered) = create_group(&router, body).await;
        if accepted {
            assert_eq!(
                status,
                StatusCode::CREATED,
                "case {parent}.{member}={value}: expected 201, got {status} {answered}"
            );
            let (status, fetched) =
                get_group(&router, answered["Id"].as_str().expect("an Id")).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "case {parent}.{member}={value}: expected 200 from the read, got {status} {fetched}"
            );
            assert_eq!(
                fetched["LoRaWAN"][parent][member],
                json!(value),
                "case {parent}.{member}={value}: expected it read back, got {:?}",
                fetched["LoRaWAN"][parent][member]
            );
        } else {
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "case {parent}.{member}={value}: expected 400, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                "ValidationException",
                "case {parent}.{member}={value}: expected ValidationException, got {answered}"
            );
        }
    }
}

/// Replaying a `ClientRequestToken` with the same parameters returns the group the
/// first call minted; replaying it with different parameters is a 409 that changes
/// nothing.
#[tokio::test]
async fn replaying_a_client_request_token_is_idempotent() {
    let router = router();

    for case in cases() {
        let token = format!("token-{}", case.case);
        let mut body = body_for(&case);
        body["ClientRequestToken"] = json!(token);

        let (status, first) = create_group(&router, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {:?}: first create, got {status} {first}",
            case.case
        );

        let (status, replay) = create_group(&router, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {:?}: a replay with the same parameters must succeed, got {status} {replay}",
            case.case
        );
        assert_eq!(
            replay["Id"], first["Id"],
            "case {:?}: a replay must return the first Id {:?}, got {:?}",
            case.case, first["Id"], replay["Id"]
        );
        assert_eq!(
            replay["Arn"], first["Arn"],
            "case {:?}: a replay must return the first Arn {:?}, got {:?}",
            case.case, first["Arn"], replay["Arn"]
        );

        let mut changed = body.clone();
        changed["Description"] = json!(format!("Changed-{}", case.case));
        let (status, conflict) = create_group(&router, changed).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "case {:?}: a replay with different parameters must be 409, got {status} {conflict}",
            case.case
        );
        assert_eq!(
            error_code(&conflict),
            "ConflictException",
            "case {:?}: expected ConflictException, got {conflict}",
            case.case
        );

        let id = first["Id"].as_str().expect("an Id");
        let (_, fetched) = get_group(&router, id).await;
        assert_eq!(
            fetched.get("Description").cloned(),
            case.description.as_ref().map(|text| json!(text)),
            "case {:?}: the refused create must not have overwritten Description, got {:?}",
            case.case,
            fetched.get("Description")
        );
    }
}

/// `GetMulticastGroup` answers 404 for an `Id` in the minted form that the store does not
/// hold, while the stored group keeps resolving. (An id that is not in that form at all is
/// the malformed-input class the `multicast_group_id_form` suite covers.)
#[tokio::test]
async fn an_unknown_multicast_group_id_is_not_found() {
    let router = router();
    let (_, created) = create_group(&router, json!({ "LoRaWAN": {} })).await;
    let present = created["Id"].as_str().expect("an Id").to_string();

    for id in [
        "00000000-0000-4000-8000-000000000000",
        "12345678-90ab-4cde-8f01-234567890abc",
        &present.to_uppercase(),
    ] {
        let (status, body) = get_group(&router, id).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {id:?}: expected 404, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {id:?}: expected ResourceNotFoundException, got {body}"
        );
    }

    let (status, _) = get_group(&router, &present).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the stored group must still resolve after the refused reads"
    );
}

/// The membership counts a group reports come from the two places that hold them: as
/// devices join and leave, `NumberOfDevicesInGroup` answers from the devices that name
/// the group rather than from a tally frozen at create time, while
/// `NumberOfDevicesRequested` answers from the requests the group recorded and does not
/// fall when a device leaves. One group's members never count towards another's.
///
/// The memberships are written directly on the SHARED engine the router hands the
/// handlers — the same records the association operations write — so the reader is
/// exercised over transitions no single call sequence reaches.
#[tokio::test]
async fn the_membership_counts_follow_the_device_store() {
    let (router, engine) = router_with_engine();

    let (_, first) = create_group(&router, json!({ "LoRaWAN": { "RfRegion": "US915" } })).await;
    let (_, second) = create_group(&router, json!({ "LoRaWAN": { "RfRegion": "EU868" } })).await;
    let first = first["Id"].as_str().expect("an Id").to_string();
    let second = second["Id"].as_str().expect("an Id").to_string();

    let (status, _) = call(
        &router,
        Method::POST,
        "/destinations",
        Some(json!({
            "Name": "MulticastDest",
            "Expression": "RuleOne",
            "ExpressionType": "RuleName",
            "RoleArn": "arn:aws:iam::000000000000:role/iotwireless",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "the destination must be created");

    let mut devices = Vec::new();
    for index in 0..3 {
        let (status, created) = call(
            &router,
            Method::POST,
            "/wireless-devices",
            Some(json!({
                "Type": "LoRaWAN",
                "Name": format!("MulticastDevice{index}"),
                "DestinationName": "MulticastDest",
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {index}: expected 201 from CreateWirelessDevice, got {created}"
        );
        devices.push(created["Id"].as_str().expect("an Id").to_string());
    }

    /// Put `device` in `group` (`None` takes it out of every group), the way the
    /// association and disassociation operations write it: joining records the request on
    /// the group as well as the membership on the device, while leaving releases only the
    /// membership.
    fn set_membership(
        engine: &Arc<engine::InMemoryEngine>,
        device: &str,
        group: Option<&str>,
    ) {
        let state = service_state(&**engine).expect("the iotwireless store");
        let mut store = state.lock();
        store
            .wireless_devices
            .get_mut(device)
            .expect("a stored device")
            .multicast_group_id = group.map(str::to_string);
        if let Some(group) = group {
            store.record_multicast_group_request(group, device);
        }
    }

    // One step of the table: the memberships it applies first, then the
    // `(NumberOfDevicesRequested, NumberOfDevicesInGroup)` each group must report once
    // they are applied.
    struct Step<'a> {
        case: &'static str,
        /// `(index into `devices`, the group it now belongs to — `None` = no group)`.
        memberships: Vec<(usize, Option<&'a str>)>,
        expected_first: (i64, i64),
        expected_second: (i64, i64),
    }

    let steps = vec![
        Step {
            case: "no members",
            memberships: vec![],
            expected_first: (0, 0),
            expected_second: (0, 0),
        },
        Step {
            case: "one joins",
            memberships: vec![(0, Some(first.as_str()))],
            expected_first: (1, 1),
            expected_second: (0, 0),
        },
        Step {
            case: "two more join",
            memberships: vec![(1, Some(first.as_str())), (2, Some(first.as_str()))],
            expected_first: (3, 3),
            expected_second: (0, 0),
        },
        Step {
            case: "one moves to the other group",
            memberships: vec![(2, Some(second.as_str()))],
            expected_first: (3, 2),
            expected_second: (1, 1),
        },
        Step {
            case: "one leaves",
            memberships: vec![(0, None)],
            expected_first: (3, 1),
            expected_second: (1, 1),
        },
        Step {
            case: "every member leaves",
            memberships: vec![(1, None), (2, None)],
            expected_first: (3, 0),
            expected_second: (1, 0),
        },
    ];

    for step in steps {
        let case = step.case;
        for (device, group) in step.memberships {
            set_membership(&engine, &devices[device], group);
        }

        for (group, expected) in [
            (&first, step.expected_first),
            (&second, step.expected_second),
        ] {
            let (status, fetched) = get_group(&router, group).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "case {case:?}: expected 200 for group {group}, got {status} {fetched}"
            );
            for (member, expected) in [
                ("NumberOfDevicesRequested", expected.0),
                ("NumberOfDevicesInGroup", expected.1),
            ] {
                assert_eq!(
                    fetched["LoRaWAN"][member],
                    json!(expected),
                    "case {case:?}: expected LoRaWAN.{member} = {expected} for group {group}, \
                     got {:?}",
                    fetched["LoRaWAN"][member]
                );
            }
        }
    }
}

/// The multicast-group store is BOUNDED: the create refuses once it is full, and every
/// group it accepted up to that point still reads back.
#[tokio::test]
async fn the_multicast_group_store_is_bounded() {
    let router = router();
    let mut ids = Vec::new();

    for index in 0..MAX_MULTICAST_GROUPS {
        let (status, body) = create_group(
            &router,
            json!({ "Name": format!("Bounded{index}"), "LoRaWAN": { "RfRegion": "US915" } }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {index}: expected 201 below the ceiling, got {status} {body}"
        );
        ids.push(body["Id"].as_str().expect("an Id").to_string());
    }

    let (status, body) = create_group(&router, json!({ "LoRaWAN": {} })).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a full store must refuse, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "a full store must refuse with ValidationException, got {body}"
    );

    for (index, id) in ids.iter().enumerate() {
        let (status, fetched) = get_group(&router, id).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {index}: group {id} must still read back, got {status} {fetched}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// The multicast SESSION a group carries: `StartMulticastGroupSession` schedules it,
// `GetMulticastGroup` reports it, `CancelMulticastGroupSession` drops it.
//
// The rules under test, each asserted over a SET of inputs:
//
// * `LoRaWANMulticastSession$SessionStartTime` carries `@timestampFormat("date-time")`, so
//   its wire form is an RFC-3339 STRING — in every form RFC 3339 writes one — and never an
//   epoch number; a timestamp member the model annotates with NO format keeps the
//   protocol's epoch-number default, which `CreatedAt` is asserted on in the same breath;
// * the service requires the whole downlink session plan and refuses an absent member of
//   it by name, in its own constraint sentence;
// * a start time is schedulable only inside the published window, at both bounds;
// * a group the store does not hold is a 404 carrying the resource kind and the requested
//   id;
// * an accepted session shadows the group's own session parameters and moves its status,
//   and a cancel hands both back.
// ---------------------------------------------------------------------------------------

/// The group lifecycle tokens and the schedule window the service publishes, so these
/// cases assert what the implementation declares rather than tokens copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    MULTICAST_GROUP_STATUS_PENDING, MULTICAST_GROUP_STATUS_SESSION_WAITING,
    MULTICAST_SESSION_CLEARED_START_TIME_SECS, MULTICAST_SESSION_CLEARED_TIMEOUT,
    MULTICAST_SESSION_MAX_LEAD, MULTICAST_SESSION_MIN_LEAD, MULTICAST_SESSION_WINDOW_MESSAGE,
};

/// `LoRaWANMulticastSession$SessionTimeout`'s published range.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SESSION_TIMEOUT_MIN: i64 = 60;
const SESSION_TIMEOUT_MAX: i64 = 172_800;

/// `LoRaWANMulticastSession$PingSlotPeriod`'s published range, from the same source.
const PING_SLOT_PERIOD_MIN: i64 = 32;

/// The shipped Smithy model, so the catalog of date-time members the service names is
/// checked against the model itself rather than against a list copied by hand.
const MODEL: &str = include_str!("../../smithy-model/com-amazonaws-iotwireless-iotwireless.json");

/// Every timestamp member this model declares, as `(member id, the format it declares or
/// None)` — derived from the model file itself.
fn modelled_timestamp_members() -> Vec<(String, Option<String>)> {
    let model: Value = serde_json::from_str(MODEL).expect("the crate's Smithy model parses");
    let shapes = model["shapes"]
        .as_object()
        .expect("the model declares shapes")
        .clone();
    let mut members = Vec::new();
    for (shape_id, shape) in &shapes {
        let Some(declared) = shape.get("members").and_then(Value::as_object) else {
            continue;
        };
        for (member, definition) in declared {
            let target = definition["target"].as_str().unwrap_or_default();
            let targets_timestamp = target == "smithy.api#Timestamp"
                || shapes
                    .get(target)
                    .is_some_and(|target| target["type"] == "timestamp");
            if !targets_timestamp {
                continue;
            }
            // A member may declare the format itself; otherwise it inherits whatever its
            // target timestamp shape declares, which is where this model puts it.
            let format = definition
                .get("traits")
                .and_then(|traits| traits.get("smithy.api#timestampFormat"))
                .or_else(|| {
                    shapes
                        .get(target)
                        .and_then(|target| target.get("traits"))
                        .and_then(|traits| traits.get("smithy.api#timestampFormat"))
                })
                .and_then(Value::as_str)
                .map(str::to_string);
            members.push((format!("{shape_id}${member}"), format));
        }
    }
    members
}

/// The service names EXACTLY the members its model declares `@timestampFormat("date-time")`
/// on — the catalog the shared protocol correction is applied over — and names none of the
/// timestamp members the model leaves on the protocol's own form. Derived from the model
/// file, so a model that gains or loses such a member fails this rather than silently
/// going onto the wire as an epoch number.
#[test]
fn the_service_names_exactly_the_date_time_members_its_model_declares() {
    let members = modelled_timestamp_members();
    let named: std::collections::BTreeSet<&str> =
        service_com_amazonaws_iotwireless_iotwireless::ops::types::date_time_wire::DATE_TIME_MEMBERS
            .iter()
            .copied()
            .collect();

    let declared_date_time: std::collections::BTreeSet<&str> = members
        .iter()
        .filter(|(_, format)| format.as_deref() == Some("date-time"))
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(
        named, declared_date_time,
        "case \"date-time members\": the service must name exactly the members the model \
         declares date-time on; it names {named:?} and the model declares \
         {declared_date_time:?}"
    );

    // This model declares both forms, so the catalog has to be selective: every other
    // timestamp member keeps the protocol's own epoch-seconds form.
    let other_form: std::collections::BTreeSet<&str> = members
        .iter()
        .filter(|(_, format)| format.as_deref() != Some("date-time"))
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        !other_form.is_empty(),
        "case \"other members\": this model declares timestamp members with no date-time \
         format too, so the catalog must be selective"
    );
    let overlap: Vec<&&str> = other_form.intersection(&named).collect();
    assert!(
        overlap.is_empty(),
        "case \"other members\": a member the model does not declare date-time on must not be \
         named by the service, found {overlap:?}"
    );
}

/// `at` in the RFC-3339 form a `@timestampFormat("date-time")` member carries.
///
/// Formatted by `aws_smithy_types`, so the suite hand-writes no calendar arithmetic.
fn date_time_string(at: std::time::SystemTime) -> String {
    aws_smithy_types::DateTime::from(at)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// An instant `lead` ahead of now, in that same form.
pub(crate) fn date_time_in(lead: std::time::Duration) -> String {
    date_time_string(std::time::SystemTime::now() + lead)
}

/// An instant `lead` behind now, in that same form.
fn date_time_ago(lead: std::time::Duration) -> String {
    date_time_string(std::time::SystemTime::now() - lead)
}

/// Seed a group whose own session plan is `dl_dr`/`dl_freq`, and return its `Id`.
pub(crate) async fn seed_group(router: &MultiServiceRouter, dl_dr: i64, dl_freq: i64) -> String {
    let (status, created) = create_group(
        router,
        json!({
            "Name": "session-group",
            "LoRaWAN": {
                "RfRegion": "US915",
                "DlClass": "ClassC",
                "DefaultSessionParameters": { "DlDr": dl_dr, "DlFreq": dl_freq },
            },
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seeding a group: expected 201, got {status} {created}"
    );
    created["Id"]
        .as_str()
        .expect("the create mints an Id")
        .to_string()
}

pub(crate) async fn start_session(
    router: &MultiServiceRouter,
    id: &str,
    lorawan: Value,
) -> (StatusCode, Value) {
    call(
        router,
        Method::PUT,
        &format!("/multicast-groups/{id}/session"),
        Some(json!({ "LoRaWAN": lorawan })),
    )
    .await
}

pub(crate) async fn cancel_session(router: &MultiServiceRouter, id: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::DELETE,
        &format!("/multicast-groups/{id}/session"),
        None,
    )
    .await
}

/// The group's reported session plan and lifecycle status, from its reader.
async fn reported_plan(router: &MultiServiceRouter, id: &str) -> (String, Value) {
    let (status, fetched) = get_group(router, id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reading group {id}: expected 200, got {status} {fetched}"
    );
    (
        fetched["Status"].as_str().unwrap_or_default().to_string(),
        fetched["LoRaWAN"]["DefaultSessionParameters"].clone(),
    )
}

/// A session start time is an RFC-3339 STRING on the wire, in every form RFC 3339 writes
/// one, and an accepted session is reported by the group — over a table spanning the
/// published ranges of the plan's members and both presence states of the class-B one.
#[tokio::test]
async fn a_date_time_session_start_time_is_accepted_and_reported() {
    let router = router();

    // (case, the SessionStartTime as it goes on the wire, the session plan around it)
    let cases: Vec<(&str, String, Value)> = vec![
        (
            "a whole-second UTC instant inside the window",
            date_time_string(
                std::time::SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_secs(
                        std::time::SystemTime::now()
                            .duration_since(std::time::SystemTime::UNIX_EPOCH)
                            .expect("a clock after the epoch")
                            .as_secs()
                            + 600,
                    ),
            ),
            json!({ "DlDr": 8, "DlFreq": 923_300_000_i64, "SessionTimeout": SESSION_TIMEOUT_MIN }),
        ),
        (
            "a sub-second instant, which the form carries as a fraction",
            date_time_in(std::time::Duration::from_secs(45 * 60)),
            json!({
                "DlDr": DL_DR_MIN,
                "DlFreq": DL_FREQ_MIN,
                "SessionTimeout": SESSION_TIMEOUT_MAX,
            }),
        ),
        (
            "a long lead inside the window, with the class-B ping slot",
            date_time_string(
                std::time::SystemTime::now() + std::time::Duration::from_secs(47 * 60 * 60),
            ),
            json!({
                "DlDr": DL_DR_MAX,
                "DlFreq": DL_FREQ_MAX,
                "SessionTimeout": 3_600,
                "PingSlotPeriod": PING_SLOT_PERIOD_MIN,
            }),
        ),
    ];

    for (case, start_time, plan) in cases {
        // Each case gets its own group, whose own plan differs from the session's, so a
        // reported value can only have come from the session.
        let id = seed_group(&router, 9, 925_100_000).await;
        let mut lorawan = plan.clone();
        lorawan["SessionStartTime"] = json!(start_time);

        let (status, body) = start_session(&router, &id, lorawan).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: expected 204 for start time {start_time:?}, got {status} {body}"
        );

        let (reported_status, parameters) = reported_plan(&router, &id).await;
        assert_eq!(
            reported_status, MULTICAST_GROUP_STATUS_SESSION_WAITING,
            "case {case:?}: expected the group to report a session waiting, got \
             {reported_status:?}"
        );
        for member in ["DlDr", "DlFreq"] {
            assert_eq!(
                parameters[member],
                plan[member],
                "case {case:?}: expected the accepted session's {member} = {:?}, got {:?}",
                plan[member],
                parameters[member]
            );
        }

        // The group's `CreatedAt` carries no `@timestampFormat`, so it keeps the
        // protocol's epoch-NUMBER default, at the whole-second precision this service
        // stamps a creation time with — the control that says the date-time form reached
        // the members the model annotates and no others.
        let (_, fetched) = get_group(&router, &id).await;
        let created_at = fetched["CreatedAt"].clone();
        assert!(
            created_at.is_number(),
            "case {case:?}: expected CreatedAt as an epoch number, got {created_at}"
        );
        assert_eq!(
            created_at.as_f64().map(f64::fract),
            Some(0.0),
            "case {case:?}: expected a whole-second CreatedAt, got {created_at}"
        );
    }
}

/// A body whose `SessionStartTime` is no instant at all is a bad request, and schedules
/// nothing.
///
/// The rows are forms NO date-time production reads — a date without a time of day, and a
/// string that is not a timestamp — so the case does not pin how any one parser treats a
/// spelling AWS may well accept (a zero UTC offset, say); what it pins is that an
/// unreadable instant is refused and nothing is scheduled.
///
/// Such a body is refused by the front door, before any handler runs, so it is answered in
/// the envelope the stack fronting this resource tree uses — the generic one, whose text
/// travels in `message` with the rejected value quoted, which is what
/// `src/service/refusal_envelope.rs` states (and what the corpus records for the two
/// creates of this same tree). A refusal a HANDLER words, by contrast, carries the
/// modelled `Message` member; the two classes are asserted side by side so the split
/// cannot drift.
#[tokio::test]
async fn a_start_time_that_is_not_an_instant_is_refused() {
    let router = router();

    // (case, the SessionStartTime as it goes on the wire)
    let cases: Vec<(&str, String)> = vec![
        ("a date with no time of day", "2026-11-29".to_string()),
        ("a string that is no instant at all", "not-a-timestamp".to_string()),
        ("an empty string", String::new()),
    ];

    for (case, start_time) in cases {
        let id = seed_group(&router, 9, 925_100_000).await;
        let (status, body) = start_session(
            &router,
            &id,
            json!({
                "DlDr": 8,
                "DlFreq": 923_300_000_i64,
                "SessionStartTime": start_time,
                "SessionTimeout": 120,
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400 for {start_time:?}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        // The front door's own envelope on this resource tree: the text in `message`, and
        // no modelled `Message` member, which is the half of the split this class carries.
        assert!(
            body.get("message").and_then(Value::as_str).is_some(),
            "case {case:?}: expected the front door's own envelope on this tree, got {body}"
        );
        let (reported_status, _) = reported_plan(&router, &id).await;
        assert_eq!(
            reported_status, MULTICAST_GROUP_STATUS_PENDING,
            "case {case:?}: a refused body must schedule nothing, got {reported_status:?}"
        );
    }
}

/// Every member of the downlink session plan must carry a value: the service refuses an
/// absent one by name, in its own constraint sentence, and schedules nothing.
#[tokio::test]
async fn every_member_of_the_session_plan_must_have_a_value() {
    let router = router();
    let full = json!({
        "DlDr": 8,
        "DlFreq": 923_300_000_i64,
        "SessionStartTime": date_time_in(std::time::Duration::from_secs(600)),
        "SessionTimeout": 120,
    });

    // Every member of the plan, as the model spells it — the name the refusal must carry.
    for omitted in ["DlDr", "DlFreq", "SessionStartTime", "SessionTimeout"] {
        let id = seed_group(&router, 9, 925_100_000).await;
        let mut lorawan = full.clone();
        lorawan
            .as_object_mut()
            .expect("the plan is an object")
            .remove(omitted);

        let (status, body) = start_session(&router, &id, lorawan).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {omitted:?}: expected 400 for a plan without it, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {omitted:?}: expected a ValidationException, got {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "1 validation error detected: Value '{omitted}' at 'null' failed to satisfy \
                 constraint: Member must have non-null and nonempty value"
            )),
            "case {omitted:?}: expected the service's own missing-member sentence, got {:?}",
            body["Message"]
        );

        // Nothing was scheduled: the group still reports its own plan and the status of a
        // group with no session.
        let (reported_status, parameters) = reported_plan(&router, &id).await;
        assert_eq!(
            reported_status, MULTICAST_GROUP_STATUS_PENDING,
            "case {omitted:?}: a refused start must schedule nothing, got {reported_status:?}"
        );
        assert_eq!(
            parameters["DlDr"],
            json!(9),
            "case {omitted:?}: a refused start must leave the group's own plan, got {parameters}"
        );
    }
}

/// A session may be scheduled only inside the published window — no sooner than its floor
/// and no later than its ceiling — asserted at both bounds and on either side of each.
#[tokio::test]
async fn a_session_start_time_outside_the_schedule_window_is_refused() {
    let router = router();
    // The margin either side of a bound. The bound itself is what each of those two cases
    // tests, so it is the one value held tight; everything else is far from any bound.
    let margin = std::time::Duration::from_secs(5);

    // (case, the SessionStartTime, whether the service schedules it)
    let cases: Vec<(&str, String, bool)> = vec![
        (
            "an hour in the past",
            date_time_ago(std::time::Duration::from_secs(3_600)),
            false,
        ),
        ("just gone", date_time_ago(margin), false),
        (
            "just below the floor",
            date_time_in(MULTICAST_SESSION_MIN_LEAD - margin),
            false,
        ),
        (
            "just above the floor",
            date_time_in(MULTICAST_SESSION_MIN_LEAD + margin),
            true,
        ),
        (
            "well inside the window",
            date_time_in(std::time::Duration::from_secs(10 * 60)),
            true,
        ),
        (
            "just below the ceiling",
            date_time_in(MULTICAST_SESSION_MAX_LEAD - margin),
            true,
        ),
        (
            "just above the ceiling",
            date_time_in(MULTICAST_SESSION_MAX_LEAD + margin),
            false,
        ),
        (
            "a week out",
            date_time_in(std::time::Duration::from_secs(7 * 24 * 60 * 60)),
            false,
        ),
    ];

    for (case, start_time, schedulable) in cases {
        let id = seed_group(&router, 9, 925_100_000).await;
        let (status, body) = start_session(
            &router,
            &id,
            json!({
                "DlDr": 8,
                "DlFreq": 923_300_000_i64,
                "SessionStartTime": start_time,
                "SessionTimeout": 120,
            }),
        )
        .await;

        if schedulable {
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?}: expected 204 for {start_time:?}, got {status} {body}"
            );
            let (reported_status, _) = reported_plan(&router, &id).await;
            assert_eq!(
                reported_status, MULTICAST_GROUP_STATUS_SESSION_WAITING,
                "case {case:?}: expected the group to report a session waiting, got \
                 {reported_status:?}"
            );
        } else {
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "case {case:?}: expected 400 for {start_time:?}, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {body}"
            );
            assert_eq!(
                body["Message"],
                json!(MULTICAST_SESSION_WINDOW_MESSAGE),
                "case {case:?}: expected the window sentence, got {:?}",
                body["Message"]
            );
            let (reported_status, _) = reported_plan(&router, &id).await;
            assert_eq!(
                reported_status, MULTICAST_GROUP_STATUS_PENDING,
                "case {case:?}: a refused start must schedule nothing, got {reported_status:?}"
            );
        }
    }
}

/// Starting or cancelling a session on a group the store does not hold is the modelled
/// 404, carrying the resource kind and the id the request addressed — for an id that was
/// never minted and for one whose group was deleted. (An id that is not in the minted form
/// at all is refused before the lookup instead; the `multicast_group_id_form` suite covers
/// that class.)
#[tokio::test]
async fn a_session_call_on_a_group_the_store_does_not_hold_is_a_404() {
    let router = router();

    let deleted = seed_group(&router, 9, 925_100_000).await;
    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/multicast-groups/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "deleting the group: expected 204, got {status} {body}"
    );

    // (case, the id the request addresses)
    let cases: Vec<(&str, String)> = vec![
        (
            "an id no create ever minted",
            "d84bf2fb-23ff-4ab2-b695-107000e318dd".to_string(),
        ),
        ("the id of a deleted group", deleted),
        (
            "an id in the minted form with its digits upper-cased",
            "D84BF2FB-23FF-4AB2-B695-107000E318DE".to_string(),
        ),
    ];

    for (case, id) in cases {
        for (operation, answer) in [
            (
                "StartMulticastGroupSession",
                start_session(
                    &router,
                    &id,
                    json!({
                        "DlDr": 8,
                        "DlFreq": 923_300_000_i64,
                        "SessionStartTime": date_time_in(std::time::Duration::from_secs(600)),
                        "SessionTimeout": 120,
                    }),
                )
                .await,
            ),
            ("CancelMulticastGroupSession", cancel_session(&router, &id).await),
        ] {
            let (status, body) = answer;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "case {case:?} on {operation}: expected 404, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?} on {operation}: expected a ResourceNotFoundException, got {body}"
            );
            assert_eq!(
                body["ResourceType"],
                json!("MulticastGroup"),
                "case {case:?} on {operation}: expected the resource kind, got {body}"
            );
            assert_eq!(
                body["ResourceId"],
                json!(id),
                "case {case:?} on {operation}: expected the addressed id, got {body}"
            );
            assert_eq!(
                body["Message"],
                json!(format!(
                    "Cannot complete the step because resource is not found, with resource type \
                     MulticastGroup, resource Id {id}"
                )),
                "case {case:?} on {operation}: expected the not-found sentence, got {:?}",
                body["Message"]
            );
        }
    }
}

/// A scheduled session SHADOWS the group's own session plan; cancelling it hands the plan
/// and the status back, whether or not there was a session to cancel.
#[tokio::test]
async fn a_cancelled_session_hands_the_group_back_its_own_plan() {
    let router = router();
    let id = seed_group(&router, 9, 925_100_000).await;

    // (case, what the step does, the status and DlDr the group must report after it)
    let own_plan = json!(9);
    let session_plan = json!(8);

    let (status, body) = start_session(
        &router,
        &id,
        json!({
            "DlDr": 8,
            "DlFreq": 923_300_000_i64,
            "SessionStartTime": date_time_in(std::time::Duration::from_secs(600)),
            "SessionTimeout": 120,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "scheduling a session: expected 204, got {status} {body}"
    );
    let (reported_status, parameters) = reported_plan(&router, &id).await;
    assert_eq!(
        reported_status, MULTICAST_GROUP_STATUS_SESSION_WAITING,
        "a scheduled session must move the group's status, got {reported_status:?}"
    );
    assert_eq!(
        parameters["DlDr"], session_plan,
        "a scheduled session must shadow the group's own plan, got {parameters}"
    );

    // Cancelling twice: the group ends in the same state both times, because the state a
    // cancel asks for is the state a group with no session is in.
    for attempt in ["the first cancel", "a second cancel"] {
        let (status, body) = cancel_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {attempt:?}: expected 204, got {status} {body}"
        );
        let (reported_status, parameters) = reported_plan(&router, &id).await;
        assert_eq!(
            reported_status, MULTICAST_GROUP_STATUS_PENDING,
            "case {attempt:?}: a cancelled session must hand the status back, got \
             {reported_status:?}"
        );
        assert_eq!(
            parameters["DlDr"], own_plan,
            "case {attempt:?}: a cancelled session must hand the group's own plan back, got \
             {parameters}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// The session READER, `GetMulticastGroupSession`: the session a group holds, read back.
//
// The rules under test, each asserted over a SET of inputs:
//
// * the reader reports the session the accepted start wrote — every member of the plan,
//   with the start instant in the RFC-3339 form `SessionStartTime`'s
//   `@timestampFormat("date-time")` declares, never an epoch number;
// * a group holding no session reports its own downlink channel, with the schedule's own
//   members absent before any start has been accepted and CLEARED once a cancel has taken
//   the session out of the slot a start created;
// * a group the store does not hold is a 404 carrying the resource kind and the id.
// ---------------------------------------------------------------------------------------

/// The session reader's answer for the group `id`.
pub(crate) async fn get_session(router: &MultiServiceRouter, id: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        &format!("/multicast-groups/{id}/session"),
        None,
    )
    .await
}

/// The instant the date-time form in `value` spells, asserting on the way that the value IS
/// that form: a member carrying `@timestampFormat("date-time")` travels as an RFC-3339
/// string, so a number here is the protocol default leaking through.
fn date_time_instant(case: &str, member: &str, value: &Value) -> aws_smithy_types::DateTime {
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected {member} as an RFC-3339 string, got {value}")
    });
    aws_smithy_types::DateTime::from_str(text, aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected {member} to be an RFC-3339 instant, got {text:?} ({error})")
        })
}

/// The session reader reports the session the group holds, over a table spanning the
/// published ranges of the plan's members, both presence states of the class-B one and the
/// forms RFC 3339 writes an instant in — and reports none for a group that holds none.
#[tokio::test]
async fn the_session_reader_reports_the_session_the_group_holds() {
    let router = router();

    // (case, the SessionStartTime as it goes on the wire, the session plan around it)
    let cases: Vec<(&str, String, Value)> = vec![
        (
            "a whole-second UTC instant, at the floor of the plan's ranges",
            date_time_string(
                std::time::SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_secs(
                        std::time::SystemTime::now()
                            .duration_since(std::time::SystemTime::UNIX_EPOCH)
                            .expect("a clock after the epoch")
                            .as_secs()
                            + 10 * 60,
                    ),
            ),
            json!({
                "DlDr": DL_DR_MIN,
                "DlFreq": DL_FREQ_MIN,
                "SessionTimeout": SESSION_TIMEOUT_MIN,
            }),
        ),
        (
            "a sub-second instant, which the form carries as a fraction",
            date_time_in(std::time::Duration::from_secs(45 * 60)),
            json!({
                "DlDr": 8,
                "DlFreq": 923_300_000_i64,
                "SessionTimeout": 1_024,
            }),
        ),
        (
            "a long lead, at the ceiling of the plan's ranges, with the class-B ping slot",
            date_time_in(MULTICAST_SESSION_MAX_LEAD - std::time::Duration::from_secs(3_600)),
            json!({
                "DlDr": DL_DR_MAX,
                "DlFreq": DL_FREQ_MAX,
                "SessionTimeout": SESSION_TIMEOUT_MAX,
                "PingSlotPeriod": PING_SLOT_PERIOD_MIN,
            }),
        ),
    ];

    for (case, start_time, plan) in cases {
        let id = seed_group(&router, 9, 925_100_000).await;

        // Before a start there is no schedule, so the block carries the group's own
        // downlink channel and none of the schedule's members.
        let (status, body) = get_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {case:?}: reading an unstarted group's session must answer 200, got \
             {status} {body}"
        );
        assert_eq!(
            body["LoRaWAN"],
            json!({ "DlDr": 9, "DlFreq": 925_100_000_i64 }),
            "case {case:?}: a group holding no session must report its own downlink \
             channel and none of the schedule's members, got {body}"
        );

        let mut lorawan = plan.clone();
        lorawan["SessionStartTime"] = json!(start_time);
        let (status, body) = start_session(&router, &id, lorawan).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: expected 204 for start time {start_time:?}, got {status} {body}"
        );

        let (status, reported) = get_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {case:?}: reading the session must answer 200, got {status} {reported}"
        );
        let session = reported["LoRaWAN"].clone();
        for member in ["DlDr", "DlFreq", "SessionTimeout"] {
            assert_eq!(
                session[member],
                plan[member],
                "case {case:?}: expected the scheduled {member} = {:?}, got {:?}",
                plan[member],
                session[member]
            );
        }
        // `PingSlotPeriod` is reported only where the session carries one: only a class-B
        // session does, so the row that named none must get none back.
        assert_eq!(
            session.get("PingSlotPeriod").unwrap_or(&Value::Null),
            plan.get("PingSlotPeriod").unwrap_or(&Value::Null),
            "case {case:?}: expected the scheduled PingSlotPeriod = {:?}, got {:?}",
            plan.get("PingSlotPeriod"),
            session.get("PingSlotPeriod")
        );
        let reported_start = date_time_instant(case, "SessionStartTime", &session["SessionStartTime"]);
        let requested_start = date_time_instant(case, "SessionStartTime", &json!(start_time));
        assert_eq!(
            reported_start, requested_start,
            "case {case:?}: expected the session to open at the requested instant \
             {requested_start:?}, got {reported_start:?}"
        );

        // A cancelled session is no longer the group's, so the reader reports the group's
        // own channel again with the schedule CLEARED: the slot the accepted start created
        // stays, holding no instant and the shortest session the model admits.
        let (status, body) = cancel_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: cancelling must answer 204, got {status} {body}"
        );
        let (status, body) = get_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case {case:?}: reading a cancelled session must answer 200, got {status} {body}"
        );
        let cleared = body["LoRaWAN"].clone();
        assert_eq!(
            (cleared["DlDr"].clone(), cleared["DlFreq"].clone()),
            (json!(9), json!(925_100_000_i64)),
            "case {case:?}: a cancelled session must leave the group's own channel to \
             report, got {body}"
        );
        assert_eq!(
            cleared["SessionTimeout"],
            json!(MULTICAST_SESSION_CLEARED_TIMEOUT),
            "case {case:?}: a cleared slot reports the cleared session length, got {body}"
        );
        assert_eq!(
            date_time_instant(case, "SessionStartTime", &cleared["SessionStartTime"]),
            aws_smithy_types::DateTime::from_secs(MULTICAST_SESSION_CLEARED_START_TIME_SECS),
            "case {case:?}: a cleared slot reports the cleared start instant, got {body}"
        );
        assert!(
            cleared.get("PingSlotPeriod").is_none(),
            "case {case:?}: a cleared slot has no ping slot to report, got {body}"
        );
    }
}

/// Reading the session of a group the store does not hold is the modelled 404, for every
/// minted-form id the store cannot resolve.
#[tokio::test]
async fn reading_the_session_of_an_unheld_group_is_not_found() {
    let router = router();

    // A group that existed and was deleted, so the miss is not only about ids never minted.
    let deleted = seed_group(&router, 9, 925_100_000).await;
    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/multicast-groups/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "deleting the group: expected 204, got {status} {body}"
    );

    // (case, the id the request addresses)
    let cases: Vec<(&str, String)> = vec![
        (
            "an id no create ever minted",
            "6f6f2e28-7b0f-4c2b-9d3a-1f0a5c7b6f10".to_string(),
        ),
        ("the id of a deleted group", deleted),
        (
            "an id in the minted form with its digits upper-cased",
            "6F6F2E28-7B0F-4C2B-9D3A-1F0A5C7B6F11".to_string(),
        ),
    ];

    for (case, id) in cases {
        let (status, body) = get_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {case:?}: expected 404, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected a ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            body["ResourceType"],
            json!("MulticastGroup"),
            "case {case:?}: expected the resource kind, got {body}"
        );
        assert_eq!(
            body["ResourceId"],
            json!(id),
            "case {case:?}: expected the addressed id, got {body}"
        );
    }
}
