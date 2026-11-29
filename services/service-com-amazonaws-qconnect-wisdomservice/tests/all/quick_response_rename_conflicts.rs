// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses a rename onto a name another record of the same parent holds.
//!
//! Every assertion goes over the wire, through the same [`MultiServiceRouter`] the
//! production emulator mounts, against the harness the sibling suite
//! `content_constraint_refusals` owns.
//!
//! The rule under test: a quick response's `name` identifies it inside its knowledge base,
//! so an update claiming the name a LIVE sibling holds is the modelled conflict — HTTP 409
//! `ConflictException` (`smithy_query(query="operation",operation="UpdateQuickResponse")`
//! declares it) — carrying this endpoint's own name-collision sentence
//! ([`MESSAGE_NAME_IN_USE`]), the fixed text every resource family of this endpoint refuses
//! a taken name with. It carries no variable part: it names neither the record nor the name
//! that is taken.
//!
//! The rows span what the rule generalises over: which record is renamed onto which, a
//! request that restates a record's OWN name (nothing is claimed from anyone, so nothing
//! conflicts), a rename onto a name a DELETED sibling held (no live record holds it), a
//! rename onto a free name, and a name held by a sibling of ANOTHER knowledge base (a name
//! identifies a quick response inside its own knowledge base and nowhere else). A refused
//! rename leaves both records as they were.

use serde_json::json;

use super::content_constraint_refusals::Emulator;

/// The fixed sentence this endpoint refuses a name a live sibling already holds with.
const MESSAGE_NAME_IN_USE: &str = "Name is already in use";

/// The error code that refusal carries.
const CONFLICT: &str = "ConflictException";

/// The `contentType` every quick response in this suite is written in
/// (`smithy_query(query="operation",operation="CreateQuickResponse")`: the member's own
/// pattern admits `application/x.quickresponse;format=plain`).
const CONTENT_TYPE: &str = "application/x.quickresponse;format=plain";

/// One row: which record is renamed to which name, and the answer that rename earns —
/// `None` where the rename is applied.
struct Row {
    case: &'static str,
    quick_response: String,
    name: &'static str,
    refused: Option<(u16, &'static str, &'static str)>,
}

/// A rename onto a name a live sibling of the same knowledge base holds is the modelled
/// conflict with this endpoint's name-collision sentence; every other rename is applied.
#[tokio::test]
async fn renaming_onto_a_name_a_live_sibling_holds_is_the_modelled_conflict() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-rename", "QUICK_RESPONSES").await;
    let other = emulator
        .knowledge_base("kb-rename-other", "QUICK_RESPONSES")
        .await;

    let held = create(&emulator, &knowledge_base, "held-name").await;
    let target = create(&emulator, &knowledge_base, "target-name").await;
    let gone = create(&emulator, &knowledge_base, "gone-name").await;
    let elsewhere = create(&emulator, &other, "elsewhere-name").await;
    let deleted = emulator
        .send(
            "DELETE",
            &format!("/knowledgeBases/{knowledge_base}/quickResponses/{gone}"),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 204,
        "case setup: expected the delete to answer HTTP 204, got {} with {}",
        deleted.status, deleted.body
    );

    // Rows: which record is renamed to which name, and the answer that rename earns.
    let rows: Vec<Row> = vec![
        Row {
            case: "onto the name a live sibling holds",
            quick_response: target.clone(),
            name: "held-name",
            refused: Some((409, CONFLICT, MESSAGE_NAME_IN_USE)),
        },
        Row {
            case: "the sibling renamed onto the first record's name, the other way round",
            quick_response: held.clone(),
            name: "target-name",
            refused: Some((409, CONFLICT, MESSAGE_NAME_IN_USE)),
        },
        Row {
            case: "onto its own name, which claims nothing from anyone",
            quick_response: target.clone(),
            name: "target-name",
            refused: None,
        },
        Row {
            case: "onto the name a deleted sibling held",
            quick_response: target.clone(),
            name: "gone-name",
            refused: None,
        },
        Row {
            case: "onto a name nothing holds",
            quick_response: target.clone(),
            name: "free-name",
            refused: None,
        },
        Row {
            case: "onto a name a sibling of ANOTHER knowledge base holds",
            quick_response: target.clone(),
            name: "elsewhere-name",
            refused: None,
        },
    ];

    for Row {
        case,
        quick_response,
        name,
        refused: expected,
    } in rows
    {
        let quick_response = quick_response.as_str();
        let before = read(&emulator, &knowledge_base, quick_response).await;
        let reply = emulator
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/quickResponses/{quick_response}"),
                Some(json!({ "name": name })),
            )
            .await;
        match expected {
            Some((status, code, message)) => {
                assert_eq!(
                    reply.status, status,
                    "case {case:?}: expected HTTP {status}, got {} with {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.code(),
                    code,
                    "case {case:?}: expected {code}, got {:?} with {}",
                    reply.code(),
                    reply.body
                );
                assert_eq!(
                    reply.message(),
                    message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    reply.message()
                );
                // The refused rename left both records exactly as they were.
                assert_eq!(
                    read(&emulator, &knowledge_base, quick_response).await,
                    before,
                    "case {case:?}: expected the refused rename to change nothing"
                );
                assert_eq!(
                    read(&emulator, &knowledge_base, &held).await,
                    "held-name",
                    "case {case:?}: expected the record holding the name to keep it"
                );
            }
            None => {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.string("/quickResponse/name"),
                    name,
                    "case {case:?}: expected the new name back, got {}",
                    reply.body
                );
                assert_eq!(
                    read(&emulator, &knowledge_base, quick_response).await,
                    name,
                    "case {case:?}: expected a later read to report the new name"
                );
                // Put the name back, so the rows that follow start where this one did.
                let restored = emulator
                    .send(
                        "POST",
                        &format!(
                            "/knowledgeBases/{knowledge_base}/quickResponses/{quick_response}"
                        ),
                        Some(json!({ "name": "target-name" })),
                    )
                    .await;
                assert_eq!(
                    restored.status, 200,
                    "case {case:?}: expected the restoring rename to answer HTTP 200, got {} \
                     with {}",
                    restored.status, restored.body
                );
            }
        }
        // The quick response this suite renamed is still the one record it was: the
        // elsewhere knowledge base holds its own by the same name, untouched.
        assert_eq!(
            read(&emulator, &other, &elsewhere).await,
            "elsewhere-name",
            "case {case:?}: expected the other knowledge base's record to be untouched"
        );
    }
}

/// A quick response of `knowledge_base_id` under `name`, by id.
async fn create(emulator: &Emulator, knowledge_base_id: &str, name: &str) -> String {
    let reply = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/quickResponses"),
            Some(json!({
                "name": name,
                "content": { "content": "the reply" },
                "contentType": CONTENT_TYPE,
            })),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case \"a quick response {name}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/quickResponse/quickResponseId")
}

/// The `name` a read of one quick response reports.
async fn read(emulator: &Emulator, knowledge_base_id: &str, quick_response_id: &str) -> String {
    let reply = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base_id}/quickResponses/{quick_response_id}"),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case \"read {quick_response_id}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/quickResponse/name")
}
