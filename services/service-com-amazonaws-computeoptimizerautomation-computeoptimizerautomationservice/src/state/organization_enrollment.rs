// SPDX-License-Identifier: CC0-1.0

//! The ORGANIZATION ENROLLMENT CONFIGURATIONS this service stores, and the
//! effective organization rule mode they supply.
//!
//! An organization enrollment configuration is stored on ONE target — a member
//! account, an organizational unit (OU) or the organization root — and it
//! supplies the organization rule mode of every account that target covers:
//! "The organization enrollment configuration sets the organization rule mode on
//! the specified account, organizational unit (OU), or organization root and
//! enables Automation for affected member accounts that have opted in to Compute
//! Optimizer"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
//! and a target the configuration does not sit on directly "inherit[s] the
//! organization rule mode from the closest parent that has an organization
//! enrollment configuration, or get[s] None allowed if no parent has one"
//! (`smithy_query(query="doc",shape="DeleteOrganizationEnrollmentConfiguration")`).
//!
//! The hierarchy those parents come from is NOT this service's: the organization
//! root, the OUs under it and which node each account sits under are records the
//! Organizations control plane owns, so [`OrganizationHierarchy`] reads them from
//! that service's own store — the same store `organizations:ListRoots` and
//! `organizations:ListOrganizationalUnitsForParent` answer from — rather than
//! this service keeping a second copy of the organization. An account in no
//! organization therefore has no root and no OU, which is what an empty
//! hierarchy says.

use std::collections::BTreeMap;

use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;

use super::{
    caller_account_id, canonical_membership,
    ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
    ComputeOptimizerOptIns, ORGANIZATION_RULE_MODE_ANY_ALLOWED,
    ORGANIZATION_RULE_MODE_NONE_ALLOWED,
};
use crate::ops::types::{
    OrganizationEnrollmentConfiguration, OrganizationRuleModeSource, OrganizationTarget,
    OrganizationalUnitInfo,
};

/// The `OrganizationTargetType` of a target named by its 12-digit account id.
///
/// `OrganizationTargetType` is `Account | OrganizationalUnit`
/// (`smithy_query(query="shape",shape="OrganizationTargetType")`), and
/// `OrganizationTarget` is the union of exactly those two ways of naming a
/// target (`accountId` / `organizationalUnitId`), so the type is read off which
/// member the request sent ([`target_type_of`]).
pub const ORGANIZATION_TARGET_TYPE_ACCOUNT: &str = "Account";

/// The `OrganizationTargetType` of a target named by an OU or organization-root
/// id. The organization root is reported under this type too: the filter member
/// says so — "If you specify `OrganizationalUnit`, the results also include
/// configurations stored on the organization root"
/// (`smithy_query(query="doc",shape="ListOrganizationEnrollmentConfigurationsRequest",member="targetType")`)
/// — and the model gives the root no type of its own.
pub const ORGANIZATION_TARGET_TYPE_ORGANIZATIONAL_UNIT: &str = "OrganizationalUnit";

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`):
/// the organization rule mode. It is what a delete names to remove and what a
/// put stores.
pub const ORGANIZATION_ENROLLMENT_CONFIGURATION_TYPE_RULE_MODE: &str = "OrganizationRuleMode";

/// `AutoEnrollMemberAccounts` for a root or OU an organization enrollment
/// configuration APPLIES to: "An organization enrollment configuration applies
/// and enables Automation for affected member accounts, including accounts that
/// join later. This value applies to configurations with either `AnyAllowed` or
/// `NoneAllowed`"
/// (`smithy_query(query="doc",shape="OrganizationalUnitInfo",member="autoEnrollMemberAccounts")`).
pub const AUTO_ENROLL_MEMBER_ACCOUNTS_ALL: &str = "All";

/// `AutoEnrollMemberAccounts` for a root or OU no configuration applies to: "No
/// organization enrollment configuration applies, so Automation isn't enabled by
/// an organization enrollment configuration" (same member's documentation).
pub const AUTO_ENROLL_MEMBER_ACCOUNTS_NONE: &str = "None";

/// `OrganizationRuleModeSourceType` for a target that carries the configuration
/// itself: "An organization enrollment configuration is on this organizational
/// unit or account"
/// (`smithy_query(query="doc",shape="OrganizationRuleModeSource",member="sourceType")`).
pub const RULE_MODE_SOURCE_APPLIED: &str = "Applied";

/// `OrganizationRuleModeSourceType` for a target that takes its mode from above:
/// "The organization enrollment configuration is on the parent organizational
/// unit or root" (same member's documentation).
pub const RULE_MODE_SOURCE_INHERITED: &str = "Inherited";

/// `OrganizationRuleModeSourceType` for an account whose mode was set on the
/// account itself: "The organization rule mode is set on the account itself,
/// with no organization enrollment configuration applied" (same member's
/// documentation) — which in this service is what an association writes.
pub const RULE_MODE_SOURCE_DIRECT: &str = "Direct";

/// `OrganizationRuleModeSourceType` for a target nothing has set a mode for:
/// "No organization enrollment configuration applies, so the organization rule
/// mode is None allowed" (same member's documentation).
pub const RULE_MODE_SOURCE_DEFAULT: &str = "Default";

/// The `OrganizationEnrollmentConfigurationStatus` of a member account an
/// organization enrollment configuration enables Automation for
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationStatus")`
/// is `Active | Inactive`).
pub const ORGANIZATION_ENROLLMENT_CONFIGURATION_STATUS_ACTIVE: &str = "Active";

/// The other `OrganizationEnrollmentConfigurationStatus`: no organization
/// enrollment configuration on the account or inherited from a parent enables
/// Automation for it.
pub const ORGANIZATION_ENROLLMENT_CONFIGURATION_STATUS_INACTIVE: &str = "Inactive";

/// How many organization enrollment configurations the store holds before a put
/// that would add another is refused.
///
/// CHOSEN bound, for the same reason [`super::MAX_ENROLLED_ACCOUNTS`] is: a
/// configuration is keyed by the target id the REQUEST supplies (any value
/// matching `AccountId` or `OrganizationalUnitId`), and this store lives in
/// memory, so the number of targets it holds is capped rather than left to grow
/// with every distinct id a caller names. A target already stored is written
/// over freely, because that adds nothing.
pub const MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS: usize = 1_000;

