// SPDX-License-Identifier: CC0-1.0

//! Associating a wireless device with an AWS IoT thing, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded request:
//! `AssociateWirelessDeviceWithThing` resolves the device it addresses against this
//! service's own records and the thing against the plane that OWNS thing records, and stores
//! the pair on the device — so every reader of the device reports the `ThingArn` the request
//! named and the `ThingName` that ARN spells, and `GetWirelessDevice`'s `ThingName`
//! identifier kind resolves the device by that name. The association is single-valued, so a
//! later associate re-points it, and `DisassociateWirelessDeviceFromThing` releases it — both
//! members at once. A `ThingArn` that names no thing of that plane at all is refused 404
//! `ResourceNotFoundException`, as is an `Id` the account holds no device under, and a refused
//! call persists nothing.
//!
//! THIS assembly mounts AWS IoT Wireless alone, so nothing here can ANSWER whether the
//! registry holds a thing — and a question nothing answered refuses nothing, which is why a
//! well-formed thing ARN is accepted in every row below. The other half of the rule — the
//! registry's own answer deciding the association — can only be asked where both services
//! are mounted, and is asserted in `core/router/tests/all/
//! iotwireless_device_thing_association.rs`.
//!
//! The wire harness is the one the sibling destination/device suite already has:
//! `tests/all/*.rs` are modules of ONE test target, so `router`, `call` and `error_code` are
//! shared from there rather than copied.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::destination_and_wireless_device_lifecycle::{call, error_code, router};

/// The sentence a thing the AWS IoT registry does not hold is refused with. Spelled out here
/// rather than imported, so a changed sentence fails this suite.
const THING_NOT_FOUND: &str = "ThingName doesn't exist";

/// The sentence an `Id` the account holds no wireless device under is refused with, spelled
/// out for the same reason.
const DEVICE_NOT_FOUND: &str = "WirelessDevice record not found";

/// `ThingName`'s modelled bound in the AWS IoT family (len 1..128), which is what bounds the
/// name a `ThingArn` can spell.
/// Source: `smithy_query(query="operation", operation="DescribeThing")` — `thingName`,
/// `length 1..128`, `pattern ^[a-zA-Z0-9:_-]+$`.
const MAX_THING_NAME_CHARS: usize = 128;

/// Create one destination, so the devices below have something to register against.
async fn seed_destination(router: &MultiServiceRouter, name: &str) {
    let (status, body) = call(
        router,
        Method::POST,
        "/destinations",
        Some(json!({
            "Name": name,
            "ExpressionType": "RuleName",
            "Expression": format!("rule-for-{name}"),
            "RoleArn": "arn:aws:iam::000000000000:role/iotwireless-destination",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seeding destination {name}: expected 201, got {status} {body}"
    );
}

/// Create one wireless device and return its `Id`.
async fn seed_device(router: &MultiServiceRouter, destination: &str) -> String {
    let (status, created) = call(
        router,
        Method::POST,
        "/wireless-devices",
        Some(json!({ "Type": "LoRaWAN", "DestinationName": destination })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seeding a wireless device: expected 201, got {status} {created}"
    );
    created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("seeding a wireless device: no Id in {created}"))
        .to_string()
}

/// `AssociateWirelessDeviceWithThing` over the wire.
async fn associate(
    router: &MultiServiceRouter,
    device_id: &str,
    thing_arn: &str,
) -> (StatusCode, Value) {
    call(
        router,
        Method::PUT,
        &format!("/wireless-devices/{device_id}/thing"),
        Some(json!({ "ThingArn": thing_arn })),
    )
    .await
}

/// `DisassociateWirelessDeviceFromThing` over the wire.
async fn disassociate(router: &MultiServiceRouter, device_id: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::DELETE,
        &format!("/wireless-devices/{device_id}/thing"),
        None,
    )
    .await
}

/// `GetWirelessDevice` for one identifier kind.
async fn read_device(
    router: &MultiServiceRouter,
    identifier_type: &str,
    identifier: &str,
) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        &format!("/wireless-devices/{identifier}?identifierType={identifier_type}"),
        None,
    )
    .await
}

