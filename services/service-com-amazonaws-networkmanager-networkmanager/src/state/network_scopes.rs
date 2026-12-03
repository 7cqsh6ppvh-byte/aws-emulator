// SPDX-License-Identifier: CC0-1.0

//! The stored NETWORK SCOPES of the account and the principals associated with each.
//!
//! A network scope "defines the AWS accounts and Regions that AWS Ops Agent for networking
//! analyzes" (`smithy_query query="doc" shape="CreateNetworkScope"`). It is a resource of
//! the ACCOUNT rather than of a global network — it is created, read, listed, updated and
//! deleted without naming one (`smithy_query query="operation"
//! operation="CreateNetworkScope,ListNetworkScopes"`) — carrying an id, an ARN, a name, the
//! access mode it admits principals under, the Regions it covers and tags. A PRINCIPAL is
//! one AWS account admitted to a scope; it carries no id of its own (the modelled
//! `NetworkScopePrincipal` is the scope, the account, its Regions and its state,
//! `smithy_query shape=NetworkScopePrincipal`), so the scope / account pair is its identity
//! and the store keys it by [`network_scope_principal_key`].
//!
//! Like every record of this service, a state is not a field but a function of what is
//! stored and the clock ([`NetworkScopeRecord::state_at`]), so reading one never writes.
//! The one part of a scope's state that is NOT stored at all is its `StateReason` while the
//! scope is usable: the prerequisite a scope needs can go missing after the scope was
//! created, and "for an AVAILABLE network scope, the reason clears after you resolve the
//! cause and the network scope is next checked" (`smithy_query query="doc"
//! shape="NetworkScope" member="StateReason"`), so that reason is derived from the rest of
//! the store on every read ([`ComAmazonawsNetworkmanagerNetworkmanagerState::network_scope_shape`]).

use super::*;

/// See [`GLOBAL_NETWORK_KIND`]. `NetworkScopeId` constrains only its length (1 to 50
/// characters, `smithy_query shape=NetworkScopeId`), which the `network-scope-` prefix plus
/// the 17 hex digits of [`ComAmazonawsNetworkmanagerNetworkmanagerState::next_id`] satisfy.
/// One name serves the id prefix (`network-scope-<hex>`) and the ARN resource type
/// (`network-scope/<id>`).
pub const NETWORK_SCOPE_KIND: &str = "network-scope";

/// The resource kind a refusal names when what it is about is one PRINCIPAL of a network
/// scope.
///
/// Like [`CONTEXT_STORE_ASSOCIATION_KIND`] this is not an ARN resource type and no id is
/// minted for it: the scope / account pair travels in a refusal's `ResourceId`
/// ([`network_scope_principal_key`]) and this kind in its `ResourceType`.
pub const NETWORK_SCOPE_PRINCIPAL_KIND: &str = "network-scope-principal";

/// The TERMINAL state of a network scope whose delete has completed: one of
/// `NetworkScopeState`'s values (`smithy_query shape=NetworkScopeState`, mirrored in
/// `ops::types::NETWORK_SCOPE_STATE_VALUES`), which carries PENDING, AVAILABLE, UPDATING,
/// DELETING, DELETED and FAILED — the first four being [`STATE_PENDING`],
/// [`STATE_AVAILABLE`], [`STATE_UPDATING`] and [`STATE_DELETING`], shared with the
/// resources beside it.
pub const NETWORK_SCOPE_STATE_DELETED: &str = "DELETED";

/// The state of a network scope a prerequisite blocked: "a prerequisite that you must
/// complete blocked the creation or the deletion of the network scope. The network scope
/// isn't in use, `StateReason` describes what to complete, and deleting the network scope is
/// the only way to leave this state" (`smithy_query query="doc" shape="NetworkScope"
/// member="State"`). See [`NETWORK_SCOPE_STATE_DELETED`].
pub const NETWORK_SCOPE_STATE_FAILED: &str = "FAILED";

