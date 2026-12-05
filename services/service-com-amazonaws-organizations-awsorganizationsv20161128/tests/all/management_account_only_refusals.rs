// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal every operation only an organization's MANAGEMENT
//! account may perform owes a caller that is not one.
//!
//! RULE: such an operation answers `AWSOrganizationsNotInUseException` ONLY while the
//! calling account belongs to no organization — the condition that error itself states —
//! and the modelled `AccessDeniedException` when the caller belongs to an organization it
//! does not manage. So the answer is decided from the caller's membership, the same
//! membership `DescribeOrganization` reports, and the two can never contradict each other:
//! an account `DescribeOrganization` serves is never told by the next call that it belongs
//! to no organization.
//!
//! Asserted as a TABLE over what the rule generalises over: every operation of this crate
//! whose model says "You can only call this operation from the management account" (or from
//! a delegated administrator), spanning reads and writes, hierarchy and the transfer plane,
//! over each of the three membership topologies this store can be in. Each case is made
//! twice — a refusal is not a one-shot a repeat turns into a success — and each is paired
//! with the `DescribeOrganization` the same caller gets, which is the answer the refusal
//! must agree with.
//!
//! The wire harness is `organization_hierarchy_lifecycle`'s, so these assertions are about
//! the same deserialize → handle → serialize walk a client drives.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::organization_hierarchy_lifecycle::{
    account_id, call, member_router, standalone_router, Answer,
};

/// The two modelled refusals of the rule, as `(HTTP status, error code, the error's own
/// sentence)` — from `smithy_query(query="shape",
/// shape="AWSOrganizationsNotInUseException,AccessDeniedException")` and the operations'
/// own `httpError`. Spelled out here rather than imported from the crate, because the
/// wording IS the requirement: a wrong constant in the implementation must not be able to
/// make this suite pass.
const NOT_IN_USE: (u16, &str, &str) = (
    404,
    "AWSOrganizationsNotInUseException",
    "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization.",
);
const ACCESS_DENIED: (u16, &str, &str) = (
    403,
    "AccessDeniedException",
    "You don't have permissions to perform the requested operation. The user or role that is making the request must have at least one IAM permissions policy attached that grants the required permissions. For more information, see Access Management in the IAM User Guide.",
);

/// The one value `ResponsibilityTransferType` admits (`smithy_query(query="shape",
/// shape="ResponsibilityTransferType")`), spelled out rather than imported for the same
/// reason as the messages above.
const TRANSFER_TYPE: &str = "BILLING";

/// A 12-digit account id (inside `AccountId`'s `^\d{12}$`) that no organization in this
/// suite holds, so an invitation naming it is never refused for the party it names.
const OTHER_ACCOUNT: &str = "111122223333";

/// A well-formed `ParentId` (inside `^(r-[0-9a-z]{4,32})|(ou-…)$`) and a well-formed
/// `OrganizationalUnitId` and `ResponsibilityTransferId` that name nothing this store
/// holds: a request carrying them is never refused for the FORM of its input, so what the
/// answer turns on is the caller's membership alone.
const FOREIGN_ROOT: &str = "r-abcd";
const FOREIGN_OU: &str = "ou-abcd-11111111";
const FOREIGN_TRANSFER: &str = "rt-aaaaaaaa";

/// How many independent mounts each topology is asserted over, so an answer that happened
/// to be right once cannot carry the assertion.
const BOOTS: usize = 2;

/// The membership topologies this store can be in, which is what the table below is driven
/// over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topology {
    /// The account belongs to no organization at all.
    Standalone,
    /// The account belongs to an organization ANOTHER account manages.
    Member,
    /// The account manages the organization it belongs to, having created it.
    Management,
}

