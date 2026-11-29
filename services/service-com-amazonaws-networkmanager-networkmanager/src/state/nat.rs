// SPDX-License-Identifier: CC0-1.0

//! The stored NAT configuration of a core network ATTACHMENT: whether the core network
//! translates the source addresses of traffic from the attachment, whether it installs
//! system routes for the translated blocks, and the NAT rules that do the translating.
//!
//! "Updates the NAT configuration of a core network attachment. You can enable or disable
//! NAT gateway support, specify whether the core network installs system routes for the NAT
//! CIDR blocks, and replace the NAT rules of the attachment" (`smithy_query query="doc"
//! shape="UpdateAttachmentNatConfiguration"`). The configuration is part of the attachment —
//! the modelled `Attachment` reports `NatGatewaySupport` and `NatSystemRouteSupport`
//! (`smithy_query shape=Attachment`) — so it is held on [`AttachmentRecord`] rather than in a
//! map beside it, and every read of an attachment reports the one configuration it carries.
//!
//! Like every record of this service, no state is a field: the support state and each rule's
//! state are functions of what is stored and the clock ([`NatConfigurationRecord::support_at`]),
//! so reading a configuration never writes.

use super::*;

use ::ipnet::Ipv4Net;

/// The states NAT gateway support on an attachment passes through: `NatGatewaySupportState`
/// carries ENABLED, ENABLING, DISABLED, DISABLING and PENDING_ATTACHMENT_ACCEPTANCE
/// (`smithy_query shape=NatGatewaySupportState`, mirrored in
/// `ops::types::NAT_GATEWAY_SUPPORT_STATE_VALUES`). "Changes are applied asynchronously"
/// (`smithy_query query="doc" shape="UpdateAttachmentNatConfiguration"`), so a change is
/// ENABLING or DISABLING until the transition the clock owes falls due.
pub const NAT_SUPPORT_ENABLED: &str = "ENABLED";
/// See [`NAT_SUPPORT_ENABLED`].
pub const NAT_SUPPORT_ENABLING: &str = "ENABLING";
/// See [`NAT_SUPPORT_ENABLED`].
pub const NAT_SUPPORT_DISABLED: &str = "DISABLED";
/// See [`NAT_SUPPORT_ENABLED`].
pub const NAT_SUPPORT_DISABLING: &str = "DISABLING";

/// The two values an update may ASK for: `NatGatewaySupportValue` carries ENABLE and DISABLE
/// (`smithy_query shape=NatGatewaySupportValue`, mirrored in
/// `ops::types::NAT_GATEWAY_SUPPORT_VALUE_VALUES`) — what to do, as against the state
/// [`NAT_SUPPORT_ENABLED`] and friends report.
pub const NAT_SUPPORT_ENABLE: &str = "ENABLE";
/// See [`NAT_SUPPORT_ENABLE`].
pub const NAT_SUPPORT_DISABLE: &str = "DISABLE";

/// Whether the `NatGatewaySupport` a request carries asks for support to be switched ON,
/// `None` where it carries none, or the refusal naming `member` where the value is neither of
/// the two [`NAT_SUPPORT_ENABLE`] and [`NAT_SUPPORT_DISABLE`] name.
///
/// The member is modelled as the enum `NatGatewaySupportValue`, so the constraint walk ahead
/// of a handler refuses anything else first; reading the two values EXPLICITLY here is what
/// keeps an unmodelled string from being taken for "disabled" rather than refused, and gives
/// every operation that takes the member one reading of it.
pub fn requested_nat_support(
    member: &str,
    asked: Option<&str>,
) -> Result<Option<bool>, ValidationException> {
    match asked {
        None => Ok(None),
        Some(NAT_SUPPORT_ENABLE) => Ok(Some(true)),
        Some(NAT_SUPPORT_DISABLE) => Ok(Some(false)),
        Some(_) => Err(field_rejection(
            member,
            REASON_FIELD_VALIDATION_FAILED,
            format!("must be one of {NAT_SUPPORT_ENABLE}, {NAT_SUPPORT_DISABLE}"),
        )),
    }
}

