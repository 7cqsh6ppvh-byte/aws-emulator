// SPDX-License-Identifier: CC0-1.0

//! The REQUEST that takes the emulated account out of its organization, and the Account
//! Management behaviour that becomes observable once it has: a client can reach the
//! standalone topology over the wire and then exercise the standalone account plane.
//!
//! RULE: an account's AWS Organizations membership is client-writable in BOTH directions —
//! a member account removes itself with `LeaveOrganization` and an organization's
//! management account dissolves its organization with `DeleteOrganization`, each answering
//! an empty body — and past either request the account belongs to no organization, so every
//! organization-scoped read answers the modelled HTTP 404
//! `AWSOrganizationsNotInUseException`. In that standalone account an Account Management
//! operation whose account-id member names the CALLER'S OWN account is refused the modelled
//! HTTP 403 `AccessDeniedException` and starts nothing, so the status read that reports an
//! in-flight primary email update answers the modelled HTTP 400 `ValidationException`,
//! while the caller's own account is still served by the read that omits the member.
//!
//! Only a cross-service suite can pin this: the membership writer is Organizations', the
//! self-target gate is Account Management's, and the client that moves between the two
//! topologies reads both over the wire. Both services are mounted on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them, through the harness the sibling suite
//! `account_standalone_identity_without_an_organization` owns.
//!
//! The rows span what the rule generalises over: WHICH request leaves the organization
//! (a member account's leave, and the management account's delete of an organization it
//! created, over the model's whole `OrganizationFeatureSet` catalogue), over several
//! independent boots; and, in the standalone account the request reached, what the
//! self-targeted call carries — addresses of differing form and at both published
//! `PrimaryEmail` `@length` bounds, plus a value that is not an email address at all, which
//! is refused for the account it names rather than for its syntax.

use serde_json::json;

use crate::account_standalone_identity_without_an_organization::{
    Answer, Emulator, DENIED, GET_ACCOUNT_INFORMATION, GET_PRIMARY_EMAIL_UPDATE_STATUS,
    START_PRIMARY_EMAIL_UPDATE,
};

/// The values `OrganizationFeatureSet` admits, from `smithy_query(query="shape",
/// shape="OrganizationFeatureSet")` — spelled out here, not imported, so a wrong set in the
/// implementation cannot make this suite pass.
const FEATURE_SETS: [&str; 2] = ["ALL", "CONSOLIDATED_BILLING"];

/// `PrimaryEmailAddress`'s published `@length`, from `smithy_query(query="operation",
/// operation="StartPrimaryEmailUpdate")`.
const PRIMARY_EMAIL_MIN: usize = 5;
const PRIMARY_EMAIL_MAX: usize = 64;

/// How many independent mounts of the emulator each exit is asserted over, so a value that
/// happened to be right once cannot carry the assertion.
const BOOTS: usize = 2;

/// An address of exactly `length` characters: the domain keeps it an address, so only the
/// length varies.
fn address_of_length(length: usize) -> String {
    let domain = "@example.com";
    assert!(
        length > domain.len(),
        "case length {length}: an address needs a local part before {domain}"
    );
    format!("{}{domain}", "a".repeat(length - domain.len()))
}

/// Every `PrimaryEmail` a self-targeted start is driven with: the rule is about WHICH
/// account the request names, so the address spans form and both published length bounds,
/// and includes a value that is no address at all.
fn primary_emails() -> Vec<(String, String)> {
    vec![
        ("a plain address".to_string(), "ada@example.com".to_string()),
        (
            format!("an address at the {PRIMARY_EMAIL_MIN}-character bound"),
            "a@b.c".to_string(),
        ),
        (
            format!("an address at the {PRIMARY_EMAIL_MAX}-character bound"),
            address_of_length(PRIMARY_EMAIL_MAX),
        ),
        (
            "a plus-tagged address on a multi-label domain".to_string(),
            "ada+root@mail.example.co.uk".to_string(),
        ),
        (
            "a value that is not an email address".to_string(),
            "not-an-email-address".to_string(),
        ),
    ]
}

/// In the standalone account `emulator` is now in, the whole standalone arm of the account
/// plane: the self-targeted start is refused the modelled 403 and starts nothing, the status
/// read answers the modelled 400, and the caller's own account is still served by the read
/// that omits the account-id member, reporting the same account id throughout.
async fn assert_standalone_account_plane(emulator: &Emulator, world: &str) {
    let own = emulator.own_account_id(world).await;
    emulator
        .assert_no_update_started(&format!("the status read in {world}, before any start"))
        .await;

    for (shape, address) in primary_emails() {
        let case = format!("StartPrimaryEmailUpdate with {shape} in {world}");
        // Twice: a refusal is not a one-shot that a repeat turns into a 200.
        for attempt in 1..=2 {
            let answer = emulator
                .account(
                    START_PRIMARY_EMAIL_UPDATE,
                    &json!({ "AccountId": own, "PrimaryEmail": address }),
                )
                .await;
            assert_eq!(
                answer.refusal(),
                DENIED,
                "case {case:?} (attempt {attempt}): expected {DENIED:?}, got {:?} with {}",
                answer.refusal(),
                answer.body
            );
        }
        // Nothing was started for the account it named, so there is nothing to report.
        emulator
            .assert_no_update_started(&format!("the status read after {case}"))
            .await;
    }

    // The positive control of the whole sequence: the account is still there to be read,
    // and it is the same account the refusals were about.
    let after = emulator.account(GET_ACCOUNT_INFORMATION, &json!({})).await;
    assert_eq!(
        after.status, 200,
        "case {world:?}: the standalone identity read must still be served, got {} with {}",
        after.status, after.body
    );
    assert_eq!(
        after.member("AccountId"),
        own,
        "case {world:?}: the account id must be unchanged, got {}",
        after.body
    );
    // ...and none of it established a membership.
    emulator
        .assert_in_no_organization(&format!("after the standalone account plane of {world}"))
        .await;
}

