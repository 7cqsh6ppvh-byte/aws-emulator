// SPDX-License-Identifier: CC0-1.0

//! The DMS Serverless replication-CONFIGURATION slice: `CreateReplicationConfig`,
//! `DescribeReplicationConfigs`, `DeleteReplicationConfig`, and the hold a configuration
//! has on the endpoints it names.
//!
//! Four rules are asserted here, each over a SET of inputs rather than one request:
//!
//! 1. A created configuration is persisted, and every operation that answers with one
//!    reports it identically: the create response, the filtered describe that reads it
//!    back and the delete that echoes it carry the same `ReplicationConfig`, with the
//!    compute the replication will run on — every `ComputeConfig` parameter the request
//!    left unsaid resolved against the default its own member doc publishes.
//! 2. A `ComputeConfig` is held to the rules its member docs publish — the DCU catalog
//!    both capacity members are drawn from, the ceiling the request has to name, and the
//!    Availability Zone a Multi-AZ replication must not name — before anything is
//!    persisted: every value the catalog lists is accepted, everything outside it is
//!    refused, and a refused create leaves the account as it was.
//! 3. A member whose value names another resource — either endpoint ARN, the subnet group
//!    the compute asks for — is resolved before the configuration's own identifier is
//!    taken, and an identifier the account already holds is the resource that already
//!    exists.
//! 4. An endpoint a configuration names cannot be deleted while the configuration holds
//!    it, at either end, and goes once the configuration has left the account — the same
//!    rule a replication task's endpoints follow.
//!
//! Every case drives the real wire path through the router, so what is asserted is what a
//! client sees, body and HTTP status included.

use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::{
    availability_zone_for, default_kms_key_arn, dms_arn, service_state,
    ReplicationSubnetGroupRecord, SubnetRecord, CAPACITY_UNITS, DEFAULT_MAINTENANCE_WINDOW,
    DEFAULT_MIN_CAPACITY_UNITS,
};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};

/// The error code DMS answers a parameter whose value is not one it accepts with. It is
/// not among the operation's modelled errors, so the recorded responses are its only
/// authority.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The error code the framework answers a request whose members cannot hold together
/// with.
const VALIDATION: &str = "ValidationException";

/// The table mappings every case sends, as `TableMappings` requires a JSON document.
fn table_mappings() -> String {
    json!({
        "rules": [{
            "rule-type": "selection",
            "rule-id": "1",
            "rule-name": "1",
            "object-locator": { "schema-name": "public", "table-name": "%" },
            "rule-action": "include",
        }],
    })
    .to_string()
}

/// A source and a target endpoint, created through `CreateEndpoint`, for a case to name.
async fn endpoint_pair(emulator: &Emulator, case: &str) -> (String, String) {
    (
        emulator
            .endpoint(&format!("{case}-source"), "source", "postgres")
            .await,
        emulator
            .endpoint(&format!("{case}-target"), "target", "postgres")
            .await,
    )
}

/// Persist a replication subnet group under `identifier`, the way the subnet-group suites
/// of this target drive its own create: a group exists here because the store holds one,
/// so the resolution of `ComputeConfig$ReplicationSubnetGroupId` can be asserted on a
/// group that EXISTS as well as on one that does not, without standing Amazon EC2 up.
fn persist_subnet_group(emulator: &Emulator, identifier: &str) {
    let state = service_state(emulator.engine()).expect("the dms store");
    state.lock().replication_subnet_groups.insert(
        identifier.to_string(),
        ReplicationSubnetGroupRecord {
            arn: dms_arn(REGION, "subgrp", identifier),
            identifier: identifier.to_string(),
            description: format!("subnets for {identifier}"),
            vpc_id: "vpc-0dms0000000000001".to_string(),
            subnets: vec![
                SubnetRecord {
                    identifier: "subnet-0dms0000000000001".to_string(),
                    availability_zone: format!("{REGION}a"),
                    ipv4: true,
                    ipv6: false,
                },
                SubnetRecord {
                    identifier: "subnet-0dms0000000000002".to_string(),
                    availability_zone: format!("{REGION}b"),
                    ipv4: true,
                    ipv6: false,
                },
            ],
            // This suite asserts nothing about a group's tags.
            tags: Vec::new(),
        },
    );
}