/// The states one NAT rule passes through: `NatRuleState` carries CREATING, MODIFYING,
/// DELETING, ACTIVATING, ACTIVATED, DEACTIVATING, DEACTIVATED, FAILED and
/// PENDING_ATTACHMENT_ACCEPTANCE (`smithy_query shape=NatRuleState`, mirrored in
/// `ops::types::NAT_RULE_STATE_VALUES`), each documented against what the attachment and its
/// support state are doing: a rule being created, modified or deleted carries the first
/// three, one waiting for support to be switched on or off carries ACTIVATING or
/// DEACTIVATING, and a settled rule is ACTIVATED where support is on and DEACTIVATED where
/// it is off. FAILED is for "the attachment failed to be created", which no attachment this
/// service stores does, so nothing here reports it.
pub const NAT_RULE_CREATING: &str = "CREATING";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_MODIFYING: &str = "MODIFYING";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_DELETING: &str = "DELETING";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_ACTIVATING: &str = "ACTIVATING";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_ACTIVATED: &str = "ACTIVATED";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_DEACTIVATING: &str = "DEACTIVATING";
/// See [`NAT_RULE_CREATING`].
pub const NAT_RULE_DEACTIVATED: &str = "DEACTIVATED";

/// See [`FIELD_CORE_NETWORK_ID`]: the members an update of a NAT configuration carries, and
/// the filter map a listing of NAT configurations narrows itself with.
pub const FIELD_ATTACHMENT_ID: &str = "attachmentId";
/// See [`FIELD_ATTACHMENT_ID`].
pub const FIELD_NAT_GATEWAY_SUPPORT: &str = "natGatewaySupport";
/// See [`FIELD_ATTACHMENT_ID`].
pub const FIELD_NAT_GATEWAY_RULES: &str = "natGatewayRules";
/// See [`FIELD_ATTACHMENT_ID`].
pub const FIELD_FILTERS: &str = "filters";

/// The multicast block a rule's source may not reach into: "the CIDR block can't overlap
/// with the multicast range (224.0.0.0/4)" (`smithy_query query="doc" shape="NatRuleRequest"
/// member="MatchSourceCidr"`).
const MULTICAST_BLOCK: &str = "224.0.0.0/4";

/// The blocks a rule's NAT CIDR has to sit inside: "the CIDR block must be within a private
/// (RFC 1918) or shared address space (RFC 6598) range" (`smithy_query query="doc"
/// shape="NatRuleRequest" member="NatCidr"`) — the three RFC 1918 private blocks and the one
/// RFC 6598 shared block.
const TRANSLATABLE_BLOCKS: [&str; 4] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "100.64.0.0/10",
];

/// The filter names a listing of NAT configurations selects on: "the following filters are
/// supported: `nat-gateway-support` …, `nat-system-route-support` …, `rule-number` …,
/// `match-source-cidr` …, `nat-cidr` …, `nat-rule-state`" (`smithy_query query="doc"
/// shape="ListAttachmentNatConfigurationsRequest" member="Filters"`), in the order that
/// documentation lists them — which is the order a refusal naming the set reads in.
pub const NAT_FILTER_NAMES: [&str; 6] = [
    "nat-gateway-support",
    "nat-system-route-support",
    "rule-number",
    "match-source-cidr",
    "nat-cidr",
    "nat-rule-state",
];

/// How many filter values one listing of NAT configurations may carry ACROSS its filters:
/// "you can specify up to 10 filter values in total" (`smithy_query query="doc"
/// shape="ListAttachmentNatConfigurationsRequest" member="Filters"`) — the member's own
/// published bound, which the modelled `FilterMap` does not express, so it is checked in the
/// handler the way every other documented maximum of this service is.
pub const MAX_NAT_FILTER_VALUES: usize = 10;

