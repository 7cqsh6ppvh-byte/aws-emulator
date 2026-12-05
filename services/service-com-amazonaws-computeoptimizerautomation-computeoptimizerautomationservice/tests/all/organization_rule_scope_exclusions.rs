// SPDX-License-Identifier: CC0-1.0

//! What an organization configuration EXCLUDES is held to no standing, on both
//! calls that write a rule's scope.
//!
//! The rule under test: a call that writes an organization rule's
//! `organizationConfiguration` is held to the documented standing of the ids
//! that configuration actually puts the rule into effect in — the association of
//! each INCLUDED account and the effective organization rule mode of each
//! INCLUDED OU or organization root — and exclusions take precedence over
//! inclusions ("Exclusions take precedence over inclusions. An account that is in
//! an included OU and is also excluded is excluded."), so an id the same
//! configuration excludes scopes the rule nowhere and no standing is demanded for
//! it. An included id that is NOT excluded is still judged, and a refusal is the
//! 403 `AccessDeniedException` the gate has always given.
//!
//! The rows span what the rule generalises over: which of the four scope members
//! name the id (an account, an OU, the organization root), how many ids the
//! inclusion names (one, two, and the 50 accounts / 150 OUs the model's
//! `OrganizationConfigurationAccountIds` and
//! `OrganizationConfigurationOrganizationalUnitIds` allow), how many of them the
//! exclusion covers (all, all but one, none, a different id entirely), the
//! standing each included id is in (an associated account, an account that was
//! never associated, the caller's own account, an `AnyAllowed` OU, an OU left at
//! the default mode), and both halves of the scope at once. A list one id PAST
//! its modelled maximum is refused at the boundary before the standing check
//! runs, which is what keeps every one of the four lists bounded.
//!
//! Every call goes over the wire — an awsJson1_0 `POST /` through the same
//! [`MultiServiceRouter`] the emulator binary mounts, through the harness
//! `automation_rule_lifecycle` owns — so a case is judged on standing some call
//! actually stored. The cases where the EXCLUSION reaches an id through the
//! organization hierarchy (an account under an excluded OU, an included OU under
//! an excluded parent) need the Organizations control plane mounted beside this
//! one, so they live in the cross-service suite
//! `compute_optimizer_organization_rule_scope_exclusions`.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator, member, minimal_rule, string_member,
};
// The access-denied answer this suite asserts is the one the initiation gate
// already states (the same status, error code and wording), and the account-id
// and rule-count helpers are the scope gate's, so both are imported rather than
// written again.
use crate::member_account_association_gate::assert_access_denied;
use crate::organization_rule_scope_gate::{member_ids, rule_count};

/// The one member account this suite ASSOCIATES, so a row can name an account
/// the caller may automate in beside one it may not.
const ASSOCIATED_MEMBER: &str = "100000000001";

/// Target ids of OUs and of the organization root, each matching
/// `OrganizationalUnitId`'s modelled
/// `^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`. A configuration is
/// judged on the mode stored against the id it names, so these need no
/// organization to exist.
const ROOT: &str = "r-abcd";
const OU_ANY_ALLOWED: &str = "ou-abcd-10000001";
const OU_AT_THE_DEFAULT_MODE: &str = "ou-abcd-20000001";
const OU_AT_THE_DEFAULT_MODE_TWO: &str = "ou-abcd-20000002";
const OU_NAMED_BY_NO_INCLUSION: &str = "ou-abcd-30000001";

/// The largest `organizationalUnitIds` / `excludedOrganizationalUnitIds` the
/// model admits: both target
/// `OrganizationConfigurationOrganizationalUnitIds`, whose modelled length is
/// 1..=150.
const MAX_ORGANIZATIONAL_UNIT_IDS: usize = 150;

/// `count` distinct OU ids in the modelled `OrganizationalUnitId` form,
/// numbered from `first`. None of them carries a stored configuration, so each
/// is at the default organization rule mode.
fn unit_ids(first: usize, count: usize) -> Vec<String> {
    (first..first + count)
        .map(|n| format!("ou-abcd-{n:08}"))
        .collect()
}

