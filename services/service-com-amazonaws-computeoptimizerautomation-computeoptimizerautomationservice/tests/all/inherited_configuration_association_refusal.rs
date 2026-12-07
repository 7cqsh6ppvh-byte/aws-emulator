// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REJECTION `AssociateAccounts` documents, for the
//! half of it that reaches an account THROUGH the organization hierarchy.
//!
//! The rule under test: an association request is refused when `accountIds`
//! names an account an organization enrollment configuration applies to —
//! "Requests that include an account to which an organization enrollment
//! configuration applies are rejected"
//! (`smithy_query(query="doc",shape="AssociateAccounts")`) — and a configuration
//! applies to an account whether it is stored ON that account or INHERITED by it
//! from the closest OU or the organization root above it ("an organization
//! enrollment configuration on your account, or inherited from a parent OU or
//! the organization root",
//! `smithy_query(query="doc",shape="GetEnrollmentConfigurationResponse",member="organizationEnrollmentConfigurationStatus")`).
//! Such a configuration supplies the account's organization rule mode ahead of
//! the setting an association writes (it "take[s] precedence over settings made
//! by `AssociateAccounts` and `DisassociateAccounts`"), so accepting the request
//! would answer "successfully associated" for an account every reader still
//! resolves from the configuration. The refusal is of the WHOLE request: it
//! stores nothing for any account the request names, and an account the
//! configuration does not reach is associated exactly as before.
//!
//! [`crate::configured_account_membership_refusal`] owns the rows where the
//! configuration sits on the account itself; the rows here span what the rule
//! generalises over in the other direction: WHERE the configuration sits
//! relative to the account — the organization root above it, the OU holding it,
//! an OU two levels above it, a sibling OU that reaches it not at all — both
//! `OrganizationRuleMode` values, an account the organization does not hold at
//! all, and the position of the refused account in `accountIds`.
//!
//! The hierarchy is a PRECONDITION written where the Organizations control plane
//! writes it — the root, the OUs and the node each account sits under are
//! records THAT service owns, which this one only reads
//! (`state::OrganizationHierarchy`) — because the Organizations operations that
//! place an account under a node (`CreateAccount`, `MoveAccount`) are not
//! implemented yet. Everything the rule is asserted on goes over this service's
//! own wire.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use super::account_association::stored_enrollment;
use super::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, string_member,
};
use super::organization_configuration_opt_in_restriction::seed_compute_optimizer_opt_in;
use super::organization_enrollment_configurations::listed_account;

/// The `OrganizationRuleMode` values a configuration can carry, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")` — a configuration
/// APPLIES whichever of them it names.
const ANY_ALLOWED: &str = "AnyAllowed";
const NONE_ALLOWED: &str = "NoneAllowed";
const RULE_MODES: [&str; 2] = [ANY_ALLOWED, NONE_ALLOWED];

/// The `OrganizationRuleModeSourceType` values this suite reads, from
/// `smithy_query(query="shape",shape="OrganizationRuleModeSourceType")`:
/// `Inherited` for a mode a configuration above the account supplies, `Direct`
/// for one set on the account itself, which is what an association writes.
const SOURCE_INHERITED: &str = "Inherited";
const SOURCE_DIRECT: &str = "Direct";

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`).
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`), none of
/// them the calling account: one directly under the organization root, one under
/// the OU below it, one under the OU nested in that, one under a sibling OU, and
/// one the organization does not hold at all.
const UNDER_ROOT: &str = "111111111111";
const UNDER_OUTER: &str = "222222222222";
const UNDER_INNER: &str = "333333333333";
const UNDER_SIBLING: &str = "444444444444";
const OUTSIDE_THE_ORGANIZATION: &str = "555555555555";

/// The accounts one request names, in the order it names them — so the refusal
/// is judged on a list whose refused account sits first, in the middle or last
/// depending on which node the case's configuration is stored on.
const REQUESTED: [&str; 5] = [
    UNDER_ROOT,
    UNDER_OUTER,
    UNDER_INNER,
    UNDER_SIBLING,
    OUTSIDE_THE_ORGANIZATION,
];

/// The organization the cases are resolved through, as the Organizations control
/// plane holds it: the root, an OU under it, an OU nested in that one, and a
/// sibling OU beside it.
struct Organization {
    root: String,
    outer: String,
    inner: String,
    sibling: String,
}

