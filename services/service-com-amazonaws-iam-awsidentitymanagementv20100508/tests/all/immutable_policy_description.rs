// SPDX-License-Identifier: CC0-1.0

//! What every reader of a MANAGED POLICY publishes for the description its create assigned,
//! end to end over the awsQuery wire.
//!
//! RULE: a managed policy's description is assigned once — "a friendly description of the
//! policy … the policy description is immutable. After a value is assigned, it cannot be
//! changed" (`CreatePolicy$Description`, `policyDescriptionType` @length 0..1000) — so the
//! account holds a description only as TEXT: a create that carried no description member, and
//! one that carried a member with no text in it, both leave the policy undescribed, and every
//! reader of the record omits the member. Where text was assigned, the member is published
//! carrying exactly that text, which is what makes its presence the one signal that a policy
//! has a description at all: "this element is included in the response to the GetPolicy
//! operation. It is not included in the response to the ListPolicies operation"
//! (`Policy$Description`).
//!
//! Why the wire form matters: in the awsQuery/XML protocol an absent member and one
//! serialized as `<Description></Description>` decode differently, so a client that branches
//! on whether a policy HAS a description — to decide whether to carry one into the next write,
//! or to diff what it asked for against what the account holds — reads an always-present empty
//! element as a description that was never assigned, and reports drift on every reconciliation.
//!
//! The suites are TABLES whose rows differ along what the rule generalises over: what the
//! create carried for the member (no member, no text, blank text, one character, a sentence,
//! and the longest text the member admits), the reader the policy is read back through, and —
//! for the second suite — what else happened to the policy between the create and the read (a
//! tag change, a new default version), since neither of those assigns a description.
//!
//! `tests/all/entity_description_absence.rs` spans the entity KINDS a description is carried
//! by, where a role's — which `UpdateRoleDescription` can replace — keeps the empty text a
//! write leaves behind. This suite is the managed policy's own axis: the text assigned, and
//! every reader of the one record.
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s and `optional` (a member asserted
//! ABSENT) is `tests/all/role_lifecycle.rs`'s.

use smithy_server_runtime::MultiServiceRouter;

use crate::role_lifecycle::optional;
use crate::user_lifecycle::{call, element, router};

/// The document every policy this suite creates carries.
const POLICY_DOCUMENT: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:GetObject","Resource":"*"}]}"#;

/// A second document, for the row that adds a version after the create.
const OTHER_DOCUMENT: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:PutObject","Resource":"*"}]}"#;

/// The longest text `policyDescriptionType` admits (@length 0..1000), built rather than
/// written out.
fn longest_description() -> String {
    "d".repeat(1000)
}

/// One create's description: what the request carries for the member (`None` being a request
/// carrying no member at all) and what every reader of the policy must then publish.
struct Assigned {
    case: &'static str,
    supplied: Option<String>,
    reported: Option<String>,
}

/// Rows spanning what a create assigns: nothing at all, no text, and the texts that are
/// descriptions.
fn assigned() -> Vec<Assigned> {
    vec![
        Assigned {
            case: "no Description member at all",
            supplied: None,
            reported: None,
        },
        Assigned {
            case: "a Description member with no text in it",
            supplied: Some(String::new()),
            reported: None,
        },
        Assigned {
            case: "a single blank character, which is text",
            supplied: Some(" ".to_string()),
            reported: Some(" ".to_string()),
        },
        Assigned {
            case: "a single character",
            supplied: Some("x".to_string()),
            reported: Some("x".to_string()),
        },
        Assigned {
            case: "a sentence",
            supplied: Some("Grants access to production DynamoDB tables.".to_string()),
            reported: Some("Grants access to production DynamoDB tables.".to_string()),
        },
        Assigned {
            case: "the longest text the member admits",
            supplied: Some(longest_description()),
            reported: Some(longest_description()),
        },
    ]
}

/// One call that must be served, answering its body.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must succeed, got {status}: {body}"
    );
    body
}