/// Assert a membership writer was served: HTTP 200, and an empty body — the operations'
/// modelled output is `smithy.api#Unit`.
fn assert_left(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the membership writer must be served, got {} with {}",
        answer.status, answer.body
    );
    assert!(
        answer.body.is_null() || answer.body == json!({}),
        "case {case:?}: the modelled output is Unit, so the body carries nothing, got {}",
        answer.body
    );
}

/// A member account leaves its organization over the wire, and the standalone account plane
/// is then exactly what a standalone account answers — on every boot.
#[tokio::test]
async fn a_member_accounts_leave_reaches_the_standalone_account_plane() {
    for boot in 1..=BOOTS {
        let emulator = Emulator::member_account();
        let world = format!("the account left its organization on boot {boot}");

        // The precondition: the account belongs to an organization another account manages,
        // so the probe is served and the standalone arm is NOT what it answers yet.
        let before = emulator.organizations("DescribeOrganization", &json!({})).await;
        assert_eq!(
            before.status, 200,
            "case {world:?}: a member account's probe must be served, got {} with {}",
            before.status, before.body
        );

        let left = emulator.organizations("LeaveOrganization", &json!({})).await;
        assert_left(&world, &left);
        emulator
            .assert_in_no_organization(&format!("once {world}"))
            .await;

        assert_standalone_account_plane(&emulator, &world).await;
    }
}

/// The management account's way out is to delete the organization it created: that request
/// is served too, whatever feature set the organization holds, and lands in the same
/// standalone account plane.
#[tokio::test]
async fn the_management_accounts_delete_reaches_the_standalone_account_plane() {
    for feature_set in FEATURE_SETS {
        let emulator = Emulator::mounted();
        let world = format!("the account deleted the organization it created with {feature_set}");

        // The account first has to manage an organization: the create is what makes the
        // calling account a management account.
        let created = emulator
            .organizations("CreateOrganization", &json!({ "FeatureSet": feature_set }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {world:?}: the create must be served, got {} with {}",
            created.status, created.body
        );
        let own = emulator.own_account_id(&world).await;
        assert_eq!(
            created.body["Organization"]["MasterAccountId"].as_str(),
            Some(own.as_str()),
            "case {world:?}: the create makes the calling account the management account, \
             got {}",
            created.body
        );

        // A management account cannot LEAVE the organization it manages: the way out is the
        // delete, which is what that refusal's own sentence says.
        let refused = emulator.organizations("LeaveOrganization", &json!({})).await;
        assert_eq!(
            refused.refusal(),
            (409, "MasterCannotLeaveOrganizationException"),
            "case {world:?}: expected the management account's leave to be refused, got {:?} \
             with {}",
            refused.refusal(),
            refused.body
        );

        let deleted = emulator.organizations("DeleteOrganization", &json!({})).await;
        assert_left(&world, &deleted);
        emulator
            .assert_in_no_organization(&format!("once {world}"))
            .await;

        assert_standalone_account_plane(&emulator, &world).await;
    }
}

/// The status read is the one that reports an in-flight update, and in the standalone
/// account reached over the wire it reports none — with or without the account-id member
/// that names the caller's own account (which is itself refused).
#[tokio::test]
async fn the_standalone_account_reports_no_primary_email_update_after_the_wire_exit() {
    let emulator = Emulator::member_account();
    let left = emulator.organizations("LeaveOrganization", &json!({})).await;
    assert_left("the account left its organization", &left);
    let own = emulator
        .own_account_id("the account left its organization")
        .await;

    // The call that omits the member is the one on the caller's own account, and it reports
    // no update at all.
    emulator
        .assert_no_update_started("the standalone status read")
        .await;

    // The same read NAMING the caller's own account is refused instead: that member may
    // only name another account of the organization.
    let named = emulator
        .account(GET_PRIMARY_EMAIL_UPDATE_STATUS, &json!({ "AccountId": own }))
        .await;
    assert_eq!(
        named.refusal(),
        DENIED,
        "case \"the status read naming the caller's own account\": expected {DENIED:?}, got \
         {:?} with {}",
        named.refusal(),
        named.body
    );
}