/// One stored organization enrollment configuration. Every read path builds its
/// answer from one of these, never from the request that wrote it.
#[derive(Debug, Clone)]
pub struct StoredOrganizationEnrollmentConfiguration {
    /// The target type this configuration's id names
    /// ([`ORGANIZATION_TARGET_TYPE_ACCOUNT`] /
    /// [`ORGANIZATION_TARGET_TYPE_ORGANIZATIONAL_UNIT`]), read off which member
    /// of the `OrganizationTarget` union the put carried.
    pub target_type: String,
    /// The `OrganizationRuleMode` this configuration sets on its target.
    pub organization_rule_mode: String,
    /// When the configuration was last written. Kept because a configuration is
    /// always one some call stored, and that call records when.
    pub last_updated_timestamp: ::aws_smithy_types::DateTime,
}

/// The target id a request names, whichever member of the `OrganizationTarget`
/// union it sent.
pub fn target_id_of(target: &OrganizationTarget) -> &str {
    match target {
        OrganizationTarget::accountId(account_id) => account_id,
        OrganizationTarget::organizationalUnitId(organizational_unit_id) => organizational_unit_id,
    }
}

/// The `OrganizationTargetType` a request's target is of, read off which member
/// of the union it sent rather than off the shape of the id: the union is what
/// the model types the two kinds of target by.
pub fn target_type_of(target: &OrganizationTarget) -> &'static str {
    match target {
        OrganizationTarget::accountId(_) => ORGANIZATION_TARGET_TYPE_ACCOUNT,
        OrganizationTarget::organizationalUnitId(_) => ORGANIZATION_TARGET_TYPE_ORGANIZATIONAL_UNIT,
    }
}

/// The effective organization rule mode of one target, and where it came from.
///
/// The two always travel together: a mode is only meaningful beside the target
/// that supplied it, which is exactly what `OrganizationRuleModeSource` reports.
#[derive(Debug, Clone)]
pub struct EffectiveRuleMode {
    /// The `OrganizationRuleMode` in effect for the target.
    pub mode: String,
    /// How that mode is supplied, and the id of the target carrying the
    /// configuration it came from.
    pub source: OrganizationRuleModeSource,
}

impl EffectiveRuleMode {
    /// Is Automation enabled for the accounts this mode covers BY an
    /// organization enrollment configuration?
    ///
    /// True for exactly the two source types a configuration supplies — the one
    /// on the target and the one inherited from a parent — because a
    /// configuration "enables Automation for affected member accounts ...
    /// whether `AnyAllowed` or `NoneAllowed`", while a mode set on the account
    /// itself, or defaulted, is no configuration at all.
    pub fn enabled_by_configuration(&self) -> bool {
        self.source.source_type == RULE_MODE_SOURCE_APPLIED
            || self.source.source_type == RULE_MODE_SOURCE_INHERITED
    }
}

/// The organization this emulator's account is in, as the Organizations control
/// plane holds it: a SNAPSHOT, taken once per call so the lock on that service's
/// store is not held while this service's store is read.
///
/// Read from that service's own records rather than over the in-process
/// callback, because the hierarchy this resolution needs includes the node each
/// member ACCOUNT sits under, and the Organizations operations that report that
/// edge (`ListParents`, `ListAccountsForParent`) are not implemented yet, so an
/// API read would report every account as having no parent even where the
/// records say otherwise.
///
/// Empty (`root_id` and `management_account_id` absent, no OUs, no accounts)
/// while that store holds no organization, which is the state an account that
/// has never called `organizations:CreateOrganization` is in. Which account is
/// the MANAGEMENT account is not read off that emptiness, because this emulator
/// serves one account and this service serves it as the management account
/// whether or not an organization is recorded yet
/// ([`Self::is_management_account`]).
#[derive(Debug, Clone, Default)]
pub struct OrganizationHierarchy {
    /// The organization root's id, or `None` while this account is in no
    /// organization.
    pub root_id: Option<String>,
    /// The master account the Organizations store records for the organization,
    /// or `None` while that store holds none. Ask
    /// [`Self::is_management_account`] rather than this field: the account this
    /// emulator serves is the management account either way.
    pub management_account_id: Option<String>,
    /// Every OU id -> the root id or OU id it hangs under, in ascending OU id
    /// order.
    pub organizational_unit_parents: BTreeMap<String, String>,
    /// Every member account id -> the root id or OU id it sits under, in
    /// ascending account id order.
    pub account_parents: BTreeMap<String, String>,
}