/// Which node of the organization a case stores its configuration on.
#[derive(Debug, Clone, Copy)]
enum Node {
    Root,
    Outer,
    Inner,
    Sibling,
}

impl Organization {
    /// The id of the node `node` names.
    fn id_of(&self, node: Node) -> &str {
        match node {
            Node::Root => &self.root,
            Node::Outer => &self.outer,
            Node::Inner => &self.inner,
            Node::Sibling => &self.sibling,
        }
    }
}

/// Seed the organization every case is resolved through and answer its node ids.
///
/// The ids, paths and ARNs are minted by the Organizations store's own writers,
/// so the fixture describes a hierarchy `CreateOrganizationalUnit` could have
/// produced; the member accounts are recorded the way `CreateOrganization`
/// records the management account — an `AccountRecord` plus the hierarchy edge
/// that says which node holds it.
fn seed_organization(engine: &Arc<engine::InMemoryEngine>) -> Organization {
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
        (UNDER_ROOT, root.id.as_str()),
        (UNDER_OUTER, outer.as_str()),
        (UNDER_INNER, inner.as_str()),
        (UNDER_SIBLING, sibling.as_str()),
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

    drop(guard);

    // Every member account of this organization has OPTED IN to Compute
    // Optimizer, which is what makes it one a configuration enables Automation
    // for and therefore one this service reports at all: the rows below read
    // each account's effective organization rule mode back through
    // `ListAccounts` (see
    // [`crate::organization_configuration_opt_in_restriction`], which owns the
    // rows where an account has opted in to nothing).
    for account_id in [UNDER_ROOT, UNDER_OUTER, UNDER_INNER, UNDER_SIBLING] {
        seed_compute_optimizer_opt_in(engine, account_id);
    }

    Organization {
        root: root.id.clone(),
        outer,
        inner,
        sibling,
    }
}

/// Store `mode` on the OU or organization root `target_id`.
async fn put_on_node(router: &MultiServiceRouter, target_id: &str, mode: &str, case: &str) {
    call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({
            "target": {"organizationalUnitId": target_id},
            "organizationRuleMode": mode,
        }),
        case,
    )
    .await;
}

/// Remove the configuration stored on the OU or organization root `target_id`.
async fn delete_on_node(router: &MultiServiceRouter, target_id: &str, case: &str) {
    call_ok(
        router,
        "DeleteOrganizationEnrollmentConfiguration",
        &json!({
            "target": {"organizationalUnitId": target_id},
            "configurationTypes": [CONFIGURATION_TYPE],
        }),
        case,
    )
    .await;
}

/// Associate `account_ids` over the wire and answer the accounts the response
/// reports, sorted, so a case asserts WHICH accounts were associated without
/// pinning an order the model does not give.
async fn associate(
    router: &MultiServiceRouter,
    account_ids: &[&str],
    case: &str,
) -> Vec<String> {
    let answer = call_ok(
        router,
        "AssociateAccounts",
        &json!({"accountIds": account_ids}),
        case,
    )
    .await;
    let mut ids: Vec<String> = member(&answer, "accountIds")
        .as_array()
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Everything the store holds for one account, as a value a case can compare
/// before and after a call.
type StoredState = (String, Option<String>, Option<String>, Option<f64>);

/// The stored enrollment of every account in `account_ids`, read where the
/// handlers write it.
fn snapshot(engine: &Arc<engine::InMemoryEngine>, account_ids: &[&str]) -> Vec<StoredState> {
    account_ids
        .iter()
        .map(|account_id| {
            let stored = stored_enrollment(engine, account_id);
            (
                stored.status,
                stored.status_reason,
                stored.organization_rule_mode,
                stored.last_updated_timestamp.map(|at| at.as_secs_f64()),
            )
        })
        .collect()
}

/// The `message` an error body carries.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Assert `account_id` reports `mode` as its organization rule mode, supplied by
/// `source_type` from `source_target_id`, as `ListAccounts` resolves it.
async fn assert_listed_mode(
    router: &MultiServiceRouter,
    account_id: &str,
    mode: &str,
    source_type: &str,
    source_target_id: Option<&str>,
    case: &str,
) {
    let listed = listed_account(router, account_id, case).await;
    assert_eq!(
        string_member(&listed, "organizationRuleMode"),
        mode,
        "case {case:?}: expected {account_id} to report the organization rule mode {mode}, got \
         {listed}"
    );
    let source = member(&listed, "organizationRuleModeSource");
    assert_eq!(
        string_member(source, "sourceType"),
        source_type,
        "case {case:?}: expected {account_id}'s mode to come from {source_type}, got {listed}"
    );
    assert_eq!(
        source.get("sourceTargetId").and_then(Value::as_str),
        source_target_id,
        "case {case:?}: expected sourceTargetId {source_target_id:?} for {account_id}, got \
         {listed}"
    );
}

/// One row: the case name, the node the configuration is stored on, the member
/// accounts that configuration reaches, and the accounts it does not reach.
type Row = (
    &'static str,
    Node,
    &'static [&'static str],
    &'static [&'static str],
);

