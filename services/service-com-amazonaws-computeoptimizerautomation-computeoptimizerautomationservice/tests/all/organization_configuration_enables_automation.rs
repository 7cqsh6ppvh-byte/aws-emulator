// SPDX-License-Identifier: CC0-1.0

//! An organization enrollment configuration ENABLES Automation for the member
//! accounts its target affects.
//!
//! RULE: storing an organization enrollment configuration enables the Automation
//! feature for every member account the organization places at or under the
//! configuration's target THAT HAS OPTED IN to Compute Optimizer — the account's
//! enrollment reports the enabled status
//! and the recommended actions the analysis that enrollment starts produces are
//! recorded for it — whichever organization rule mode the configuration names,
//! and never for the organization's management account. "The organization
//! enrollment configuration sets the organization rule mode on the specified
//! account, organizational unit (OU), or organization root and enables Automation
//! for affected member accounts that have opted in to Compute Optimizer"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
//! and "[a]n organization enrollment configuration with either `AnyAllowed` or
//! `NoneAllowed` enables Automation for affected member accounts"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfigurationRequest",member="organizationRuleMode")`).
//!
//! Every member account of this suite's organization has opted in to Compute
//! Optimizer, so each case here is about the REACH of a configuration; which of
//! the accounts it reaches are eligible at all is the restriction asserted in
//! [`crate::organization_configuration_opt_in_restriction`].
//!
//! The rows span what the rule generalises over: both `OrganizationTargetType`s
//! (an account target and an OU target) and the organization root, both
//! `OrganizationRuleMode` values, a target one and two levels above the account,
//! an account beside the affected subtree, an account the organization does not
//! hold at all, and the management account the configuration must never reach.
//!
//! The hierarchy is a PRECONDITION written where the Organizations control plane
//! writes it — the root, the OUs and the node each member account sits under are
//! records THAT service owns, which this one only reads
//! (`state::OrganizationHierarchy`) — because the Organizations operations that
//! place an account under a node (`CreateAccount`, `MoveAccount`,
//! `InviteAccountToOrganization`) are not implemented yet. Everything the rule is
//! asserted on goes over this service's own wire.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use super::account_association::seed_enrollment;
use super::automation_rule_lifecycle::{call_ok, emulator_with_engine, member, string_member};
use super::organization_configuration_opt_in_restriction::seed_compute_optimizer_opt_in;

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")` — spelled out here
/// rather than imported so a wrong value in the implementation cannot make this
/// suite pass.
pub(crate) const ANY_ALLOWED: &str = "AnyAllowed";
pub(crate) const NONE_ALLOWED: &str = "NoneAllowed";

/// The `EnrollmentStatus` of an account the Automation feature is enabled for,
/// from `smithy_query(query="shape",shape="EnrollmentStatus")`: "Active -
/// Enables the Automation feature for your account"
/// (`UpdateEnrollmentConfigurationRequest$status`).
pub(crate) const ENABLED_STATUS: &str = "Active";

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`).
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// The `statusReason` the calling (management) account's seeded enrollment
/// carries, so that a write to THAT account's enrollment would be observable:
/// enabling Automation for an account drops the reason that explained the status
/// it was in.
pub(crate) const MANAGEMENT_STATUS_REASON: &str = "opt-in complete";

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`), none of
/// them the calling account: one directly under the outer OU, one in the OU
/// nested inside it, one in a sibling OU, one directly under the organization
/// root, and one the organization does not hold at all.
pub(crate) const UNDER_OUTER: &str = "111111111111";
pub(crate) const UNDER_INNER: &str = "222222222222";
pub(crate) const UNDER_SIBLING: &str = "333333333333";
pub(crate) const UNDER_ROOT: &str = "444444444444";
pub(crate) const OUTSIDE_THE_ORGANIZATION: &str = "555555555555";

