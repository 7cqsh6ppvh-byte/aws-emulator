// SPDX-License-Identifier: CC0-1.0

//! The three optional configs an agent context carries, and the MCP server URL
//! workforce sign-in publishes.
//!
//! The rules, each from the member's own doc:
//!
//! * `WorkforceSignInConfig.status` "Reads ENABLED while a `signInUrl` is stored,
//!   DISABLED otherwise. On Create, a config with a `signInUrl` defaults to ENABLED
//!   … ENABLED requires a `signInUrl`, supplied in the same request or already
//!   stored on the resource", and on Update "DISABLED removes the stored
//!   `signInUrl`";
//! * `McpServerUrl` is "the agent context's MCP endpoint with two query parameters:
//!   `login_hint`, which is the percent-encoded `signInUrl`, and `tenantId`, an
//!   opaque ID that AWS Context assigns to that sign-in URL", and it is "Absent
//!   while workforce sign-in is DISABLED";
//! * `TraceAnalysisConfig.traceAnalysisRole` is "Required to set `status` to
//!   `ENABLED`. You can't set it while `status` is `DISABLED`", and an agent context
//!   that never set the status "reads ENABLED when it has a traceAnalysisRole, and
//!   DISABLED otherwise";
//! * `EntityResolutionConfig.status`: "A resource that has never set it reads
//!   ENABLED."
//!
//! The rows span the forms each config can arrive in — absent, a status alone, a
//! value alone, both together, and the combination the doc refuses.

use crate::context_wire::{mapping, Wire};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, EntityResolutionConfig,
    TraceAnalysisConfig, UpdateAgentContextInput, UpdateAgentContextOutput,
    WorkforceSignInConfig, CREATE_AGENT_CONTEXT_INPUT_SCHEMA, UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
};

/// A sign-in URL satisfying `SignInUrl`'s modelled pattern, carrying characters that
/// percent-encoding has to escape so the `login_hint` can be told from the raw URL.
const SIGN_IN_URL: &str = "https://example.okta.com/app/start?tenant=acme&x=1";

/// A role ARN satisfying `RoleArn`'s modelled pattern.
const TRACE_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/ContextTraceAnalysis";

#[tokio::test]
async fn workforce_sign_in_publishes_an_mcp_server_url_only_while_enabled() {
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;

    // Created WITHOUT the config: sign-in reads DISABLED and no URL is published.
    let case = "no workforce sign-in config";
    let plain: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        (
            plain
                .workforce_sign_in_config
                .as_ref()
                .and_then(|config| config.status.clone()),
            plain.mcp_server_url.clone(),
        ),
        (Some("DISABLED".to_string()), None),
        "case {case:?}: sign-in reads DISABLED and publishes no URL, got {plain:?}"
    );

    // Created WITH a sign-in URL alone: the status defaults to ENABLED and the URL
    // is published, carrying the percent-encoded sign-in URL and an opaque tenant id.
    let case = "a signInUrl alone";
    let enabled: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                workforce_sign_in_config: Some(WorkforceSignInConfig {
                    status: None,
                    sign_in_url: Some(SIGN_IN_URL.to_string()),
                }),
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        enabled
            .workforce_sign_in_config
            .as_ref()
            .and_then(|config| config.status.clone()),
        Some("ENABLED".to_string()),
        "case {case:?}: a config with a signInUrl defaults to ENABLED, got {enabled:?}"
    );
    let published = enabled
        .mcp_server_url
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: an ENABLED agent context publishes an MCP URL"));
    let encoded = ::percent_encoding::utf8_percent_encode(
        SIGN_IN_URL,
        ::percent_encoding::NON_ALPHANUMERIC,
    )
    .to_string();
    assert!(
        published.starts_with(::smithy_server_runtime::UNSERVED_URL_BASE)
            && published.contains(&enabled.id)
            && published.contains(&format!("login_hint={encoded}"))
            && published.contains("tenantId="),
        "case {case:?}: the MCP URL must lead back to this emulator and carry the \
         percent-encoded sign-in URL and a tenant id, got {published:?}"
    );

    // The published URL is STABLE across reads: nothing is re-minted by reading.
    assert_eq!(
        wire.get_agent_context(case, &enabled.id).await.mcp_server_url,
        Some(published.clone()),
        "case {case:?}: two reads of one agent context must publish one URL"
    );

    // Turning sign-in off on update removes the stored URL, so the resource stops
    // publishing one.
    let case = "status DISABLED on update";
    let disabled: UpdateAgentContextOutput = wire
        .served(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: enabled.id.clone(),
                workforce_sign_in_config: Some(WorkforceSignInConfig {
                    status: Some("DISABLED".to_string()),
                    sign_in_url: None,
                }),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        (
            disabled
                .workforce_sign_in_config
                .as_ref()
                .and_then(|config| config.status.clone()),
            disabled
                .workforce_sign_in_config
                .as_ref()
                .and_then(|config| config.sign_in_url.clone()),
            disabled.mcp_server_url.clone(),
        ),
        (Some("DISABLED".to_string()), None, None),
        "case {case:?}: DISABLED clears the stored URL, got {disabled:?}"
    );
}

