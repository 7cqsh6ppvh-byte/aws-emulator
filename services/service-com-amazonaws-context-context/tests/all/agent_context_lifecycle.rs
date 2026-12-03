// SPDX-License-Identifier: CC0-1.0

//! The connection -> agent-context lifecycle, end to end over the rpcv2Cbor wire.
//!
//! The rule: every member an operation of this lifecycle reports is computed from
//! the PERSISTED record, so a create is observable through a later read, an update
//! is observable through the read that follows it, and a delete makes the record
//! unreadable. Nothing is echoed straight back out of the request, and nothing is
//! canned.
//!
//! The rows below differ along what the model lets a request vary — whether a name
//! is supplied, whether a description is, how many connections a mapping list
//! spans, and which identifier form (bare id or full ARN) addresses the resource —
//! rather than restating one request.

use crate::context_wire::{
    expected_agent_context_arn, expected_connection_arn, mapping, seconds, Wire,
};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, DeleteAgentContextInput,
    DeleteAgentContextOutput, GetAgentContextInput, GetConnectionInput, GetConnectionOutput,
    UpdateAgentContextInput, UpdateAgentContextOutput, CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
    DELETE_AGENT_CONTEXT_INPUT_SCHEMA, GET_AGENT_CONTEXT_INPUT_SCHEMA,
    GET_CONNECTION_INPUT_SCHEMA, UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
};

/// `AgentContextStatus`'s value for an agent context that is still being created,
/// which `CreateAgentContext` answers with ("Creation is asynchronous").
const CREATING: &str = "CREATING";

/// `ConnectionStatus`'s value for a connection that is ready to use.
const ACTIVE: &str = "ACTIVE";

/// `EncryptionMode`'s value for data encrypted with an AWS owned key, which is what
/// an API taking no encryption settings produces.
const AWS_OWNED: &str = "AWS_OWNED";

/// `EntityResolutionStatus`/`WorkforceSignInStatus`'s "on" and "off" values.
const ENABLED: &str = "ENABLED";
const DISABLED: &str = "DISABLED";

/// The `ConnectionType` of the connection the harness creates.
const GLUE_DATA_CATALOG: &str = "GLUE_DATA_CATALOG";

/// The name an agent context created without one carries, per `name`'s doc: "If you
/// omit it, the name is default."
const DEFAULT_NAME: &str = "default";

