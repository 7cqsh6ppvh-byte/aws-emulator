// SPDX-License-Identifier: CC0-1.0

//! Every value the refreshed upstream model declares for an enum-valued member of a
//! replication configuration template, end to end over HTTP.
//!
//! The rule under test: for a member whose target is a modelled enumeration, EVERY value
//! the model declares for it is accepted by the create, stored as the request named it,
//! reported unchanged by every read, replaced by an update that names it and kept by an
//! update that omits it. The same holds for the whole `storageConfiguration` structure:
//! the record reports the configuration the request named, whatever its `storageType`
//! and whether or not it carries the FSx ONTAP configuration beside it.
//!
//! The tables below are the model's OWN catalogs: the generated
//! `ops::types::<Enum>_VALUES` constants rendered from
//! `smithy-model/com-amazonaws-mgn-applicationmigrationservice.json`, so a model refresh
//! that adds a value widens these cases instead of leaving the new value untested.
//!
//! The harness (`Mgn`, the region and account constants) is the one
//! `application_lifecycle.rs` defines; the create fixture is the one
//! `model_update_members.rs` defines and the read-back helper the one
//! `replication_configuration_template_update.rs` defines.

use serde_json::{json, Map, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::ops::types::{
    INTERNET_PROTOCOL_VALUES, OUTPOST_SNAPSHOT_LOCATION_VALUES,
    REPLICATION_CONFIGURATION_DATA_PLANE_ROUTING_VALUES,
    REPLICATION_CONFIGURATION_DEFAULT_LARGE_STAGING_DISK_TYPE_VALUES,
    REPLICATION_CONFIGURATION_EBS_ENCRYPTION_VALUES, STORAGE_TYPE_VALUES,
};

use crate::application_lifecycle::{Mgn, EMULATOR_ACCOUNT, REGION};
use crate::model_update_members::template_request;
use crate::replication_configuration_template_update::read_back;

/// The operations under test, as the model binds them.
const CREATE: &str = "CreateReplicationConfigurationTemplate";
const UPDATE: &str = "UpdateReplicationConfigurationTemplate";

/// The KMS key a created template names, so every case carries one: the `CUSTOM` row of
/// the `ReplicationConfigurationEbsEncryption` catalog is then a case about that value
/// being stored and reported, not a claim about a CUSTOM encryption that names no key.
fn encryption_key_arn() -> String {
    format!("arn:aws:kms:{REGION}:{EMULATOR_ACCOUNT}:key/11111111-2222-3333-4444-555555555555")
}

/// The enum-valued members of a replication configuration template, each beside the
/// catalog the model declares for it — the generated constant rendered from that
/// enumeration shape, so the catalog here cannot drift from the model.
fn enum_members() -> Vec<(&'static str, &'static [&'static str])> {
    vec![
        (
            "defaultLargeStagingDiskType",
            REPLICATION_CONFIGURATION_DEFAULT_LARGE_STAGING_DISK_TYPE_VALUES,
        ),
        ("ebsEncryption", REPLICATION_CONFIGURATION_EBS_ENCRYPTION_VALUES),
        (
            "dataPlaneRouting",
            REPLICATION_CONFIGURATION_DATA_PLANE_ROUTING_VALUES,
        ),
        ("internetProtocol", INTERNET_PROTOCOL_VALUES),
        ("outpostSnapshotLocation", OUTPOST_SNAPSHOT_LOCATION_VALUES),
    ]
}

/// A one-member JSON object, for a member name that is only known at run time.
fn member(name: &str, value: Value) -> Value {
    let mut object = Map::new();
    object.insert(name.to_string(), value);
    Value::Object(object)
}

/// An update request naming `template_id` and the members of `extra`.
fn update_request(template_id: &str, extra: &Value) -> Value {
    let mut request = json!({"replicationConfigurationTemplateID": template_id});
    for (name, value) in extra.as_object().cloned().unwrap_or_default() {
        request[name] = value;
    }
    request
}

/// Every value the model declares for an enum-valued member of the template is stored by
/// the create, reported by the read, kept by an update that omits the member and replaced
/// by one that names it.
#[tokio::test]
async fn every_declared_value_of_a_template_enum_member_round_trips() {
    for (name, catalog) in enum_members() {
        assert!(
            !catalog.is_empty(),
            "member {name:?}: the model declares no values for it"
        );
        for (index, value) in catalog.iter().enumerate() {
            let case = format!("{name} = {value}");
            // One template per case: the service admits one template per account.
            let mgn = Mgn::new();
            mgn.initialize().await;

            let mut created_with = member(name, json!(value));
            created_with["ebsEncryptionKeyArn"] = json!(encryption_key_arn());
            let (status, created) = mgn.call(CREATE, &template_request(&created_with)).await;
            assert_eq!(
                status, 201,
                "case {case:?}: the create expected 201, got {status} with {created:?}"
            );
            assert_eq!(
                created[name].as_str(),
                Some(*value),
                "case {case:?}: the create must answer the stored value, got {:?}",
                created[name]
            );
            let template_id = created["replicationConfigurationTemplateID"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no id in {created:?}"))
                .to_string();

            let stored = read_back(&mgn, &case, &template_id).await;
            assert_eq!(
                stored[name].as_str(),
                Some(*value),
                "case {case:?}: the read must report the stored value, got {stored:?}"
            );

            // An update that names another member keeps this one.
            let (status, unchanged) = mgn
                .call(
                    UPDATE,
                    &update_request(
                        &template_id,
                        &json!({"replicationServerInstanceType": "m5.large"}),
                    ),
                )
                .await;
            assert_eq!(
                (status, unchanged[name].as_str()),
                (200, Some(*value)),
                "case {case:?}: an update that omits {name} must keep it, got {status} with \
                 {unchanged:?}"
            );

            // An update naming the catalog's next value replaces it, and the read agrees.
            let replacement = catalog[(index + 1) % catalog.len()];
            let (status, updated) = mgn
                .call(
                    UPDATE,
                    &update_request(&template_id, &member(name, json!(replacement))),
                )
                .await;
            assert_eq!(
                (status, updated[name].as_str()),
                (200, Some(replacement)),
                "case {case:?}: an update naming {name} must replace it with {replacement:?}, got \
                 {status} with {updated:?}"
            );
            let stored = read_back(&mgn, &case, &template_id).await;
            assert_eq!(
                stored[name].as_str(),
                Some(replacement),
                "case {case:?}: the read must report what the update left, got {stored:?}"
            );
        }
    }
}

/// The storage configurations a template can carry: every `StorageType` the model
/// declares, each one with and without the FSx ONTAP configuration the
/// `StorageConfiguration` shape carries beside it.
fn storage_configurations() -> Vec<(String, Value)> {
    let mut rows: Vec<(String, Value)> = Vec::new();
    for storage_type in STORAGE_TYPE_VALUES {
        rows.push((
            format!("storageType {storage_type}, no fsxOntapConfiguration"),
            json!({"storageType": storage_type}),
        ));
        rows.push((
            format!("storageType {storage_type} with an fsxOntapConfiguration"),
            json!({
                "storageType": storage_type,
                "fsxOntapConfiguration": {
                    "storageVirtualMachineId": "svm-0123456789abcdef0",
                    "credentialsSecretArn": format!(
                        "arn:aws:secretsmanager:{REGION}:{EMULATOR_ACCOUNT}:secret:ontap"
                    ),
                },
            }),
        ));
    }
    rows
}

/// A template's whole `storageConfiguration` is stored by the create, reported by the
/// read, kept by an update that omits it and replaced by one that names another.
#[tokio::test]
async fn a_templates_storage_configuration_round_trips() {
    let rows = storage_configurations();
    assert!(
        rows.len() > 1,
        "the model must declare more than one StorageType for a replacement to differ, got \
         {rows:?}"
    );
    for (index, (case, configuration)) in rows.iter().enumerate() {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let (status, created) = mgn
            .call(
                CREATE,
                &template_request(&json!({"storageConfiguration": configuration})),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: the create expected 201, got {status} with {created:?}"
        );
        assert_eq!(
            &created["storageConfiguration"], configuration,
            "case {case:?}: the create must answer the configuration the request named, got {:?}",
            created["storageConfiguration"]
        );
        let template_id = created["replicationConfigurationTemplateID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no id in {created:?}"))
            .to_string();

        let stored = read_back(&mgn, case, &template_id).await;
        assert_eq!(
            &stored["storageConfiguration"], configuration,
            "case {case:?}: the read must report the stored configuration, got {stored:?}"
        );

        // An update that names another member keeps the storage configuration.
        let (status, unchanged) = mgn
            .call(
                UPDATE,
                &update_request(&template_id, &json!({"bandwidthThrottling": 10})),
            )
            .await;
        assert_eq!(status, 200, "case {case:?}: the update expected 200, got {status} with {unchanged:?}");
        assert_eq!(
            &unchanged["storageConfiguration"], configuration,
            "case {case:?}: an update that omits storageConfiguration must keep it, got \
             {unchanged:?}"
        );

        // An update naming the next configuration of the table replaces it, and the read
        // agrees.
        let replacement = &rows[(index + 1) % rows.len()].1;
        let (status, updated) = mgn
            .call(
                UPDATE,
                &update_request(
                    &template_id,
                    &json!({"storageConfiguration": replacement}),
                ),
            )
            .await;
        assert_eq!(
            (status, &updated["storageConfiguration"]),
            (200, replacement),
            "case {case:?}: an update naming storageConfiguration must replace it, got {status} \
             with {updated:?}"
        );
        let stored = read_back(&mgn, case, &template_id).await;
        assert_eq!(
            &stored["storageConfiguration"], replacement,
            "case {case:?}: the read must report what the update left, got {stored:?}"
        );
    }
}