/// Every member account this suite's organization holds, the management account
/// aside.
pub(crate) const MEMBERS: [&str; 4] = [UNDER_OUTER, UNDER_INNER, UNDER_SIBLING, UNDER_ROOT];

/// The organization the cases are resolved through, as the Organizations control
/// plane holds it: the root, an OU under it, an OU nested in that one, and a
/// sibling OU beside it.
pub(crate) struct Organization {
    pub(crate) root: String,
    pub(crate) outer: String,
    pub(crate) inner: String,
    pub(crate) sibling: String,
}

/// Seed the organization every case is resolved through and answer its node ids.
///
/// The ids, paths and ARNs are minted by the Organizations store's own writers,
/// so the fixture describes a hierarchy `CreateOrganizationalUnit` could have
/// produced; the member accounts are recorded the way `CreateOrganization`
/// records the management account — an `AccountRecord` plus the hierarchy edge
/// that says which node holds it.
pub(crate) fn seed_organization(engine: &Arc<engine::InMemoryEngine>) -> Organization {
    let organizations = organizations_state::service_state(&**engine)
        .expect("the engine bears the Organizations store");
    let mut guard = organizations.lock();
    guard.create_organization(organizations_state::DEFAULT_FEATURE_SET);
    let root = guard
        .root()
        .expect("a created organization has a root")
        .clone();
    let organization_id = guard
        .organization
        .as_ref()
        .expect("a created organization has a record")
        .id
        .clone();

    let unit = |guard: &mut organizations_state::ComAmazonawsOrganizationsAwsorganizationsv20161128State,
                    parent_id: &str,
                    name: &str| {
        let id = guard
            .mint_organizational_unit_id(root.suffix())
            .expect("an organizational unit id is minted");
        let path = guard
            .path_under(parent_id, &id)
            .expect("the parent has a path in the organization");
        guard.insert_organizational_unit(organizations_state::OrganizationalUnitRecord {
            arn: engine::emulator_arn(
                organizations_state::ARN_SERVICE,
                organizations_state::ARN_REGION,
                &format!("ou/{organization_id}/{id}"),
            ),
            id: id.clone(),
            name: name.to_string(),
            parent_id: parent_id.to_string(),
            path,
            tags: Vec::new(),
        });
        id
    };
    let outer = unit(&mut guard, &root.id, "Outer");
    let inner = unit(&mut guard, &outer, "Inner");
    let sibling = unit(&mut guard, &root.id, "Sibling");

    for (account_id, parent_id) in [
        (UNDER_OUTER, outer.as_str()),
        (UNDER_INNER, inner.as_str()),
        (UNDER_SIBLING, sibling.as_str()),
        (UNDER_ROOT, root.id.as_str()),
    ] {
        guard.accounts.insert(
            account_id.to_string(),
            organizations_state::AccountRecord {
                arn: engine::emulator_arn(
                    organizations_state::ARN_SERVICE,
                    organizations_state::ARN_REGION,
                    &format!("account/{organization_id}/{account_id}"),
                ),
                id: account_id.to_string(),
                email: format!("{account_id}@example.com"),
                name: format!("member-{account_id}"),
                status: organizations_state::ACCOUNT_STATUS_ACTIVE.to_string(),
                joined_method: organizations_state::ACCOUNT_JOINED_METHOD_CREATED.to_string(),
                joined_timestamp: state::now(),
            },
        );
        guard
            .children
            .entry(parent_id.to_string())
            .or_default()
            .push(organizations_state::ChildRef {
                id: account_id.to_string(),
                child_type: organizations_state::CHILD_TYPE_ACCOUNT.to_string(),
            });
    }

    Organization {
        root: root.id.clone(),
        outer,
        inner,
        sibling,
    }
}

/// The `accountId` member of the `OrganizationTarget` union.
pub(crate) fn account_target(account_id: &str) -> Value {
    json!({"accountId": account_id})
}

