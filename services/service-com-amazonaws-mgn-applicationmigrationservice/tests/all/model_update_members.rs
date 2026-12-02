// SPDX-License-Identifier: CC0-1.0

//! The members the refreshed upstream model added to resources this service already
//! holds, end to end over HTTP: a network migration definition's `definitionType` and a
//! replication configuration template's `outpostSnapshotLocation`.
//!
//! The rules under test:
//!
//! * A member the model adds to a resource is part of that resource's record: the create
//!   stores the value the request named, every read of the resource reports it, and an
//!   update that names it replaces it while an update that omits it keeps it.
//! * Where the model documents the value the service maintains for a member the request
//!   omitted, the record carries THAT value rather than the absence the request left:
//!   `definitionType` is `MIGRATION` ("If you omit this value, the definition type is
//!   `MIGRATION`").
//!
//! The harness (`Mgn`, the region and account constants) is the one
//! `application_lifecycle.rs` defines; the network-migration operations are reached under
//! `/network-migration/<Operation>`.

use serde_json::{json, Value};

use crate::application_lifecycle::{Mgn, EMULATOR_ACCOUNT};

/// The modelled `http.uri` of `CreateNetworkMigrationDefinition`, without the leading
/// slash the harness adds.
const CREATE_DEFINITION: &str = "network-migration/CreateNetworkMigrationDefinition";

/// The modelled `http.uri` of `GetNetworkMigrationDefinition`, likewise.
const GET_DEFINITION: &str = "network-migration/GetNetworkMigrationDefinition";

/// The modelled `http.uri` of `UpdateNetworkMigrationDefinition`, likewise.
const UPDATE_DEFINITION: &str = "network-migration/UpdateNetworkMigrationDefinition";

/// The modelled `http.uri` of `ListNetworkMigrationDefinitions`, likewise.
const LIST_DEFINITIONS: &str = "network-migration/ListNetworkMigrationDefinitions";

/// The model's `DefinitionType` values, in model order
/// (`smithy_query(query="shape",shape="DefinitionType")` → `values`).
const DEFINITION_TYPES: [&str; 2] = ["MIGRATION", "NEW_NETWORK"];

/// The `DefinitionType` a definition created without one is maintained under, as the
/// model documents the member itself
/// (`smithy_query(query="shape",shape="CreateNetworkMigrationDefinitionRequest")` →
/// `definitionType`).
const MAINTAINED_DEFINITION_TYPE: &str = "MIGRATION";

/// The model's `OutpostSnapshotLocation` values, in model order
/// (`smithy_query(query="shape",shape="OutpostSnapshotLocation")` → `values`).
const OUTPOST_SNAPSHOT_LOCATIONS: [&str; 2] = ["OUTPOST", "REGION"];

/// A create request for a network migration definition carrying `extra`.
fn definition_request(name: &str, extra: &Value) -> Value {
    let mut request = json!({
        "name": name,
        "targetS3Configuration": {
            "s3Bucket": "migration-artifacts",
            "s3BucketOwner": EMULATOR_ACCOUNT,
        },
        "targetNetwork": {"topology": "ISOLATED_VPC"},
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    request
}

/// `definitionType` is stored by the create, reported by every read of the definition,
/// replaced by an update that names it and kept by one that does not — and a create that
/// named none carries the value the service maintains.
#[tokio::test]
async fn a_definitions_definition_type_is_stored_and_reported() {
    // (case, what the create named, what the record must report)
    let mut rows: Vec<(&str, Value, &str)> = vec![(
        "no definitionType — the value the service maintains",
        json!({}),
        MAINTAINED_DEFINITION_TYPE,
    )];
    for definition_type in DEFINITION_TYPES {
        rows.push((
            "an explicit definitionType of the model's catalog",
            json!({"definitionType": definition_type}),
            definition_type,
        ));
    }

    for (case, named, expected) in rows {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let (status, created) = mgn
            .call(CREATE_DEFINITION, &definition_request("a-plan", &named))
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateNetworkMigrationDefinition expected 201, got {status} with \
             {created:?}"
        );
        assert_eq!(
            created["definitionType"].as_str(),
            Some(expected),
            "case {case:?}: the create must answer the stored definitionType, got {:?}",
            created["definitionType"]
        );
        let definition_id = created["networkMigrationDefinitionID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no id in {created:?}"))
            .to_string();

        // Every read of the definition reports it: the get, and the listing's summary.
        let (status, read_back) = mgn
            .call(
                GET_DEFINITION,
                &json!({"networkMigrationDefinitionID": definition_id.clone()}),
            )
            .await;
        assert_eq!(
            (status, read_back["definitionType"].as_str()),
            (200, Some(expected)),
            "case {case:?}: the get must report the stored definitionType, got {status} with \
             {read_back:?}"
        );
        let (status, listed) = mgn.call(LIST_DEFINITIONS, &json!({})).await;
        assert_eq!(
            (status, listed["items"][0]["definitionType"].as_str()),
            (200, Some(expected)),
            "case {case:?}: the listing must report the stored definitionType, got {status} with \
             {listed:?}"
        );

        // An update that omits it keeps it; one that names it replaces it, and the get
        // agrees.
        let (status, unchanged) = mgn
            .call(
                UPDATE_DEFINITION,
                &json!({
                    "networkMigrationDefinitionID": definition_id.clone(),
                    "description": "edited",
                }),
            )
            .await;
        assert_eq!(
            (status, unchanged["definitionType"].as_str()),
            (200, Some(expected)),
            "case {case:?}: an update that omits definitionType must keep it, got {status} with \
             {unchanged:?}"
        );
        for replacement in DEFINITION_TYPES {
            let (status, updated) = mgn
                .call(
                    UPDATE_DEFINITION,
                    &json!({
                        "networkMigrationDefinitionID": definition_id.clone(),
                        "definitionType": replacement,
                    }),
                )
                .await;
            assert_eq!(
                (status, updated["definitionType"].as_str()),
                (200, Some(replacement)),
                "case {case:?}: an update naming definitionType must replace it, got {status} \
                 with {updated:?}"
            );
            let (_, read_back) = mgn
                .call(
                    GET_DEFINITION,
                    &json!({"networkMigrationDefinitionID": definition_id.clone()}),
                )
                .await;
            assert_eq!(
                read_back["definitionType"].as_str(),
                Some(replacement),
                "case {case:?}: the get must report what the update left, got {read_back:?}"
            );
        }
    }
}