impl AttachmentRecord {
    /// Write the NAT configuration an update asks for onto this attachment, at `now`.
    ///
    /// Each member the request left out leaves what is stored alone and the rules it carries
    /// replace the stored list ([`NatConfigurationRecord::updated`]). An attachment that has
    /// been created is [`ATTACHMENT_STATE_UPDATING`] until the transition the clock owes
    /// falls due a [`SETTLE_DELAY`] later — "changes are applied asynchronously, and the
    /// attachment is in the UPDATING state while they are applied" (`smithy_query
    /// query="doc" shape="UpdateAttachmentNatConfiguration"`) — exactly as a change to its
    /// edge locations leaves it ([`Self::set_edge_locations`]). One still waiting for the
    /// acceptance its core network policy asked for has nothing being applied: "if the
    /// attachment is pending acceptance, the NAT configuration is stored and is applied after
    /// the attachment is accepted" (same doc), so the configuration is stored and no
    /// transition is owed on the attachment until that acceptance starts it.
    pub fn set_nat_configuration(
        &mut self,
        support: Option<bool>,
        system_route_support: Option<bool>,
        rules: Option<Vec<RequestedNatRule>>,
        now: SystemTime,
        client_token: Option<String>,
    ) {
        self.nat = Some(NatConfigurationRecord::updated(
            self.nat.as_ref(),
            support,
            system_route_support,
            rules,
            now,
            client_token,
        ));
        if self.is_created() {
            self.changed_at = Some(now);
            self.available_at = Some(now + SETTLE_DELAY);
        }
    }

    /// The modelled `AttachmentNatConfiguration` of this attachment as of `now`, or `None`
    /// for one no update has configured NAT on (see [`Self::nat`]).
    pub fn to_nat_configuration(&self, now: SystemTime) -> Option<AttachmentNatConfiguration> {
        self.nat
            .as_ref()
            .map(|nat| nat.to_shape(&self.id, self.awaits_acceptance(), now))
    }
}

/// A stored NAT configuration of one attachment: what the last update asked for, when it
/// did, and the rules it left behind.
#[derive(Debug, Clone)]
pub struct NatConfigurationRecord {
    /// Whether the last update asked for NAT gateway support to be ENABLED.
    pub support_enabled: bool,
    /// Whether support was enabled BEFORE that update, which is what tells a change of
    /// support ([`NAT_SUPPORT_ENABLING`] / [`NAT_SUPPORT_DISABLING`]) from a configuration
    /// whose support the update left as it was.
    pub support_was_enabled: bool,
    /// `NatSystemRouteSupport`: whether the core network installs system routes for the NAT
    /// CIDR blocks of the rules.
    pub system_route_support: bool,
    /// The rules the attachment carries, in rule-number order, each remembering what the
    /// last update did to it ([`NatRuleRecord::change`]).
    pub rules: Vec<NatRuleRecord>,
    /// The instant the last update was taken.
    pub changed_at: SystemTime,
    /// The instant the transition that update owes becomes due: "changes are applied
    /// asynchronously, and the attachment is in the UPDATING state while they are applied"
    /// (`smithy_query query="doc" shape="UpdateAttachmentNatConfiguration"`).
    pub applied_at: SystemTime,
    /// The `ClientToken` of the update that left this configuration, kept so a retry of that
    /// request answers it again instead of applying a second change.
    pub client_token: Option<String>,
}

/// One stored NAT rule of an attachment.
#[derive(Debug, Clone)]
pub struct NatRuleRecord {
    /// `RuleNumber`: "rule numbers identify the rules of an attachment and don't set the
    /// order in which rules are evaluated" (`smithy_query query="doc" shape="NatRule"
    /// member="RuleNumber"`), so it is this rule's identity inside the attachment.
    pub rule_number: i32,
    /// `MatchSourceCidr`.
    pub match_source_cidr: String,
    /// `NatCidr`.
    pub nat_cidr: String,
    /// What the last update did to this rule, which is what its state reports until that
    /// change falls due.
    pub change: NatRuleChange,
}

/// What one update did to one rule of an attachment: the rules are REPLACED by the list the
/// update carries ("replace the NAT rules of the attachment", `smithy_query query="doc"
/// shape="UpdateAttachmentNatConfiguration"`), so each rule of the resulting configuration
/// was either added, changed, left alone, or removed and still being taken out of use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatRuleChange {
    /// A rule number the configuration did not hold before.
    Created,
    /// A rule number it held, under a different source or NAT block.
    Modified,
    /// A rule the update carried exactly as it was already stored.
    Unchanged,
    /// A rule the update's list leaves out: it is [`NAT_RULE_DELETING`] until the change
    /// falls due and is reported no more after that ([`NatConfigurationRecord::rules_at`]).
    Removed,
}

