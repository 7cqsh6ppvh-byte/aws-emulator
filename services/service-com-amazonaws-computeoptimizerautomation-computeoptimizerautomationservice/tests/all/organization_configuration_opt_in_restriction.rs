// SPDX-License-Identifier: CC0-1.0

//! An organization enrollment configuration enables Automation ONLY for the
//! affected member accounts that have OPTED IN to Compute Optimizer.
//!
//! RULE: a put's enabling half reaches an affected member account only while
//! Compute Optimizer holds an opt-in for that account; an affected account that
//! has opted in to nothing keeps the enrollment it had — none, so this service
//! reports no such account and nothing of it is listable, previewable or
//! automatable — while the rule-mode half of the same put still applies to the
//! target. "The organization enrollment configuration sets the organization rule
//! mode on the specified account, organizational unit (OU), or organization root
//! and enables Automation for affected member accounts that have opted in to
//! Compute Optimizer, including accounts that join later"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`) —
//! the relative clause is restrictive, which is why a node a configuration
//! applies to reports that the configuration "enables Automation for eligible
//! member accounts beneath" it
//! (`smithy_query(query="doc",shape="OrganizationalUnitInfo",member="autoEnrollMemberAccounts")`).
//!
//! The rows span what the rule generalises over: each form Compute Optimizer's
//! own store can hold an account in (no record at all, a record that opted it
//! out, one that opted it in, and one whose opt-in is still reaching it), both
//! `OrganizationTargetType`s and the organization root, both
//! `OrganizationRuleMode` values, and a target one and two levels above the
//! account.
//!
//! The opt-in is a PRECONDITION written where Compute Optimizer writes it — that
//! service's `UpdateEnrollmentStatus` is the only call that records one, and it
//! records a member account's only for the accounts that service's own store
//! already holds — so the fixture records it there. Everything the rule is
//! asserted on goes over this service's own wire.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use super::account_association::seed_enrollment;
use super::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, string_member,
};
use super::organization_configuration_enables_automation::{
    account_target, listed_account, organizational_unit_target, seed_organization,
    stored_action_ids, Organization, ANY_ALLOWED, ENABLED_STATUS, MANAGEMENT_STATUS_REASON,
    NONE_ALLOWED, UNDER_INNER, UNDER_OUTER, UNDER_ROOT, UNDER_SIBLING,
};

/// The two `Status` values Compute Optimizer's enrollment record can be put in
/// by a client call, from
/// `smithy_query(query="shape",shape="Status",model_path="services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/smithy-model/com-amazonaws-computeoptimizer-computeoptimizerservice.json")`
/// (`Active | Inactive | Pending | Failed`) — spelled out here rather than
/// imported so a wrong value in either implementation cannot make this suite
/// pass.
const COMPUTE_OPTIMIZER_OPTED_IN: &str = "Active";
const COMPUTE_OPTIMIZER_OPTED_OUT: &str = "Inactive";

/// How far ahead of the fixture a still-propagating opt-in is recorded as
/// finishing. Generous, so no case depends on how fast the host runs: nothing
/// waits for it, and every assertion of such a row is about the opt-in being
/// recorded at all.
const STILL_REACHING_SPAN_SECS: f64 = 3_600.0;

/// The `AutoEnrollMemberAccounts` of a node an organization enrollment
/// configuration applies to, from
/// `smithy_query(query="shape",shape="AutoEnrollMemberAccounts")`: "`All` - An
/// organization enrollment configuration applies and enables Automation for
/// affected member accounts".
const AUTO_ENROLL_ALL: &str = "All";

/// The form Compute Optimizer's store holds an account in before the put — the
/// dimension the restriction turns on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OptIn {
    /// No record at all: the account has called nothing, which is the state the
    /// issue's reproduction leaves its member account in.
    Absent,
    /// A record Compute Optimizer holds at `Inactive`: the account opted out.
    OptedOut,
    /// A record at `Active`: the account opted in.
    OptedIn,
    /// A record at `Active` whose enrollment is still reaching the account, the
    /// span over which Compute Optimizer reports it `Pending`. The account HAS
    /// opted in, so it is eligible.
    OptedInStillReaching,
}

impl OptIn {
    /// Is an account in this form one that has opted in to Compute Optimizer, and
    /// so eligible for a configuration's enabling half?
    fn is_opted_in(self) -> bool {
        matches!(self, Self::OptedIn | Self::OptedInStillReaching)
    }
}

/// Record `account_id` as a member account Compute Optimizer holds an opt-in for.
///
/// `pub(crate)` because the sibling suite about a configuration's REACH needs
/// every account of its organization eligible before it can assert that reach.
pub(crate) fn seed_compute_optimizer_opt_in(
    engine: &Arc<engine::InMemoryEngine>,
    account_id: &str,
) {
    seed_compute_optimizer_enrollment(engine, account_id, OptIn::OptedIn);
}