/// What `GetWirelessDevice` reports for the device `id`, which must resolve.
async fn device(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = read_device(router, "WirelessDeviceId", id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: GetWirelessDevice({id}) must succeed, got {status} {body}"
    );
    body
}

/// One row of the table below: the `ThingArn` a request names, and the `ThingName` it spells
/// — `None` for a value that names no thing of the AWS IoT control plane at all.
struct Row {
    case: &'static str,
    thing_arn: String,
    names: Option<String>,
}

/// The rows: every form the rule generalises over — the partition, the Region, the
/// punctuation `ThingName` admits, the name at its published bound and one past it, a name
/// outside its character set, another resource type of the same vendor, another vendor, and
/// values that are no ARN at all.
fn rows() -> Vec<Row> {
    let longest = "a".repeat(MAX_THING_NAME_CHARS);
    let too_long = "a".repeat(MAX_THING_NAME_CHARS + 1);
    vec![
        Row {
            case: "a thing of this Region",
            thing_arn: "arn:aws:iot:us-west-2:000000000000:thing/sensor-1".to_string(),
            names: Some("sensor-1".to_string()),
        },
        Row {
            case: "a thing of another Region",
            thing_arn: "arn:aws:iot:eu-west-2:000000000000:thing/sensor-eu".to_string(),
            names: Some("sensor-eu".to_string()),
        },
        Row {
            case: "a thing of another partition, whose name carries the admitted punctuation",
            thing_arn: "arn:aws-us-gov:iot:us-gov-west-1:000000000000:thing/Gov_Core-1"
                .to_string(),
            names: Some("Gov_Core-1".to_string()),
        },
        Row {
            case: "a name at the published length bound",
            thing_arn: format!("arn:aws:iot:us-west-2:000000000000:thing/{longest}"),
            names: Some(longest),
        },
        Row {
            case: "a name one character past that bound, which no reader addresses",
            thing_arn: format!("arn:aws:iot:us-west-2:000000000000:thing/{too_long}"),
            names: None,
        },
        Row {
            case: "a name outside the character set that shape admits",
            thing_arn: "arn:aws:iot:us-west-2:000000000000:thing/sp ace".to_string(),
            names: None,
        },
        Row {
            case: "a thing GROUP, which is another resource of the same vendor",
            thing_arn: "arn:aws:iot:us-west-2:000000000000:thinggroup/Fleet".to_string(),
            names: None,
        },
        Row {
            case: "a certificate of the same vendor",
            thing_arn: "arn:aws:iot:us-west-2:000000000000:certificate/abc".to_string(),
            names: None,
        },
        Row {
            case: "a thing-shaped resource of another vendor",
            thing_arn: "arn:aws:iotwireless:us-west-2:000000000000:thing/sensor-1".to_string(),
            names: None,
        },
        Row {
            case: "an ARN with no name under the resource type",
            thing_arn: "arn:aws:iot:us-west-2:000000000000:thing/".to_string(),
            names: None,
        },
        Row {
            case: "a bare name that is no ARN",
            thing_arn: "sensor-1".to_string(),
            names: None,
        },
    ]
}