/// A row of the table: the four scope members the configuration carries, and
/// whether the write is served.
struct Row {
    case: &'static str,
    account_ids: Vec<String>,
    organizational_unit_ids: Vec<String>,
    excluded_account_ids: Vec<String>,
    excluded_organizational_unit_ids: Vec<String>,
    served: bool,
}

impl Row {
    /// A row naming none of the four members; each case fills the ones it is
    /// about.
    fn new(case: &'static str, served: bool) -> Self {
        Self {
            case,
            account_ids: Vec::new(),
            organizational_unit_ids: Vec::new(),
            excluded_account_ids: Vec::new(),
            excluded_organizational_unit_ids: Vec::new(),
            served,
        }
    }

    fn accounts(mut self, account_ids: &[String]) -> Self {
        self.account_ids = account_ids.to_vec();
        self
    }

    fn units(mut self, unit_ids: &[String]) -> Self {
        self.organizational_unit_ids = unit_ids.to_vec();
        self
    }

    fn excluding_accounts(mut self, account_ids: &[String]) -> Self {
        self.excluded_account_ids = account_ids.to_vec();
        self
    }

    fn excluding_units(mut self, unit_ids: &[String]) -> Self {
        self.excluded_organizational_unit_ids = unit_ids.to_vec();
        self
    }

    /// The `organizationConfiguration` this row sends: a member the row leaves
    /// empty is not sent at all, because the model allows each of the four lists
    /// only at length 1 and above.
    fn configuration(&self) -> Value {
        let mut configuration = json!({"ruleApplyOrder": "BeforeAccountRules"});
        for (name, ids) in [
            ("accountIds", &self.account_ids),
            ("organizationalUnitIds", &self.organizational_unit_ids),
            ("excludedAccountIds", &self.excluded_account_ids),
            (
                "excludedOrganizationalUnitIds",
                &self.excluded_organizational_unit_ids,
            ),
        ] {
            if !ids.is_empty() {
                configuration[name] = json!(ids);
            }
        }
        configuration
    }
}

