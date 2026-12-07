// SPDX-License-Identifier: CC0-1.0

//! WHOSE precondition the Amazon Web Services Support Center console authorization of a
//! Slack workspace is, pinned over every caller role
//! `RegisterSlackWorkspaceForOrganization` can read.
//!
//! The rule, owned by
//! `service_com_amazonaws_supportapp_supportapp::state::ComAmazonawsSupportappSupportappState::unauthorized_workspace_not_found`:
//! the console step is what makes a Slack workspace EXIST for this API, so the lookup of
//! the workspace the request IDENTIFIES is the precondition of EVERY caller, settled
//! before any precondition on the CALLING ACCOUNT. A `teamId` no console authorization
//! recorded is therefore the modelled `ResourceNotFoundException` (HTTP 404) — "The
//! specified resource is missing or doesn't exist, such as an account alias, Slack channel
//! configuration, or Slack workspace configuration"
//! (`smithy_query(query="operation",operation="RegisterSlackWorkspaceForOrganization",
//! model_path="services/service-com-amazonaws-supportapp-supportapp/smithy-model/com-amazonaws-supportapp-supportapp.json")`)
//! — whatever role the caller's organization gives it, and the role decides only what a
//! call for a workspace that DOES exist is answered with.
//!
//! The two tests are the two halves of that one rule, as one table walked twice, whose
//! rows differ along what the rule generalises over: the caller's role — in no
//! organization, the account that manages its organization, a member of an organization
//! another account manages — crossed with the `teamId` form and length at both published
//! `len 1..256` bounds. With no console authorization held every role draws the same 404
//! and nothing is registered; with it held the role is what the answer turns on, including
//! the account-in-no-organization condition this operation's `ConflictException` (HTTP
//! 409) enumerates first, which only reaches a caller once the workspace exists.
//!
//! The generated spread of `teamId` values, and the two documented authorization steps in
//! one account, are covered by [`crate::workspace_existence_before_the_caller_role`]; what
//! is pinned here is the one lookup under every ROLE, which is the axis this table adds.
//!
//! Every assertion goes over the wire through the same router the production emulator
//! mounts, reusing the harness in [`crate::slack_channel_configurations`]; the only things
//! not driven over the wire are the console authorization and which account manages the
//! organization, neither of which any mounted operation can reach (see
//! `Emulator::authorize_workspace_in_console` and `Emulator::hand_organization_to`), and
//! each is read back over the wire by the call it decides.

use serde_json::json;
use service_com_amazonaws_supportapp_supportapp::state::{
    ACCOUNT_TYPE_MANAGEMENT, CONSOLE_AUTHORIZED_SLACK_WORKSPACES,
};

use crate::slack_channel_configurations::{Emulator, Reply};
use crate::slack_workspace_configurations::{list_workspaces, reported, reported_team_ids};

/// The operation under test, as its refusals name it.
const OPERATION: &str = "RegisterSlackWorkspaceForOrganization";

/// The management account a member-account row hands the organization to: a 12-digit
/// account id other than the one the emulator presents, which is what makes the caller a
/// MEMBER of its organization rather than the account that manages it.
const OTHER_MANAGEMENT_ACCOUNT: &str = "111122223333";

/// Which role the caller's organization gives it — every role this operation can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallerRole {
    /// The account belongs to no organization at all.
    NoOrganization,
    /// The account manages the organization it is in.
    Management,
    /// The account is a member of an organization another account manages.
    Member,
}

/// Every role, as the table below walks them, each with how an assertion message names it.
const CALLER_ROLES: [(CallerRole, &str); 3] = [
    (CallerRole::NoOrganization, "in no organization"),
    (CallerRole::Management, "as the management account"),
    (CallerRole::Member, "as a member account"),
];

