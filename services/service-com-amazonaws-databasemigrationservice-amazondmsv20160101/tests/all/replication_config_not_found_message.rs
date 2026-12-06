// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the `ResourceNotFoundFault` refusal `DeleteReplicationConfig` answers a
//! replication-configuration ARN that is written as one but names no configuration of the
//! account with.
//!
//! The rule under test: DMS words a not-found refusal per RESOURCE CLASS, so the sentence
//! for a serverless replication configuration is the configuration's own — its fixed text
//! with the ARN the request carried, single-quoted and reproduced exactly as carried, as
//! the only variable part — rather than the sentence another resource class of the same
//! service is refused with.
//!
//! The rows span what the rule generalises over: the form of the ARN's resource id (length,
//! case, digits, hyphens), the Region segment of the ARN (the signed Region and another
//! one), and whether the ARN never named a configuration at all or named one that has since
//! left the account. None of that changes the fixed text, and each row's own ARN is the only
//! thing that changes the sentence.
//!
//! Two contrasts keep the rule from being read as a service-wide template: an unknown
//! replication-TASK ARN still carries the task class's own sentence, and a value that is not
//! written as a DMS ARN at all is still refused as the parameter it is, before the store is
//! looked in.
//!
//! Every case drives the real wire path through the router, so what is asserted is what a
//! client sees, body and HTTP status included.

use serde_json::json;
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::dms_arn;

use crate::migration_task_slice::{error_code, table_mappings, text, Emulator, REGION};

/// The error code DMS answers an ARN that names no resource of the account with, which the
/// model declares for `DeleteReplicationConfig`.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundFault";

/// The error code a value that is not written as an ARN at all is refused with. It is not
/// among the operation's modelled errors, so the recorded responses are its only authority.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The ARN resource type of a serverless replication configuration, as
/// `CreateReplicationConfig` mints it.
const REPLICATION_CONFIG_RESOURCE_TYPE: &str = "replication-config";

/// The ARN resource type of a replication task, the contrast class.
const REPLICATION_TASK_RESOURCE_TYPE: &str = "task";

/// The sentence DMS serves for a replication-configuration ARN that names no configuration.
///
/// The FIXED text is the service's, reproduced here as the requirement; the only VARIABLE
/// part is the ARN the request carried, single-quoted.
fn expected_message(replication_config_arn: &str) -> String {
    format!("Replication Config with ARN '{replication_config_arn}' does not exist")
}

/// The sentence DMS serves for a replication-TASK ARN that names no task — a different
/// resource class, worded differently, which is what makes the rule per-class.
fn task_not_found_message(replication_task_arn: &str) -> String {
    format!("Replication Task ARN:{replication_task_arn} does not exist")
}

/// Delete the configuration `arn` names and return the status, the error code and the
/// message of the refusal.
async fn refused_delete(emulator: &Emulator, arn: &str) -> (u16, String, String) {
    let (status, response) = emulator
        .call(
            "DeleteReplicationConfig",
            &json!({ "ReplicationConfigArn": arn }),
        )
        .await;
    (
        status,
        error_code(&response),
        text(&response, "/message"),
    )
}

#[tokio::test]
async fn an_unknown_replication_config_arn_is_refused_with_the_message_dms_serves() {
    let emulator = Emulator::new();

    // The resource-id forms span what the sentence must not vary with: the 40-character
    // upper-case id a DMS-minted ARN carries, a lower-case hyphenated one, an all-digit
    // one, and a single character. The Region segment varies too — the ARN is read as an
    // ARN of this service, not as one of the signed Region.
    let rows: Vec<(&str, String)> = vec![
        (
            "a 40-character upper-case resource id",
            dms_arn(
                REGION,
                REPLICATION_CONFIG_RESOURCE_TYPE,
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ABCD",
            ),
        ),
        (
            "a lower-case hyphenated resource id",
            dms_arn(
                REGION,
                REPLICATION_CONFIG_RESOURCE_TYPE,
                "never-created-configuration",
            ),
        ),
        (
            "an all-digit resource id",
            dms_arn(REGION, REPLICATION_CONFIG_RESOURCE_TYPE, "1234567890"),
        ),
        (
            "a single-character resource id",
            dms_arn(REGION, REPLICATION_CONFIG_RESOURCE_TYPE, "A"),
        ),
        (
            "an ARN of another Region",
            dms_arn(
                "eu-west-1",
                REPLICATION_CONFIG_RESOURCE_TYPE,
                "CONFIGURATIONOFANOTHERREGION000000000000",
            ),
        ),
    ];

    for (case, arn) in &rows {
        let (status, code, message) = refused_delete(&emulator, arn).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, RESOURCE_NOT_FOUND, expected_message(arn).as_str()),
            "case {case:?}: expected the delete of {arn:?} to be refused with the message \
             DMS serves for a configuration that does not exist, got {status} {code} \
             {message:?}"
        );
    }
}

