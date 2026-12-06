// SPDX-License-Identifier: CC0-1.0

//! The THING a wireless device is associated with, across the two services that own the two
//! halves of it.
//!
//! `iotwireless:AssociateWirelessDeviceWithThing` takes "the ARN of the thing to associate
//! with the wireless device" — a record of the AWS IoT control plane, not of AWS IoT Wireless
//! — and AWS resolves it before it stores anything: a thing that plane holds nothing under is
//! refused and no association is written. The two services are separate crates, so the thing
//! one of them resolves is only resolvable because both are mounted on one emulator and AWS
//! IoT Wireless asks AWS IoT over the in-process transport.
//!
//! The rule these rows pin: **an association is stored only for a thing the plane that OWNS
//! that record answers for. A `ThingArn` naming a thing created through `iot:CreateThing` is
//! accepted (HTTP 204) and reads back through `GetWirelessDevice` — the submitted `ThingArn`
//! and the `ThingName` it spells, by which that reader then resolves the device — while one
//! naming a thing the registry holds nothing under is refused 404
//! `ResourceNotFoundException` with the fixed sentence AWS answers and leaves the device
//! exactly as it was.**
//!
//! Only this configuration — AWS IoT Wireless and the AWS IoT control plane mounted on ONE
//! engine, which is what `core/router` ships — makes the resolution observable at all; the
//! parse of a `ThingArn` and what an unanswered question leaves an association at are pinned
//! by the service's own suite
//! (`services/service-com-amazonaws-iotwireless-iotwireless/tests/all/
//! wireless_device_thing_association.rs`).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The account every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";
/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The signing names this suite signs for, which is how the router picks the service that
/// serves each request.
const IOTWIRELESS: &str = "iotwireless";
const IOT: &str = "iot";

/// The sentence `AssociateWirelessDeviceWithThing` answers for a thing the AWS IoT registry
/// holds nothing under, written here as the literal AWS answers rather than read from the
/// implementation, so a wording that drifts away from it fails this suite.
const THING_NOT_FOUND_MESSAGE: &str = "ThingName doesn't exist";

/// `ThingName`'s modelled bound in the AWS IoT family (len 1..128), the longest name a thing
/// can be created under and so the longest a `ThingArn` can spell.
/// Source: `smithy_query(query="operation", operation="CreateThing")` — `thingName`,
/// `length 1..128`, `pattern ^[a-zA-Z0-9:_-]+$`.
const MAX_THING_NAME_CHARS: usize = 128;

type IotWireless =
    service_com_amazonaws_iotwireless_iotwireless::EmulatedService<engine::InMemoryEngine>;
type Iot = service_com_amazonaws_iot_awsiotservice::EmulatedService<engine::InMemoryEngine>;

/// One answer, reduced to what the rows assert on.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_code: String,
    body: Value,
}

impl Answer {
    /// A string member, addressed by JSON pointer so a nested member is one call.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// Whether the answer carries the member at `pointer` at all.
    fn carries(&self, pointer: &str) -> bool {
        self.body.pointer(pointer).is_some()
    }
}

