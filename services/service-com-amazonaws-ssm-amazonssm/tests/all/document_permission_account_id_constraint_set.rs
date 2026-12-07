// SPDX-License-Identifier: CC0-1.0

//! The constraint set a refusal of an ACCOUNT ID states, end to end.
//!
//! RULE: a clause stated at a list of account ids nests the WHOLE set the live service holds
//! an account id to — the ceiling of twelve characters, the floor beneath it and the
//! expression the service publishes, in that order — rather than only the constraint this
//! checkout's model happens to declare. The set belongs to the account id, so the same three
//! requirements are nested whichever account list carried the value, however many of its
//! elements are outside the form, and whatever way a value is outside it. The clause QUOTES
//! the collection: the account list as the request carried it (recorded behaviour, corpus
//! `simparity-behavioral-aws-v1`, check `ssm.modify-document-permission-validation-rejected`),
//! where a clause about a member of this operation states no value at all — the value half of
//! a member's clause and the collection a grouped clause is stated at are two different
//! halves.
//!
//! This is the collection-grouping rule of `all/constraint_set_refusal_wording` applied to
//! the one shape of this service whose published set the model under-declares at a
//! COLLECTION member: `AccountId` carries a `@pattern` and nothing else
//! (`smithy_query(query="shape",shape="AccountId")`), and `AccountIdList` is carried by
//! `ModifyDocumentPermission`'s two account lists and by no other input member of this model
//! (`smithy_query(query="operation",operation="ModifyDocumentPermission,DescribeDocumentPermission")`,
//! where the describe carries it in its OUTPUT alone).
//!
//! A second test holds the other direction: every account id the set admits reaches the
//! handler, so stating more requirements never refuses a value the service accepts.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.

use serde_json::{json, Value};

use crate::constraint_set_refusal_wording::{
    at_least, at_most, clause, detected, element_set, pattern, refusal, valueless_clause,
};
use crate::parameter_store::{call, error_code, error_message, router};

/// The one `DocumentPermissionType` value the model declares
/// (`smithy_query(query="shape",shape="DocumentPermissionType")`).
const SHARE: &str = "Share";

/// A document name no Region of this emulator holds, so a call the boundary does not refuse
/// reaches the handler and is answered by the operation's own modelled error.
const UNKNOWN_DOCUMENT: &str = "NotADocumentOfThisRegion";

/// The modelled error that name is answered with
/// (`smithy_query(query="operation",operation="ModifyDocumentPermission")`).
const UNKNOWN_DOCUMENT_ERROR: &str = "InvalidDocument";

/// An account id of the twelve digits the expression spells.
const ACCOUNT: &str = "111122223333";

/// The expression the service publishes for an account id: the model's text
/// (`^(?i)all|[0-9]{12}$`) without the whole-value pair it wraps the published expression in.
const ACCOUNT_ID_EXPRESSION: &str = "(?i)all|[0-9]{12}";

/// The element set stated at a list of account ids: the ceiling the service holds an id to,
/// the floor beneath it, and the expression it publishes.
fn account_id_element_set() -> String {
    element_set(&[at_most(12), at_least(0), pattern(ACCOUNT_ID_EXPRESSION)])
}

/// The body of a `ModifyDocumentPermission` carrying `member` as its only account list.
fn sharing(member: &str, ids: &[&str]) -> Value {
    json!({ "Name": UNKNOWN_DOCUMENT, "PermissionType": SHARE, member: ids })
}

