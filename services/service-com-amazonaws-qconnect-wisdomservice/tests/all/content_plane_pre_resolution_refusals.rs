// SPDX-License-Identifier: CC0-1.0

//! The two refusals this endpoint's content plane answers BEFORE it resolves anything out
//! of the store, over the wire through the same router the production emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * an identifier written in the ARN alternative of the model's id-or-ARN pattern is no
//!   legal value for a URI path LABEL of the content delete — the model states on both of
//!   its labels that the identifier "Can be either the ID or the ARN. URLs cannot contain
//!   the ARN" — so such a request is refused HTTP 400 `ValidationException` with the fixed
//!   sentence [`MESSAGE_INVALID_ARN`], in either label position, whatever resource the ARN
//!   names and whether or not anything is held under it, and it removes nothing;
//! * a content search is evaluated for ONE filter, a cardinality `FilterList` does not
//!   express: a `searchExpression.filters` list of any other size is refused HTTP 400
//!   `ValidationException` with the fixed sentence [`MESSAGE_INVALID_PARAMETER`] and no
//!   result envelope at all, before the knowledge base the route names is resolved.
//!
//! Both halves assert the ORDER as well as the answer: each refusal is answered for a
//! knowledge base this account holds none under, and for one whose type serves no content
//! API, so a refusal that came from a lookup instead of from the request would be visible as
//! the not-found or the type refusal rather than as these sentences.
//!
//! The harness is `content_constraint_refusals`'s: the same router, the same signed Region,
//! the same knowledge-base and content helpers.

use serde_json::{json, Value};

use super::content_constraint_refusals::{Emulator, Reply, VALIDATION};

/// The `KnowledgeBaseType` a content may be uploaded into, and one that serves no content
/// API at all (`smithy_query(query="shape",shape="KnowledgeBaseType")`).
const TYPE_CUSTOM: &str = "CUSTOM";
const TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// A uuid of the modelled `Uuid` form no create ever mints: a well-formed identifier that
/// names no resource.
const ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// The fixed sentences the two refusals carry, written out here rather than imported from
/// the implementation so the assertions pin what a client reads.
const MESSAGE_INVALID_ARN: &str = "Invalid ARN";
const MESSAGE_INVALID_PARAMETER: &str = "Invalid parameter";

/// The code the content not-found carries, which neither refusal here may answer: a client
/// swallows a 404 on a delete as "already gone" and must not do so for a malformed URL.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// Percent-encode one path label the way an AWS SDK encodes a non-greedy `@httpLabel`, so
/// an ARN's `:` and `/` travel inside ONE segment.
fn label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// A search expression carrying `names`, one `NAME`/`EQUALS` filter each, read off the
/// model's own catalogs (`smithy_query(query="shape",shape="FilterField,FilterOperator")`).
fn by_names(names: &[&str]) -> Value {
    json!({
        "searchExpression": {
            "filters": names
                .iter()
                .map(|name| json!({ "field": "NAME", "operator": "EQUALS", "value": name }))
                .collect::<Vec<Value>>(),
        }
    })
}

/// One `DeleteContent`, each label percent-encoded as an SDK encodes it.
async fn delete_content(
    emulator: &Emulator,
    knowledge_base_label: &str,
    content_label: &str,
) -> Reply {
    emulator
        .send(
            "DELETE",
            &format!(
                "/knowledgeBases/{}/contents/{}",
                label(knowledge_base_label),
                label(content_label)
            ),
            None,
        )
        .await
}

/// One `GetContent`, which is how this suite checks that a refused delete removed nothing.
async fn get_content(emulator: &Emulator, knowledge_base_id: &str, content_id: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            None,
        )
        .await
}

/// One `SearchContent` of `knowledge_base_label` under `expression`.
async fn search_content(
    emulator: &Emulator,
    knowledge_base_label: &str,
    expression: Value,
) -> Reply {
    emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{}/search", label(knowledge_base_label)),
            Some(expression),
        )
        .await
}

/// The ARN the service itself reports for one knowledge base, so no test here spells an ARN
/// out.
async fn knowledge_base_arn(emulator: &Emulator, knowledge_base_id: &str) -> String {
    let reply = emulator
        .send("GET", &format!("/knowledgeBases/{knowledge_base_id}"), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case \"the ARN of {knowledge_base_id}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/knowledgeBase/knowledgeBaseArn")
}