/// The identifiers of every replication configuration the account holds, read back
/// through the unfiltered describe.
async fn config_identifiers(emulator: &Emulator, case: &str) -> Vec<String> {
    let described = emulator
        .ok(case, "DescribeReplicationConfigs", &json!({}))
        .await;
    described
        .pointer("/ReplicationConfigs")
        .and_then(Value::as_array)
        .map(|records| {
            records
                .iter()
                .map(|record| {
                    record
                        .get("ReplicationConfigIdentifier")
                        .and_then(Value::as_str)
                        .unwrap_or("<missing>")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the create table: a request shape, and the compute it resolves to.
struct CreateCase {
    /// What this row varies.
    name: &'static str,
    /// The `ReplicationConfigIdentifier` it creates.
    identifier: &'static str,
    /// The `ReplicationType`, one of the three values `MigrationTypeValue` admits.
    replication_type: &'static str,
    /// The `ComputeConfig` the request carries.
    compute: Value,
    /// The Availability Zone the stored compute reports, which a Multi-AZ replication has
    /// none of.
    availability_zone: Option<String>,
    /// The `MinCapacityUnits` the stored compute reports.
    min_capacity_units: i64,
    /// The `PreferredMaintenanceWindow` the stored compute reports.
    maintenance_window: String,
    /// The `KmsKeyId` the stored compute reports.
    kms_key_id: String,
}

/// Rule 1: a created configuration is persisted and reported identically by every
/// operation that answers with one, with the compute every parameter the request left
/// unsaid resolved against its own documented default.
///
/// The rows differ along what the rule generalises over: the replication type, how much
/// of the compute the request names, whether the replication is Multi-AZ (which is what
/// decides whether it sits in one Availability Zone), whether it names a subnet group, and
/// whether it carries the optional settings documents at all.
#[tokio::test]
async fn a_created_replication_config_is_reported_the_same_by_every_operation() {
    let emulator = Emulator::new();
    let (source_arn, target_arn) = endpoint_pair(&emulator, "config").await;
    persist_subnet_group(&emulator, "serverless-subnets");

    let cases = vec![
        CreateCase {
            name: "only the required capacity ceiling",
            identifier: "minimal-compute",
            replication_type: "full-load",
            compute: json!({ "MaxCapacityUnits": 4 }),
            availability_zone: Some(availability_zone_for(REGION, 0)),
            min_capacity_units: i64::from(DEFAULT_MIN_CAPACITY_UNITS),
            maintenance_window: DEFAULT_MAINTENANCE_WINDOW.to_string(),
            kms_key_id: default_kms_key_arn(REGION),
        },
        CreateCase {
            name: "a Multi-AZ replication, which names no zone",
            identifier: "multi-az-compute",
            replication_type: "cdc",
            compute: json!({
                "MaxCapacityUnits": 384,
                "MinCapacityUnits": 16,
                "MultiAZ": true,
                "DnsNameServers": "1.1.1.1,2.2.2.2",
                "ReplicationSubnetGroupId": "serverless-subnets",
            }),
            availability_zone: None,
            min_capacity_units: 16,
            maintenance_window: DEFAULT_MAINTENANCE_WINDOW.to_string(),
            kms_key_id: default_kms_key_arn(REGION),
        },
        CreateCase {
            name: "every compute parameter named by the request",
            identifier: "full-compute",
            replication_type: "full-load-and-cdc",
            compute: json!({
                "MaxCapacityUnits": 1,
                "MinCapacityUnits": 1,
                "MultiAZ": false,
                "AvailabilityZone": format!("{REGION}c"),
                "PreferredMaintenanceWindow": "tue:04:30-tue:05:00",
                "KmsKeyId": dms_arn(REGION, "key", "caller-named-key"),
                "VpcSecurityGroupIds": ["sg-0dms0000000000001"],
            }),
            availability_zone: Some(format!("{REGION}c")),
            min_capacity_units: 1,
            maintenance_window: "tue:04:30-tue:05:00".to_string(),
            kms_key_id: dms_arn(REGION, "key", "caller-named-key"),
        },
    ];

    for case in cases {
        let name = case.name;
        let request = json!({
            "ReplicationConfigIdentifier": case.identifier,
            "SourceEndpointArn": source_arn,
            "TargetEndpointArn": target_arn,
            "ReplicationType": case.replication_type,
            "TableMappings": table_mappings(),
            "ComputeConfig": case.compute,
            "Tags": [{ "Key": "slice", "Value": "serverless" }],
        });
        let created = emulator
            .ok(name, "CreateReplicationConfig", &request)
            .await;
        let config = created
            .pointer("/ReplicationConfig")
            .cloned()
            .unwrap_or(Value::Null);

        let arn = text(&config, "/ReplicationConfigArn");
        let expected_prefix = format!("arn:aws:dms:{REGION}:{ACCOUNT}:replication-config:");
        assert!(
            arn.starts_with(&expected_prefix),
            "case {name:?}: expected the configuration's ARN to be minted under \
             {expected_prefix:?}, got {arn:?}"
        );
        assert_eq!(
            (
                text(&config, "/ReplicationConfigIdentifier"),
                text(&config, "/ReplicationType"),
                text(&config, "/SourceEndpointArn"),
                text(&config, "/TargetEndpointArn"),
                text(&config, "/TableMappings"),
            ),
            (
                case.identifier.to_string(),
                case.replication_type.to_string(),
                source_arn.clone(),
                target_arn.clone(),
                table_mappings(),
            ),
            "case {name:?}: expected the configuration to report what the request named, \
             got {config}"
        );
        assert_eq!(
            (
                config.pointer("/ComputeConfig/MaxCapacityUnits").cloned(),
                config.pointer("/ComputeConfig/MinCapacityUnits").cloned(),
                config
                    .pointer("/ComputeConfig/AvailabilityZone")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                text(&config, "/ComputeConfig/PreferredMaintenanceWindow"),
                text(&config, "/ComputeConfig/KmsKeyId"),
            ),
            (
                case.compute.get("MaxCapacityUnits").cloned(),
                Some(json!(case.min_capacity_units)),
                case.availability_zone.clone(),
                case.maintenance_window.clone(),
                case.kms_key_id.clone(),
            ),
            "case {name:?}: expected the compute the replication will run on, got {config}"
        );
        assert_eq!(
            (
                config.pointer("/IsReadOnly").cloned(),
                config
                    .pointer("/ReplicationConfigCreateTime")
                    .is_some_and(Value::is_number),
                config.pointer("/ReplicationConfigUpdateTime").cloned(),
            ),
            (Some(json!(false)), true, None),
            "case {name:?}: expected a caller-created configuration to report a creation \
             time, no update time and IsReadOnly false, got {config}"
        );

        // Rule 1's round trip: the record the create persisted is the record the describe
        // reports, member for member.
        let described = emulator
            .ok(
                name,
                "DescribeReplicationConfigs",
                &json!({
                    "Filters": [{ "Name": "replication-config-arn", "Values": [arn] }],
                }),
            )
            .await;
        assert_eq!(
            described.pointer("/ReplicationConfigs"),
            Some(&json!([config])),
            "case {name:?}: expected the describe to read back exactly the configuration \
             the create reported, got {described}"
        );

        // And the other handle a configuration is addressed by selects the same record.
        let by_id = emulator
            .ok(
                name,
                "DescribeReplicationConfigs",
                &json!({
                    "Filters": [{
                        "Name": "replication-config-id",
                        "Values": [case.identifier],
                    }],
                }),
            )
            .await;
        assert_eq!(
            by_id.pointer("/ReplicationConfigs"),
            Some(&json!([config])),
            "case {name:?}: expected the identifier filter to select the same \
             configuration, got {by_id}"
        );
    }

    // The unfiltered describe reports every configuration the account holds, oldest first.
    assert_eq!(
        config_identifiers(&emulator, "every configuration the account holds").await,
        vec![
            "minimal-compute".to_string(),
            "multi-az-compute".to_string(),
            "full-compute".to_string(),
        ],
        "expected the unfiltered describe to report the configurations in creation order"
    );
}

/// Rule 2, the accepting half: every DCU value the `MaxCapacityUnits` doc lists is one
/// DMS provisions a replication with, including both published bounds.
///
/// The catalog comes from the member doc ("The list of valid DCU values includes 1, 2, 4,
/// 8, 16, 32, 64, 128, 192, 256, and 384"), which the handler and this case read from the
/// same place.
#[tokio::test]
async fn every_published_capacity_unit_value_is_accepted() {
    let case = "the published DCU catalog";
    let emulator = Emulator::new();
    let (source_arn, target_arn) = endpoint_pair(&emulator, "capacity").await;

    for units in CAPACITY_UNITS {
        let created = emulator
            .ok(
                case,
                "CreateReplicationConfig",
                &json!({
                    "ReplicationConfigIdentifier": format!("capacity-{units}"),
                    "SourceEndpointArn": source_arn,
                    "TargetEndpointArn": target_arn,
                    "ReplicationType": "full-load",
                    "TableMappings": table_mappings(),
                    "ComputeConfig": { "MaxCapacityUnits": units, "MinCapacityUnits": 1 },
                }),
            )
            .await;
        assert_eq!(
            created
                .pointer("/ReplicationConfig/ComputeConfig/MaxCapacityUnits")
                .cloned(),
            Some(json!(units)),
            "case {case:?}: expected {units} DCUs to be accepted and reported back, got \
             {created}"
        );
    }
}

/// Rule 2, the refusing half: a `ComputeConfig` outside the rules its member docs publish
/// is refused, on the channel that refusal belongs to, and the create persists nothing.
///
/// The rows span the rule: a missing ceiling, a capacity between two catalog entries, one
/// past the published maximum, one below the published minimum, a floor above the
/// ceiling, and a zone named for a replication that spans more than one.
#[tokio::test]
async fn a_compute_config_outside_the_published_rules_is_refused() {
    let emulator = Emulator::new();
    let (source_arn, target_arn) = endpoint_pair(&emulator, "refused").await;

    let cases = [
        (
            "no capacity ceiling at all",
            json!({ "MinCapacityUnits": 1 }),
            VALIDATION,
        ),
        (
            "a ceiling between two catalog entries",
            json!({ "MaxCapacityUnits": 3 }),
            INVALID_PARAMETER_VALUE,
        ),
        (
            "a ceiling past the published maximum",
            json!({ "MaxCapacityUnits": 512 }),
            INVALID_PARAMETER_VALUE,
        ),
        (
            "a floor below the published minimum",
            json!({ "MaxCapacityUnits": 8, "MinCapacityUnits": 0 }),
            INVALID_PARAMETER_VALUE,
        ),
        (
            "a floor above the ceiling",
            json!({ "MaxCapacityUnits": 2, "MinCapacityUnits": 4 }),
            VALIDATION,
        ),
        (
            "a zone named for a Multi-AZ replication",
            json!({
                "MaxCapacityUnits": 8,
                "MultiAZ": true,
                "AvailabilityZone": availability_zone_for(REGION, 0),
            }),
            VALIDATION,
        ),
    ];

    for (name, compute, expected_code) in cases {
        let (status, refused) = emulator
            .call(
                "CreateReplicationConfig",
                &json!({
                    "ReplicationConfigIdentifier": "never-created",
                    "SourceEndpointArn": source_arn,
                    "TargetEndpointArn": target_arn,
                    "ReplicationType": "full-load",
                    "TableMappings": table_mappings(),
                    "ComputeConfig": compute,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&refused).contains(expected_code)),
            (400, true),
            "case {name:?}: expected a 400 {expected_code} for a compute DMS does not \
             provision, got {status} {refused}"
        );
    }

    // Nothing any of those requests named reached the store: the account holds no
    // configuration at all.
    assert_eq!(
        config_identifiers(&emulator, "after every refused create").await,
        Vec::<String>::new(),
        "expected a refused create to persist nothing"
    );
}

/// Rule 3: every value that names another resource is resolved before the configuration's
/// own identifier is taken, and an identifier the account holds is the resource that
/// already exists.
#[tokio::test]
async fn a_replication_config_resolves_what_it_names_before_it_is_created() {
    let case = "resolution before creation";
    let emulator = Emulator::new();
    let (source_arn, target_arn) = endpoint_pair(&emulator, "resolve").await;
    persist_subnet_group(&emulator, "held-subnets");
    let absent_endpoint = dms_arn(REGION, "endpoint", "ABSENTENDPOINT0000000000001");

    let request = |identifier: &str, source: &str, target: &str, compute: Value| {
        json!({
            "ReplicationConfigIdentifier": identifier,
            "SourceEndpointArn": source,
            "TargetEndpointArn": target,
            "ReplicationType": "full-load",
            "TableMappings": table_mappings(),
            "ComputeConfig": compute,
        })
    };
    let compute = || json!({ "MaxCapacityUnits": 8 });

    // An endpoint ARN that names no endpoint the account holds, at either end, is the
    // absent resource, worded as DMS words an unresolved endpoint ARN.
    for (end, source, target) in [
        ("source", absent_endpoint.as_str(), target_arn.as_str()),
        ("target", source_arn.as_str(), absent_endpoint.as_str()),
    ] {
        let (status, refused) = emulator
            .call(
                "CreateReplicationConfig",
                &request("absent-endpoint", source, target, compute()),
            )
            .await;
        assert_eq!(
            (
                status,
                error_code(&refused).contains("ResourceNotFoundFault"),
                text(&refused, "/message"),
            ),
            (
                400,
                true,
                format!("Endpoint ARN:{absent_endpoint} does not exist"),
            ),
            "case {case:?}: expected an absent {end} endpoint to be reported as the \
             resource it is, got {status} {refused}"
        );
    }

    // An endpoint of the OTHER type is a verdict on the request: a source member names a
    // source endpoint.
    let (status, swapped) = emulator
        .call(
            "CreateReplicationConfig",
            &request("swapped-ends", &target_arn, &source_arn, compute()),
        )
        .await;
    let message = text(&swapped, "/message");
    assert_eq!(
        (
            status,
            error_code(&swapped).contains(VALIDATION),
            message.contains("SourceEndpointArn") && message.contains(&target_arn),
        ),
        (400, true, true),
        "case {case:?}: expected the swapped ends to be refused, naming the member and the \
         endpoint it carried, got {status} {swapped}"
    );

    // A subnet group the compute names has to be one the account holds.
    let (status, absent_group) = emulator
        .call(
            "CreateReplicationConfig",
            &request(
                "absent-subnet-group",
                &source_arn,
                &target_arn,
                json!({ "MaxCapacityUnits": 8, "ReplicationSubnetGroupId": "no-such-group" }),
            ),
        )
        .await;
    assert_eq!(
        (
            status,
            error_code(&absent_group).contains(INVALID_PARAMETER_VALUE),
            text(&absent_group, "/message"),
        ),
        (
            400,
            true,
            "Replication Subnet Group 'no-such-group' does not exist.".to_string(),
        ),
        "case {case:?}: expected an unheld subnet group to be refused as the parameter it \
         is, got {status} {absent_group}"
    );

    // A group the account DOES hold is accepted and reported back, so the refusal above is
    // about the resolution and not about the member being set at all.
    let created = emulator
        .ok(
            case,
            "CreateReplicationConfig",
            &request(
                "held-subnet-group",
                &source_arn,
                &target_arn,
                json!({ "MaxCapacityUnits": 8, "ReplicationSubnetGroupId": "held-subnets" }),
            ),
        )
        .await;
    assert_eq!(
        text(
            &created,
            "/ReplicationConfig/ComputeConfig/ReplicationSubnetGroupId"
        ),
        "held-subnets",
        "case {case:?}: expected the held subnet group to be reported back, got {created}"
    );
    let first_arn = text(&created, "/ReplicationConfig/ReplicationConfigArn");

    // "A unique identifier": a second create under the same identifier is the resource
    // that already exists, and reports the one that holds it.
    let (status, duplicate) = emulator
        .call(
            "CreateReplicationConfig",
            &request(
                "held-subnet-group",
                &source_arn,
                &target_arn,
                json!({ "MaxCapacityUnits": 16 }),
            ),
        )
        .await;
    assert_eq!(
        (
            status,
            error_code(&duplicate).contains("ResourceAlreadyExistsFault"),
            text(&duplicate, "/resourceArn"),
        ),
        (400, true, first_arn.clone()),
        "case {case:?}: expected the taken identifier to be refused, naming the \
         configuration that holds it, got {status} {duplicate}"
    );

    // Only the one configuration was ever created.
    assert_eq!(
        config_identifiers(&emulator, case).await,
        vec!["held-subnet-group".to_string()],
        "case {case:?}: expected only the accepted create to have persisted a \
         configuration"
    );

    // A filter name no replication-configuration report publishes selects nothing DMS can
    // narrow by, so the report is refused rather than answered with what it excludes.
    let (status, unrecognized) = emulator
        .call(
            "DescribeReplicationConfigs",
            &json!({ "Filters": [{ "Name": "replication-task-id", "Values": ["anything"] }] }),
        )
        .await;
    assert_eq!(
        (
            status,
            error_code(&unrecognized).contains(INVALID_PARAMETER_VALUE),
            text(&unrecognized, "/message"),
        ),
        (
            400,
            true,
            "Unrecognized filter name: replication-task-id".to_string(),
        ),
        "case {case:?}: expected an unrecognized filter name to be refused, got {status} \
         {unrecognized}"
    );
}

/// Rule 4: an endpoint a configuration names is held at both ends while the configuration
/// is in the account, and goes once the configuration has left it.
#[tokio::test]
async fn an_endpoint_a_replication_config_names_is_not_deleted_until_the_config_is_gone() {
    let case = "an endpoint a replication config names";
    let emulator = Emulator::new();
    let (source_arn, target_arn) = endpoint_pair(&emulator, "held").await;

    let created = emulator
        .ok(
            case,
            "CreateReplicationConfig",
            &json!({
                "ReplicationConfigIdentifier": "endpoint-holder",
                "SourceEndpointArn": source_arn,
                "TargetEndpointArn": target_arn,
                "ReplicationType": "full-load",
                "TableMappings": table_mappings(),
                "ComputeConfig": { "MaxCapacityUnits": 8 },
            }),
        )
        .await;
    let config = created
        .pointer("/ReplicationConfig")
        .cloned()
        .unwrap_or(Value::Null);
    let config_arn = text(&config, "/ReplicationConfigArn");

    // BOTH ends are refused, which is what makes this a rule about the association rather
    // than about one member of the configuration. The WORDING of that refusal is asserted
    // by `crate::endpoint_hold_refusal_message`.
    for (end, arn) in [("source", &source_arn), ("target", &target_arn)] {
        let (status, refused) = emulator
            .call("DeleteEndpoint", &json!({ "EndpointArn": arn }))
            .await;
        let message = text(&refused, "/message");
        assert_eq!(
            (
                status,
                error_code(&refused).contains("InvalidResourceStateFault"),
                message.contains(arn.as_str()),
            ),
            (400, true, true),
            "case {case:?}: expected the {end} endpoint of a configuration to be refused, \
             naming the endpoint the configuration holds, got {status} {refused}"
        );
        let still_there = emulator
            .ok(
                case,
                "DescribeEndpoints",
                &json!({ "Filters": [{ "Name": "endpoint-arn", "Values": [arn] }] }),
            )
            .await;
        assert_eq!(
            text(&still_there, "/Endpoints/0/Status"),
            "active",
            "case {case:?}: expected the refused delete to leave the {end} endpoint as it \
             was, got {still_there}"
        );
    }

    // The configuration leaves the account, echoed exactly as it was created.
    let deleted = emulator
        .ok(
            case,
            "DeleteReplicationConfig",
            &json!({ "ReplicationConfigArn": config_arn }),
        )
        .await;
    assert_eq!(
        deleted.pointer("/ReplicationConfig"),
        Some(&config),
        "case {case:?}: expected the delete to echo the configuration that was deleted, \
         got {deleted}"
    );
    assert_eq!(
        config_identifiers(&emulator, case).await,
        Vec::<String>::new(),
        "case {case:?}: expected the deleted configuration to have left the account"
    );

    // With the configuration gone, both endpoints go.
    for (end, arn) in [("source", &source_arn), ("target", &target_arn)] {
        let gone = emulator
            .ok(case, "DeleteEndpoint", &json!({ "EndpointArn": arn }))
            .await;
        assert_eq!(
            text(&gone, "/Endpoint/Status"),
            "deleting",
            "case {case:?}: expected the {end} endpoint to be deletable once the \
             configuration had gone, got {gone}"
        );
    }

    // And a second delete of the configuration finds nothing, worded as DMS words an ARN
    // that names no configuration.
    let (status, absent) = emulator
        .call(
            "DeleteReplicationConfig",
            &json!({ "ReplicationConfigArn": config_arn }),
        )
        .await;
    assert_eq!(
        (
            status,
            error_code(&absent).contains("ResourceNotFoundFault"),
            text(&absent, "/message"),
        ),
        (
            400,
            true,
            format!("Replication Config with ARN '{config_arn}' does not exist"),
        ),
        "case {case:?}: expected the second delete to report the configuration as absent, \
         got {status} {absent}"
    );
}