/// A create request for a replication configuration template carrying `extra`: every
/// member the model requires, and nothing else.
pub(crate) fn template_request(extra: &Value) -> Value {
    let mut request = json!({
        "stagingAreaSubnetId": "subnet-0123456789abcdef",
        "associateDefaultSecurityGroup": true,
        "replicationServersSecurityGroupsIDs": ["sg-00000000000000001"],
        "replicationServerInstanceType": "t3.small",
        "useDedicatedReplicationServer": false,
        "defaultLargeStagingDiskType": "GP2",
        "ebsEncryption": "DEFAULT",
        "bandwidthThrottling": 0,
        "dataPlaneRouting": "PRIVATE_IP",
        "createPublicIP": false,
        "stagingAreaTags": {},
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    request
}

/// `outpostSnapshotLocation` is stored by the create, reported by the read, replaced by
/// an update that names it and kept by one that does not.
#[tokio::test]
async fn a_templates_outpost_snapshot_location_is_stored_and_reported() {
    // (case, what the create named, what the record must report)
    let mut rows: Vec<(&str, Value, Option<&str>)> = vec![(
        "no outpostSnapshotLocation",
        json!({}),
        None,
    )];
    for location in OUTPOST_SNAPSHOT_LOCATIONS {
        rows.push((
            "an explicit outpostSnapshotLocation of the model's catalog",
            json!({"outpostSnapshotLocation": location}),
            Some(location),
        ));
    }

    for (case, named, expected) in rows {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let (status, created) = mgn
            .call(
                "CreateReplicationConfigurationTemplate",
                &template_request(&named),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateReplicationConfigurationTemplate expected 201, got {status} \
             with {created:?}"
        );
        assert_eq!(
            created["outpostSnapshotLocation"].as_str(),
            expected,
            "case {case:?}: the create must answer the stored outpostSnapshotLocation, got {:?}",
            created["outpostSnapshotLocation"]
        );
        let template_id = created["replicationConfigurationTemplateID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no id in {created:?}"))
            .to_string();

        let (status, listed) = mgn
            .call(
                "DescribeReplicationConfigurationTemplates",
                &json!({"replicationConfigurationTemplateIDs": [template_id.clone()]}),
            )
            .await;
        assert_eq!(
            (
                status,
                listed["items"][0]["outpostSnapshotLocation"].as_str()
            ),
            (200, expected),
            "case {case:?}: the read must report the stored outpostSnapshotLocation, got {status} \
             with {listed:?}"
        );

        // An update that omits it keeps it; one that names it replaces it, and the read
        // agrees.
        let (status, unchanged) = mgn
            .call(
                "UpdateReplicationConfigurationTemplate",
                &json!({
                    "replicationConfigurationTemplateID": template_id.clone(),
                    "bandwidthThrottling": 10,
                }),
            )
            .await;
        assert_eq!(
            (status, unchanged["outpostSnapshotLocation"].as_str()),
            (200, expected),
            "case {case:?}: an update that omits outpostSnapshotLocation must keep it, got \
             {status} with {unchanged:?}"
        );
        for replacement in OUTPOST_SNAPSHOT_LOCATIONS {
            let (status, updated) = mgn
                .call(
                    "UpdateReplicationConfigurationTemplate",
                    &json!({
                        "replicationConfigurationTemplateID": template_id.clone(),
                        "outpostSnapshotLocation": replacement,
                    }),
                )
                .await;
            assert_eq!(
                (status, updated["outpostSnapshotLocation"].as_str()),
                (200, Some(replacement)),
                "case {case:?}: an update naming outpostSnapshotLocation must replace it, got \
                 {status} with {updated:?}"
            );
            let (_, read_back) = mgn
                .call(
                    "DescribeReplicationConfigurationTemplates",
                    &json!({"replicationConfigurationTemplateIDs": [template_id.clone()]}),
                )
                .await;
            assert_eq!(
                read_back["items"][0]["outpostSnapshotLocation"].as_str(),
                Some(replacement),
                "case {case:?}: the read must report what the update left, got {read_back:?}"
            );
        }
    }
}
