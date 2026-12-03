// SPDX-License-Identifier: CC0-1.0

//! How an agent context's `connectionMappings` are resolved against the connections
//! this account really holds.
//!
//! The rule, from `connectionMappings`' own doc: "CreateAgentContext requires at
//! least one: an empty list returns ValidationException … Each referenced connection
//! must exist, be owned by your account, and be ACTIVE." So a mapping naming no
//! stored connection is the modelled 404, a mapping naming one that has not reached
//! ACTIVE is the modelled 409, and neither writes an agent context.
//!
//! The rows differ along the identifier form the mapping uses (bare id, full ARN),
//! along the position of the offending entry in the list (only, first, last), and
//! along the operation that resolves it (`CreateAgentContext`,
//! `UpdateAgentContext`).

use crate::context_wire::{expected_connection_arn, mapping, Wire};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, CreateConnectionInput, SyncSchedule,
    UpdateAgentContextInput, CREATE_AGENT_CONTEXT_INPUT_SCHEMA, CREATE_CONNECTION_INPUT_SCHEMA,
    UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
};

/// A `ConnectionId` satisfying the member's pattern that names nothing.
const ABSENT_CONNECTION: &str = "conn-00000000000000000000000000000000";

#[tokio::test]
async fn an_empty_connection_mapping_list_is_refused() {
    let wire = Wire::new();
    let case = "an empty connectionMappings";
    let (status, code, message) = wire
        .refused(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput::default(),
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            400,
            "ValidationException".to_string(),
            "CreateAgentContext requires at least one connection mapping.".to_string()
        ),
        "case {case:?}: the member's own @length(0..20) admits an empty list, so this operation \
         is where it is refused"
    );

    // And nothing was written: the listing is still empty.
    let page = wire.list_agent_contexts(case, None, None).await;
    assert!(
        page.items.is_empty(),
        "case {case:?}: a refused create must store nothing, got {:?}",
        page.items
    );
}

#[tokio::test]
async fn a_mapping_naming_no_stored_connection_is_not_found() {
    let wire = Wire::new();
    let held = wire.create_connection("a held connection", "my-source").await;

    // The rows put the unknown entry in each position a list can have one, with each
    // identifier form the member accepts.
    let rows: &[(&str, &str, Vec<String>)] = &[
        (
            "the only entry, by id",
            ABSENT_CONNECTION,
            vec![ABSENT_CONNECTION.to_string()],
        ),
        (
            "the only entry, by ARN",
            &expected_connection_arn(ABSENT_CONNECTION),
            vec![expected_connection_arn(ABSENT_CONNECTION)],
        ),
        (
            "the last of two entries",
            ABSENT_CONNECTION,
            vec![held.id.clone(), ABSENT_CONNECTION.to_string()],
        ),
        (
            "the first of two entries",
            ABSENT_CONNECTION,
            vec![ABSENT_CONNECTION.to_string(), held.id.clone()],
        ),
    ];

    for (case, offending, ids) in rows {
        let mappings = ids.iter().map(|id| mapping(id)).collect::<Vec<_>>();
        let (status, code, message) = wire
            .refused(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    connection_mappings: mappings,
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                404,
                "ResourceNotFoundException".to_string(),
                format!("Connection {offending} not found.")
            ),
            "case {case:?}: an unknown connection must be the modelled 404 naming it"
        );
    }

    // The same rule governs the update that replaces the stored set.
    let created: CreateAgentContextOutput = wire
        .served(
            "a stored agent context",
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&held.id)],
                ..Default::default()
            },
            201,
        )
        .await;
    let case = "an update naming an unknown connection";
    let (status, code, message) = wire
        .refused(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                connection_mappings: Some(vec![mapping(ABSENT_CONNECTION)]),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            404,
            "ResourceNotFoundException".to_string(),
            format!("Connection {ABSENT_CONNECTION} not found.")
        ),
        "case {case:?}: an update resolves a newly mapped connection the same way a create does"
    );
    // And the stored set is untouched.
    let read = wire.get_agent_context(case, &created.id).await;
    assert_eq!(
        read.connection_mappings
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.connection_id.clone())
            .collect::<Vec<_>>(),
        vec![held.id.clone()],
        "case {case:?}: a refused update must leave the stored mappings alone"
    );

    // The resource the request ADDRESSES is resolved first: an update that names both
    // an unknown agent context and an unknown connection reports the AGENT CONTEXT.
    let case = "an update naming an unknown agent context and an unknown connection";
    let absent_context = "ac-00000000000000000000000000000000";
    let (status, code, message) = wire
        .refused(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: absent_context.to_string(),
                connection_mappings: Some(vec![mapping(ABSENT_CONNECTION)]),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            404,
            "ResourceNotFoundException".to_string(),
            format!("Agent context {absent_context} not found.")
        ),
        "case {case:?}: the addressed resource is resolved before the body it carries"
    );
}

