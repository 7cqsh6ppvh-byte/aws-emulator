// SPDX-License-Identifier: CC0-1.0

//! What a `RegisterApplication$ComponentsInfo` entry may declare its `ComponentType` as.
//!
//! RULE under test: a handler checks an input member against the value set the model
//! documents for THAT member, which for a member whose own documentation narrows the enum
//! shape it targets is narrower than the shape's catalogue. `ComponentInfo$ComponentType`
//! targets the service's shared `ComponentType` enum — that shape also reports the type of
//! every component a read returns (`Component$ComponentType`,
//! `ComponentSummary$ComponentType`), so it admits every type a component can BE — while
//! the member's own documentation admits one value for what a DECLARATION may carry
//! (`smithy_query(query="shape", shape="ComponentInfo")`, member `ComponentType`: "This
//! string is the type of the component. Accepted value is `WD`"), which is what the member
//! is for: "component details to which the SAP ABAP application is attached, such as Web
//! Dispatcher". A declaration outside that set is refused with the modelled
//! `ValidationException` (HTTP 400) before anything is stored, so no application, no
//! operation record and no component is left behind; one inside it is served and read back
//! out of what the registration persisted.
//!
//! The rows span what the rule generalises over: every value of the model's own
//! `ComponentType` catalogue (so a value added to the enum is exercised here rather than
//! going untested), values the enum shape does not admit at all, where the offending entry
//! sits among entries the member does accept (first, middle, last), how many entries the
//! declaration carries (1 up to the 5 `ComponentInfoList` admits), and both application
//! types.
//!
//! Every call goes through `MultiServiceRouter::dispatch` (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint walk, the handler and the response serialization all run exactly as they do
//! in the emulator binary. Nothing reaches into `crate::state`: a declaration is only
//! believed when a later `ListComponents` / `GetComponent` call reports it back.