/// One id, as a one-element list — the shape the scope members take.
fn one(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// The table: every arrangement of inclusion and exclusion over both halves of
/// the scope.
fn rows() -> Vec<Row> {
    let caller = state::caller_account_id();
    let associated = one(ASSOCIATED_MEMBER);
    // Accounts no `AssociateAccounts` call ever named, so each is at the default
    // organization rule mode and may not be automated in.
    let never_associated = member_ids(200_001, 1);
    let never_associated_two = member_ids(200_002, 1);
    // The largest `accountIds` the model admits (1..=50), none of them
    // associated.
    let fifty = member_ids(300_001, state::MAX_ACCOUNT_IDS_PER_REQUEST);
    let fifty_less_one: Vec<String> = fifty
        .iter()
        .take(state::MAX_ACCOUNT_IDS_PER_REQUEST - 1)
        .cloned()
        .collect();
    let every_unit = unit_ids(400_001, MAX_ORGANIZATIONAL_UNIT_IDS);
    let every_unit_less_one: Vec<String> = every_unit
        .iter()
        .take(MAX_ORGANIZATIONAL_UNIT_IDS - 1)
        .cloned()
        .collect();

    vec![
        // An account that may not be automated in, excluded by the same
        // configuration that names it.
        Row::new("an-unassociated-account-named-and-excluded", true)
            .accounts(&never_associated)
            .excluding_accounts(&never_associated),
        Row::new("an-unassociated-account-excluded-beside-an-associated-one", true)
            .accounts(
                &associated
                    .iter()
                    .chain(never_associated.iter())
                    .cloned()
                    .collect::<Vec<String>>(),
            )
            .excluding_accounts(&never_associated),
        // An exclusion naming some OTHER id leaves the included one judged.
        Row::new("an-unassociated-account-with-another-account-excluded", false)
            .accounts(&never_associated)
            .excluding_accounts(&never_associated_two),
        Row::new("an-unassociated-account-with-an-ou-excluded", false)
            .accounts(&never_associated)
            .excluding_units(&one(OU_NAMED_BY_NO_INCLUSION)),
        Row::new("two-unassociated-accounts-with-one-of-them-excluded", false)
            .accounts(
                &never_associated
                    .iter()
                    .chain(never_associated_two.iter())
                    .cloned()
                    .collect::<Vec<String>>(),
            )
            .excluding_accounts(&never_associated),
        Row::new("fifty-unassociated-accounts-all-excluded", true)
            .accounts(&fifty)
            .excluding_accounts(&fifty),
        Row::new("fifty-unassociated-accounts-with-one-not-excluded", false)
            .accounts(&fifty)
            .excluding_accounts(&fifty_less_one),
        // An exclusion never makes a servable scope unservable.
        Row::new("the-callers-own-account-named-and-excluded", true)
            .accounts(&one(&caller))
            .excluding_accounts(&one(&caller)),
        Row::new("an-associated-account-named-and-excluded", true)
            .accounts(&associated)
            .excluding_accounts(&associated),
        // The OU half of the scope, judged by the effective organization rule
        // mode of each included node.
        Row::new("an-ou-at-the-default-mode-included-and-excluded", true)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_units(&one(OU_AT_THE_DEFAULT_MODE)),
        Row::new("an-ou-at-the-default-mode", false).units(&one(OU_AT_THE_DEFAULT_MODE)),
        Row::new("an-ou-at-the-default-mode-with-another-ou-excluded", false)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_units(&one(OU_NAMED_BY_NO_INCLUSION)),
        Row::new("an-ou-at-the-default-mode-with-an-account-excluded", false)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_accounts(&never_associated),
        Row::new("two-ous-at-the-default-mode-with-one-of-them-excluded", false)
            .units(&[
                OU_AT_THE_DEFAULT_MODE.to_string(),
                OU_AT_THE_DEFAULT_MODE_TWO.to_string(),
            ])
            .excluding_units(&one(OU_AT_THE_DEFAULT_MODE)),
        Row::new("two-ous-at-the-default-mode-both-excluded", true)
            .units(&[
                OU_AT_THE_DEFAULT_MODE.to_string(),
                OU_AT_THE_DEFAULT_MODE_TWO.to_string(),
            ])
            .excluding_units(&[
                OU_AT_THE_DEFAULT_MODE.to_string(),
                OU_AT_THE_DEFAULT_MODE_TWO.to_string(),
            ]),
        Row::new("the-organization-root-included-and-excluded", true)
            .units(&one(ROOT))
            .excluding_units(&one(ROOT)),
        Row::new("an-any-allowed-ou-included-and-excluded", true)
            .units(&one(OU_ANY_ALLOWED))
            .excluding_units(&one(OU_ANY_ALLOWED)),
        Row::new("an-any-allowed-ou", true).units(&one(OU_ANY_ALLOWED)),
        Row::new("one-hundred-and-fifty-ous-at-the-default-mode-all-excluded", true)
            .units(&every_unit)
            .excluding_units(&every_unit),
        Row::new(
            "one-hundred-and-fifty-ous-at-the-default-mode-with-one-not-excluded",
            false,
        )
        .units(&every_unit)
        .excluding_units(&every_unit_less_one),
        // Both halves at once: each is judged on its own.
        Row::new("an-unservable-account-and-an-unservable-ou-both-excluded", true)
            .accounts(&never_associated)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_accounts(&never_associated)
            .excluding_units(&one(OU_AT_THE_DEFAULT_MODE)),
        Row::new("an-excluded-account-beside-an-unservable-ou", false)
            .accounts(&never_associated)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_accounts(&never_associated),
        Row::new("an-excluded-ou-beside-an-unservable-account", false)
            .accounts(&never_associated)
            .units(&one(OU_AT_THE_DEFAULT_MODE))
            .excluding_units(&one(OU_AT_THE_DEFAULT_MODE)),
    ]
}

/// The standing every row is judged against, arranged over the wire: one
/// associated member account, and one OU whose effective organization rule mode
/// is `AnyAllowed`. Every other id the table names is left where it was, which
/// is the default mode.
async fn arrange_standing(router: &MultiServiceRouter) {
    call_ok(
        router,
        "AssociateAccounts",
        &json!({"accountIds": [ASSOCIATED_MEMBER]}),
        "arrange-the-association",
    )
    .await;
    call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({
            "target": {"organizationalUnitId": OU_ANY_ALLOWED},
            "organizationRuleMode": state::ORGANIZATION_RULE_MODE_ANY_ALLOWED,
        }),
        "arrange-the-ou-mode",
    )
    .await;
}

