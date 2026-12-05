// SPDX-License-Identifier: CC0-1.0

//! A stack addressed by the `StackId` of a COMPLETED DELETION, end to end over the awsQuery
//! wire.
//!
//! RULE: a deleted stack stays addressable by its own `StackId` ("information for stacks that
//! have been deleted is kept"), while its NAME addresses only a live stack — so an operation
//! that would deploy a new configuration onto the stack that id names is refused on the STATUS
//! that stack is in (`Stack:<stackId> is in DELETE_COMPLETE state and can not be updated.`),
//! never as a stack that does not exist. That keeps the refusal consistent with what the reads
//! of the same id answer, and lets a client that kept the id tell "this stack was deleted"
//! from "this id was never a stack".
//!
//! The rows span what the rule generalises over: WHICH operation deploys the configuration
//! (`UpdateStack`, and the UPDATE change set `CreateChangeSet` plans, which is the plan of
//! that same update), and how the stack is ADDRESSED — the deleted stack's id, the reused name
//! (which addresses the live successor and is accepted), and a well-formed id that was never a
//! stack at all (which really does not exist).

use serde_json::json;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::stack_lifecycle::{
    call, create_stack, member, router, settled_stack, xml_text, ACCOUNT_ID, REGION,
};

/// The name both the deleted stack and its successor are created under: a name is free again
/// once the stack holding it is gone.
const REUSED: &str = "deleted-id-reused";

/// A template with one topic, under the display name a revision states.
fn revision(display: &str) -> String {
    json!({
        "Resources": {
            "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"DisplayName": display}},
        },
    })
    .to_string()
}

/// How CloudFormation refuses a deploy onto a stack whose status does not take one, spelled
/// out here rather than taken from the implementation.
fn cannot_be_updated(stack_id: &str, state: &str) -> String {
    format!("Stack:{stack_id} is in {state} state and can not be updated.")
}

/// ...and how it refuses an identifier it resolves no stack for at all.
fn does_not_exist(name_or_id: &str) -> String {
    format!("Stack [{name_or_id}] does not exist")
}

/// A well-formed stack id of this account and Region that was never a stack.
fn never_a_stack() -> String {
    format!(
        "arn:aws:cloudformation:{REGION}:{ACCOUNT_ID}:stack/never-a-stack/\
         00000000-0000-0000-0000-000000000000"
    )
}

/// The refusal one call answered, as the pair a client branches on.
fn refusal(body: &str) -> (String, String) {
    (
        xml_text(body, "Code").unwrap_or_default(),
        xml_text(body, "Message").unwrap_or_default(),
    )
}

#[tokio::test]
async fn a_deploy_addressed_by_a_deleted_stacks_id_is_refused_on_its_status() {
    let case = "the deleted stack's own id, after its name was reused";
    let router = router();

    // The stack that is deleted, whose id the client keeps.
    let (code, body) = create_stack(&router, REUSED, &revision("first"), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must be accepted, got {code} {body}"
    );
    let deleted_id = xml_text(&body, "StackId").unwrap_or_default();
    assert!(
        deleted_id.contains(ACCOUNT_ID),
        "case {case:?}: expected the stack's own id, got {deleted_id:?}"
    );
    let settled = settled_stack(&router, case, REUSED).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the stack must complete before it is deleted, got {settled}"
    );
    let (code, body) = call(&router, "DeleteStack", &[member("StackName", REUSED)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DeleteStack must be accepted, got {code} {body}"
    );
    let deleted = settled_stack(&router, case, &deleted_id).await;
    assert_eq!(
        xml_text(&deleted, "StackStatus").as_deref(),
        Some(status::DELETE_COMPLETE),
        "case {case:?}: the deleted stack must still READ by its id, got {deleted}"
    );

    // ...and the name it held is free: the successor takes it, which is the case where the two
    // answers must not be confused.
    let (code, body) = create_stack(&router, REUSED, &revision("second"), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the successor's create must be accepted, got {code} {body}"
    );
    let successor_id = xml_text(&body, "StackId").unwrap_or_default();
    assert_ne!(
        successor_id, deleted_id,
        "case {case:?}: the successor must be a stack of its own"
    );
    let settled = settled_stack(&router, case, REUSED).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the successor must complete, got {settled}"
    );

    // Each row: how the stack is addressed, and the refusal (if any) each deploying operation
    // answers for it.
    let deleted_state = cannot_be_updated(&deleted_id, status::DELETE_COMPLETE);
    let unknown = never_a_stack();
    let rows: [(&str, &str, Option<&str>); 3] = [
        (
            "the deleted stack's id",
            deleted_id.as_str(),
            Some(deleted_state.as_str()),
        ),
        ("the reused NAME, which the successor holds", REUSED, None),
        (
            "an id that was never a stack",
            unknown.as_str(),
            Some(&does_not_exist(&unknown)),
        ),
    ];
    for (addressed, name_or_id, refused) in rows {
        // `UpdateStack` deploys the configuration...
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", name_or_id),
                member("TemplateBody", &revision("third")),
            ],
        )
        .await;
        match refused {
            Some(message) => {
                assert_eq!(
                    code, 400,
                    "case {addressed:?}: UpdateStack must be refused, got {code} {body}"
                );
                assert_eq!(
                    refusal(&body),
                    ("ValidationError".to_string(), message.to_string()),
                    "case {addressed:?}: expected UpdateStack to answer {message:?}, got {body}"
                );
            }
            None => {
                assert_eq!(
                    code, 200,
                    "case {addressed:?}: UpdateStack on the live successor must be accepted, \
                     got {code} {body}"
                );
                let settled = settled_stack(&router, addressed, REUSED).await;
                assert_eq!(
                    xml_text(&settled, "StackStatus").as_deref(),
                    Some(status::UPDATE_COMPLETE),
                    "case {addressed:?}: the successor's update must complete, got {settled}"
                );
            }
        }

        // ...and an UPDATE change set is the PLAN of that same deploy, so it is refused in the
        // same words.
        let (code, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", name_or_id),
                member("ChangeSetName", "deleted-id-plan"),
                member("ChangeSetType", "UPDATE"),
                member("TemplateBody", &revision("fourth")),
            ],
        )
        .await;
        match refused {
            Some(message) => {
                assert_eq!(
                    code, 400,
                    "case {addressed:?}: CreateChangeSet must be refused, got {code} {body}"
                );
                assert_eq!(
                    refusal(&body),
                    ("ValidationError".to_string(), message.to_string()),
                    "case {addressed:?}: expected CreateChangeSet to answer {message:?}, got \
                     {body}"
                );
            }
            None => {
                assert_eq!(
                    code, 200,
                    "case {addressed:?}: CreateChangeSet on the live successor must be \
                     accepted, got {code} {body}"
                );
            }
        }
    }

    // The deleted stack is untouched by any of it: it still reads by its id, in the state its
    // deletion left it.
    let deleted = settled_stack(&router, case, &deleted_id).await;
    assert_eq!(
        xml_text(&deleted, "StackStatus").as_deref(),
        Some(status::DELETE_COMPLETE),
        "case {case:?}: the deleted stack must still read DELETE_COMPLETE, got {deleted}"
    );
}
