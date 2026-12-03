// SPDX-License-Identifier: CC0-1.0

//! How `ListAgentContexts` pages over the stored collection.
//!
//! The rule: the listing projects the SAME stored collection every read of a single
//! agent context reads, reports it "most recently updated first" as `items`' doc
//! says, honours `maxResults` as an upper bound, and a `nextToken` RESUMES where the
//! previous page stopped — it never restarts and never repeats an entry. A token the
//! listing did not mint names no position and is refused.
//!
//! The rows differ along the stored count and the page size: each published bound of
//! `maxResults`' `@range(min: 1, max: 100)`, one value inside it, and the documented
//! default (absent).

use std::collections::BTreeSet;

use service_common::page_tokens::AUTHENTICATOR_BYTES;

use crate::context_wire::{expected_agent_context_arn, mapping, seconds, Wire};

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    CreateAgentContextInput, CreateAgentContextOutput, ListAgentContextsInput,
    UpdateAgentContextInput, CREATE_AGENT_CONTEXT_INPUT_SCHEMA, LIST_AGENT_CONTEXTS_INPUT_SCHEMA,
    UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
};

/// How many agent contexts the paging rows walk. Small enough to keep the suite
/// fast, more than any single page size it asks for.
const STORED: usize = 5;

/// The page sizes the rows span: the two published bounds of `maxResults`'
/// `@range(min: 1, max: 100)`, one value inside it, and the documented default.
///
/// Source: `smithy_query(query="operation", operation="ListAgentContexts")` — input
/// member `maxResults`, `range {min: 1, max: 100}`.
const PAGE_SIZES: &[Option<i32>] = &[Some(1), Some(2), Some(100), None];

#[tokio::test]
async fn an_empty_account_lists_no_agent_context_and_hands_back_no_token() {
    let wire = Wire::new();
    let case = "no agent context stored";
    let page = wire.list_agent_contexts(case, None, None).await;
    assert_eq!(
        (page.items.len(), page.next_token),
        (0, None),
        "case {case:?}: the required items member is present and empty, with no further page"
    );
}

#[tokio::test]
async fn every_page_size_walks_the_whole_stored_collection_exactly_once() {
    let wire = Wire::new();
    let connection = wire.create_connection("shared source", "shared-source").await;

    let mut stored = BTreeSet::new();
    for index in 0..STORED {
        let created: CreateAgentContextOutput = wire
            .served(
                "stored",
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    name: Some(format!("context-{index}")),
                    connection_mappings: vec![mapping(&connection.id)],
                    ..Default::default()
                },
                201,
            )
            .await;
        stored.insert(created.id);
    }

    for page_size in PAGE_SIZES {
        let case = format!("maxResults {page_size:?}");
        let mut seen = Vec::new();
        let mut token = None;
        // A bound on the loop so a token that failed to advance cannot spin: every
        // page carries at least one entry here, so the walk cannot need more pages
        // than there are records.
        for _ in 0..=STORED {
            let page = wire.list_agent_contexts(&case, *page_size, token.clone()).await;
            if let Some(limit) = page_size {
                assert!(
                    i32::try_from(page.items.len()).unwrap_or(i32::MAX) <= *limit,
                    "case {case:?}: a page must hold at most maxResults entries, got {}",
                    page.items.len()
                );
            }
            for item in &page.items {
                assert_eq!(
                    item.arn.clone(),
                    Some(expected_agent_context_arn(&item.id)),
                    "case {case:?}: a summary carries the stored ARN"
                );
                seen.push(item.id.clone());
            }
            token = page.next_token;
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            token, None,
            "case {case:?}: the walk must end with no further token"
        );
        let unique: BTreeSet<String> = seen.iter().cloned().collect();
        assert_eq!(
            (seen.len(), unique.clone()),
            (STORED, stored.clone()),
            "case {case:?}: the walk must report every stored agent context exactly once, got \
             {seen:?}"
        );
    }
}

#[tokio::test]
async fn the_listing_reports_the_most_recently_updated_first() {
    // `items`' doc: "The agent contexts in your account, as summaries, most recently
    // updated first." The rows update each stored context in turn, so the expected
    // order is the reverse of the order they were last written in.
    let wire = Wire::new();
    let connection = wire.create_connection("shared source", "shared-source").await;

    let mut ids = Vec::new();
    for index in 0..3 {
        let created: CreateAgentContextOutput = wire
            .served(
                "stored",
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    name: Some(format!("ordered-{index}")),
                    connection_mappings: vec![mapping(&connection.id)],
                    ..Default::default()
                },
                201,
            )
            .await;
        ids.push(created.id);
    }

    let case = "created in order";
    let page = wire.list_agent_contexts(case, None, None).await;
    let listed: Vec<String> = page.items.iter().map(|item| item.id.clone()).collect();
    let mut newest_first = ids.clone();
    newest_first.reverse();
    assert_eq!(
        listed, newest_first,
        "case {case:?}: the newest write comes first"
    );

    // Touching the oldest record moves it to the front, because the order is read
    // from the stored `updatedAt` rather than from insertion.
    let touched = ids[0].clone();
    let updated: context::ops::types::UpdateAgentContextOutput = wire
        .served(
            "the oldest record updated",
            "UpdateAgentContext",
            UPDATE_AGENT_CONTEXT_INPUT_SCHEMA,
            &UpdateAgentContextInput {
                agent_context_id: touched.clone(),
                description: Some("touched".to_string()),
                ..Default::default()
            },
            200,
        )
        .await;
    let case = "the oldest record updated";
    let page = wire.list_agent_contexts(case, None, None).await;
    let listed: Vec<String> = page.items.iter().map(|item| item.id.clone()).collect();
    assert_eq!(
        listed.first().cloned(),
        Some(touched.clone()),
        "case {case:?}: the record the update touched must come first, got {listed:?}"
    );
    assert_eq!(
        page.items
            .first()
            .map(|item| seconds(item.updated_at))
            .unwrap_or_default(),
        seconds(updated.updated_at),
        "case {case:?}: the summary reports the stored updatedAt the update wrote"
    );
}

