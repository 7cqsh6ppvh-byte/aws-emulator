// SPDX-License-Identifier: CC0-1.0

//! The trust document a SERVICE-LINKED role carries, end to end over the awsQuery wire.
//!
//! RULE: a service-linked role's `AssumeRolePolicyDocument` is the TEXT the linked service
//! publishes for its own role. The account holds those bytes as the service wrote them, and
//! every projection of the role echoes them unchanged — the create's own answer, `GetRole`,
//! `UpdateRoleDescription`'s answer and a page of `ListRoles` — percent-encoded, which is
//! how IAM carries a policy document ("policies returned by this operation are URL-encoded
//! compliant with RFC 3986", `GetRole`). The text is therefore NOT computed from the service
//! principal: a service that publishes the compact form, with `Action` and
//! `Principal.Service` as scalars and no whitespace between the JSON tokens, reports that,
//! while a service publishing no text of its own gets the document IAM renders for it — a
//! space after each `:` and `,`, the action first, and the action and the principal each a
//! one-element array. What a client hashes or diffs to detect drift is the document's TEXT,
//! so one text has to come back from every reader of the role.
//!
//! The rows differ along what the rule generalises over: whether the service publishes its
//! own document, which service it is, how the request spelled the principal's case, and
//! whether the role was asked for under a custom suffix. The published texts come from the
//! crate's own catalog (`state::PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS`, sourced per
//! row from the "Service-linked role permissions for <service>" section of that service's
//! user guide), so a row added there is driven here without this suite being touched.
//!
//! The awsQuery harness (router, call, element, document_element) is the one
//! `tests/all/user_lifecycle.rs` owns and every suite in this crate shares.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state::PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS;

use crate::policy_document_encoding::assert_percent_encoded;
use crate::role_lifecycle::{borrowed, param};
use crate::user_lifecycle::{call, document_element, document_elements, element, router};

/// A service that publishes no trust document of its own, so the rendering is what its
/// service-linked role carries. Source: the published names in
/// `state::PUBLISHED_SERVICE_LINKED_ROLE_NAMES`, none of which is a row of the
/// published-document catalog.
const RENDERING_SERVICES: [&str; 3] = [
    "elasticbeanstalk.amazonaws.com",
    "ecs.amazonaws.com",
    "rds.application-autoscaling.amazonaws.com",
];

/// One role this suite stands up, and the document text it must report.
struct TrustDocumentCase {
    /// What makes the row its own case.
    case: String,
    /// `AWSServiceName` as the request spells it.
    service_name: String,
    /// `CustomSuffix`, for the rows that ask for the role under one.
    custom_suffix: Option<&'static str>,
    /// The text every reader of the role must report.
    expected: String,
}

/// The document IAM renders for a service-linked role whose service publishes none: the one
/// statement that lets `service_principal` assume the role, with a space after each `:` and
/// `,`, the action first, and the action and the principal each a one-element array.
fn rendered_document(service_principal: &str) -> String {
    format!(
        r#"{{"Version": "2012-10-17", "Statement": [{{"Action": ["sts:AssumeRole"], "Effect": "Allow", "Principal": {{"Service": ["{service_principal}"]}}}}]}}"#
    )
}

/// The table: every service whose published text the crate carries — once as the catalog
/// spells the principal and once SHOUTED, since a principal is a DNS-style name and a
/// differently-cased spelling addresses the same service — then one row per service that
/// publishes none, and a published-text service asked for under a custom suffix.
fn cases() -> Vec<TrustDocumentCase> {
    let mut cases: Vec<TrustDocumentCase> = Vec::new();
    for (principal, published) in PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS {
        cases.push(TrustDocumentCase {
            case: format!("{principal} publishes its own document"),
            service_name: (*principal).to_string(),
            custom_suffix: None,
            expected: (*published).to_string(),
        });
        cases.push(TrustDocumentCase {
            case: format!("{principal} named in a different case"),
            service_name: principal.to_uppercase(),
            custom_suffix: Some("shouted"),
            expected: (*published).to_string(),
        });
        cases.push(TrustDocumentCase {
            case: format!("{principal} asked for under a custom suffix"),
            service_name: (*principal).to_string(),
            custom_suffix: Some("probe"),
            expected: (*published).to_string(),
        });
    }
    for principal in RENDERING_SERVICES {
        cases.push(TrustDocumentCase {
            case: format!("{principal} publishes no document of its own"),
            service_name: principal.to_string(),
            custom_suffix: None,
            expected: rendered_document(principal),
        });
    }
    cases
}

