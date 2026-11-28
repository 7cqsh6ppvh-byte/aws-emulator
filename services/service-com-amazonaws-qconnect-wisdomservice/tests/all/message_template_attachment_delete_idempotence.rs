// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the IDEMPOTENCE invariant of `DeleteMessageTemplateAttachment`,
//! driven over HTTP through the same router the emulator serves with, so only the HTTP
//! status, the `x-amzn-errortype` header and the JSON body are inspected.
//!
//! The rule: a delete addressed to an `attachmentId` the template's `$LATEST` working copy
//! holds no file under is answered by the modelled `ConflictException` (HTTP 409) carrying
//! the CONFLICT class's own fixed sentence — the operation is `@idempotent`, so a repeat of
//! a delete that already took effect is a conflict with the state the template is now in
//! rather than a report about a missing resource, and the sentence is FIXED text:
//! `ConflictException` declares one `message` member
//! (`smithy_query(query="shape",shape="ConflictException")`) and nothing of the request or
//! of state is interpolated into it, so every refusal of this operation reads alike
//! whatever the working copy holds.
//!
//! `message_template_attachment_delete_wire_response` asserts that sentence over the
//! REASONS an id can be absent (never held, already deleted, another template's, another
//! knowledge base's, a published version's). This suite asserts the same sentence is
//! INVARIANT along the dimensions that one holds fixed — how many files the working copy
//! held, the order they were removed in, and how many deletes have already taken effect
//! when the repeat arrives — by walking each row's working copy empty one file at a time
//! and re-deleting, after every step, every id removed so far plus an id nothing ever held.
//! Each refusal is compared for equality with the sentence, every refusal of the suite is
//! compared with every other, and the template is read back after each step so a refusal
//! that removed something cannot pass.

use super::message_template::content_for;
use super::message_template_attachment_deletion::{
    attachment_ids, delete_attachment, get_template, upload, DELETED_STATUS,
    MESSAGE_ATTACHMENT_DELETE_CONFLICT,
};
use super::message_template_versions::{knowledge_base, message_template};
use super::resource_tags::{Emulator, ABSENT_UUID};

/// The channel subtype the templates of this suite are created with.
const CHANNEL_SUBTYPE: &str = "EMAIL";

/// The modelled failure of this operation for an id the working copy holds no file under
/// (`smithy_query(query="operation",operation="DeleteMessageTemplateAttachment")`:
/// `ConflictException`, `httpError` 409).
const CONFLICT_CODE: &str = "ConflictException";
const CONFLICT_STATUS: u16 = 409;

/// The sentence this endpoint reports a MISSING RESOURCE of the attachment family with,
/// written out here rather than imported from the implementation: the not-found class owns
/// it, so no refusal of the conflict class may carry it.
const MESSAGE_ATTACHMENT_NOT_FOUND: &str = "Message template attachment does not exist.";

/// The order one row removes the files of its working copy in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// Oldest file first.
    Oldest,
    /// Newest file first.
    Reversed,
    /// Every second file, then the ones that were skipped.
    EveryOther,
}

impl Order {
    /// The indices, into the working copy's upload order, this order removes.
    fn steps(self, held: usize) -> Vec<usize> {
        match self {
            Order::Oldest => (0..held).collect(),
            Order::Reversed => (0..held).rev().collect(),
            Order::EveryOther => (0..held)
                .filter(|index| index % 2 == 0)
                .chain((0..held).filter(|index| index % 2 == 1))
                .collect(),
        }
    }
}

/// The file the row uploads at `index`: a name of its own and bytes of its own, so no two
/// attachments of a template are alike and a delete that removed the wrong one shows up in
/// the read that follows.
fn file(index: usize) -> (String, Vec<u8>) {
    let name = format!("file-{index}.bin");
    let body = (0..=index as u32)
        .map(|byte| (byte * 37 + 11) as u8)
        .collect();
    (name, body)
}