/// Put the emulated account in `role`, through the Organizations control plane mounted
/// beside this service, and read the arrangement back over the wire so the role every
/// later call computes is the one that store reports.
async fn arrange_role(emulator: &Emulator, case: &str, role: CallerRole) {
    if role == CallerRole::NoOrganization {
        // Mounting records no membership — Organizations is opt-in per account — so this
        // is the state a fresh account is already in; it is read back rather than assumed.
        let described = emulator
            .organizations("DescribeOrganization", json!({}))
            .await;
        assert!(
            described
                .error_type
                .ends_with("AWSOrganizationsNotInUseException"),
            "{case}: expected the account to belong to no organization, DescribeOrganization \
             answered {} / {:?} / {}",
            described.status,
            described.error_type,
            described.body
        );
        return;
    }

    emulator.ensure_organization().await;
    let master = if role == CallerRole::Member {
        OTHER_MANAGEMENT_ACCOUNT.to_string()
    } else {
        engine::emulator_account_id().to_string()
    };
    emulator.hand_organization_to(&master);
    let described = emulator
        .organizations("DescribeOrganization", json!({}))
        .await;
    assert_eq!(
        described.body["Organization"]["MasterAccountId"].as_str(),
        Some(master.as_str()),
        "{case}: expected the organization to be managed by {master}, got {}",
        described.body
    );
}

/// The team ids the table names: forms and lengths the rule generalises over, including
/// both published `teamId` bounds (`len 1..256`, from
/// `smithy_query(query="operation",operation="RegisterSlackWorkspaceForOrganization")`)
/// and a form the issue did not cite. None of them is a workspace a fresh account's
/// console authorizations hold, which is what the second half of the table arranges.
fn team_ids_the_console_authorized_for_nobody() -> Vec<String> {
    let ids = vec![
        // The `T<10 uppercase alphanumerics>` shape the member's own documentation shows
        // ("such as T012ABCDEFG"), as one row of several.
        "T56HJ81KL02".to_string(),
        "Q".to_string(),
        "q-console.Step_4".to_string(),
        "Q".repeat(256),
    ];
    for id in &ids {
        assert!(
            !CONSOLE_AUTHORIZED_SLACK_WORKSPACES.contains(&id.as_str()),
            "a row must be a workspace a fresh account's console authorizations do not \
             hold, got {id:?}"
        );
        assert!(
            (1..=256).contains(&id.chars().count()) && !id.chars().any(char::is_whitespace),
            "a row must satisfy teamId's own declared constraints, got {id:?}"
        );
    }
    ids
}

/// Every row of the table: a `teamId` crossed with a caller role, and how an assertion
/// message names the pair.
fn rows() -> Vec<(String, CallerRole, String)> {
    let mut rows = Vec::new();
    for team_id in team_ids_the_console_authorized_for_nobody() {
        for (role, role_label) in CALLER_ROLES {
            let shown: String = team_id.chars().take(16).collect();
            let case = format!(
                "team {shown:?}{} ({} characters), {role_label}",
                if team_id.chars().count() > 16 { "…" } else { "" },
                team_id.chars().count()
            );
            rows.push((team_id.clone(), role, case));
        }
    }
    rows
}

/// Register `team_id` with whatever the account currently is, and with nothing arranged
/// about the workspace by the call itself — the call under test.
async fn register(emulator: &Emulator, team_id: &str) -> Reply {
    emulator
        .call(
            "register-slack-workspace-for-organization",
            json!({ "teamId": team_id }),
        )
        .await
}

/// Assert `reply` is the refusal `status` / `error_type` worded `message` — the whole
/// answer, so one refusal of this operation can never be mistaken for another.
fn assert_refused(case: &str, status: u16, error_type: &str, message: &str, reply: &Reply) {
    assert_eq!(
        reply.status, status,
        "{case}: expected HTTP {status}, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, error_type,
        "{case}: expected x-amzn-errortype {error_type}, got {:?} / {}",
        reply.error_type, reply.body
    );
    let reported = reply.string("message").unwrap_or_default();
    assert_eq!(
        reported, message,
        "{case}: expected the message {message:?}, got {reported:?}"
    );
}

