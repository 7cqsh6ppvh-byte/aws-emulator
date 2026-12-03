// SPDX-License-Identifier: CC0-1.0

//! Whether the sentence a `Retrieve` `errors` entry carries depends on the SHAPE of the
//! request it answers, driven end-to-end over the router the production emulator mounts.
//!
//! The rule under test, asserted over a table of requests rather than one: the `message` of a
//! per-association `errors` entry is fixed text of that entry's failure CLASS in the batch
//! context, invariant over how the request named its sources — how many there were, where the
//! unreadable one sat in `assistantAssociationIds`, whether it was spelled as an id or as an
//! ARN, how many of them were unreadable, and how many results the readable ones contributed
//! (`RetrieveError` is documented "An error returned for a single assistant association whose
//! knowledge base retrieval failed during a Retrieve operation. The overall operation still
//! succeeds and returns the results from the associations that were queried successfully").
//! It is never the sentence a DIRECT read of the same missing resource is refused with, which
//! the same emulator still words its own way.
//!
//! The emulator, the fixture and the reply reader come from [`crate::knowledge_source_retrieval`],
//! the suite that owns this service's retrieval fixture, so these rows retrieve out of the very
//! state its own rows do.

use crate::knowledge_source_retrieval::{
    account, as_set, Emulator, Fixture, Retrieval, ABSENT_UUID, CODE_RESOURCE_NOT_FOUND, DOCUMENTS,
    MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND, OTHER_ABSENT_UUID, REGION,
};

/// The sentence a DIRECT read of an association nothing is held under is refused with
/// (`GetAssistantAssociation`) — the wording of another error class, written out here rather
/// than imported from the implementation so the assertion pins the text a client reads.
const MESSAGE_DIRECT_READ_ASSOCIATION_NOT_FOUND: &str = "Assistant Association does not exist.";

/// The term every content of the fixture carries, so each readable source a row names answers
/// all of its own documents and the result count differs from row to row.
const QUERY: &str = "customer";

/// One row: how the request names its sources, which documents the readable ones among them
/// must answer, and which identifiers must be refused in `errors` — in request order.
struct Row {
    case: &'static str,
    named: Vec<String>,
    answered: Vec<&'static str>,
    refused: Vec<String>,
}

/// The text one document of the fixture reports when `QUERY` is found in its asset.
fn asset(key: &str) -> &'static str {
    DOCUMENTS
        .iter()
        .find(|document| document.key == key)
        .unwrap_or_else(|| panic!("the fixture's table holds a document for {key:?}"))
        .asset
}

/// The requests the rule is asserted over: a readable source answering beside one or more
/// sources this assistant holds no association under.
fn rows(fixture: &Fixture) -> Vec<Row> {
    let support = fixture.support.clone();
    let billing = fixture.billing.clone();
    // This account's ARN form for an association nothing is held under: the other way a
    // request may spell the same unreadable source.
    let absent_arn = format!(
        "arn:aws:wisdom:{REGION}:{}:association/{}/{OTHER_ABSENT_UUID}",
        account(),
        fixture.assistant_id
    );
    vec![
        Row {
            case: "the unreadable source last, beside a readable one answering two documents",
            named: vec![support.clone(), ABSENT_UUID.to_string()],
            answered: vec!["refund-policy", "escalation-runbook"],
            refused: vec![ABSENT_UUID.to_string()],
        },
        Row {
            case: "the same two sources, with the unreadable one named FIRST",
            named: vec![ABSENT_UUID.to_string(), support.clone()],
            answered: vec!["refund-policy", "escalation-runbook"],
            refused: vec![ABSENT_UUID.to_string()],
        },
        Row {
            case: "the unreadable source between two readable ones, answering three documents",
            named: vec![support, ABSENT_UUID.to_string(), billing.clone()],
            answered: vec!["refund-policy", "escalation-runbook", "billing-faq"],
            refused: vec![ABSENT_UUID.to_string()],
        },
        Row {
            case: "the unreadable source spelled as an arn, beside one document answered",
            named: vec![billing.clone(), absent_arn.clone()],
            answered: vec!["billing-faq"],
            refused: vec![absent_arn],
        },
        Row {
            case: "two unreadable sources around the one readable source",
            named: vec![
                ABSENT_UUID.to_string(),
                billing,
                OTHER_ABSENT_UUID.to_string(),
            ],
            answered: vec!["billing-faq"],
            refused: vec![ABSENT_UUID.to_string(), OTHER_ABSENT_UUID.to_string()],
        },
    ]
}

