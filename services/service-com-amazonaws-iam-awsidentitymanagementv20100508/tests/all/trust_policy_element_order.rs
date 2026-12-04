// SPDX-License-Identifier: CC0-1.0

//! The ORDER the elements of a role's trust policy stand in once the account holds it, end to
//! end over the awsQuery wire.
//!
//! A policy document is handed over as a string, so its JSON members arrive in whatever order
//! the caller's serializer wrote them. What the account HOLDS is IAM's own writing of that
//! policy: the whitespace between the JSON tokens dropped, and the policy's elements in the
//! order a held policy states them — `Version`, `Id`, `Statement`, and inside a statement its
//! `Sid`, then the `Effect`, the `Principal` it names (or the `NotPrincipal` it excludes), the
//! `Action` it covers, the `Resource` it is taken against and the `Condition` it holds under.
//! Every read of the role reports that text (`GetRole`, `ListRoles`, and the roles an
//! instance-profile read embeds), so two callers that submit the same policy with their members
//! in different orders read back one text and a client may hash or diff what it read.
//!
//! RECORDED behaviour (the wire corpus `simparity-wire-aws-v1`, the role and instance-profile
//! fixtures): a role created from a trust document whose statement arrived with its members
//! alphabetised is read back with them in the order above, while the create's own answer
//! restates the submitted text — `tests/all/role_trust_document_forms.rs` owns that half of the
//! rule and `tests/all/role_trust_document_seam.rs` walks the seam between the two.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: how far the
//! submitted order is from the held one, which elements the statement carries, which spelling of
//! the principal and action elements it uses, how many statements the document holds, how the
//! document is laid out, and whether `Statement` is a list or the single object the grammar
//! admits. Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour of a document the write operations PERSISTED; the awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns, and a reported document is read through the runtime's own
//! URI decoder.

use crate::user_lifecycle::{account_id, call, document_element, document_elements, router};

/// The path this suite's roles live under, so a listing selects exactly them.
const FIXTURE_PATH: &str = "/element-order/";

/// One submitted trust document and the text the account holds for it.
struct OrderRow {
    case: &'static str,
    /// What the request carries.
    submitted: String,
    /// What the account holds, which every read of the role reports.
    held: String,
}

