// SPDX-License-Identifier: CC0-1.0

//! A property test for WHICH refusal a `teamId` draws from
//! `RegisterSlackWorkspaceForOrganization`: the Slack workspace the request IDENTIFIES is
//! looked up before any precondition on the CALLING ACCOUNT.
//!
//! The invariant under test, over arbitrary `teamId` values the model admits: a `teamId`
//! the Amazon Web Services Support Center console authorized for nobody names no workspace
//! this call can act on, so it is the modelled `ResourceNotFoundException` (HTTP 404) —
//! "The specified resource is missing or doesn't exist, such as an account alias, Slack
//! channel configuration, or Slack workspace configuration"
//! (`smithy_query(query="operation",operation="RegisterSlackWorkspaceForOrganization",
//! model_path="services/service-com-amazonaws-supportapp-supportapp/smithy-model/com-amazonaws-supportapp-supportapp.json")`)
//! — WHATEVER role the caller's organization gives it, and never one of the account
//! topologies the operation's `ConflictException` (HTTP 409) enumerates. Each of those
//! conflicts is about an account, so each is reached only once the workspace the request
//! names exists: the account belonging to no organization, and the account being a member
//! of an organization whose management account "hasn't registered that workspace yet for
//! the organization" (`smithy_query(query="doc",shape="ConflictException")`).
//!
//! So every drawn `teamId` is put through the whole ordering, in one account:
//!
//! 1. unauthorized, in each caller role the operation can read — no organization, the
//!    organization's management account, a member of an organization another account
//!    manages — which must be the same 404 every time, with nothing registered;
//! 2. authorized in the console, from a member account, which is then the documented
//!    member-account conflict (409) rather than the miss;
//! 3. authorized and registered by the management account (200), after which the member
//!    account's own call for it is served too.
//!
//! The generator draws the `teamId` forms and lengths the invariant quantifies over, from
//! the characters the member's own `len 1..256, pattern ^\S+$` admits; the sibling tables
//! in [`crate::console_authorized_workspace`] and
//! [`crate::member_account_console_step_exemption`] pin the published bounds and the
//! recorded `T<10 uppercase hex>` shape as single rows. The case count is bounded, the
//! seed is fixed and printed by every assertion, and nothing is written to disk.
//!
//! Every assertion goes over the wire through the same router the production emulator
//! mounts, reusing the harness in [`crate::slack_channel_configurations`]; the only things
//! not driven over the wire are the console authorization and which account manages the
//! organization, neither of which any mounted operation can reach (see
//! `Emulator::authorize_workspace_in_console` and `Emulator::hand_organization_to`), and
//! each is read back over the wire by the call it decides.

use serde_json::json;
use service_com_amazonaws_supportapp_supportapp::state::{
    derived_slack_workspace_name, ACCOUNT_TYPE_MANAGEMENT, ACCOUNT_TYPE_MEMBER,
    CONSOLE_AUTHORIZED_SLACK_WORKSPACES,
};

use crate::slack_channel_configurations::{Emulator, Reply};
use crate::slack_workspace_configurations::{list_workspaces, reported, reported_team_ids};

/// The operation under test, as its refusals name it.
const OPERATION: &str = "RegisterSlackWorkspaceForOrganization";

/// `teamId` is `len 1..256, pattern ^\S+$`
/// (`smithy_query(query="operation",operation="RegisterSlackWorkspaceForOrganization")`),
/// which is what the generator below draws inside.
const TEAM_ID_MIN_LEN: usize = 1;
const TEAM_ID_MAX_LEN: usize = 256;

/// How many `teamId` values the property case draws. Bounded, so the suite stays quick:
/// each case drives the whole ordering over the wire in one account.
const CASES: usize = 12;

/// The generator's seed, fixed and stated here so a failing case is reproducible; every
/// assertion message below prints it.
const SEED: &str = "supportapp-workspace-exists-0000";

/// The characters a drawn `teamId` is built from: every class `^\S+$` admits — the Slack
/// team id alphabet the member's own documentation shows ("such as T012ABCDEFG"), the
/// punctuation that is not whitespace, and non-ASCII text, since the expression excludes
/// whitespace alone.
const DRAWN_CHARACTERS: &[char] = &[
    'T', 'A', 'Z', 'a', 'z', '0', '9', '-', '_', '.', '+', '%', '*', ':', '/', 'é', '語',
];

/// The management account the member-account rows hand the organization to: a 12-digit
/// account id other than the one the emulator presents, which is what makes the caller a
/// MEMBER of its organization.
const OTHER_MANAGEMENT_ACCOUNT: &str = "111122223333";