impl OrganizationHierarchy {
    /// Read the hierarchy out of the Organizations store reachable from
    /// `engine`. A READ: it stores nothing, and an engine that bears no such
    /// store answers the empty hierarchy.
    pub fn read<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        let Some(organizations) = organizations_state::service_state(engine) else {
            return Self::default();
        };
        let guard = organizations.lock();
        let Some(organization) = guard.organization.as_ref() else {
            return Self::default();
        };
        let mut hierarchy = Self {
            root_id: guard.root().map(|root| root.id.clone()),
            management_account_id: Some(organization.master_account_id.clone()),
            ..Self::default()
        };
        for (id, record) in &guard.organizational_units {
            hierarchy
                .organizational_unit_parents
                .insert(id.clone(), record.parent_id.clone());
        }
        for (parent_id, children) in &guard.children {
            for child in children {
                if child.child_type == organizations_state::CHILD_TYPE_ACCOUNT {
                    hierarchy
                        .account_parents
                        .insert(child.id.clone(), parent_id.clone());
                }
            }
        }
        hierarchy
    }

    /// The organization root and every OU, root first and the OUs in ascending
    /// id order — the sequence `ListOrganizationalUnits` pages over.
    ///
    /// The root leads because it is the parent of everything else, and the OUs
    /// follow in id order, which is an order each node carries with it: it is
    /// read off the node's own id ([`Self::node_order_key`]) rather than off
    /// where the node happens to sit this call. This hierarchy is re-read from
    /// the Organizations control plane on every call, so the sequence can gain
    /// or lose a node anywhere in the middle between two pages of one walk, and
    /// only a cursor naming the NODE a page stopped after keeps those pages
    /// windows onto one sequence.
    pub fn nodes_in_order(&self) -> Vec<String> {
        self.root_id
            .iter()
            .cloned()
            .chain(self.organizational_unit_parents.keys().cloned())
            .collect()
    }

    /// Where `node_id` sits in [`Self::nodes_in_order`], as the ascending key a
    /// page walk over that sequence resumes at
    /// (`crate::state::resume_keyed_page`).
    ///
    /// The ids alone do not give that order — a root id sorts after every OU id,
    /// the two being `r-…` and `ou-…`
    /// (`smithy_query(query="shape",shape="OrganizationalUnitId")`) — so the key
    /// carries the node's RANK in this sequence ahead of its id: the root is
    /// rank 0 and every OU rank 1, and the OUs of one rank are ordered by the id
    /// that follows it. Comparing two keys as text therefore orders the nodes
    /// the way this hierarchy reports them, and each node's key names that node
    /// alone, so it still names the suffix after it once the node itself is
    /// gone.
    pub fn node_order_key(&self, node_id: &str) -> String {
        let rank = u8::from(self.root_id.as_deref() != Some(node_id));
        format!("{rank}:{node_id}")
    }

    /// Does this hierarchy hold `id` as the root or as one of its OUs?
    pub fn holds_node(&self, id: &str) -> bool {
        self.root_id.as_deref() == Some(id) || self.organizational_unit_parents.contains_key(id)
    }

    /// Is `account_id` a member account of this organization?
    pub fn holds_account(&self, account_id: &str) -> bool {
        self.account_parents.contains_key(account_id)
    }

    /// Is `account_id` the organization's management account?
    ///
    /// Answered WITHOUT making the fact conditional on the Organizations store
    /// holding an organization: the account this emulator serves
    /// ([`caller_account_id`]) is the organization's management account for
    /// every operation of this service — the association and listing operations
    /// are served as that account's own calls, which is why none of them can
    /// refuse a caller for not being it — and `organizations:CreateOrganization`
    /// makes exactly that account the master account of the organization it
    /// creates. So it is the management account while that store holds no
    /// organization too, and it stays one once the store holds one.
    ///
    /// The master account the store DOES record is a management account as well,
    /// whichever account it names: that record is the organization's own answer
    /// to who manages it ([`Self::read`]).
    pub fn is_management_account(&self, account_id: &str) -> bool {
        account_id == caller_account_id()
            || self.management_account_id.as_deref() == Some(account_id)
    }

    /// The nodes above `id`, CLOSEST PARENT FIRST and ending at the root: the
    /// order "the closest parent that has an organization enrollment
    /// configuration" is looked for in.
    ///
    /// `id` may name an account, an OU or the root; the root has no parent, and
    /// an id this hierarchy does not hold has no ancestors either. Bounded by
    /// the number of OUs the hierarchy holds, so a record that ever named a
    /// parent outside it still terminates.
    pub fn ancestors_of(&self, id: &str) -> Vec<String> {
        let mut ancestors: Vec<String> = Vec::new();
        let mut cursor = self
            .account_parents
            .get(id)
            .or_else(|| self.organizational_unit_parents.get(id))
            .cloned();
        while let Some(parent) = cursor {
            if ancestors.iter().any(|seen| seen == &parent)
                || ancestors.len() > self.organizational_unit_parents.len()
            {
                break;
            }
            cursor = self.organizational_unit_parents.get(&parent).cloned();
            ancestors.push(parent);
        }
        ancestors
    }

    /// The organization's member accounts a configuration on `target_id`
    /// AFFECTS, in ascending account id order.
    ///
    /// The accounts the documented sentence calls AFFECTED: the target itself
    /// when it names one of the organization's member accounts, and every member
    /// account the organization places at or under the target when it names an OU
    /// or the organization root — the same reach every other reader of a
    /// configuration resolves ([`Self::ancestors_of`]).
    ///
    /// Being affected is the hierarchy's answer alone; which of these accounts a
    /// configuration ENABLES Automation for is restricted further by the
    /// Compute Optimizer opt-in the same sentence requires
    /// ([`ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::put_organization_enrollment_configuration`]).
    ///
    /// NEVER the management account: a configuration "can't be created for the
    /// management account"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
    /// and an account reached THROUGH the hierarchy is not the management
    /// account either — "The rule doesn't apply to the management account when
    /// the account is reached through an OU or the organization root"
    /// (`smithy_query(query="doc",shape="OrganizationConfiguration",member="organizationalUnitIds")`).
    ///
    /// Read from the organization's own records, so an account this hierarchy
    /// does not hold is no member account of it and no target reaches it.
    pub fn member_accounts_affected_by(&self, target_id: &str) -> Vec<String> {
        self.account_parents
            .keys()
            .filter(|account_id| !self.is_management_account(account_id))
            .filter(|account_id| {
                account_id.as_str() == target_id
                    || self
                        .ancestors_of(account_id)
                        .iter()
                        .any(|ancestor| ancestor == target_id)
            })
            .cloned()
            .collect()
    }

    /// Is `account_id` in any of the OUs or organization roots `node_ids` names,
    /// or in a CHILD OU of one of them?
    ///
    /// The reach every member that names OUs has: "The rule applies to accounts
    /// in the specified OUs and their child OUs"
    /// (`smithy_query(query="doc",shape="OrganizationConfiguration",member="organizationalUnitIds")`),
    /// and the listings that filter by OU say the same. An account this
    /// hierarchy does not hold sits in no OU, so no id reaches it.
    ///
    /// `account_id` may name an OU or the organization root as well — the
    /// ancestors of any id this hierarchy holds are resolved the same way
    /// ([`Self::ancestors_of`]) — which is how a reader asks whether a NODE sits
    /// under one of a set of nodes, and therefore whether that set's reach
    /// covers everything beneath it.
    pub fn account_is_under_any(&self, account_id: &str, node_ids: &[String]) -> bool {
        self.ancestors_of(account_id)
            .iter()
            .any(|ancestor| node_ids.iter().any(|node_id| node_id == ancestor))
    }
}