#[tokio::test]
async fn a_configuration_that_has_left_the_account_is_refused_with_its_own_arn() {
    let case = "a configuration deleted twice";
    let emulator = Emulator::new();
    let source_arn = emulator.endpoint("gone-source", "source", "postgres").await;
    let target_arn = emulator.endpoint("gone-target", "target", "postgres").await;

    let created = emulator
        .ok(
            case,
            "CreateReplicationConfig",
            &json!({
                "ReplicationConfigIdentifier": "gone-configuration",
                "SourceEndpointArn": source_arn,
                "TargetEndpointArn": target_arn,
                "ReplicationType": "full-load",
                "TableMappings": table_mappings(),
                "ComputeConfig": { "MaxCapacityUnits": 2 },
            }),
        )
        .await;
    let config_arn = text(&created, "/ReplicationConfig/ReplicationConfigArn");

    // The first delete goes through, so the second one reaches the store miss with an ARN
    // the account really minted: the variable part is the request's ARN, whether or not it
    // ever named a configuration.
    emulator
        .ok(
            case,
            "DeleteReplicationConfig",
            &json!({ "ReplicationConfigArn": config_arn }),
        )
        .await;
    let read_back = emulator
        .ok(case, "DescribeReplicationConfigs", &json!({}))
        .await;
    let still_held: Vec<String> = read_back
        .pointer("/ReplicationConfigs")
        .and_then(|configs| configs.as_array())
        .map(|configs| {
            configs
                .iter()
                .map(|config| text(config, "/ReplicationConfigArn"))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !still_held.contains(&config_arn),
        "case {case:?}: expected the deleted configuration to have left the account, got \
         {still_held:?}"
    );

    let (status, code, message) = refused_delete(&emulator, &config_arn).await;
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (
            400,
            RESOURCE_NOT_FOUND,
            expected_message(&config_arn).as_str()
        ),
        "case {case:?}: expected the second delete of {config_arn:?} to be refused with \
         the message DMS serves for a configuration that does not exist, got {status} \
         {code} {message:?}"
    );
}

#[tokio::test]
async fn another_resource_class_keeps_its_own_not_found_sentence() {
    let case = "an unknown replication-task ARN";
    let emulator = Emulator::new();
    let task_arn = dms_arn(
        REGION,
        REPLICATION_TASK_RESOURCE_TYPE,
        "NEVERCREATEDTASK000000000000000000000000",
    );

    let (status, response) = emulator
        .call(
            "DeleteReplicationTask",
            &json!({ "ReplicationTaskArn": task_arn }),
        )
        .await;
    let message = text(&response, "/message");
    assert_eq!(
        (status, error_code(&response).as_str(), message.as_str()),
        (
            400,
            RESOURCE_NOT_FOUND,
            task_not_found_message(&task_arn).as_str()
        ),
        "case {case:?}: expected the task class to keep its own not-found sentence, got \
         {status} {response}"
    );
    assert_ne!(
        message,
        expected_message(&task_arn),
        "case {case:?}: expected the configuration sentence not to be served for a task"
    );
}

#[tokio::test]
async fn a_value_that_is_not_an_arn_is_still_refused_before_the_store_is_looked_in() {
    let emulator = Emulator::new();

    // Each of these could not name a configuration of this service at all, so none of them
    // reaches the not-found sentence: the member's own parameter-value refusal comes first.
    let rows = [
        ("an empty value", ""),
        ("a bare identifier", "gone-configuration"),
        (
            "an ARN of another service",
            "arn:aws:rds:us-east-1:000000000000:db:not-a-configuration",
        ),
        ("a value that only starts like an ARN", "arn:aws:dms"),
    ];

    for (case, value) in rows {
        let (status, code, message) = refused_delete(&emulator, value).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (
                400,
                INVALID_PARAMETER_VALUE,
                format!("Invalid value {value} for ReplicationConfigArn").as_str()
            ),
            "case {case:?}: expected {value:?} to be refused as the parameter it is, got \
             {status} {code} {message:?}"
        );
    }
}