/// Put `account_id` in `form` in Compute Optimizer's own store.
///
/// A test PRECONDITION written where that service writes it: the member accounts
/// of an organization are records AWS Organizations owns, so Compute Optimizer
/// creates none, and the enrollment of one is what its `UpdateEnrollmentStatus`
/// writes over the whole organization.
fn seed_compute_optimizer_enrollment(
    engine: &Arc<engine::InMemoryEngine>,
    account_id: &str,
    form: OptIn,
) {
    if form == OptIn::Absent {
        return;
    }
    let status = if form.is_opted_in() {
        COMPUTE_OPTIMIZER_OPTED_IN
    } else {
        COMPUTE_OPTIMIZER_OPTED_OUT
    };
    let compute_optimizer_state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears the Compute Optimizer store");
    let mut guard = compute_optimizer_state.lock();
    let mut record = compute_optimizer::MemberAccountEnrollment::new(account_id);
    record.status = status.to_string();
    record.status_reason = Some(compute_optimizer::enrollment_status_reason(status));
    record.last_updated_timestamp = Some(state::now());
    record.pending_until = match form {
        OptIn::OptedInStillReaching => {
            Some(compute_optimizer::now_secs() + STILL_REACHING_SPAN_SECS)
        }
        _ => None,
    };
    guard.organization_members.insert(record);
}

/// One row: the case name, the form each member account is in before the put, how
/// the put names its target, the mode it stores, and the member accounts the
/// configuration must enable Automation for.
struct Row {
    case: &'static str,
    /// Every member account of the fixture's organization, each with the form
    /// Compute Optimizer holds it in.
    opt_ins: Vec<(&'static str, OptIn)>,
    /// How the put names its target in the seeded organization.
    target_of: fn(&Organization) -> Value,
    mode: &'static str,
    /// The member accounts the put must leave enabled.
    enabled: Vec<&'static str>,
}

/// The table: every form of opt-in, against targets at each level of the
/// organization and in both modes.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the-organization-root-with-mixed-opt-ins",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::OptedIn),
                (UNDER_INNER, OptIn::Absent),
                (UNDER_SIBLING, OptIn::OptedOut),
                (UNDER_ROOT, OptIn::OptedInStillReaching),
            ],
            target_of: |organization| organizational_unit_target(&organization.root),
            mode: ANY_ALLOWED,
            enabled: vec![UNDER_OUTER, UNDER_ROOT],
        },
        Row {
            case: "an-organizational-unit-none-of-whose-accounts-opted-in",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::Absent),
                (UNDER_INNER, OptIn::OptedOut),
                (UNDER_SIBLING, OptIn::OptedIn),
                (UNDER_ROOT, OptIn::OptedIn),
            ],
            target_of: |organization| organizational_unit_target(&organization.outer),
            mode: NONE_ALLOWED,
            enabled: Vec::new(),
        },
        Row {
            case: "a-nested-organizational-unit-whose-account-opted-in",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::OptedOut),
                (UNDER_INNER, OptIn::OptedIn),
                (UNDER_SIBLING, OptIn::Absent),
                (UNDER_ROOT, OptIn::OptedOut),
            ],
            target_of: |organization| organizational_unit_target(&organization.inner),
            mode: NONE_ALLOWED,
            enabled: vec![UNDER_INNER],
        },
        Row {
            case: "a-member-account-target-that-opted-out",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::OptedIn),
                (UNDER_INNER, OptIn::OptedIn),
                (UNDER_SIBLING, OptIn::OptedIn),
                (UNDER_ROOT, OptIn::OptedOut),
            ],
            target_of: |_| account_target(UNDER_ROOT),
            mode: ANY_ALLOWED,
            enabled: Vec::new(),
        },
        Row {
            case: "a-member-account-target-whose-opt-in-is-still-reaching-it",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::OptedInStillReaching),
                (UNDER_INNER, OptIn::Absent),
                (UNDER_SIBLING, OptIn::Absent),
                (UNDER_ROOT, OptIn::Absent),
            ],
            target_of: |_| account_target(UNDER_OUTER),
            mode: ANY_ALLOWED,
            enabled: vec![UNDER_OUTER],
        },
        Row {
            case: "a-sibling-organizational-unit-whose-account-opted-in",
            opt_ins: vec![
                (UNDER_OUTER, OptIn::OptedIn),
                (UNDER_INNER, OptIn::OptedIn),
                (UNDER_SIBLING, OptIn::OptedIn),
                (UNDER_ROOT, OptIn::OptedIn),
            ],
            target_of: |organization| organizational_unit_target(&organization.sibling),
            mode: NONE_ALLOWED,
            enabled: vec![UNDER_SIBLING],
        },
    ]
}