/// The ARN the service itself reports for one content, read back the same way.
async fn content_arn(emulator: &Emulator, knowledge_base_id: &str, content_id: &str) -> String {
    let reply = get_content(emulator, knowledge_base_id, content_id).await;
    assert_eq!(
        reply.status, 200,
        "case \"the ARN of {content_id}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/content/contentArn")
}

/// Assert `reply` is one of the two pre-resolution refusals: HTTP 400, the modelled error
/// code, the fixed `sentence`, and nothing of the request or of the store named in it.
fn assert_refused(case: &str, reply: &Reply, sentence: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.code(),
        VALIDATION,
        "case {case:?}: expected the modelled {VALIDATION}, got {:?} with {}",
        reply.code(),
        reply.body
    );
    assert_ne!(
        reply.code(),
        NOT_FOUND,
        "case {case:?}: a malformed request is never the not-found, got {}",
        reply.body
    );
    assert_eq!(
        reply.message(),
        sentence,
        "case {case:?}: expected {sentence:?}, got {:?}",
        reply.message()
    );
    assert_eq!(
        reply.body.pointer("/resourceName"),
        None,
        "case {case:?}: the refusal names no resource, got {}",
        reply.body
    );
}

/// RULE: an identifier in its ARN alternative is no legal value for a URI path label of the
/// content delete, so the request is refused with the fixed ARN-in-URL sentence before
/// either half of the route is resolved — in either label position.
#[tokio::test]
async fn an_arn_in_a_delete_path_label_is_refused_before_anything_is_resolved() {
    let emulator = Emulator::new();
    let held = emulator.knowledge_base("arn-label-kb", TYPE_CUSTOM).await;
    let other = emulator
        .knowledge_base("arn-label-other-kb", TYPE_CUSTOM)
        .await;
    let quick_responses = emulator
        .knowledge_base("arn-label-quick-responses", TYPE_QUICK_RESPONSES)
        .await;
    let live = emulator.content(&held, "live-article", b"still here").await;
    let elsewhere = emulator.content(&other, "other-article", b"elsewhere").await;

    let held_arn = knowledge_base_arn(&emulator, &held).await;
    let other_arn = knowledge_base_arn(&emulator, &other).await;
    let quick_responses_arn = knowledge_base_arn(&emulator, &quick_responses).await;
    let live_arn = content_arn(&emulator, &held, &live).await;
    let elsewhere_arn = content_arn(&emulator, &other, &elsewhere).await;
    // An ARN of the modelled form for a resource nothing holds, and ones of another account
    // and another partition: the refusal is about the FORM, so what the ARN names cannot
    // change it.
    let absent_knowledge_base_arn = held_arn.replace(&held, ABSENT_UUID);
    let absent_content_arn = live_arn.replace(&live, ABSENT_UUID);
    let other_account_arn = live_arn.replace(engine::EMULATOR_ACCOUNT_ID, "123456789012");
    let other_partition_arn = live_arn.replacen("arn:aws:", "arn:aws-cn:", 1);

    // Rows: which half of the route carries an ARN, and which ARN. They span the label
    // position, what the ARN names (a live resource, one nothing holds, one of another
    // knowledge base, one whose type serves no content API), and the account and partition
    // it names.
    let rows: [(&str, String, String); 9] = [
        (
            "the holding knowledge base by ARN",
            held_arn.clone(),
            live.clone(),
        ),
        (
            "the live content by ARN",
            held.clone(),
            live_arn.clone(),
        ),
        (
            "both labels by ARN",
            held_arn.clone(),
            live_arn.clone(),
        ),
        (
            "a knowledge base ARN nothing is held under",
            absent_knowledge_base_arn,
            live.clone(),
        ),
        (
            "a content ARN nothing is held under",
            held.clone(),
            absent_content_arn,
        ),
        (
            "another knowledge base's content by ARN",
            other_arn.clone(),
            elsewhere_arn.clone(),
        ),
        (
            "a knowledge base whose type serves no content API, by ARN",
            quick_responses_arn,
            live.clone(),
        ),
        (
            "another account's ARN for the live content",
            held.clone(),
            other_account_arn,
        ),
        (
            "another partition's ARN for the live content",
            held.clone(),
            other_partition_arn,
        ),
    ];

    for (case, knowledge_base_label, content_label) in rows {
        let reply = delete_content(&emulator, &knowledge_base_label, &content_label).await;
        assert_refused(case, &reply, MESSAGE_INVALID_ARN);
    }

    // Not one of those refusals removed anything: both contents are still readable, and the
    // id form of the same route still deletes.
    for (case, knowledge_base_id, content_id) in [
        ("the live content", &held, &live),
        ("the other knowledge base's content", &other, &elsewhere),
    ] {
        let reply = get_content(&emulator, knowledge_base_id, content_id).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: it must still be readable after every refusal, got {} with {}",
            reply.status, reply.body
        );
    }
    let deleted = delete_content(&emulator, &held, &live).await;
    assert_eq!(
        deleted.status, 204,
        "case \"the id form of the same route\": expected the modelled 204, got {} with {}",
        deleted.status, deleted.body
    );
}