/// An association naming an account a configuration above it applies to is
/// refused with `InvalidParameterValueException` (400) naming that account,
/// wherever that configuration sits in the hierarchy and whichever rule mode it
/// carries; the refused call stores nothing for ANY account it names, and the
/// accounts the configuration does not reach are associated as before.
#[tokio::test]
async fn an_association_is_refused_for_an_account_a_configuration_above_it_applies_to() {
    let rows: Vec<Row> = vec![
        (
            "on-the-organization-root",
            Node::Root,
            &[UNDER_ROOT, UNDER_OUTER, UNDER_INNER, UNDER_SIBLING],
            &[OUTSIDE_THE_ORGANIZATION],
        ),
        (
            "on-the-unit-below-the-root",
            Node::Outer,
            &[UNDER_OUTER, UNDER_INNER],
            &[UNDER_ROOT, UNDER_SIBLING, OUTSIDE_THE_ORGANIZATION],
        ),
        (
            "on-the-nested-unit",
            Node::Inner,
            &[UNDER_INNER],
            &[
                UNDER_ROOT,
                UNDER_OUTER,
                UNDER_SIBLING,
                OUTSIDE_THE_ORGANIZATION,
            ],
        ),
        (
            "on-a-sibling-unit",
            Node::Sibling,
            &[UNDER_SIBLING],
            &[
                UNDER_ROOT,
                UNDER_OUTER,
                UNDER_INNER,
                OUTSIDE_THE_ORGANIZATION,
            ],
        ),
    ];

    for mode in RULE_MODES {
        for (row, node, reached, unreached) in &rows {
            let case = format!("{row}/{mode}");
            // One fresh store per case, so each is judged on the state its own
            // calls put there.
            let (router, engine) = emulator_with_engine();
            let organization = seed_organization(&engine);
            let target_id = organization.id_of(*node).to_string();
            put_on_node(&router, &target_id, mode, &case).await;

            // The precondition the rule is about: the configuration reaches
            // exactly these accounts, each resolving its mode from the node it
            // is stored on.
            for account_id in *reached {
                assert_listed_mode(
                    &router,
                    account_id,
                    mode,
                    SOURCE_INHERITED,
                    Some(target_id.as_str()),
                    &case,
                )
                .await;
            }

            // One request naming every account: refused as a whole, about the
            // earliest account in it the configuration applies to.
            let refused_about = REQUESTED
                .iter()
                .find(|account_id| reached.contains(account_id))
                .expect("every row has an account the configuration reaches");
            let before = snapshot(&engine, &REQUESTED);
            let answer = call(
                &router,
                "AssociateAccounts",
                &json!({"accountIds": REQUESTED}),
            )
            .await;
            let message = message_of(&answer.1);
            assert_refused(answer, 400, "InvalidParameterValueException", &case);
            assert!(
                message.contains(refused_about),
                "case {case:?}: the refusal must name the account it is about \
                 ({refused_about}), got {message:?}"
            );
            assert!(
                message.contains("accountIds"),
                "case {case:?}: the refusal must name the member it is about, got {message:?}"
            );
            assert_eq!(
                snapshot(&engine, &REQUESTED),
                before,
                "case {case:?}: the refused call must store nothing for any account it names"
            );

            // Each reached account on its own is refused too, and keeps
            // resolving the configuration's mode afterwards — nothing the
            // refused call did made it look associated.
            for account_id in *reached {
                let answer = call(
                    &router,
                    "AssociateAccounts",
                    &json!({"accountIds": [account_id]}),
                )
                .await;
                let message = message_of(&answer.1);
                assert_refused(answer, 400, "InvalidParameterValueException", &case);
                assert!(
                    message.contains(account_id),
                    "case {case:?}: the refusal must name {account_id}, got {message:?}"
                );
                assert_listed_mode(
                    &router,
                    account_id,
                    mode,
                    SOURCE_INHERITED,
                    Some(target_id.as_str()),
                    &case,
                )
                .await;
            }

            // The accounts the configuration does not reach are associated
            // exactly as before, so the refusal is about those accounts the
            // configuration governs and not about the request carrying several.
            let mut expected: Vec<String> =
                unreached.iter().map(|id| (*id).to_string()).collect();
            expected.sort();
            assert_eq!(
                associate(&router, unreached, &case).await,
                expected,
                "case {case:?}: every account no configuration applies to must be associated"
            );
            for account_id in *unreached {
                let stored = stored_enrollment(&engine, account_id);
                assert_eq!(
                    stored.organization_rule_mode.as_deref(),
                    Some(state::ORGANIZATION_RULE_MODE_ANY_ALLOWED),
                    "case {case:?}: the association of {account_id} must be stored, got {stored:?}"
                );
                assert_listed_mode(
                    &router,
                    account_id,
                    state::ORGANIZATION_RULE_MODE_ANY_ALLOWED,
                    SOURCE_DIRECT,
                    None,
                    &case,
                )
                .await;
            }
        }
    }
}