/// The accounts an ORGANIZATION-WIDE selection covers, as its four scope members
/// state it: the accounts named directly and the ones reached through an
/// included OU, less the accounts and OUs excluded.
///
/// One type for both selections that carry those members — the organization
/// configuration of a rule and the organization scope of a preview, which are
/// the same four members under the same documented rules — so a rule and the
/// preview of that rule cannot disagree about which accounts it covers.
#[derive(Debug, Clone, Default)]
pub struct AccountScope {
    /// "List of Amazon Web Services account IDs to include", or `None` when the
    /// selection names none.
    pub account_ids: Option<Vec<String>>,
    /// "The organizational unit (OU) or organization root IDs to include", or
    /// `None` when the selection names none.
    pub organizational_unit_ids: Option<Vec<String>>,
    /// "The Amazon Web Services account IDs to exclude".
    pub excluded_account_ids: Vec<String>,
    /// "The organizational unit (OU) or organization root IDs to exclude".
    pub excluded_organizational_unit_ids: Vec<String>,
}

impl AccountScope {
    /// The scope that covers exactly `account_ids` and nothing else — what a
    /// rule type scoped to one account selects.
    pub fn of_accounts(account_ids: Vec<String>) -> Self {
        Self {
            account_ids: Some(account_ids),
            ..Self::default()
        }
    }

    /// Does this scope name no account and no OU at all, so that it covers the
    /// whole organization?
    ///
    /// A selection with no inclusion names no SPECIFIC target, which is how a
    /// preview without an `organizationScope` is scoped and what an
    /// organization rule carrying no inclusion applies to.
    pub fn includes_everything(&self) -> bool {
        self.account_ids.is_none() && self.organizational_unit_ids.is_none()
    }

    /// Does this scope cover `account_id`?
    ///
    /// Inclusion first — named directly, or reached through an included OU or
    /// organization root (or every account, when the scope names no inclusion)
    /// — then the exclusions, which take precedence: "Exclusions take precedence
    /// over inclusions. An account that is in an included OU and is also
    /// excluded is excluded." And the management account is not reached THROUGH
    /// the hierarchy: "The rule doesn't apply to the management account when the
    /// account is reached through an OU or the organization root", so an
    /// inclusion that only covers it by OU does not cover it, while one that
    /// names it directly does.
    ///
    /// The four members and nothing else, so this is answerable from the
    /// organization alone. Whether an account the scope covers is one the
    /// selection actually REACHES depends on the stored modes as well — the
    /// account's own, and that of an included node it is reached through — which
    /// is the whole resolution
    /// ([`ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::scope_reaches_account`]).
    pub fn covers(&self, hierarchy: &OrganizationHierarchy, account_id: &str) -> bool {
        let named_directly = self
            .account_ids
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id == account_id));
        let under_included_unit = self
            .organizational_unit_ids
            .as_ref()
            .is_some_and(|ids| hierarchy.account_is_under_any(account_id, ids));
        if !(self.includes_everything() || named_directly || under_included_unit) {
            return false;
        }
        if self.excludes_account(hierarchy, account_id) {
            return false;
        }
        !(under_included_unit && !named_directly && hierarchy.is_management_account(account_id))
    }

    /// Does this scope EXCLUDE `account_id`, whatever includes it?
    ///
    /// The exclusion half of [`Self::covers`], asked on its own by a reader that
    /// already knows an inclusion names the account and only needs to know
    /// whether the exclusions take it back out: "Exclusions take precedence over
    /// inclusions. An account that is in an included OU and is also excluded is
    /// excluded.", and an excluded OU or organization root reaches the accounts
    /// beneath it the way an included one does.
    ///
    /// One pass over the two exclusion lists and none over the inclusions, so a
    /// caller walking an inclusion list through this never rescans that list per
    /// id.
    pub fn excludes_account(&self, hierarchy: &OrganizationHierarchy, account_id: &str) -> bool {
        self.excluded_account_ids.iter().any(|id| id == account_id)
            || hierarchy.account_is_under_any(account_id, &self.excluded_organizational_unit_ids)
    }

    /// Does this scope EXCLUDE the included OU or organization root `node_id`,
    /// so that it covers no account beneath it?
    ///
    /// An exclusion reaches as far as an inclusion does — "The rule doesn't
    /// apply to accounts in the specified OUs or their child OUs"
    /// (`smithy_query(query="doc",shape="OrganizationConfiguration",member="excludedOrganizationalUnitIds")`)
    /// — and exclusions "take precedence over inclusions", so a node this scope
    /// excludes itself, or that sits under one it excludes, carries no account
    /// this scope covers ([`Self::covers`] answers false for every one of them).
    pub fn excludes_node(&self, hierarchy: &OrganizationHierarchy, node_id: &str) -> bool {
        self.excluded_organizational_unit_ids
            .iter()
            .any(|id| id == node_id)
            || hierarchy.account_is_under_any(node_id, &self.excluded_organizational_unit_ids)
    }

    /// The included OUs or organization roots this scope reaches `account_id`
    /// THROUGH — the ids whose own standing therefore decides whether the
    /// selection reaches that account at all
    /// ([`ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::scope_reaches_account`]).
    ///
    /// `None` when no included node stands between the scope and the account:
    /// a scope that names the account itself reaches it on its own id, and one
    /// that names no inclusion at all reaches it as part of the organization,
    /// neither of them through a node.
    ///
    /// Asked only of an account the scope already COVERS ([`Self::covers`]), so
    /// the exclusions have been applied and a node under an excluded one cannot
    /// appear here: every account beneath it is excluded.
    pub fn nodes_reaching_account(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_id: &str,
    ) -> Option<Vec<&str>> {
        let named_directly = self
            .account_ids
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id == account_id));
        if named_directly || self.includes_everything() {
            return None;
        }
        let ancestors = hierarchy.ancestors_of(account_id);
        Some(
            self.organizational_unit_ids
                .iter()
                .flatten()
                .filter(|node_id| ancestors.iter().any(|ancestor| ancestor == *node_id))
                .map(String::as_str)
                .collect(),
        )
    }

    /// The scope as the page token of a paginated selection digests it: every
    /// member read as the SET it tests membership of, so two spellings of one
    /// scope continue ONE walk.
    pub fn canonical(&self) -> Self {
        Self {
            account_ids: self.account_ids.as_deref().map(canonical_membership),
            organizational_unit_ids: self
                .organizational_unit_ids
                .as_deref()
                .map(canonical_membership),
            excluded_account_ids: canonical_membership(&self.excluded_account_ids),
            excluded_organizational_unit_ids: canonical_membership(
                &self.excluded_organizational_unit_ids,
            ),
        }
    }
}