/// The `organizationalUnitId` member of the `OrganizationTarget` union.
pub(crate) fn organizational_unit_target(id: &str) -> Value {
    json!({"organizationalUnitId": id})
}

/// Store `mode` on `target`.
pub(crate) async fn put(router: &MultiServiceRouter, target: &Value, mode: &str, case: &str) {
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

/// Every `AccountInfo` `ListAccounts` reports, walked to the end so no case
/// depends on a page size.
async fn listed_accounts(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let mut walked: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let page = call_ok(router, "ListAccounts", &request, case).await;
        walked.extend(
            member(&page, "accounts")
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        token = page
            .get("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if token.is_none() {
            return walked;
        }
        assert!(
            walked.len() <= state::MAX_ENROLLED_ACCOUNTS,
            "case {case:?}: the walk must terminate, walked {} accounts",
            walked.len()
        );
    }
}

/// The `AccountInfo` `ListAccounts` reports for `account_id`, or `None` when this
/// service knows no such account.
pub(crate) async fn listed_account(
    router: &MultiServiceRouter,
    account_id: &str,
    case: &str,
) -> Option<Value> {
    listed_accounts(router, case)
        .await
        .into_iter()
        .find(|row| string_member(row, "accountId") == account_id)
}

/// The `recommendedActionId`s the store holds for `account_id`, read where the
/// enrolling operations record them.
pub(crate) fn stored_action_ids(
    engine: &Arc<engine::InMemoryEngine>,
    account_id: &str,
) -> Vec<String> {
    let service_state =
        state::service_state(&**engine).expect("the engine bears this service's state");
    let guard = service_state.lock();
    state::recommended_action_inventory(account_id)
        .into_iter()
        .filter(|(action_id, _)| guard.recommended_actions.contains(action_id))
        .map(|(action_id, _)| action_id)
        .collect()
}

/// The `recommendedActionId`s `ListRecommendedActions` reports for `account_id`,
/// walked to the end so no case depends on a page size.
async fn listed_action_ids(
    router: &MultiServiceRouter,
    account_id: &str,
    case: &str,
) -> Vec<String> {
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({"filters": [{"name": "AccountId", "values": [account_id]}]});
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let page = call_ok(router, "ListRecommendedActions", &request, case).await;
        walked.extend(
            member(&page, "recommendedActions")
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|action| string_member(action, "recommendedActionId")),
        );
        token = page
            .get("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if token.is_none() {
            return walked;
        }
        assert!(
            walked.len() <= 1_000,
            "case {case:?}: the walk must terminate, walked {} actions",
            walked.len()
        );
    }
}

/// A harness whose organization is seeded, whose calling (management) account is
/// opted in with a `statusReason`, so a write to its enrollment would show, and
/// each of whose member accounts has opted in to Compute Optimizer — the
/// eligibility a configuration enables Automation for them under.
pub(crate) fn emulator_with_an_organization(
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
    for account_id in MEMBERS {
        seed_compute_optimizer_opt_in(&engine, account_id);
    }
    (router, engine, organization)
}

/// One row of the enabling table: the case name, how the put names its target in
/// the seeded organization, the organization rule mode it stores, and the member
/// accounts the configuration enables Automation for.
type EnablingRow = (
    &'static str,
    fn(&Organization) -> Value,
    &'static str,
    Vec<&'static str>,
);