impl NatConfigurationRecord {
    /// The configuration this one becomes when an update asks for `support`,
    /// `system_route_support` and `rules` at `now`, under `client_token`.
    ///
    /// `held` is the configuration the attachment carries, or `None` for one no update has
    /// touched yet — which is a configuration with NAT gateway support off, no system routes
    /// and no rules, since nothing has asked for any. Each member the request leaves out
    /// leaves what is stored alone, the rule [`write_supplied`] states for every update of
    /// this service; the rules the request DOES carry replace the stored list in full.
    pub fn updated(
        held: Option<&Self>,
        support: Option<bool>,
        system_route_support: Option<bool>,
        rules: Option<Vec<RequestedNatRule>>,
        now: SystemTime,
        client_token: Option<String>,
    ) -> Self {
        let was_enabled = held.is_some_and(|held| held.support_enabled);
        // The rules the previous configuration leaves behind: a rule it was REMOVING is gone
        // once that removal has fallen due ([`Self::rules_at`] stops reporting it then), and
        // one whose removal is still in flight is still on its way out, so it stays in the
        // list as [`NatRuleChange::Removed`] until this update's own change falls due.
        let surviving: Vec<NatRuleRecord> = held.map_or_else(Vec::new, |held| {
            held.rules
                .iter()
                .filter(|rule| rule.change != NatRuleChange::Removed || !held.is_applied(now))
                .cloned()
                .collect()
        });
        Self {
            support_enabled: support.unwrap_or(was_enabled),
            support_was_enabled: was_enabled,
            system_route_support: system_route_support
                .unwrap_or_else(|| held.is_some_and(|held| held.system_route_support)),
            rules: rules.map_or_else(
                // A request that carries no rule list asks for the stored rules to stay, so
                // they keep the change they already carried: the update owes a transition
                // only for what it changed.
                || surviving.clone(),
                |requested| replaced_rules(&surviving, &requested),
            ),
            changed_at: now,
            applied_at: now + SETTLE_DELAY,
            client_token,
        }
    }

    /// The configuration an attachment is CREATED with, or `None` when the create asked for
    /// none of the three NAT members and the attachment therefore carries no configuration at
    /// all (see [`AttachmentRecord::nat`]).
    ///
    /// A create takes the same members an update does — `NatGatewaySupport`,
    /// `NatSystemRouteSupport` where its own shape carries one, and `NatGatewayRules`
    /// (`smithy_query query="operation"
    /// operation="CreateVpcAttachment,CreateConnectAttachment,CreateSiteToSiteVpnAttachment,CreateDirectConnectGatewayAttachment"`)
    /// — and what it asks for comes up WITH the attachment: support is being switched on or
    /// off over the same span the attachment is being created in, and every rule is one the
    /// create added.
    pub fn created(
        support: Option<bool>,
        system_route_support: Option<bool>,
        rules: Option<Vec<RequestedNatRule>>,
        now: SystemTime,
    ) -> Option<Self> {
        if support.is_none() && system_route_support.is_none() && rules.is_none() {
            return None;
        }
        Some(Self::updated(
            None,
            support,
            system_route_support,
            rules,
            now,
            // The create's own `ClientToken` belongs to the attachment it minted
            // ([`AttachmentRecord::client_token`]), which is where a retry of that create is
            // resolved; no update of the configuration has been made under one.
            None,
        ))
    }

    /// Whether this configuration is the one a request asking for `support`,
    /// `system_route_support` and `rules` would leave: the comparison a repeated
    /// `ClientToken` needs, which an absent member passes because it asks for nothing.
    pub fn is_request(
        &self,
        support: Option<bool>,
        system_route_support: Option<bool>,
        rules: Option<&[RequestedNatRule]>,
    ) -> bool {
        support.is_none_or(|asked| asked == self.support_enabled)
            && system_route_support.is_none_or(|asked| asked == self.system_route_support)
            && rules.is_none_or(|asked| {
                self.rules.len() == asked.len()
                    && self.rules.iter().zip(asked).all(|(held, asked)| {
                        held.rule_number == asked.rule_number
                            && held.match_source_cidr == asked.match_source_cidr
                            && held.nat_cidr == asked.nat_cidr
                    })
            })
    }