/// Does a row belonging to `account_id` survive a listing's
/// `organizationalUnitIds` filter?
///
/// The filter is "The organizational unit (OU) or organization root IDs to use
/// to filter the results. The response includes recommended actions for
/// accounts in the specified OUs and their child OUs"
/// (`smithy_query(query="doc",shape="ListRecommendedActionsRequest",member="organizationalUnitIds")`),
/// and the three sibling listings that carry the member word it the same way.
/// A request naming none filters nothing. A row that records no account belongs
/// to no account, so no OU reaches it.
pub fn row_is_in_organizational_units(
    hierarchy: &OrganizationHierarchy,
    account_id: Option<&str>,
    organizational_unit_ids: Option<&[String]>,
) -> bool {
    let Some(node_ids) = organizational_unit_ids else {
        return true;
    };
    account_id.is_some_and(|account_id| hierarchy.account_is_under_any(account_id, node_ids))
}

impl ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState {
    /// The organization enrollment configuration stored on `target_id`, or
    /// `None` when none is. A READ: it stores nothing.
    pub fn organization_enrollment_configuration(
        &self,
        target_id: &str,
    ) -> Option<&StoredOrganizationEnrollmentConfiguration> {
        self.organization_enrollment_configurations.get(target_id)
    }

    /// Would storing a configuration on `target_id` leave the store holding more
    /// than [`MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS`] of them? A target the
    /// store already holds one for costs nothing.
    pub fn would_exceed_organization_configuration_limit(&self, target_id: &str) -> bool {
        if self
            .organization_enrollment_configurations
            .contains_key(target_id)
        {
            return false;
        }
        self.organization_enrollment_configurations.len() + 1
            > MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS
    }

    /// Store the organization rule mode `mode` on `target_id`, which is of
    /// `target_type`, as `PutOrganizationEnrollmentConfiguration` documents:
    /// the call "Creates or updates an organization enrollment configuration".
    ///
    /// The configuration "take[s] precedence over settings made by
    /// `AssociateAccounts` and `DisassociateAccounts`", and deleting it later
    /// does not bring those settings back — "earlier account associations aren't
    /// restored"
    /// (`smithy_query(query="doc",shape="DeleteOrganizationEnrollmentConfiguration")`)
    /// — so the rule mode an association set on each account this target covers
    /// is DROPPED here rather than shadowed: from now on the mode of those
    /// accounts comes from the configuration, and removing the configuration
    /// leaves them with no mode of their own.
    ///
    /// And the configuration ENABLES Automation for the member accounts it
    /// affects THAT HAVE OPTED IN to Compute Optimizer — "sets the organization
    /// rule mode on the specified account, organizational unit (OU), or
    /// organization root and enables Automation for affected member accounts that
    /// have opted in to Compute Optimizer"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`)
    /// — whichever of the two modes it names: "An organization enrollment
    /// configuration with either `AnyAllowed` or `NoneAllowed` enables Automation
    /// for affected member accounts"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfigurationRequest",member="organizationRuleMode")`).
    /// That relative clause RESTRICTS the set: the accounts enabled are the
    /// affected member accounts ([`OrganizationHierarchy::member_accounts_affected_by`])
    /// that Compute Optimizer holds an opt-in for ([`ComputeOptimizerOptIns`]),
    /// which is why the node reports that a configuration applies and "enables
    /// Automation for ELIGIBLE member accounts beneath" it
    /// (`smithy_query(query="doc",shape="OrganizationalUnitInfo",member="autoEnrollMemberAccounts")`)
    /// rather than for every account under it. An affected account that has opted
    /// in to nothing keeps the enrollment it had — none, so this service reports
    /// no such account at all — while the rule-mode half of the put still applies
    /// to it.
    ///
    /// Each eligible account is enabled through the one write that enabling
    /// Automation for an account
    /// consists of ([`Self::enable_automation`]), which `UpdateEnrollmentConfiguration`
    /// performs for the caller's own account and which `AssociateAccounts`
    /// records for a member account it associates — which is why a node a
    /// configuration applies to reports `autoEnrollMemberAccounts: All` and the
    /// accounts under it report the enabled status rather than contradicting it.
    /// A later DELETE leaves those statuses alone, which is what "Automation
    /// stays enabled for affected accounts" after a delete means.
    ///
    /// Answers whether the stored configuration CHANGED. `at` is stamped only
    /// when it did, so a put that repeats the configuration the target already
    /// carries leaves it, timestamp included, exactly where it was.
    pub fn put_organization_enrollment_configuration(
        &mut self,
        hierarchy: &OrganizationHierarchy,
        opt_ins: &ComputeOptimizerOptIns,
        target_id: &str,
        target_type: &str,
        mode: &str,
        at: ::aws_smithy_types::DateTime,
    ) -> bool {
        // The enabling half of the documented sentence, over the accounts its
        // relative clause leaves: the affected member accounts that have opted in
        // to Compute Optimizer. The accounts come from the organization's own
        // records and the opt-ins from Compute Optimizer's, rather than from the
        // request, so this grows the enrollment store by no more than the member
        // accounts that organization holds an opt-in for.
        for account_id in hierarchy
            .member_accounts_affected_by(target_id)
            .into_iter()
            .filter(|account_id| opt_ins.includes(account_id))
        {
            self.enable_automation(&account_id, at);
        }
        // The rule-mode half: the setting an association wrote on each account
        // the target covers is dropped, the configuration supplying it from now
        // on.
        for account_id in self.accounts_covered_by(hierarchy, target_id) {
            if let Some(enrollment) = self.enrollments.get_mut(&account_id) {
                if enrollment.organization_rule_mode.take().is_some() {
                    enrollment.last_updated_timestamp = Some(at);
                }
            }
        }
        if let Some(stored) = self.organization_enrollment_configurations.get(target_id) {
            if stored.target_type == target_type && stored.organization_rule_mode == mode {
                return false;
            }
        }
        self.organization_enrollment_configurations.insert(
            target_id.to_string(),
            StoredOrganizationEnrollmentConfiguration {
                target_type: target_type.to_string(),
                organization_rule_mode: mode.to_string(),
                last_updated_timestamp: at,
            },
        );
        true
    }

