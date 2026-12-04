// SPDX-License-Identifier: CC0-1.0

//! The ORDER an identity's attached managed policies are reported in, end to end over the
//! awsQuery wire.
//!
//! RULE: a reader of the managed policies attached to an identity
//! (`ListAttachedRolePolicies`, `ListAttachedUserPolicies`, `ListAttachedGroupPolicies`)
//! reports them in the order they were ATTACHED, and a page cut out of that listing is cut
//! out of that same order: each operation is `@paginated` on `Marker`/`MaxItems`
//! (`smithy_query(query="operation",operation="ListAttachedRolePolicies")`), so the
//! position of an attachment in the list is part of what the listing answers — the first
//! member of the first page is the identity's first attachment, whatever order the
//! attachments' ARNs or policy names happen to sort in.
//!
//! Why it matters: a client that reads `AttachedPolicies[0]`, or that pages with
//! `MaxItems=1` and continues from the `Marker`, must see the policies the identity
//! carries in the order they were put there — a teardown that detaches in list order
//! detaches in the order the attachments were made.
//!
//! The suites are TABLES whose rows differ along what the rule generalises over: the
//! relation between the attachment order and the ARN order (descending, ascending,
//! interleaved paths, a single attachment), the NUMBER of attachments, the page size a
//! walk uses, the path prefix a listing filters by, and which identity KIND carries the
//! attachments — the three listings share one attachment record, so a role, a user and a
//! group answer alike. The invariants of that order (a repeat attach keeps an attachment's
//! place, a re-attach after a detach goes to the end, and a marker keeps naming its
//! position across a detach) are asserted on top of the tables.
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s, which the other suites in this
//! crate share.

use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{call, element, elements, router};

/// A trust policy with a single statement — the form `CreateRole`'s own modelled example
/// carries. Every role in this suite needs one to exist at all.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"backup.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// ARNs of AWS-managed policies the catalog publishes as attachable, spanning the paths the
/// managed-policy ARN grammar admits (the account root, `/service-role/`,
/// `/job-function/`).
///
/// SOURCE: the AWS Managed Policy Reference entries this crate's published catalog carries
/// (`state::AWS_MANAGED_POLICIES`). The rows are deliberately NOT in ARN order, and the
/// attachment orders below walk them in several directions, so a listing that re-sorted its
/// attachments could not pass whichever row it answered.
const BACKUP_RESTORES: &str = "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForRestores";
const BACKUP_BACKUP: &str = "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup";
const VPC_READ_ONLY: &str = "arn:aws:iam::aws:policy/AmazonVPCReadOnlyAccess";
const S3_READ_ONLY: &str = "arn:aws:iam::aws:policy/AmazonS3ReadOnlyAccess";
const VIEW_ONLY: &str = "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess";

/// One identity KIND: the operations that create an identity of it, attach a managed policy
/// to it, report its attachments and detach one again, and the member each names it by.
struct Kind {
    /// What the kind is called in a case label.
    label: &'static str,
    create: &'static str,
    attach: &'static str,
    detach: &'static str,
    list: &'static str,
    /// The member every one of those operations names the identity by.
    name_member: &'static str,
}

/// The three identity kinds that can carry a managed-policy attachment, which is the set
/// `Policy$AttachmentCount` counts over ("the number of entities (users, groups, and roles)
/// that the policy is attached to").
const KINDS: &[Kind] = &[
    Kind {
        label: "role",
        create: "CreateRole",
        attach: "AttachRolePolicy",
        detach: "DetachRolePolicy",
        list: "ListAttachedRolePolicies",
        name_member: "RoleName",
    },
    Kind {
        label: "user",
        create: "CreateUser",
        attach: "AttachUserPolicy",
        detach: "DetachUserPolicy",
        list: "ListAttachedUserPolicies",
        name_member: "UserName",
    },
    Kind {
        label: "group",
        create: "CreateGroup",
        attach: "AttachGroupPolicy",
        detach: "DetachGroupPolicy",
        list: "ListAttachedGroupPolicies",
        name_member: "GroupName",
    },
];

/// Create one identity of this kind, which every attachment case needs first.
async fn create(kind: &Kind, router: &MultiServiceRouter, name: &str) {
    let mut params = vec![(kind.name_member, name)];
    if kind.create == "CreateRole" {
        params.push(("AssumeRolePolicyDocument", TRUST_POLICY));
    }
    let (status, body) = call(router, kind.create, &params).await;
    assert_eq!(
        status, 200,
        "case {}/{name:?}: {} must succeed, got {status}: {body}",
        kind.label, kind.create
    );
}