    /// Whether two NAT configurations ask for the same thing, where either may be absent: the
    /// comparison the idempotency check of a CREATE needs, since a create that asks for no
    /// NAT member stores no configuration at all.
    pub fn same_request(
        held: Option<&Self>,
        support: Option<bool>,
        system_route_support: Option<bool>,
        rules: Option<&[RequestedNatRule]>,
    ) -> bool {
        match held {
            Some(held) => held.is_request(support, system_route_support, rules),
            None => support.is_none() && system_route_support.is_none() && rules.is_none(),
        }
    }

    /// Whether the update that left this configuration has been applied as of `now`.
    pub fn is_applied(&self, now: SystemTime) -> bool {
        now >= self.applied_at
    }

    /// The state NAT gateway support on the attachment is in as of `now`.
    ///
    /// `awaits_acceptance` is whether the ATTACHMENT is still waiting for the acceptance its
    /// core network policy asked for: "if the attachment is pending acceptance, the NAT
    /// configuration is stored and is applied after the attachment is accepted"
    /// (`smithy_query query="doc" shape="UpdateAttachmentNatConfiguration"`), which is what
    /// [`NatGatewaySupportState`'s](`ops::types::NAT_GATEWAY_SUPPORT_STATE_VALUES`)
    /// PENDING_ATTACHMENT_ACCEPTANCE reports — nothing is being applied until then, whatever
    /// the clock says.
    ///
    /// Otherwise a change of support is [`NAT_SUPPORT_ENABLING`] or
    /// [`NAT_SUPPORT_DISABLING`] until the transition the clock owes falls due and
    /// [`NAT_SUPPORT_ENABLED`] or [`NAT_SUPPORT_DISABLED`] after it; an update that left
    /// support as it was has nothing to switch, so support reports the state it was already
    /// in.
    pub fn support_at(&self, awaits_acceptance: bool, now: SystemTime) -> &'static str {
        if awaits_acceptance {
            return STATE_PENDING_ATTACHMENT_ACCEPTANCE;
        }
        let settled = if self.support_enabled {
            NAT_SUPPORT_ENABLED
        } else {
            NAT_SUPPORT_DISABLED
        };
        if self.is_applied(now) || self.support_enabled == self.support_was_enabled {
            return settled;
        }
        if self.support_enabled {
            NAT_SUPPORT_ENABLING
        } else {
            NAT_SUPPORT_DISABLING
        }
    }

    /// The rules the attachment carries as of `now`, in rule-number order, each in the state
    /// the stored change and the clock put it in.
    ///
    /// A rule the last update REMOVED is still reported, [`NAT_RULE_DELETING`], until that
    /// change falls due, and is gone from the answer after it: the removal is owed by the
    /// clock, so a read materialises nothing and simply stops reporting what is no longer
    /// there.
    pub fn rules_at(&self, awaits_acceptance: bool, now: SystemTime) -> Vec<NatRule> {
        self.rules
            .iter()
            .filter(|rule| rule.change != NatRuleChange::Removed || !self.is_applied(now))
            .map(|rule| NatRule {
                rule_number: Some(rule.rule_number),
                match_source_cidr: Some(rule.match_source_cidr.clone()),
                nat_cidr: Some(rule.nat_cidr.clone()),
                state: Some(self.rule_state_at(rule, awaits_acceptance, now).to_string()),
            })
            .collect()
    }

    /// The state one rule is in as of `now`.
    ///
    /// The attachment's own wait for acceptance comes first, for the reason
    /// [`Self::support_at`] gives. Then, while the update is still being applied: a change of
    /// SUPPORT is what every rule is waiting on, so each is [`NAT_RULE_ACTIVATING`] or
    /// [`NAT_RULE_DEACTIVATING`]; otherwise each rule waits on its own change
    /// ([`NAT_RULE_CREATING`], [`NAT_RULE_MODIFYING`], [`NAT_RULE_DELETING`]), and one the
    /// update left alone is already settled. A settled rule is applied where support is on
    /// ([`NAT_RULE_ACTIVATED`]) and not applied where it is off ([`NAT_RULE_DEACTIVATED`]).
    fn rule_state_at(
        &self,
        rule: &NatRuleRecord,
        awaits_acceptance: bool,
        now: SystemTime,
    ) -> &'static str {
        if awaits_acceptance {
            return STATE_PENDING_ATTACHMENT_ACCEPTANCE;
        }
        let settled = if self.support_enabled {
            NAT_RULE_ACTIVATED
        } else {
            NAT_RULE_DEACTIVATED
        };
        if self.is_applied(now) {
            return settled;
        }
        if self.support_enabled != self.support_was_enabled {
            return if self.support_enabled {
                NAT_RULE_ACTIVATING
            } else {
                NAT_RULE_DEACTIVATING
            };
        }
        match rule.change {
            NatRuleChange::Created => NAT_RULE_CREATING,
            NatRuleChange::Modified => NAT_RULE_MODIFYING,
            NatRuleChange::Removed => NAT_RULE_DELETING,
            NatRuleChange::Unchanged => settled,
        }
    }

    /// The modelled `AttachmentNatConfiguration` of the attachment `attachment_id`, as of
    /// `now`: the one shape both the listing and the update answer this configuration
    /// through, so neither can report it differently.
    pub fn to_shape(
        &self,
        attachment_id: &str,
        awaits_acceptance: bool,
        now: SystemTime,
    ) -> AttachmentNatConfiguration {
        AttachmentNatConfiguration {
            attachment_id: Some(attachment_id.to_string()),
            nat_gateway_support: Some(self.support_at(awaits_acceptance, now).to_string()),
            nat_system_route_support: Some(self.system_route_support),
            nat_gateway_rules: Some(self.rules_at(awaits_acceptance, now)),
        }
    }
}