/// A create request for an `OrganizationRule` carrying `configuration`.
fn create_request(name: &str, configuration: Value) -> Value {
    let mut request = minimal_rule(name);
    request["ruleType"] = json!("OrganizationRule");
    request["organizationConfiguration"] = configuration;
    request
}

/// A create is held to the standing of the ids its configuration leaves in
/// effect: a row whose unservable ids are all excluded is served and round-trips
/// its configuration through `GetAutomationRule`, and a row that leaves one
/// unservable id included is refused 403 `AccessDeniedException` and stores
/// nothing.
#[tokio::test]
async fn a_create_judges_only_the_ids_its_configuration_does_not_exclude() {
    let router = emulator();
    arrange_standing(&router).await;

    let mut stored = rule_count(&router, "initial").await;
    for row in rows() {
        let case = row.case;
        let request = create_request(case, row.configuration());
        let answer = call(&router, "CreateAutomationRule", &request).await;

        if row.served {
            let (status, body) = answer;
            assert_eq!(
                status, 200,
                "case {case:?}: a scope that puts the rule into effect only where the caller's \
                 standing allows is created, got {status} and {body}"
            );
            let rule_arn = string_member(&body, "ruleArn");
            let fetched = call_ok(
                &router,
                "GetAutomationRule",
                &json!({"ruleArn": rule_arn}),
                case,
            )
            .await;
            assert_eq!(
                member(&fetched, "organizationConfiguration"),
                member(&request, "organizationConfiguration"),
                "case {case:?}: the stored scope must read back as it was written, got {fetched}"
            );
            stored += 1;
        } else {
            assert_access_denied(answer, case);
        }

        let count = rule_count(&router, case).await;
        assert_eq!(
            count, stored,
            "case {case:?}: only a served create adds a rule to the store, expected {stored}, \
             got {count}"
        );
    }
}

/// Every one of the four scope members is BOUNDED before the standing check
/// sees it: `accountIds` and `excludedAccountIds` target
/// `OrganizationConfigurationAccountIds` (modelled length 1..=50) and the two OU
/// members target `OrganizationConfigurationOrganizationalUnitIds` (1..=150), so
/// a list one id past its maximum is refused 400
/// `InvalidParameterValueException` naming that member, on both write paths,
/// while a list AT the maximum is judged by the standing check.
#[tokio::test]
async fn a_scope_list_past_its_modelled_maximum_is_refused_before_the_standing_check() {
    let router = emulator();
    arrange_standing(&router).await;

    // (case, the member, the ids one past its maximum, the maximum)
    let rows: Vec<(&str, &str, Vec<String>, usize)> = vec![
        (
            "account-ids",
            "accountIds",
            member_ids(500_001, state::MAX_ACCOUNT_IDS_PER_REQUEST + 1),
            state::MAX_ACCOUNT_IDS_PER_REQUEST,
        ),
        (
            "excluded-account-ids",
            "excludedAccountIds",
            member_ids(600_001, state::MAX_ACCOUNT_IDS_PER_REQUEST + 1),
            state::MAX_ACCOUNT_IDS_PER_REQUEST,
        ),
        (
            "organizational-unit-ids",
            "organizationalUnitIds",
            unit_ids(700_001, MAX_ORGANIZATIONAL_UNIT_IDS + 1),
            MAX_ORGANIZATIONAL_UNIT_IDS,
        ),
        (
            "excluded-organizational-unit-ids",
            "excludedOrganizationalUnitIds",
            unit_ids(800_001, MAX_ORGANIZATIONAL_UNIT_IDS + 1),
            MAX_ORGANIZATIONAL_UNIT_IDS,
        ),
    ];

    // A rule to re-scope, so the same lists are judged on the update path too.
    let created = call_ok(
        &router,
        "CreateAutomationRule",
        &create_request(
            "bounded-scope-lists",
            json!({"ruleApplyOrder": "BeforeAccountRules", "accountIds": [ASSOCIATED_MEMBER]}),
        ),
        "create",
    )
    .await;
    let rule_arn = string_member(&created, "ruleArn");
    let revision = member(&created, "ruleRevision")
        .as_i64()
        .expect("the create reports the rule revision");

    for (case, name, ids, maximum) in rows {
        let mut configuration = json!({"ruleApplyOrder": "BeforeAccountRules"});
        configuration[name] = json!(ids);
        for (path, operation, request) in [
            (
                "create",
                "CreateAutomationRule",
                create_request("bounded-scope-list", configuration.clone()),
            ),
            (
                "update",
                "UpdateAutomationRule",
                json!({
                    "ruleArn": rule_arn,
                    "ruleRevision": revision,
                    "organizationConfiguration": configuration,
                }),
            ),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            let case = format!("{case}-on-{path}");
            assert_refused(
                (status, body.clone()),
                400,
                "InvalidParameterValueException",
                &case,
            );
            let message = string_member(&body, "message");
            assert!(
                message.contains(&format!("organizationConfiguration.{name}"))
                    && message.contains(&maximum.to_string()),
                "case {case:?}: the refusal must name the member and its maximum, got {message:?}"
            );
        }
    }

    // The rule the over-long lists were refused for is untouched, and a list AT
    // its maximum reaches the standing check: fifty unassociated accounts are
    // refused 403, not 400.
    let fetched = call_ok(
        &router,
        "GetAutomationRule",
        &json!({"ruleArn": rule_arn}),
        "untouched",
    )
    .await;
    assert_eq!(
        member(&fetched, "ruleRevision").as_i64(),
        Some(revision),
        "case \"untouched\": a refused write leaves the stored rule as it was, got {fetched}"
    );
    let at_the_maximum = member_ids(900_001, state::MAX_ACCOUNT_IDS_PER_REQUEST);
    assert_access_denied(
        call(
            &router,
            "CreateAutomationRule",
            &create_request(
                "fifty-unassociated-accounts",
                json!({
                    "ruleApplyOrder": "BeforeAccountRules",
                    "accountIds": at_the_maximum,
                }),
            ),
        )
        .await,
        "fifty-unassociated-accounts-at-the-maximum",
    );
}