impl Topology {
    /// A router over a store in this topology.
    async fn router(self) -> MultiServiceRouter {
        match self {
            Self::Standalone => standalone_router(),
            Self::Member => member_router(),
            Self::Management => {
                let router = standalone_router();
                let created = call(&router, "CreateOrganization", &json!({})).await;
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

/// Every operation of this crate that only an organization's management account (or a
/// delegated administrator) may perform, each with a request that is valid against the
/// model, so the only thing a refusal can be about is the caller's membership.
///
/// Each row is `(operation, request, what the management account itself gets)`: the third
/// member is the operation's OWN answer once the membership gate is passed — `(200, "")`
/// for a served call, or the modelled failure for the entity its input names, which this
/// store holds no record of. A row is in the table because the model's documentation for
/// that operation says the call is the management account's
/// (`smithy_query(query="doc",shape="<Operation>")`).
fn management_account_only_operations() -> Vec<(&'static str, Value, (u16, &'static str))> {
    vec![
        // "You can only call this operation from the management account or a member
        // account that is a delegated administrator."
        ("ListRoots", json!({}), (200, "")),
        (
            "ListOrganizationalUnitsForParent",
            json!({ "ParentId": FOREIGN_ROOT }),
            (404, "ParentNotFoundException"),
        ),
        (
            "DescribeOrganizationalUnit",
            json!({ "OrganizationalUnitId": FOREIGN_OU }),
            (404, "OrganizationalUnitNotFoundException"),
        ),
        // "You can only call this operation from the management account."
        (
            "CreateOrganizationalUnit",
            json!({ "ParentId": FOREIGN_ROOT, "Name": "Sandbox" }),
            (404, "ParentNotFoundException"),
        ),
        (
            "DeleteOrganizationalUnit",
            json!({ "OrganizationalUnitId": FOREIGN_OU }),
            (404, "OrganizationalUnitNotFoundException"),
        ),
        (
            "InviteOrganizationToTransferResponsibility",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": { "Id": OTHER_ACCOUNT, "Type": "ACCOUNT" },
                "SourceName": "ManagementAccountOnly",
                "StartTimestamp": 1_800_000_000,
            }),
            (200, ""),
        ),
        // A transfer is an arrangement between two organizations' management accounts.
        (
            "DescribeResponsibilityTransfer",
            json!({ "Id": FOREIGN_TRANSFER }),
            (404, "ResponsibilityTransferNotFoundException"),
        ),
    ]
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

/// What `DescribeOrganization` answers the same caller — the membership every refusal of
/// the table has to agree with.
async fn probe(router: &MultiServiceRouter) -> Answer {
    call(router, "DescribeOrganization", &json!({})).await
}

/// While the caller belongs to NO organization, every management-account-only operation
/// answers the not-in-use refusal — the one condition that error states — and
/// `DescribeOrganization` says the same thing about the same caller.
#[tokio::test]
async fn an_account_in_no_organization_is_refused_as_not_in_use() {
    for boot in 1..=BOOTS {
        for (operation, body, _) in management_account_only_operations() {
            let router = Topology::Standalone.router().await;
            for round in 1..=2 {
                let case = format!("{operation} standalone on boot {boot}, call {round}");
                let answer = call(&router, operation, &body).await;
                assert_refused(&case, &answer, NOT_IN_USE);
            }
            // The membership read agrees: this account belongs to no organization.
            assert_refused(
                &format!("DescribeOrganization after {operation} standalone on boot {boot}"),
                &probe(&router).await,
                NOT_IN_USE,
            );
        }
    }
}

/// While the caller belongs to an organization it does NOT manage, every
/// management-account-only operation answers the modelled `AccessDeniedException` — never
/// the not-in-use refusal, which would contradict the `DescribeOrganization` the same
/// caller is served — and the refusal changes nothing about that membership.
#[tokio::test]
async fn a_member_account_is_denied_and_never_told_it_is_in_no_organization() {
    for boot in 1..=BOOTS {
        for (operation, body, _) in management_account_only_operations() {
            let router = Topology::Member.router().await;
            let case = format!("{operation} in a member account on boot {boot}");

            // The precondition this case is about, asserted rather than assumed: the
            // caller IS in an organization, and it is one another account manages.
            let before = probe(&router).await;
            assert_eq!(
                before.status, 200,
                "case {case}: this topology is one the caller belongs to, got {} with {:?}",
                before.status, before.body
            );
            assert_ne!(
                before.body["Organization"]["MasterAccountId"].as_str(),
                Some(account_id()),
                "case {case}: a member account does not manage the organization it belongs \
                 to, got {:?}",
                before.body
            );

            for round in 1..=2 {
                let answer = call(&router, operation, &body).await;
                assert_refused(&format!("{case}, call {round}"), &answer, ACCESS_DENIED);
                assert!(
                    !answer.is("AWSOrganizationsNotInUseException"),
                    "case {case}, call {round}: this account belongs to an organization, so \
                     it must never be told it belongs to none, got {:?}",
                    answer.body
                );
            }

            // A refusal reports a membership; it does not change one.
            let after = probe(&router).await;
            assert_eq!(
                after.body["Organization"], before.body["Organization"],
                "case {case}: the refusal must leave the membership as it was, got {:?}",
                after.body
            );
        }
    }
}

/// The organization's own management account is past the membership gate: each operation
/// answers for the ENTITY its input names — served, or the modelled failure for an entity
/// this organization holds no record of — and never a membership refusal.
#[tokio::test]
async fn the_management_account_is_answered_for_the_entity_it_names() {
    for (operation, body, expected) in management_account_only_operations() {
        let router = Topology::Management.router().await;
        let case = format!("{operation} in the management account");
        let answer = call(&router, operation, &body).await;
        let (status, code) = expected;
        assert_eq!(
            answer.status, status,
            "case {case}: expected {status}, got {} with {:?}",
            answer.status, answer.body
        );
        if code.is_empty() {
            assert!(
                answer.error.is_none(),
                "case {case}: expected no error, got {:?} with {:?}",
                answer.error,
                answer.body
            );
        } else {
            assert!(
                answer.is(code),
                "case {case}: expected {code}, got {:?} with {:?}",
                answer.error,
                answer.body
            );
        }
        assert!(
            !answer.is("AWSOrganizationsNotInUseException") && !answer.is("AccessDeniedException"),
            "case {case}: the account that manages this organization must not be refused \
             for its membership, got {:?} with {:?}",
            answer.error,
            answer.body
        );
    }
}

/// The two refusals follow the MEMBERSHIP across a change of it, in both directions: the
/// member account that leaves is refused as not-in-use from then on, and the account that
/// creates an organization of its own is served — the same operation, the same input, three
/// different answers because the membership differs.
#[tokio::test]
async fn the_refusal_follows_the_membership_as_a_client_changes_it() {
    for (operation, body, expected) in management_account_only_operations() {
        let router = Topology::Member.router().await;
        let case = format!("{operation} across a membership change");

        // A member account: denied.
        assert_refused(
            &format!("{case}, as a member"),
            &call(&router, operation, &body).await,
            ACCESS_DENIED,
        );

        // It leaves over the wire, and belongs to no organization from then on.
        let left = call(&router, "LeaveOrganization", &json!({})).await;
        assert_eq!(
            left.status, 200,
            "case {case}: the member account's own leave must be served, got {} with {:?}",
            left.status, left.body
        );
        assert_refused(
            &format!("{case}, standalone"),
            &call(&router, operation, &body).await,
            NOT_IN_USE,
        );

        // It creates an organization of its own, which it then manages.
        let created = call(&router, "CreateOrganization", &json!({})).await;
        assert_eq!(
            created.status, 200,
            "case {case}: an account in no organization may create one, got {} with {:?}",
            created.status, created.body
        );
        let answer = call(&router, operation, &body).await;
        let (status, _) = expected;
        assert_eq!(
            answer.status, status,
            "case {case}, as the management account: expected {status}, got {} with {:?}",
            answer.status, answer.body
        );
    }
}