#[tokio::test]
async fn the_lifecycle_round_trips_through_stored_state() {
    let wire = Wire::new();
    let case = "one connection, one mapping";
    let connection = wire.create_connection(case, "my-source").await;

    assert!(
        connection.id.starts_with("conn-"),
        "case {case:?}: a connectionId starts with conn-, got {:?}",
        connection.id
    );
    assert_eq!(
        (
            connection.arn.clone(),
            connection.status.clone(),
            seconds(connection.created_at)
        ),
        (
            expected_connection_arn(&connection.id),
            ACTIVE.to_string(),
            seconds(connection.updated_at)
        ),
        "case {case:?}: expected the stored ARN, ACTIVE and createdAt == updatedAt, got \
         {connection:?}"
    );

    // The connection is readable back through its own reader, by BOTH identifier
    // forms the member's pattern accepts.
    for (form, identifier) in [
        ("bare id", connection.id.clone()),
        ("full ARN", connection.arn.clone()),
    ] {
        let read: GetConnectionOutput = wire
            .served(
                form,
                "GetConnection",
                GET_CONNECTION_INPUT_SCHEMA,
                &GetConnectionInput {
                    connection_id: identifier,
                },
                200,
            )
            .await;
        assert_eq!(
            (read.id, read.arn, read.name, read.status),
            (
                connection.id.clone(),
                connection.arn.clone(),
                connection.name.clone(),
                connection.status.clone()
            ),
            "case {form:?}: GetConnection must report the record CreateConnection stored"
        );
    }

    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                name: Some("my-context".to_string()),
                description: Some("the first context".to_string()),
                connection_mappings: vec![mapping(&connection.id)],
                ..Default::default()
            },
            201,
        )
        .await;

    assert!(
        created.id.starts_with("ac-"),
        "case {case:?}: an agentContextId starts with ac-, got {:?}",
        created.id
    );
    assert_eq!(
        (
            created.arn.clone(),
            created.name.clone(),
            created.description.clone(),
            created.status.clone(),
            seconds(created.created_at),
            created.encryption_config.encryption_mode.clone(),
            created.encryption_config.key_arn.clone(),
            created.mcp_server_url.clone(),
            created.trusted_identity_sources.is_some(),
        ),
        (
            expected_agent_context_arn(&created.id),
            "my-context".to_string(),
            Some("the first context".to_string()),
            CREATING.to_string(),
            seconds(created.updated_at),
            AWS_OWNED.to_string(),
            None,
            None,
            false,
        ),
        "case {case:?}: expected the stored resource with createdAt == updatedAt, got {created:?}"
    );

    // `ConnectionMapping.type` is read-only: "AWS Context sets it from the
    // referenced connection's data source type", so it comes from the STORED
    // connection and not from the request, which left it absent.
    let mappings = created
        .connection_mappings
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the resource reports its connection mappings"));
    assert_eq!(
        mappings
            .iter()
            .map(|entry| (entry.connection_id.clone(), entry.r#type.clone()))
            .collect::<Vec<_>>(),
        vec![(
            connection.id.clone(),
            Some(GLUE_DATA_CATALOG.to_string())
        )],
        "case {case:?}: the mapping's type must come from the referenced connection"
    );

    // The two configs the model gives a documented default read it back.
    assert_eq!(
        (
            created
                .entity_resolution_config
                .as_ref()
                .and_then(|config| config.status.clone()),
            created
                .workforce_sign_in_config
                .as_ref()
                .and_then(|config| config.status.clone()),
        ),
        (Some(ENABLED.to_string()), Some(DISABLED.to_string())),
        "case {case:?}: entity resolution reads ENABLED and workforce sign-in DISABLED on a \
         resource that set neither, got {created:?}"
    );

    // Both identifier forms address the one stored record, and the read reports what
    // the create stored rather than anything of its own.
    for (form, identifier) in [
        ("bare id", created.id.clone()),
        ("full ARN", created.arn.clone()),
    ] {
        let read = wire.get_agent_context(form, &identifier).await;
        assert_eq!(
            (
                read.id,
                read.arn,
                read.name,
                read.description,
                seconds(read.created_at),
                read.encryption_config.encryption_mode,
            ),
            (
                created.id.clone(),
                created.arn.clone(),
                created.name.clone(),
                created.description.clone(),
                seconds(created.created_at),
                created.encryption_config.encryption_mode.clone(),
            ),
            "case {form:?}: GetAgentContext must report the record CreateAgentContext stored"
        );
    }

    // An update mutates the stored record: the member it names changes, the ones it
    // omits do not, and `updatedAt` moves past `createdAt`.
    let updated: UpdateAgentContextOutput = wire
        .served(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                description: Some("updated".to_string()),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        (updated.description.clone(), updated.name.clone()),
        (Some("updated".to_string()), created.name.clone()),
        "case {case:?}: an update writes the member it names and leaves the rest, got {updated:?}"
    );
    assert!(
        seconds(updated.updated_at) > seconds(created.created_at),
        "case {case:?}: updatedAt must move past createdAt on the first update, got {} and {}",
        seconds(updated.updated_at),
        seconds(created.created_at)
    );

    let read_after_update = wire.get_agent_context(case, &created.id).await;
    assert_eq!(
        (
            read_after_update.description,
            seconds(read_after_update.updated_at)
        ),
        (Some("updated".to_string()), seconds(updated.updated_at)),
        "case {case:?}: the read that follows an update must observe it"
    );

    // The delete removes the record, so the read that follows cannot find it.
    let deleted: DeleteAgentContextOutput = wire
        .served(
            case,
            "DeleteAgentContext",
            DELETE_AGENT_CONTEXT_INPUT_SCHEMA,
            &DeleteAgentContextInput {
                agent_context_id: created.id.clone(),
            },
            204,
        )
        .await;
    let _ = deleted;

    let (status, code, message) = wire
        .refused(
            case,
            "GetAgentContext",
            GET_AGENT_CONTEXT_INPUT_SCHEMA,
            &GetAgentContextInput {
                agent_context_id: created.id.clone(),
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            404,
            "ResourceNotFoundException".to_string(),
            format!("Agent context {} not found.", created.id)
        ),
        "case {case:?}: a read of a deleted agent context must be the modelled 404"
    );
}

#[tokio::test]
async fn an_omitted_name_is_stored_as_default() {
    // `name`'s doc: "Optional. The name of the agent context. If you omit it, the
    // name is default." The rows span the member's three forms: absent, a name at
    // its modelled minimum length (3) and one at its maximum (63).
    let long_name = format!("A{}", "b".repeat(62));
    let rows: &[(&str, Option<&str>, &str)] = &[
        ("absent", None, DEFAULT_NAME),
        ("the shortest name", Some("abc"), "abc"),
        ("the longest name", Some(&long_name), &long_name),
    ];

    let wire = Wire::new();
    let connection = wire.create_connection("shared source", "shared-source").await;

    for (case, requested, expected) in rows {
        let created: CreateAgentContextOutput = wire
            .served(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    name: requested.map(str::to_string),
                    connection_mappings: vec![mapping(&connection.id)],
                    ..Default::default()
                },
                201,
            )
            .await;
        assert_eq!(
            created.name, *expected,
            "case {case:?}: expected the stored name {expected:?}, got {:?}",
            created.name
        );
        // The stored name is what the read reports, not what the create computed.
        let read = wire.get_agent_context(case, &created.id).await;
        assert_eq!(
            read.name, *expected,
            "case {case:?}: expected GetAgentContext to report {expected:?}, got {:?}",
            read.name
        );
    }
}