/// An accepted association is what every reader of the device then reports — the `ThingArn`
/// the request named and the `ThingName` that ARN spells — and a `ThingArn` that names no
/// thing of the AWS IoT control plane is refused 404 while persisting nothing.
#[tokio::test]
async fn an_association_stores_the_thing_its_arn_names() {
    let router = router();
    seed_destination(&router, "ThingDest").await;

    for row in rows() {
        // One device per row, so what a row asserts about the device's own record is its own.
        let device_id = seed_device(&router, "ThingDest").await;
        let before = device(&router, row.case, &device_id).await;
        assert!(
            before.get("ThingName").is_none() && before.get("ThingArn").is_none(),
            "case {:?}: a created device carries no thing, got {before}",
            row.case
        );

        let (status, answered) = associate(&router, &device_id, &row.thing_arn).await;
        match &row.names {
            Some(thing_name) => {
                assert_eq!(
                    status,
                    StatusCode::NO_CONTENT,
                    "case {:?}: expected 204 for {:?}, got {status} {answered}",
                    row.case,
                    row.thing_arn
                );
                assert!(
                    answered.as_object().is_none_or(|members| members.is_empty()),
                    "case {:?}: a 204 carries no response members, got {answered}",
                    row.case
                );

                let read = device(&router, row.case, &device_id).await;
                assert_eq!(
                    read["ThingArn"],
                    json!(row.thing_arn),
                    "case {:?}: expected the submitted ThingArn, got {:?}",
                    row.case,
                    read["ThingArn"]
                );
                assert_eq!(
                    read["ThingName"],
                    json!(thing_name),
                    "case {:?}: expected the ThingName {thing_name:?}, got {:?}",
                    row.case,
                    read["ThingName"]
                );

                // The association is what the `ThingName` identifier kind resolves by, so
                // the same device is reachable through the thing it now carries.
                let (status, by_thing) = read_device(&router, "ThingName", thing_name).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "case {:?}: the device must resolve by its thing name, got {status} \
                     {by_thing}",
                    row.case
                );
                assert_eq!(
                    by_thing["Id"],
                    json!(device_id),
                    "case {:?}: expected the device {device_id}, got {:?}",
                    row.case,
                    by_thing["Id"]
                );
            }
            None => {
                assert_eq!(
                    status,
                    StatusCode::NOT_FOUND,
                    "case {:?}: expected 404 for {:?}, got {status} {answered}",
                    row.case,
                    row.thing_arn
                );
                assert_eq!(
                    error_code(&answered),
                    "ResourceNotFoundException",
                    "case {:?}: expected ResourceNotFoundException, got {answered}",
                    row.case
                );
                assert_eq!(
                    answered["Message"],
                    json!(THING_NOT_FOUND),
                    "case {:?}: expected {THING_NOT_FOUND:?}, got {:?}",
                    row.case,
                    answered["Message"]
                );

                let read = device(&router, row.case, &device_id).await;
                assert!(
                    read.get("ThingName").is_none() && read.get("ThingArn").is_none(),
                    "case {:?}: a refused association must persist nothing, got {read}",
                    row.case
                );
            }
        }
    }
}

/// A device's thing association is single-valued: asking for the one that already holds is
/// the same success again, and associating the device with another thing re-points it, so the
/// name it carried no longer resolves it.
#[tokio::test]
async fn a_later_association_re_points_the_devices_thing() {
    let router = router();
    seed_destination(&router, "RepointDest").await;
    let device_id = seed_device(&router, "RepointDest").await;

    // (case, the thing ARN, the name it spells)
    let series = [
        (
            "the first thing",
            "arn:aws:iot:us-west-2:000000000000:thing/repoint-first",
            "repoint-first",
        ),
        (
            "the same thing again",
            "arn:aws:iot:us-west-2:000000000000:thing/repoint-first",
            "repoint-first",
        ),
        (
            "another thing in another Region",
            "arn:aws:iot:ap-south-1:000000000000:thing/repoint-second",
            "repoint-second",
        ),
    ];

    let mut previous: Option<&str> = None;
    for (case, thing_arn, thing_name) in series {
        let (status, answered) = associate(&router, &device_id, thing_arn).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: expected 204, got {status} {answered}"
        );

        let read = device(&router, case, &device_id).await;
        assert_eq!(
            (&read["ThingArn"], &read["ThingName"]),
            (&json!(thing_arn), &json!(thing_name)),
            "case {case:?}: expected ({thing_arn:?}, {thing_name:?}), got ({:?}, {:?})",
            read["ThingArn"],
            read["ThingName"]
        );

        if let Some(dropped) = previous.filter(|dropped| *dropped != thing_name) {
            let (status, body) = read_device(&router, "ThingName", dropped).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "case {case:?}: the dropped thing {dropped:?} must resolve no device, got \
                 {status} {body}"
            );
        }
        previous = Some(thing_name);
    }
}

