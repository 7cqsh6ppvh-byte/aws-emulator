// SPDX-License-Identifier: CC0-1.0

//! The tag plane's not-found refusal, driven end to end through every operation that
//! answers it, against the workspace's one reading of that vocabulary.
//!
//! The rule under test: the three ARN-addressed tag operations of this service
//! (`TagResource`, `UntagResource`, `ListTagsForResource`) refuse an ARN that resolves to
//! no email contact with the resource-tagging frontend's own error class and its fixed
//! sentence — the values `service_common::tagging_refusal` states ONCE for every service
//! answering that frontend — carried at the status this service answers a missing resource
//! with. The expected code and sentence are read out of that shared module here rather than
//! transcribed, so the three operations are seen to answer the one reading of the layer and
//! none of them can word a failed lookup its own way.
//!
//! A child module of the `resource_tags` suite rather than a suite of its own, so it drives
//! the same request builders the rest of the tag plane's coverage drives. The `#[path]` in
//! the parent is what points it into `tests/all/resource_tags/`.
//!
//! The table spans the class rather than one call: every tag operation crossed with the
//! ways an ARN of the modelled `EmailContactArn` form can resolve to nothing — an id nothing
//! minted, an id of digits only, a stored contact's ARN under another account, and a contact
//! that was created and then deleted — and, on the other side of the rule, a contact the
//! store does hold, which no tag operation refuses.

use serde_json::Value;
use service_com_amazonaws_notificationscontacts_notificationscontacts::state::{
    TAGGING_NOT_FOUND_CODE, TAGGING_NOT_FOUND_STATUS,
};
use service_common::tagging_refusal::{TAG_NOT_FOUND_ERROR_CODE, TAG_NOT_FOUND_MESSAGE};

use crate::email_contacts::{
    create_ok, delete, emulator, error_code, unknown_arn, Emulator, ACCOUNT,
};
use crate::resource_tag_writes::{tag, untag, TAG_MUTATION_SUCCESS_STATUS};
use crate::resource_tags::{create_tagged, list_tags, pair, tag_map, tags_ok};

/// The `message` an error body states.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a refusal carries a message, got {body:?}"))
}

/// Which operation a row drives: the three that resolve a resource by tag ARN, which is
/// the whole set the one refusal serves.
#[derive(Clone, Copy, Debug)]
enum TagCall {
    List,
    Tag,
    Untag,
}

impl TagCall {
    /// The operation's name, for the case label of every assertion.
    fn name(self) -> &'static str {
        match self {
            Self::List => "ListTagsForResource",
            Self::Tag => "TagResource",
            Self::Untag => "UntagResource",
        }
    }

    /// Drive this operation against `arn` over the wire, with a request every modelled
    /// constraint admits so the only thing that can refuse it is the ARN lookup.
    async fn drive(self, em: &Emulator, arn: &str) -> (u16, Value) {
        match self {
            Self::List => list_tags(em, arn).await,
            Self::Tag => tag(em, arn, &tag_map([pair("team", "infra")])).await,
            Self::Untag => untag(em, arn, &["team".to_string()]).await,
        }
    }
}

/// Every operation the one refusal serves.
const EVERY_TAG_CALL: [TagCall; 3] = [TagCall::List, TagCall::Tag, TagCall::Untag];

/// Every tag operation answers an ARN that resolves to no contact with the shared tagging
/// vocabulary — the frontend's own class and its fixed sentence — at this service's status,
/// and none of those refusals disturbs the contact the store does hold.
#[tokio::test]
async fn every_tag_operation_answers_the_shared_tagging_not_found_vocabulary() {
    let em = emulator();

    let held_tags = tag_map([pair("team", "infra"), pair("env", "prod")]);
    let held = create_tagged(&em, "held", Some(&held_tags)).await;

    let removed = create_ok(&em, "removed", "removed@example.com").await;
    let (deleted_status, deleted_body) = delete(&em, &removed).await;
    assert_eq!(
        deleted_status, 200,
        "deleting the contact a row addresses must succeed, got {deleted_status} / \
         {deleted_body:?}"
    );

    // Rows differ along what the rule generalises over: which well-formed ARN of this
    // service's modelled form the request carries, and why it resolves to nothing.
    let rows: Vec<(&str, String)> = vec![
        ("an id nothing ever minted", unknown_arn('q')),
        ("an id of digits only", unknown_arn('0')),
        (
            "a stored contact's arn under another account",
            held.replace(ACCOUNT, "210987654321"),
        ),
        ("a contact that was created and then deleted", removed),
    ];

    for (what, arn) in &rows {
        for call in EVERY_TAG_CALL {
            let case = format!("{}: {what}", call.name());
            let (status, body) = call.drive(&em, arn).await;
            assert_eq!(
                status, TAGGING_NOT_FOUND_STATUS,
                "case {case:?}: an arn naming nothing must answer \
                 {TAGGING_NOT_FOUND_STATUS}, got {status} / {body:?}"
            );
            assert_eq!(
                error_code(&body),
                TAG_NOT_FOUND_ERROR_CODE,
                "case {case:?}: expected the shared tagging class \
                 {TAG_NOT_FOUND_ERROR_CODE}, got {body:?}"
            );
            let stated = message(&body);
            assert_eq!(
                stated, TAG_NOT_FOUND_MESSAGE,
                "case {case:?}: expected the shared sentence {TAG_NOT_FOUND_MESSAGE:?}, got \
                 {stated:?}"
            );
            assert!(
                !stated.contains(arn.as_str()),
                "case {case:?}: that sentence is fixed text, so it states no arn, got \
                 {stated:?}"
            );
        }
    }

    // Nothing a refusal touched reached the store: the one contact the store holds still
    // carries exactly the tags its create supplied.
    let got = tags_ok(&em, &held).await;
    assert_eq!(
        got, held_tags,
        "case \"after the refusals\": a refused tag call must change nothing, got {got:?}"
    );
}

/// The other side of the rule: a contact the store holds is refused by no tag operation, so
/// the vocabulary above is what the lookup answers and not what the plane answers always.
#[tokio::test]
async fn a_contact_the_store_holds_is_refused_by_no_tag_operation() {
    let em = emulator();
    let arn = create_tagged(&em, "held", Some(&tag_map([pair("team", "infra")]))).await;

    for call in EVERY_TAG_CALL {
        let case = call.name();
        let (status, body) = call.drive(&em, &arn).await;
        let expected = match call {
            TagCall::List => 200,
            TagCall::Tag | TagCall::Untag => TAG_MUTATION_SUCCESS_STATUS,
        };
        assert_eq!(
            status, expected,
            "case {case:?}: a contact the store holds must answer {expected}, got {status} / \
             {body:?}"
        );
    }
}

/// The crate states the tag plane's class through the shared reading, and keeps only the
/// status of its own — the one value the shared module leaves to the serving service.
#[test]
fn the_crate_names_the_shared_vocabulary_and_keeps_its_own_status() {
    assert_eq!(
        TAGGING_NOT_FOUND_CODE, TAG_NOT_FOUND_ERROR_CODE,
        "the tag plane's class must be the shared reading's, got \
         {TAGGING_NOT_FOUND_CODE:?} against {TAG_NOT_FOUND_ERROR_CODE:?}"
    );
    assert_eq!(
        TAGGING_NOT_FOUND_STATUS, 404,
        "this service answers a missing resource with 404, got {TAGGING_NOT_FOUND_STATUS}"
    );
}
