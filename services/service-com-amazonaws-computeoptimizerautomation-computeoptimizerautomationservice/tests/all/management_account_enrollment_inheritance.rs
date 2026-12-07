// SPDX-License-Identifier: CC0-1.0

//! What an organization enrollment configuration stored ABOVE the management
//! account does to that account.
//!
//! RULE: no organization enrollment configuration applies to the organization's
//! management account. One "can't be created for the management account"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
//! and one stored on an organizational unit (OU) or the organization root does
//! not reach it through the hierarchy either — "The rule doesn't apply to the
//! management account when the account is reached through an OU or the
//! organization root"
//! (`smithy_query(query="doc",shape="OrganizationConfiguration",member="organizationalUnitIds")`)
//! — even though the organization places that account inside the hierarchy. So
//! every reader of that account reports the organization rule mode set on the
//! account itself (`Direct`), else the default (`Default`, `NoneAllowed`), never
//! one a configuration supplies (`Applied` / `Inherited`), and the put neither
//! drops the mode the account carries nor restamps its update instant — while a
//! MEMBER account under the very same target does take that configuration.
//!
//! The rows span what the rule generalises over: the node the management account
//! sits under (the organization root, where `CreateOrganization` places it, an OU
//! one level down and an OU two levels down), a configuration on the node holding
//! it and on each node above that one, both `OrganizationRuleMode` values, and
//! the management account with and without a mode of its own.
//!
//! The hierarchy is a PRECONDITION written where the Organizations control plane
//! writes it — the root, the OUs and the node each account sits under are records
//! THAT service owns, which this one only reads
//! (`state::OrganizationHierarchy`) — because the Organizations operations that
//! move an account between nodes (`MoveAccount`, `CreateAccount`) are not
//! implemented yet. Everything the rule is asserted on goes over this service's
//! own wire. The refusal of a put that names the management account DIRECTLY is
//! [`crate::management_account_enrollment_target`]'s.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use super::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, string_member, timestamp,
};
use super::organization_configuration_opt_in_restriction::seed_compute_optimizer_opt_in;
use super::organization_enrollment_configurations::listed_account;

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")` — spelled out here
/// rather than imported so a wrong value in the implementation cannot make this
/// suite pass.
const ANY_ALLOWED: &str = "AnyAllowed";
const NONE_ALLOWED: &str = "NoneAllowed";