/// The states of one principal of a network scope: `NetworkScopePrincipalState` carries
/// ASSOCIATING, ASSOCIATED, FAILED, DISASSOCIATING, DISASSOCIATED and INACTIVE
/// (`smithy_query shape=NetworkScopePrincipalState`, mirrored in
/// `ops::types::NETWORK_SCOPE_PRINCIPAL_STATE_VALUES`).
///
/// INACTIVE is the state of a principal that "no longer qualifies for the network scope,
/// because the account left the organization or the network scope's owner lost its standing
/// in the organization" (`smithy_query query="doc" shape="NetworkScopePrincipal"
/// member="State"`). Nothing of this service takes an account out of the organization it
/// reports — the organization's accounts are the ones its own service-access record names
/// ([`OrganizationServiceAccessRecord::deployed_accounts`]) and no operation removes one —
/// so a principal that was admitted stays admitted, and this service reports none in that
/// state.
pub const PRINCIPAL_STATE_ASSOCIATING: &str = "ASSOCIATING";
/// See [`PRINCIPAL_STATE_ASSOCIATING`].
pub const PRINCIPAL_STATE_ASSOCIATED: &str = "ASSOCIATED";
/// See [`PRINCIPAL_STATE_ASSOCIATING`].
pub const PRINCIPAL_STATE_FAILED: &str = "FAILED";
/// See [`PRINCIPAL_STATE_ASSOCIATING`].
pub const PRINCIPAL_STATE_DISASSOCIATING: &str = "DISASSOCIATING";
/// See [`PRINCIPAL_STATE_ASSOCIATING`].
pub const PRINCIPAL_STATE_DISASSOCIATED: &str = "DISASSOCIATED";

/// The two values `NetworkScopeAccessMode` carries (`smithy_query
/// shape=NetworkScopeAccessMode`, mirrored in
/// `ops::types::NETWORK_SCOPE_ACCESS_MODE_VALUES`): with [`ACCESS_MODE_ACCOUNTS`] "the
/// account can be any AWS account", and with [`ACCESS_MODE_ORGANIZATIONS`] "each principal
/// must be an active member account of that organization" (`smithy_query query="doc"
/// shape="NetworkScope" member="AccessMode"`).
pub const ACCESS_MODE_ACCOUNTS: &str = "ACCOUNTS";
/// See [`ACCESS_MODE_ACCOUNTS`].
pub const ACCESS_MODE_ORGANIZATIONS: &str = "ORGANIZATIONS";

/// The prerequisite an ORGANIZATIONS network scope stands on: trusted access for Network
/// Manager in the organization, which this service's own
/// `StartOrganizationServiceAccessUpdate` enables and
/// `ListOrganizationServiceAccessStatus` reports
/// ([`OrganizationServiceAccessRecord`]). One of `NetworkScopeStateReasonCode`'s values,
/// and one of `ErrorReasonCode`'s — "these are the same codes that a network scope and a
/// network scope principal carry in `StateReason`" (`smithy_query query="doc"
/// shape="ValidationException" member="ReasonCode"`) — so one constant serves the stored
/// state and the refusal of a request that needs the same prerequisite.
pub const REASON_CODE_SERVICE_ACCESS_NOT_ENABLED: &str =
    "NETWORK_MANAGER_SERVICE_ACCESS_NOT_ENABLED";

/// The reason an AVAILABLE network scope carries while one of its principals is not covered
/// in any Region of it: one of `NetworkScopeStateReasonCode`'s values (`smithy_query
/// shape=NetworkScopeStateReasonCode`), which is the scope's view of a principal that is
/// itself [`PRINCIPAL_STATE_FAILED`].
pub const REASON_CODE_PRINCIPALS_NOT_FULLY_COVERED: &str = "PRINCIPALS_NOT_FULLY_COVERED";

/// The reason a principal of an ORGANIZATIONS network scope carries while the account it
/// names is not one of the organization's: one of
/// `NetworkScopePrincipalStateReasonCode`'s values (`smithy_query
/// shape=NetworkScopePrincipalStateReasonCode`), and one of `ErrorReasonCode`'s.
pub const REASON_CODE_NOT_IN_OWNER_ORGANIZATION: &str = "NOT_IN_OWNER_ORGANIZATION";

/// How long a DELETED network scope stays readable: "`GetNetworkScope` and
/// `ListNetworkScopes` return the network scope while it's being deleted and for 2 hours
/// after it's deleted" (`smithy_query query="doc" shape="DeleteNetworkScope"`).
///
/// DOCUMENTED, so the span is the published one rather than a chosen settle delay: a scope
/// deleted less than this ago is still read back, is still listed and answers a repeated
/// delete unchanged, and past it "the operation returns `ResourceNotFoundException`" (same
/// doc) and the listing no longer carries it.
pub const DELETED_SCOPE_RETENTION: Duration = Duration::from_secs(2 * 60 * 60);

/// How many network scopes one account may hold here.
///
/// CHOSEN, like [`MAX_SSE_CONNECTS`]: no published number bounds it and the model carries
/// none, so this bound exists only so that repeated creates cannot grow the store without
/// end. `CreateNetworkScope` DOES model a `ServiceQuotaExceededException` (`smithy_query
/// query="operation" operation="CreateNetworkScope"`), so reaching it is answered with that
/// modelled error (HTTP 402) and stores nothing.
pub const MAX_NETWORK_SCOPES: usize = 100;

