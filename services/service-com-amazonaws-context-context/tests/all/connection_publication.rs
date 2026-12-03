// SPDX-License-Identifier: CC0-1.0

//! What `CreateConnection` stores for each kind of data source, and what
//! `GetConnection` reports back.
//!
//! The rules, each from the member's own doc:
//!
//! * `publish` "Specifies whether to configure catalog synchronization and wait for
//!   it to be provisioned during this call. If you omit it, the default is true …
//!   Ignored for GLUE_DATA_CATALOG and BEDROCK_KNOWLEDGE_BASE connections, which
//!   have no sync job", and `false` on a third-party source returns the connection
//!   "as CREATING with subStatus GLUE_CONNECTION_VALIDATED";
//! * `syncSchedule` is "Present for DATABRICKS and SNOWFLAKE connections (DAILY if
//!   you didn't specify one). Absent for GLUE_DATA_CATALOG and
//!   BEDROCK_KNOWLEDGE_BASE connections, which are event-driven", and sending one
//!   for an event-driven type "fails with ValidationException";
//! * catalog synchronization does not support the WEEKLY or MONTHLY frequency, nor a
//!   cron expression: "publishing the connection with this value returns
//!   ValidationException".
//!
//! The rows span every value of `ConnectionType` — the whole set the model declares,
//! not the one the issue cited — crossed with the forms `publish` and `syncSchedule`
//! can take.

use crate::context_wire::{expected_connection_arn, Wire, INGESTION_ROLE_ARN};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateConnectionInput, CreateConnectionOutput, DataSourceLocation, DataSourceReference,
    GetConnectionInput, GetConnectionOutput, IngestionConfig, SyncSchedule,
    CREATE_CONNECTION_INPUT_SCHEMA, GET_CONNECTION_INPUT_SCHEMA,
};

/// Every value `ConnectionType` declares, with whether that kind of source re-syncs
/// on a SCHEDULE (the third-party catalogs) or is event-driven.
///
/// Source: `smithy_query(query="shape", shape="ConnectionType")` — the four values
/// GLUE_DATA_CATALOG, BEDROCK_KNOWLEDGE_BASE, DATABRICKS and SNOWFLAKE.
const CONNECTION_TYPES: &[(&str, bool)] = &[
    ("GLUE_DATA_CATALOG", false),
    ("BEDROCK_KNOWLEDGE_BASE", false),
    ("DATABRICKS", true),
    ("SNOWFLAKE", true),
];

#[tokio::test]
async fn a_published_connection_is_stored_active_and_read_back() {
    let wire = Wire::new();
    for (connection_type, scheduled) in CONNECTION_TYPES {
        let case = format!("{connection_type}, publish omitted");
        let created: CreateConnectionOutput = wire
            .served(
                &case,
                "CreateConnection",
                CREATE_CONNECTION_INPUT_SCHEMA,
                &connection_input(connection_type),
                201,
            )
            .await;

        assert_eq!(
            (
                created.arn.clone(),
                created.status.clone(),
                created.sub_status.clone(),
                created.failure.is_some(),
            ),
            (
                expected_connection_arn(&created.id),
                "ACTIVE".to_string(),
                None,
                false
            ),
            "case {case:?}: publishing provisions synchronization during the call, so the \
             connection is stored ready with no milestone and no failure"
        );

        // `syncSchedule` is present only for the scheduled kinds, and defaults to
        // DAILY there.
        let reported = created
            .sync_schedule
            .as_ref()
            .map(|schedule| match schedule {
                SyncSchedule::Frequency(frequency) => frequency.clone(),
                SyncSchedule::cronExpression(expression) => expression.clone(),
            });
        assert_eq!(
            reported,
            scheduled.then(|| "DAILY".to_string()),
            "case {case:?}: expected the documented default schedule, got {:?}",
            created.sync_schedule
        );

        // The stored record is what the reader reports.
        let read: GetConnectionOutput = wire
            .served(
                &case,
                "GetConnection",
                GET_CONNECTION_INPUT_SCHEMA,
                &GetConnectionInput {
                    connection_id: created.id.clone(),
                },
                200,
            )
            .await;
        assert_eq!(
            (
                read.id,
                read.arn,
                read.name,
                read.status,
                read.data_source.r#type,
                read.ingestion_config.map(|config| config.role_arn),
            ),
            (
                created.id.clone(),
                created.arn.clone(),
                created.name.clone(),
                created.status.clone(),
                (*connection_type).to_string(),
                Some(INGESTION_ROLE_ARN.to_string()),
            ),
            "case {case:?}: GetConnection must report the record CreateConnection stored"
        );
    }
}