/// The `OrganizationRuleModeSourceType` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleModeSourceType")`.
const SOURCE_INHERITED: &str = "Inherited";
const SOURCE_DIRECT: &str = "Direct";
const SOURCE_DEFAULT: &str = "Default";

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`), none of
/// them the calling account: one directly under the organization root, one under
/// the OU below it, and one under the OU nested in that.
const MEMBER_UNDER_ROOT: &str = "111111111111";
const MEMBER_UNDER_OUTER: &str = "222222222222";
const MEMBER_UNDER_INNER: &str = "333333333333";

/// The organization the cases are resolved through: the root, an OU under it and
/// an OU nested in that one, each holding one member account.
struct Organization {
    root: String,
    outer: String,
    inner: String,
}

/// Which node of the organization holds the MANAGEMENT account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// Where `organizations:CreateOrganization` puts it: directly under the root.
    Root,
    /// One level down, under the OU below the root.
    Outer,
    /// Two levels down, under the OU nested in that one.
    Inner,
}

/// Which node a put stores its configuration on.
#[derive(Debug, Clone, Copy)]
enum Target {
    Root,
    Outer,
    Inner,
}

impl Organization {
    /// The id of the node `placement` names.
    fn node_of(&self, placement: Placement) -> &str {
        match placement {
            Placement::Root => &self.root,
            Placement::Outer => &self.outer,
            Placement::Inner => &self.inner,
        }
    }

    /// The id of the node `target` names.
    fn target_of(&self, target: Target) -> &str {
        match target {
            Target::Root => &self.root,
            Target::Outer => &self.outer,
            Target::Inner => &self.inner,
        }
    }

    /// The member account the organization places directly under `target`, which
    /// is the row that must TAKE the configuration a put stores there.
    fn member_under(&self, target: Target) -> &'static str {
        match target {
            Target::Root => MEMBER_UNDER_ROOT,
            Target::Outer => MEMBER_UNDER_OUTER,
            Target::Inner => MEMBER_UNDER_INNER,
        }
    }
}

/// Seed the organization every case is resolved through, with the management
/// account under the node `placement` names, and answer its node ids.
///
/// The ids, paths and ARNs are minted by the Organizations store's own writers,
/// so the fixture describes a hierarchy `CreateOrganizationalUnit` could have
/// produced; the member accounts are recorded the way `CreateOrganization`
/// records the management account — an `AccountRecord` plus the hierarchy edge
/// that says which node holds it. Moving the management account replaces its ONE
/// edge, so the hierarchy still holds it exactly once.
fn seed_organization(engine: &Arc<engine::InMemoryEngine>, placement: Placement) -> Organization {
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

    for (account_id, parent_id) in [
        (MEMBER_UNDER_ROOT, root.id.as_str()),
        (MEMBER_UNDER_OUTER, outer.as_str()),
        (MEMBER_UNDER_INNER, inner.as_str()),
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

    let organization = Organization {
        root: root.id.clone(),
        outer,
        inner,
    };

    if placement != Placement::Root {
        let management = state::caller_account_id();
        for children in guard.children.values_mut() {
            children.retain(|child| child.id != management);
        }
        guard
            .children
            .entry(organization.node_of(placement).to_string())
            .or_default()
            .push(organizations_state::ChildRef {
                id: management,
                child_type: organizations_state::CHILD_TYPE_ACCOUNT.to_string(),
            });
    }

    drop(guard);

    // Every member account of this organization has OPTED IN to Compute
    // Optimizer, which is what makes it one a configuration enables Automation
    // for and therefore one this service reports at all: the cases below read
    // each account's effective organization rule mode back through
    // `ListAccounts` (see
    // [`crate::organization_configuration_opt_in_restriction`], which owns the
    // rows where an account has opted in to nothing).
    for account_id in [MEMBER_UNDER_ROOT, MEMBER_UNDER_OUTER, MEMBER_UNDER_INNER] {
        seed_compute_optimizer_opt_in(engine, account_id);
    }

    organization
}

/// Store `mode` on the OU or organization root `target_id`.
async fn put_on_node(router: &MultiServiceRouter, target_id: &str, mode: &str, case: &str) {
    let stored = call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({
            "target": {"organizationalUnitId": target_id},
            "organizationRuleMode": mode,
        }),
        case,
    )
    .await;
    assert_eq!(
        stored,
        json!({}),
        "case {case:?}: the response models no member, got {stored}"
    );
}

/// Assert `account` reports `mode` as its organization rule mode, supplied by
/// `source_type` from `source_target_id`.
fn assert_effective_mode(
    account: &Value,
    mode: &str,
    source_type: &str,
    source_target_id: Option<&str>,
    case: &str,
) {
    assert_eq!(
        string_member(account, "organizationRuleMode"),
        mode,
        "case {case:?}: expected the effective organization rule mode {mode}, got {account}"
    );
    let source = member(account, "organizationRuleModeSource");
    assert_eq!(
        string_member(source, "sourceType"),
        source_type,
        "case {case:?}: expected sourceType {source_type}, got {account}"
    );
    assert_eq!(
        source.get("sourceTargetId").and_then(Value::as_str),
        source_target_id,
        "case {case:?}: expected sourceTargetId {source_target_id:?}, got {account}"
    );
}

/// One row: the case name, the node holding the management account, the node the
/// put stores its configuration on, the mode it stores, and whether the
/// management account carries a mode of its own (an association) beforehand.
type Row = (&'static str, Placement, Target, &'static str, bool);

/// A configuration on the management account's own node, or on any node above
/// it, never becomes that account's organization rule mode: the account reports
/// the mode set on itself, else the default, and the member account under the
/// same target takes the configuration.
#[tokio::test]
async fn a_configuration_above_the_management_account_is_not_its_rule_mode() {
    let rows: Vec<Row> = vec![
        // The placement `CreateOrganization` produces: directly under the root,
        // which is the node a configuration on the organization root sits on.
        (
            "under-the-root/on-the-root/none-allowed",
            Placement::Root,
            Target::Root,
            NONE_ALLOWED,
            false,
        ),
        (
            "under-the-root/on-the-root/any-allowed",
            Placement::Root,
            Target::Root,
            ANY_ALLOWED,
            false,
        ),
        (
            "under-the-root/on-the-root/associated",
            Placement::Root,
            Target::Root,
            NONE_ALLOWED,
            true,
        ),
        // One level down: the configuration is on the OU holding it, and then on
        // the root above that OU.
        (
            "under-an-organizational-unit/on-that-unit/none-allowed",
            Placement::Outer,
            Target::Outer,
            NONE_ALLOWED,
            false,
        ),
        (
            "under-an-organizational-unit/on-the-root-above-it/any-allowed",
            Placement::Outer,
            Target::Root,
            ANY_ALLOWED,
            false,
        ),
        (
            "under-an-organizational-unit/on-that-unit/associated",
            Placement::Outer,
            Target::Outer,
            ANY_ALLOWED,
            true,
        ),
        // Two levels down: the nested OU holding it, the OU above that, and the
        // root above both.
        (
            "under-a-nested-unit/on-that-unit/none-allowed",
            Placement::Inner,
            Target::Inner,
            NONE_ALLOWED,
            false,
        ),
        (
            "under-a-nested-unit/on-the-unit-above-it/none-allowed",
            Placement::Inner,
            Target::Outer,
            NONE_ALLOWED,
            false,
        ),
        (
            "under-a-nested-unit/on-the-root-above-it/any-allowed",
            Placement::Inner,
            Target::Root,
            ANY_ALLOWED,
            true,
        ),
    ];

    for (case, placement, target, mode, associated) in rows {
        // One fresh store per row, so each is judged on the state its own calls
        // put there.
        let (router, engine) = emulator_with_engine();
        let organization = seed_organization(&engine, placement);
        let management = state::caller_account_id();

        // The mode the management account carries of its OWN, which is what an
        // association writes and the one source a configuration must not
        // displace.
        let (own_mode, own_source) = if associated {
            call_ok(
                &router,
                "AssociateAccounts",
                &json!({"accountIds": [management.clone()]}),
                case,
            )
            .await;
            (ANY_ALLOWED, SOURCE_DIRECT)
        } else {
            (NONE_ALLOWED, SOURCE_DEFAULT)
        };
        // The precondition the rule is about: the organization reaches the
        // management account THROUGH the node the configuration will sit on, so
        // a resolution that only walked the hierarchy would hand that
        // configuration to it.
        let hierarchy = state::OrganizationHierarchy::read(&*engine);
        let ancestors = hierarchy.ancestors_of(&management);
        let target_id = organization.target_of(target).to_string();
        assert!(
            ancestors.contains(&target_id),
            "case {case:?}: the fixture must place the management account under {target_id}, got \
             {ancestors:?}"
        );

        let before = listed_account(&router, &management, case).await;
        assert_effective_mode(&before, own_mode, own_source, None, case);
        let before_updated = timestamp(&before, "lastUpdatedTimestamp", case);

        put_on_node(&router, organization.target_of(target), mode, case).await;

        // The management account: the configuration supplies it nothing, so the
        // mode and the source are the ones it had, and the put left its stored
        // enrollment — update instant included — exactly where it was.
        let after = listed_account(&router, &management, case).await;
        assert_effective_mode(&after, own_mode, own_source, None, case);
        assert_eq!(
            timestamp(&after, "lastUpdatedTimestamp", case),
            before_updated,
            "case {case:?}: the put changed nothing about the management account, so its update \
             instant stands, got {after}"
        );

        // The second reader of the same account agrees, and omits the member
        // that says a configuration applies to it.
        let own_read = call_ok(&router, "GetEnrollmentConfiguration", &json!({}), case).await;
        assert_eq!(
            string_member(&own_read, "organizationRuleMode"),
            own_mode,
            "case {case:?}: both readers of one account report one mode, got {own_read}"
        );
        assert_eq!(
            own_read.get("organizationEnrollmentConfigurationStatus"),
            None,
            "case {case:?}: the member is omitted for a management account, got {own_read}"
        );

        // The positive control: a MEMBER account under the very same target does
        // take the configuration, sourced from the node it is stored on — so the
        // rows above are about being the management account, not about a
        // configuration that reaches nobody.
        let member_account = organization.member_under(target);
        let listed_member = listed_account(&router, member_account, case).await;
        assert_effective_mode(
            &listed_member,
            mode,
            SOURCE_INHERITED,
            Some(organization.target_of(target)),
            case,
        );
    }
}

/// The association record of the management account SURVIVES a put above it: the
/// mode that association set is still the account's own afterwards, the
/// membership operations still accept that account, and a disassociation of it
/// still changes what the readers report — while the same operations are refused
/// for a member account the configuration does apply to.
#[tokio::test]
async fn a_put_above_the_management_account_leaves_its_association_in_place() {
    let (router, engine) = emulator_with_engine();
    let organization = seed_organization(&engine, Placement::Root);
    let management = state::caller_account_id();
    // The organization reaches the management account through its root, which is
    // the node the configuration below sits on.
    let hierarchy = state::OrganizationHierarchy::read(&*engine);
    assert_eq!(
        hierarchy.ancestors_of(&management),
        vec![organization.root.clone()],
        "case \"arrange\": the fixture must place the management account under the organization \
         root"
    );

    call_ok(
        &router,
        "AssociateAccounts",
        &json!({"accountIds": [management.clone(), MEMBER_UNDER_ROOT]}),
        "associate",
    )
    .await;
    put_on_node(&router, &organization.root, NONE_ALLOWED, "put-on-the-root").await;

    let listed = listed_account(&router, &management, "after-the-put").await;
    assert_effective_mode(&listed, ANY_ALLOWED, SOURCE_DIRECT, None, "after-the-put");

    // The member the configuration DOES apply to is the control: the membership
    // operations are refused for it — "Requests that include an account to which
    // an organization enrollment configuration applies are rejected" — while the
    // management account, which no configuration applies to, is still accepted.
    let refused = call(
        &router,
        "AssociateAccounts",
        &json!({"accountIds": [MEMBER_UNDER_ROOT]}),
    )
    .await;
    assert_refused(
        refused,
        400,
        "InvalidParameterValueException",
        "a-configured-member-account",
    );
    call_ok(
        &router,
        "AssociateAccounts",
        &json!({"accountIds": [management.clone()]}),
        "the-management-account-again",
    )
    .await;

    // And the disassociation of it changes what the readers report, which it
    // could not if the put had already dropped the record it rewrites.
    let disassociated = call_ok(
        &router,
        "DisassociateAccounts",
        &json!({"accountIds": [management.clone()]}),
        "disassociate",
    )
    .await;
    let reported: Vec<String> = member(&disassociated, "accountIds")
        .as_array()
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        reported,
        vec![management.clone()],
        "case \"disassociate\": the call reports the account it changed, got {disassociated}"
    );
    assert_effective_mode(
        &listed_account(&router, &management, "after-the-disassociation").await,
        NONE_ALLOWED,
        SOURCE_DIRECT,
        None,
        "after-the-disassociation",
    );
}