/// The rows the rule is asserted over.
fn rows() -> Vec<OrderRow> {
    let own = account_id();
    vec![
        OrderRow {
            case: "the alphabetical order a key-sorting serializer writes, spaced",
            submitted: format!(
                "{{\"Statement\": [{{\"Action\": \"sts:AssumeRole\", \"Effect\": \"Allow\", \
                 \"Principal\": {{\"AWS\": \"arn:aws:iam::{own}:root\"}}, \"Sid\": \"\"}}], \
                 \"Version\": \"2012-10-17\"}}"
            ),
            held: format!(
                r#"{{"Version":"2012-10-17","Statement":[{{"Sid":"","Effect":"Allow","Principal":{{"AWS":"arn:aws:iam::{own}:root"}},"Action":"sts:AssumeRole"}}]}}"#
            ),
        },
        OrderRow {
            case: "a document already in the held order, which is stored as it stands",
            submitted: r#"{"Version":"2012-10-17","Statement":[{"Sid":"held","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Sid":"held","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#.to_string(),
        },
        OrderRow {
            case: "the elements written backwards, with a condition and the document's Id",
            submitted: r#"{"Statement":[{"Condition":{"StringEquals":{"sts:ExternalId":"a+b 100%"}},"Action":"sts:AssumeRole","Principal":{"Service":"lambda.amazonaws.com"},"Effect":"Allow","Sid":"back"}],"Id":"trust-1","Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Id":"trust-1","Statement":[{"Sid":"back","Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole","Condition":{"StringEquals":{"sts:ExternalId":"a+b 100%"}}}]}"#.to_string(),
        },
        OrderRow {
            // `policyDocumentType` is `@pattern ^[\u0009\u000A\u000D\u0020-\u00FF]+$`
            // (`smithy_query(query="shape",shape="policyDocumentType")`), so the tab and the
            // line feed are part of what a caller may submit.
            case: "indented over several lines, with its statement's members out of order",
            submitted: "{\n\t\"Statement\": [\n\t\t{\n\t\t\t\"Action\": \"sts:AssumeRole\",\n\t\t\t\"Principal\": {\"Service\": \"ec2.amazonaws.com\"},\n\t\t\t\"Effect\": \"Allow\"\n\t\t}\n\t],\n\t\"Version\": \"2012-10-17\"\n}".to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#.to_string(),
        },
        OrderRow {
            case: "the complement spellings stand where the elements they complement do",
            submitted: r#"{"Statement":[{"NotAction":"sts:TagSession","NotPrincipal":{"Service":"ec2.amazonaws.com"},"Effect":"Deny","Sid":"not"}],"Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Sid":"not","Effect":"Deny","NotPrincipal":{"Service":"ec2.amazonaws.com"},"NotAction":"sts:TagSession"}]}"#.to_string(),
        },
        OrderRow {
            case: "two statements keep the order the list holds them in, each ordered in itself",
            submitted: r#"{"Statement":[{"Action":"sts:AssumeRole","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Sid":"first"},{"Principal":{"Service":"lambda.amazonaws.com"},"Sid":"second","Action":"sts:TagSession","Effect":"Allow"}],"Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Sid":"first","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"},{"Sid":"second","Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:TagSession"}]}"#.to_string(),
        },
        OrderRow {
            case: "the single statement the grammar states as an object is ordered too",
            submitted: r#"{"Statement":{"Action":"sts:AssumeRole","Principal":{"Service":"ec2.amazonaws.com"},"Effect":"Allow"},"Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}}"#.to_string(),
        },
        OrderRow {
            case: "an element no held order names keeps its place after the ones they name",
            submitted: r#"{"Statement":[{"Comment":"why this trust exists","Action":"sts:AssumeRole","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"}}],"Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole","Comment":"why this trust exists"}]}"#.to_string(),
        },
        OrderRow {
            case: "a one-element list is written as its string, and the element still moves",
            submitted: r#"{"Statement":[{"Action":["sts:AssumeRole"],"Principal":{"Service":["ec2.amazonaws.com"]},"Effect":"Allow"}],"Version":"2012-10-17"}"#.to_string(),
            held: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#.to_string(),
        },
        OrderRow {
            case: "an account named by its id alone, written as its root-user ARN, out of order",
            submitted: format!(
                r#"{{"Statement":[{{"Action":["sts:AssumeRole","sts:TagSession"],"Principal":{{"AWS":"{own}"}},"Effect":"Allow"}}],"Version":"2012-10-17"}}"#
            ),
            held: format!(
                r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"AWS":"arn:aws:iam::{own}:root"}},"Action":["sts:AssumeRole","sts:TagSession"]}}]}}"#
            ),
        },
    ]
}

/// The role holding row `index`'s document.
fn role_name(index: usize) -> String {
    format!("ElementOrder{index}")
}