/// One rule an update asked for, as [`check_nat_rules`] read it: the members of the modelled
/// `NatRuleRequest` (`smithy_query shape=NatRuleRequest`) once each block has been read as
/// the prefix it names.
#[derive(Debug, Clone)]
pub struct RequestedNatRule {
    pub rule_number: i32,
    pub match_source_cidr: String,
    pub nat_cidr: String,
}

/// The rule list a configuration holds once `requested` REPLACES `stored`, in rule-number
/// order.
///
/// Each requested rule carries what the replacement did to it — a number the attachment did
/// not hold is [`NatRuleChange::Created`], one it held under other blocks is
/// [`NatRuleChange::Modified`], and one requested exactly as stored is
/// [`NatRuleChange::Unchanged`] — and every stored rule the request leaves out stays in the
/// list as [`NatRuleChange::Removed`] until the change falls due.
fn replaced_rules(
    stored: &[NatRuleRecord],
    requested: &[RequestedNatRule],
) -> Vec<NatRuleRecord> {
    let mut rules: Vec<NatRuleRecord> = requested
        .iter()
        .map(|rule| {
            let held = stored
                .iter()
                .find(|candidate| candidate.rule_number == rule.rule_number);
            let change = match held {
                None => NatRuleChange::Created,
                Some(held)
                    if held.match_source_cidr == rule.match_source_cidr
                        && held.nat_cidr == rule.nat_cidr =>
                {
                    NatRuleChange::Unchanged
                }
                Some(_) => NatRuleChange::Modified,
            };
            NatRuleRecord {
                rule_number: rule.rule_number,
                match_source_cidr: rule.match_source_cidr.clone(),
                nat_cidr: rule.nat_cidr.clone(),
                change,
            }
        })
        .collect();
    rules.extend(
        stored
            .iter()
            .filter(|held| {
                !requested
                    .iter()
                    .any(|rule| rule.rule_number == held.rule_number)
            })
            .map(|held| NatRuleRecord {
                change: NatRuleChange::Removed,
                ..held.clone()
            }),
    );
    rules.sort_by_key(|rule| rule.rule_number);
    rules
}