/// A harness whose organization is seeded, whose calling (management) account is
/// opted in to this service with a `statusReason` — so a write to ITS enrollment
/// would show — and each of whose member accounts is in the Compute Optimizer
/// form `opt_ins` names. An `Absent` row leaves that service holding nothing for
/// the account at all, which is the state an account that has called nothing is
/// in.
fn emulator_with(
    opt_ins: &[(&'static str, OptIn)],
) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, Organization) {
    let (router, engine) = emulator_with_engine();
    seed_enrollment(
        &engine,
        &state::caller_account_id(),
        ENABLED_STATUS,
        Some(MANAGEMENT_STATUS_REASON),
        None,
    );
    let organization = seed_organization(&engine);
    for (account_id, form) in opt_ins {
        seed_compute_optimizer_enrollment(&engine, account_id, *form);
    }
    (router, engine, organization)
}

/// Store `mode` on `target`, requiring the documented 200.
async fn put(router: &MultiServiceRouter, target: &Value, mode: &str, case: &str) {
    let stored = call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({"target": target, "organizationRuleMode": mode}),
        case,
    )
    .await;
    assert_eq!(
        stored,
        json!({}),
        "case {case:?}: the response models no member, got {stored}"
    );
}

/// The stored organization enrollment configurations, by target id.
async fn listed_configurations(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let page = call_ok(
        router,
        "ListOrganizationEnrollmentConfigurations",
        &json!({}),
        case,
    )
    .await;
    member(&page, "organizationEnrollmentConfigurations")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `OrganizationalUnitInfo` reported for `node_id`.
async fn listed_node(router: &MultiServiceRouter, node_id: &str, case: &str) -> Value {
    let page = call_ok(
        router,
        "ListOrganizationalUnits",
        &json!({"organizationalUnitIds": [node_id]}),
        case,
    )
    .await;
    member(&page, "organizationalUnits")
        .as_array()
        .and_then(|nodes| nodes.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: the organization holds {node_id}, got {page}"))
}

/// The `recommendedActionId`s `ListRecommendedActions` reports for `account_id`.
async fn listed_action_ids(
    router: &MultiServiceRouter,
    account_id: &str,
    case: &str,
) -> Vec<String> {
    let page = call_ok(
        router,
        "ListRecommendedActions",
        &json!({"filters": [{"name": "AccountId", "values": [account_id]}]}),
        case,
    )
    .await;
    member(&page, "recommendedActions")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|action| string_member(action, "recommendedActionId"))
        .collect()
}

/// A put enables Automation for exactly the affected member accounts that have
/// opted in to Compute Optimizer: each of those is reported with the enabled
/// status and holds the inventory its enrollment's analysis produces, while an
/// affected account that has opted in to nothing — or opted out — is left
/// untouched, this service holding no entry for it at all.
#[tokio::test]
async fn a_put_enables_automation_only_for_affected_accounts_that_have_opted_in() {
    for row in rows() {
        let case = row.case;
        let (router, engine, organization) = emulator_with(&row.opt_ins);
        let target = (row.target_of)(&organization);
        put(&router, &target, row.mode, case).await;

        for account_id in &row.enabled {
            let Some(account) = listed_account(&router, account_id, case).await else {
                panic!(
                    "case {case:?}: {account_id} is affected and has opted in to Compute \
                     Optimizer, so the configuration enables Automation for it, got {:?}",
                    listed_account(&router, account_id, case).await
                );
            };
            assert_eq!(
                string_member(&account, "status"),
                ENABLED_STATUS,
                "case {case:?}: the configuration enables Automation for {account_id}, so its \
                 enrollment status must be {ENABLED_STATUS}, got {account}"
            );
            assert_eq!(
                string_member(&account, "organizationRuleMode"),
                row.mode,
                "case {case:?}: {account_id} takes the configuration's mode, got {account}"
            );
            let recorded = stored_action_ids(&engine, account_id);
            let expected: Vec<String> = state::recommended_action_inventory(account_id)
                .into_iter()
                .map(|(action_id, _)| action_id)
                .collect();
            assert_eq!(
                recorded, expected,
                "case {case:?}: an enabled account's resources are analysed, so {account_id} must \
                 hold its whole recommended-action inventory, got {recorded:?}"
            );
        }

        for (account_id, form) in &row.opt_ins {
            if row.enabled.contains(account_id) {
                continue;
            }
            let untouched = listed_account(&router, account_id, case).await;
            assert!(
                untouched.is_none(),
                "case {case:?}: {account_id} is in Compute Optimizer form {form:?}, so the \
                 configuration enables Automation for it only if that form is an opt-in, got \
                 {untouched:?}"
            );
            let actions = stored_action_ids(&engine, account_id);
            assert!(
                actions.is_empty(),
                "case {case:?}: an account nothing enabled has no analysed actions, got {actions:?}"
            );
        }

        // The management account is reached by no configuration, whatever any
        // account opted in to: its stored enrollment is left exactly as it was,
        // the reason its status carries included.
        let management = listed_account(&router, &state::caller_account_id(), case)
            .await
            .expect("the calling account is opted in, so this service knows it");
        assert_eq!(
            management.get("statusReason").and_then(Value::as_str),
            Some(MANAGEMENT_STATUS_REASON),
            "case {case:?}: a configuration never enables Automation for the management account, \
             so its stored enrollment is untouched, got {management}"
        );
    }
}

/// The rule-mode half of the SAME put applies whatever any account opted in to:
/// the configuration is stored on the target and reported back, and a node it
/// applies to reports that it enables Automation for the eligible member accounts
/// beneath it.
#[tokio::test]
async fn the_rule_mode_half_applies_whether_or_not_an_affected_account_opted_in() {
    for row in rows() {
        let case = row.case;
        let (router, _engine, organization) = emulator_with(&row.opt_ins);
        let target = (row.target_of)(&organization);
        put(&router, &target, row.mode, case).await;

        let target_id = target
            .get("accountId")
            .or_else(|| target.get("organizationalUnitId"))
            .and_then(Value::as_str)
            .expect("the target names an account or a node")
            .to_string();
        let configurations = listed_configurations(&router, case).await;
        let stored = configurations
            .iter()
            .find(|configuration| string_member(configuration, "targetId") == target_id)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the put stores the configuration on {target_id} whoever opted \
                     in, got {configurations:?}"
                )
            });
        assert_eq!(
            string_member(stored, "organizationRuleMode"),
            row.mode,
            "case {case:?}: the stored configuration carries the mode the put named, got {stored}"
        );

        if target.get("organizationalUnitId").is_some() {
            let node = listed_node(&router, &target_id, case).await;
            assert_eq!(
                string_member(&node, "autoEnrollMemberAccounts"),
                AUTO_ENROLL_ALL,
                "case {case:?}: a configuration applies to {target_id}, so it reports \
                 {AUTO_ENROLL_ALL} whatever the accounts beneath it opted in to, got {node}"
            );
            assert_eq!(
                string_member(&node, "organizationRuleMode"),
                row.mode,
                "case {case:?}: the node takes the mode the put stored on it, got {node}"
            );
        }
    }
}

