// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH organization membership an Organizations-scoped call of
//! this service reads.
//!
//! The rule under test: whether the calling account belongs to an organization, and which
//! role it holds in it, is whatever the Organizations control plane answers for that
//! account — an account belongs to an organization either because it created one, which
//! makes it that organization's management account, or because it joined one another
//! account manages, and both are a membership ("This operation can be called from any
//! account in the organization") — so `RegisterSlackWorkspaceForOrganization` refuses with
//! the modelled `ConflictException` for an account in no organization ("Call the
//! RegisterSlackWorkspaceForOrganization API from an Amazon Web Services account that
//! doesn't belong to an organization",
//! `smithy_query(query="doc",shape="ConflictException")`) exactly when that control plane
//! holds no organization for the account, and reports `management` only when the
//! organization it does hold names the caller as its management account
//! (`smithy_query(query="doc",shape="RegisterSlackWorkspaceForOrganizationResult",member="accountType")`).
//!
//! Every assertion goes over the wire through the same router the production emulator
//! mounts, reusing the harness in [`crate::slack_channel_configurations`], and every row
//! cross-checks the membership against what the Organizations emulator's OWN
//! `DescribeOrganization` answers on the same engine: the two services read one store, so
//! a row where Support App and Organizations disagree about the caller's membership fails
//! here.
//!
//! The tests are tables. Their rows differ along what the rule generalises over: HOW the
//! account came to belong to its organization (joined, created, none at all — including
//! the router as mounted, with no state arranged by the
//! test at all, which is an account in no organization because Organizations is opt-in per
//! account), the feature set that organization was created with, and the `teamId` form
//! and length (the spread [`crate::slack_workspace_configurations`] registers, covering
//! both published `len 1..256` bounds). The recorded `T012ABCDEFG` case is one row.

use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::ops::types::ORGANIZATION_FEATURE_SET_VALUES;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations;
use service_com_amazonaws_supportapp_supportapp::state::{
    derived_slack_workspace_name, ACCOUNT_TYPE_MANAGEMENT, ACCOUNT_TYPE_MEMBER,
};

use crate::slack_channel_configurations::{Emulator, Reply};
use crate::slack_workspace_configurations::{list_workspaces, reported, team_ids};

/// The operation under test, as its refusals name it.
const OPERATION: &str = "RegisterSlackWorkspaceForOrganization";

/// A `teamId` the Support Center console has authorized for NO account, used by the rows
/// that are about the calling account's membership and not about the workspace: it
/// satisfies `teamId`'s own constraints (`len 1..256, pattern ^\S+$`) and is not one of
/// [`team_ids`].
const UNAUTHORIZED_TEAM_ID: &str = "T0NOTAUTHORIZED";

/// The message template the first condition the operation's `ConflictException`
/// enumerates carries: fixed text, the account the emulator presents and the operation
/// that was called.
fn not_in_an_organization_message() -> String {
    format!(
        "Account {account} doesn't belong to an organization in Organizations. To call the \
         {OPERATION} API, your account must be part of an organization in Organizations.",
        account = engine::emulator_account_id()
    )
}

/// The message template the documented member-account conflict carries: fixed text, the
/// request's `teamId`, the account the emulator presents and the operation that was called.
fn member_conflict_message(team_id: &str) -> String {
    format!(
        "Account {account} is a member account of its organization, and the management \
         account hasn't registered Slack workspace {team_id} yet for the organization. The \
         management account must call the {OPERATION} API for a Slack workspace before a \
         member account can.",
        account = engine::emulator_account_id()
    )
}

/// Register `team_id` with whatever membership the Organizations control plane currently
/// holds for this account — the raw call, with nothing arranged first (the harness's own
/// `register_workspace` creates an organization, which would make the caller its
/// management account).
async fn register(emulator: &Emulator, team_id: &str) -> Reply {
    emulator
        .call(
            "register-slack-workspace-for-organization",
            json!({ "teamId": team_id }),
        )
        .await
}