    /// Remove the configuration types `types` names from `target_id`'s
    /// organization enrollment configuration, as
    /// `DeleteOrganizationEnrollmentConfiguration` documents: it "Deletes the
    /// specified configuration types from an organization enrollment
    /// configuration".
    ///
    /// The model declares exactly one configuration type
    /// ([`ORGANIZATION_ENROLLMENT_CONFIGURATION_TYPE_RULE_MODE`]) and a
    /// configuration holds nothing besides it, so removing that type removes the
    /// whole stored configuration — and the target then inherits its mode from
    /// the closest parent that has one, or gets None allowed.
    ///
    /// Answers whether the store CHANGED: a target that carries no
    /// configuration, or a request naming no type this store holds, removes
    /// nothing.
    pub fn delete_organization_enrollment_configuration(
        &mut self,
        target_id: &str,
        types: &[String],
    ) -> bool {
        if !types
            .iter()
            .any(|kind| kind == ORGANIZATION_ENROLLMENT_CONFIGURATION_TYPE_RULE_MODE)
        {
            return false;
        }
        self.organization_enrollment_configurations
            .remove(target_id)
            .is_some()
    }

    /// Every stored organization enrollment configuration `target_type` admits,
    /// projected onto the modelled shape, in ascending target-id order.
    ///
    /// `target_type` is the listing's filter: `Account` selects the
    /// configurations stored on accounts and `OrganizationalUnit` those stored
    /// on OUs and on the organization root, while `None` — a request that names
    /// no target type — "returns configurations for every target type".
    ///
    /// The ORDER is imposed by the store's own key order, so it is the same
    /// sequence on every call, which is what paging over it requires. That order
    /// is a KEY of the configurations themselves, which is how a page token of
    /// this listing names where the next page starts, rather than counting items
    /// off the front of a sequence a put or a delete can change anywhere
    /// ([`crate::state::resume_keyed_page`]). A READ: it stores nothing.
    pub fn organization_enrollment_configurations_in_order(
        &self,
        target_type: Option<&str>,
    ) -> Vec<OrganizationEnrollmentConfiguration> {
        self.organization_enrollment_configurations
            .iter()
            .filter(|(_, stored)| target_type.is_none_or(|wanted| wanted == stored.target_type))
            .map(
                |(target_id, stored)| OrganizationEnrollmentConfiguration {
                    target_id: target_id.clone(),
                    target_type: stored.target_type.clone(),
                    organization_rule_mode: Some(stored.organization_rule_mode.clone()),
                },
            )
            .collect()
    }

    /// The effective organization rule mode of the root or OU `node_id`, and
    /// where it comes from: the configuration stored on the node itself
    /// (`Applied`), else the one on the closest parent that has one
    /// (`Inherited`), else None allowed (`Default`).
    pub fn effective_rule_mode_for_node(
        &self,
        hierarchy: &OrganizationHierarchy,
        node_id: &str,
    ) -> EffectiveRuleMode {
        if let Some(stored) = self.organization_enrollment_configuration(node_id) {
            return EffectiveRuleMode {
                mode: stored.organization_rule_mode.clone(),
                source: OrganizationRuleModeSource {
                    source_type: RULE_MODE_SOURCE_APPLIED.to_string(),
                    source_target_id: Some(node_id.to_string()),
                },
            };
        }
        self.inherited_rule_mode(hierarchy, node_id)
            .unwrap_or_else(default_rule_mode)
    }

    /// The effective organization rule mode of the ACCOUNT `account_id`, and
    /// where it comes from.
    ///
    /// The same resolution as for a root or an OU, with the one source type only
    /// an account has between the inherited configuration and the default: a
    /// mode set on the account itself (`Direct`), which in this service is what
    /// `AssociateAccounts` and `DisassociateAccounts` write. Configurations come
    /// FIRST because they "take precedence over settings made by
    /// `AssociateAccounts` and `DisassociateAccounts`"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`).
    ///
    /// No organization enrollment configuration applies to the organization's
    /// MANAGEMENT account ([`OrganizationHierarchy::is_management_account`]), so
    /// neither of the two configuration sources is resolved for it: one "can't be
    /// created for the management account"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
    /// and one stored on a parent does not reach it through the hierarchy either
    /// — "The rule doesn't apply to the management account when the account is
    /// reached through an OU or the organization root"
    /// (`smithy_query(query="doc",shape="OrganizationConfiguration",member="organizationalUnitIds")`)
    /// — even though the organization places that account directly under its
    /// root. Its mode is therefore the one set on the account itself, else the
    /// default, which is the same answer the other readers of "does a
    /// configuration apply to this account?" already give it
    /// ([`Self::organization_enrollment_configuration_status`],
    /// [`AccountScope::covers`]).
    pub fn effective_rule_mode_for_account(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_id: &str,
    ) -> EffectiveRuleMode {
        if !hierarchy.is_management_account(account_id) {
            if let Some(stored) = self.organization_enrollment_configuration(account_id) {
                return EffectiveRuleMode {
                    mode: stored.organization_rule_mode.clone(),
                    source: OrganizationRuleModeSource {
                        source_type: RULE_MODE_SOURCE_APPLIED.to_string(),
                        source_target_id: Some(account_id.to_string()),
                    },
                };
            }
            if let Some(inherited) = self.inherited_rule_mode(hierarchy, account_id) {
                return inherited;
            }
        }
        match self.enrollment(account_id).organization_rule_mode {
            Some(mode) => EffectiveRuleMode {
                mode,
                source: OrganizationRuleModeSource {
                    source_type: RULE_MODE_SOURCE_DIRECT.to_string(),
                    // Omitted for `Direct`: the mode sits on the account itself,
                    // so there is no other target to name
                    // (`smithy_query(query="doc",shape="OrganizationRuleModeSource",member="sourceTargetId")`).
                    source_target_id: None,
                },
            },
            None => default_rule_mode(),
        }
    }