/// How many principals one network scope may admit here. CHOSEN for the reason
/// [`MAX_NETWORK_SCOPES`] is; `AssociateNetworkScopePrincipal` models the same quota error,
/// so reaching this bound is answered with it and stores nothing.
pub const MAX_PRINCIPALS_PER_NETWORK_SCOPE: usize = 100;

/// See [`LIMIT_GLOBAL_NETWORKS_PER_ACCOUNT`].
pub const LIMIT_NETWORK_SCOPES_PER_ACCOUNT: &str = "network-scopes-per-account";
/// See [`LIMIT_GLOBAL_NETWORKS_PER_ACCOUNT`].
pub const LIMIT_PRINCIPALS_PER_NETWORK_SCOPE: &str = "principals-per-network-scope";

/// See [`FIELD_CORE_NETWORK_ID`]: the network scope a read, an update, a delete or a
/// principal operation is addressed through.
pub const FIELD_NETWORK_SCOPE_ID: &str = "networkScopeId";
/// See [`FIELD_CORE_NETWORK_ID`]: the account a principal operation names.
pub const FIELD_PRINCIPAL: &str = "principal";
/// See [`FIELD_CORE_NETWORK_ID`]: the Regions a network scope covers.
pub const FIELD_NETWORK_SCOPE_REGIONS: &str = "networkScopeRegions";
/// See [`FIELD_CORE_NETWORK_ID`]: the name a network scope carries.
pub const FIELD_NAME: &str = "name";

/// How many characters an AWS account id has, which is what a `Principal` of a network
/// scope is: "each principal must be the ID of an AWS account that has the AWS Network
/// Manager service-linked role" (`smithy_query query="doc" shape="NetworkScope"
/// member="AccessMode"`). The modelled member admits 1 to 68 characters (`smithy_query
/// shape=Principal`), so the form of an account id is checked here rather than by the
/// schema.
const ACCOUNT_ID_DIGITS: usize = 12;

/// Whether `principal` is the ID of an AWS account: [`ACCOUNT_ID_DIGITS`] decimal digits
/// and nothing else.
pub fn is_account_id(principal: &str) -> bool {
    principal.len() == ACCOUNT_ID_DIGITS && principal.bytes().all(|digit| digit.is_ascii_digit())
}

/// Check the `Principal` a request carries: the field failure naming the member for a value
/// that is no account id.
pub fn check_principal(principal: &str) -> Result<(), ValidationException> {
    if !is_account_id(principal) {
        return Err(field_rejection(
            FIELD_PRINCIPAL,
            REASON_FIELD_VALIDATION_FAILED,
            format!(
                "a principal is the ID of an AWS account, which is {ACCOUNT_ID_DIGITS} digits, \
                 but {principal} is not"
            ),
        ));
    }
    Ok(())
}

/// Check the whole `NetworkScopeRegions` list a create or an update carries: "each Region
/// must be one where AWS Ops Agent for networking is available and can appear only once"
/// (`smithy_query query="doc" shape="CreateNetworkScopeRequest"
/// member="NetworkScopeRegions"`).
///
/// The catalog of Regions is the one this service already holds for the Regions it knows AWS
/// to have ([`SSE_PROVIDER_REGIONS`]) rather than a second copy of the same list: which
/// Regions a given feature has reached is not something this emulator can know, while a
/// Region that is no Region at all is. Every Region is checked before any of them is
/// stored, so a list with one bad entry stores nothing.
pub fn check_network_scope_regions(requested: &[String]) -> Result<(), ValidationException> {
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for region in requested {
        if !SSE_PROVIDER_REGIONS.contains(&region.as_str()) {
            return Err(field_rejection(
                FIELD_NETWORK_SCOPE_REGIONS,
                VALIDATION_REASON_OTHER,
                format!("{region} is not an Amazon Web Services Region a network scope can cover"),
            ));
        }
        if named.contains(region.as_str()) {
            return Err(field_rejection(
                FIELD_NETWORK_SCOPE_REGIONS,
                REASON_FIELD_VALIDATION_FAILED,
                format!("{region} is named more than once"),
            ));
        }
        named.insert(region.as_str());
    }
    Ok(())
}

/// The key the principal store holds one principal under: the network scope, then the
/// account, so one scope's principals are a contiguous run of the map ordered by account id
/// and a pagination token can name an offset into it.
pub fn network_scope_principal_key(network_scope_id: &str, principal: &str) -> String {
    format!("{network_scope_id}/{principal}")
}

