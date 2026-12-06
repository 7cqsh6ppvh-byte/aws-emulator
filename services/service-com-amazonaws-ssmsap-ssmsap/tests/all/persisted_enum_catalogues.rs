// SPDX-License-Identifier: CC0-1.0

//! The catalogue re-check a handler makes for every enum value it PERSISTS.
//!
//! RULE under test: before a handler writes anything, every enum value the call would
//! store is re-stated against the catalogue the model defines for that member, through the
//! one place this service refuses a value outside a catalogue — so a value the API does
//! not define reaches neither a stored record, nor the operation record a call files, nor
//! a response projected from either — and every value the catalogue DOES hold is served
//! and read back out of what the call persisted.
//!
//! The members here are the ones a call of this service stores an enum value of beyond the
//! two already covered by `tests/all/catalogue_refusal_wording.rs`
//! (`RegisterApplication$ApplicationType` and `UpdateApplicationSettings$Backint$BackintMode`):
//! `ApplicationCredential$CredentialType` (stored by `RegisterApplication$Credentials` and
//! by `UpdateApplicationSettings$CredentialsToAddOrUpdate`/`$CredentialsToRemove`),
//! `ComponentInfo$ComponentType` (stored by `RegisterApplication$ComponentsInfo`, whose
//! accepted set is the one that MEMBER documents rather than the whole enum shape it
//! targets — see `tests/all/declared_component_type_member_rule.rs`),
//! `PutResourcePermission$ActionType` (stored as the action a grant is held under) and
//! `StartConfigurationChecks$ConfigurationCheckIds` (stored with the operation record each
//! started run files).
//!
//! The rows span what the rule generalises over: the size of the catalogue (one, three and
//! eight values), the FORM the member takes (a scalar member, a member of a structure
//! carried in a list, an entry of a list of enum values), the position of an off-catalogue
//! entry within such a list (first, middle, last), how many entries the member carries
//! (none, one, every value the catalogue holds), and the form of the offending value (one
//! no catalogue of this service holds, the empty value, a catalogued value in the wrong
//! case, every value of another member's catalogue, and the whole catalogue sent as one
//! value).

use serde_json::{json, Value};

use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    ApplicationCredential, ComponentInfo, ValidationException, CONFIGURATION_CHECK_TYPE_VALUES,
    CREDENTIAL_TYPE_VALUES, PERMISSION_ACTION_TYPE_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    component_types_declarable, credential_types_within_catalogue, permission_policy_action,
    value_within_catalogue, values_within_catalogue, DECLARABLE_COMPONENT_TYPE_VALUES,
};

use crate::application_lifecycle::{
    hana_component_id, settle, valid_registration, Emulator, Reply,
};
use crate::resource_tags::database_arn;
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// A value no catalogue of this service holds.
const UNCATALOGUED: &str = "NotACatalogueValue";

/// The Region this suite signs for, which is the Region every resource it registers lives
/// in — the one [`Emulator::send`] dispatches to.
const REGION: &str = "us-east-1";

/// The Amazon EC2 instance every registration here names, in the form the model's
/// `InstanceId` admits (`^i-[\w\d]{8}$|^i-[\w\d]{17}$`).
const INSTANCE: &str = "i-0123456789abcdef0";

/// The SAP System ID every registration here names, in the form the model's `SID` admits
/// (`^[A-Z][A-Z0-9]{2}$`).
const SID: &str = "HDB";

/// One member a call of this service stores an enum value of: the member name a refusal
/// words it as, the catalogue the model defines for it, and the check the handler that
/// stores it makes.
struct Member {
    name: &'static str,
    catalogue: &'static [&'static str],
    /// The handler's check, driven over the values the member would carry.
    check: fn(&[String]) -> Result<(), ValidationException>,
}

/// Every member the rule covers, with the catalogue the model defines for it — read off
/// this crate's `ops::types` constants for the model's own enums
/// (`smithy_query(query="shape", shape="CredentialType,ComponentType,PermissionActionType,ConfigurationCheckType")`)
/// rather than written out here, so a value added to an enum is exercised instead of going
/// untested.
fn members() -> Vec<Member> {
    vec![
        Member {
            name: "CredentialType",
            catalogue: CREDENTIAL_TYPE_VALUES,
            check: check_credential_types,
        },
        Member {
            name: "ComponentType",
            // The set `ComponentInfo$ComponentType`'s own documentation admits, which is
            // narrower than the enum shape that member targets — the shape is shared with
            // the read shapes, which report the type of every component the service
            // discovers.
            catalogue: DECLARABLE_COMPONENT_TYPE_VALUES,
            check: check_component_types,
        },
        Member {
            name: "ActionType",
            catalogue: PERMISSION_ACTION_TYPE_VALUES,
            check: check_action_types,
        },
        Member {
            name: "ConfigurationCheckIds",
            catalogue: CONFIGURATION_CHECK_TYPE_VALUES,
            check: check_configuration_check_ids,
        },
    ]
}

