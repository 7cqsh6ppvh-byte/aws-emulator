// SPDX-License-Identifier: CC0-1.0

//! The AUTHORIZATION POLICY of a Client VPN endpoint: the store it lives in, the status codes
//! one moves through, the refusal for an endpoint that has none, the bound on the document it
//! carries, and the writers a modify and a delete call.
//!
//! A submodule of [`crate::state`] beside [`super::client_vpn`], which holds the endpoints
//! themselves, and beside [`super::client_vpn_authorization_rules`], which holds their ingress
//! rules: "A Client VPN endpoint can have one authorization policy"
//! (`ModifyClientVpnEndpointAuthorizationPolicy`), so the policy is ONE record per endpoint,
//! keyed by the `ClientVpnEndpointId` every operation that acts on one names it by.
//! Everything here is re-exported by `crate::state`, so a handler reaches it as
//! `crate::state::client_vpn_authorization_policy` exactly as it reaches the helpers of the
//! module root.
//!
//! The store itself is a field of [`ComAmazonawsEc2Amazonec2State`]
//! (`client_vpn_authorization_policies`), because the state struct is one struct; it is only
//! the code that reads and writes it that lives here.
//!
//! ## Why a policy carries an owed REMOVAL beside its owed status move
//!
//! `ClientVpnAuthorizationPolicyStatus` declares `creating | updating | active | failed |
//! deleting` and no `deleted` member, so there is no state in which a policy that has been
//! taken off an endpoint can be REPORTED. A delete therefore answers `deleting` — the state it
//! leaves the policy in — and the clock owes that policy's REMOVAL one [`TRANSITION_DELAY`]
//! later, the way [`ComAmazonawsEc2Amazonec2State::materialize_due_client_vpn_endpoints`]
//! drops an endpoint whose take-down has completed: a caller reading the policy straight after
//! the delete still sees `deleting`, and once the removal falls due the endpoint has no policy
//! at all.

use super::*;

/// "creating" — "The authorization policy is being created"
/// (`ClientVpnAuthorizationPolicyStatus`), the state a modify that gives an endpoint its FIRST
/// authorization policy answers with.
pub const CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING: &str = "creating";

/// "updating" — "The authorization policy is being updated"
/// (`ClientVpnAuthorizationPolicyStatus`), the state a modify of a policy the endpoint ALREADY
/// has answers with.
pub const CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_UPDATING: &str = "updating";

/// "active" — "The authorization policy has been applied to the Client VPN endpoint"
/// (`ClientVpnAuthorizationPolicyStatus`), the state the clock owes a `creating` or `updating`
/// policy one [`TRANSITION_DELAY`] later through
/// [`ComAmazonawsEc2Amazonec2State::materialize_due_transitions`].
pub const CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE: &str = "active";

/// "deleting" — "The authorization policy is being deleted"
/// (`ClientVpnAuthorizationPolicyStatus`), the state
/// `DeleteClientVpnEndpointAuthorizationPolicy` answers for the policy it has taken off the
/// endpoint, and the one it is reported in until its removal falls due.
pub const CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_DELETING: &str = "deleting";

/// "disabled" — "The authorization policy is enforced … The default value is disabled"
/// (`ModifyClientVpnEndpointAuthorizationPolicyRequest$ShadowMode`), so a policy written
/// without a shadow mode is stored, and reported, in this one.
pub const CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED: &str = "disabled";

/// "enabled" — "The authorization policy is evaluated and the results are logged, but access
/// is not enforced" (`ClientVpnAuthorizationPolicyShadowMode`), the other member of that
/// value set.
pub const CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED: &str = "enabled";

/// How many bytes of policy document one Client VPN endpoint's authorization policy may
/// carry.
///
/// CHOSEN: `ModifyClientVpnEndpointAuthorizationPolicyRequest$PolicyDocument` is a plain
/// `String` with no `@length` (`smithy_query(query="operation",
/// operation="ModifyClientVpnEndpointAuthorizationPolicy")`), so the boundary validator cannot
/// refuse an over-long one, and the store keeps the document for as long as the endpoint has a
/// policy. A count ceiling is no memory bound on its own, so the document's bytes are charged
/// against the store's byte budget as well
/// ([`client_vpn_authorization_policy_payload_bytes`]).
pub const MAX_CLIENT_VPN_AUTHORIZATION_POLICY_DOCUMENT_BYTES: usize = 10_000;