#[tokio::test]
async fn a_sync_schedule_is_refused_for_an_event_driven_source() {
    let wire = Wire::new();
    for (connection_type, scheduled) in CONNECTION_TYPES {
        if *scheduled {
            continue;
        }
        let case = format!("{connection_type} with a syncSchedule");
        let (status, code, message) = wire
            .refused(
                &case,
                "CreateConnection",
                CREATE_CONNECTION_INPUT_SCHEMA,
                &CreateConnectionInput {
                    sync_schedule: Some(SyncSchedule::Frequency("DAILY".to_string())),
                    ..connection_input(connection_type)
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                400,
                "ValidationException".to_string(),
                format!(
                    "A {connection_type} connection is event-driven and does not take a sync \
                     schedule."
                )
            ),
            "case {case:?}: an event-driven source takes no schedule"
        );
    }
}

#[tokio::test]
async fn publishing_refuses_a_schedule_catalog_synchronization_cannot_run() {
    // The rows span every `SyncFrequency` the model declares plus the cron member,
    // with the two the doc marks "Not supported" and the cron expression expected to
    // be refused ONLY while the connection is being published.
    //
    // Source: `smithy_query(query="shape", shape="SyncFrequency,SyncSchedule")`.
    let rows: &[(&str, SyncSchedule, Option<&str>)] = &[
        (
            "HOURLY",
            SyncSchedule::Frequency("HOURLY".to_string()),
            None,
        ),
        ("DAILY", SyncSchedule::Frequency("DAILY".to_string()), None),
        (
            "WEEKLY",
            SyncSchedule::Frequency("WEEKLY".to_string()),
            Some(
                "Catalog synchronization does not support the WEEKLY sync frequency. Specify one \
                 of HOURLY, DAILY.",
            ),
        ),
        (
            "MONTHLY",
            SyncSchedule::Frequency("MONTHLY".to_string()),
            Some(
                "Catalog synchronization does not support the MONTHLY sync frequency. Specify \
                 one of HOURLY, DAILY.",
            ),
        ),
        (
            "a cron expression",
            SyncSchedule::cronExpression("cron(0 12 * * ? *)".to_string()),
            Some(
                "Catalog synchronization does not support cron schedules. Use \
                 syncSchedule.frequency instead.",
            ),
        ),
    ];

    let wire = Wire::new();
    for (case, schedule, refusal) in rows {
        let publishing = CreateConnectionInput {
            sync_schedule: Some(schedule.clone()),
            ..connection_input("SNOWFLAKE")
        };
        match refusal {
            None => {
                let created: CreateConnectionOutput = wire
                    .served(
                        case,
                        "CreateConnection",
                        CREATE_CONNECTION_INPUT_SCHEMA,
                        &publishing,
                        201,
                    )
                    .await;
                assert_eq!(
                    created.status, "ACTIVE",
                    "case {case:?}: a supported frequency publishes, got {created:?}"
                );
            }
            Some(expected) => {
                let (status, code, message) = wire
                    .refused(
                        case,
                        "CreateConnection",
                        CREATE_CONNECTION_INPUT_SCHEMA,
                        &publishing,
                    )
                    .await;
                assert_eq!(
                    (status, code, message.as_str()),
                    (400, "ValidationException".to_string(), *expected),
                    "case {case:?}: publishing must refuse a schedule it cannot run"
                );

                // The same value is SAVED on a connection created unpublished: "You
                // can save this value on a connection created with publish set to
                // false."
                let saved: CreateConnectionOutput = wire
                    .served(
                        case,
                        "CreateConnection",
                        CREATE_CONNECTION_INPUT_SCHEMA,
                        &CreateConnectionInput {
                            publish: Some(false),
                            ..publishing.clone()
                        },
                        201,
                    )
                    .await;
                assert_eq!(
                    (saved.status.clone(), saved.sub_status.clone()),
                    (
                        "CREATING".to_string(),
                        Some("GLUE_CONNECTION_VALIDATED".to_string())
                    ),
                    "case {case:?}: an unpublished connection waits at the validated milestone, \
                     got {saved:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_unknown_acknowledgement_is_refused() {
    // `acknowledgements`' doc: "Specify CUSTOMER_MANAGED_KEY when the knowledge base
    // is encrypted with an AWS KMS customer managed key … An unknown or repeated
    // value also fails with ValidationException."
    let wire = Wire::new();
    let rows: &[(&str, &str)] = &[
        ("an unmodelled condition", "SOMETHING_ELSE"),
        ("a near miss", "CUSTOMER_MANAGED_KEYS"),
    ];
    for (case, value) in rows {
        let (status, code, message) = wire
            .refused(
                case,
                "CreateConnection",
                CREATE_CONNECTION_INPUT_SCHEMA,
                &CreateConnectionInput {
                    acknowledgements: Some(vec![(*value).to_string()]),
                    ..connection_input("BEDROCK_KNOWLEDGE_BASE")
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                400,
                "ValidationException".to_string(),
                format!(
                    "{value} is not a condition this operation accepts. Specify one of \
                     CUSTOMER_MANAGED_KEY."
                )
            ),
            "case {case:?}: only the documented condition is accepted"
        );
    }

    // The documented value is accepted.
    let case = "the documented condition";
    let created: CreateConnectionOutput = wire
        .served(
            case,
            "CreateConnection",
            CREATE_CONNECTION_INPUT_SCHEMA,
            &CreateConnectionInput {
                acknowledgements: Some(vec!["CUSTOMER_MANAGED_KEY".to_string()]),
                ..connection_input("BEDROCK_KNOWLEDGE_BASE")
            },
            201,
        )
        .await;
    assert_eq!(
        created.status, "ACTIVE",
        "case {case:?}: the documented condition is accepted, got {created:?}"
    );
}

#[tokio::test]
async fn a_read_of_a_connection_this_account_does_not_hold_is_not_found() {
    let absent = "conn-00000000000000000000000000000000";
    let rows: &[(&str, String)] = &[
        ("bare id", absent.to_string()),
        ("full ARN", expected_connection_arn(absent)),
    ];
    let wire = Wire::new();
    for (case, identifier) in rows {
        let (status, code, message) = wire
            .refused(
                case,
                "GetConnection",
                GET_CONNECTION_INPUT_SCHEMA,
                &GetConnectionInput {
                    connection_id: identifier.clone(),
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                404,
                "ResourceNotFoundException".to_string(),
                format!("Connection {identifier} not found.")
            ),
            "case {case:?}: GetConnection must answer the modelled 404 naming the identifier the \
             caller sent"
        );
    }
}

/// A `CreateConnection` request for `connection_type`, carrying only the members the
/// model requires.
fn connection_input(connection_type: &str) -> CreateConnectionInput {
    CreateConnectionInput {
        name: format!("src-{}", connection_type.to_lowercase().replace('_', "-")),
        data_source: DataSourceReference {
            r#type: connection_type.to_string(),
            location: DataSourceLocation {
                arn: format!(
                    "arn:aws:glue:us-west-2:000000000000:connection/{}",
                    connection_type.to_lowercase()
                ),
            },
        },
        ingestion_config: IngestionConfig {
            role_arn: INGESTION_ROLE_ARN.to_string(),
        },
        ..Default::default()
    }
}
