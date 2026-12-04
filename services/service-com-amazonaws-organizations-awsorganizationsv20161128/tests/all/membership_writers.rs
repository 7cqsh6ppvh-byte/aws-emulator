// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the membership WRITERS of this control plane:
//! `LeaveOrganization`, `RemoveAccountFromOrganization` and `DeleteOrganization`.
//!
//! RULE: an account's organization membership is client-writable in both directions, and
//! every writer of it decides from the CALLER'S OWN membership — refused with HTTP 404
//! `AWSOrganizationsNotInUseException` while the caller belongs to no organization, and
//! with HTTP 403 `AccessDeniedException` when a request only an organization's management
//! account may make is sent from an account that belongs to one it does not manage; the
//! organization's management account is never removed from it (HTTP 409
//! `MasterCannotLeaveOrganizationException`, the way out for that account being to delete
//! the organization) and an organization that still holds a record of its own is not
//! deleted (HTTP 409 `OrganizationNotEmptyException`). A served writer removes exactly the
//! membership the organization-scoped reads answer from, so `DescribeOrganization` reads
//! back the standalone topology afterwards and the account may create an organization of
//! its own again.
//!
//! Asserted as a TABLE over what the rule generalises over: every writer of the three,
//! over each of the three membership topologies the store can be in (an account in no
//! organization, an account in an organization another account manages, and an account
//! that manages its own), with the `AccountId` of the targeted writer spanning the
//! caller's own account, a 12-digit account the organization does not hold, and the
//! organization's own management account. Each refusal is made twice — a refusal is not a
//! one-shot that a repeat turns into a success — and every case reads the membership back
//! through `DescribeOrganization`, which is what a client sees.
//!
//! The wire harness is `organization_hierarchy_lifecycle`'s, so these assertions are about
//! the same deserialize → handle → serialize walk a client drives.

use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::{
    ACCESS_DENIED_MESSAGE, ACCOUNT_NOT_FOUND_MESSAGE, DEFAULT_FEATURE_SET,
    MASTER_CANNOT_LEAVE_MESSAGE, NOT_IN_USE_MESSAGE, ORGANIZATION_NOT_EMPTY_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::organization_hierarchy_lifecycle::{
    account_id, call, mounted_router, standalone_router, Answer,
};

/// A 12-digit account id (inside `AccountId`'s `^\d{12}$`) that no organization in this
/// suite holds, so a request naming it is refused for the ACCOUNT it names and never for
/// the form of the member.
const UNKNOWN_ACCOUNT: &str = "210987654321";

/// How many independent mounts of the control plane each topology is asserted over, so a
/// value that happened to be right once cannot carry the assertion.
const BOOTS: usize = 2;

/// The three membership topologies this store can be in, which is what every writer below
/// is driven over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topology {
    /// The account belongs to no organization at all.
    Standalone,
    /// The account belongs to an organization ANOTHER account manages — the membership a
    /// mounted control plane records.
    Member,
    /// The account manages the organization it belongs to, having created it.
    Management,
}

impl Topology {
    /// A router over a store in this topology.
    async fn router(self) -> MultiServiceRouter {
        match self {
            Self::Standalone => standalone_router(),
            Self::Member => mounted_router(),
            Self::Management => {
                let router = standalone_router();
                let created = call(
                    &router,
                    "CreateOrganization",
                    &json!({ "FeatureSet": DEFAULT_FEATURE_SET }),
                )
                .await;
                assert_eq!(
                    created.status, 200,
                    "case {self:?}: the create this topology is reached through must be \
                     served, got {} with {:?}",
                    created.status, created.body
                );
                router
            }
        }
    }
}

/// Assert `answer` is a served writer: HTTP 200 carrying no error and no members — these
/// operations' modelled output is `smithy.api#Unit`, so the answer is an empty body.
fn assert_served(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        answer.error.is_none(),
        "case {case}: expected no error, got {:?} with {:?}",
        answer.error,
        answer.body
    );
    assert!(
        answer.body.is_null() || answer.body == json!({}),
        "case {case}: the modelled output is Unit, so the body carries nothing, got {:?}",
        answer.body
    );
}

/// Assert `answer` is the modelled refusal `(status, code, message)`.
fn assert_refused(case: &str, answer: &Answer, expected: (u16, &str, &str)) {
    let (status, code, message) = expected;
    assert_eq!(
        answer.status, status,
        "case {case}: expected {status}, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        answer.is(code),
        "case {case}: expected {code}, got {:?} with {:?}",
        answer.error,
        answer.body
    );
    assert_eq!(
        answer.body["Message"].as_str(),
        Some(message),
        "case {case}: expected the error's own sentence, got {:?}",
        answer.body
    );
}