/// The template the miss on the Slack workspace a registration names carries: fixed text,
/// the request's `teamId` and the account the emulator presents.
fn not_found_message(team_id: &str) -> String {
    format!(
        "Slack workspace {team_id} not found for account {account}. Sign in to the Amazon Web \
         Services Support Center and authorize the Slack workspace before you register it.",
        account = engine::emulator_account_id()
    )
}

/// The template the first condition this operation's `ConflictException` enumerates
/// carries: an Organizations-scoped call from an account in no organization.
fn no_organization_message() -> String {
    format!(
        "Account {account} doesn't belong to an organization in Organizations. To call the \
         {OPERATION} API, your account must be part of an organization in Organizations.",
        account = engine::emulator_account_id()
    )
}

/// The template the second condition this operation's `ConflictException` enumerates
/// carries: a member account's call for a workspace its management account has not
/// registered for the organization yet.
fn member_conflict_message(team_id: &str) -> String {
    format!(
        "Account {account} is a member account of its organization, and the management \
         account hasn't registered Slack workspace {team_id} yet for the organization. The \
         management account must call the {OPERATION} API for a Slack workspace before a \
         member account can.",
        account = engine::emulator_account_id()
    )
}

/// The team ids `ListSlackWorkspaceConfigurations` reports, read over the wire.
async fn registry(emulator: &Emulator) -> Vec<String> {
    let reply = list_workspaces(emulator, None).await;
    assert_eq!(
        reply.status, 200,
        "the listing must answer HTTP 200, got {} / {}",
        reply.status, reply.body
    );
    reported_team_ids(&reported(&reply))
}

#[tokio::test]
async fn a_workspace_no_console_authorization_recorded_is_the_miss_for_every_caller_role() {
    for (team_id, role, case) in rows() {
        let emulator = Emulator::new();
        arrange_role(&emulator, &case, role).await;

        // The same 404 whatever role the organization gives the caller, and twice over: a
        // refusal is not a state transition.
        for attempt in 1..=2 {
            assert_refused(
                &format!("{case}, attempt {attempt}"),
                404,
                "ResourceNotFoundException",
                &not_found_message(&team_id),
                &register(&emulator, &team_id).await,
            );
        }

        let listed = registry(&emulator).await;
        assert!(
            listed.is_empty(),
            "{case}: a refused registration may register nothing, the listing reported \
             {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_caller_role_decides_the_answer_only_once_the_workspace_exists() {
    for (team_id, role, case) in rows() {
        let case = format!("{case}, authorized in the console");
        let emulator = Emulator::new();
        arrange_role(&emulator, &case, role).await;
        // The console's interactive flow authorized the workspace, so it EXISTS for this
        // API: each role's answer is now its own account condition, not the miss.
        emulator.authorize_workspace_in_console(&team_id);

        let reply = register(&emulator, &team_id).await;
        match role {
            CallerRole::NoOrganization => {
                assert_refused(
                    &case,
                    409,
                    "ConflictException",
                    &no_organization_message(),
                    &reply,
                );
            }
            CallerRole::Member => {
                assert_refused(
                    &case,
                    409,
                    "ConflictException",
                    &member_conflict_message(&team_id),
                    &reply,
                );
            }
            CallerRole::Management => {
                assert_eq!(
                    reply.status, 200,
                    "{case}: expected HTTP 200, got {} / {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.string("teamId").as_deref(),
                    Some(team_id.as_str()),
                    "{case}: expected the registered teamId, got {}",
                    reply.body
                );
                assert_eq!(
                    reply.string("accountType").as_deref(),
                    Some(ACCOUNT_TYPE_MANAGEMENT),
                    "{case}: expected accountType {ACCOUNT_TYPE_MANAGEMENT:?}, got {}",
                    reply.body
                );
            }
        }

        // What the served call registered, and what each refusal did not, read back
        // through `ListSlackWorkspaceConfigurations`.
        let listed = registry(&emulator).await;
        let expected: Vec<String> = if role == CallerRole::Management {
            vec![team_id.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            listed, expected,
            "{case}: expected the registry to hold {expected:?}, got {listed:?}"
        );
    }
}