/// Record that this account JOINED an organization another account manages, the other way
/// an account comes to belong to one.
///
/// Organizations reaches that state by invitation (`InviteAccountToOrganization` then
/// `AcceptHandshake`), and both of those operations are still stubs in the Organizations
/// emulator mounted here — and the invitation could only come from the OTHER
/// organization's management account, which this single-account emulator never presents —
/// so there is no wire path to it: the membership is recorded through that service's OWN
/// state methods, the very state its handlers answer from, and every row that does this
/// reads the effect back over the wire with `DescribeOrganization`.
///
/// Returns the account that manages the joined organization, which is never the account
/// the emulator presents.
fn join_an_organization(emulator: &Emulator, feature_set: &str) -> String {
    let engine = emulator.engine();
    let state = organizations::service_state(&*engine)
        .expect("the Organizations store must be reachable on the shared engine");
    let mut store = state.lock();
    store.clear_membership();
    store.join_member_organization(feature_set);
    store
        .caller_organization()
        .expect("the account must belong to the organization it joined")
        .master_account_id
        .clone()
}

/// Record that this account belongs to NO organization at all.
fn leave_every_organization(emulator: &Emulator) {
    let engine = emulator.engine();
    let state = organizations::service_state(&*engine)
        .expect("the Organizations store must be reachable on the shared engine");
    state.lock().clear_membership();
}

/// What the Organizations emulator's own `DescribeOrganization` answers for this account:
/// the organization's management account, or `None` when it reports the account belongs to
/// no organization.
async fn described_management_account(emulator: &Emulator, label: &str) -> Option<String> {
    let described = emulator
        .organizations("DescribeOrganization", json!({}))
        .await;
    if described.status == 200 {
        let master = described.body["Organization"]["MasterAccountId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {label:?}: DescribeOrganization must report a MasterAccountId, got {}",
                    described.body
                )
            });
        return Some(master.to_string());
    }
    assert!(
        described
            .error_type
            .ends_with("AWSOrganizationsNotInUseException"),
        "case {label:?}: expected either an organization or the not-in-use refusal from \
         DescribeOrganization, got {} / {:?} / {}",
        described.status,
        described.error_type,
        described.body
    );
    None
}

/// Assert that `reply` is NOT the refusal for an account in no organization — the whole
/// point of a row whose membership the Organizations control plane does hold.
fn assert_not_refused_as_outside_an_organization(label: &str, reply: &Reply) {
    let message = reply.string("message").unwrap_or_default();
    assert_ne!(
        message,
        not_in_an_organization_message(),
        "case {label:?}: the account belongs to an organization, so it must not be told it \
         belongs to none; got {} / {}",
        reply.status,
        reply.body
    );
}

/// Assert `reply` is the modelled `ConflictException` for an account that belongs to no
/// organization: HTTP 409, the error type on the wire, and the documented message.
fn assert_refused_as_outside_an_organization(label: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 409,
        "case {label:?}: expected HTTP 409, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ConflictException",
        "case {label:?}: expected x-amzn-errortype ConflictException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        not_in_an_organization_message(),
        "case {label:?}: expected the account-in-no-organization template, got {message:?}"
    );
}

/// Assert `reply` is the documented member-account conflict for `team_id`: the refusal a
/// MEMBER account draws for a workspace its organization's management account has not
/// registered, which is reached only once the call is served as a member account's.
fn assert_member_conflict(label: &str, team_id: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 409,
        "case {label:?}: expected HTTP 409, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ConflictException",
        "case {label:?}: expected x-amzn-errortype ConflictException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        member_conflict_message(team_id),
        "case {label:?}: expected the member-account conflict template, got {message:?}"
    );
}

/// The message template the refusal for a workspace no console authorization recorded
/// carries: fixed text, the request's `teamId` and the account the emulator presents.
fn console_step_message(team_id: &str) -> String {
    format!(
        "Slack workspace {team_id} not found for account {account}. Sign in to the Amazon Web \
         Services Support Center and authorize the Slack workspace before you register it.",
        account = engine::emulator_account_id()
    )
}

/// Assert `reply` is the modelled `ResourceNotFoundException` for a `teamId` the console
/// authorized for nobody: HTTP 404, the error type on the wire, and that message.
fn assert_workspace_not_found(label: &str, team_id: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "case {label:?}: expected HTTP 404, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ResourceNotFoundException",
        "case {label:?}: expected x-amzn-errortype ResourceNotFoundException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        console_step_message(team_id),
        "case {label:?}: expected the missing-workspace template, got {message:?}"
    );
}

/// The `accountType` the role the organization gives this account implies: `management`
/// for the organization's own management account, `member` for every other account it
/// holds.
fn expected_account_type(management_account: &str) -> &'static str {
    if management_account == engine::emulator_account_id() {
        ACCOUNT_TYPE_MANAGEMENT
    } else {
        ACCOUNT_TYPE_MEMBER
    }
}