/// The check a call carrying credentials makes, over the `CredentialType` of each entry.
fn check_credential_types(values: &[String]) -> Result<(), ValidationException> {
    let credentials: Vec<ApplicationCredential> = values
        .iter()
        .map(|value| ApplicationCredential {
            database_name: SID.to_string(),
            credential_type: value.clone(),
            secret_id: "sap/hdb/admin".to_string(),
        })
        .collect();
    credential_types_within_catalogue(&credentials)
}

/// The check a registration makes, over the `ComponentType` of each component it declares.
fn check_component_types(values: &[String]) -> Result<(), ValidationException> {
    let components: Vec<ComponentInfo> = values
        .iter()
        .map(|value| ComponentInfo {
            component_type: value.clone(),
            sid: SID.to_string(),
            ec2_instance_id: INSTANCE.to_string(),
        })
        .collect();
    component_types_declarable(&components)
}

/// The check a grant makes, over the ONE action type it is held under — so a row carrying
/// several values is that scalar check made once per value.
fn check_action_types(values: &[String]) -> Result<(), ValidationException> {
    for value in values {
        value_within_catalogue("ActionType", PERMISSION_ACTION_TYPE_VALUES, value)?;
    }
    Ok(())
}

/// The check a configuration-check run makes, over the checks the request names.
fn check_configuration_check_ids(values: &[String]) -> Result<(), ValidationException> {
    values_within_catalogue(
        "ConfigurationCheckIds",
        CONFIGURATION_CHECK_TYPE_VALUES,
        values,
    )
}

/// The sentence this service refuses `value` for `member` with.
///
/// `pub(crate)` so the suite that drives the same refusal through the handlers themselves
/// (`tests/all/persisted_enum_handler_recheck.rs`) reads ONE definition of the sentence.
pub(crate) fn expected_refusal(member: &str, catalogue: &[&str], value: &str) -> String {
    format!(
        "{member} must be one of {}, but was {value}",
        catalogue.join(", ")
    )
}

/// The values a member checked against `catalogue` must refuse: one no catalogue of this
/// service holds, the empty value, the catalogue's own first value in the wrong case, every
/// value of another member's catalogue this one does not hold, and the whole catalogue sent
/// as a single value — each only where the catalogue does not hold it, since a catalogue of
/// one value holds its own join.
///
/// `pub(crate)` so the suite that drives the same refusal through the handlers themselves
/// (`tests/all/persisted_enum_handler_recheck.rs`) spans the SAME forms of offending value.
pub(crate) fn refused_values(catalogue: &[&str]) -> Vec<String> {
    let mut values = vec![UNCATALOGUED.to_string(), String::new()];
    if let Some(first) = catalogue.first() {
        for recased in [first.to_lowercase(), first.to_uppercase()] {
            if !catalogue.contains(&recased.as_str()) && !values.contains(&recased) {
                values.push(recased);
            }
        }
    }
    for other in members() {
        for value in other.catalogue {
            if !catalogue.contains(value) && !values.iter().any(|held| held == value) {
                values.push((*value).to_string());
            }
        }
    }
    let joined = catalogue.join(", ");
    if !catalogue.contains(&joined.as_str()) {
        values.push(joined);
    }
    values
}

/// Every value `catalogue` holds, as owned values a member can carry.
fn catalogued(catalogue: &[&str]) -> Vec<String> {
    catalogue.iter().map(|value| (*value).to_string()).collect()
}

/// RULE: a value the catalogue holds is stored — the check accepts every catalogued value,
/// alone, all of them together, and a member carrying none at all.
#[test]
fn every_catalogued_value_a_handler_would_store_is_accepted() {
    for member in members() {
        let name = member.name;
        let accepted = (member.check)(&[]);
        assert!(
            accepted.is_ok(),
            "case {name:?} carrying nothing: expected acceptance, got {accepted:?}"
        );

        for value in catalogued(member.catalogue) {
            let case = format!("{name} {value}");
            let accepted = (member.check)(std::slice::from_ref(&value));
            assert!(
                accepted.is_ok(),
                "case {case:?}: expected a catalogued value to be accepted, got {accepted:?}"
            );
        }

        let whole = catalogued(member.catalogue);
        let accepted = (member.check)(&whole);
        assert!(
            accepted.is_ok(),
            "case {name:?} carrying {whole:?}: expected acceptance, got {accepted:?}"
        );
    }
}

