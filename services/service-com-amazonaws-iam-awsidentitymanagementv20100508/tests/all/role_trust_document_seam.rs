// SPDX-License-Identifier: CC0-1.0

//! The SEAM between what a write of a role's trust policy ANSWERS and what the account HOLDS for
//! it, taken end to end over the awsQuery wire.
//!
//! The two texts are not the same. A create "restates" the document the request carried, while
//! the account holds IAM's own writing of that policy — compact, and with the policy's elements
//! in the order a held policy states them — so a client that compares the create's answer with a
//! later read sees the rendering rather than its own bytes, and every later read agrees with
//! every other. `tests/all/trust_policy_element_order.rs` drives the ORDER half of that rule
//! over the table of documents it generalises over, and
//! `tests/all/role_trust_document_forms.rs` drives the rendering half; what this file adds is the
//! one end-to-end walk of the seam: one write, then each reader.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour of a document the write operation PERSISTED. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns.

use crate::user_lifecycle::{account_id, call, document_element, router};

/// RULE: `CreateRole` answers with the document the request carried, and every read of the role
/// reports what the account holds for it — the same policy, written compact and with its
/// elements in the held order.
#[tokio::test]
async fn a_create_restates_the_request_and_every_read_reports_the_held_document() {
    let router = router();
    // Submitted with its members in alphabetical order — the order a serializer that sorts its
    // keys writes them in — spaced, and with `Version` last.
    let submitted = format!(
        "{{\"Statement\": [{{\"Action\": \"sts:AssumeRole\", \"Effect\": \"Allow\", \
         \"Principal\": {{\"AWS\": \"arn:aws:iam::{}:root\"}}, \"Sid\": \"\"}}], \
         \"Version\": \"2012-10-17\"}}",
        account_id()
    );
    // Held: compact, `Version` first, and the statement's elements in the order a held policy
    // states them.
    let held = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Sid":"","Effect":"Allow","Principal":{{"AWS":"arn:aws:iam::{}:root"}},"Action":"sts:AssumeRole"}}]}}"#,
        account_id()
    );

    let (status, body) = call(
        &router,
        "CreateRole",
        &[
            ("RoleName", "held-document-seam"),
            ("AssumeRolePolicyDocument", &submitted),
            ("Path", "/seam/"),
        ],
    )
    .await;
    assert_eq!(status, 200, "expected the role to be created, got {body}");
    let created = document_element(&body, "AssumeRolePolicyDocument");
    assert_eq!(
        created, submitted,
        "case \"the create restates the request\": expected {submitted:?}, got {created:?}"
    );

    let (status, body) = call(&router, "GetRole", &[("RoleName", "held-document-seam")]).await;
    assert_eq!(status, 200, "expected the role to be reported, got {body}");
    let read = document_element(&body, "AssumeRolePolicyDocument");
    assert_eq!(
        read, held,
        "case \"GetRole reports the held document\": expected {held:?}, got {read:?}"
    );

    // The same document, through the listing of the account's roles.
    let (status, body) = call(&router, "ListRoles", &[("PathPrefix", "/seam/")]).await;
    assert_eq!(status, 200, "expected the role to be listed, got {body}");
    let listed = document_element(&body, "AssumeRolePolicyDocument");
    assert_eq!(
        listed, held,
        "case \"ListRoles reports the held document\": expected {held:?}, got {listed:?}"
    );
}