#[tokio::test]
async fn an_account_that_joined_an_organization_belongs_to_one() {
    // Rows: every feature set an organization can be created with
    // (`smithy_query(query="shape",shape="OrganizationFeatureSet")`, re-exported by the
    // Organizations service as `ORGANIZATION_FEATURE_SET_VALUES`), crossed with the
    // `teamId` spread — the membership is the organization, not a kind of one, and not a
    // property of the workspace in the request.
    assert!(
        ORGANIZATION_FEATURE_SET_VALUES.len() >= 2,
        "expected the model's feature sets, got {ORGANIZATION_FEATURE_SET_VALUES:?}"
    );
    for feature_set in ORGANIZATION_FEATURE_SET_VALUES {
        for team_id in team_ids() {
            let label = format!(
                "joined a {feature_set} organization, team {}",
                &team_id[..team_id.len().min(16)]
            );
            let emulator = Emulator::new();

            // Before any membership the call is refused as the operation documents, and
            // that row is what the rest of this case is measured against.
            leave_every_organization(&emulator);
            emulator.authorize_workspace_in_console(&team_id);
            assert_eq!(
                described_management_account(&emulator, &label).await,
                None,
                "case {label:?}: the account must belong to no organization yet"
            );
            assert_refused_as_outside_an_organization(
                &label,
                &register(&emulator, &team_id).await,
            );

            // Joining an organization another account manages is a membership, so the
            // very same request is no longer refused for belonging to none: it is served
            // as a member account's call, which the second condition the operation's
            // `ConflictException` enumerates is about.
            let management = join_an_organization(&emulator, feature_set);
            assert_eq!(
                described_management_account(&emulator, &label).await,
                Some(management.clone()),
                "case {label:?}: DescribeOrganization must report the joined organization"
            );
            assert_ne!(
                management,
                engine::emulator_account_id(),
                "case {label:?}: a joined organization is managed by another account"
            );
            let refused = register(&emulator, &team_id).await;
            assert_not_refused_as_outside_an_organization(&label, &refused);
            assert_member_conflict(&label, &team_id, &refused);

            // The workspace the request identifies is looked up for a member account too:
            // a `teamId` no console authorization recorded names no workspace this call
            // can act on, so it is the missing-resource refusal rather than the member
            // conflict, which belongs to a workspace that DOES exist.
            let refused = register(&emulator, UNAUTHORIZED_TEAM_ID).await;
            assert_not_refused_as_outside_an_organization(&label, &refused);
            assert_workspace_not_found(&label, UNAUTHORIZED_TEAM_ID, &refused);

            // None of those refusals registered anything.
            let listed = reported(&list_workspaces(&emulator, None).await);
            assert_eq!(
                listed,
                Vec::<Value>::new(),
                "case {label:?}: a refused registration must register nothing, got {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_role_follows_the_organization_the_account_currently_belongs_to() {
    // Rows: the `teamId` spread, each registered by the account while it manages an
    // organization and then registered again once it belongs to an organization it
    // JOINED instead — the membership is read per call, and the role is the one the
    // organization the account belongs to NOW gives it.
    for team_id in team_ids() {
        let label = format!("team {}", &team_id[..team_id.len().min(16)]);
        let emulator = Emulator::new();

        let registered = emulator.register_workspace(&team_id).await;
        assert_eq!(
            registered.status, 200,
            "case {label:?}: the management account's registration must answer HTTP 200, \
             got {} / {}",
            registered.status, registered.body
        );
        let management = described_management_account(&emulator, &label)
            .await
            .unwrap_or_else(|| panic!("case {label:?}: the created organization must be reported"));
        assert_eq!(
            registered.string("accountType").as_deref(),
            Some(expected_account_type(&management)),
            "case {label:?}: the organization is managed by {management}, so expected \
             accountType {:?}, got {}",
            expected_account_type(&management),
            registered.body
        );

        // Now the account belongs to an organization it joined instead. The workspace
        // stays registered — the registry is this service's state, not Organizations' —
        // so the same request is served, and reports the role the new organization gives
        // the account.
        let management = join_an_organization(&emulator, ORGANIZATION_FEATURE_SET_VALUES[0]);
        assert_eq!(
            described_management_account(&emulator, &label).await,
            Some(management.clone()),
            "case {label:?}: DescribeOrganization must report the joined organization"
        );
        let served = register(&emulator, &team_id).await;
        assert_not_refused_as_outside_an_organization(&label, &served);
        assert_eq!(
            served.status, 200,
            "case {label:?}: expected HTTP 200 for a workspace the organization has \
             registered, got {} / {}",
            served.status, served.body
        );
        assert_eq!(
            served.string("accountType").as_deref(),
            Some(expected_account_type(&management)),
            "case {label:?}: the organization is managed by {management}, so expected \
             accountType {:?}, got {}",
            expected_account_type(&management),
            served.body
        );
        assert_eq!(
            served.string("teamId").as_deref(),
            Some(team_id.as_str()),
            "case {label:?}: expected the registered teamId, got {}",
            served.body
        );
        assert_eq!(
            served.string("teamName").as_deref(),
            Some(derived_slack_workspace_name(&team_id).as_str()),
            "case {label:?}: expected the recorded teamName, got {}",
            served.body
        );

        // And leaving every organization refuses the very same request again.
        leave_every_organization(&emulator);
        assert_eq!(
            described_management_account(&emulator, &label).await,
            None,
            "case {label:?}: the account must belong to no organization again"
        );
        assert_refused_as_outside_an_organization(&label, &register(&emulator, &team_id).await);
    }
}

#[tokio::test]
async fn the_router_as_mounted_presents_an_account_in_no_organization() {
    // No state is arranged at all: both services are mounted on one fresh engine, exactly
    // as the production router mounts them. Organizations is opt-in per account, so
    // mounting its control plane records no membership, and Support App must read THAT
    // through the same accessor — not a slot of the store it happens to find empty.
    let label = "the router as mounted";
    let emulator = Emulator::as_mounted();

    assert_eq!(
        described_management_account(&emulator, label).await,
        None,
        "case {label:?}: a mounted control plane records no membership, so the account \
         belongs to no organization"
    );
    assert_refused_as_outside_an_organization(label, &register(&emulator, &team_ids()[0]).await);

    // The membership the account HOLDS is what the answer follows: joined into an
    // organization another account manages, the very same request is answered as a member
    // account's instead of as one from outside an organization.
    let management = join_an_organization(&emulator, organizations::DEFAULT_FEATURE_SET);
    assert_eq!(
        described_management_account(&emulator, label).await,
        Some(management.clone()),
        "case {label:?}: the joined organization must be the one reported"
    );
    assert_eq!(
        expected_account_type(&management),
        ACCOUNT_TYPE_MEMBER,
        "case {label:?}: an organization another account manages makes the caller a member \
         of it; it reported {management}"
    );

    // The workspace the console has authorized by default, and one it has not: neither is
    // told the account belongs to no organization, and each is answered by what it is —
    // the authorized workspace by the member-account conflict, since the management
    // account has not registered it, and the unauthorized one as the workspace that does
    // not exist.
    let refused = register(&emulator, &team_ids()[0]).await;
    assert_not_refused_as_outside_an_organization(label, &refused);
    assert_member_conflict(label, &team_ids()[0], &refused);
    let row = format!("{label}, team {UNAUTHORIZED_TEAM_ID}");
    let refused = register(&emulator, UNAUTHORIZED_TEAM_ID).await;
    assert_not_refused_as_outside_an_organization(&row, &refused);
    assert_workspace_not_found(&row, UNAUTHORIZED_TEAM_ID, &refused);

    // Creating an organization makes the caller its management account, which is the
    // other membership, and the same request is then served. An account belongs to at
    // most one organization, so the one it joined is left first.
    leave_every_organization(&emulator);
    emulator.ensure_organization().await;
    let management = described_management_account(&emulator, label)
        .await
        .unwrap_or_else(|| panic!("case {label:?}: the created organization must be reported"));
    assert_eq!(
        expected_account_type(&management),
        ACCOUNT_TYPE_MANAGEMENT,
        "case {label:?}: the account that creates an organization manages it; \
         DescribeOrganization reported {management}"
    );
    let team_id = team_ids()[0].clone();
    emulator.authorize_workspace_in_console(&team_id);
    let served = register(&emulator, &team_id).await;
    assert_eq!(
        served.status, 200,
        "case {label:?}: expected the management account's registration to be served, got \
         {} / {}",
        served.status, served.body
    );
    assert_eq!(
        served.string("accountType").as_deref(),
        Some(ACCOUNT_TYPE_MANAGEMENT),
        "case {label:?}: expected accountType {ACCOUNT_TYPE_MANAGEMENT:?}, got {}",
        served.body
    );
}