/// An update is held to the same rule over the configuration it WRITES: a
/// re-scoping whose unservable ids are all excluded is served and is what a later
/// reader sees, and one that leaves an unservable id included is refused 403 and
/// leaves the stored rule — configuration and revision — exactly as it was.
#[tokio::test]
async fn an_update_judges_only_the_ids_its_configuration_does_not_exclude() {
    let router = emulator();
    arrange_standing(&router).await;

    let created = call_ok(
        &router,
        "CreateAutomationRule",
        &create_request(
            "update-scope-exclusions",
            json!({"ruleApplyOrder": "BeforeAccountRules", "accountIds": [ASSOCIATED_MEMBER]}),
        ),
        "create",
    )
    .await;
    let rule_arn = string_member(&created, "ruleArn");
    let mut stored_scope = member(&created, "organizationConfiguration").clone();
    let mut revision = member(&created, "ruleRevision")
        .as_i64()
        .expect("the create reports the rule revision");

    for row in rows() {
        let case = row.case;
        let configuration = row.configuration();
        let request = json!({
            "ruleArn": rule_arn,
            "ruleRevision": revision,
            "organizationConfiguration": configuration,
        });
        let answer = call(&router, "UpdateAutomationRule", &request).await;

        if row.served {
            let (status, body) = answer;
            assert_eq!(
                status, 200,
                "case {case:?}: a re-scoping that puts the rule into effect only where the \
                 caller's standing allows is served, got {status} and {body}"
            );
            revision += 1;
            stored_scope = configuration;
        } else {
            assert_access_denied(answer, case);
        }

        let fetched = call_ok(
            &router,
            "GetAutomationRule",
            &json!({"ruleArn": rule_arn}),
            case,
        )
        .await;
        assert_eq!(
            member(&fetched, "ruleRevision").as_i64(),
            Some(revision),
            "case {case:?}: only a served update bumps the revision, got {fetched}"
        );
        assert_eq!(
            member(&fetched, "organizationConfiguration"),
            &stored_scope,
            "case {case:?}: the stored scope is the last one an update was served for, got \
             {fetched}"
        );
    }
}