/// What the restriction keeps out of every surface the service serves from an
/// account's enrollment: an affected account that has opted in to nothing is
/// reported by no listing, has no analysed inventory, and no automation can be
/// started in it — the put having made it neither known nor automatable.
#[tokio::test]
async fn an_account_that_opted_in_to_nothing_is_automatable_nowhere() {
    let case = "root-put-with-one-account-opted-in";
    let (router, engine, organization) = emulator_with(&[
        (UNDER_OUTER, OptIn::OptedIn),
        (UNDER_INNER, OptIn::Absent),
        (UNDER_SIBLING, OptIn::Absent),
        (UNDER_ROOT, OptIn::Absent),
    ]);
    put(
        &router,
        &organizational_unit_target(&organization.root),
        ANY_ALLOWED,
        case,
    )
    .await;

    // The one account that opted in is served in full: its inventory is both
    // recorded and retrievable, and an automation of one of its actions runs.
    let eligible = stored_action_ids(&engine, UNDER_OUTER);
    assert!(
        !eligible.is_empty(),
        "case {case:?}: the configuration enables {UNDER_OUTER}, so its inventory is recorded"
    );
    assert_eq!(
        listed_action_ids(&router, UNDER_OUTER, case).await,
        eligible,
        "case {case:?}: the listing reports exactly the inventory the enabling put recorded"
    );
    let started = call_ok(
        &router,
        "StartAutomationEvent",
        &json!({"recommendedActionId": eligible[0]}),
        case,
    )
    .await;
    assert_eq!(
        string_member(&started, "recommendedActionId"),
        eligible[0],
        "case {case:?}: the automation is of the action the request named, got {started}"
    );

    // Every other affected account opted in to nothing, so the put left it
    // where it was: unknown to this service, with no inventory to list and no
    // action an automation can name.
    for account_id in [UNDER_INNER, UNDER_SIBLING, UNDER_ROOT] {
        let listed = listed_action_ids(&router, account_id, case).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: {account_id} opted in to nothing, so the put analysed nothing for it, \
             got {listed:?}"
        );
        let action_id = state::recommended_action_inventory(account_id)
            .into_iter()
            .map(|(action_id, _)| action_id)
            .next()
            .expect("the inventory of an account is non-empty");
        assert_refused(
            call(
                &router,
                "StartAutomationEvent",
                &json!({"recommendedActionId": action_id}),
            )
            .await,
            404,
            "ResourceNotFoundException",
            case,
        );
    }
}