/// The `teamId` values the property case draws: lengths inside the member's published
/// `len 1..256`, over the character set above. Nothing is written to disk — failure
/// persistence is off and a drawn case is a plain `String`.
fn drawn_team_ids() -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEED.len(),
        32,
        "seed {SEED:?}: the generator's seed is 32 bytes, got {}",
        SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The count is the loop's below, which draws one value tree per case; what
            // this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEED.as_bytes()),
    );
    let strategy = proptest::collection::vec(
        proptest::sample::select(DRAWN_CHARACTERS),
        TEAM_ID_MIN_LEN..=TEAM_ID_MAX_LEN,
    )
    .prop_map(|characters| characters.into_iter().collect::<String>());
    let drawn: Vec<String> = (0..CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect();
    for (case, team_id) in drawn.iter().enumerate() {
        assert!(
            (TEAM_ID_MIN_LEN..=TEAM_ID_MAX_LEN).contains(&team_id.chars().count())
                && !team_id.chars().any(char::is_whitespace),
            "seed {SEED:?} case {case}: a drawn teamId must satisfy the member's own \
             constraints, got {team_id:?}"
        );
        assert!(
            !CONSOLE_AUTHORIZED_SLACK_WORKSPACES.contains(&team_id.as_str()),
            "seed {SEED:?} case {case}: a drawn teamId must be one the console authorized \
             for nobody, got {team_id:?}"
        );
    }
    drawn
}

/// Register `team_id` with whatever the account currently is — the call under test, with
/// nothing arranged by the call itself.
async fn register(emulator: &Emulator, team_id: &str) -> Reply {
    emulator
        .call(
            "register-slack-workspace-for-organization",
            json!({ "teamId": team_id }),
        )
        .await
}

/// The template a miss on the Slack workspace a registration names is reported with:
/// fixed text, the request's `teamId` and the account the emulator presents.
fn not_found_message(team_id: &str) -> String {
    format!(
        "Slack workspace {team_id} not found for account {account}. Sign in to the Amazon Web \
         Services Support Center and authorize the Slack workspace before you register it.",
        account = engine::emulator_account_id()
    )
}

/// The template the documented member-account conflict carries: fixed text, the request's
/// `teamId`, the account the emulator presents and the operation that was called.
fn member_conflict_message(team_id: &str) -> String {
    format!(
        "Account {account} is a member account of its organization, and the management \
         account hasn't registered Slack workspace {team_id} yet for the organization. The \
         management account must call the {OPERATION} API for a Slack workspace before a \
         member account can.",
        account = engine::emulator_account_id()
    )
}

/// Assert `reply` is the modelled `ResourceNotFoundException` for a workspace nothing
/// authorized: HTTP 404, that error type on the wire, and the one message template — and
/// so is NOT any of the account conflicts.
fn assert_workspace_not_found(case: &str, team_id: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "{case}: expected HTTP 404, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ResourceNotFoundException",
        "{case}: expected x-amzn-errortype ResourceNotFoundException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        not_found_message(team_id),
        "{case}: expected the workspace-miss template, got {message:?}"
    );
}

/// Assert `reply` is the documented member-account conflict for `team_id`: the refusal a
/// member account draws for a workspace that DOES exist and that its organization's
/// management account has not registered yet.
fn assert_member_conflict(case: &str, team_id: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 409,
        "{case}: expected HTTP 409, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ConflictException",
        "{case}: expected x-amzn-errortype ConflictException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        member_conflict_message(team_id),
        "{case}: expected the member-account conflict template, got {message:?}"
    );
}

/// Assert `reply` is a served registration of `team_id` reporting `account_type`.
fn assert_registered(case: &str, team_id: &str, account_type: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "{case}: expected HTTP 200, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.string("teamId").as_deref(),
        Some(team_id),
        "{case}: expected the registered teamId, got {}",
        reply.body
    );
    assert_eq!(
        reply.string("teamName").as_deref(),
        Some(derived_slack_workspace_name(team_id).as_str()),
        "{case}: expected the recorded teamName, got {}",
        reply.body
    );
    assert_eq!(
        reply.string("accountType").as_deref(),
        Some(account_type),
        "{case}: expected accountType {account_type:?}, got {}",
        reply.body
    );
}

/// Hand the organization to `master_account_id` and read the hand-over back through the
/// Organizations emulator's own `DescribeOrganization`, so the role every later call
/// computes is the one that store reports.
async fn organization_managed_by(emulator: &Emulator, case: &str, master_account_id: &str) {
    emulator.hand_organization_to(master_account_id);
    let described = emulator
        .organizations("DescribeOrganization", json!({}))
        .await;
    assert_eq!(
        described.body["Organization"]["MasterAccountId"].as_str(),
        Some(master_account_id),
        "{case}: expected the organization to be managed by {master_account_id}, got {}",
        described.body
    );
}

/// The team ids reported by `ListSlackWorkspaceConfigurations`, read over the wire.
async fn registry(emulator: &Emulator) -> Vec<String> {
    reported_team_ids(&reported(&list_workspaces(emulator, None).await))
}