/// AWS IoT Wireless and the AWS IoT control plane over ONE shared engine, as
/// `router/src/lib.rs` mounts them, so IoT Wireless's in-process callback reaches this very
/// IoT.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These rows exercise handler behaviour, not request signing.
        router.set_request_authentication(false);
        router.register_service(IotWireless::new(Arc::clone(&engine)));
        router.register_service(Iot::new(engine));
        Self { router }
    }

    /// Dispatch one request signed for `signing_name`.
    async fn call(
        &self,
        signing_name: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{uri}"))
            .header("host", host)
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(payload)
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        let error_code = if header_code.is_empty() {
            body.get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        } else {
            header_code
        };
        Answer {
            status,
            error_code,
            body,
        }
    }

    /// `iotwireless:CreateDestination` — what a wireless device is registered against.
    async fn create_destination(&self, name: &str) -> Answer {
        self.call(
            IOTWIRELESS,
            "POST",
            "/destinations",
            Some(json!({
                "Name": name,
                "ExpressionType": "RuleName",
                "Expression": format!("rule-for-{name}"),
                "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/iotwireless-destination"),
            })),
        )
        .await
    }

    /// `iotwireless:CreateWirelessDevice`; answers the `Id` it minted.
    async fn create_device(&self, destination: &str) -> String {
        let created = self
            .call(
                IOTWIRELESS,
                "POST",
                "/wireless-devices",
                Some(json!({ "Type": "LoRaWAN", "DestinationName": destination })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "setup: CreateWirelessDevice must answer 201, got {} {:?}",
            created.status, created.body
        );
        created.text("/Id")
    }

    /// `iotwireless:AssociateWirelessDeviceWithThing`.
    async fn associate(&self, device_id: &str, thing_arn: &str) -> Answer {
        self.call(
            IOTWIRELESS,
            "PUT",
            &format!("/wireless-devices/{device_id}/thing"),
            Some(json!({ "ThingArn": thing_arn })),
        )
        .await
    }

    /// `iotwireless:GetWirelessDevice` for one identifier kind.
    async fn read_device(&self, identifier_type: &str, identifier: &str) -> Answer {
        self.call(
            IOTWIRELESS,
            "GET",
            &format!("/wireless-devices/{identifier}?identifierType={identifier_type}"),
            None,
        )
        .await
    }

    /// `iot:CreateThing` — the record a `thing/` ARN names.
    async fn create_thing(&self, name: &str) -> Answer {
        self.call(IOT, "POST", &format!("/things/{name}"), Some(json!({})))
            .await
    }

    /// `iot:DeleteThing` — so a thing can stop existing between two associations.
    async fn delete_thing(&self, name: &str) -> Answer {
        self.call(IOT, "DELETE", &format!("/things/{name}"), None)
            .await
    }
}

/// The ARN of an AWS IoT thing of this account and Region.
fn thing_arn(name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT}:thing/{name}")
}

/// RULE: an association is stored only for a thing the AWS IoT registry answers for, and what
/// it stores is read back by the device's own reader.
#[tokio::test]
async fn an_association_is_stored_only_for_a_thing_iot_holds() {
    let emulator = Emulator::new();
    let destination = "AssocThingDest";
    let created = emulator.create_destination(destination).await;
    assert_eq!(
        created.status, 201,
        "setup: CreateDestination must answer 201, got {} {:?}",
        created.status, created.body
    );

    let longest = "a".repeat(MAX_THING_NAME_CHARS);
    // The rows differ along the thing NAME — each form the IoT family's `ThingName` admits,
    // including the one at its published bound — and along whether the registry holds it.
    let rows: Vec<(&str, String, bool)> = vec![
        ("a thing IoT holds", "RegisteredSensor".to_string(), true),
        (
            "a name carrying the admitted punctuation",
            "fleet_eu-1:a".to_string(),
            true,
        ),
        ("a name of digits alone", "12345".to_string(), true),
        ("a name at the published bound", longest, true),
        (
            "a thing IoT holds nothing under",
            "NeverCreatedSensor".to_string(),
            false,
        ),
        (
            "a name that differs from a held one in case alone",
            "registeredsensor".to_string(),
            false,
        ),
        (
            "a name that is a prefix of a held one",
            "RegisteredSenso".to_string(),
            false,
        ),
    ];

    for (case, name, registry_holds) in &rows {
        if *registry_holds {
            let setup = emulator.create_thing(name).await;
            assert_eq!(
                setup.status, 200,
                "setup {case:?}: CreateThing({name}) must answer 200, got {} {:?}",
                setup.status, setup.body
            );
        }
    }

    for (case, name, registry_holds) in &rows {
        // One device per row, so what a row asserts about a device's own record is its own.
        let device_id = emulator.create_device(destination).await;
        let arn = thing_arn(name);
        let answered = emulator.associate(&device_id, &arn).await;

        if *registry_holds {
            assert_eq!(
                answered.status, 204,
                "case {case:?}: an association with {arn:?} must answer 204, got {} {:?}",
                answered.status, answered.body
            );
            let stored = emulator.read_device("WirelessDeviceId", &device_id).await;
            assert_eq!(
                (stored.status, stored.text("/ThingArn"), stored.text("/ThingName")),
                (200, arn.clone(), name.clone()),
                "case {case:?}: the device must report the thing it was associated with, \
                 got {} {:?}",
                stored.status,
                stored.body
            );
            // The stored name is what the reader's `ThingName` identifier kind resolves by.
            let by_thing = emulator.read_device("ThingName", name).await;
            assert_eq!(
                (by_thing.status, by_thing.text("/Id")),
                (200, device_id.clone()),
                "case {case:?}: the device must resolve by its thing name, got {} {:?}",
                by_thing.status,
                by_thing.body
            );
        } else {
            assert_eq!(
                answered.status, 404,
                "case {case:?}: a thing IoT holds nothing under must be refused 404, got {} \
                 {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.error_code, "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException, got {:?}",
                answered.error_code
            );
            assert_eq!(
                answered.text("/Message"),
                THING_NOT_FOUND_MESSAGE,
                "case {case:?}: expected the fixed sentence AWS answers, got {:?}",
                answered.body
            );
            let stored = emulator.read_device("WirelessDeviceId", &device_id).await;
            assert!(
                !stored.carries("/ThingArn") && !stored.carries("/ThingName"),
                "case {case:?}: a refused association must persist nothing, got {:?}",
                stored.body
            );
        }
    }
}

