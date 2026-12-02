// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the content reads that follow a knowledge base's DELETION: a
//! document is a document OF a knowledge base, so once the removal that plane's clock owes a
//! deleted knowledge base has settled, nothing of it can be read any more.
//!
//! THE RULE UNDER TEST: `GetDocumentContent` resolves the knowledge base, the data source and
//! the document before it reads what rendering the request asked for, so a read of a
//! knowledge base this emulator no longer holds is the modelled `ResourceNotFoundException`
//! (404) naming it — for EVERY rendering the modelled `DocumentOutputFormat` declares, and
//! whatever the read would have answered while the knowledge base was there.
//!
//! The rows span what the rule generalises over: both renderings, and a read that names no
//! rendering at all.
//!
//! The harness is the content-read one (`tests/all/document_content.rs`), and the condition
//! the test waits on is the removal itself — polled until it holds, never slept for.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::agent_memory::{Emulator, ACCOUNT_KEY, NOT_FOUND};
use crate::document_content::inline_text_document;

/// How long the removal of a deleted knowledge base is waited for: far above the span the
/// Bedrock Agent plane's clock owes it (`state::DELETION_SPAN`), so a loaded host converges
/// too.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// RULE: once the knowledge base behind a document is gone, every rendering of that document
/// is the modelled `ResourceNotFoundException` naming the knowledge base — the same answer
/// the read gave for a knowledge base that never existed, and never an address of content
/// nothing holds.
#[tokio::test]
async fn no_rendering_of_a_document_outlives_its_knowledge_base() {
    let emulator = Emulator::new();
    let source = emulator.custom_source("renderings-deletion").await;
    emulator
        .ingest_documents(
            "the document that exists",
            &source,
            json!([inline_text_document(
                "deletion-doc",
                "the pump is serviced every 90 days"
            )]),
        )
        .await;

    // Every rendering a read may ask for, each one SERVED while the knowledge base is there.
    let shapings: [(&str, Option<Value>); 3] = [
        ("no rendering at all", None),
        ("the ingested document", Some(json!({ "outputFormat": "RAW" }))),
        (
            "the parsed text of the document",
            Some(json!({ "outputFormat": "EXTRACTED" })),
        ),
    ];
    for (case, body) in &shapings {
        let reply = emulator
            .document_content(
                ACCOUNT_KEY,
                &source.knowledge_base_id,
                &source.data_source_id,
                "deletion-doc",
                body.clone(),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the read to be served while the knowledge base is there, \
             got {} {:?}",
            reply.status,
            reply.json(case)
        );
    }

    // The delete is ACCEPTED, and the removal is owed by the plane's own clock.
    let deleted = emulator
        .bedrock(
            ACCOUNT_KEY,
            "DELETE",
            &format!("/knowledgebases/{}", source.knowledge_base_id),
            None,
        )
        .await;
    assert_eq!(
        deleted.status,
        202,
        "setup: DeleteKnowledgeBase must be accepted, got {} {:?}",
        deleted.status,
        deleted.json("the delete")
    );

    // The CONDITION the rule is read after: the knowledge base is gone from the plane that
    // owns it. Polled until it holds, so a loaded host converges too.
    let started = Instant::now();
    loop {
        let read = emulator
            .bedrock(
                ACCOUNT_KEY,
                "GET",
                &format!("/knowledgebases/{}", source.knowledge_base_id),
                None,
            )
            .await;
        if read.status == NOT_FOUND.1 {
            break;
        }
        assert!(
            started.elapsed() < REMOVAL_DEADLINE,
            "setup: expected the deleted knowledge base to be gone, got {} {:?}",
            read.status,
            read.json("the knowledge base")
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    for (case, body) in &shapings {
        let reply = emulator
            .document_content(
                ACCOUNT_KEY,
                &source.knowledge_base_id,
                &source.data_source_id,
                "deletion-doc",
                body.clone(),
            )
            .await;
        assert_eq!(
            (reply.error_code(case).as_str(), reply.status),
            NOT_FOUND,
            "case {case:?}: expected {NOT_FOUND:?} once the knowledge base is gone, got {} {:?}",
            reply.status,
            reply.json(case)
        );
        assert!(
            reply.message(case).contains(&source.knowledge_base_id),
            "case {case:?}: the refusal must name the knowledge base, got {:?}",
            reply.message(case)
        );
    }
}