#[tokio::test]
async fn a_workspace_that_exists_for_nobody_is_the_miss_for_every_caller_role() {
    let caller = engine::emulator_account_id();
    assert_ne!(
        OTHER_MANAGEMENT_ACCOUNT, caller,
        "the member-account rows must hand the organization to another account than {caller}"
    );

    for (index, team_id) in drawn_team_ids().into_iter().enumerate() {
        let shown = format!(
            "{}{}",
            &team_id[..team_id
                .char_indices()
                .nth(16)
                .map_or(team_id.len(), |(at, _)| at)],
            if team_id.chars().count() > 16 { "…" } else { "" }
        );
        let case = format!(
            "seed {SEED:?} case {index} (drawn {shown:?}, {} characters)",
            team_id.chars().count()
        );
        let emulator = Emulator::new();

        // The account belongs to no organization yet, which is the FIRST condition the
        // operation's `ConflictException` enumerates — and it is not the answer, because
        // the workspace the request names exists for nobody.
        assert_workspace_not_found(
            &format!("{case}, in no organization"),
            &team_id,
            &register(&emulator, &team_id).await,
        );

        // The same request from the account that MANAGES its organization: still the miss.
        emulator.ensure_organization().await;
        assert_workspace_not_found(
            &format!("{case}, as the management account"),
            &team_id,
            &register(&emulator, &team_id).await,
        );

        // And from a MEMBER of an organization another account manages, whose own
        // registry conflict is the second condition that `ConflictException` enumerates:
        // still the miss, twice over, since a refusal is not a state transition.
        organization_managed_by(&emulator, &case, OTHER_MANAGEMENT_ACCOUNT).await;
        for attempt in 1..=2 {
            assert_workspace_not_found(
                &format!("{case}, as a member account, attempt {attempt}"),
                &team_id,
                &register(&emulator, &team_id).await,
            );
        }

        // Nothing any of those refusals registered a workspace.
        let listed = registry(&emulator).await;
        assert!(
            listed.is_empty(),
            "{case}: no refused registration may register a workspace, the listing \
             reported {listed:?}"
        );

        // Now the workspace EXISTS: the organization's console authorizations hold it. The
        // member account's call is decided by what its own call turns on instead — the
        // workspace its management account has not registered yet.
        emulator.authorize_workspace_in_console(&team_id);
        assert_member_conflict(
            &format!("{case}, authorized, as a member account"),
            &team_id,
            &register(&emulator, &team_id).await,
        );
        let listed = registry(&emulator).await;
        assert!(
            listed.is_empty(),
            "{case}: the member-account conflict must register nothing, the listing \
             reported {listed:?}"
        );

        // The management account registers it for the organization, and the member
        // account's own call for it is then served — the two steps the operation
        // documents, with the registration read back through the listing.
        organization_managed_by(&emulator, &case, caller).await;
        assert_registered(
            &format!("{case}, authorized, as the management account"),
            &team_id,
            ACCOUNT_TYPE_MANAGEMENT,
            &register(&emulator, &team_id).await,
        );
        organization_managed_by(&emulator, &case, OTHER_MANAGEMENT_ACCOUNT).await;
        assert_registered(
            &format!("{case}, registered, as a member account"),
            &team_id,
            ACCOUNT_TYPE_MEMBER,
            &register(&emulator, &team_id).await,
        );
        let listed = registry(&emulator).await;
        assert_eq!(
            listed,
            vec![team_id.clone()],
            "{case}: expected the registry to hold exactly the registered workspace, got \
             {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_default_mounted_topology_answers_the_miss_rather_than_a_conflict() {
    // Nothing is arranged at all: both services are mounted on one fresh engine exactly as
    // the production router mounts them, which leaves the emulated account in NO
    // organization — Organizations is opt-in per account, so mounting its control plane
    // records no membership. A drawn `teamId` nothing authorized is the miss in that
    // topology too — the role the organization gives the caller does not decide whether the
    // workspace the request names exists.
    let emulator = Emulator::as_mounted();
    let described = emulator
        .organizations("DescribeOrganization", json!({}))
        .await;
    assert!(
        described
            .error_type
            .ends_with("AWSOrganizationsNotInUseException"),
        "a mounted router records no membership, so the account belongs to no organization, \
         it reported {} / {:?} / {}",
        described.status,
        described.error_type,
        described.body
    );

    for (index, team_id) in drawn_team_ids().into_iter().enumerate() {
        let case = format!(
            "seed {SEED:?} case {index} (the router as mounted, {} characters)",
            team_id.chars().count()
        );
        assert_workspace_not_found(&case, &team_id, &register(&emulator, &team_id).await);
    }

    // And the one workspace a fresh account's console authorizations DO hold is answered
    // by what a member account's call turns on, not by the miss: the two refusals are
    // told apart once the account is a member of an organization another account manages.
    emulator.ensure_organization().await;
    organization_managed_by(
        &emulator,
        "the router as mounted",
        OTHER_MANAGEMENT_ACCOUNT,
    )
    .await;
    for team_id in CONSOLE_AUTHORIZED_SLACK_WORKSPACES {
        assert_member_conflict(
            &format!("the router as mounted, documented workspace {team_id}"),
            team_id,
            &register(&emulator, team_id).await,
        );
    }

    let listed = registry(&emulator).await;
    assert!(
        listed.is_empty(),
        "no refused registration may register a workspace, the listing reported {listed:?}"
    );
}