use serde_json::{json, Map, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::COMPONENT_TYPE_VALUES;
use service_com_amazonaws_ssmsap_ssmsap::state::{
    DECLARABLE_COMPONENT_TYPE_VALUES, MAX_DECLARED_COMPONENTS,
};

use crate::application_lifecycle::{settle, valid_registration, Emulator, Reply};
use crate::persisted_enum_catalogues::expected_refusal;
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The Amazon EC2 instance every declaration here names: the instance
/// [`valid_registration`] registers the application on, in the form the modelled
/// `InstanceId` admits (`^i-[\w\d]{8}$|^i-[\w\d]{17}$`).
const INSTANCE: &str = "i-0123456789abcdef0";

/// The `ComponentType` of the SAP HANA component of an application's own SAP system, which
/// a registration naming a `Sid` describes without declaring it: one of the model's
/// `ComponentType` values, and the one no declaration can carry.
const HANA: &str = "HANA";

/// The modelled error code and status a reference naming no registered application is
/// refused with by `ListComponents`
/// (`smithy_query(query="operation", operation="ListComponents")`:
/// `ResourceNotFoundException`, `@httpError 404`).
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// A `RegisterApplication` body for `application_id` of `app_type` declaring one
/// `ComponentsInfo` entry per `(ComponentType, Sid)` of `declared`.
fn registration(app_type: &str, application_id: &str, declared: &[(&str, &str)]) -> Value {
    let mut body = valid_registration(application_id, app_type);
    let members: &mut Map<String, Value> = body
        .as_object_mut()
        .expect("a registration body is a JSON object");
    members.insert(
        "ComponentsInfo".to_string(),
        Value::Array(
            declared
                .iter()
                .map(|(component_type, sid)| {
                    json!({
                        "ComponentType": component_type,
                        "Sid": sid,
                        "Ec2InstanceId": INSTANCE,
                    })
                })
                .collect(),
        ),
    );
    body
}

/// A System ID of the modelled `SID` form (`^[A-Z][A-Z0-9]{2}$`) for the `index`th entry
/// of a declaration, so entries that differ only in position name different components.
fn sid(index: usize) -> String {
    format!("S{index:02}")
}

/// `ListComponents` for `application_id`.
async fn list_components(emulator: &Emulator, application_id: &str) -> Reply {
    emulator
        .send("/list-components", json!({"ApplicationId": application_id}))
        .await
}

/// The `(ComponentId, ComponentType)` of every component a `ListComponents` reply reports,
/// sorted, so a row compares the set rather than one order.
fn listed(reply: &Reply) -> Vec<(String, String)> {
    let mut reported: Vec<(String, String)> = reply
        .member("Components")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|component| {
            let field = |name: &str| {
                component
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (field("ComponentId"), field("ComponentType"))
        })
        .collect();
    reported.sort();
    reported
}

/// Assert that the refused registration `application_id` left nothing behind: the
/// application resolves to nothing, so neither does any component of it.
async fn assert_nothing_registered(emulator: &Emulator, case: &str, application_id: &str) {
    let application = emulator
        .send("/get-application", json!({"ApplicationId": application_id}))
        .await;
    // `GetApplication` models no `ResourceNotFoundException`, so an unresolvable reference
    // is refused as a 400 rather than answered with an application.
    assert_eq!(
        application.status, 400,
        "case {case:?}: a refused registration stores no application, got {application:?}"
    );
    let components = list_components(emulator, application_id).await;
    assert_eq!(
        components.status, 404,
        "case {case:?}: a refused registration leaves no components to list, got \
         {components:?}"
    );
    assert_eq!(
        components.code(),
        RESOURCE_NOT_FOUND_EXCEPTION,
        "case {case:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got {components:?}"
    );
}

/// RULE: a declaration carrying a `ComponentType` the member accepts is served; one
/// carrying any other value of the model's `ComponentType` catalogue is refused as a 400
/// `ValidationException` worded by the one sentence this service refuses an off-catalogue
/// value with, and stores nothing.
#[tokio::test]
async fn a_declaration_carries_only_a_component_type_the_member_accepts() {
    for component_type in COMPONENT_TYPE_VALUES {
        for app_type in ["SAP_ABAP", "HANA"] {
            let case = format!("{app_type} declaring {component_type}");
            let emulator = Emulator::new();
            let application_id = "declared-type";
            let reply = emulator
                .send(
                    "/register-application",
                    registration(app_type, application_id, &[(component_type, &sid(0))]),
                )
                .await;

            if DECLARABLE_COMPONENT_TYPE_VALUES.contains(component_type) {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: a type the member accepts is served, got {reply:?}"
                );
                continue;
            }

            assert_eq!(
                reply.status, 400,
                "case {case:?}: a type the member does not accept is refused, got {reply:?}"
            );
            assert_eq!(
                reply.code(),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
            );
            let stated = message(&reply);
            let expected = expected_refusal(
                "ComponentType",
                DECLARABLE_COMPONENT_TYPE_VALUES,
                component_type,
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            assert_nothing_registered(&emulator, &case, application_id).await;
            // And still nothing once the change the clock would have owed an accepted
            // registration has fallen due, so what the reads above reported is not merely
            // a registration still under way.
            settle().await;
            assert_nothing_registered(&emulator, &case, application_id).await;
        }
    }
}

/// RULE: the refusal is about the ENTRY, wherever it sits and however many entries the
/// declaration carries — so one unaccepted entry refuses the whole registration, and the
/// accepted entries beside it are stored for nobody.
#[tokio::test]
async fn one_unaccepted_entry_refuses_the_whole_declaration() {
    let unaccepted: Vec<&str> = COMPONENT_TYPE_VALUES
        .iter()
        .copied()
        .filter(|component_type| !DECLARABLE_COMPONENT_TYPE_VALUES.contains(component_type))
        .collect();
    assert!(
        !unaccepted.is_empty(),
        "the model's ComponentType catalogue must hold a value the declaring member does \
         not accept, got {COMPONENT_TYPE_VALUES:?} against {DECLARABLE_COMPONENT_TYPE_VALUES:?}"
    );

    for component_type in unaccepted {
        // Entries the member DOES accept: one, and one short of the bound the model puts
        // on a declaration, so the offending entry fits beside them at every position.
        for accepted in [1, MAX_DECLARED_COMPONENTS - 1] {
            for position in 0..=accepted {
                let emulator = Emulator::new();
                let application_id = "declared-type-position";
                let mut declared: Vec<(&str, String)> = (0..accepted)
                    .map(|index| (DECLARABLE_COMPONENT_TYPE_VALUES[0], sid(index)))
                    .collect();
                declared.insert(position, (component_type, sid(accepted)));
                let case =
                    format!("{component_type} at position {position} of {declared:?}");
                let entries: Vec<(&str, &str)> = declared
                    .iter()
                    .map(|(component_type, sid)| (*component_type, sid.as_str()))
                    .collect();

                let reply = emulator
                    .send(
                        "/register-application",
                        registration("SAP_ABAP", application_id, &entries),
                    )
                    .await;
                assert_eq!(
                    reply.status, 400,
                    "case {case:?}: one unaccepted entry refuses the registration, got \
                     {reply:?}"
                );
                assert_eq!(
                    reply.code(),
                    VALIDATION_EXCEPTION,
                    "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
                );
                let stated = message(&reply);
                let expected = expected_refusal(
                    "ComponentType",
                    DECLARABLE_COMPONENT_TYPE_VALUES,
                    component_type,
                );
                assert_eq!(
                    stated, expected,
                    "case {case:?}: expected {expected:?}, got {stated:?}"
                );
                assert_nothing_registered(&emulator, &case, application_id).await;
            }
        }
    }
}

/// RULE: a value the enum shape itself does not admit is refused too — the member accepts
/// a value only when it is in the documented set, whatever form the value takes.
#[tokio::test]
async fn a_value_outside_the_enum_shape_is_refused_as_well() {
    // The declarable value respelt in either case, a value no catalogue of this service
    // holds, the empty value, and the whole catalogue sent as one value.
    let declarable = DECLARABLE_COMPONENT_TYPE_VALUES[0];
    let rows: Vec<String> = vec![
        declarable.to_lowercase(),
        format!("{declarable} "),
        "NotAComponentType".to_string(),
        String::new(),
        COMPONENT_TYPE_VALUES.join(", "),
    ];

    for value in rows {
        let emulator = Emulator::new();
        let application_id = "declared-type-off-shape";
        let case = format!("ComponentType {value:?}");
        let reply = emulator
            .send(
                "/register-application",
                registration("SAP_ABAP", application_id, &[(value.as_str(), &sid(0))]),
            )
            .await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: a value the member does not accept is refused, got {reply:?}"
        );
        assert_eq!(
            reply.code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
        );
        let stated = message(&reply);
        assert!(
            !stated.is_empty(),
            "case {case:?}: a refusal states what was wrong, got {reply:?}"
        );
        assert_nothing_registered(&emulator, &case, application_id).await;
    }
}