/// `InvalidClientVpnEndpointAuthorizationPolicyNotFound` (HTTP 400): the endpoint holds no
/// authorization policy, so there is none to report or to delete — the catalogue's code for a
/// Client VPN authorization policy that cannot be resolved, read the same way
/// [`INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_RULE_NOT_FOUND`] is for a rule.
pub const INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND: &str =
    "InvalidClientVpnEndpointAuthorizationPolicyNotFound";

/// Refuse a request naming an endpoint that has no authorization policy: HTTP 400
/// [`INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND`], naming the endpoint the
/// request sent — of which the first [`MAX_ECHOED_CLIENT_VPN_ENDPOINT_ID_CHARS`] characters
/// are named, the bound every refusal of this surface quotes an endpoint id under.
///
/// One refusal for every endpoint that holds no policy — one that never had one, and one whose
/// policy a delete has already taken off — so no arm tells those apart, exactly as
/// [`client_vpn_authorization_rule_not_found`] answers every grant an endpoint does not hold.
pub fn client_vpn_authorization_policy_not_found<E>(endpoint_id: &str) -> Scaffolded<E> {
    let echoed: String = endpoint_id
        .chars()
        .take(MAX_ECHOED_CLIENT_VPN_ENDPOINT_ID_CHARS)
        .collect();
    Scaffolded::service_error(
        INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
        400,
        format!("Endpoint {echoed} does not have an authorization policy"),
    )
}

/// The one authorization policy of one Client VPN endpoint: the members
/// `GetClientVpnEndpointAuthorizationPolicy` reports, the status reached so far, and the two
/// moves the clock may owe it.
///
/// Its own record rather than a modelled shape, because the model declares none: the policy is
/// reported by the members of `GetClientVpnEndpointAuthorizationPolicyResult` and written by
/// those of `ModifyClientVpnEndpointAuthorizationPolicyRequest`, and the endpoint it belongs
/// to is the key it is stored under, so the record holds exactly what a request can set and
/// what this service derives.
#[derive(Debug, Clone)]
pub struct ClientVpnAuthorizationPolicyRecord {
    /// "The authorization policy document, written in the Cedar policy language"
    /// (`GetClientVpnEndpointAuthorizationPolicyResult$PolicyDocument`) — the document the
    /// endpoint's policy IS, stored as the request wrote it so a later get reports the same
    /// text. Nothing in this emulator evaluates it: a Client VPN authorization policy is
    /// evaluated against a client's connection on the endpoint's own VPN data plane, which no
    /// EC2 call reaches.
    pub policy_document: String,
    /// "A brief description of the authorization policy" (`$Description`); `None` when no
    /// request has given the policy one.
    pub description: Option<String>,
    /// "Specifies whether the authorization policy is evaluated in shadow mode"
    /// (`$ShadowMode`) — a `ClientVpnAuthorizationPolicyShadowMode` member, which is the
    /// setting's own off state ([`CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED`]) when
    /// no request has asked for one.
    pub shadow_mode: String,
    /// "The current state of the authorization policy" (`$Status`), a
    /// `ClientVpnAuthorizationPolicyStatus` member.
    pub status: String,
    /// The status the clock owes this policy while it is still transient (`creating` or
    /// `updating` -> `active`); `None` once it has been applied, and `None` on one a delete is
    /// taking off — that one owes a removal instead.
    pub pending: Option<PendingStateMove>,
    /// When the clock owes this policy's REMOVAL from the endpoint, set by
    /// `DeleteClientVpnEndpointAuthorizationPolicy`; `None` on a policy nothing has deleted.
    ///
    /// An instant rather than a [`PendingStateMove`] because there is no state to move to:
    /// `ClientVpnAuthorizationPolicyStatus` declares no `deleted` member, so what the clock
    /// owes is the record's removal and not a further status — see this module's own docs.
    pub removal_due_at: Option<Instant>,
}