/// What `DescribeOrganization` answers, as `(status, error code)`.
async fn probe(router: &MultiServiceRouter) -> Answer {
    call(router, "DescribeOrganization", &json!({})).await
}

/// Assert the caller now belongs to NO organization: the probe answers the modelled
/// not-in-use refusal, and answers it twice over.
async fn assert_standalone(case: &str, router: &MultiServiceRouter) {
    for round in 1..=2 {
        let answer = probe(router).await;
        assert_refused(
            &format!("{case}, DescribeOrganization read {round}"),
            &answer,
            (404, "AWSOrganizationsNotInUseException", NOT_IN_USE_MESSAGE),
        );
    }
}

/// Assert the caller still belongs to the organization `expected` reported, unchanged.
async fn assert_membership_unchanged(case: &str, router: &MultiServiceRouter, expected: &Value) {
    let answer = probe(router).await;
    assert_eq!(
        &answer.body["Organization"], expected,
        "case {case}: the refusal must leave the membership as it was, got {:?}",
        answer.body
    );
}

/// The refusal every writer answers while the caller belongs to no organization: there is
/// no membership for any of them to act on.
#[tokio::test]
async fn an_account_in_no_organization_is_refused_every_membership_writer() {
    for boot in 1..=BOOTS {
        for (operation, body) in writers() {
            let router = Topology::Standalone.router().await;
            for round in 1..=2 {
                let case = format!("{operation}{body} on boot {boot}, call {round}");
                let answer = call(&router, operation, &body).await;
                assert_refused(
                    &case,
                    &answer,
                    (404, "AWSOrganizationsNotInUseException", NOT_IN_USE_MESSAGE),
                );
            }
            // ...and the refusal established no membership either.
            assert_standalone(
                &format!("{operation}{body} on boot {boot}"),
                &router,
            )
            .await;
        }
    }
}

/// Every writer of the three, with a well-formed body: the operation and its request.
/// `RemoveAccountFromOrganization` appears for each kind of account its `AccountId` can
/// name, since that is what its own answer turns on.
fn writers() -> Vec<(&'static str, Value)> {
    vec![
        ("LeaveOrganization", json!({})),
        ("DeleteOrganization", json!({})),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": account_id() }),
        ),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": UNKNOWN_ACCOUNT }),
        ),
    ]
}

/// A member account's way out is its own `LeaveOrganization`: it is served, and past it
/// every organization-scoped read answers the standalone arm — while the two writers only
/// an organization's management account may make are refused the modelled 403 and change
/// nothing.
#[tokio::test]
async fn a_member_account_leaves_and_may_not_change_the_organizations_roster() {
    assert_ne!(
        UNKNOWN_ACCOUNT,
        account_id(),
        "case the suite's own fixtures: the account the organization does not hold must \
         not be the caller's own"
    );

    // The management-account-only writers, refused for an account that belongs to an
    // organization it does not manage.
    let denied: Vec<(&str, Value)> = vec![
        ("DeleteOrganization", json!({})),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": account_id() }),
        ),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": UNKNOWN_ACCOUNT }),
        ),
    ];
    for (operation, body) in denied {
        let router = Topology::Member.router().await;
        let before = probe(&router).await.body["Organization"].clone();
        for round in 1..=2 {
            let case = format!("{operation}{body} in a member account, call {round}");
            let answer = call(&router, operation, &body).await;
            assert_refused(
                &case,
                &answer,
                (403, "AccessDeniedException", ACCESS_DENIED_MESSAGE),
            );
        }
        assert_membership_unchanged(
            &format!("{operation}{body} in a member account"),
            &router,
            &before,
        )
        .await;
    }

    for boot in 1..=BOOTS {
        let router = Topology::Member.router().await;
        let case = format!("LeaveOrganization in a member account on boot {boot}");
        // The precondition this case is about, asserted rather than assumed.
        let before = probe(&router).await;
        assert_eq!(
            before.status, 200,
            "case {case}: a mounted control plane presents a member account, got {} with {:?}",
            before.status, before.body
        );
        assert_ne!(
            before.body["Organization"]["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {case}: a member account does not manage the organization it belongs to, \
             got {:?}",
            before.body
        );

        let left = call(&router, "LeaveOrganization", &json!({})).await;
        assert_served(&case, &left);
        assert_standalone(&case, &router).await;

        // A second leave has nothing left to leave.
        let again = call(&router, "LeaveOrganization", &json!({})).await;
        assert_refused(
            &format!("{case}, second leave"),
            &again,
            (404, "AWSOrganizationsNotInUseException", NOT_IN_USE_MESSAGE),
        );

        // The standalone topology the leave reached is real state: the account may now
        // create an organization of its own, which it then manages.
        let created = call(
            &router,
            "CreateOrganization",
            &json!({ "FeatureSet": DEFAULT_FEATURE_SET }),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case}: an account that belongs to no organization may create one, got {} \
             with {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.body["Organization"]["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {case}: the create makes the calling account the management account, got {:?}",
            created.body
        );
    }
}

/// The management account cannot be taken out of the organization it manages, by either
/// writer that would do it, and an `AccountId` the organization does not hold is not
/// found — neither of which changes the membership.
#[tokio::test]
async fn the_management_account_is_never_removed_from_the_organization_it_manages() {
    let refusals: Vec<(&str, Value, (u16, &str, &str))> = vec![
        (
            "LeaveOrganization",
            json!({}),
            (
                409,
                "MasterCannotLeaveOrganizationException",
                MASTER_CANNOT_LEAVE_MESSAGE,
            ),
        ),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": account_id() }),
            (
                409,
                "MasterCannotLeaveOrganizationException",
                MASTER_CANNOT_LEAVE_MESSAGE,
            ),
        ),
        (
            "RemoveAccountFromOrganization",
            json!({ "AccountId": UNKNOWN_ACCOUNT }),
            (404, "AccountNotFoundException", ACCOUNT_NOT_FOUND_MESSAGE),
        ),
    ];
    for (operation, body, expected) in refusals {
        let router = Topology::Management.router().await;
        let before = probe(&router).await.body["Organization"].clone();
        for round in 1..=2 {
            let case = format!("{operation}{body} in the management account, call {round}");
            let answer = call(&router, operation, &body).await;
            assert_refused(&case, &answer, expected);
        }
        assert_membership_unchanged(
            &format!("{operation}{body} in the management account"),
            &router,
            &before,
        )
        .await;
    }
}