/// RULE: the entry for a source this assistant holds no association under carries the one
/// fixed batch sentence of its class whatever the request's shape, while the readable sources
/// of the same call still answer every document of theirs the query matched.
#[tokio::test]
async fn the_entry_of_an_unreadable_source_is_worded_alike_whatever_the_request_names() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for row in rows(&fixture) {
        let case = row.case;
        let named: Vec<&str> = row.named.iter().map(String::as_str).collect();
        let reply = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&named, QUERY).limited(10),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the retrieval to still succeed with HTTP 200, got {} with \
             {}",
            reply.status, reply.body
        );

        let expected_errors: Vec<(String, String, String)> = row
            .refused
            .iter()
            .map(|label| {
                (
                    label.clone(),
                    CODE_RESOURCE_NOT_FOUND.to_string(),
                    MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND.to_string(),
                )
            })
            .collect();
        let errors = reply.errors();
        assert_eq!(
            errors, expected_errors,
            "case {case:?}: expected one entry per unreadable source, in the order the request \
             named them, each carrying the batch sentence of its class, got {errors:?}"
        );

        let expected_results: Vec<(String, String, String, String)> = row
            .answered
            .iter()
            .map(|key| fixture.expected(key, asset(key)))
            .collect();
        let results = reply.results();
        assert_eq!(
            as_set(&results),
            as_set(&expected_results),
            "case {case:?}: expected the readable sources' own results in the same answer, got \
             {results:?}"
        );
    }
}

/// RULE: the batch sentence belongs to the retrieval alone — a DIRECT read of the very
/// identifier a retrieval refused in `errors` keeps the sentence its own family is refused
/// with, so a client can still tell a partial-batch refusal from a whole-resource 404.
#[tokio::test]
async fn the_direct_read_of_a_refused_source_keeps_its_own_sentence() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator).await;

    for absent in [ABSENT_UUID, OTHER_ABSENT_UUID] {
        let case = format!("the source {absent} refused in errors, read directly");
        let batch = emulator
            .retrieve(
                &fixture.assistant_id,
                Retrieval::new(&[fixture.support.as_str(), absent], QUERY).limited(10),
            )
            .await;
        let entry = batch
            .errors()
            .into_iter()
            .find(|(association_id, _, _)| association_id == absent)
            .map(|(_, _, message)| message)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected an entry keyed by the requested identifier, got {}",
                    batch.body
                )
            });
        assert_eq!(
            entry, MESSAGE_ENTRY_ASSOCIATION_NOT_FOUND,
            "case {case:?}: expected the batch sentence of the entry's class, got {entry:?}"
        );

        let direct = emulator
            .send(
                "GET",
                &format!("/assistants/{}/associations/{absent}", fixture.assistant_id),
                None,
            )
            .await;
        assert_eq!(
            (direct.status, direct.error_type.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException, got {} {:?} ({})",
            direct.status,
            direct.error_type,
            direct.body
        );
        let message = direct.string("/message");
        assert_eq!(
            message, MESSAGE_DIRECT_READ_ASSOCIATION_NOT_FOUND,
            "case {case:?}: expected the direct read's own sentence, got {message:?}"
        );
        assert_ne!(
            message, entry,
            "case {case:?}: expected the direct read and the batch entry to stay apart, got \
             {message:?} in both"
        );
    }
}