#[tokio::test]
async fn an_arn_that_names_another_account_or_shape_resolves_no_connection() {
    // `ConnectionIdentifier` accepts "its ID (which starts with `conn-`) or its full
    // ARN", and AWS "resolves an ID to an ARN in your account and the current
    // Region". The member's own `@pattern` already admits only an ARN of THIS
    // service's vendor naming a `connection/`, so the forms it excludes are refused
    // at the boundary; what the handler decides is the one field the pattern leaves
    // open — the account — and an ARN of another account names no connection this
    // account holds.
    let wire = Wire::new();
    let held = wire.create_connection("a held connection", "my-source").await;
    let rows: &[(&str, String, u16, &str)] = &[
        (
            "another account",
            format!(
                "arn:aws:context:us-west-2:123456789012:connection/{}",
                held.id
            ),
            404,
            "ResourceNotFoundException",
        ),
        (
            "another vendor",
            format!("arn:aws:s3:us-west-2:000000000000:connection/{}", held.id),
            400,
            "ValidationException",
        ),
        (
            "another resource type",
            format!(
                "arn:aws:context:us-west-2:000000000000:agent-context/{}",
                held.id
            ),
            400,
            "ValidationException",
        ),
    ];

    for (case, identifier, expected_status, expected_code) in rows {
        let (status, code, message) = wire
            .refused(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    connection_mappings: vec![mapping(identifier)],
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            (status, code.as_str()),
            (*expected_status, *expected_code),
            "case {case:?}: an ARN that is not this account's connection must be refused, got \
             {status} {code} {message:?}"
        );
        if *expected_status == 404 {
            assert_eq!(
                message,
                format!("Connection {identifier} not found."),
                "case {case:?}: the miss names the identifier the caller sent"
            );
        }
    }

    // The account's OWN ARN form for the same connection does resolve it.
    let case = "this account's own connection ARN";
    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&expected_connection_arn(&held.id))],
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        created
            .connection_mappings
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.connection_id.clone())
            .collect::<Vec<_>>(),
        vec![expected_connection_arn(&held.id)],
        "case {case:?}: the stored mapping keeps the identifier the caller sent"
    );
}

#[tokio::test]
async fn a_mapping_naming_a_connection_that_is_not_active_is_a_conflict() {
    let wire = Wire::new();
    // `publish`'s doc: for a DATABRICKS or SNOWFLAKE connection, `false` "validates
    // only the AWS Glue connection. The connection is returned as CREATING with
    // subStatus GLUE_CONNECTION_VALIDATED", so this is the one way to hold a
    // connection that has not reached ACTIVE.
    let rows: &[(&str, &str)] = &[
        ("a DATABRICKS source", "DATABRICKS"),
        ("a SNOWFLAKE source", "SNOWFLAKE"),
    ];

    for (case, connection_type) in rows {
        let unpublished = wire
            .served::<_, context::ops::types::CreateConnectionOutput>(
                case,
                "CreateConnection",
                CREATE_CONNECTION_INPUT_SCHEMA,
                &CreateConnectionInput {
                    publish: Some(false),
                    sync_schedule: Some(SyncSchedule::Frequency("HOURLY".to_string())),
                    ..third_party_connection_input(connection_type)
                },
                201,
            )
            .await;
        assert_eq!(
            (unpublished.status.clone(), unpublished.sub_status.clone()),
            (
                "CREATING".to_string(),
                Some("GLUE_CONNECTION_VALIDATED".to_string())
            ),
            "case {case:?}: an unpublished third-party connection waits at the validated \
             milestone, got {unpublished:?}"
        );

        let (status, code, message) = wire
            .refused(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    connection_mappings: vec![mapping(&unpublished.id)],
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                409,
                "ConflictException".to_string(),
                format!(
                    "Connection {} is CREATING. A connection must be ACTIVE before an agent \
                     context can map it.",
                    unpublished.id
                )
            ),
            "case {case:?}: a connection that has not reached ACTIVE must be the modelled 409"
        );
    }
}

/// A `CreateConnection` request for a third-party catalog, which is the connection
/// kind `publish` applies to.
fn third_party_connection_input(connection_type: &str) -> CreateConnectionInput {
    CreateConnectionInput {
        name: format!("my-{}", connection_type.to_lowercase()),
        data_source: context::ops::types::DataSourceReference {
            r#type: connection_type.to_string(),
            location: context::ops::types::DataSourceLocation {
                arn: format!(
                    "arn:aws:glue:us-west-2:000000000000:connection/{}",
                    connection_type.to_lowercase()
                ),
            },
        },
        ingestion_config: context::ops::types::IngestionConfig {
            role_arn: crate::context_wire::INGESTION_ROLE_ARN.to_string(),
        },
        ..Default::default()
    }
}
