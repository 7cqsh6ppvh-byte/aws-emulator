// SPDX-License-Identifier: CC0-1.0

//! The CONTENT of an IPAM policy: the state a create leaves one in, the one write a create
//! makes, and the allocation-rule documents a policy's rules live in.
//!
//! "Allocation rules are optional configurations within an IPAM policy that map Amazon Web
//! Services resource types to specific IPAM pools" (`ModifyIpamPolicyAllocationRules`), and
//! one document is the rules of ONE (locale, resource type) pair: that pair is what
//! `ModifyIpamPolicyAllocationRules` writes against and what `GetIpamPolicyAllocationRules`
//! reports, so the store is keyed by it rather than by a document id — the API mints none.
//!
//! The policies themselves live on the service's one state struct
//! ([`ComAmazonawsEc2Amazonec2State::ipam_policies`], whose section of the module root holds
//! the record, the insert and the deletion), so only the primitives over a policy's rules
//! live here.

use std::collections::BTreeMap;

use super::{ComAmazonawsEc2Amazonec2State, STORED_RECORD_OVERHEAD_BYTES};
use crate::ops::types::{IpamPolicyAllocationRule, IpamPolicyDocument};

/// An IPAM policy a create has answered and the clock has not finished: the `IpamPolicyState`
/// catalog's `create-in-progress` member (the generated catalog is
/// `crate::ops::types::IPAM_POLICY_STATE_VALUES`).
///
/// The state `CreateIpamPolicy` answers in, the way an IPAM scope's and an IPAM pool's
/// creates answer theirs: the clock owes the policy
/// [`super::IPAM_POLICY_STATE_CREATE_COMPLETE`] one [`super::TRANSITION_DELAY`] later.
pub const IPAM_POLICY_STATE_CREATE_IN_PROGRESS: &str = "create-in-progress";

/// How many allocation-rule documents one IPAM policy holds before
/// `ModifyIpamPolicyAllocationRules` is refused.
///
/// CHOSEN: the model bounds neither the locales nor the resource types a policy may carry
/// documents for (`ModifyIpamPolicyAllocationRulesRequest$Locale` is a plain `String`), and
/// nothing in this emulator reclaims one, so the store needs a ceiling that is not the
/// process's memory. A count ceiling is not a memory bound on its own, so the caller-chosen
/// bytes of each document are charged against the store's byte budget too
/// ([`ipam_policy_document_payload_bytes`]).
pub const MAX_IPAM_POLICY_DOCUMENTS_PER_POLICY: usize = 64;

/// How many allocation rules one document holds before that call is refused.
///
/// CHOSEN for the same reason: `IpamPolicyAllocationRuleListRequest` carries no `@length`
/// (`smithy_query(query="shape",shape="IpamPolicyAllocationRuleListRequest")`), and each rule
/// is a caller-chosen pool id this store would retain.
pub const MAX_IPAM_POLICY_ALLOCATION_RULES: usize = 64;

/// The bytes one stored allocation-rule document holds: its locale, its resource type and the
/// pool id of each of its rules, on top of the fixed [`STORED_RECORD_OVERHEAD_BYTES`] every
/// stored record costs.
///
/// The ONE definition of that charge, the way [`super::ipam_policy_payload_bytes`] is for the
/// policy itself: a writer charges exactly it, and a writer that replaces a document releases
/// exactly it.
pub fn ipam_policy_document_payload_bytes(
    locale: &str,
    resource_type: &str,
    rules: &[IpamPolicyAllocationRule],
) -> usize {
    rules
        .iter()
        .map(|rule| rule.source_ipam_pool_id.as_deref().map_or(0, str::len))
        .fold(
            STORED_RECORD_OVERHEAD_BYTES
                .saturating_add(locale.len())
                .saturating_add(resource_type.len()),
            |held, rule| held.saturating_add(rule),
        )
}

/// Is `allowed` the `IpamPolicyResourceType` catalog — the value set the model declares for
/// the resource type an IPAM policy's allocation rules are stated for
/// (`crate::ops::types::IPAM_POLICY_RESOURCE_TYPE_VALUES`)?
///
/// Keyed to the TYPE's value set, the way every catalog-keyed refusal of this crate is
/// ([`super::is_modelled_catalog`] records that rule), so every member of this model that
/// names such a resource type is refused an unpublished one in the same words — whichever
/// side of dispatch found the value.
pub fn is_ipam_policy_resource_type_catalog(allowed: &[String]) -> bool {
    super::is_modelled_catalog(
        allowed,
        crate::ops::types::IPAM_POLICY_RESOURCE_TYPE_VALUES,
    )
}