/// A put enables Automation for exactly the member accounts its target affects:
/// each of them is reported with the enabled status and holds the inventory its
/// enrollment's analysis produces, while an account the target does not reach is
/// not enabled — and the management account is never touched.
#[tokio::test]
async fn a_put_enables_automation_for_the_member_accounts_its_target_affects() {
    // (case, how the target is named, the mode, the member accounts it enables)
    let rows: Vec<EnablingRow> = vec![
        (
            "an-organizational-unit-any-allowed",
            |organization| organizational_unit_target(&organization.outer),
            ANY_ALLOWED,
            // The account directly under the OU and the one in the OU nested
            // inside it: a configuration covers the nodes beneath its target.
            vec![UNDER_OUTER, UNDER_INNER],
        ),
        (
            "a-nested-organizational-unit-none-allowed",
            |organization| organizational_unit_target(&organization.inner),
            NONE_ALLOWED,
            vec![UNDER_INNER],
        ),
        (
            "the-organization-root-any-allowed",
            |organization| organizational_unit_target(&organization.root),
            ANY_ALLOWED,
            MEMBERS.to_vec(),
        ),
        (
            "a-sibling-organizational-unit-none-allowed",
            |organization| organizational_unit_target(&organization.sibling),
            NONE_ALLOWED,
            vec![UNDER_SIBLING],
        ),
        (
            "a-member-account-any-allowed",
            |_| account_target(UNDER_ROOT),
            ANY_ALLOWED,
            vec![UNDER_ROOT],
        ),
        (
            "a-member-account-none-allowed",
            |_| account_target(UNDER_OUTER),
            NONE_ALLOWED,
            vec![UNDER_OUTER],
        ),
        (
            // No member account of the organization, so the configuration the
            // put stores enables Automation for nobody.
            "an-account-outside-the-organization",
            |_| account_target(OUTSIDE_THE_ORGANIZATION),
            ANY_ALLOWED,
            Vec::new(),
        ),
    ];

    for (case, target_of, mode, enabled) in rows {
        let (router, engine, organization) = emulator_with_an_organization();
        let target = target_of(&organization);
        put(&router, &target, mode, case).await;

        for account_id in &enabled {
            let every_account = listed_accounts(&router, case).await;
            let Some(account) = listed_account(&router, account_id, case).await else {
                panic!(
                    "case {case:?}: {account_id} is affected by the configuration, so this \
                     service must know it, got {every_account:?}"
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
                mode,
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

        // An account the target does not reach is enabled by nothing, so this
        // service holds no entry for it at all.
        for account_id in MEMBERS
            .iter()
            .chain([&OUTSIDE_THE_ORGANIZATION])
            .filter(|account_id| !enabled.contains(account_id))
        {
            let untouched = listed_account(&router, account_id, case).await;
            assert!(
                untouched.is_none(),
                "case {case:?}: the configuration does not reach {account_id}, so nothing enables \
                 it, got {untouched:?}"
            );
            assert!(
                stored_action_ids(&engine, account_id).is_empty(),
                "case {case:?}: an account nothing enabled has no analysed actions, got {:?}",
                stored_action_ids(&engine, account_id)
            );
        }

        // "Organization enrollment configurations can't be created for the
        // management account", and an account reached through an OU or the
        // organization root is not the management account either, so the
        // management account's enrollment is left exactly as it was — the reason
        // its status carries included.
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

/// What an ENABLED member account's inventory is for: the management account
/// lists, previews and automates it. A configuration that permits organization
/// rules to apply to the account (`AnyAllowed`) is what brings that inventory
/// into the caller's retrieval scope; `NoneAllowed` enables Automation for the
/// account without permitting it, so the same inventory is recorded and stays
/// outside the scope until a later put permits it.
#[tokio::test]
async fn an_enabled_accounts_inventory_is_what_the_organization_lists_and_automates() {
    let (router, engine, organization) = emulator_with_an_organization();
    let case = "none-allowed-enables-without-permitting";

    put(
        &router,
        &organizational_unit_target(&organization.outer),
        NONE_ALLOWED,
        case,
    )
    .await;
    let recorded = stored_action_ids(&engine, UNDER_OUTER);
    assert!(
        !recorded.is_empty(),
        "case {case:?}: a NoneAllowed configuration enables Automation for the account, so its \
         inventory is recorded, got {recorded:?}"
    );
    assert!(
        listed_action_ids(&router, UNDER_OUTER, case).await.is_empty(),
        "case {case:?}: NoneAllowed does not permit organization rules to apply to the account, \
         so the management account retrieves nothing of it"
    );

    // The same target, now permitting organization rules: the inventory the
    // first put recorded is what the listing reports, and `StartAutomationEvent`
    // resolves one of its ids against the same store.
    let case = "any-allowed-brings-it-into-the-retrieval-scope";
    put(
        &router,
        &organizational_unit_target(&organization.outer),
        ANY_ALLOWED,
        case,
    )
    .await;
    let listed = listed_action_ids(&router, UNDER_OUTER, case).await;
    assert_eq!(
        listed, recorded,
        "case {case:?}: the listing reports exactly the inventory the enabling put recorded, got \
         {listed:?}"
    );

    let started = call_ok(
        &router,
        "StartAutomationEvent",
        &json!({"recommendedActionId": recorded[0]}),
        case,
    )
    .await;
    assert_eq!(
        string_member(&started, "recommendedActionId"),
        recorded[0],
        "case {case:?}: the automation is of the action the request named, got {started}"
    );
    let events = call_ok(
        &router,
        "ListAutomationEvents",
        &json!({"filters": [{"name": "AccountId", "values": [UNDER_OUTER]}]}),
        case,
    )
    .await;
    let rows = member(&events, "automationEvents")
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        rows.iter()
            .map(|row| string_member(row, "recommendedActionId"))
            .collect::<Vec<String>>(),
        vec![recorded[0].clone()],
        "case {case:?}: the automation ran in the enabled member account, so its event is \
         reported for that account, got {events}"
    );
}

/// A repeated put enables nothing twice — the account's stored enrollment and
/// inventory are left exactly as they were — and a DELETE leaves the accounts the
/// configuration enabled enabled: "Automation stays enabled for affected accounts
/// and earlier account associations aren't restored".
#[tokio::test]
async fn a_repeat_changes_nothing_and_a_delete_leaves_the_accounts_enabled() {
    let (router, engine, organization) = emulator_with_an_organization();
    let target = organizational_unit_target(&organization.outer);

    put(&router, &target, ANY_ALLOWED, "first-put").await;
    let enabled = listed_account(&router, UNDER_INNER, "first-put")
        .await
        .expect("the configuration enabled the account");
    let recorded = stored_action_ids(&engine, UNDER_INNER);

    put(&router, &target, ANY_ALLOWED, "repeat").await;
    let repeated = listed_account(&router, UNDER_INNER, "repeat")
        .await
        .expect("the account stays known");
    assert_eq!(
        repeated, enabled,
        "case \"repeat\": a put that repeats the stored configuration changes nothing about the \
         accounts it affects, not even their update instant, got {repeated}"
    );
    assert_eq!(
        stored_action_ids(&engine, UNDER_INNER),
        recorded,
        "case \"repeat\": the inventory is recorded once, not once per put"
    );

    call_ok(
        &router,
        "DeleteOrganizationEnrollmentConfiguration",
        &json!({"target": target, "configurationTypes": [CONFIGURATION_TYPE]}),
        "delete",
    )
    .await;
    let after_delete = listed_account(&router, UNDER_INNER, "delete")
        .await
        .expect("a deleted configuration leaves the account known");
    assert_eq!(
        string_member(&after_delete, "status"),
        ENABLED_STATUS,
        "case \"delete\": Automation stays enabled for the accounts the configuration affected, \
         got {after_delete}"
    );
    assert_eq!(
        string_member(&after_delete, "organizationRuleMode"),
        NONE_ALLOWED,
        "case \"delete\": with no configuration left and no setting of its own, the account is at \
         the default rule mode, got {after_delete}"
    );
    assert_eq!(
        stored_action_ids(&engine, UNDER_INNER),
        recorded,
        "case \"delete\": the analysis the enrollment produced is left where it was"
    );
}