/// The refusal is judged PER CALL against the configurations in place right
/// then: once the configuration above the account is deleted the very same
/// request is served and the association becomes the account's own (`Direct`)
/// mode, and a configuration stored above it again displaces that mode and
/// refuses the next association.
#[tokio::test]
async fn the_refusal_follows_the_configuration_the_hierarchy_holds_right_then() {
    let case = "per-call";
    let (router, engine) = emulator_with_engine();
    let organization = seed_organization(&engine);

    // A configuration on the OU two levels above the account: it applies to the
    // account, so the association is refused.
    put_on_node(&router, &organization.outer, NONE_ALLOWED, case).await;
    assert_refused(
        call(
            &router,
            "AssociateAccounts",
            &json!({"accountIds": [UNDER_INNER]}),
        )
        .await,
        400,
        "InvalidParameterValueException",
        case,
    );
    assert_listed_mode(
        &router,
        UNDER_INNER,
        NONE_ALLOWED,
        SOURCE_INHERITED,
        Some(organization.outer.as_str()),
        case,
    )
    .await;

    // With that configuration gone, nothing applies to the account and the same
    // request is served — the association is the mode the account carries
    // itself.
    delete_on_node(&router, &organization.outer, case).await;
    assert_eq!(
        associate(&router, &[UNDER_INNER], case).await,
        vec![UNDER_INNER.to_string()],
        "case {case:?}: the account must be associated once no configuration applies to it"
    );
    assert_listed_mode(
        &router,
        UNDER_INNER,
        ANY_ALLOWED,
        SOURCE_DIRECT,
        None,
        case,
    )
    .await;

    // A configuration on the OU holding it now takes precedence over what that
    // association wrote, so the next association of the account is refused
    // again.
    put_on_node(&router, &organization.inner, NONE_ALLOWED, case).await;
    assert_listed_mode(
        &router,
        UNDER_INNER,
        NONE_ALLOWED,
        SOURCE_INHERITED,
        Some(organization.inner.as_str()),
        case,
    )
    .await;
    assert_refused(
        call(
            &router,
            "AssociateAccounts",
            &json!({"accountIds": [UNDER_SIBLING, UNDER_INNER]}),
        )
        .await,
        400,
        "InvalidParameterValueException",
        case,
    );
    let stored = stored_enrollment(&engine, UNDER_SIBLING);
    assert_eq!(
        stored.organization_rule_mode, None,
        "case {case:?}: the refused call must store nothing for the other account it names, got \
         {stored:?}"
    );
}