/// RULE: a value OUTSIDE the catalogue is refused before anything is stored, by the one
/// sentence this service refuses an off-catalogue value with — whatever the member, and
/// wherever in what the member carries the offending value sits.
#[test]
fn an_off_catalogue_value_a_handler_would_store_is_refused_by_the_one_sentence() {
    for member in members() {
        let name = member.name;
        for value in refused_values(member.catalogue) {
            let expected = expected_refusal(name, member.catalogue, &value);

            // The member carrying the offending value alone, and then carrying it at each
            // position among values the catalogue does hold: the first entry outside the
            // catalogue is the one the refusal names, whichever entry that is.
            let catalogued = catalogued(member.catalogue);
            let mut carried: Vec<(String, Vec<String>)> =
                vec![(format!("{name} {value:?} alone"), vec![value.clone()])];
            for position in 0..=catalogued.len() {
                let mut entries = catalogued.clone();
                entries.insert(position, value.clone());
                carried.push((
                    format!("{name} {value:?} at position {position} of {entries:?}"),
                    entries,
                ));
            }

            for (case, entries) in carried {
                let refusal = (member.check)(&entries)
                    .expect_err("a value outside the catalogue is refused");
                let actual = refusal.message.unwrap_or_default();
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }
}

/// A `RegisterApplication` body for a HANA application whose `Credentials` reach
/// `database_name` with `credential_type`, and whose `ComponentsInfo` declares one entry
/// per entry of `component_types`.
fn registration(
    application_id: &str,
    database_name: &str,
    credential_type: &str,
    component_types: &[&str],
) -> Value {
    let mut body = valid_registration(application_id, "HANA");
    let members = body
        .as_object_mut()
        .expect("a registration body is a JSON object");
    members.insert(
        "Credentials".to_string(),
        json!([{
            "DatabaseName": database_name,
            "CredentialType": credential_type,
            "SecretId": format!("sap/{database_name}/secret"),
        }]),
    );
    if !component_types.is_empty() {
        members.insert(
            "ComponentsInfo".to_string(),
            Value::Array(
                component_types
                    .iter()
                    .map(|component_type| {
                        json!({
                            "ComponentType": component_type,
                            "Sid": SID,
                            "Ec2InstanceId": INSTANCE,
                        })
                    })
                    .collect(),
            ),
        );
    }
    body
}

/// The `ComponentType` of every component `ListComponents` reports for `application_id`,
/// asserting the listing itself was served.
async fn listed_component_types(
    emulator: &Emulator,
    case: &str,
    application_id: &str,
) -> Vec<String> {
    let reply = emulator
        .send("/list-components", json!({"ApplicationId": application_id}))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from ListComponents, got {reply:?}"
    );
    reply
        .member("Components")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("ComponentType")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `CredentialType` of every credential `GetDatabase` reports for the database
/// `database_id` of `application_id`, asserting the read itself was served.
async fn read_credential_types(
    emulator: &Emulator,
    case: &str,
    application_id: &str,
    database_id: &str,
) -> Vec<String> {
    let reply = emulator
        .send(
            "/get-database",
            json!({
                "ApplicationId": application_id,
                // A reference by ids names the whole path down to the database, whose
                // component is the HANA component of the registration's SAP system.
                "ComponentId": hana_component_id(SID),
                "DatabaseId": database_id,
            }),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from GetDatabase, got {reply:?}"
    );
    reply
        .member("Database")
        .and_then(|database| database.get("Credentials"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("CredentialType")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `ConfigurationCheckId` of every run `ListConfigurationCheckOperations` reports for
/// `application_id`, asserting the listing itself was served.
async fn listed_check_ids(emulator: &Emulator, case: &str, application_id: &str) -> Vec<String> {
    let reply = emulator
        .send(
            "/list-configuration-check-operations",
            json!({"ApplicationId": application_id}),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from ListConfigurationCheckOperations, got {reply:?}"
    );
    reply
        .member("ConfigurationCheckOperations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("ConfigurationCheckId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `GetResourcePermission`'s `Policy` for `resource`, narrowed by `action` when given.
async fn read_policy(emulator: &Emulator, resource: &str, action: Option<&str>) -> Reply {
    let body = match action {
        Some(action) => json!({"ResourceArn": resource, "ActionType": action}),
        None => json!({"ResourceArn": resource}),
    };
    emulator.send("/get-resource-permission", body).await
}

/// RULE, end to end: every value a catalogue holds is SERVED by the call that stores it,
/// and is read back out of what that call persisted.
#[tokio::test]
async fn every_catalogued_value_is_served_and_read_back() {
    let emulator = Emulator::new();

    // `ComponentType`, through RegisterApplication: the model admits at most five
    // `ComponentsInfo` entries (`ComponentInfoList` is `@length(min: 0, max: 5)`), so the
    // set that member accepts is declared across as many registrations as that takes.
    for (chunk, component_types) in DECLARABLE_COMPONENT_TYPE_VALUES.chunks(5).enumerate() {
        let application_id = format!("catalogued-components-{chunk}");
        let case = format!("ComponentsInfo {component_types:?}");
        let registered = emulator
            .send(
                "/register-application",
                registration(&application_id, SID, CREDENTIAL_TYPE_VALUES[0], component_types),
            )
            .await;
        assert_eq!(
            registered.status, 200,
            "case {case:?}: expected 200 from RegisterApplication, got {registered:?}"
        );
        settle().await;
        let listed = listed_component_types(&emulator, &case, &application_id).await;
        for component_type in component_types {
            assert!(
                listed.iter().any(|listed| listed == component_type),
                "case {case:?}: expected a component of type {component_type:?} to be reported, \
                 got {listed:?}"
            );
        }
        for listed in &listed {
            // The components of the application are the ones declared plus the SAP HANA
            // component of its own SAP system, which no declaration carries.
            assert!(
                DECLARABLE_COMPONENT_TYPE_VALUES.contains(&listed.as_str())
                    || listed == "HANA",
                "case {case:?}: ComponentType {listed:?} is neither declarable \
                 ({DECLARABLE_COMPONENT_TYPE_VALUES:?}) nor the HANA component of the \
                 registration's own SAP system"
            );
        }
    }

    // `CredentialType`, through RegisterApplication (the registration's own credential)
    // and through UpdateApplicationSettings (a credential added afterwards): each value
    // the catalogue holds is read back off the database the credential reaches.
    for credential_type in CREDENTIAL_TYPE_VALUES {
        let application_id = format!("catalogued-credentials-{credential_type}");
        let case = format!("CredentialType {credential_type}");
        let registered = emulator
            .send(
                "/register-application",
                registration(&application_id, SID, credential_type, &[]),
            )
            .await;
        assert_eq!(
            registered.status, 200,
            "case {case:?}: expected 200 from RegisterApplication, got {registered:?}"
        );
        settle().await;
        let read = read_credential_types(&emulator, &case, &application_id, SID).await;
        assert_eq!(
            read,
            vec![credential_type.to_string()],
            "case {case:?}: expected the registration's credential to carry CredentialType \
             {credential_type:?}, got {read:?}"
        );

        let added = "TNT1";
        let updated = emulator
            .send(
                "/update-application-settings",
                json!({
                    "ApplicationId": application_id,
                    "CredentialsToAddOrUpdate": [{
                        "DatabaseName": added,
                        "CredentialType": credential_type,
                        "SecretId": "sap/tnt1/secret",
                    }],
                }),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected 200 from UpdateApplicationSettings, got {updated:?}"
        );
        settle().await;
        let read = read_credential_types(&emulator, &case, &application_id, added).await;
        assert_eq!(
            read,
            vec![credential_type.to_string()],
            "case {case:?}: expected the added credential to carry CredentialType \
             {credential_type:?}, got {read:?}"
        );
    }

    // `ActionType`, through PutResourcePermission: the grant is held under the action it
    // was made with, which the policy the read projects names.
    let target = database_arn(REGION, "catalogued-credentials-ADMIN", SID);
    for action_type in PERMISSION_ACTION_TYPE_VALUES {
        let case = format!("ActionType {action_type}");
        let granted = emulator
            .send(
                "/put-resource-permission",
                json!({
                    "ResourceArn": target,
                    "ActionType": action_type,
                    "SourceResourceArn": format!("arn:aws:s3:::sap-backint-{action_type}"),
                }),
            )
            .await;
        assert_eq!(
            granted.status, 200,
            "case {case:?}: expected 200 from PutResourcePermission, got {granted:?}"
        );
        let reply = read_policy(&emulator, &target, Some(action_type)).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from GetResourcePermission, got {reply:?}"
        );
        let policy = reply
            .member("Policy")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let action = permission_policy_action(action_type);
        assert!(
            policy.contains(&action),
            "case {case:?}: expected the policy to name {action:?}, got {policy:?}"
        );
    }

    // `ConfigurationCheckIds`, through StartConfigurationChecks: every check the request
    // names is run and reported back by the listing of that application's runs.
    let application_id = "catalogued-checks";
    let case = "ConfigurationCheckIds";
    let registered = emulator
        .send(
            "/register-application",
            registration(application_id, SID, CREDENTIAL_TYPE_VALUES[0], &[]),
        )
        .await;
    assert_eq!(
        registered.status, 200,
        "case {case:?}: expected 200 from RegisterApplication, got {registered:?}"
    );
    settle().await;
    let started = emulator
        .send(
            "/start-configuration-checks",
            json!({
                "ApplicationId": application_id,
                "ConfigurationCheckIds": CONFIGURATION_CHECK_TYPE_VALUES,
            }),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: expected 200 from StartConfigurationChecks, got {started:?}"
    );
    let listed = listed_check_ids(&emulator, case, application_id).await;
    for check in CONFIGURATION_CHECK_TYPE_VALUES {
        assert!(
            listed.iter().any(|reported| reported == check),
            "case {case:?}: expected a run of {check:?} to be reported, got {listed:?}"
        );
    }
}

/// RULE, end to end: a value outside the catalogue a stored member admits is refused with
/// `ValidationException` (HTTP 400) and PERSISTS NOTHING — the application is not
/// registered, the credential is not added, the grant is not held and no run is filed.
///
/// The sentence itself is pinned above rather than here: each of these members is an ENUM
/// in the model, so the boundary validator from the model reaches the request first and
/// words its own refusal against the member, which is exactly why the handler's re-check
/// is defence in depth.
#[tokio::test]
async fn an_off_catalogue_value_is_refused_and_persists_nothing() {
    let emulator = Emulator::new();

    let application_id = "off-catalogue-host";
    let registered = emulator
        .send(
            "/register-application",
            registration(application_id, SID, CREDENTIAL_TYPE_VALUES[0], &[]),
        )
        .await;
    assert_eq!(
        registered.status, 200,
        "expected 200 from RegisterApplication, got {registered:?}"
    );
    settle().await;

    let refused = "off-catalogue-components";
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "RegisterApplication ComponentsInfo ComponentType",
            "/register-application",
            registration(refused, SID, CREDENTIAL_TYPE_VALUES[0], &[UNCATALOGUED]),
        ),
        (
            "UpdateApplicationSettings CredentialsToAddOrUpdate CredentialType",
            "/update-application-settings",
            json!({
                "ApplicationId": application_id,
                "CredentialsToAddOrUpdate": [{
                    "DatabaseName": "TNT1",
                    "CredentialType": UNCATALOGUED,
                    "SecretId": "sap/tnt1/secret",
                }],
            }),
        ),
        (
            "PutResourcePermission ActionType",
            "/put-resource-permission",
            json!({
                "ResourceArn": database_arn(REGION, application_id, SID),
                "ActionType": UNCATALOGUED,
                "SourceResourceArn": "arn:aws:s3:::sap-backint-bucket",
            }),
        ),
        (
            "StartConfigurationChecks ConfigurationCheckIds",
            "/start-configuration-checks",
            json!({
                "ApplicationId": application_id,
                "ConfigurationCheckIds": [UNCATALOGUED],
            }),
        ),
    ];

    for (case, path, body) in rows {
        let reply = emulator.send(path, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected 400, got {}: {:?}",
            reply.status, reply.body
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
    }

    // Nothing any of those refusals carried reached the store.
    settle().await;

    let fetched = emulator
        .send("/get-application", json!({"ApplicationId": refused}))
        .await;
    assert!(
        fetched.status != 200 && fetched.member("Application").is_none(),
        "a refused registration registers nothing, got {fetched:?}"
    );

    let credentials =
        read_credential_types(&emulator, "credentials unchanged", application_id, SID).await;
    assert_eq!(
        credentials,
        vec![CREDENTIAL_TYPE_VALUES[0].to_string()],
        "a refused update leaves the credentials the application held, got {credentials:?}"
    );
    let added = emulator
        .send(
            "/get-database",
            json!({
                "ApplicationId": application_id,
                "ComponentId": hana_component_id(SID),
                "DatabaseId": "TNT1",
            }),
        )
        .await;
    assert_eq!(
        added.status, 400,
        "a refused update adds no credential and so no database, got {added:?}"
    );

    let policy = read_policy(&emulator, &database_arn(REGION, application_id, SID), None).await;
    assert_eq!(
        policy.status, 200,
        "expected 200 from GetResourcePermission, got {policy:?}"
    );
    assert!(
        policy.member("Policy").is_none(),
        "a refused grant is not held, got {policy:?}"
    );

    let listed = listed_check_ids(&emulator, "no run filed", application_id).await;
    assert!(
        listed.is_empty(),
        "a refused start files no run, got {listed:?}"
    );
}