/// What one authorization policy is written with: the endpoint it is applied to, the document
/// it evaluates, the description the request gave it and the shadow mode it is evaluated in.
///
/// Every member this service itself owns — the status the policy starts in and the moves the
/// clock owes it — is derived by
/// [`ComAmazonawsEc2Amazonec2State::write_client_vpn_authorization_policy`] rather than taken
/// from a caller, so two writers cannot report one policy differently.
#[derive(Debug, Clone, Default)]
pub struct ClientVpnAuthorizationPolicySpec {
    /// The endpoint whose one authorization policy this is.
    pub client_vpn_endpoint_id: String,
    /// The policy document the endpoint evaluates.
    pub policy_document: String,
    /// The description the policy carries, or `None` for one with none.
    pub description: Option<String>,
    /// The `ClientVpnAuthorizationPolicyShadowMode` the policy is evaluated in.
    pub shadow_mode: String,
    /// The `ClientToken` this write is to be recorded under, so a replay of the same request
    /// reports the policy instead of writing it again; `None` for a request that carried none.
    ///
    /// Recorded by the writer rather than by its caller, so the bytes the index retains are
    /// charged by the same call that charges the policy itself.
    pub client_token: Option<String>,
}

/// The caller-chosen bytes one recorded `ClientToken` of a policy write holds: the token and
/// the endpoint whose policy it names, on top of the fixed [`STORED_RECORD_OVERHEAD_BYTES`]
/// every stored record costs.
///
/// The ONE definition of that charge, beside the policy's own
/// ([`client_vpn_authorization_policy_payload_bytes`]): the write charges exactly it, and
/// forgetting the token gives back exactly the same number — so a caller that writes one
/// endpoint's policy under one token after another cannot grow this index past the store's
/// byte budget.
pub fn client_vpn_authorization_policy_client_token_bytes(
    token: &str,
    endpoint_id: &str,
) -> usize {
    STORED_RECORD_OVERHEAD_BYTES
        .saturating_add(token.len())
        .saturating_add(endpoint_id.len())
}

/// The caller-chosen bytes one stored authorization policy holds: the endpoint it is on, its
/// document, its description and its shadow mode, on top of the fixed
/// [`STORED_RECORD_OVERHEAD_BYTES`] every stored record costs.
///
/// The ONE definition of that charge, as [`client_vpn_authorization_rule_payload_bytes`] is
/// for a rule: a write charges exactly it, a write that REPLACES a policy gives back exactly
/// what the replaced one was charged, and a removal gives back the same number.
pub fn client_vpn_authorization_policy_payload_bytes(
    endpoint_id: &str,
    record: &ClientVpnAuthorizationPolicyRecord,
) -> usize {
    STORED_RECORD_OVERHEAD_BYTES
        .saturating_add(endpoint_id.len())
        .saturating_add(record.policy_document.len())
        .saturating_add(record.description.as_deref().map_or(0, str::len))
        .saturating_add(record.shadow_mode.len())
}

impl ComAmazonawsEc2Amazonec2State {
    /// Whether another authorization policy fits inside the store's ceiling
    /// ([`MAX_STORED_RECORDS_PER_STORE`]), on the contract of [`Self::has_vpc_capacity`]: a
    /// writer asks this BEFORE storing one. A write that replaces the policy an endpoint
    /// already has stores no further record, so it does not have to clear this gate.
    pub fn has_client_vpn_authorization_policy_capacity(&self) -> bool {
        self.client_vpn_authorization_policies.len() < MAX_STORED_RECORDS_PER_STORE
    }

    /// The authorization policy of the endpoint `endpoint_id` names, or `None` when that
    /// endpoint has none.
    pub fn client_vpn_authorization_policy(
        &self,
        endpoint_id: &str,
    ) -> Option<&ClientVpnAuthorizationPolicyRecord> {
        self.client_vpn_authorization_policies.get(endpoint_id)
    }