/// A stored network scope.
#[derive(Debug, Clone)]
pub struct NetworkScopeRecord {
    pub id: String,
    pub arn: String,
    pub name: String,
    /// The access mode the create chose, which cannot be changed: "you choose the access
    /// mode when you create the network scope, and you can't change it" (`smithy_query
    /// query="doc" shape="NetworkScope" member="AccessMode"`).
    pub access_mode: String,
    /// The Regions this scope covers, in the order the request naming them last gave them.
    pub regions: Vec<String>,
    pub created_at: SystemTime,
    /// The instant the `PENDING` -> `AVAILABLE` transition the clock owes becomes due: "the
    /// network scope starts in the PENDING state and moves to AVAILABLE when it's ready, or
    /// to FAILED if a prerequisite is missing" (`smithy_query query="doc"
    /// shape="CreateNetworkScope"`). Which of the two it moves to is [`Self::blocked_by`].
    pub settled_at: SystemTime,
    /// The prerequisite that was missing when this scope was created, which is what sends it
    /// to [`NETWORK_SCOPE_STATE_FAILED`] instead of `AVAILABLE`, or `None` for a scope
    /// nothing blocked. Stored rather than derived because "a FAILED network scope keeps its
    /// reason until you delete it" (`smithy_query query="doc" shape="NetworkScope"
    /// member="StateReason"`): the state is terminal, so it does not clear when the cause
    /// is later resolved.
    pub blocked_by: Option<&'static str>,
    /// The instant the `UPDATING` -> `AVAILABLE` transition the clock owes becomes due, set
    /// by the update that changed the Regions and `None` while no such update has touched
    /// it: "a change to the Regions takes effect asynchronously, and the network scope is in
    /// the UPDATING state until the change is complete. A change to the name only takes
    /// effect immediately" (`smithy_query query="doc" shape="UpdateNetworkScope"`).
    pub updating_until: Option<SystemTime>,
    /// The instant a delete of this scope was requested, or `None` while none has been. The
    /// scope is [`STATE_DELETING`] for a [`SETTLE_DELAY`] after it, then
    /// [`NETWORK_SCOPE_STATE_DELETED`] until [`DELETED_SCOPE_RETENTION`] past that, and
    /// readable by nothing after.
    pub deleting_at: Option<SystemTime>,
    /// The `ClientToken` of the request that minted this record, kept so a retry of that
    /// request answers this record instead of minting a second scope.
    pub client_token: Option<String>,
    pub tags: Vec<Tag>,
}

impl NetworkScopeRecord {
    /// This scope's lifecycle state as of `now`.
    ///
    /// A delete overrides everything else — it is what the request asked for last, and the
    /// two states it leads through are terminal — then the create's own `PENDING` span, then
    /// the terminal `FAILED` of a scope a prerequisite blocked, then the `UPDATING` span a
    /// Region change owes, and `AVAILABLE` once none of them holds.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if let Some(requested) = self.deleting_at {
            return if now < requested + SETTLE_DELAY {
                STATE_DELETING
            } else {
                NETWORK_SCOPE_STATE_DELETED
            };
        }
        if now < self.settled_at {
            STATE_PENDING
        } else if self.blocked_by.is_some() {
            NETWORK_SCOPE_STATE_FAILED
        } else if self.updating_until.is_some_and(|due| now < due) {
            STATE_UPDATING
        } else {
            STATE_AVAILABLE
        }
    }

    /// Whether this scope is ready to use as of `now`: the one state the operations that
    /// change it or admit a principal to it require ("the network scope must be in the
    /// AVAILABLE state", `smithy_query query="doc"
    /// shape="UpdateNetworkScope,AssociateNetworkScopePrincipal,DisassociateNetworkScopePrincipal"`).
    pub fn is_available(&self, now: SystemTime) -> bool {
        self.state_at(now) == STATE_AVAILABLE
    }

    /// Whether a delete of this scope has been requested, whichever of its two states it has
    /// reached: what makes a repeated delete answer the scope unchanged.
    pub fn is_deleted(&self, now: SystemTime) -> bool {
        let state = self.state_at(now);
        state == STATE_DELETING || state == NETWORK_SCOPE_STATE_DELETED
    }

    /// Whether `GetNetworkScope` and `ListNetworkScopes` still report this scope as of
    /// `now`: every scope except one whose delete completed more than
    /// [`DELETED_SCOPE_RETENTION`] ago.
    pub fn is_readable(&self, now: SystemTime) -> bool {
        self.deleting_at
            .is_none_or(|requested| now < requested + SETTLE_DELAY + DELETED_SCOPE_RETENTION)
    }

    /// Record `requested` as the Regions this scope covers, at `now`, answering whether that
    /// CHANGED the record.
    ///
    /// A change leaves the scope `UPDATING` until the transition the clock owes falls due a
    /// [`SETTLE_DELAY`] later; an update that asks for the Regions the scope already covers,
    /// in the order it covers them, is no change, so it writes nothing and owes no
    /// transition — the rule [`write_supplied`] states for every update of this service.
    pub fn set_regions(&mut self, requested: Option<Vec<String>>, now: SystemTime) -> bool {
        if !write_supplied(&mut self.regions, requested) {
            return false;
        }
        self.updating_until = Some(now + SETTLE_DELAY);
        true
    }

    /// Record `requested` as this scope's name, answering whether that CHANGED the record.
    /// A name change "only takes effect immediately" (`smithy_query query="doc"
    /// shape="UpdateNetworkScope"`), so unlike [`Self::set_regions`] it owes no transition
    /// and leaves the scope `AVAILABLE`.
    pub fn set_name(&mut self, requested: Option<String>) -> bool {
        write_supplied(&mut self.name, requested)
    }
}