#[tokio::test]
async fn a_token_this_listing_did_not_mint_is_refused() {
    // The rows span the forms a token a caller did not get from this listing can
    // take: text that is not the encoding at all, a value at the member's published
    // maximum length, a well-formed base64 value too short to carry an
    // authenticator, and — the case only the authenticator can refuse — a value with
    // exactly the SHAPE of a minted token, carrying a cursor this listing really
    // issues behind an authenticator the caller made up.
    let shaped = |authenticator: u8, cursor: &str| {
        let mut bytes = vec![authenticator; AUTHENTICATOR_BYTES];
        bytes.extend_from_slice(cursor.as_bytes());
        ::aws_smithy_types::base64::encode(bytes)
    };
    let rows: &[(&str, String)] = &[
        ("not a token at all", "next-page".to_string()),
        ("the longest token", "a".repeat(4096)),
        (
            "base64 too short to carry an authenticator",
            ::aws_smithy_types::base64::encode([0_u8; 8]),
        ),
        (
            "a minted token's shape over a real cursor",
            shaped(0, "agent-contexts:0:1"),
        ),
        (
            "the same cursor behind another authenticator",
            shaped(0xff, "agent-contexts:0:1"),
        ),
    ];

    let wire = Wire::new();
    // Something IS stored, so a token that was honoured would be served a page: the
    // refusal cannot be mistaken for an empty account.
    let connection = wire.create_connection("shared source", "shared-source").await;
    for index in 0..2 {
        let _: CreateAgentContextOutput = wire
            .served(
                "stored",
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    name: Some(format!("forged-{index}")),
                    connection_mappings: vec![mapping(&connection.id)],
                    ..Default::default()
                },
                201,
            )
            .await;
    }

    for (case, token) in rows {
        let (status, code, message) = wire
            .refused(
                case,
                "ListAgentContexts",
                LIST_AGENT_CONTEXTS_INPUT_SCHEMA,
                &ListAgentContextsInput {
                    max_results: None,
                    next_token: Some(token.clone()),
                },
            )
            .await;
        assert_eq!(
            (status, code, message),
            (
                400,
                "ValidationException".to_string(),
                "The nextToken value is not a pagination cursor this operation issued."
                    .to_string()
            ),
            "case {case:?}: a token the listing did not mint names no position to resume from"
        );
    }

    // And the token the listing DID mint is honoured, so the rule above refuses the
    // forged values rather than every value.
    let first = wire.list_agent_contexts("the minted token", Some(1), None).await;
    let minted = first
        .next_token
        .clone()
        .unwrap_or_else(|| panic!("case \"the minted token\": a further page must be offered"));
    let second = wire
        .list_agent_contexts("the minted token", Some(1), Some(minted))
        .await;
    assert_eq!(
        second.items.len(),
        1,
        "case \"the minted token\": the token this listing issued must resume the walk, got {:?}",
        second.items
    );
}

#[tokio::test]
async fn a_deleted_agent_context_leaves_the_listing() {
    let wire = Wire::new();
    let connection = wire.create_connection("shared source", "shared-source").await;
    let mut ids = Vec::new();
    for index in 0..2 {
        let created: CreateAgentContextOutput = wire
            .served(
                "stored",
                "CreateAgentContext",
                CREATE_AGENT_CONTEXT_INPUT_SCHEMA,
                &CreateAgentContextInput {
                    name: Some(format!("deleted-{index}")),
                    connection_mappings: vec![mapping(&connection.id)],
                    ..Default::default()
                },
                201,
            )
            .await;
        ids.push(created.id);
    }

    let case = "one of two deleted";
    let (status, _) = wire
        .call(
            "DeleteAgentContext",
            context::ops::types::DELETE_AGENT_CONTEXT_INPUT_SCHEMA,
            &context::ops::types::DeleteAgentContextInput {
                agent_context_id: ids[0].clone(),
            },
        )
        .await;
    assert_eq!(status, 204, "case {case:?}: the delete answers 204");

    let page = wire.list_agent_contexts(case, None, None).await;
    assert_eq!(
        page.items.iter().map(|item| item.id.clone()).collect::<Vec<_>>(),
        vec![ids[1].clone()],
        "case {case:?}: the listing reports only what the store still holds"
    );
}