/// Read the `NatGatewayRules` an update carries, refusing the list that cannot be applied.
///
/// Every rule of the answer satisfies what the model documents for one (`smithy_query
/// query="doc" shape="NatRuleRequest"`):
///
/// * each rule number is unique for the attachment, since it IS a rule's identity there;
/// * `MatchSourceCidr` is an IPv4 block, named by its network address, that does not overlap
///   the multicast range [`MULTICAST_BLOCK`];
/// * `NatCidr` is an IPv4 block of the SAME prefix length — "the prefix length must be the
///   same as the prefix length of `MatchSourceCidr`" — inside one of
///   [`TRANSLATABLE_BLOCKS`];
/// * no two NAT blocks of the attachment overlap each other.
///
/// Anything else is the modelled `ValidationException` (HTTP 400) naming `member`, carrying
/// [`VALIDATION_REASON_OTHER`]: the member satisfies every modelled constraint, it is the
/// rule it describes that cannot be applied.
pub fn check_nat_rules(
    member: &str,
    requested: &[NatRuleRequest],
) -> Result<Vec<RequestedNatRule>, ValidationException> {
    let reject = |message: String| field_rejection(member, VALIDATION_REASON_OTHER, message);
    // The two catalogues the rules are judged against, read once from the constants above.
    // Each is a literal block, so neither reading can fail; a reading that somehow did would
    // leave the rule it serves refusing rather than admitting, since a NAT block has to sit
    // inside one of the translatable blocks to be accepted.
    let multicast = ipv4_block(MULTICAST_BLOCK);
    let translatable: Vec<Ipv4Net> = TRANSLATABLE_BLOCKS
        .iter()
        .copied()
        .filter_map(ipv4_block)
        .collect();

    let mut rules: Vec<RequestedNatRule> = Vec::with_capacity(requested.len());
    let mut numbers: BTreeSet<i32> = BTreeSet::new();
    let mut nat_blocks: Vec<Ipv4Net> = Vec::with_capacity(requested.len());
    for rule in requested {
        if !numbers.insert(rule.rule_number) {
            return Err(reject(format!(
                "rule number {} is named by more than one rule, and a rule number identifies one rule of the attachment",
                rule.rule_number
            )));
        }
        let source = ipv4_block(&rule.match_source_cidr).ok_or_else(|| {
            reject(format!(
                "rule {}: {} must be an IPv4 CIDR block named by its network address",
                rule.rule_number, rule.match_source_cidr
            ))
        })?;
        if multicast.is_some_and(|multicast| overlaps(&source, &multicast)) {
            return Err(reject(format!(
                "rule {}: {} overlaps the multicast range {MULTICAST_BLOCK}",
                rule.rule_number, rule.match_source_cidr
            )));
        }
        let nat = ipv4_block(&rule.nat_cidr).ok_or_else(|| {
            reject(format!(
                "rule {}: {} must be an IPv4 CIDR block named by its network address",
                rule.rule_number, rule.nat_cidr
            ))
        })?;
        if nat.prefix_len() != source.prefix_len() {
            return Err(reject(format!(
                "rule {}: {} must carry the prefix length of {}, which is /{}",
                rule.rule_number,
                rule.nat_cidr,
                rule.match_source_cidr,
                source.prefix_len()
            )));
        }
        if !translatable
            .iter()
            .any(|allowed| allowed.contains(&nat.network()))
        {
            return Err(reject(format!(
                "rule {}: {} must sit inside one of the private or shared ranges {}",
                rule.rule_number,
                rule.nat_cidr,
                TRANSLATABLE_BLOCKS.join(", ")
            )));
        }
        if let Some(clash) = nat_blocks.iter().find(|held| overlaps(held, &nat)) {
            return Err(reject(format!(
                "rule {}: {} overlaps {clash}, and the NAT CIDR blocks of an attachment do not overlap each other",
                rule.rule_number, rule.nat_cidr
            )));
        }
        nat_blocks.push(nat);
        rules.push(RequestedNatRule {
            rule_number: rule.rule_number,
            match_source_cidr: rule.match_source_cidr.clone(),
            nat_cidr: rule.nat_cidr.clone(),
        });
    }
    Ok(rules)
}

/// The IPv4 block `text` names, or `None` when it is no IPv4 CIDR block or does not name one
/// by its NETWORK address — `10.0.0.1/24` names a host inside a block rather than the block,
/// so it names no block here.
fn ipv4_block(text: &str) -> Option<Ipv4Net> {
    let block: Ipv4Net = text.parse().ok()?;
    (block == block.trunc()).then_some(block)
}

/// Whether two blocks have any address in common: one holds the other's network address, or
/// the other way round.
fn overlaps(left: &Ipv4Net, right: &Ipv4Net) -> bool {
    left.contains(&right.network()) || right.contains(&left.network())
}