/// A stored principal of a network scope: one AWS account admitted to one scope.
#[derive(Debug, Clone)]
pub struct NetworkScopePrincipalRecord {
    pub network_scope_id: String,
    /// The account this principal names.
    pub principal: String,
    /// The instant the `ASSOCIATING` -> `ASSOCIATED` transition the clock owes becomes due.
    /// Which state it moves to is [`Self::blocked_by`].
    pub associated_at: SystemTime,
    /// The prerequisite that keeps this account out of every Region of the scope, or `None`
    /// for one nothing blocks: "FAILED: the principal isn't covered in any Region of the
    /// network scope. If you must fix the cause, `StateReason` describes it" (`smithy_query
    /// query="doc" shape="NetworkScopePrincipal" member="State"`).
    pub blocked_by: Option<&'static str>,
    /// The instant a disassociation of this principal was requested, or `None` while none
    /// has been. The principal is [`PRINCIPAL_STATE_DISASSOCIATING`] for a [`SETTLE_DELAY`]
    /// after it and is then removed: "when the removal is complete, the principal is
    /// deleted, and later requests return `ResourceNotFoundException`" (`smithy_query
    /// query="doc" shape="DisassociateNetworkScopePrincipal"`).
    pub disassociating_at: Option<SystemTime>,
}

impl NetworkScopePrincipalRecord {
    /// This principal's state as of `now`: the disassociation it was last asked for, then
    /// the association's own `ASSOCIATING` span, then the terminal `FAILED` of an account a
    /// prerequisite keeps out, and `ASSOCIATED` once none of them holds.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if let Some(requested) = self.disassociating_at {
            return if now < requested + SETTLE_DELAY {
                PRINCIPAL_STATE_DISASSOCIATING
            } else {
                PRINCIPAL_STATE_DISASSOCIATED
            };
        }
        if now < self.associated_at {
            PRINCIPAL_STATE_ASSOCIATING
        } else if self.blocked_by.is_some() {
            PRINCIPAL_STATE_FAILED
        } else {
            PRINCIPAL_STATE_ASSOCIATED
        }
    }

    /// Whether this principal has been removed as of `now`, which is what stops
    /// `ListNetworkScopePrincipals` reporting it and makes a later request for it a 404: the
    /// removal the clock owes a requested disassociation has fallen due.
    pub fn is_removed(&self, now: SystemTime) -> bool {
        self.state_at(now) == PRINCIPAL_STATE_DISASSOCIATED
    }

    /// Whether a disassociation of this principal has been requested, which is what makes a
    /// repeated disassociate answer it unchanged.
    pub fn is_disassociating(&self) -> bool {
        self.disassociating_at.is_some()
    }

    /// The `StateReason` this principal reports, or `None` where it has none.
    ///
    /// "A reason is returned when the cause is one that you must fix" (`smithy_query
    /// query="doc" shape="NetworkScopePrincipal" member="StateReason"`), which here is the
    /// prerequisite that blocked the association; a principal still associating reports the
    /// reason it is heading for, so a client polling the association sees why before the
    /// state settles. A principal on its way out reports none: the removal is what it is
    /// waiting on, and nothing about the blocked association is left to fix.
    pub fn state_reason(&self) -> Option<NetworkScopePrincipalStateReason> {
        let code = self.blocked_by?;
        if self.is_disassociating() {
            return None;
        }
        Some(NetworkScopePrincipalStateReason {
            code: Some(code.to_string()),
            message: Some(principal_reason_message(code, &self.principal)),
        })
    }

    /// The modelled `NetworkScopePrincipal` for this record as of `now`, where `regions` are
    /// the Regions of the scope: "a principal always has all of the Regions of the network
    /// scope" (`smithy_query query="doc" shape="NetworkScopePrincipal"
    /// member="PrincipalRegions"`), so they are the scope's rather than a second copy kept
    /// here.
    pub fn to_shape(&self, regions: Vec<String>, now: SystemTime) -> NetworkScopePrincipal {
        NetworkScopePrincipal {
            network_scope_id: self.network_scope_id.clone(),
            principal: self.principal.clone(),
            principal_regions: regions,
            state: self.state_at(now).to_string(),
            state_reason: self.state_reason(),
        }
    }
}