/// How EC2 states a resource type the `IpamPolicyResourceType` catalog does not hold: HTTP 400
/// `InvalidParameterValue`, "The resource type `<value>` is not valid."
///
/// RECORDED: EC2 does not state this refusal as the generic `Value (…) for parameter … is
/// invalid.` clause and it names neither the parameter nor the catalog — only the value it
/// could not read, unquoted. The sentence lives with the TYPE it belongs to, where both sides
/// of dispatch read it: the service's wording of a modelled catalog violation
/// (`crate::service::parameter_refusals`) and the handlers that resolve the member themselves,
/// so a caller reads one wording whichever side refused the value. That echo is bounded the
/// way every refusal of this crate bounds a value the caller chose the length of.
pub fn ipam_policy_resource_type_refusal_message(value: &str) -> String {
    format!(
        "The resource type {value} is not valid.",
        value = super::echoed_resource_id(value),
    )
}

impl ComAmazonawsEc2Amazonec2State {
    /// Store the policy `record` is, answer the `IpamPolicyId` it was given, and remember the
    /// `client_token` the create carried — or `None` when the store is at one of its ceilings
    /// and NOTHING was stored.
    ///
    /// The one write `CreateIpamPolicy` makes, the way
    /// [`ComAmazonawsEc2Amazonec2State::insert_created_ipam_scope`] is for a created scope:
    /// the id, the ARN and the owning account are minted by
    /// [`ComAmazonawsEc2Amazonec2State::insert_ipam_policy`], and the token's own bytes are
    /// charged to the store's budget here, because the map retains them for the process's
    /// lifetime.
    pub fn insert_created_ipam_policy(
        &mut self,
        client_token: Option<&str>,
        record: super::IpamPolicyRecord,
    ) -> Option<String> {
        let retained = client_token.unwrap_or_default().len();
        let policy_id = self.insert_ipam_policy(record)?;
        self.add_stored_bytes(retained);
        if let Some(token) = client_token {
            self.ipam_policy_client_tokens
                .insert(token.to_string(), policy_id.clone());
        }
        Some(policy_id)
    }

    /// Whether the policy `policy_id` names has room for a document under a (locale, resource
    /// type) pair it does not carry one for yet ([`MAX_IPAM_POLICY_DOCUMENTS_PER_POLICY`]).
    ///
    /// A pair the policy ALREADY carries a document for needs no room: that write replaces
    /// the rules of a document the store already holds.
    pub fn has_ipam_policy_document_room(
        &self,
        policy_id: &str,
        locale: &str,
        resource_type: &str,
    ) -> bool {
        if self
            .ipam_policy_allocation_rules
            .contains_key(&document_key(policy_id, locale, resource_type))
        {
            return true;
        }
        self.ipam_policy_documents(policy_id).len() < MAX_IPAM_POLICY_DOCUMENTS_PER_POLICY
    }

    /// Write `rules` as the allocation rules of the (locale, resource type) pair of the policy
    /// `policy_id` names, and answer the document as the store then holds it.
    ///
    /// "Modifies the allocation rules in an IPAM policy"
    /// (`ModifyIpamPolicyAllocationRules`): the rules the request carries REPLACE the ones
    /// that pair held, because the call states the rules of the pair rather than adding to
    /// them — and an empty list is the documented way back to "no rules are defined", in
    /// which case "the resource types default to using Amazon-provided IP addresses"
    /// (`IpamPolicyDocument$AllocationRules`), so the pair keeps a document carrying none
    /// rather than losing it.
    ///
    /// The bytes the replaced document held go back to the store's budget on exactly the
    /// terms they were taken on ([`ipam_policy_document_payload_bytes`]), so a pair rewritten
    /// any number of times cannot drift the budget.
    pub fn set_ipam_policy_allocation_rules(
        &mut self,
        policy_id: &str,
        locale: &str,
        resource_type: &str,
        rules: Vec<IpamPolicyAllocationRule>,
    ) -> IpamPolicyDocument {
        let key = document_key(policy_id, locale, resource_type);
        let released = self
            .ipam_policy_allocation_rules
            .get(&key)
            .map_or(0, |held| {
                ipam_policy_document_payload_bytes(locale, resource_type, held)
            });
        let charged = ipam_policy_document_payload_bytes(locale, resource_type, &rules);
        self.ipam_policy_allocation_rules.insert(key, rules);
        self.release_stored_bytes(released);
        self.add_stored_bytes(charged);
        self.ipam_policy_document(policy_id, locale, resource_type)
            .unwrap_or_else(|| ipam_policy_document(policy_id, locale, resource_type, &[]))
    }