/// RULE: every repeat of a delete that already took effect — at every working-copy size,
/// in every removal order, at every point in the walk — is the conflict class carrying its
/// one fixed sentence, and removes nothing.
#[tokio::test]
async fn every_repeated_delete_carries_the_same_conflict_sentence() {
    let emulator = Emulator::new();
    let knowledge_base_id = knowledge_base(&emulator, "attachment-delete-idempotence").await;

    // Every refusal of the suite lands here, so the rows also pin the sentence as one that
    // does not vary between them.
    let mut seen: Vec<(String, String)> = Vec::new();

    for held in 1..=4usize {
        for order in [Order::Oldest, Order::Reversed, Order::EveryOther] {
            let case = format!("{held} file(s), removed in {order:?}");
            let message_template_id = message_template(
                &emulator,
                &knowledge_base_id,
                &case,
                CHANNEL_SUBTYPE,
                content_for(CHANNEL_SUBTYPE),
            )
            .await;

            let mut uploaded: Vec<String> = Vec::new();
            for index in 0..held {
                let (name, body) = file(index);
                let reply =
                    upload(&emulator, &knowledge_base_id, &message_template_id, &name, &body).await;
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: the file {name:?} this row needs must be uploaded, got HTTP {} \
                     with body {}",
                    reply.status, reply.body
                );
                uploaded.push(reply.string("/attachment/attachmentId"));
            }

            let mut removed: Vec<String> = Vec::new();
            for step in order.steps(held) {
                let target = uploaded[step].clone();
                let deleted =
                    delete_attachment(&emulator, &knowledge_base_id, &message_template_id, &target)
                        .await;
                assert_eq!(
                    deleted.status, DELETED_STATUS,
                    "case {case:?}: the first delete of the file at index {step} must be served, \
                     got HTTP {} with body {}",
                    deleted.status, deleted.body
                );
                removed.push(target);

                // What the working copy still holds, in upload order, after this step.
                let expected: Vec<String> = uploaded
                    .iter()
                    .filter(|id| !removed.contains(id))
                    .cloned()
                    .collect();

                // Every id already removed, plus one nothing ever held: the repeat is a
                // conflict with the state the template is in NOW, so what the walk has
                // removed so far must make no difference to the answer.
                let mut repeats = removed.clone();
                repeats.push(ABSENT_UUID.to_string());
                for attachment_id in repeats {
                    let refused = delete_attachment(
                        &emulator,
                        &knowledge_base_id,
                        &message_template_id,
                        &attachment_id,
                    )
                    .await;
                    let row =
                        format!("{case}, after {} delete(s), repeat of {attachment_id:?}",
                            removed.len());
                    assert_eq!(
                        refused.status, CONFLICT_STATUS,
                        "case {row:?}: expected HTTP {CONFLICT_STATUS}, got HTTP {} with body {}",
                        refused.status, refused.body
                    );
                    assert!(
                        refused.error_type.contains(CONFLICT_CODE),
                        "case {row:?}: expected the {CONFLICT_CODE} code, got x-amzn-errortype \
                         {:?} with body {}",
                        refused.error_type,
                        refused.body
                    );
                    let message = refused.string("/message");
                    assert_eq!(
                        message, MESSAGE_ATTACHMENT_DELETE_CONFLICT,
                        "case {row:?}: expected the conflict sentence \
                         {MESSAGE_ATTACHMENT_DELETE_CONFLICT:?}, got {message:?}"
                    );
                    assert_ne!(
                        message, MESSAGE_ATTACHMENT_NOT_FOUND,
                        "case {row:?}: the conflict class must not carry the not-found sentence, \
                         got {message:?}"
                    );
                    // Fixed text: nothing the request named is interpolated into it.
                    for named in [
                        attachment_id.as_str(),
                        message_template_id.as_str(),
                        knowledge_base_id.as_str(),
                    ] {
                        assert!(
                            !message.contains(named),
                            "case {row:?}: the sentence must interpolate nothing the request \
                             named, but it carries {named:?}: {message:?}"
                        );
                    }
                    seen.push((row.clone(), message));

                    // A refusal removes nothing: the files the walk has not reached are
                    // still there, in upload order.
                    let after =
                        get_template(&emulator, &knowledge_base_id, &message_template_id).await;
                    assert_eq!(
                        attachment_ids(&after),
                        expected,
                        "case {row:?}: a refused delete must remove nothing, got {:?}",
                        after.field("/messageTemplate/attachments")
                    );
                }
            }

            // The walk emptied the working copy, which is what a read reports.
            let emptied = get_template(&emulator, &knowledge_base_id, &message_template_id).await;
            assert!(
                attachment_ids(&emptied).is_empty(),
                "case {case:?}: every file was deleted, so the read must report none, got {:?}",
                emptied.field("/messageTemplate/attachments")
            );
        }
    }

    // The sentence is one sentence: it did not vary across any row of the walk.
    assert!(
        seen.len() >= 2,
        "case \"the walk\": the rows must have produced several refusals to compare, got {}",
        seen.len()
    );
    let (first_row, first_message) = seen[0].clone();
    for (row, message) in &seen {
        assert_eq!(
            *message, first_message,
            "case {row:?}: every conflict refusal of this operation must read alike, but case \
             {first_row:?} answered {first_message:?} and this one {message:?}"
        );
    }
}