/// What a principal's `StateReason$Message` says for the reason `code`: "a human-readable
/// description of the reason, including details such as the action that was denied, the
/// account, or the Region" (`smithy_query query="doc"
/// shape="NetworkScopePrincipalStateReason" member="Message"`), which is why the account is
/// named in it.
fn principal_reason_message(code: &str, principal: &str) -> String {
    match code {
        REASON_CODE_NOT_IN_OWNER_ORGANIZATION => format!(
            "account {principal} is not a member account of the organization that owns the \
             network scope"
        ),
        _ => format!(
            "account {principal} cannot be covered until {code} is resolved"
        ),
    }
}

/// What a scope's `StateReason$Message` says for the reason `code`: the same reading
/// [`principal_reason_message`] gives, for the codes a SCOPE carries.
fn scope_reason_message(code: &str, network_scope_id: &str) -> String {
    match code {
        REASON_CODE_SERVICE_ACCESS_NOT_ENABLED => format!(
            "Network Manager service access is not enabled for the organization, so network \
             scope {network_scope_id} cannot admit the accounts of it"
        ),
        REASON_CODE_PRINCIPALS_NOT_FULLY_COVERED => format!(
            "at least one principal of network scope {network_scope_id} is not covered in any \
             of its Regions"
        ),
        _ => format!("network scope {network_scope_id} cannot be used until {code} is resolved"),
    }
}

/// The modelled `ValidationException` (HTTP 400) a network scope operation answers when the
/// prerequisite `code` is missing, carrying that code in `ReasonCode`.
///
/// "A prerequisite that you must complete before you retry the request. Only the network
/// scope operations return this value. Branch on this value rather than on `Message`. These
/// are the same codes that a network scope and a network scope principal carry in
/// `StateReason`" (`smithy_query query="doc" shape="ValidationException"
/// member="ReasonCode"`) — so the refusal of a request blocked by a prerequisite reports the
/// SAME code the stored state would, and the message is the one the stored state carries for
/// it. No `Fields` entry: no input member is at fault, which is what
/// [`VALIDATION_REASON_OTHER`] says.
pub fn missing_prerequisite(code: &'static str, network_scope_id: &str) -> ValidationException {
    ValidationException {
        message: scope_reason_message(code, network_scope_id),
        reason: Some(VALIDATION_REASON_OTHER.to_string()),
        fields: None,
        reason_code: Some(code.to_string()),
    }
}

impl ComAmazonawsNetworkmanagerNetworkmanagerState {
    /// Whether trusted access for Network Manager is enabled in the account's organization,
    /// which is the prerequisite an ORGANIZATIONS network scope stands on
    /// ([`REASON_CODE_SERVICE_ACCESS_NOT_ENABLED`]): the status this service's own
    /// organization record holds, and nothing else.
    pub fn organization_service_access_enabled(&self) -> bool {
        self.organization_service_access
            .as_ref()
            .is_some_and(|record| record.service_access_status == SERVICE_ACCESS_ENABLED)
    }