    /// May an organization rule reach the accounts under the INCLUDED OU or
    /// organization root `node_id`?
    ///
    /// The documented requirement on an id a scope INCLUDES: "Each included OU
    /// or organization root must have an effective organization rule mode of
    /// `AnyAllowed`"
    /// (`smithy_query(query="shape",shape="OrganizationConfiguration")`), judged
    /// by the mode that node is in right now
    /// ([`Self::effective_rule_mode_for_node`]) — which for a node no
    /// configuration applies to, directly or from a parent, is None allowed.
    ///
    /// It is the NODE's own standing, which the per-account one cannot express
    /// because an OU has no association ([`Self::may_initiate_in`] reads an
    /// account's mode). Asked by everything that resolves those four scope
    /// members: whether a rule may be STORED with the configuration
    /// ([`Self::may_scope_rule_to`]), and whether a selection reaches an account
    /// through the node ([`Self::scope_reaches_account`]), so the write path and
    /// the preview of it cannot disagree about an included node.
    pub fn may_scope_rule_through_node(
        &self,
        hierarchy: &OrganizationHierarchy,
        node_id: &str,
    ) -> bool {
        self.effective_rule_mode_for_node(hierarchy, node_id).mode
            == ORGANIZATION_RULE_MODE_ANY_ALLOWED
    }

    /// Does `scope` reach `account_id` right now, as the rule carrying those
    /// four members would?
    ///
    /// [`AccountScope::covers`] resolves the four members themselves — named
    /// directly, reached through an included OU or organization root, less the
    /// exclusions, and never the management account through the hierarchy — and
    /// this adds the half of that resolution only the stored configurations can
    /// answer: an account reached THROUGH an included node is reached only while
    /// that node's effective organization rule mode is `AnyAllowed`
    /// ([`Self::may_scope_rule_through_node`]), because no rule may be scoped to
    /// a node in any other mode ([`Self::may_scope_rule_to`]), so nothing is ever
    /// automated there. An account the scope names directly, or a scope naming no
    /// inclusion at all, stands on the ACCOUNT's own mode instead
    /// ([`AccountScope::nodes_reaching_account`] answers `None` for both), which
    /// is the standing every selection over the stored rows is already narrowed
    /// by ([`Self::retrievable_actions`]).
    ///
    /// A READ: it stores nothing, and it is judged per call, so a node whose
    /// configuration changes moves the accounts beneath it in and out of scope
    /// without anything being rewritten.
    pub fn scope_reaches_account(
        &self,
        hierarchy: &OrganizationHierarchy,
        scope: &AccountScope,
        account_id: &str,
    ) -> bool {
        if !scope.covers(hierarchy, account_id) {
            return false;
        }
        match scope.nodes_reaching_account(hierarchy, account_id) {
            None => true,
            Some(nodes) => nodes
                .into_iter()
                .any(|node_id| self.may_scope_rule_through_node(hierarchy, node_id)),
        }
    }

    /// The accounts a configuration on `target_id` COVERS, among the accounts
    /// this service holds an enrollment for: the target itself when it names one
    /// of them, and every account the organization places at or under the target
    /// when it names a root or an OU.
    ///
    /// A configuration "sets the organization rule mode on the specified
    /// account, organizational unit (OU), or organization root and enables
    /// Automation for affected member accounts", so these are the accounts
    /// affected by it.
    ///
    /// NEVER the organization's management account, for the reason
    /// [`OrganizationHierarchy::member_accounts_affected_by`] excludes it from
    /// the same sentence's other half: no configuration applies to that account
    /// ([`Self::effective_rule_mode_for_account`]), so the mode an association
    /// set on it is not one a configuration supplies from now on, and dropping
    /// it would lose the association record itself.
    fn accounts_covered_by(
        &self,
        hierarchy: &OrganizationHierarchy,
        target_id: &str,
    ) -> Vec<String> {
        self.enrollments
            .keys()
            .filter(|account_id| !hierarchy.is_management_account(account_id))
            .filter(|account_id| {
                account_id.as_str() == target_id
                    || hierarchy
                        .ancestors_of(account_id)
                        .iter()
                        .any(|ancestor| ancestor == target_id)
            })
            .cloned()
            .collect()
    }

    /// The mode `id` takes from the closest parent that carries a configuration,
    /// or `None` when no parent does.
    fn inherited_rule_mode(
        &self,
        hierarchy: &OrganizationHierarchy,
        id: &str,
    ) -> Option<EffectiveRuleMode> {
        hierarchy.ancestors_of(id).into_iter().find_map(|ancestor| {
            let stored = self.organization_enrollment_configuration(&ancestor)?;
            Some(EffectiveRuleMode {
                mode: stored.organization_rule_mode.clone(),
                source: OrganizationRuleModeSource {
                    source_type: RULE_MODE_SOURCE_INHERITED.to_string(),
                    source_target_id: Some(ancestor),
                },
            })
        })
    }

    /// The organization root and the OUs `wanted` names, each as the
    /// `OrganizationalUnitInfo` `ListOrganizationalUnits` reports, in the
    /// hierarchy's own stable order.
    ///
    /// `wanted` is the request's `organizationalUnitIds`: "If you don't specify
    /// this parameter, the operation returns the organization root and every OU"
    /// (`smithy_query(query="doc",shape="ListOrganizationalUnitsRequest",member="organizationalUnitIds")`),
    /// so `None` selects every node. An id the organization does not hold is
    /// reported by nothing: the listing answers from the hierarchy, not from the
    /// request.
    ///
    /// A READ: it stores nothing.
    pub fn organizational_units_in_order(
        &self,
        hierarchy: &OrganizationHierarchy,
        wanted: Option<&[String]>,
    ) -> Vec<OrganizationalUnitInfo> {
        hierarchy
            .nodes_in_order()
            .into_iter()
            .filter(|node_id| wanted.is_none_or(|ids| ids.iter().any(|id| id == node_id)))
            .map(|node_id| {
                let effective = self.effective_rule_mode_for_node(hierarchy, &node_id);
                OrganizationalUnitInfo {
                    organizational_unit_id: node_id,
                    auto_enroll_member_accounts: if effective.enabled_by_configuration() {
                        AUTO_ENROLL_MEMBER_ACCOUNTS_ALL.to_string()
                    } else {
                        AUTO_ENROLL_MEMBER_ACCOUNTS_NONE.to_string()
                    },
                    organization_rule_mode: effective.mode,
                    organization_rule_mode_source: effective.source,
                }
            })
            .collect()
    }