/// RULE: the resolution follows the IoT record, so the identical call is refused before the
/// thing exists, served once it is created, and refused again once it is gone — while the
/// association already stored is left exactly as it stands.
#[tokio::test]
async fn the_identical_call_follows_the_things_existence_in_iot() {
    let emulator = Emulator::new();
    let destination = "LateThingDest";
    emulator.create_destination(destination).await;
    let device_id = emulator.create_device(destination).await;

    let name = "LateSensor";
    let arn = thing_arn(name);

    let refused = emulator.associate(&device_id, &arn).await;
    assert_eq!(
        (refused.status, refused.text("/Message")),
        (404, THING_NOT_FOUND_MESSAGE.to_string()),
        "before the thing exists: expected the fixed refusal, got {} {:?}",
        refused.status,
        refused.body
    );

    let setup = emulator.create_thing(name).await;
    assert_eq!(
        setup.status, 200,
        "creating the thing in IoT must answer 200, got {} {:?}",
        setup.status, setup.body
    );

    let served = emulator.associate(&device_id, &arn).await;
    assert_eq!(
        served.status, 204,
        "once the thing exists: the identical call must be served, got {} {:?}",
        served.status, served.body
    );

    // A thing that stops existing: it is deleted in the plane that owns it, and the next
    // identical call is refused again — the resolution reads that plane's records rather
    // than remembering what it once answered — while the device keeps the association the
    // served call wrote.
    let gone = emulator.delete_thing(name).await;
    assert_eq!(
        gone.status, 200,
        "deleting the thing must answer 200, got {} {:?}",
        gone.status, gone.body
    );
    let refused = emulator.associate(&device_id, &arn).await;
    assert_eq!(
        (refused.status, refused.text("/Message")),
        (404, THING_NOT_FOUND_MESSAGE.to_string()),
        "after the thing is deleted: expected the fixed refusal, got {} {:?}",
        refused.status,
        refused.body
    );
    let stored = emulator.read_device("WirelessDeviceId", &device_id).await;
    assert_eq!(
        (stored.text("/ThingArn"), stored.text("/ThingName")),
        (arn, name.to_string()),
        "the refused call must leave the association the served call wrote, got {:?}",
        stored.body
    );
}