    /// Create or replace the one authorization policy of a Client VPN endpoint and answer the
    /// `ClientVpnAuthorizationPolicyStatus` the write left it in — or `None` when one of the
    /// store's bounds would be crossed and NOTHING was stored.
    ///
    /// The seam `ModifyClientVpnEndpointAuthorizationPolicy` calls. "A Client VPN endpoint can
    /// have one authorization policy", so the write REPLACES the policy the endpoint holds
    /// rather than storing a second one, and which state it answers is which of the two the
    /// call did: [`CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING`] for an endpoint that had
    /// none (one whose policy is already on its way out included — the record it leaves behind
    /// is no longer a policy of the endpoint), and
    /// [`CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_UPDATING`] for one it already had. The clock
    /// owes the policy [`CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE`] one
    /// [`TRANSITION_DELAY`] later through [`Self::materialize_due_transitions`]: the span is
    /// never zero, so a caller reading the policy straight after the call that wrote it still
    /// sees the state that call answered.
    pub fn write_client_vpn_authorization_policy(
        &mut self,
        spec: ClientVpnAuthorizationPolicySpec,
    ) -> Option<String> {
        // The bound on the document a policy carries, which the handler refuses an over-long
        // one with [`invalid_parameter_value`] before reaching here: enforced AGAIN by the one
        // writer of a policy, so no caller of the store can leave a document behind that a get
        // of the policy would then report.
        if spec.policy_document.len() > MAX_CLIENT_VPN_AUTHORIZATION_POLICY_DOCUMENT_BYTES {
            return None;
        }
        let endpoint_id = spec.client_vpn_endpoint_id;
        // What the policy being replaced was charged, and whether there IS one to replace: a
        // record whose removal the clock already owes is not a policy of the endpoint any
        // more, so a write over it creates rather than updates — but its bytes still go back.
        let (refund, replaces_a_policy) =
            match self.client_vpn_authorization_policies.get(&endpoint_id) {
                None => (0, false),
                Some(held) => (
                    client_vpn_authorization_policy_payload_bytes(&endpoint_id, held),
                    held.removal_due_at.is_none(),
                ),
            };
        let status = if replaces_a_policy {
            CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_UPDATING
        } else {
            CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING
        };
        let record = ClientVpnAuthorizationPolicyRecord {
            policy_document: spec.policy_document,
            description: spec.description,
            shadow_mode: spec.shadow_mode,
            status: status.to_string(),
            pending: Some(PendingStateMove::starting_now(
                CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE,
            )),
            removal_due_at: None,
        };
        let charge = client_vpn_authorization_policy_payload_bytes(&endpoint_id, &record)
            // The token this write is recorded under is retained by the index until the policy
            // is removed, so its bytes are part of what this call stores — one already recorded
            // for this endpoint is overwritten and so costs nothing further.
            .saturating_add(spec.client_token.as_deref().map_or(0, |token| {
                match self.client_vpn_authorization_policy_client_tokens.get(token) {
                    Some(named) if named == &endpoint_id => 0,
                    _ => client_vpn_authorization_policy_client_token_bytes(token, &endpoint_id),
                }
            }));
        // A count ceiling only for a policy this store does not hold a record for yet, then
        // the byte budget on the NET change: the document is text the caller chose the length
        // of, so replacing a small policy with a large one grows the store by the difference.
        if refund == 0 && !self.has_client_vpn_authorization_policy_capacity() {
            return None;
        }
        if self.would_exceed_stored_bytes_after_refund(charge, refund) {
            return None;
        }
        self.release_stored_bytes(refund);
        self.add_stored_bytes(charge);
        if let Some(token) = spec.client_token {
            self.client_vpn_authorization_policy_client_tokens
                .insert(token, endpoint_id.clone());
        }
        self.client_vpn_authorization_policies
            .insert(endpoint_id, record);
        Some(status.to_string())
    }

    /// Forget every `ClientToken` that names the authorization policy of `endpoint_id`, giving
    /// the bytes each was charged back to the store's budget.
    ///
    /// What both removals of a policy call, the way the removal of any other record of this
    /// crate forgets its tokens ([`Self::revoke_client_vpn_authorization_rule`]): a token that
    /// outlived the policy it names would both hold bytes nothing can reach and replay into a
    /// policy the store no longer holds.
    fn forget_client_vpn_authorization_policy_client_tokens_of(&mut self, endpoint_id: &str) {
        let mut released = 0usize;
        self.client_vpn_authorization_policy_client_tokens
            .retain(|token, named| {
                if named != endpoint_id {
                    return true;
                }
                released = released.saturating_add(
                    client_vpn_authorization_policy_client_token_bytes(token, named),
                );
                false
            });
        if released > 0 {
            self.release_stored_bytes(released);
        }
    }

