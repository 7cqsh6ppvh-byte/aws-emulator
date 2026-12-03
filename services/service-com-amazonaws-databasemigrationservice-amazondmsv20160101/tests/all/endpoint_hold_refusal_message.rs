// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the `InvalidResourceStateFault` refusal `DeleteEndpoint` answers a
//! delete of an endpoint a DMS Serverless replication configuration still names with.
//!
//! The rule under test: the refusal carries the sentence DMS serves for the class of
//! resource that holds the endpoint — for a replication configuration, its fixed text with
//! the ARN of the endpoint the request named, single-quoted, as the only variable part, so
//! neither the holding configuration nor how many hold it is disclosed — and the endpoint
//! survives the refusal unchanged.
//!
//! The rows span what the rule generalises over: which end of the configuration the delete
//! names (both are asserted per row), the engine the endpoint runs and therefore the shape
//! of its connection parameters, the replication type of the configuration that holds it,
//! how many configurations hold the same endpoint (one, and more than one), and whether the
//! endpoint's ARN carries a resource id the caller supplied or one DMS minted — none of
//! which the sentence varies with.
//!
//! Every case drives the real wire path through the router, so what is asserted is what a
//! client sees, body and HTTP status included.

use serde_json::json;

use crate::migration_task_slice::{error_code, table_mappings, text, Emulator};

/// The error code DMS answers a delete of an endpoint another resource holds with, which
/// the model declares for `DeleteEndpoint`.
const INVALID_RESOURCE_STATE: &str = "InvalidResourceStateFault";

/// The status an endpoint a refused delete left alone reports (`Endpoint$Status`).
const ACTIVE: &str = "active";

/// The sentence DMS serves for an endpoint one or more replication configurations hold.
///
/// The FIXED text is the service's, reproduced here as the requirement; the only VARIABLE
/// part is the ARN of the endpoint the request named, single-quoted.
fn expected_message(endpoint_arn: &str) -> String {
    format!("Endpoint '{endpoint_arn}' is part of one or more ReplicationConfigs.")
}

/// One row of the table: a pair of endpoints and the configurations that hold them.
struct Row {
    /// What this row varies, named in every assertion of it.
    case: &'static str,
    /// The engine both endpoints of the row run, from the catalog `CreateEndpoint$EngineName`
    /// publishes.
    engine_name: &'static str,
    /// The extra members the engine's connection parameters need, merged into each create.
    settings: serde_json::Value,
    /// The `ReplicationType` of every configuration of the row, one of the values
    /// `MigrationTypeValue` admits.
    replication_type: &'static str,
    /// The capacity ceiling the row's `ComputeConfig` names.
    max_capacity_units: i64,
    /// How many configurations name the row's endpoints — "one or more" is the sentence's
    /// own wording, so the count must not reach it.
    configs: usize,
    /// Whether the creates supply the last field of the endpoint ARN themselves: with one,
    /// the ARN carries the caller's resource id, without one DMS mints it.
    caller_supplied_resource_id: bool,
}

/// Create an endpoint for `row` and return its ARN.
async fn endpoint(emulator: &Emulator, row: &Row, index: usize, endpoint_type: &str) -> String {
    let identifier = format!("held-{index}-{endpoint_type}");
    let mut body = json!({
        "EndpointIdentifier": identifier,
        "EndpointType": endpoint_type,
        "EngineName": row.engine_name,
    });
    let members = body.as_object_mut().expect("the create body is an object");
    for (name, value) in row
        .settings
        .as_object()
        .expect("a row's settings are an object")
    {
        members.insert(name.clone(), value.clone());
    }
    if row.caller_supplied_resource_id {
        members.insert(
            "ResourceIdentifier".to_string(),
            json!(format!("HELD{index}{endpoint_type}")),
        );
    }
    let created = emulator.ok(row.case, "CreateEndpoint", &body).await;
    text(&created, "/Endpoint/EndpointArn")
}