#[tokio::test]
async fn a_sign_in_config_the_doc_refuses_is_refused() {
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;

    let rows: &[(&str, WorkforceSignInConfig, &str)] = &[
        (
            "ENABLED with no URL",
            WorkforceSignInConfig {
                status: Some("ENABLED".to_string()),
                sign_in_url: None,
            },
            "workforceSignInConfig.status ENABLED requires a signInUrl, in this request or \
             already stored on the agent context.",
        ),
        (
            "DISABLED with a URL",
            WorkforceSignInConfig {
                status: Some("DISABLED".to_string()),
                sign_in_url: Some(SIGN_IN_URL.to_string()),
            },
            "workforceSignInConfig.signInUrl cannot be sent together with status DISABLED.",
        ),
    ];

    for (case, config, expected) in rows {
        let (status, code, message) = wire
            .refused(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    connection_mappings: vec![mapping(&connection.id)],
                    workforce_sign_in_config: Some(config.clone()),
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            (status, code, message.as_str()),
            (400, "ValidationException".to_string(), *expected),
            "case {case:?}: the combination the doc refuses must be the modelled 400"
        );
    }

    // On UPDATE, ENABLED is satisfied by a URL already stored — the same request that
    // a create refuses.
    let case = "ENABLED against a stored URL";
    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                workforce_sign_in_config: Some(WorkforceSignInConfig {
                    status: None,
                    sign_in_url: Some(SIGN_IN_URL.to_string()),
                }),
                ..Default::default()
            },
            201,
        )
        .await;
    let updated: UpdateAgentContextOutput = wire
        .served(
            case,
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: created.id.clone(),
                workforce_sign_in_config: Some(WorkforceSignInConfig {
                    status: Some("ENABLED".to_string()),
                    sign_in_url: None,
                }),
                ..Default::default()
            },
            200,
        )
        .await;
    assert_eq!(
        updated
            .workforce_sign_in_config
            .as_ref()
            .and_then(|config| config.sign_in_url.clone()),
        Some(SIGN_IN_URL.to_string()),
        "case {case:?}: the stored URL satisfies ENABLED and is left in place, got {updated:?}"
    );
}

#[tokio::test]
async fn the_trace_and_entity_resolution_defaults_come_from_the_model() {
    let wire = Wire::new();
    let connection = wire.create_connection("source", "my-source").await;

    // The rows span the forms `traceAnalysisConfig` can arrive in, with the status
    // and role each is stored as.
    let rows: &[(&str, Option<TraceAnalysisConfig>, &str, Option<&str>)] = &[
        ("absent", None, "DISABLED", None),
        (
            "a role alone",
            Some(TraceAnalysisConfig {
                status: None,
                trace_analysis_role: Some(TRACE_ROLE_ARN.to_string()),
                include_context_agent_traces: None,
            }),
            "ENABLED",
            Some(TRACE_ROLE_ARN),
        ),
        (
            "ENABLED with a role",
            Some(TraceAnalysisConfig {
                status: Some("ENABLED".to_string()),
                trace_analysis_role: Some(TRACE_ROLE_ARN.to_string()),
                include_context_agent_traces: Some("DISABLED".to_string()),
            }),
            "ENABLED",
            Some(TRACE_ROLE_ARN),
        ),
        (
            "DISABLED alone",
            Some(TraceAnalysisConfig {
                status: Some("DISABLED".to_string()),
                trace_analysis_role: None,
                include_context_agent_traces: None,
            }),
            "DISABLED",
            None,
        ),
    ];

    for (case, requested, expected_status, expected_role) in rows {
        let created: CreateAgentContextOutput = wire
            .served(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    connection_mappings: vec![mapping(&connection.id)],
                    trace_analysis_config: requested.clone(),
                    ..Default::default()
                },
                201,
            )
            .await;
        let reported = created
            .trace_analysis_config
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the resource reports its trace config"));
        assert_eq!(
            (
                reported.status.clone(),
                reported.trace_analysis_role.clone()
            ),
            (
                Some((*expected_status).to_string()),
                expected_role.map(str::to_string)
            ),
            "case {case:?}: expected the documented default, got {reported:?}"
        );
        // `includeContextAgentTraces`: "An agent context that has never set it reads
        // ENABLED."
        assert_eq!(
            reported.include_context_agent_traces,
            Some(
                requested
                    .as_ref()
                    .and_then(|config| config.include_context_agent_traces.clone())
                    .unwrap_or_else(|| "ENABLED".to_string())
            ),
            "case {case:?}: expected the documented default for includeContextAgentTraces"
        );

        // Entity resolution reads ENABLED on a resource that never set it.
        assert_eq!(
            created
                .entity_resolution_config
                .as_ref()
                .and_then(|config| config.status.clone()),
            Some("ENABLED".to_string()),
            "case {case:?}: entity resolution reads ENABLED when it was never set"
        );
    }

    // And a config that sets entity resolution carries that value instead.
    let case = "entity resolution DISABLED";
    let created: CreateAgentContextOutput = wire
        .served(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                entity_resolution_config: Some(EntityResolutionConfig {
                    status: Some("DISABLED".to_string()),
                }),
                ..Default::default()
            },
            201,
        )
        .await;
    assert_eq!(
        created
            .entity_resolution_config
            .as_ref()
            .and_then(|config| config.status.clone()),
        Some("DISABLED".to_string()),
        "case {case:?}: a status the request set is the one stored, got {created:?}"
    );

    // A trace role sent together with status DISABLED is refused.
    let case = "a role with status DISABLED";
    let (status, code, message) = wire
        .refused(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                connection_mappings: vec![mapping(&connection.id)],
                trace_analysis_config: Some(TraceAnalysisConfig {
                    status: Some("DISABLED".to_string()),
                    trace_analysis_role: Some(TRACE_ROLE_ARN.to_string()),
                    include_context_agent_traces: None,
                }),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            400,
            "ValidationException".to_string(),
            "traceAnalysisConfig.traceAnalysisRole cannot be set while status is DISABLED."
                .to_string()
        ),
        "case {case:?}: the combination the doc refuses must be the modelled 400"
    );
}