    /// Take the authorization policy off the endpoint `endpoint_id` names and answer the
    /// `deleting` state the delete left it in — or `None` when that endpoint has no policy.
    ///
    /// The seam `DeleteClientVpnEndpointAuthorizationPolicy` calls. The record stays in the
    /// store in [`CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_DELETING`] and the clock owes its
    /// REMOVAL one [`TRANSITION_DELAY`] later through [`Self::materialize_due_transitions`],
    /// for the reason this module's own docs give: the model declares no state a deleted
    /// policy could be reported in, so `deleting` is the last one there is.
    ///
    /// A policy already on its way out keeps the state it is in and is owed nothing new, so a
    /// repeated delete reports that state rather than restarting the removal.
    pub fn delete_client_vpn_authorization_policy(&mut self, endpoint_id: &str) -> Option<String> {
        let record = self.client_vpn_authorization_policies.get_mut(endpoint_id)?;
        if record.removal_due_at.is_some() {
            return Some(record.status.clone());
        }
        record.status = CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_DELETING.to_string();
        // The status move the policy still owed is not owed any more: it is on its way off the
        // endpoint, not on its way to being applied.
        record.pending = None;
        record.removal_due_at = Some(Instant::now() + TRANSITION_DELAY);
        Some(record.status.clone())
    }

    /// Drop the authorization policy of the endpoint `endpoint_id` names, giving its bytes back
    /// to the store's budget.
    ///
    /// What [`Self::delete_client_vpn_endpoint`] calls for the endpoint it is taking down: the
    /// policy is a policy ON an endpoint rather than a resource of its own, so there is nothing
    /// left for it to authorize once the endpoint is going away, and it is dropped outright
    /// rather than left `deleting` with a removal nothing would read.
    ///
    /// Every `ClientToken` that names the policy is dropped with it, with the bytes each was
    /// charged ([`Self::forget_client_vpn_authorization_policy_client_tokens_of`]).
    pub(crate) fn drop_client_vpn_authorization_policy(&mut self, endpoint_id: &str) {
        if let Some(record) = self.client_vpn_authorization_policies.remove(endpoint_id) {
            self.release_stored_bytes(client_vpn_authorization_policy_payload_bytes(
                endpoint_id,
                &record,
            ));
        }
        self.forget_client_vpn_authorization_policy_client_tokens_of(endpoint_id);
    }

    /// Apply what the clock owes every authorization policy that has reached its due instant by
    /// `now`: the `creating`/`updating` -> `active` move, and the REMOVAL a delete owes.
    ///
    /// Called by [`Self::materialize_due_transitions`], which is what a reporting operation
    /// calls: each was owed at its instant whether or not anybody asked, so applying it on a
    /// read changes nothing a later caller would not have seen anyway.
    pub(crate) fn materialize_due_client_vpn_authorization_policies(&mut self, now: Instant) {
        let mut released = 0usize;
        let mut removed: Vec<String> = Vec::new();
        self.client_vpn_authorization_policies
            .retain(|endpoint_id, record| {
                if record.removal_due_at.is_some_and(|due_at| now >= due_at) {
                    released = released.saturating_add(
                        client_vpn_authorization_policy_payload_bytes(endpoint_id, record),
                    );
                    removed.push(endpoint_id.clone());
                    return false;
                }
                if let Some(code) = record
                    .pending
                    .as_ref()
                    .and_then(|pending| pending.due_by(now))
                    .map(str::to_string)
                {
                    record.status = code;
                    record.pending = None;
                }
                true
            });
        if released > 0 {
            self.release_stored_bytes(released);
        }
        // A token that named a policy the clock has now removed names nothing, so it goes with
        // it, and with the bytes it was charged — the same bound
        // [`Self::drop_client_vpn_authorization_policy`] keeps the index under.
        for endpoint_id in &removed {
            self.forget_client_vpn_authorization_policy_client_tokens_of(endpoint_id);
        }
    }
}