/// RULE: every read of a role reports the document the account holds — the policy with its
/// elements in the order a held policy states them — whichever order the request wrote them in.
#[tokio::test]
async fn a_read_reports_the_trust_policy_with_its_elements_in_the_held_order() {
    let router = router();
    let rows = rows();
    for (index, row) in rows.iter().enumerate() {
        let role = role_name(index);
        let (status, body) = call(
            &router,
            "CreateRole",
            &[
                ("RoleName", &role),
                ("Path", FIXTURE_PATH),
                ("AssumeRolePolicyDocument", &row.submitted),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateRole must succeed, got {status}: {body}",
            row.case
        );

        let (status, read) = call(&router, "GetRole", &[("RoleName", &role)]).await;
        assert_eq!(
            status, 200,
            "case {:?}: GetRole must succeed, got {status}: {read}",
            row.case
        );
        let reported = document_element(&read, "AssumeRolePolicyDocument");
        assert_eq!(
            reported, row.held,
            "case {:?}: expected GetRole to report {:?}, got {reported:?}",
            row.case, row.held
        );
    }

    // The same text through the listing of the account's roles, so one reader cannot report an
    // order another does not.
    let (status, body) = call(
        &router,
        "ListRoles",
        &[("PathPrefix", FIXTURE_PATH), ("MaxItems", "1000")],
    )
    .await;
    assert_eq!(status, 200, "ListRoles must succeed, got {status}: {body}");
    let listed = document_elements(&body, "AssumeRolePolicyDocument");
    for row in &rows {
        assert!(
            listed.contains(&row.held),
            "case {:?}: expected the listing to report {:?}, got {listed:?}",
            row.case, row.held
        );
    }
}

/// RULE: the other writer of the member holds the document the same way, and the held text is a
/// FIXED POINT — writing back what a read reported stores the same text again, so a client that
/// copies a trust policy from one read into the next write sees no drift.
#[tokio::test]
async fn an_update_holds_the_same_order_and_the_held_text_is_a_fixed_point() {
    let router = router();
    let role = "ElementOrderUpdated";
    let (status, body) = call(
        &router,
        "CreateRole",
        &[
            ("RoleName", role),
            ("Path", FIXTURE_PATH),
            (
                "AssumeRolePolicyDocument",
                r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
            ),
        ],
    )
    .await;
    assert_eq!(status, 200, "the fixture create must succeed: {body}");

    for row in rows() {
        let (status, body) = call(
            &router,
            "UpdateAssumeRolePolicy",
            &[("RoleName", role), ("PolicyDocument", &row.submitted)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: UpdateAssumeRolePolicy must succeed, got {status}: {body}",
            row.case
        );
        let (_, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
        let reported = document_element(&read, "AssumeRolePolicyDocument");
        assert_eq!(
            reported, row.held,
            "case {:?}: expected the update to hold {:?}, got {reported:?}",
            row.case, row.held
        );

        let (status, body) = call(
            &router,
            "UpdateAssumeRolePolicy",
            &[("RoleName", role), ("PolicyDocument", &reported)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: writing back the reported document must succeed, got {status}: {body}",
            row.case
        );
        let (_, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
        let again = document_element(&read, "AssumeRolePolicyDocument");
        assert_eq!(
            again, row.held,
            "case {:?}: expected the held text to be a fixed point, got {again:?}",
            row.case
        );
    }
}

/// RULE: ordering a document changes where its members sit and nothing else, so the document the
/// account holds carries exactly the elements the request submitted — none dropped, none
/// invented, at the document's own level and inside each of its statements.
#[tokio::test]
async fn the_held_document_carries_exactly_the_elements_the_request_submitted() {
    let router = router();
    for (index, row) in rows().iter().enumerate() {
        let role = format!("ElementOrderSame{index}");
        let (status, body) = call(
            &router,
            "CreateRole",
            &[
                ("RoleName", &role),
                ("Path", "/element-order-same/"),
                ("AssumeRolePolicyDocument", &row.submitted),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateRole must succeed, got {status}: {body}",
            row.case
        );
        let (_, read) = call(&router, "GetRole", &[("RoleName", &role)]).await;
        let reported = document_element(&read, "AssumeRolePolicyDocument");
        let held: serde_json::Value = serde_json::from_str(&reported).unwrap_or_else(|error| {
            panic!(
                "case {:?}: the held document must be JSON ({error}): {reported:?}",
                row.case
            )
        });
        let submitted: serde_json::Value = serde_json::from_str(&row.submitted)
            .unwrap_or_else(|error| {
                panic!(
                    "case {:?}: the submitted document must be JSON ({error})",
                    row.case
                )
            });

        assert_eq!(
            element_names(&held),
            element_names(&submitted),
            "case {:?}: expected the held document to carry the submitted elements, got \
             {reported:?}",
            row.case
        );
        let held_statements = statements_of(&held);
        let submitted_statements = statements_of(&submitted);
        assert_eq!(
            held_statements.len(),
            submitted_statements.len(),
            "case {:?}: expected the submitted statement count, got {reported:?}",
            row.case
        );
        for (at, (held_statement, submitted_statement)) in held_statements
            .iter()
            .zip(submitted_statements.iter())
            .enumerate()
        {
            assert_eq!(
                element_names(held_statement),
                element_names(submitted_statement),
                "case {:?}: expected statement {at} to carry the submitted elements, got \
                 {held_statement:?}",
                row.case
            );
        }
    }
}

/// The names of one JSON object's members, as a SET — so a comparison of two of them is about
/// which elements a document carries and not about the order they stand in. Empty for a value
/// that is no object.
fn element_names(value: &serde_json::Value) -> std::collections::BTreeSet<String> {
    value
        .as_object()
        .map(|members| members.keys().cloned().collect())
        .unwrap_or_default()
}

/// The statements a policy document declares, in document order: the list its `Statement`
/// element holds, or the single statement that element states as an object.
fn statements_of(document: &serde_json::Value) -> Vec<serde_json::Value> {
    match document.get("Statement") {
        Some(serde_json::Value::Array(statements)) => statements.clone(),
        Some(statement) => vec![statement.clone()],
        None => Vec::new(),
    }
}