/// RULE: the whole set is nested in ONE clause at the account list, over both members and
/// over the ways a value can be outside the published form.
#[tokio::test]
async fn an_account_list_states_the_whole_published_set() {
    // (case, the member the call carries, the ids it carries)
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        (
            "too few digits to be an account id",
            "AccountIdsToAdd",
            vec!["123"],
        ),
        ("a value of no digits at all", "AccountIdsToAdd", vec!["nope"]),
        (
            // The set belongs to the account id, not to the member that carried it.
            "the same value on the list that WITHDRAWS a share",
            "AccountIdsToRemove",
            vec!["123"],
        ),
        (
            "two offending ids, which are still one validation error",
            "AccountIdsToAdd",
            vec!["123", "456"],
        ),
        (
            "a list whose FIRST id is an account id and whose second is not",
            "AccountIdsToAdd",
            vec![ACCOUNT, "12"],
        ),
        (
            // Past the ceiling as well as outside the expression: the nested set is the
            // shape's whole set either way, so the clause is the same one.
            "a value longer than the ceiling and outside the expression",
            "AccountIdsToRemove",
            vec!["1234-5678-901"],
        ),
        (
            "an empty id beside a good one",
            "AccountIdsToAdd",
            vec![ACCOUNT, ""],
        ),
    ];

    for (case, member, ids) in cases {
        let stated = refusal(case, "ModifyDocumentPermission", &sharing(member, &ids)).await;
        let path = if member == "AccountIdsToAdd" {
            "accountIdsToAdd"
        } else {
            "accountIdsToRemove"
        };
        // The collection as a clause quotes one: the elements the request carried, in order.
        let quoted = format!("[{}]", ids.join(", "));
        let expected = detected(&[clause(&quoted, path, &account_id_element_set())]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains(".member'"),
            "case {case:?}: a grouped clause names the account list, not an element, got \
             {stated:?}"
        );
    }
}

/// RULE, the two halves apart: the GROUPED clause of this operation quotes the collection,
/// while a clause about a member of it — the account list's own published count, and the
/// shared version it carries — states no value at all.
///
/// The rows differ along which member is broken and along the constraint class it broke, so
/// the two halves are pinned against each other on one operation rather than on one request.
#[tokio::test]
async fn a_member_clause_of_the_same_call_states_no_value() {
    // The published ceiling of an account list (`smithy_query(query="shape",
    // shape="AccountIdList")`: `length 0..20`).
    const MAX_ACCOUNT_IDS: usize = 20;

    // (case, the body the call carries, the clause the refusal states)
    let cases: Vec<(&str, Value, String)> = vec![
        (
            "the account list past its published count",
            json!({
                "Name": UNKNOWN_DOCUMENT,
                "PermissionType": SHARE,
                "AccountIdsToRemove": vec![ACCOUNT; MAX_ACCOUNT_IDS + 1],
            }),
            valueless_clause(
                "accountIdsToRemove",
                &format!("Member must have length less than or equal to {MAX_ACCOUNT_IDS}"),
            ),
        ),
        (
            "the shared version the call names, outside its expression",
            json!({
                "Name": UNKNOWN_DOCUMENT,
                "PermissionType": SHARE,
                "SharedDocumentVersion": "7",
            }),
            valueless_clause(
                "sharedDocumentVersion",
                &pattern("([$]LATEST|[$]DEFAULT|[$]ALL)"),
            ),
        ),
    ];

    for (case, body, expected) in cases {
        let stated = refusal(case, "ModifyDocumentPermission", &body).await;
        let expected = detected(&[expected]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// The other direction: every account id the stated set ADMITS reaches the handler, which
/// answers the operation's own modelled error for a document no Region holds — so stating
/// three requirements where the model declares one refuses nothing new.
#[tokio::test]
async fn an_account_id_the_set_admits_is_not_refused_at_the_boundary() {
    let router = router();

    // (case, the member the call carries, the ids it carries)
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("the twelve digits of an account id", "AccountIdsToAdd", vec![ACCOUNT]),
        (
            "the public alternative, spelled the way the model documents it",
            "AccountIdsToAdd",
            vec!["All"],
        ),
        (
            // The expression is case-insensitive, so every spelling of it is admitted.
            "the public alternative in lower case",
            "AccountIdsToRemove",
            vec!["all"],
        ),
        (
            "the public alternative in upper case",
            "AccountIdsToAdd",
            vec!["ALL"],
        ),
        (
            "a list of several account ids, at the ceiling's length",
            "AccountIdsToRemove",
            vec![ACCOUNT, "444455556666"],
        ),
    ];

    for (case, member, ids) in cases {
        let (status, response) = call(&router, "ModifyDocumentPermission", &sharing(member, &ids))
            .await;
        let stated = error_code(&response);
        assert_ne!(
            stated, "ValidationException",
            "case {case:?}: an account id the stated set admits is not refused at the \
             boundary, got {status} {}",
            error_message(&response)
        );
        assert_eq!(
            stated, UNKNOWN_DOCUMENT_ERROR,
            "case {case:?}: expected the operation's own {UNKNOWN_DOCUMENT_ERROR}, got \
             {status} {response}"
        );
    }
}