/// The management account's way out is to delete the organization: it is served once the
/// organization holds nothing but that account, refused while it still holds a record of
/// its own, and past it the account belongs to no organization.
#[tokio::test]
async fn the_management_account_deletes_an_empty_organization_and_is_then_standalone() {
    for boot in 1..=BOOTS {
        let router = Topology::Management.router().await;
        let case = format!("DeleteOrganization in the management account on boot {boot}");
        let before = probe(&router).await;
        assert_eq!(
            before.body["Organization"]["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {case}: this topology is the one the account manages, got {:?}",
            before.body
        );

        let deleted = call(&router, "DeleteOrganization", &json!({})).await;
        assert_served(&case, &deleted);
        assert_standalone(&case, &router).await;

        // A second delete has no organization to delete.
        let again = call(&router, "DeleteOrganization", &json!({})).await;
        assert_refused(
            &format!("{case}, second delete"),
            &again,
            (404, "AWSOrganizationsNotInUseException", NOT_IN_USE_MESSAGE),
        );
    }
}

/// An organization that still holds a record of its own is not deleted: the OU has to go
/// first, and once it has, the same delete is served.
#[tokio::test]
async fn an_organization_that_still_holds_a_record_of_its_own_is_not_deleted() {
    let router = Topology::Management.router().await;
    let roots = call(&router, "ListRoots", &json!({})).await;
    let root_id = roots.body["Roots"][0]["Id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let created = call(
        &router,
        "CreateOrganizationalUnit",
        &json!({ "ParentId": root_id, "Name": "Sandbox" }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case the OU this case is about: expected 200, got {} with {:?}",
        created.status, created.body
    );
    let ou_id = created.body["OrganizationalUnit"]["Id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    let before = probe(&router).await.body["Organization"].clone();
    for round in 1..=2 {
        let answer = call(&router, "DeleteOrganization", &json!({})).await;
        assert_refused(
            &format!("DeleteOrganization with an OU still in the organization, call {round}"),
            &answer,
            (
                409,
                "OrganizationNotEmptyException",
                ORGANIZATION_NOT_EMPTY_MESSAGE,
            ),
        );
    }
    assert_membership_unchanged(
        "DeleteOrganization with an OU still in the organization",
        &router,
        &before,
    )
    .await;

    let removed = call(
        &router,
        "DeleteOrganizationalUnit",
        &json!({ "OrganizationalUnitId": ou_id }),
    )
    .await;
    assert_eq!(
        removed.status, 200,
        "case the OU is removed first: expected 200, got {} with {:?}",
        removed.status, removed.body
    );
    let deleted = call(&router, "DeleteOrganization", &json!({})).await;
    assert_served("DeleteOrganization once the OU is gone", &deleted);
    assert_standalone("DeleteOrganization once the OU is gone", &router).await;
}