/// Stand up one row's service-linked role, answering the name the create reported and the
/// document its own answer carried.
async fn create_role(router: &MultiServiceRouter, case: &TrustDocumentCase) -> (String, String) {
    let mut params = vec![param("AWSServiceName", &case.service_name)];
    if let Some(suffix) = case.custom_suffix {
        params.push(param("CustomSuffix", suffix));
    }
    let (status, body) = call(router, "CreateServiceLinkedRole", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateServiceLinkedRole must succeed, got {status}: {body}",
        case.case
    );
    assert_percent_encoded(&case.case, &element(&body, "AssumeRolePolicyDocument"));
    (
        element(&body, "RoleName"),
        document_element(&body, "AssumeRolePolicyDocument"),
    )
}

/// The document `GetRole` reports for `role_name`.
async fn read_document(router: &MultiServiceRouter, case: &str, role_name: &str) -> String {
    let (status, body) = call(router, "GetRole", &[("RoleName", role_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetRole must report the held role, got {status}: {body}"
    );
    assert_percent_encoded(case, &element(&body, "AssumeRolePolicyDocument"));
    document_element(&body, "AssumeRolePolicyDocument")
}

/// RULE: the create's own answer and every later read report the one text the linked service
/// publishes for its role — the published document where the service publishes one, and the
/// rendering where it does not.
#[tokio::test]
async fn every_reader_of_a_service_linked_role_reports_the_document_its_service_publishes() {
    let router = router();

    for case in cases() {
        let (role_name, created) = create_role(&router, &case).await;
        assert_eq!(
            created, case.expected,
            "case {:?}: expected the create to report {:?}, got {created:?}",
            case.case, case.expected
        );

        let read = read_document(&router, &case.case, &role_name).await;
        assert_eq!(
            read, case.expected,
            "case {:?}: expected GetRole to report {:?}, got {read:?}",
            case.case, case.expected
        );

        // The mutating call a service-linked role admits — "you can edit the description of a
        // service-linked role" — answers with the role, so its body carries the same text.
        let params = vec![
            param("RoleName", &role_name),
            param("Description", "driven by the suite"),
        ];
        let (status, body) = call(&router, "UpdateRoleDescription", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {:?}: UpdateRoleDescription must succeed on a service-linked role, got \
             {status}: {body}",
            case.case
        );
        assert_percent_encoded(&case.case, &element(&body, "AssumeRolePolicyDocument"));
        let updated = document_element(&body, "AssumeRolePolicyDocument");
        assert_eq!(
            updated, case.expected,
            "case {:?}: expected UpdateRoleDescription's own answer to report {:?}, got \
             {updated:?}",
            case.case, case.expected
        );

        // And the write changed nothing about the document: the read after it reports the
        // same text.
        let again = read_document(&router, &case.case, &role_name).await;
        assert_eq!(
            again, case.expected,
            "case {:?}: expected the document to survive the description update, got \
             {again:?}",
            case.case
        );
    }
}

/// RULE, continued: the listing of the account's roles reports the same text for each of
/// them, so a client that enumerates roles sees what a single read reports.
#[tokio::test]
async fn a_listing_reports_the_same_service_linked_trust_documents() {
    let router = router();
    let cases = cases();
    for case in &cases {
        create_role(&router, case).await;
    }

    let (status, body) = call(
        &router,
        "ListRoles",
        &[
            ("PathPrefix", "/aws-service-role/"),
            ("MaxItems", "1000"),
        ],
    )
    .await;
    assert_eq!(status, 200, "ListRoles must succeed, got {status}: {body}");
    let listed = document_elements(&body, "AssumeRolePolicyDocument");
    for case in &cases {
        assert!(
            listed.contains(&case.expected),
            "case {:?}: expected the listing to report {:?}, got {listed:?}",
            case.case,
            case.expected
        );
    }
}

/// RULE, continued: a published document is held as the SERVICE wrote it, so the text is
/// nothing this emulator re-renders — it keeps whatever spacing and scalar-or-array spelling
/// the row carries, and names its own service.
#[tokio::test]
async fn a_published_document_is_not_the_rendering() {
    for (principal, published) in PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS {
        assert_ne!(
            *published,
            rendered_document(principal).as_str(),
            "case {principal:?}: a row that only restates the rendering is no published \
             document"
        );
        assert!(
            published.contains(principal),
            "case {principal:?}: the published document must name its own service, got \
             {published:?}"
        );
    }
}