#[tokio::test]
async fn an_empty_description_is_the_same_as_none() {
    // `description`'s doc on create: "An empty string is the same as none", and on
    // update: "An empty string removes it."
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;

    let created: CreateAgentContextOutput = wire
        .served(
            "empty on create",
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                description: Some(String::new()),
                connection_mappings: vec![mapping(&connection.id)],
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        created.description, None,
        "case \"empty on create\": an empty description is stored as none, got {:?}",
        created.description
    );

    let described: UpdateAgentContextOutput = wire
        .served(
            "a description set by update",
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                description: Some("described".to_string()),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        described.description,
        Some("described".to_string()),
        "case \"a description set by update\": expected the new description, got {described:?}"
    );

    let cleared: UpdateAgentContextOutput = wire
        .served(
            "empty on update",
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                description: Some(String::new()),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        cleared.description, None,
        "case \"empty on update\": an empty description removes the stored one, got {cleared:?}"
    );
    assert_eq!(
        wire.get_agent_context("empty on update", &created.id)
            .await
            .description,
        None,
        "case \"empty on update\": the read that follows must observe the removal"
    );
}

#[tokio::test]
async fn a_read_of_an_agent_context_this_account_does_not_hold_is_not_found() {
    // The rows span both identifier forms `AgentContextIdentifier` accepts, and both
    // operations that read a single agent context by one.
    let wire = Wire::new();
    let absent = "ac-00000000000000000000000000000000";
    let rows: &[(&str, String)] = &[
        ("bare id", absent.to_string()),
        ("full ARN", expected_agent_context_arn(absent)),
    ];

    for (case, identifier) in rows {
        for operation in ["GetAgentContext", "DeleteAgentContext"] {
            let (status, code, message) = match operation {
                "GetAgentContext" => {
                    wire.refused(
                        case,
                        operation,
                        GET_AGENT_CONTEXT_INPUT_SCHEMA,
                        &GetAgentContextInput {
                            agent_context_id: identifier.clone(),
                        },
                    )
                    .await
                }
                _ => {
                    wire.refused(
                        case,
                        operation,
                        DELETE_AGENT_CONTEXT_INPUT_SCHEMA,
                        &DeleteAgentContextInput {
                            agent_context_id: identifier.clone(),
                        },
                    )
                    .await
                }
            };
            assert_eq!(
                (status, code, message),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    format!("Agent context {identifier} not found.")
                ),
                "case {case:?}: {operation} must answer the modelled 404 naming the identifier \
                 the caller sent"
            );
        }
    }
}