/// The device end of the association is resolved against real state: an `Id` the account
/// holds no device under is a 404 that persists nothing, whatever form that id takes.
#[tokio::test]
async fn an_absent_device_is_not_found() {
    let router = router();
    seed_destination(&router, "MissingThingDest").await;
    let device_id = seed_device(&router, "MissingThingDest").await;
    let thing_arn = "arn:aws:iot:us-west-2:000000000000:thing/missing-device-thing";

    let cases = [
        (
            "an id nothing was created under",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        ("the device's id in the wrong case", device_id.to_uppercase()),
        ("an id that is not a uuid", "not-a-device".to_string()),
        ("an id that is one character", "x".to_string()),
    ];

    for (case, id) in &cases {
        let (status, answered) = associate(&router, id, thing_arn).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {case:?}: expected 404, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {answered}"
        );
        assert_eq!(
            answered["Message"],
            json!(DEVICE_NOT_FOUND),
            "case {case:?}: expected {DEVICE_NOT_FOUND:?}, got {:?}",
            answered["Message"]
        );

        let read = device(&router, case, &device_id).await;
        assert!(
            read.get("ThingName").is_none() && read.get("ThingArn").is_none(),
            "case {case:?}: a refused call must leave the real device untouched, got {read}"
        );
    }

    // The real device still associates after every refusal.
    let (status, answered) = associate(&router, &device_id, thing_arn).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the real device must still associate, got {status} {answered}"
    );
}

/// A release clears BOTH halves of the association at once, so the device stops reporting a
/// thing and the name it carried resolves no device; a device that carries none is left with
/// none, which is the same success again; and the device can be associated afresh afterwards.
#[tokio::test]
async fn a_release_clears_the_devices_thing() {
    let router = router();
    seed_destination(&router, "ReleaseDest").await;

    // The rows differ along the state the device is released FROM: one carrying a thing, and
    // one carrying none at all.
    let associated = seed_device(&router, "ReleaseDest").await;
    let thing_arn = "arn:aws:iot:us-west-2:000000000000:thing/release-sensor";
    let thing_name = "release-sensor";
    let (status, answered) = associate(&router, &associated, thing_arn).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "setup: the association must succeed, got {status} {answered}"
    );
    let never = seed_device(&router, "ReleaseDest").await;

    for (case, id) in [
        ("a device carrying a thing", associated.clone()),
        ("a device carrying none", never),
    ] {
        // Twice, so releasing what is already released is the same success.
        for attempt in 1..=2 {
            let (status, answered) = disassociate(&router, &id).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?} attempt {attempt}: expected 204, got {status} {answered}"
            );
            let read = device(&router, case, &id).await;
            assert!(
                read.get("ThingName").is_none() && read.get("ThingArn").is_none(),
                "case {case:?} attempt {attempt}: a released device reports no thing, got \
                 {read}"
            );
        }
    }

    // The released name resolves no device, and the device takes an association again.
    let (status, body) = read_device(&router, "ThingName", thing_name).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the released thing {thing_name:?} must resolve no device, got {status} {body}"
    );
    let (status, answered) = associate(&router, &associated, thing_arn).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "a released device must associate again, got {status} {answered}"
    );
    let read = device(&router, "a re-associated device", &associated).await;
    assert_eq!(
        (&read["ThingArn"], &read["ThingName"]),
        (&json!(thing_arn), &json!(thing_name)),
        "a re-associated device must report the thing again, got {read}"
    );

    // The device end of a release is resolved against real state too.
    for (case, id) in [
        (
            "an id nothing was created under",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        ("an id that is not a uuid", "not-a-device".to_string()),
    ] {
        let (status, answered) = disassociate(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {case:?}: expected 404, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {answered}"
        );
        assert_eq!(
            answered["Message"],
            json!(DEVICE_NOT_FOUND),
            "case {case:?}: expected {DEVICE_NOT_FOUND:?}, got {:?}",
            answered["Message"]
        );
        // The refusal left the real device's association where it was.
        let read = device(&router, case, &associated).await;
        assert_eq!(
            (&read["ThingArn"], &read["ThingName"]),
            (&json!(thing_arn), &json!(thing_name)),
            "case {case:?}: a refused release must change nothing, got {read}"
        );
    }
}
