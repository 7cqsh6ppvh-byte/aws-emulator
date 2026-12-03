// SPDX-License-Identifier: CC0-1.0

//! What a `clientToken` does on the two creates of this lifecycle.
//!
//! The rule, from `clientToken`'s own doc: "An identical request with the same token
//! returns the existing agent context", while "The same token with a different
//! request returns ValidationException", and
//! "trustedIdentitySources with the same entries in another order is the same
//! request". `CreateConnection` states the same contract, excluding
//! "acknowledgements, tags and, once the connection is ACTIVE, publish" from the
//! comparison.
//!
//! The rows differ along what the retry changes: nothing, a member compared, a
//! member excluded from the comparison, and the ORDER of a list whose order is not
//! significant.

use crate::context_wire::{glue_connection_input, mapping, Wire};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, CreateConnectionInput,
    CreateConnectionOutput, TrustedIdentitySource, CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
    CREATE_CONNECTION_INPUT_SCHEMA,
};

/// Two identity store ARNs, so a row can send the same SET in two orders.
const IDENTITY_STORE_A: &str = "arn:aws:identitystore::000000000000:identitystore/d-aaaa";
const IDENTITY_STORE_B: &str = "arn:aws:identitystore::000000000000:identitystore/d-bbbb";

#[tokio::test]
async fn an_identical_retry_returns_the_stored_agent_context() {
    let wire = Wire::new();
    let connection = wire.create_connection("shared source", "shared-source").await;
    let token = "tok-1";

    let request = |sources: Vec<TrustedIdentitySource>| CreateAgentContextInput {
        client_token: Some(token.to_string()),
        name: Some("my-context".to_string()),
        connection_mappings: vec![mapping(&connection.id)],
        trusted_identity_sources: Some(sources),
        ..Default::default()
    };
    let in_order = || {
        vec![
            TrustedIdentitySource::identityStoreArn(IDENTITY_STORE_A.to_string()),
            TrustedIdentitySource::identityStoreArn(IDENTITY_STORE_B.to_string()),
        ]
    };
    let reversed = || {
        vec![
            TrustedIdentitySource::identityStoreArn(IDENTITY_STORE_B.to_string()),
            TrustedIdentitySource::identityStoreArn(IDENTITY_STORE_A.to_string()),
        ]
    };

    let created: CreateAgentContextOutput = wire
        .served(
            "the first request",
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &request(in_order()),
            201,
        )
        .await;

    // Two retries that are the SAME request: the identical one, and the one whose
    // trustedIdentitySources carry the same entries in another order.
    for (case, sources) in [
        ("an identical retry", in_order()),
        ("the same set in another order", reversed()),
    ] {
        let replayed: CreateAgentContextOutput = wire
            .served(
                case,
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &request(sources),
                201,
            )
            .await;
        assert_eq!(
            replayed.id, created.id,
            "case {case:?}: the retry must return the stored agent context, got {replayed:?}"
        );
    }

    // And only ONE agent context was ever stored.
    let page = wire.list_agent_contexts("after the retries", None, None).await;
    assert_eq!(
        page.items.iter().map(|item| item.id.clone()).collect::<Vec<_>>(),
        vec![created.id.clone()],
        "case \"after the retries\": a replayed token must not store a second agent context"
    );

    // A retry that is a DIFFERENT request is refused, and still stores nothing new.
    let case = "the same token, a different request";
    let (status, code, message) = wire
        .refused(
            case,
            "CreateAgentContext",
            CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &CreateAgentContextInput {
                description: Some("a different request".to_string()),
                ..request(in_order())
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            400,
            "ValidationException".to_string(),
            format!(
                "The clientToken {token} was already used for a different CreateAgentContext \
                 request."
            )
        ),
        "case {case:?}: the same token with a different request is the modelled 400"
    );
    let page = wire.list_agent_contexts(case, None, None).await;
    assert_eq!(
        page.items.len(),
        1,
        "case {case:?}: a refused retry must store nothing"
    );
}

/// What one row of the retry table changes about the original request.
type RetryChange = fn(CreateConnectionInput) -> CreateConnectionInput;

#[tokio::test]
async fn a_connection_retry_ignores_the_members_its_doc_excludes() {
    let wire = Wire::new();
    let token = "conn-tok-1";
    let base = || CreateConnectionInput {
        client_token: Some(token.to_string()),
        ..glue_connection_input("my-source")
    };

    let created: CreateConnectionOutput = wire
        .served(
            "the first request",
            "CreateConnection",
            CREATE_CONNECTION_INPUT_SCHEMA,
            &base(),
            201,
        )
        .await;

    // `clientToken`'s doc: "acknowledgements, tags and, once the connection is
    // ACTIVE, publish are not compared with the original request", and the stored
    // connection IS ACTIVE here.
    let rows: &[(&str, RetryChange)] = &[
        ("an identical retry", |input| input),
        ("a retry that adds tags", |mut input| {
            input.tags = Some(
                [("env".to_string(), "test".to_string())]
                    .into_iter()
                    .collect(),
            );
            input
        }),
        ("a retry that adds an acknowledgement", |mut input| {
            input.acknowledgements = Some(vec!["CUSTOMER_MANAGED_KEY".to_string()]);
            input
        }),
        ("a retry that drops publish", |mut input| {
            input.publish = Some(true);
            input
        }),
    ];

    for (case, change) in rows {
        let replayed: CreateConnectionOutput = wire
            .served(
                case,
                "CreateConnection",
                CREATE_CONNECTION_INPUT_SCHEMA,
                &change(base()),
                201,
            )
            .await;
        assert_eq!(
            replayed.id, created.id,
            "case {case:?}: the retry must return the stored connection, got {replayed:?}"
        );
    }

    // A member the doc does NOT exclude makes it a different request.
    let case = "the same token, a different name";
    let (status, code, message) = wire
        .refused(
            case,
            "CreateConnection",
            CREATE_CONNECTION_INPUT_SCHEMA,
            &CreateConnectionInput {
                name: "another-source".to_string(),
                ..base()
            },
        )
        .await;
    assert_eq!(
        (status, code, message),
        (
            400,
            "ValidationException".to_string(),
            format!(
                "The clientToken {token} was already used for a different CreateConnection \
                 request."
            )
        ),
        "case {case:?}: the same token with a different request is the modelled 400"
    );
}
