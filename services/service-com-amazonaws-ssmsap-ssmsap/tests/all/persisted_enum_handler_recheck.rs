// SPDX-License-Identifier: CC0-1.0

//! The catalogue re-check made by the HANDLER itself, for every enum value a call persists.
//!
//! RULE under test: a handler of this service re-states the catalogue the model defines for
//! every enum value the call would STORE — through the one place this service refuses a
//! value outside a catalogue — before it writes anything, so a value the API does not
//! define reaches neither stored state nor a record a call files nor a response projected
//! from either, and every value the catalogue DOES hold is served and read back.
//!
//! Driven by calling each handler the way the framework does, with the request already
//! deserialized: an enum member is also walked by the boundary validator the model
//! generates, which refuses an off-catalogue value before any handler runs, so a request
//! over the wire can never reach the handler's own re-check. The sibling suite
//! `tests/all/persisted_enum_catalogues.rs` drives the wire and the checks as functions;
//! this one drives the HANDLERS, over the engine and handler context the shared harness
//! (`tests/all/application_lifecycle.rs`) hands out, which is the only way to see that each
//! of them asks, and asks before it writes. Every "nothing was stored" witness is still read
//! back over the wire, through the same router and store the handlers wrote to.
//!
//! The rows span what the rule generalises over: the handler that does the storing
//! (`RegisterApplication`, `UpdateApplicationSettings`, `StopApplication`,
//! `StartConfigurationChecks`, `PutResourcePermission`), the FORM the stored member takes
//! (a scalar input member, a member of a structure, a member of a structure carried in a
//! list, an entry of a list of enum values), the size of the catalogue behind it (one,
//! two, three and eight values), and the form of the offending value — the same forms the
//! sibling suite spans, read from it rather than restated here.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::put_resource_permission::{
    PutResourcePermission, PutResourcePermissionErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::register_application::{
    RegisterApplication, RegisterApplicationErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::start_configuration_checks::{
    StartConfigurationChecks, StartConfigurationChecksErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::stop_application::{
    StopApplication, StopApplicationErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    ApplicationCredential, BackintConfig, ComponentInfo, PutResourcePermissionInput,
    RegisterApplicationInput, StartConfigurationChecksInput, StopApplicationInput,
    UpdateApplicationSettingsInput, APPLICATION_TYPE_VALUES, BACKINT_MODE_VALUES,
    CONFIGURATION_CHECK_TYPE_VALUES, CONNECTED_ENTITY_TYPE_VALUES, CREDENTIAL_TYPE_VALUES,
    PERMISSION_ACTION_TYPE_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::update_application_settings::{
    UpdateApplicationSettings, UpdateApplicationSettingsErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::scaffolded::Scaffolded;
use service_com_amazonaws_ssmsap_ssmsap::state::{
    permission_policy_action, APPLICATION_STATUS_ACTIVATED, DECLARABLE_COMPONENT_TYPE_VALUES,
    OPERATION_TYPE_REGISTER_APPLICATION,
};
use smithy_server_runtime::{Operation, OperationError};

use crate::application_lifecycle::{
    hana_component_id, valid_registration, Emulator, Reply, REGION,
};
use crate::persisted_enum_catalogues::{expected_refusal, refused_values};
use crate::resource_tags::database_arn;
use crate::validation_message_rendering::VALIDATION_EXCEPTION;

/// The application every call here is made against: registered once, over the wire, so the
/// handlers are driven against a registration the API itself produced.
const APPLICATION_ID: &str = "handler-recheck-host";

/// The application id the refused registrations name, which must therefore register
/// nothing.
const REFUSED_APPLICATION_ID: &str = "handler-recheck-refused";

/// The SAP System ID the host registration carries, in the form the model's `SID` admits
/// (`^[A-Z][A-Z0-9]{2}$`) — the same one `valid_registration` sends.
const SID: &str = "HDB";

/// The database name the credential rows reach, which no registration here names, so a
/// credential one of them stored would show up as a database of its own.
const ADDED_DATABASE: &str = "TNT1";

/// The Amazon EC2 instance the registrations name, in the form the model's `InstanceId`
/// admits (`^i-[\w\d]{8}$|^i-[\w\d]{17}$`).
const INSTANCE: &str = "i-0123456789abcdef0";

/// The SAP instance number a HANA registration carries, in the form the model's
/// `SAPInstanceNumber` admits (`^[0-9]{2}$`).
const SAP_INSTANCE_NUMBER: &str = "00";

/// The counterparty a grant permits to act on the target: a resource of another service,
/// which is what a restore permission names.
const SOURCE_RESOURCE_ARN: &str = "arn:aws:s3:::sap-backint-bucket";

/// The Secrets Manager secret a credential names.
const SECRET_ID: &str = "sap/hdb/admin";

/// How long the poll for the status the clock owes a fresh registration may go on before
/// the test fails. Generous by design: the loop waits for the CONDITION, so only a store
/// that never settles can run it out.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The emulator this suite drives: the harness every suite of this target shares
/// (`tests/all/application_lifecycle.rs`), whose engine and handler context this suite asks
/// it for — one mounted service, one store, read over the wire and written through the
/// handlers driven directly.
///
/// Registers [`APPLICATION_ID`] over the wire and looks at `GetApplication` until the
/// registration has settled, so every control call below is made against an application that
/// is up and owed nothing.
///
/// The emulator never sleeps: a change the clock owes is materialised by the first request at
/// or after its due instant, so this looks AGAIN rather than waiting a fixed time, and fails
/// only if the status never arrives.
async fn settled_emulator() -> Emulator {
    let emulator = Emulator::new();
    let registered = emulator
        .send(
            "/register-application",
            valid_registration(APPLICATION_ID, "HANA"),
        )
        .await;
    assert_eq!(
        registered.status, 200,
        "setup: expected 200 from RegisterApplication, got {registered:?}"
    );
    let started_at = Instant::now();
    loop {
        let reply = application(&emulator, APPLICATION_ID).await;
        if reply.status == 200 && reply.app_str("Status") == APPLICATION_STATUS_ACTIVATED {
            return emulator;
        }
        assert!(
            started_at.elapsed() < POLL_DEADLINE,
            "setup: expected {APPLICATION_ID} to report Status \
             {APPLICATION_STATUS_ACTIVATED}, got {reply:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// `GetApplication` for `application_id`, over the wire.
async fn application(emulator: &Emulator, application_id: &str) -> Reply {
    emulator
        .send("/get-application", json!({"ApplicationId": application_id}))
        .await
}

/// What a handler answered a call with, reduced to what the rule is about: the HTTP status
/// and wire error code the error channel renders, and the sentence it states.
#[derive(Debug)]
struct Refusal {
    status: u16,
    code: &'static str,
    message: String,
}

/// A handler's answer: `Ok(())` when it served the call, otherwise how it refused it.
type Answer = Result<(), Refusal>;

/// Reduce what a handler returned to an [`Answer`]: the status and the wire error code come
/// off the error channel itself — the same `OperationError` the framework renders the
/// response from — and the sentence out of the operation's own modelled
/// `ValidationException`, which `message` picks out of that operation's error enum.
fn answer<O, E>(
    answered: Result<O, Scaffolded<E>>,
    message: impl Fn(&E) -> Option<String>,
) -> Answer
where
    E: OperationError + std::fmt::Debug,
{
    match answered {
        Ok(_) => Ok(()),
        Err(error) => Err(Refusal {
            status: error.http_status(),
            code: error.shape_name(),
            message: match &error {
                Scaffolded::Modeled(modeled) => {
                    message(modeled).unwrap_or_else(|| format!("{modeled:?}"))
                }
                other => format!("{other:?}"),
            },
        }),
    }
}

/// Drive one handler with the row's member carrying `value`, against the emulator's store.
type Drive = for<'a> fn(&'a Emulator, String) -> Pin<Box<dyn Future<Output = Answer> + 'a>>;

/// One enum value a call of this service PERSISTS: the operation that stores it, the member
/// name a refusal words it as, the catalogue the model defines for it, and the handler call
/// that would store it.
struct Row {
    operation: &'static str,
    member: &'static str,
    catalogue: &'static [&'static str],
    drive: Drive,
}

/// Every enum value a handler of this service stores, with the catalogue the model defines
/// for it — read off this crate's `ops::types` constants for the model's own enums
/// (`smithy_query(query="shape", shape="ApplicationType,CredentialType,ComponentType,BackintMode,ConnectedEntityType,ConfigurationCheckType,PermissionActionType")`)
/// rather than written out here, so a value added to an enum is exercised instead of going
/// untested.
fn rows() -> Vec<Row> {
    vec![
        Row {
            operation: "RegisterApplication",
            member: "ApplicationType",
            catalogue: APPLICATION_TYPE_VALUES,
            drive: drive_register_application_type,
        },
        Row {
            operation: "RegisterApplication",
            member: "CredentialType",
            catalogue: CREDENTIAL_TYPE_VALUES,
            drive: drive_register_credential_type,
        },
        Row {
            operation: "RegisterApplication",
            member: "ComponentType",
            // What a DECLARATION may carry is the set `ComponentInfo$ComponentType`'s own
            // documentation admits, which is narrower than the enum shape that member
            // targets.
            catalogue: DECLARABLE_COMPONENT_TYPE_VALUES,
            drive: drive_register_component_type,
        },
        Row {
            operation: "UpdateApplicationSettings",
            member: "BackintMode",
            catalogue: BACKINT_MODE_VALUES,
            drive: drive_update_backint_mode,
        },
        Row {
            operation: "UpdateApplicationSettings",
            member: "CredentialType",
            catalogue: CREDENTIAL_TYPE_VALUES,
            drive: drive_update_credential_type,
        },
        Row {
            operation: "StopApplication",
            member: "StopConnectedEntity",
            catalogue: CONNECTED_ENTITY_TYPE_VALUES,
            drive: drive_stop_connected_entity,
        },
        Row {
            operation: "StartConfigurationChecks",
            member: "ConfigurationCheckIds",
            catalogue: CONFIGURATION_CHECK_TYPE_VALUES,
            drive: drive_configuration_check_ids,
        },
        Row {
            operation: "PutResourcePermission",
            member: "ActionType",
            catalogue: PERMISSION_ACTION_TYPE_VALUES,
            drive: drive_action_type,
        },
    ]
}

/// A HANA registration whose every member but the ones named carries a value the service
/// accepts, so the only thing a refusal can be about is the value under test.
fn hana_registration(
    application_type: String,
    credential_type: String,
    component_type: Option<String>,
) -> RegisterApplicationInput {
    RegisterApplicationInput {
        application_id: REFUSED_APPLICATION_ID.to_string(),
        application_type,
        instances: vec![INSTANCE.to_string()],
        sap_instance_number: Some(SAP_INSTANCE_NUMBER.to_string()),
        sid: Some(SID.to_string()),
        tags: None,
        credentials: Some(vec![ApplicationCredential {
            database_name: SID.to_string(),
            credential_type,
            secret_id: SECRET_ID.to_string(),
        }]),
        database_arn: None,
        components_info: component_type.map(|component_type| {
            vec![ComponentInfo {
                component_type,
                sid: SID.to_string(),
                ec2_instance_id: INSTANCE.to_string(),
            }]
        }),
    }
}

/// `RegisterApplication`, whose `ApplicationType` is the type the registration is stored
/// as.
fn drive_register_application_type(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(register(
        emulator,
        hana_registration(value, CREDENTIAL_TYPE_VALUES[0].to_string(), None),
    ))
}

/// `RegisterApplication`, whose `Credentials` carry the `CredentialType` stored with the
/// application's credentials.
fn drive_register_credential_type(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(register(
        emulator,
        hana_registration(APPLICATION_TYPE_VALUES[0].to_string(), value, None),
    ))
}

/// `RegisterApplication`, whose `ComponentsInfo` carry the `ComponentType` stored with each
/// component.
fn drive_register_component_type(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(register(
        emulator,
        hana_registration(
            APPLICATION_TYPE_VALUES[0].to_string(),
            CREDENTIAL_TYPE_VALUES[0].to_string(),
            Some(value),
        ),
    ))
}

async fn register(emulator: &Emulator, input: RegisterApplicationInput) -> Answer {
    let operation = RegisterApplication::new(emulator.engine());
    let ctx = emulator.context();
    answer(operation.handle(input, &ctx).await, |modeled| match modeled {
        RegisterApplicationErrorModeled::ValidationException(refusal) => refusal.message.clone(),
        _ => None,
    })
}

/// `UpdateApplicationSettings`, whose `Backint$BackintMode` is stored as the application's
/// Backint setting.
fn drive_update_backint_mode(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(update(
        emulator,
        UpdateApplicationSettingsInput {
            application_id: APPLICATION_ID.to_string(),
            backint: Some(BackintConfig {
                backint_mode: value,
                ensure_no_backup_in_process: false,
            }),
            ..UpdateApplicationSettingsInput::default()
        },
    ))
}

/// `UpdateApplicationSettings`, whose `CredentialsToAddOrUpdate` carry the `CredentialType`
/// stored with the credential the call adds.
fn drive_update_credential_type(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(update(
        emulator,
        UpdateApplicationSettingsInput {
            application_id: APPLICATION_ID.to_string(),
            credentials_to_add_or_update: Some(vec![ApplicationCredential {
                database_name: ADDED_DATABASE.to_string(),
                credential_type: value,
                secret_id: SECRET_ID.to_string(),
            }]),
            ..UpdateApplicationSettingsInput::default()
        },
    ))
}

async fn update(emulator: &Emulator, input: UpdateApplicationSettingsInput) -> Answer {
    let operation = UpdateApplicationSettings::new(emulator.engine());
    let ctx = emulator.context();
    answer(operation.handle(input, &ctx).await, |modeled| match modeled {
        UpdateApplicationSettingsErrorModeled::ValidationException(refusal) => {
            refusal.message.clone()
        }
        _ => None,
    })
}

/// `StopApplication`, whose `StopConnectedEntity` is recorded with the stop the call files.
fn drive_stop_connected_entity(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(async move {
        let operation = StopApplication::new(emulator.engine());
        let ctx = emulator.context();
        let answered = operation
            .handle(
                StopApplicationInput {
                    application_id: APPLICATION_ID.to_string(),
                    stop_connected_entity: Some(value),
                    include_ec2_instance_shutdown: None,
                },
                &ctx,
            )
            .await;
        answer(answered, |modeled| match modeled {
            StopApplicationErrorModeled::ValidationException(refusal) => refusal.message.clone(),
            _ => None,
        })
    })
}

/// `StartConfigurationChecks`, whose `ConfigurationCheckIds` are stored with the operation
/// record each started run files.
fn drive_configuration_check_ids(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(async move {
        let operation = StartConfigurationChecks::new(emulator.engine());
        let ctx = emulator.context();
        let answered = operation
            .handle(
                StartConfigurationChecksInput {
                    application_id: APPLICATION_ID.to_string(),
                    configuration_check_ids: Some(vec![value]),
                },
                &ctx,
            )
            .await;
        answer(answered, |modeled| match modeled {
            StartConfigurationChecksErrorModeled::ValidationException(refusal) => {
                refusal.message.clone()
            }
            _ => None,
        })
    })
}

/// `PutResourcePermission`, whose `ActionType` is the action the grant is HELD UNDER — a
/// persisted key, and the action the policy document the call answers names.
fn drive_action_type(
    emulator: &Emulator,
    value: String,
) -> Pin<Box<dyn Future<Output = Answer> + '_>> {
    Box::pin(async move {
        let answered = grant(emulator, value).await;
        answer(answered.map(|_| ()), |modeled| match modeled {
            PutResourcePermissionErrorModeled::ValidationException(refusal) => {
                refusal.message.clone()
            }
            _ => None,
        })
    })
}

/// One `PutResourcePermission` through the handler, for the database of the host
/// application.
async fn grant(
    emulator: &Emulator,
    action_type: String,
) -> Result<
    service_com_amazonaws_ssmsap_ssmsap::ops::types::PutResourcePermissionOutput,
    Scaffolded<PutResourcePermissionErrorModeled>,
> {
    let operation = PutResourcePermission::new(emulator.engine());
    let ctx = emulator.context();
    operation
        .handle(
            PutResourcePermissionInput {
                action_type,
                resource_arn: database_arn(REGION, APPLICATION_ID, SID),
                source_resource_arn: SOURCE_RESOURCE_ARN.to_string(),
            },
            &ctx,
        )
        .await
}

/// The `CredentialType` of every credential `GetDatabase` reports for `database_id`.
async fn read_credential_types(emulator: &Emulator, database_id: &str) -> Reply {
    emulator
        .send(
            "/get-database",
            json!({
                "ApplicationId": APPLICATION_ID,
                // The whole path of ids a reference by ids names: the database's
                // component is the HANA component of this registration's SAP system.
                "ComponentId": hana_component_id(SID),
                "DatabaseId": database_id,
            }),
        )
        .await
}

/// The `CredentialType` of every credential the `Database` of a `GetDatabase` reply
/// reports.
fn credential_types(reply: &Reply) -> Vec<String> {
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

/// Every string at `member` of each entry of the reply's `list` member.
fn reported(reply: &Reply, list: &str, member: &str) -> Vec<String> {
    reply
        .member(list)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get(member)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: every handler that would store an enum value refuses a value outside that member's
/// catalogue — with the modelled `ValidationException` (HTTP 400) and the ONE sentence this
/// service states an off-catalogue value with — even when the value reaches it past the
/// boundary validator, and the refused call leaves NOTHING behind: no application, no
/// credential, no stop, no run and no grant.
#[tokio::test]
async fn an_off_catalogue_value_is_refused_by_the_handler_that_would_store_it() {
    let emulator = settled_emulator().await;

    for row in rows() {
        for value in refused_values(row.catalogue) {
            let case = format!("{} {} {value:?}", row.operation, row.member);
            let expected = expected_refusal(row.member, row.catalogue, &value);
            let refusal = match (row.drive)(&emulator, value.clone()).await {
                Err(refusal) => refusal,
                Ok(()) => panic!(
                    "case {case:?}: expected an off-catalogue value to be refused, \
                     the call was served"
                ),
            };
            assert_eq!(
                refusal.message, expected,
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
            assert_eq!(
                refusal.status, 400,
                "case {case:?}: expected HTTP 400, got {refusal:?}"
            );
            assert_eq!(
                refusal.code, VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {refusal:?}"
            );
        }
    }

    // Nothing any of those refusals carried reached the store — read back over the wire,
    // from the same store the handlers were driven against.
    let refused = application(&emulator, REFUSED_APPLICATION_ID).await;
    assert!(
        refused.status != 200 && refused.member("Application").is_none(),
        "a refused registration registers nothing, got {refused:?}"
    );

    let host = application(&emulator, APPLICATION_ID).await;
    assert_eq!(
        host.app_str("Status"),
        APPLICATION_STATUS_ACTIVATED,
        "a refused stop moves nothing, got {host:?}"
    );

    let filed = emulator
        .send("/list-operations", json!({"ApplicationId": APPLICATION_ID}))
        .await;
    let filed_types = reported(&filed, "Operations", "Type");
    assert!(
        !filed_types.is_empty()
            && filed_types
                .iter()
                .all(|filed_type| filed_type == OPERATION_TYPE_REGISTER_APPLICATION),
        "the only records filed are the registration's own, so a refused stop or settings \
         update filed none: got {filed_types:?}"
    );

    let credentials = read_credential_types(&emulator, SID).await;
    assert_eq!(
        credential_types(&credentials),
        vec![CREDENTIAL_TYPE_VALUES[0].to_string()],
        "a refused update leaves the credentials the application held, got {credentials:?}"
    );
    let added = read_credential_types(&emulator, ADDED_DATABASE).await;
    assert_ne!(
        added.status, 200,
        "a refused update adds no credential and so no database, got {added:?}"
    );

    let runs = emulator
        .send(
            "/list-configuration-check-operations",
            json!({"ApplicationId": APPLICATION_ID}),
        )
        .await;
    let run_ids = reported(&runs, "ConfigurationCheckOperations", "ConfigurationCheckId");
    assert!(
        run_ids.is_empty(),
        "a refused start files no run, got {run_ids:?}"
    );

    let policy = emulator
        .send(
            "/get-resource-permission",
            json!({"ResourceArn": database_arn(REGION, APPLICATION_ID, SID)}),
        )
        .await;
    assert_eq!(
        policy.status, 200,
        "expected 200 from GetResourcePermission, got {policy:?}"
    );
    assert!(
        policy.member("Policy").is_none(),
        "a refused grant is not held, got {policy:?}"
    );
}

/// RULE, the other half: a value the catalogue DOES hold is served by the same handler and
/// stored — every `PermissionActionType` the model defines is granted through the handler
/// and read back out of what that call persisted, by `GetResourcePermission` over the wire.
#[tokio::test]
async fn every_catalogued_action_type_is_served_by_the_handler_and_read_back() {
    let emulator = settled_emulator().await;
    let target = database_arn(REGION, APPLICATION_ID, SID);

    for action_type in PERMISSION_ACTION_TYPE_VALUES {
        let case = format!("ActionType {action_type}");
        let granted = grant(&emulator, (*action_type).to_string())
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: expected a catalogued value to be served, got {error:?}")
            });
        let action = permission_policy_action(action_type);
        let answered = granted.policy.unwrap_or_default();
        assert!(
            answered.contains(&action),
            "case {case:?}: expected the answered policy to name {action:?}, got {answered:?}"
        );

        let read = emulator
            .send(
                "/get-resource-permission",
                json!({"ResourceArn": target, "ActionType": action_type}),
            )
            .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected 200 from GetResourcePermission, got {read:?}"
        );
        let policy = read
            .member("Policy")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            policy.contains(&action) && policy.contains(SOURCE_RESOURCE_ARN),
            "case {case:?}: expected the stored policy to name {action:?} and \
             {SOURCE_RESOURCE_ARN:?}, got {policy:?}"
        );
    }
}