    /// The `organizationEnrollmentConfigurationStatus`
    /// `GetEnrollmentConfiguration` reports for `account_id`, or `None` when the
    /// member is omitted.
    ///
    /// The member "Specifies whether an organization enrollment configuration on
    /// your account, or inherited from a parent OU or the organization root,
    /// enables Automation for your member account. ... This field is returned
    /// for organization member accounts, including delegated administrators.
    /// It's omitted for management accounts and accounts that aren't in an
    /// organization"
    /// (`smithy_query(query="doc",shape="GetEnrollmentConfigurationResponse",member="organizationEnrollmentConfigurationStatus")`).
    /// So both halves are read from the organization itself: whether the account
    /// is a member of one and is not its management account decides whether the
    /// member is present at all, and whether a configuration applies to the
    /// account decides which of the two values it carries.
    pub fn organization_enrollment_configuration_status(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_id: &str,
    ) -> Option<String> {
        if !hierarchy.holds_account(account_id) || hierarchy.is_management_account(account_id) {
            return None;
        }
        Some(
            if self
                .effective_rule_mode_for_account(hierarchy, account_id)
                .enabled_by_configuration()
            {
                ORGANIZATION_ENROLLMENT_CONFIGURATION_STATUS_ACTIVE.to_string()
            } else {
                ORGANIZATION_ENROLLMENT_CONFIGURATION_STATUS_INACTIVE.to_string()
            },
        )
    }

    /// Does an organization enrollment configuration APPLY to `account_id`?
    ///
    /// True for an account that carries one itself (`Applied`) and for one that
    /// takes it from its OU or the organization root (`Inherited`) — "an
    /// organization enrollment configuration on your account, or inherited from
    /// a parent OU or the organization root"
    /// (`smithy_query(query="doc",shape="GetEnrollmentConfigurationResponse",member="organizationEnrollmentConfigurationStatus")`)
    /// — which is the predicate every reader of a node or an account already
    /// reports that state through
    /// ([`EffectiveRuleMode::enabled_by_configuration`]), so no operation can
    /// disagree with those readers about which accounts a configuration
    /// governs.
    pub fn configuration_applies_to_account(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_id: &str,
    ) -> bool {
        self.effective_rule_mode_for_account(hierarchy, account_id)
            .enabled_by_configuration()
    }

    /// The first account among `account_ids` that an organization enrollment
    /// configuration applies to, or `None` when none of them does.
    ///
    /// The membership operations are documented with the same rejection —
    /// "Requests that include an account to which an organization enrollment
    /// configuration applies are rejected"
    /// (`smithy_query(query="doc",shape="AssociateAccounts")` and the same
    /// sentence on `DisassociateAccounts`) — because such a configuration
    /// "take[s] precedence over settings made by `AssociateAccounts` and
    /// `DisassociateAccounts`", so the per-account setting they write would
    /// change nothing any reader resolves. The refusal is of the WHOLE request,
    /// so the earliest such account in the order the request names them is the
    /// one it is worded with, and nothing is stored for any of them.
    pub fn account_a_configuration_applies_to(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_ids: &[String],
    ) -> Option<String> {
        account_ids
            .iter()
            .find(|account_id| self.configuration_applies_to_account(hierarchy, account_id))
            .cloned()
    }
}

/// The effective mode of a target nothing has set one for: None allowed, from no
/// source at all.
fn default_rule_mode() -> EffectiveRuleMode {
    EffectiveRuleMode {
        mode: ORGANIZATION_RULE_MODE_NONE_ALLOWED.to_string(),
        source: OrganizationRuleModeSource {
            source_type: RULE_MODE_SOURCE_DEFAULT.to_string(),
            // Omitted for `Default`: no target carries a configuration to name.
            source_target_id: None,
        },
    }
}

/// The `InvalidParameterValueException` message for a put whose target is the
/// organization's management account.
///
/// States the rule the request broke — "Organization enrollment configurations
/// can't be created for the management account"
/// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`)
/// — and the target it named, which is the one value the caller has to replace.
pub fn management_account_target_message(target_id: &str) -> String {
    format!(
        "An organization enrollment configuration cannot be created for the management account \
         {target_id}."
    )
}

/// The `InvalidParameterValueException` message for a request whose
/// `OrganizationTarget` names the organization's management account on an
/// operation that does not CREATE a configuration — the delete, which removes
/// configuration types from the target it names.
///
/// States the rule the request broke as the shared union states it — "The
/// management account can't be specified as an account target", whose `accountId`
/// member adds "You can't specify the management account"
/// (`smithy_query(query="shape",shape="OrganizationTarget")`) — and the target it
/// named, which is the one value the caller has to replace. The put words the
/// same refusal by its own documented sentence
/// ([`management_account_target_message`]), which speaks of the configuration it
/// would have created.
pub fn management_account_target_not_allowed_message(target_id: &str) -> String {
    format!("The management account {target_id} cannot be specified as an account target.")
}

/// The `InvalidParameterValueException` message for a put that would leave the
/// store holding more than [`MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS`]
/// configurations.
///
/// States the BOUND, which is the one fact a caller past it needs, and echoes no
/// target the request carried.
pub fn organization_configuration_limit_exceeded_message() -> String {
    format!(
        "The request would exceed the limit of {MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS} \
         organization enrollment configurations"
    )
}

/// The `InvalidParameterValueException` message for a membership request
/// (`AssociateAccounts`, `DisassociateAccounts`) that names an account an
/// organization enrollment configuration applies to.
///
/// States the rule the request broke — "Requests that include an account to
/// which an organization enrollment configuration applies are rejected"
/// (`smithy_query(query="doc",shape="AssociateAccounts")`) — and names the
/// account the request has to drop from `accountIds`, which is the one value the
/// caller has to change.
pub fn configured_account_message(account_id: &str) -> String {
    format!(
        "accountIds includes account {account_id}, which an organization enrollment \
         configuration applies to."
    )
}