#[tokio::test]
async fn the_refusal_for_an_endpoint_a_replication_config_holds_carries_the_message_dms_serves() {
    let rows = [
        Row {
            case: "one configuration, a relational engine, a minted resource id",
            engine_name: "postgres",
            settings: json!({ "ServerName": "held.example.invalid", "Port": 5432 }),
            replication_type: "full-load",
            max_capacity_units: 2,
            configs: 1,
            caller_supplied_resource_id: false,
        },
        Row {
            case: "one configuration, an engine whose parameters sit in a settings structure",
            engine_name: "s3",
            settings: json!({ "S3Settings": { "BucketName": "held-bucket" } }),
            replication_type: "cdc",
            max_capacity_units: 8,
            configs: 1,
            caller_supplied_resource_id: false,
        },
        Row {
            case: "two configurations holding the same endpoints",
            engine_name: "mysql",
            settings: json!({ "ServerName": "held.example.invalid", "Port": 3306 }),
            replication_type: "full-load-and-cdc",
            max_capacity_units: 16,
            configs: 2,
            caller_supplied_resource_id: false,
        },
        Row {
            case: "one configuration, an ARN whose resource id the caller supplied",
            engine_name: "oracle",
            settings: json!({ "ServerName": "held.example.invalid", "Port": 1521 }),
            replication_type: "full-load",
            max_capacity_units: 4,
            configs: 1,
            caller_supplied_resource_id: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // One emulator per row, so each row's account holds only its own resources and the
        // refusal cannot be served by a holder another row created.
        let emulator = Emulator::new();
        let source_arn = endpoint(&emulator, row, index, "source").await;
        let target_arn = endpoint(&emulator, row, index, "target").await;

        let mut config_arns = Vec::new();
        for ordinal in 0..row.configs {
            let created = emulator
                .ok(
                    row.case,
                    "CreateReplicationConfig",
                    &json!({
                        "ReplicationConfigIdentifier": format!("holder-{index}-{ordinal}"),
                        "SourceEndpointArn": source_arn,
                        "TargetEndpointArn": target_arn,
                        "ReplicationType": row.replication_type,
                        "TableMappings": table_mappings(),
                        "ComputeConfig": { "MaxCapacityUnits": row.max_capacity_units },
                    }),
                )
                .await;
            config_arns.push(text(&created, "/ReplicationConfig/ReplicationConfigArn"));
        }

        // BOTH ends of the configuration are held, and each is refused with the sentence
        // naming ITS OWN ARN.
        for (end, arn) in [("source", &source_arn), ("target", &target_arn)] {
            let (status, refused) = emulator
                .call("DeleteEndpoint", &json!({ "EndpointArn": arn }))
                .await;
            let message = text(&refused, "/message");
            assert_eq!(
                (status, error_code(&refused).as_str(), message.as_str()),
                (
                    400,
                    INVALID_RESOURCE_STATE,
                    expected_message(arn).as_str()
                ),
                "case {:?}: expected the {end} endpoint's delete to be refused with the \
                 message DMS serves for an endpoint a configuration holds, got {status} \
                 {refused}",
                row.case
            );
            // The sentence discloses no holder: a configuration's ARN never appears in it,
            // whichever of the row's configurations hold the endpoint.
            for config_arn in &config_arns {
                assert!(
                    !message.contains(config_arn.as_str()),
                    "case {:?}: expected the {end} endpoint's refusal to name no holding \
                     configuration, got {message:?} naming {config_arn:?}",
                    row.case
                );
            }

            // The refused delete left the endpoint as it was.
            let described = emulator
                .ok(
                    row.case,
                    "DescribeEndpoints",
                    &json!({ "Filters": [{ "Name": "endpoint-arn", "Values": [arn] }] }),
                )
                .await;
            assert_eq!(
                (
                    text(&described, "/Endpoints/0/EndpointArn").as_str(),
                    text(&described, "/Endpoints/0/Status").as_str(),
                ),
                (arn.as_str(), ACTIVE),
                "case {:?}: expected the refused delete to leave the {end} endpoint as it \
                 was, got {described}",
                row.case
            );
        }

        // The control: once every configuration has left the account the delete is not
        // refused at all, so the sentence above belongs to the hold rather than to the
        // delete.
        for config_arn in &config_arns {
            emulator
                .ok(
                    row.case,
                    "DeleteReplicationConfig",
                    &json!({ "ReplicationConfigArn": config_arn }),
                )
                .await;
        }
        for (end, arn) in [("source", &source_arn), ("target", &target_arn)] {
            let deleted = emulator
                .ok(row.case, "DeleteEndpoint", &json!({ "EndpointArn": arn }))
                .await;
            assert_eq!(
                text(&deleted, "/Endpoint/EndpointArn").as_str(),
                arn.as_str(),
                "case {:?}: expected the {end} endpoint to be deletable once no \
                 configuration held it, got {deleted}",
                row.case
            );
        }
    }
}

/// The hold a replication TASK has on an endpoint is a different class of holder, and DMS
/// words its refusal differently: that sentence names the task that holds the endpoint, so
/// the configuration sentence is not served for it.
#[tokio::test]
async fn the_refusal_for_an_endpoint_a_replication_task_holds_is_not_the_configuration_sentence() {
    let case = "an endpoint a replication task holds";
    let emulator = Emulator::new();
    let instance_arn = emulator.available_instance("holder-instance").await;
    let source_arn = emulator
        .endpoint("task-held-source", "source", "postgres")
        .await;
    let target_arn = emulator
        .endpoint("task-held-target", "target", "postgres")
        .await;
    let task = emulator
        .ok(
            case,
            "CreateReplicationTask",
            &json!({
                "ReplicationTaskIdentifier": "endpoint-holder",
                "SourceEndpointArn": source_arn,
                "TargetEndpointArn": target_arn,
                "ReplicationInstanceArn": instance_arn,
                "MigrationType": "full-load",
                "TableMappings": table_mappings(),
            }),
        )
        .await;
    let task_arn = text(&task, "/ReplicationTask/ReplicationTaskArn");

    for (end, arn) in [("source", &source_arn), ("target", &target_arn)] {
        let (status, refused) = emulator
            .call("DeleteEndpoint", &json!({ "EndpointArn": arn }))
            .await;
        let message = text(&refused, "/message");
        assert_eq!(
            (
                status,
                error_code(&refused).as_str(),
                message.contains(arn.as_str()),
                message.contains(task_arn.as_str()),
                message == expected_message(arn),
            ),
            (400, INVALID_RESOURCE_STATE, true, true, false),
            "case {case:?}: expected the {end} endpoint's delete to be refused with the \
             task sentence, naming the endpoint and the task that holds it, got {status} \
             {refused}"
        );
    }
}