/// Attach one managed policy to the identity, which must succeed: what the rows differ
/// along is the ORDER the attachments are made in, so an attach that failed would leave the
/// row asserting nothing.
async fn attach_ok(kind: &Kind, router: &MultiServiceRouter, name: &str, policy_arn: &str) {
    let (status, body) = call(
        router,
        kind.attach,
        &[(kind.name_member, name), ("PolicyArn", policy_arn)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {}/{name:?} <- {policy_arn:?}: {} must succeed, got {status}: {body}",
        kind.label, kind.attach
    );
}

/// Detach one managed policy from the identity, which must succeed.
async fn detach_ok(kind: &Kind, router: &MultiServiceRouter, name: &str, policy_arn: &str) {
    let (status, body) = call(
        router,
        kind.detach,
        &[(kind.name_member, name), ("PolicyArn", policy_arn)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {}/{name:?} -> {policy_arn:?}: {} must succeed, got {status}: {body}",
        kind.label, kind.detach
    );
}

/// One listing call, with any paging or filtering members the row exercises.
async fn list(
    kind: &Kind,
    router: &MultiServiceRouter,
    name: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut params = vec![(kind.name_member, name)];
    params.extend_from_slice(extra);
    call(router, kind.list, &params).await
}

/// The `PolicyArn`s one listing reports, in the order the response carries them.
fn reported(kind: &Kind, body: &str) -> Vec<String> {
    let names = elements(body, "PolicyName");
    let arns = elements(body, "PolicyArn");
    assert_eq!(
        names.len(),
        arns.len(),
        "{}: every AttachedPolicy carries both members: {body}",
        kind.list
    );
    // The reported name is the ARN's own last segment, so the two members cannot disagree
    // about which attachment a position holds.
    for (name, arn) in names.iter().zip(&arns) {
        assert_eq!(
            Some(name.as_str()),
            arn.rsplit_once('/').map(|(_, last)| last),
            "{}: expected the attachment at {arn:?} to be reported under its own friendly \
             name, got {name:?}",
            kind.list
        );
    }
    arns
}

/// Every attachment the identity carries, walked over as many pages of `page_size` as it
/// takes — the order a client paging the listing sees.
async fn walk(
    kind: &Kind,
    router: &MultiServiceRouter,
    name: &str,
    page_size: &str,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut marker: Option<String> = None;
    // A page reports at least one attachment, so the longest row needs at most as many
    // pages as it has attachments; the generous bound is what stops a listing that handed
    // out a marker naming no progress from looping instead of failing.
    for _ in 0..64 {
        let mut extra = vec![("MaxItems", page_size)];
        if let Some(token) = &marker {
            extra.push(("Marker", token.as_str()));
        }
        let (status, body) = list(kind, router, name, &extra).await;
        assert_eq!(
            status, 200,
            "case {}/{name:?} at page size {page_size:?}: expected 200, got {status}: {body}",
            kind.label
        );
        seen.extend(reported(kind, &body));
        if element(&body, "IsTruncated") != "true" {
            return seen;
        }
        marker = Some(element(&body, "Marker"));
    }
    panic!(
        "case {}/{name:?} at page size {page_size:?}: the walk never reached a final page",
        kind.label
    )
}

/// One row: the order the policies are attached in, which is the order the listing must
/// report them in.
struct Order {
    case: &'static str,
    attached: &'static [&'static str],
}

/// Rows spanning the relation between the attachment order and the ARN order, and the
/// number of attachments: a pair attached against the ARN order, a pair attached with it,
/// one attachment alone, a run whose paths interleave, and every fixture policy attached
/// from the end of the ARN order back to its start.
const ORDERS: &[Order] = &[
    Order {
        case: "a pair attached in the reverse of their ARN order",
        attached: &[BACKUP_RESTORES, BACKUP_BACKUP],
    },
    Order {
        case: "a pair attached in their ARN order",
        attached: &[S3_READ_ONLY, VPC_READ_ONLY],
    },
    Order {
        case: "one attachment on its own",
        attached: &[VPC_READ_ONLY],
    },
    Order {
        case: "attachments whose paths interleave",
        attached: &[VIEW_ONLY, S3_READ_ONLY, BACKUP_BACKUP, VPC_READ_ONLY],
    },
    Order {
        case: "every fixture policy, attached from the end of the ARN order to its start",
        attached: &[
            VIEW_ONLY,
            S3_READ_ONLY,
            BACKUP_RESTORES,
            BACKUP_BACKUP,
            VPC_READ_ONLY,
        ],
    },
];

/// The page sizes a row is walked at: one attachment per page, a size that cuts the longest
/// row mid-way, and sizes at and past its length — plus `maxItemsType`'s published upper
/// bound (range 1..1000), since a page size no row fills must not reorder anything either.
const PAGE_SIZES: &[&str] = &["1", "2", "3", "5", "100", "1000"];

/// The path prefixes a row is filtered by: the default that matches every attachment, the
/// two non-root paths the fixture policies live under, and one no fixture policy lives
/// under.
const PATH_PREFIXES: &[&str] = &["/", "/service-role/", "/job-function/", "/nope/"];

/// The path of a managed policy's ARN: everything between the `policy` resource type and
/// the friendly name, beginning and ending with `/`.
fn policy_path_of(policy_arn: &str) -> String {
    let resource = policy_arn
        .split_once(":policy/")
        .map(|(_, resource)| resource)
        .expect("a managed policy ARN carries a policy resource");
    match resource.rsplit_once('/') {
        Some((path_body, _)) => format!("/{path_body}/"),
        None => "/".to_string(),
    }
}

/// RULE over one identity kind: every row's listing reports the row's attachments in the
/// order they were attached — whole, walked page by page at every page size, and filtered
/// by a path prefix.
async fn assert_each_row_reports_its_attachment_order(kind: &Kind) {
    let router = router();
    for (at, row) in ORDERS.iter().enumerate() {
        let name = format!("{}Order{at}", kind.label);
        create(kind, &router, &name).await;
        for policy_arn in row.attached {
            attach_ok(kind, &router, &name, policy_arn).await;
        }

        let expected: Vec<String> = row.attached.iter().map(|arn| (*arn).to_string()).collect();
        let (status, body) = list(kind, &router, &name, &[]).await;
        assert_eq!(
            status, 200,
            "case {}/{:?}: expected 200, got {status}: {body}",
            kind.label, row.case
        );
        let listed = reported(kind, &body);
        assert_eq!(
            listed, expected,
            "case {}/{:?}: expected the attachment order {expected:?}, got {listed:?}",
            kind.label, row.case
        );

        for page_size in PAGE_SIZES {
            let walked = walk(kind, &router, &name, page_size).await;
            assert_eq!(
                walked, expected,
                "case {}/{:?} at page size {page_size:?}: expected the pages to follow the \
                 attachment order {expected:?}, got {walked:?}",
                kind.label, row.case
            );
        }

        for prefix in PATH_PREFIXES {
            let (status, body) = list(kind, &router, &name, &[("PathPrefix", prefix)]).await;
            assert_eq!(
                status, 200,
                "case {}/{:?} under {prefix:?}: expected 200, got {status}: {body}",
                kind.label, row.case
            );
            let matching: Vec<String> = expected
                .iter()
                .filter(|arn| policy_path_of(arn).starts_with(prefix))
                .cloned()
                .collect();
            let listed = reported(kind, &body);
            assert_eq!(
                listed, matching,
                "case {}/{:?} under {prefix:?}: expected the matching attachments in \
                 attachment order {matching:?}, got {listed:?}",
                kind.label, row.case
            );
        }
    }
}

/// RULE through `ListAttachedRolePolicies`.
#[tokio::test]
async fn a_roles_attachments_are_reported_in_the_order_they_were_attached() {
    assert_each_row_reports_its_attachment_order(&KINDS[0]).await;
}

/// RULE through `ListAttachedUserPolicies`, which pages over the same attachment record.
#[tokio::test]
async fn a_users_attachments_are_reported_in_the_order_they_were_attached() {
    assert_each_row_reports_its_attachment_order(&KINDS[1]).await;
}

/// RULE through `ListAttachedGroupPolicies`, which pages over the same attachment record.
#[tokio::test]
async fn a_groups_attachments_are_reported_in_the_order_they_were_attached() {
    assert_each_row_reports_its_attachment_order(&KINDS[2]).await;
}

/// RULE: a policy is attached to an identity at most once, so a repeat attach is the same
/// attachment — it keeps the place the attach that first recorded it gave it rather than
/// moving to the end of the order.
#[tokio::test]
async fn a_repeat_attach_keeps_the_place_the_first_attach_gave_it() {
    let router = router();
    let attached = [BACKUP_RESTORES, BACKUP_BACKUP, VPC_READ_ONLY];
    for kind in KINDS {
        let name = format!("{}Repeat", kind.label);
        create(kind, &router, &name).await;
        for policy_arn in attached {
            attach_ok(kind, &router, &name, policy_arn).await;
        }
        // The rows differ in WHICH already-attached policy is attached again: the first of
        // the order, one in the middle, and the last.
        for policy_arn in attached {
            attach_ok(kind, &router, &name, policy_arn).await;
            let (_, body) = list(kind, &router, &name, &[]).await;
            let listed = reported(kind, &body);
            assert_eq!(
                listed, attached,
                "case {}/{policy_arn:?}: a repeat attach leaves the order at {attached:?}, \
                 got {listed:?}",
                kind.label
            );
        }
    }
}

/// RULE: what a detach removes is the attachment itself, so the attachments around it keep
/// their places — and attaching the policy again is a NEW attachment, made after the ones
/// the identity already carries, so it is reported at the end of the order.
#[tokio::test]
async fn a_detached_policy_reattaches_at_the_end_of_the_order() {
    let router = router();
    let attached = [BACKUP_RESTORES, BACKUP_BACKUP, VPC_READ_ONLY];
    for kind in KINDS {
        let name = format!("{}Reattach", kind.label);
        create(kind, &router, &name).await;
        for policy_arn in attached {
            attach_ok(kind, &router, &name, policy_arn).await;
        }

        detach_ok(kind, &router, &name, attached[0]).await;
        let (_, body) = list(kind, &router, &name, &[]).await;
        let listed = reported(kind, &body);
        assert_eq!(
            listed,
            &attached[1..],
            "case {}: a detach leaves the remaining attachments in attachment order {:?}, \
             got {listed:?}",
            kind.label,
            &attached[1..]
        );

        attach_ok(kind, &router, &name, attached[0]).await;
        let (_, body) = list(kind, &router, &name, &[]).await;
        let listed = reported(kind, &body);
        let expected = vec![attached[1], attached[2], attached[0]];
        assert_eq!(
            listed, expected,
            "case {}: a re-attach is reported at the end of the order {expected:?}, got \
             {listed:?}",
            kind.label
        );
    }
}

/// RULE: a `Marker` names a POSITION in the identity's attachment order, so a page resumes
/// strictly after that position — including when the attachment that sat there has been
/// detached between the two pages, which leaves the position naming the same place in the
/// order.
#[tokio::test]
async fn a_marker_resumes_after_its_position_across_a_detach() {
    let router = router();
    let attached = [BACKUP_RESTORES, BACKUP_BACKUP, VPC_READ_ONLY];
    for kind in KINDS {
        let name = format!("{}Marker", kind.label);
        create(kind, &router, &name).await;
        for policy_arn in attached {
            attach_ok(kind, &router, &name, policy_arn).await;
        }

        let (status, first) = list(kind, &router, &name, &[("MaxItems", "1")]).await;
        assert_eq!(
            status, 200,
            "case {}: expected 200, got {status}: {first}",
            kind.label
        );
        assert_eq!(
            reported(kind, &first),
            vec![attached[0].to_string()],
            "case {}: the first page opens at the first attachment: {first}",
            kind.label
        );
        assert_eq!(
            element(&first, "IsTruncated"),
            "true",
            "case {}: a one-item page of three attachments is truncated: {first}",
            kind.label
        );
        let marker = element(&first, "Marker");

        // The attachment the first page reported goes away before the next page is asked
        // for: the marker still names the position after it, so the walk neither repeats an
        // attachment nor skips one.
        detach_ok(kind, &router, &name, attached[0]).await;
        let (status, resumed) = list(
            kind,
            &router,
            &name,
            &[("Marker", marker.as_str()), ("MaxItems", "1000")],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: expected 200, got {status}: {resumed}",
            kind.label
        );
        let listed = reported(kind, &resumed);
        assert_eq!(
            listed,
            &attached[1..],
            "case {}: expected the page after the marker's position {:?}, got {listed:?}",
            kind.label,
            &attached[1..]
        );
    }
}

/// RULE: a `Marker` names a position in ONE identity's attachment order, so a token this
/// service did not issue for that identity — a foreign string, or one it issued while
/// paging another identity of the same kind — is refused with 400 `InvalidInput` rather
/// than read as "start from the beginning".
#[tokio::test]
async fn a_marker_from_another_identity_is_refused() {
    let router = router();
    for kind in KINDS {
        let first = format!("{}TokenA", kind.label);
        let second = format!("{}TokenB", kind.label);
        for name in [&first, &second] {
            create(kind, &router, name).await;
            for policy_arn in [BACKUP_RESTORES, BACKUP_BACKUP, VPC_READ_ONLY] {
                attach_ok(kind, &router, name, policy_arn).await;
            }
        }
        let (_, page) = list(kind, &router, &first, &[("MaxItems", "1")]).await;
        let issued = element(&page, "Marker");

        // Rows spanning a marker this service issued for ANOTHER identity, a token that is
        // not one of this service's at all, one that is valid base64 of something else, and
        // one carrying only separators.
        for token in [issued.as_str(), "not-a-marker", "aWFtOnVzZXJzOmFsaWNl", "////"] {
            let (status, body) = list(kind, &router, &second, &[("Marker", token)]).await;
            assert_eq!(
                status, 400,
                "case {}/{token:?}: expected 400, got {status}: {body}",
                kind.label
            );
            assert_eq!(
                crate::user_lifecycle::error_code(&body),
                "InvalidInput",
                "case {}/{token:?}: expected InvalidInput, got {:?}",
                kind.label,
                crate::user_lifecycle::error_code(&body)
            );
        }
    }
}