/// RULE: a content search is evaluated for ONE filter, so a `filters` list of any other size
/// is refused with the fixed parameter sentence — and before the knowledge base the route
/// names is resolved, so the size decides the answer even for a label nothing is held under.
#[tokio::test]
async fn a_filters_list_the_search_does_not_evaluate_is_refused_before_resolution() {
    let emulator = Emulator::new();
    let held = emulator.knowledge_base("filters-kb", TYPE_CUSTOM).await;
    let quick_responses = emulator
        .knowledge_base("filters-quick-responses", TYPE_QUICK_RESPONSES)
        .await;
    let content_id = emulator.content(&held, "a stored article", b"a passage").await;

    // Rows: the list sizes this endpoint does not evaluate — none at all, two that agree,
    // two that disagree, and more than two — each under a knowledge base this account holds.
    let sizes: [(&str, Vec<&str>); 5] = [
        ("no filter at all", vec![]),
        ("the same filter twice", vec!["a stored article", "a stored article"]),
        (
            "two filters naming different contents",
            vec!["a stored article", "another article"],
        ),
        (
            "three filters",
            vec!["a stored article", "another article", "a third article"],
        ),
        (
            "more filters than the collection holds contents",
            vec!["one", "two", "three", "four", "five"],
        ),
    ];
    for (case, names) in sizes {
        let reply = search_content(&emulator, &held, by_names(&names)).await;
        assert_refused(case, &reply, MESSAGE_INVALID_PARAMETER);
        assert_eq!(
            reply.body.pointer("/contentSummaries"),
            None,
            "case {case:?}: a refused search answers no result envelope, got {}",
            reply.body
        );
    }

    // The size decides the answer ahead of every lookup: a knowledge base this account
    // holds none under, and one whose type serves no content API, are both answered with
    // this refusal rather than with the not-found or the type refusal they answer an
    // evaluated expression with.
    for (case, knowledge_base_label) in [
        ("a knowledge base nothing is held under", ABSENT_UUID.to_string()),
        (
            "a knowledge base whose type serves no content API",
            quick_responses.clone(),
        ),
    ] {
        let reply = search_content(&emulator, &knowledge_base_label, by_names(&[])).await;
        assert_refused(case, &reply, MESSAGE_INVALID_PARAMETER);
    }
    // The control for both: the one list size the search IS evaluated for still answers out
    // of the store, and the same label forms then answer their own refusals.
    let searched = search_content(&emulator, &held, by_names(&["a stored article"])).await;
    assert_eq!(
        searched.status, 200,
        "case \"one filter naming a stored content\": expected HTTP 200, got {} with {}",
        searched.status, searched.body
    );
    assert_eq!(
        searched
            .body
            .pointer("/contentSummaries/0/contentId")
            .and_then(Value::as_str),
        Some(content_id.as_str()),
        "case \"one filter naming a stored content\": expected the stored content, got {}",
        searched.body
    );
    let missing = search_content(
        &emulator,
        ABSENT_UUID,
        by_names(&["a stored article"]),
    )
    .await;
    assert_eq!(
        (missing.status, missing.code()),
        (404, NOT_FOUND.to_string()),
        "case \"an evaluated expression under a knowledge base nothing is held under\": \
         expected the modelled not-found, got {} {:?} with {}",
        missing.status,
        missing.code(),
        missing.body
    );
}