    /// The prerequisite that blocks a network scope of `access_mode` right now, or `None`
    /// when none does.
    ///
    /// An ACCOUNTS scope admits "any AWS account" and stands on nothing, so nothing blocks
    /// it. An ORGANIZATIONS scope needs the organization's trusted access for Network
    /// Manager ([`Self::organization_service_access_enabled`]).
    pub fn network_scope_prerequisite(&self, access_mode: &str) -> Option<&'static str> {
        (access_mode == ACCESS_MODE_ORGANIZATIONS && !self.organization_service_access_enabled())
            .then_some(REASON_CODE_SERVICE_ACCESS_NOT_ENABLED)
    }

    /// The prerequisite that keeps the account `principal` out of the Regions of
    /// `access_mode` scope, or `None` when none does.
    ///
    /// With [`ACCESS_MODE_ACCOUNTS`] "the account can be any AWS account", so every account
    /// is covered. With [`ACCESS_MODE_ORGANIZATIONS`] "each principal must be an active
    /// member account of that organization" (`smithy_query query="doc" shape="NetworkScope"
    /// member="AccessMode"`), and the organization's accounts are the ones its own
    /// service-access record names ([`OrganizationServiceAccessRecord::deployed_accounts`]),
    /// so an account outside them is [`REASON_CODE_NOT_IN_OWNER_ORGANIZATION`].
    pub fn principal_prerequisite(
        &self,
        access_mode: &str,
        principal: &str,
    ) -> Option<&'static str> {
        if access_mode != ACCESS_MODE_ORGANIZATIONS {
            return None;
        }
        let member = self
            .organization_service_access
            .as_ref()
            .is_some_and(|record| {
                record.service_access_status == SERVICE_ACCESS_ENABLED
                    && record
                        .deployed_accounts
                        .iter()
                        .any(|account| account == principal)
            });
        (!member).then_some(REASON_CODE_NOT_IN_OWNER_ORGANIZATION)
    }

    /// The `StateReason` the network scope `record` reports as of `now`, or `None` where it
    /// has none.
    ///
    /// "A FAILED network scope always has a reason. An AVAILABLE network scope has a reason
    /// when there's a prerequisite that you must complete. For an AVAILABLE network scope,
    /// the reason clears after you resolve the cause and the network scope is next checked. A
    /// FAILED network scope keeps its reason until you delete it." (`smithy_query
    /// query="doc" shape="NetworkScope" member="StateReason"`) — so a FAILED scope reports
    /// the stored prerequisite that blocked it, and a usable one reports the prerequisite
    /// that is missing RIGHT NOW, derived on every read: the prerequisite the scope stands on
    /// first, then a principal of it that is covered in no Region
    /// ([`REASON_CODE_PRINCIPALS_NOT_FULLY_COVERED`]).
    pub fn network_scope_state_reason(
        &self,
        record: &NetworkScopeRecord,
        now: SystemTime,
    ) -> Option<NetworkScopeStateReason> {
        let code = match record.state_at(now) {
            NETWORK_SCOPE_STATE_FAILED => record.blocked_by,
            STATE_DELETING | NETWORK_SCOPE_STATE_DELETED => None,
            _ => self
                .network_scope_prerequisite(&record.access_mode)
                .or_else(|| {
                    self.network_scope_principals_of(&record.id, now)
                        .any(|principal| {
                            principal.state_at(now) == PRINCIPAL_STATE_FAILED
                        })
                        .then_some(REASON_CODE_PRINCIPALS_NOT_FULLY_COVERED)
                }),
        }?;
        Some(NetworkScopeStateReason {
            code: Some(code.to_string()),
            message: Some(scope_reason_message(code, &record.id)),
        })
    }

    /// The modelled `NetworkScope` for the record `record` as of `now`.
    pub fn network_scope_shape(
        &self,
        record: &NetworkScopeRecord,
        now: SystemTime,
    ) -> NetworkScope {
        self.network_scope_shape_with_state(record, record.state_at(now), now)
    }

    /// The modelled `NetworkScope` for `record`, forcing `state` — used by the delete, which
    /// reports the scope it just asked to remove as [`STATE_DELETING`].
    pub fn network_scope_shape_with_state(
        &self,
        record: &NetworkScopeRecord,
        state: &str,
        now: SystemTime,
    ) -> NetworkScope {
        NetworkScope {
            network_scope_id: record.id.clone(),
            network_scope_arn: record.arn.clone(),
            name: record.name.clone(),
            access_mode: record.access_mode.clone(),
            network_scope_regions: record.regions.clone(),
            state: state.to_string(),
            state_reason: self.network_scope_state_reason(record, now),
            created_at: epoch_seconds(record.created_at),
        }
    }

    /// The modelled `NetworkScopeSummary` a listing reports for `record` as of `now`: the
    /// same members [`Self::network_scope_shape`] reports without the Regions ("to see the
    /// Regions of the network scope, call `GetNetworkScope`", `smithy_query query="doc"
    /// shape="NetworkScopeSummary" member="State"`), so a listing and a read of one scope
    /// agree on everything they both report.
    pub fn network_scope_summary(
        &self,
        record: &NetworkScopeRecord,
        now: SystemTime,
    ) -> NetworkScopeSummary {
        NetworkScopeSummary {
            network_scope_id: record.id.clone(),
            network_scope_arn: record.arn.clone(),
            name: record.name.clone(),
            access_mode: record.access_mode.clone(),
            state: record.state_at(now).to_string(),
            state_reason: self.network_scope_state_reason(record, now),
            created_at: epoch_seconds(record.created_at),
        }
    }

    /// The network scope `network_scope_id` as a reader of it sees it as of `now`, or `None`
    /// where this service holds none under that id — a scope whose retention has run out
    /// ([`NetworkScopeRecord::is_readable`]) included, since "after that, the operation
    /// returns `ResourceNotFoundException`" (`smithy_query query="doc"
    /// shape="DeleteNetworkScope"`).
    pub fn readable_network_scope(
        &self,
        network_scope_id: &str,
        now: SystemTime,
    ) -> Option<&NetworkScopeRecord> {
        self.network_scopes
            .get(network_scope_id)
            .filter(|record| record.is_readable(now))
    }

    /// The principals of `network_scope_id` a reader sees as of `now`, in account-id order:
    /// every stored principal except one whose removal has fallen due, which "is deleted, and
    /// later requests return `ResourceNotFoundException`" (`smithy_query query="doc"
    /// shape="DisassociateNetworkScopePrincipal"`).
    pub fn network_scope_principals_of<'store, 'scope>(
        &'store self,
        network_scope_id: &'scope str,
        now: SystemTime,
    ) -> impl Iterator<Item = &'store NetworkScopePrincipalRecord> + use<'store, 'scope> {
        self.network_scope_principals
            .values()
            .filter(move |record| {
                record.network_scope_id == network_scope_id && !record.is_removed(now)
            })
    }

    /// How many principals `network_scope_id` admits as of `now`, for the per-scope quota.
    pub fn network_scope_principal_count_of(
        &self,
        network_scope_id: &str,
        now: SystemTime,
    ) -> usize {
        self.network_scope_principals_of(network_scope_id, now)
            .count()
    }

    /// Drop everything the network scope `network_scope_id` holds beside its own record: the
    /// principals admitted to it, which are addressed only through it and so are unreachable
    /// once it is being deleted. Answers how many were removed.
    pub fn untie_network_scope(&mut self, network_scope_id: &str) -> usize {
        let keys: Vec<String> = self
            .network_scope_principals
            .iter()
            .filter(|(_, record)| record.network_scope_id == network_scope_id)
            .map(|(key, _)| key.clone())
            .collect();
        let removed = keys.len();
        for key in keys {
            self.network_scope_principals.remove(&key);
        }
        removed
    }

    /// Forget every network scope record and principal record no reader can reach any more as
    /// of `now`.
    ///
    /// Two kinds go:
    ///
    /// * a scope whose retention has run out. A deleted scope stays readable for
    ///   [`DELETED_SCOPE_RETENTION`] and nothing can reach it after that, so its record and
    ///   the principals admitted to it are dropped.
    /// * a principal whose removal has fallen due, whichever scope it belonged to: "when the
    ///   removal is complete, the principal is deleted, and later requests return
    ///   `ResourceNotFoundException`" (`smithy_query query="doc"
    ///   shape="DisassociateNetworkScopePrincipal"`), so nothing reaches that record either.
    ///   Dropping it is also what keeps [`Self::network_scope_principals`] bounded by
    ///   [`MAX_PRINCIPALS_PER_NETWORK_SCOPE`] per scope: every entry it holds is one a reader
    ///   reports, so a caller admitting and removing one account after another cannot grow the
    ///   map without end.
    ///
    /// Called by every WRITE of this slice and by no read: every reader filters an unreachable
    /// record out instead ([`Self::readable_network_scope`],
    /// [`Self::network_scope_principals_of`]), so what a reader reports never depends on
    /// whether some other caller swept first.
    pub fn forget_unreachable_network_scope_records(&mut self, now: SystemTime) {
        let expired: Vec<String> = self
            .network_scopes
            .iter()
            .filter(|(_, record)| !record.is_readable(now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.untie_network_scope(&id);
            self.network_scopes.remove(&id);
        }
        let removed: Vec<String> = self
            .network_scope_principals
            .iter()
            .filter(|(_, record)| record.is_removed(now))
            .map(|(key, _)| key.clone())
            .collect();
        for key in removed {
            self.network_scope_principals.remove(&key);
        }
    }
}
