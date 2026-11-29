// SPDX-License-Identifier: CC0-1.0

//! The per-`ApplicationType` member rule applied to an UPDATE of a registered
//! application's settings, driven over the wire.
//!
//! RULE: which members an application of an `ApplicationType` must carry — and which it
//! must NOT carry, because the member names something only another type of application
//! has — is the APPLICATION's rule rather than the registering call's, so EVERY call that
//! establishes or changes what an application carries is refused with the modelled
//! `ValidationException` (HTTP 400), writing nothing, when the members it would leave the
//! application holding do not describe an application of its type. One application's two
//! write paths (`RegisterApplication` and `UpdateApplicationSettings`) therefore answer
//! the same sentence about the same members, and neither can leave the application in a
//! state the other refuses to describe.
//!
//! The catalogue under test is the service's own statement of that rule
//! (`service_com_amazonaws_ssmsap_ssmsap::state::CONDITIONALLY_REQUIRED_MEMBERS`, read
//! through `conditionally_required_members` and `excluded_members` rather than spelled
//! out here), walked per modelled `ApplicationType`
//! (`service_com_amazonaws_ssmsap_ssmsap::ops::types::APPLICATION_TYPE_VALUES`) and over
//! BOTH halves of it: a member the type EXCLUDES that the update would add, a member it
//! REQUIRES that the update would take away, and — for every type — the update its own
//! rule leaves accepted, read back through `ListDatabases` and `GetDatabase`. The issue's
//! SAP_ABAP application given `CredentialsToAddOrUpdate` is one row.
//!
//! Every call goes through the real router (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint walk, the handler and the response serialization all run exactly as they do
//! in the emulator binary. Nothing reaches into `crate::state`: a change is only believed
//! when `ListDatabases` or `GetDatabase` reports it back.

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    APPLICATION_TYPE_VALUES, CREDENTIAL_TYPE_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    conditional_requirement_message, conditionally_required_members, excluded_members,
    ConditionalMember, APPLICATION_STATUS_ACTIVATED, DISCOVERY_STATUS_SUCCESS,
};

use crate::application_lifecycle::{conditional_value, settle, valid_registration, Emulator, Reply};
use crate::list_databases::{expected_arn, listed};
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The SAP HANA database an update's own credential would reach: a name no registration
/// under test carries, so a database reported for it exists only because the update was
/// accepted.
const ADDED_DATABASE: &str = "TNT1";

/// The application whose database an accepted update points a SAP HANA connection at: a
/// `DatabaseArn` names a database of some registration, which need not be this one.
const CONNECTION_SOURCE: &str = "hana-source";

/// The `DatabaseId` of that database.
const CONNECTED_DATABASE: &str = "SYSTEMDB";

/// One `ApplicationCredential` reaching `database_name`, with the model's single
/// `CredentialType` value read off the model's own catalogue rather than spelled here.
fn credential(database_name: &str) -> Value {
    json!([{
        "DatabaseName": database_name,
        "CredentialType": CREDENTIAL_TYPE_VALUES[0],
        "SecretId": format!("sap/{}/admin", database_name.to_ascii_lowercase()),
    }])
}