/// Create one policy named `policy_name` carrying `supplied` as its description, answering the
/// create's own response.
async fn create_policy(
    router: &MultiServiceRouter,
    case: &str,
    policy_name: &str,
    supplied: Option<&str>,
) -> String {
    let mut params = vec![
        ("PolicyName", policy_name),
        ("PolicyDocument", POLICY_DOCUMENT),
    ];
    if let Some(supplied) = supplied {
        params.push(("Description", supplied));
    }
    served(router, case, "CreatePolicy", &params).await
}

/// Assert that `body` publishes the description `expected`: the member carrying exactly that
/// text, and NO member at all for `None` — asserted on the decoded value and on the wire form,
/// since an empty element is the form this rule is about.
fn assert_publishes(case: &str, reader: &str, body: &str, expected: Option<&str>) {
    let reported = optional(body, "Description");
    assert_eq!(
        reported.as_deref(),
        expected,
        "case {case:?}: expected {reader} to publish the description {expected:?}, got \
         {reported:?}: {body}"
    );
    if expected.is_none() {
        assert!(
            !body.contains("<Description"),
            "case {case:?}: expected {reader} to carry no <Description> element at all, got \
             {body}"
        );
    }
}

/// RULE: the create's own response and every reader of the record it persisted publish the
/// text the create assigned, and carry no `Description` member where it assigned none — which
/// a member with no text in it is.
#[tokio::test]
async fn every_reader_publishes_only_a_description_that_was_assigned() {
    for row in assigned() {
        // One account per row, holding exactly ONE policy, so a member a reader publishes is
        // this policy's and no other entity's.
        let router = router();
        let created = create_policy(&router, row.case, "assigned", row.supplied.as_deref()).await;
        assert_publishes(row.case, "CreatePolicy", &created, row.reported.as_deref());
        let arn = element(&created, "Arn");

        // Every reader of the same record that publishes the member at all: the policy's own
        // read and the account-wide authorization report. A listing publishes "a subset of the
        // available attributes" and carries no description at all, which the suite below
        // asserts.
        for (reader, params) in [
            ("GetPolicy", vec![("PolicyArn", arn.as_str())]),
            (
                "GetAccountAuthorizationDetails",
                vec![("Filter.member.1", "LocalManagedPolicy")],
            ),
        ] {
            let body = served(&router, row.case, reader, &params).await;
            assert_publishes(row.case, reader, &body, row.reported.as_deref());
        }

        // The listing of the same policy carries no description whatever the create assigned:
        // "it is not included in the response to the ListPolicies operation"
        // (`Policy$Description`).
        let listed = served(&router, row.case, "ListPolicies", &[("Scope", "Local")]).await;
        assert!(
            !listed.contains("<Description"),
            "case {:?}: expected ListPolicies to carry no <Description> element, got {listed}",
            row.case
        );
    }
}

/// RULE held over the policy's whole life: nothing other than the create assigns a
/// description, so a read after a tag change and after a new default version publishes exactly
/// what the create assigned — no member where it assigned none.
#[tokio::test]
async fn a_later_write_assigns_no_description() {
    for row in assigned() {
        let router = router();
        let created = create_policy(&router, row.case, "rewritten", row.supplied.as_deref()).await;
        let arn = element(&created, "Arn");

        // Two writes on the same policy, neither of which carries a description: its tags and
        // a second version made the default.
        served(
            &router,
            row.case,
            "TagPolicy",
            &[
                ("PolicyArn", arn.as_str()),
                ("Tags.member.1.Key", "team"),
                ("Tags.member.1.Value", "payments"),
            ],
        )
        .await;
        served(
            &router,
            row.case,
            "CreatePolicyVersion",
            &[
                ("PolicyArn", arn.as_str()),
                ("PolicyDocument", OTHER_DOCUMENT),
                ("SetAsDefault", "true"),
            ],
        )
        .await;

        let read = served(
            &router,
            row.case,
            "GetPolicy",
            &[("PolicyArn", arn.as_str())],
        )
        .await;
        assert_publishes(row.case, "GetPolicy", &read, row.reported.as_deref());
    }
}