    /// The one allocation-rule document the policy `policy_id` names holds for that (locale,
    /// resource type) pair, or `None` for a pair it holds none for.
    pub fn ipam_policy_document(
        &self,
        policy_id: &str,
        locale: &str,
        resource_type: &str,
    ) -> Option<IpamPolicyDocument> {
        let rules = self
            .ipam_policy_allocation_rules
            .get(&document_key(policy_id, locale, resource_type))?;
        Some(ipam_policy_document(
            policy_id,
            locale,
            resource_type,
            rules,
        ))
    }

    /// Every allocation-rule document the policy `policy_id` names holds, in (locale,
    /// resource type) order — the stable order the store keeps them in, which is the order
    /// `GetIpamPolicyAllocationRules` pages through.
    pub fn ipam_policy_documents(&self, policy_id: &str) -> Vec<IpamPolicyDocument> {
        self.ipam_policy_allocation_rules
            .range(document_key(policy_id, "", "")..)
            .take_while(|((held, _, _), _)| held == policy_id)
            .map(|((_, locale, resource_type), rules)| {
                ipam_policy_document(policy_id, locale, resource_type, rules)
            })
            .collect()
    }

    /// Drop every allocation-rule document of the policy `policy_id` names, giving the bytes
    /// they held back to the store's budget.
    ///
    /// A policy on its way out carries no rules anybody can act on, so its documents leave
    /// with it — called by the one writer that starts a policy's deletion
    /// ([`ComAmazonawsEc2Amazonec2State::begin_ipam_policy_deletion`]).
    pub fn drop_ipam_policy_documents(&mut self, policy_id: &str) {
        let keys: Vec<(String, String, String)> = self
            .ipam_policy_allocation_rules
            .range(document_key(policy_id, "", "")..)
            .take_while(|((held, _, _), _)| held == policy_id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let Some(rules) = self.ipam_policy_allocation_rules.remove(&key) else {
                continue;
            };
            let (_, locale, resource_type) = key;
            self.release_stored_bytes(ipam_policy_document_payload_bytes(
                &locale,
                &resource_type,
                &rules,
            ));
        }
    }
}

/// The key one document is held under: its policy, its locale and its resource type, in that
/// order — so the documents of one policy are a contiguous range of the map, and within a
/// policy they are ordered by locale and then by resource type.
fn document_key(policy_id: &str, locale: &str, resource_type: &str) -> (String, String, String) {
    (
        policy_id.to_string(),
        locale.to_string(),
        resource_type.to_string(),
    )
}

/// The modelled [`IpamPolicyDocument`] a stored pair reports as: "the ID of the IPAM policy",
/// "the locale of the IPAM policy document", "the resource type of the IPAM policy document"
/// and "the allocation rules in the IPAM policy document" (`IpamPolicyDocument`).
///
/// Built HERE rather than stored, so every operation that reports a document reports the same
/// projection of the same rules.
fn ipam_policy_document(
    policy_id: &str,
    locale: &str,
    resource_type: &str,
    rules: &[IpamPolicyAllocationRule],
) -> IpamPolicyDocument {
    IpamPolicyDocument {
        ipam_policy_id: Some(policy_id.to_string()),
        locale: Some(locale.to_string()),
        resource_type: Some(resource_type.to_string()),
        allocation_rules: Some(rules.to_vec()),
    }
}

/// The documents of every IPAM policy, as the state struct holds them.
///
/// A type alias rather than a struct: the map IS the store, and the key is what identifies a
/// document ([`document_key`]).
pub type IpamPolicyDocumentStore = BTreeMap<(String, String, String), Vec<IpamPolicyAllocationRule>>;