/// RULE, end to end: what the member DOES accept is stored and read back out of the
/// registration — one component per distinct entry, carrying the type it was declared
/// with, beside the SAP HANA component of the SAP system the registration's own `Sid`
/// names, which no declaration can carry.
#[tokio::test]
async fn an_accepted_declaration_is_read_back_out_of_the_registration() {
    for app_type in ["SAP_ABAP", "HANA"] {
        for count in 1..=MAX_DECLARED_COMPONENTS {
            let emulator = Emulator::new();
            let application_id = "declared-type-roundtrip";
            let case = format!("{app_type} declaring {count} components");
            let sids: Vec<String> = (0..count).map(sid).collect();
            let entries: Vec<(&str, &str)> = sids
                .iter()
                .map(|sid| (DECLARABLE_COMPONENT_TYPE_VALUES[0], sid.as_str()))
                .collect();

            let body = registration(app_type, application_id, &entries);
            // A registration that names a System ID describes the SAP HANA component of
            // its own SAP system as well; one that names none describes no such component.
            let own_sid = body
                .get("Sid")
                .and_then(Value::as_str)
                .map(str::to_string);
            let reply = emulator.send("/register-application", body).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected 200 from RegisterApplication, got {reply:?}"
            );

            // Discovery runs as part of the registration, so the components it describes
            // are the application's once the clock has made that registration due.
            settle().await;
            let mut expected: Vec<(String, String)> = entries
                .iter()
                .map(|(component_type, sid)| {
                    (
                        format!("{sid}-{component_type}"),
                        (*component_type).to_string(),
                    )
                })
                .collect();
            if let Some(own_sid) = own_sid {
                expected.push((format!("{own_sid}-{HANA}"), HANA.to_string()));
            }
            expected.sort();

            let components = list_components(&emulator, application_id).await;
            assert_eq!(
                components.status, 200,
                "case {case:?}: expected 200 from ListComponents, got {components:?}"
            );
            assert_eq!(
                listed(&components),
                expected,
                "case {case:?}: expected the declared components beside the system's own, \
                 got {components:?}"
            );

            // Each of them resolves one by one, carrying the type it was declared with and
            // the instance the declaration put it on.
            for (component_type, declared_sid) in &entries {
                let component_id = format!("{declared_sid}-{component_type}");
                let read = emulator
                    .send(
                        "/get-component",
                        json!({
                            "ApplicationId": application_id,
                            "ComponentId": component_id,
                        }),
                    )
                    .await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?} at {component_id:?}: expected 200 from GetComponent, \
                     got {read:?}"
                );
                let component = read.member("Component").cloned().unwrap_or(Value::Null);
                let field = |name: &str| {
                    component
                        .get(name)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                assert_eq!(
                    field("ComponentType"),
                    *component_type,
                    "case {case:?} at {component_id:?}: expected the declared \
                     ComponentType, got {read:?}"
                );
                assert_eq!(
                    field("Sid"),
                    *declared_sid,
                    "case {case:?} at {component_id:?}: expected the declared Sid, got \
                     {read:?}"
                );
                assert_eq!(
                    component
                        .get("AssociatedHost")
                        .and_then(|host| host.get("Ec2InstanceId"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    INSTANCE,
                    "case {case:?} at {component_id:?}: expected the declared EC2 \
                     instance, got {read:?}"
                );
            }
        }
    }
}