/// The `DatabaseName` of the credential a registration of a type that REQUIRES
/// credentials carries, read off the harness' own builder
/// (`application_lifecycle::conditional_value`) so a removal names the credential the
/// application was actually registered with.
fn registered_database_name() -> String {
    conditional_value(ConditionalMember::Credentials)
        .as_array()
        .and_then(|credentials| credentials.first().cloned())
        .and_then(|credential| {
            credential
                .get("DatabaseName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .expect("the harness' credential names a SAP HANA database")
}

/// Register the smallest application of `app_type` the service accepts and wait out the
/// clock, so the registration has SETTLED successfully: the type-member rule is what a
/// later update is then refused by, rather than the precondition a registration still
/// under way or one that failed would be refused by.
async fn register_settled(emulator: &Emulator, id: &str, app_type: &str) {
    let registered = emulator
        .send("/register-application", valid_registration(id, app_type))
        .await;
    assert_eq!(
        registered.status, 200,
        "case {app_type:?}: expected 200 from RegisterApplication, got {registered:?}"
    );
    settle().await;
    let fetched = emulator
        .send("/get-application", json!({"ApplicationId": id}))
        .await;
    assert_eq!(
        (fetched.app_str("Status"), fetched.app_str("DiscoveryStatus")),
        (APPLICATION_STATUS_ACTIVATED, DISCOVERY_STATUS_SUCCESS),
        "case {app_type:?}: expected the registration to have settled successfully, got \
         {fetched:?}"
    );
}

/// Drive one `UpdateApplicationSettings` call.
async fn update(emulator: &Emulator, body: Value) -> Reply {
    emulator.send("/update-application-settings", body).await
}

/// The `DatabaseId` of every database `ListDatabases` reports for `application_id`.
async fn database_ids(emulator: &Emulator, application_id: &str) -> Vec<String> {
    let reply = emulator
        .send("/list-databases", json!({"ApplicationId": application_id}))
        .await;
    assert_eq!(
        reply.status, 200,
        "expected 200 from ListDatabases for {application_id:?}, got {reply:?}"
    );
    listed(&reply)
        .iter()
        .map(|summary| summary.id().to_string())
        .collect()
}

/// Assert `reply` is the modelled refusal of the member rule: 400, the error type on the
/// header AND resolvable as the code, the ONE sentence the service states the rule of
/// `app_type` in, and no operation filed.
fn assert_refused(app_type: &str, case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {app_type:?} {case:?}: expected HTTP 400, got {reply:?}"
    );
    assert_eq!(
        reply.code(),
        VALIDATION_EXCEPTION,
        "case {app_type:?} {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
    );
    assert_eq!(
        reply.error_type_header.as_deref(),
        Some(VALIDATION_EXCEPTION),
        "case {app_type:?} {case:?}: the refusal must carry x-amzn-errortype, got {:?}",
        reply.error_type_header
    );
    let stated = message(reply);
    let expected = conditional_requirement_message(app_type);
    assert_eq!(
        stated, expected,
        "case {app_type:?} {case:?}: expected the refusal to state {expected:?}, got \
         {stated:?}"
    );
    assert!(
        reply.member("OperationIds").is_none() && reply.member("OperationId").is_none(),
        "case {app_type:?} {case:?}: a refused call files no operation, got {reply:?}"
    );
}

/// RULE: an update that would leave an application holding a member its `ApplicationType`
/// EXCLUDES is refused with `ValidationException` (400) and writes nothing — the database
/// such a credential would have derived is not one of the application's.
#[tokio::test]
async fn an_update_that_would_add_an_excluded_member_is_refused_and_writes_nothing() {
    for app_type in APPLICATION_TYPE_VALUES {
        for member in excluded_members(app_type) {
            // `Credentials` is the only one of these members an update can carry at all:
            // `UpdateApplicationSettings` names no `Sid` and no `SapInstanceNumber`
            // (`smithy_query(query="operation", operation="UpdateApplicationSettings")`),
            // so no update can give an application either of those.
            if *member != ConditionalMember::Credentials {
                continue;
            }
            let emulator = Emulator::new();
            let id = format!("excluded-{}", app_type.to_ascii_lowercase());
            register_settled(&emulator, &id, app_type).await;
            let before = database_ids(&emulator, &id).await;

            let reply = update(
                &emulator,
                json!({
                    "ApplicationId": &id,
                    "CredentialsToAddOrUpdate": credential(ADDED_DATABASE),
                }),
            )
            .await;
            let case = format!("an update adding {}", member.member_name());
            assert_refused(app_type, &case, &reply);

            // Nothing was written, now and once the clock has had its chance: the
            // credential reached no database of this application.
            settle().await;
            let after = database_ids(&emulator, &id).await;
            assert_eq!(
                after, before,
                "case {app_type:?} {case:?}: expected the application's databases to be \
                 unchanged, got {after:?}"
            );
            let fetched = emulator
                .send(
                    "/get-database",
                    json!({"ApplicationId": &id, "DatabaseId": ADDED_DATABASE}),
                )
                .await;
            assert!(
                fetched.status >= 400,
                "case {app_type:?} {case:?}: the refused credential must have reached no \
                 database, got {fetched:?}"
            );
        }
    }
}

/// RULE: the other half of the same rule — an update that would leave an application
/// WITHOUT a member its `ApplicationType` requires is refused with the same sentence, and
/// the member it would have taken away is still the application's.
#[tokio::test]
async fn an_update_that_would_remove_a_required_member_is_refused_and_writes_nothing() {
    for app_type in APPLICATION_TYPE_VALUES {
        if !conditionally_required_members(app_type).contains(&ConditionalMember::Credentials) {
            continue;
        }
        let emulator = Emulator::new();
        let id = format!("required-{}", app_type.to_ascii_lowercase());
        register_settled(&emulator, &id, app_type).await;
        let before = database_ids(&emulator, &id).await;

        let held = registered_database_name();
        let reply = update(
            &emulator,
            json!({
                "ApplicationId": &id,
                "CredentialsToRemove": credential(&held),
            }),
        )
        .await;
        let case = format!(
            "an update removing the only {}",
            ConditionalMember::Credentials.member_name()
        );
        assert_refused(app_type, &case, &reply);

        settle().await;
        let after = database_ids(&emulator, &id).await;
        assert_eq!(
            after, before,
            "case {app_type:?} {case:?}: expected the application's databases to be \
             unchanged, got {after:?}"
        );
    }
}

/// RULE: the refusal is keyed to the TYPE's rule and to nothing else, so the update each
/// type's own rule leaves satisfied is accepted and reads back — a type whose credentials
/// ARE its database takes one more credential, and a type that has none of its own names
/// its SAP HANA database by ARN instead.
#[tokio::test]
async fn an_update_the_types_rule_leaves_satisfied_is_accepted_and_reads_back() {
    for app_type in APPLICATION_TYPE_VALUES {
        let emulator = Emulator::new();
        let id = format!("accepted-{}", app_type.to_ascii_lowercase());
        register_settled(&emulator, &id, app_type).await;

        let excludes_credentials =
            excluded_members(app_type).contains(&ConditionalMember::Credentials);
        let (body, expected_database) = if excludes_credentials {
            (
                json!({
                    "ApplicationId": &id,
                    "DatabaseArn": expected_arn(CONNECTION_SOURCE, CONNECTED_DATABASE),
                }),
                CONNECTED_DATABASE,
            )
        } else {
            (
                json!({
                    "ApplicationId": &id,
                    "CredentialsToAddOrUpdate": credential(ADDED_DATABASE),
                }),
                ADDED_DATABASE,
            )
        };
        let accepted = update(&emulator, body).await;
        assert_eq!(
            accepted.status, 200,
            "case {app_type:?}: expected the update its own rule leaves satisfied to be \
             accepted, got {accepted:?}"
        );
        assert!(
            accepted.member("OperationIds").is_some(),
            "case {app_type:?}: an accepted update files an operation, got {accepted:?}"
        );

        settle().await;
        let after = database_ids(&emulator, &id).await;
        assert!(
            after.iter().any(|database| database == expected_database),
            "case {app_type:?}: expected {expected_database:?} among the application's \
             databases, got {after:?}"
        );
        let fetched = emulator
            .send(
                "/get-database",
                json!({"ApplicationId": &id, "DatabaseId": expected_database}),
            )
            .await;
        assert_eq!(
            fetched.status, 200,
            "case {app_type:?}: expected 200 from GetDatabase for {expected_database:?}, \
             got {fetched:?}"
        );
    }
}

/// RULE: one application, one rule — the registering path and the settings-update path
/// refuse the same member of the same type with the same sentence, so no update can leave
/// an application in a state its own registration would be refused for.
#[tokio::test]
async fn both_write_paths_of_an_application_refuse_the_same_excluded_member() {
    for app_type in APPLICATION_TYPE_VALUES {
        for member in excluded_members(app_type) {
            if *member != ConditionalMember::Credentials {
                continue;
            }
            let emulator = Emulator::new();

            // The registering path: the smallest accepted registration plus the member
            // the type excludes.
            let mut body = valid_registration("registered-with-excluded", app_type);
            body.as_object_mut()
                .expect("the registration body is a JSON object")
                .insert(member.member_name().to_string(), conditional_value(*member));
            let refused_registration = emulator.send("/register-application", body).await;
            assert_refused(
                app_type,
                &format!("a registration carrying {}", member.member_name()),
                &refused_registration,
            );

            // The settings-update path: the same application registered WITHOUT the
            // member, then given exactly that member.
            let id = "updated-with-excluded";
            register_settled(&emulator, id, app_type).await;
            let refused_update = update(
                &emulator,
                json!({
                    "ApplicationId": id,
                    "CredentialsToAddOrUpdate": conditional_value(*member),
                }),
            )
            .await;
            assert_refused(
                app_type,
                &format!("an update carrying {}", member.member_name()),
                &refused_update,
            );

            let registration_stated = message(&refused_registration);
            let update_stated = message(&refused_update);
            assert_eq!(
                update_stated, registration_stated,
                "case {app_type:?} {:?}: both write paths must state one rule, got \
                 {update_stated:?} from the update and {registration_stated:?} from the \
                 registration",
                member.member_name()
            );
        }
    }
}
