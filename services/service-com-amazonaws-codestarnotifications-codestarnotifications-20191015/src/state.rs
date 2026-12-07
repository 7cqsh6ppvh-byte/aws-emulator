// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-codestarnotifications-codestarnotifications-20191015 service.
//!
//! This is the notification-rule store every handler in `src/ops/` reads and writes:
//! the rules themselves, the account-wide name index that makes rule names unique within
//! the account, the account-wide target registry, the idempotency-token
//! ledger, and the small set of helpers (ARNs, ids, page tokens, request fingerprints)
//! the handlers share so no two operations keep their own copy of a resource.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::SystemTime;

/// Per-service state for com-amazonaws-codestarnotifications-codestarnotifications-20191015. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsCodestarnotificationsCodestarnotifications20191015State {
    /// The primary store, keyed by the rule's ARN.
    pub rules: HashMap<String, NotificationRule>,
    /// `Name` -> rule ARN, keyed by the NAME alone: a notification rule name identifies
    /// the rule within the ACCOUNT, so a name one region's rule holds is taken for every
    /// regional endpoint of that account. The index behind
    /// `ResourceAlreadyExistsException`; reach it through [`Self::rule_arn_named`],
    /// [`Self::claim_rule_name`] and [`Self::release_rule_name`].
    rule_names: HashMap<String, String>,
    /// `(region, operation, ClientRequestToken)` -> the request it first served, so a
    /// replay of the same token on the same operation in the same region with the same
    /// parameters answers with the original resource. Reach it through
    /// [`Self::idempotent_request`] / [`Self::remember_idempotent_request`], which build
    /// the key.
    pub idempotency: HashMap<String, IdempotentRequest>,
    /// The order tokens entered `idempotency`, so the ledger can be held to
    /// [`MAX_IDEMPOTENCY_TOKENS`] by forgetting the oldest.
    idempotency_order: VecDeque<String>,
    /// The account-wide target registry, keyed by `TargetAddress`. A target exists for
    /// the account (with its own status), independently of how many rules use it.
    pub targets: HashMap<String, TargetRegistryEntry>,
    /// Creation counter: the stable ordering `ListNotificationRules` pages over.
    pub next_sequence: u64,
}

/// A persisted notification rule.
#[derive(Debug, Clone)]
pub struct NotificationRule {
    pub id: String,
    pub arn: String,
    /// The region this rule lives in — the one its request was signed for, and the one
    /// its ARN carries. A regional endpoint serves only its own region's rules.
    pub region: String,
    pub name: String,
    pub resource: String,
    pub detail_type: String,
    pub status: String,
    pub event_type_ids: Vec<String>,
    pub targets: Vec<RuleTarget>,
    pub tags: BTreeMap<String, String>,
    pub created_by: String,
    pub created_timestamp: ::aws_smithy_types::DateTime,
    pub last_modified_timestamp: ::aws_smithy_types::DateTime,
    /// Position in the account-wide creation order; the key page tokens encode.
    pub sequence: u64,
}

/// A target subscribed to one rule. The target's STATUS is not stored here: it belongs
/// to the account-wide [`TargetRegistryEntry`], so a rule and `ListTargets` cannot
/// report two different statuses for one address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleTarget {
    pub target_address: String,
    pub target_type: String,
}

/// One target of the account, and the subscriptions rules hold on it. An entry exists
/// exactly while at least one rule subscribes to the address, which is what bounds the
/// registry at [`MAX_RULES_TOTAL`] x [`MAX_TARGETS_PER_RULE`] however many subscribe /
/// delete cycles a caller drives.
///
/// The `TargetType` an address is subscribed with is NOT a second, account-wide copy of
/// [`RuleTarget::target_type`]: the registry groups the subscribed rules BY the type each
/// of them subscribed the address with, so a rule subscribing one address with another
/// type adds a subscription instead of restating another rule's. That is what keeps the
/// two readers of a type in agreement — a listing can report no type no rule subscribes,
/// and dropping one rule's subscription cannot change what another rule's reports.
#[derive(Debug, Clone)]
pub struct TargetRegistryEntry {
    /// The target's `TargetStatus`. A subscription this service creates is reported
    /// [`TARGET_STATUS_ACTIVE`] from the moment it exists — see that constant. It is held
    /// per ADDRESS, so a rule and `ListTargets` cannot report two different statuses for
    /// one address.
    pub status: String,
    /// `TargetType` -> the rules that subscribe this address with that type. Ordered by
    /// type so the registry reports one address's types the same way however the
    /// subscriptions arrived.
    pub subscriptions: BTreeMap<String, TargetSubscription>,
}

/// The rules that subscribe ONE address with ONE `TargetType` — the unit a target listing
/// reports, since a `TargetSummary` carries exactly one type for the address it names.
#[derive(Debug, Clone)]
pub struct TargetSubscription {
    /// Position in the account-wide registration order; the key a target listing orders
    /// and pages over, taken the first time this address is subscribed with this type and
    /// kept for as long as the subscription lives.
    pub sequence: u64,
    pub rules: HashSet<String>,
}

/// One target of a region as a listing reports it: the address, the `TargetType` a rule of
/// the region subscribes it with, and the address's account-wide status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegisteredTarget<'a> {
    pub address: &'a str,
    pub target_type: &'a str,
    pub status: &'a str,
    /// The subscription's position in the account-wide registration order.
    pub sequence: u64,
}

/// What a `ClientRequestToken` already bought: the resource it produced and a
/// fingerprint of the parameters it produced it from.
#[derive(Debug, Clone)]
pub struct IdempotentRequest {
    pub arn: String,
    pub fingerprint: String,
    /// The SUBSCRIPTION the recorded call wrote on `arn`, when what that call wrote was
    /// a subscription rather than the resource itself.
    ///
    /// It names the (`TargetAddress`, `TargetType`) pair, because that pair — not the
    /// address alone — is the subscription this store holds (see
    /// [`TargetSubscription`]): a rule restating the address with another type drops the
    /// recorded pair just as surely as detaching the address does.
    ///
    /// A record may only answer a replay while the write it reports is still in the
    /// store, so naming the subscription is what lets the store forget the record the
    /// moment that subscription is dropped — see
    /// [`ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::unregister_target`]
    /// and
    /// [`ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::register_target`].
    /// `None` for a record whose write is the resource `arn` itself, which
    /// [`ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::remove_rule`]
    /// forgets instead.
    pub subscribed_target: Option<RuleTarget>,
}

/// The most notification rules this account holds in ONE region. The model declares
/// `LimitExceededException` ("Limits apply to accounts, notification rules,
/// notifications, resources, and targets") but states no number, so the figure is
/// CHOSEN: it exists to bound caller-driven growth of the store, not to reproduce an
/// AWS quota.
pub const MAX_RULES_PER_REGION: usize = 1_000;

/// The most notification rules the store holds across EVERY region at once.
///
/// [`MAX_RULES_PER_REGION`] is counted per REGION, and the region a rule lands in is
/// the one the request was SIGNED for — a value the caller chooses and this service
/// does not validate against a fixed list of regions, because a regional endpoint for
/// any region must keep working. On its own that figure therefore bounds nothing: a
/// client that varies its credential scope's region opens a fresh per-region budget
/// each time. This second figure is keyed on NOTHING the request controls, so it is the
/// one that actually bounds the store (and, with it, the target registry and the name
/// index); it is CHOSEN for the same reason as the per-region figure, at a multiple of
/// it so an ordinary multi-region caller never meets it first.
pub const MAX_RULES_TOTAL: usize = 4 * MAX_RULES_PER_REGION;

/// How this service states that the account already holds as many notification rules as
/// one region keeps ([`MAX_RULES_PER_REGION`]): ONE text for the class, beside the bound
/// it states, so every path refusing that bound words it the same way. It interpolates
/// the bound and the region the request was signed for, and nothing else of the request.
pub fn over_region_rule_limit(region: &str) -> String {
    format!(
        "This account already holds the maximum of {MAX_RULES_PER_REGION} notification \
         rules in {region}"
    )
}

/// How this service states that the store already holds as many notification rules as it
/// keeps across every region at once ([`MAX_RULES_TOTAL`]): ONE text for the class, beside
/// the bound it states. It interpolates the bound itself and nothing of the request.
pub fn over_total_rule_limit() -> String {
    format!("This account already holds the maximum of {MAX_RULES_TOTAL} notification rules")
}

/// The most idempotency tokens the ledger remembers at once. Also CHOSEN, for the same
/// reason: a caller must not be able to grow the ledger without limit.
pub const MAX_IDEMPOTENCY_TOKENS: usize = 10_000;

/// The status a subscription this service creates reports.
///
/// A subscription created through `CreateNotificationRule` / `Subscribe` is already
/// usable when the call returns — the recorded AWS responses report `ACTIVE` on the
/// describe that immediately follows the create — so there is no transition for the
/// clock to owe and the status is terminal from the first read. The other
/// `TargetStatus` values (`PENDING`, `UNREACHABLE`, `INACTIVE`, `DEACTIVATED`) describe
/// a destination whose own confirmation state this emulator does not model, so nothing
/// here invents them.
pub const TARGET_STATUS_ACTIVE: &str = "ACTIVE";

/// `NotificationRuleStatus`'s documented default: "The status of the notification
/// rule. The default value is ENABLED."
pub const DEFAULT_RULE_STATUS: &str = "ENABLED";

impl ComAmazonawsCodestarnotificationsCodestarnotifications20191015State {
    /// Hand out the next position in the account-wide creation order.
    pub fn take_sequence(&mut self) -> u64 {
        let seq = self.next_sequence;
        self.next_sequence += 1;
        seq
    }

    /// Subscribe `rule_arn` to `target`, creating the account-wide registry entry the
    /// first time this address is seen and the subscription the first time this address is
    /// subscribed with this type.
    ///
    /// A rule holds at most ONE subscription per address (see [`rule_targets_from`]), so a
    /// rule restating an address with another type MOVES between that address's
    /// subscriptions rather than holding two of them; the subscription it leaves behind
    /// lives on exactly as long as another rule still holds it.
    ///
    /// A move DROPS this rule's subscription to the type it moved away from, so it forgets
    /// the idempotency records whose write that subscription was, exactly as
    /// [`Self::unregister_target`] does for an address that leaves the rule altogether: a
    /// replay of one of those tokens then subscribes the address with its own type again
    /// instead of reporting an association the rule no longer carries.
    pub fn register_target(&mut self, rule_arn: &str, target: &RuleTarget) {
        // A subscription the registry already holds keeps the position it entered the
        // registration order at, so a second rule subscribing to it does not move it in a
        // listing; a newly subscribed (address, type) pair takes the next position.
        let held = self
            .targets
            .get(&target.target_address)
            .and_then(|entry| entry.subscriptions.get(&target.target_type))
            .map(|existing| existing.sequence);
        let sequence = match held {
            Some(sequence) => sequence,
            None => self.take_sequence(),
        };
        let entry = self
            .targets
            .entry(target.target_address.clone())
            .or_insert_with(|| TargetRegistryEntry {
                status: TARGET_STATUS_ACTIVE.to_string(),
                subscriptions: BTreeMap::new(),
            });
        let mut moved_away: Vec<String> = Vec::new();
        for (target_type, subscription) in entry.subscriptions.iter_mut() {
            if target_type != &target.target_type && subscription.rules.remove(rule_arn) {
                moved_away.push(target_type.clone());
            }
        }
        entry
            .subscriptions
            .retain(|_, subscription| !subscription.rules.is_empty());
        entry
            .subscriptions
            .entry(target.target_type.clone())
            .or_insert_with(|| TargetSubscription {
                sequence,
                rules: HashSet::new(),
            })
            .rules
            .insert(rule_arn.to_string());
        for target_type in moved_away {
            self.forget_idempotent_subscription(
                rule_arn,
                &RuleTarget {
                    target_address: target.target_address.clone(),
                    target_type,
                },
            );
        }
    }

    /// Drop `rule_arn`'s subscription to `address`, with everything that existed only
    /// for that subscription: the registry entry when no rule subscribes to the address
    /// any more, and the idempotency records whose write was this subscription.
    ///
    /// Forgetting those records is what keeps a replayed token honest: a token whose
    /// write is no longer in the store has no memory left, so its replay performs the
    /// write again instead of reporting a success nothing holds. It is the
    /// per-subscription counterpart of the whole-resource
    /// [`Self::forget_idempotent_requests_for`] that [`Self::remove_rule`] applies, and
    /// it lives here because every path that drops a subscription — `Unsubscribe`,
    /// `DeleteTarget`, a `Targets` replacement by `UpdateNotificationRule`, the removal
    /// of the rule itself — drops it through this one function.
    ///
    /// Dropping the empty entry is what keeps the registry bounded: without it, a
    /// caller could grow `targets` without limit by subscribing new addresses and
    /// deleting the rules again. `DeleteTarget` removes a target that rules DO still
    /// subscribe to (with `ForceUnsubscribeAll`), one subscription at a time, so the
    /// entry leaves with the last of them.
    pub fn unregister_target(&mut self, rule_arn: &str, address: &str) {
        if let Some(entry) = self.targets.get_mut(address) {
            for subscription in entry.subscriptions.values_mut() {
                subscription.rules.remove(rule_arn);
            }
            entry
                .subscriptions
                .retain(|_, subscription| !subscription.rules.is_empty());
            if entry.subscriptions.is_empty() {
                self.targets.remove(address);
            }
        }
        self.forget_idempotent_subscriptions(rule_arn, address);
    }

    /// The ARNs of the rules of the ACCOUNT that subscribe to `address`, in a stable
    /// order, whatever region each of them lives in.
    ///
    /// A target is an account-wide resource — the registry is keyed by address alone, and
    /// an address's associations are held "with every notification rule in your Amazon Web
    /// Services account" — so the subscribers of one address are exactly the rules the
    /// registry entry names, with no region among them to narrow by.
    pub fn rules_subscribed_to(&self, address: &str) -> Vec<String> {
        let Some(entry) = self.targets.get(address) else {
            return Vec::new();
        };
        let mut arns: Vec<String> = entry
            .subscriptions
            .values()
            .flat_map(|subscription| subscription.rules.iter())
            .filter(|arn| self.rules.contains_key(arn.as_str()))
            .cloned()
            .collect();
        arns.sort();
        arns.dedup();
        arns
    }

    /// The rule `arn` names, if this REGION holds it. A rule is addressed through a
    /// regional endpoint, so an ARN from another region is not found here.
    pub fn rule_in_region(&self, region: &str, arn: &str) -> Option<&NotificationRule> {
        self.rules.get(arn).filter(|rule| rule.region == region)
    }

    /// The same lookup for a handler that MUTATES the rule it found, so a write path
    /// resolves the ARN and the region once rather than looking the rule up twice.
    pub fn rule_in_region_mut(
        &mut self,
        region: &str,
        arn: &str,
    ) -> Option<&mut NotificationRule> {
        self.rules.get_mut(arn).filter(|rule| rule.region == region)
    }

    /// The rule `arn` names wherever the account holds it, for the one write that is NOT
    /// scoped to a region: dropping an address's associations with every notification rule
    /// of the account (`DeleteTarget`'s `ForceUnsubscribeAll`).
    pub fn rule_mut(&mut self, arn: &str) -> Option<&mut NotificationRule> {
        self.rules.get_mut(arn)
    }

    /// How many rules this region already holds, for [`MAX_RULES_PER_REGION`].
    pub fn rule_count_in_region(&self, region: &str) -> usize {
        self.rules
            .values()
            .filter(|rule| rule.region == region)
            .count()
    }

    /// How many rules the store holds in TOTAL, for [`MAX_RULES_TOTAL`] — the bound
    /// that does not depend on a request-controlled key.
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// The ARN of the rule that holds `name`, if the account holds one. The name index is
    /// account-wide, so this answers the same whichever region the asking request was
    /// signed for.
    pub fn rule_arn_named(&self, name: &str) -> Option<&str> {
        self.rule_names.get(name).map(String::as_str)
    }

    /// Record that the rule at `arn` now holds `name` in the account.
    pub fn claim_rule_name(&mut self, name: &str, arn: &str) {
        self.rule_names.insert(name.to_string(), arn.to_string());
    }

    /// Give `name` back to the account, so the next request may take it.
    pub fn release_rule_name(&mut self, name: &str) {
        self.rule_names.remove(name);
    }

    /// Remove the rule `arn` names from this region, with everything that only existed
    /// for it: its name index entry, its target subscriptions and the idempotency
    /// records that served it. `None` when this region does not hold it.
    pub fn remove_rule(&mut self, region: &str, arn: &str) -> Option<NotificationRule> {
        self.rule_in_region(region, arn)?;
        let removed = self.rules.remove(arn)?;
        self.release_rule_name(&removed.name);
        for target in &removed.targets {
            let address = target.target_address.clone();
            self.unregister_target(&removed.arn, &address);
        }
        self.forget_idempotent_requests_for(&removed.arn);
        Some(removed)
    }

    /// What this `(region, operation, token)` triple already served, if the ledger still
    /// holds it.
    pub fn idempotent_request(
        &self,
        region: &str,
        operation: &str,
        token: &str,
    ) -> Option<&IdempotentRequest> {
        self.idempotency
            .get(&idempotency_key(region, operation, token))
    }

    /// Record what this `(region, operation, token)` triple served, forgetting the oldest
    /// entries once the ledger is at [`MAX_IDEMPOTENCY_TOKENS`].
    ///
    /// A forgotten token simply has no memory left: a replayed create then meets the
    /// name-uniqueness check, and a replayed subscribe upserts the same target again.
    pub fn remember_idempotent_request(
        &mut self,
        region: &str,
        operation: &str,
        token: &str,
        record: IdempotentRequest,
    ) {
        let key = idempotency_key(region, operation, token);
        if self.idempotency.insert(key.clone(), record).is_none() {
            self.idempotency_order.push_back(key);
        }
        while self.idempotency_order.len() > MAX_IDEMPOTENCY_TOKENS {
            if let Some(oldest) = self.idempotency_order.pop_front() {
                self.idempotency.remove(&oldest);
            }
        }
    }

    /// Forget every token that served `arn`: once the rule is gone, no token may report
    /// it as if it were still there.
    pub fn forget_idempotent_requests_for(&mut self, arn: &str) {
        let ledger = &mut self.idempotency;
        let order = &mut self.idempotency_order;
        ledger.retain(|_, record| record.arn != arn);
        order.retain(|key| ledger.contains_key(key));
    }

    /// Forget every token whose write was a subscription of `address` to `rule_arn`,
    /// whatever `TargetType` it subscribed the address with: once that subscription is
    /// gone, no token may report it as if it were still there. The caller is a path that
    /// detaches the ADDRESS, so every type it was subscribed with goes with it.
    ///
    /// Narrower than [`Self::forget_idempotent_requests_for`] on purpose: the rule the
    /// subscription hung off is still in the store, so the records whose write is the
    /// rule itself keep their memory and a replayed create still reports it.
    pub fn forget_idempotent_subscriptions(&mut self, rule_arn: &str, address: &str) {
        self.forget_idempotent_subscriptions_of(rule_arn, address, None);
    }

    /// Forget every token whose write was EXACTLY this subscription — the (address, type)
    /// pair `rule_arn` no longer holds — leaving a record that wrote the same address
    /// under a type the rule DOES still hold its memory.
    ///
    /// The counterpart of [`Self::forget_idempotent_subscriptions`] for the one way a
    /// subscription is dropped while its address stays on the rule: the move
    /// [`Self::register_target`] makes when the rule restates the address with another
    /// type.
    pub fn forget_idempotent_subscription(&mut self, rule_arn: &str, target: &RuleTarget) {
        self.forget_idempotent_subscriptions_of(
            rule_arn,
            &target.target_address,
            Some(&target.target_type),
        );
    }

    /// The one implementation behind both: forget the records of `rule_arn` whose write
    /// was a subscription of `address`, narrowed to ONE `TargetType` when `dropped_type`
    /// names it and spanning every type the address was subscribed with when it does not.
    fn forget_idempotent_subscriptions_of(
        &mut self,
        rule_arn: &str,
        address: &str,
        dropped_type: Option<&str>,
    ) {
        let ledger = &mut self.idempotency;
        let order = &mut self.idempotency_order;
        ledger.retain(|_, record| {
            let Some(subscribed) = record.subscribed_target.as_ref() else {
                return true;
            };
            if record.arn != rule_arn || subscribed.target_address != address {
                return true;
            }
            dropped_type.is_some_and(|dropped| dropped != subscribed.target_type)
        });
        order.retain(|key| ledger.contains_key(key));
    }

    /// The account-wide status of `address`: the registry's own value, and
    /// [`TARGET_STATUS_ACTIVE`] for an address the registry somehow does not hold (a
    /// rule always registers its targets, so this is the status every subscription this
    /// service creates carries rather than an invented one).
    pub fn target_status(&self, address: &str) -> String {
        self.targets
            .get(address)
            .map_or_else(|| TARGET_STATUS_ACTIVE.to_string(), |e| e.status.clone())
    }

    /// Every rule THIS REGION holds, in the stable creation order page tokens resume
    /// in. A listing is served by a regional endpoint, so it names only that region's
    /// rules.
    pub fn rules_in_region_order(&self, region: &str) -> Vec<&NotificationRule> {
        let mut ordered: Vec<&NotificationRule> = self
            .rules
            .values()
            .filter(|rule| rule.region == region)
            .collect();
        ordered.sort_by_key(|rule| rule.sequence);
        ordered
    }

    /// Every target subscription a rule of THIS REGION holds — the address, the
    /// `TargetType` that rule subscribed it with and the address's account-wide status —
    /// in the stable registration order page tokens resume in.
    ///
    /// One per subscribed (address, type) pair, because that pair is what a
    /// `TargetSummary` reports: an address several rules of the region subscribe with the
    /// same type is ONE target of the listing, and one they subscribe with different types
    /// is one target per type, each reported with the type a rule of this region actually
    /// holds it under.
    ///
    /// A target listing is served by a regional endpoint, like every other listing this
    /// service answers, so a subscription only rules of another region hold is not among
    /// them.
    pub fn targets_in_region_order(&self, region: &str) -> Vec<RegisteredTarget<'_>> {
        let mut ordered: Vec<RegisteredTarget<'_>> = self
            .targets
            .iter()
            .flat_map(|(address, entry)| {
                entry
                    .subscriptions
                    .iter()
                    .map(move |(target_type, subscription)| {
                        (address, entry, target_type, subscription)
                    })
            })
            .filter(|(_, _, _, subscription)| {
                subscription.rules.iter().any(|arn| {
                    self.rules
                        .get(arn)
                        .is_some_and(|rule| rule.region == region)
                })
            })
            .map(|(address, entry, target_type, subscription)| RegisteredTarget {
                address: address.as_str(),
                target_type: target_type.as_str(),
                status: entry.status.as_str(),
                sequence: subscription.sequence,
            })
            .collect();
        ordered.sort_by_key(|target| target.sequence);
        ordered
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsCodestarnotificationsCodestarnotifications20191015State>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsCodestarnotificationsCodestarnotifications20191015State>)
}

/// The region a request was signed for, defaulting to `us-east-1` for a request that
/// carries no SigV4 credential scope (an unsigned call still has to get an ARN).
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .filter(|region| !region.is_empty())
        .unwrap_or_else(|| "us-east-1".to_string())
}

/// The principal a rule records as its `CreatedBy`: an IAM principal ARN built from the
/// access key id the request was signed with, so the value identifies the caller rather
/// than being a constant.
pub fn caller_principal_arn(parts: &::http::request::Parts) -> String {
    let akid = ::engine::extract_akid(&parts.headers);
    // IAM is a global service, so its ARNs carry an empty region segment.
    ::engine::emulator_arn("iam", "", &format!("user/{akid}"))
}

/// The ARN of a notification rule: `arn:aws:codestar-notifications:<region>:<account>:notificationrule/<id>`,
/// the form `NotificationRuleArn`'s pattern requires.
pub fn notification_rule_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        "codestar-notifications",
        region,
        &format!("notificationrule/{id}"),
    )
}

/// The rule a notification-rule ARN names, as the ARN names it: the resource segment
/// after `notificationrule/`, which is the `NotificationRuleId` the rule was minted
/// with ([`notification_rule_arn`] is what writes that segment).
///
/// A value carrying no such segment has no id inside it, so it names the rule by itself:
/// every handler answers a value outside the rule-ARN form before it looks a rule up (see
/// [`is_notification_rule_arn`]), so nothing is parsed out of a value that did not.
pub fn rule_id_of_arn(arn: &str) -> &str {
    arn.split_once("notificationrule/")
        .map_or(arn, |(_, id)| id)
}

/// Whether `arn` names a notification rule of THIS service — the form
/// `NotificationRuleArn` describes
/// (`^arn:aws[^:\s]*:codestar-notifications:[^:\s]+:\d{12}:notificationrule\/(.*\S)?$`):
/// the `arn` prefix, an `aws` partition, this service's namespace, a non-empty region, a
/// twelve-digit account, and a resource opening on `notificationrule/`.
///
/// This is the form the resource-based authorization check every operation that names a
/// rule by ARN applies FIRST: a value outside it identifies no rule of this service, so
/// no policy can grant the caller access to it. The six fields are compared one by one
/// rather than matched with an expression engine — the shape is a fixed field list, not a
/// language.
pub fn is_notification_rule_arn(arn: &str) -> bool {
    // The resource segment may itself contain colons, so only the five fields before it
    // are split off; each of those therefore holds no colon by construction.
    let mut segments = arn.splitn(6, ':');
    let (
        Some("arn"),
        Some(partition),
        Some("codestar-notifications"),
        Some(region),
        Some(account),
        Some(resource),
    ) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    )
    else {
        return false;
    };
    let unbroken = |field: &str| !field.is_empty() && !field.contains(char::is_whitespace);
    if !partition
        .strip_prefix("aws")
        .is_some_and(|rest| !rest.contains(char::is_whitespace))
    {
        return false;
    }
    if !unbroken(region) {
        return false;
    }
    if account.len() != 12 || !account.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Some(id) = resource.strip_prefix("notificationrule/") else {
        return false;
    };
    // `(.*\S)?`: the id is either empty or ends on a non-whitespace character, and `.`
    // spans no line break.
    id.is_empty() || (!id.contains('\n') && id.ends_with(|c: char| !c.is_whitespace()))
}

/// How this service states that the caller is not authorized for the resource a request
/// named: fixed text either side of the ARN exactly as submitted.
///
/// The only variable part is the submitted value, which is what makes the message
/// actionable — a caller reading it learns which resource it named — and the one thing
/// this service knows about a value that identifies no resource of its own.
pub fn not_authorized_for(arn: &str) -> String {
    format!(
        "You don't have sufficient permissions to perform operations on the following \
         resource: {arn}. For more information, see the notifications feature \
         documentation in the user guide for the Developer Tools console."
    )
}

/// How the TAGGING paths state that no resource matches the ARN a request named: the
/// whole submitted ARN, which is how those operations address the resource.
pub fn no_resource_with_arn(arn: &str) -> String {
    format!(
        "The following resource ARN was not found: {arn}. Make sure that the resource ARN \
         is correct and then try again."
    )
}

/// The ARN service namespaces of the resources a notification rule can be created for.
///
/// The service — not the model — restricts the type: `NotificationRuleResource`'s pattern
/// (`smithy_query(query="shape",shape="NotificationRuleResource")`) accepts ANY service's
/// ARN, while the member documents "Supported resources include pipelines in
/// CodePipeline, repositories in CodeCommit, and build projects in CodeBuild" and the
/// refusal below names the four services. These are those four, as an ARN spells them.
pub const SUPPORTED_RESOURCE_SERVICES: &[&str] =
    &["codebuild", "codecommit", "codedeploy", "codepipeline"];

/// The text this service refuses a `Resource` of an unsupported type with: ONE constant
/// for the class, interpolating nothing — it states which resource types are valid and
/// nothing of the request.
pub const UNSUPPORTED_RESOURCE_TYPE: &str =
    "The resource ARN is not valid. The ARN must be a supported AWS CodeStar \
     Notifications resource type. Valid resource types include AWS CodeBuild, AWS \
     CodeCommit, AWS CodeDeploy and AWS CodePipeline resources.";

/// Whether `resource` names a resource of a type this service supports: its ARN's service
/// segment is one of [`SUPPORTED_RESOURCE_SERVICES`].
pub fn resource_type_is_supported(resource: &str) -> bool {
    resource
        .split(':')
        .nth(2)
        .is_some_and(|service| SUPPORTED_RESOURCE_SERVICES.contains(&service))
}

/// Refuse an `EventTypeIds` list holding an id the service does not publish, returning
/// the reason each handler words in its own modelled error.
///
/// Every entry resolves through [`EVENT_TYPE_CATALOG`] — the same catalog
/// `ListEventTypes` reports — so a rule can only ever be wired to an event that exists.
///
/// The text is the service's own for the class: fixed either side of ONE slot, the first
/// id of the submitted list that did not resolve. The wording spans both paths that carry
/// the member ("created or modified"), which is why it is stated once here.
pub fn event_type_ids_violation(event_type_ids: &[String]) -> Option<String> {
    let unresolvable = event_type_ids.iter().find(|id| {
        !EVENT_TYPE_CATALOG
            .iter()
            .any(|entry| entry.event_type_id == id.as_str())
    })?;
    Some(format!(
        "The notification rule cannot be created or modified because the following \
         notification event type ID is not valid: {unresolvable}. For more information, \
         see the AWS CodeStar Notifications API Reference."
    ))
}

/// The target types a notification rule can subscribe an address with.
///
/// The service — not the model — restricts the type: `TargetType`'s pattern
/// (`smithy_query(query="shape",shape="Target")`) accepts any run of letters, while the
/// member's documentation enumerates the values it can carry — "Amazon Q Developer in chat
/// applications topics are specified as `SNS`", clients as `AWSChatbotSlack`, clients for
/// Microsoft Teams as `AWSChatbotMicrosoftTeams` — and `TargetSummary$TargetType` names
/// the same three. These are those three, spelled as the documentation spells them; the
/// comparison is exact, because a spelling the service does not publish is not one of
/// them.
pub const SUPPORTED_TARGET_TYPES: &[&str] =
    &["SNS", "AWSChatbotSlack", "AWSChatbotMicrosoftTeams"];

/// Whether `target_type` is one of [`SUPPORTED_TARGET_TYPES`] — the one test every path
/// that takes a target type from a caller applies to it.
pub fn target_type_is_supported(target_type: &str) -> bool {
    SUPPORTED_TARGET_TYPES.contains(&target_type)
}

/// The text this service refuses a `TargetType` outside the documented set with: fixed
/// either side of ONE slot, the submitted type that is not published, and then the types
/// that are.
///
/// Stated once for the class, so every path that takes a target type words the refusal the
/// same way — the wording spans the create, update and subscribe paths ("created or
/// modified"), like the event-type text above. The submitted type is the whole of what a
/// caller acts on; a target's `TargetAddress` is `@sensitive`, so no address enters the
/// text (see [`incomplete_target`]).
pub fn unsupported_target_type(target_type: &str) -> String {
    format!(
        "The notification rule cannot be created or modified because the following target \
         type is not valid: {target_type}. Valid target types are {}. For more \
         information, see the AWS CodeStar Notifications API Reference.",
        SUPPORTED_TARGET_TYPES.join(", ")
    )
}

/// Refuse a submitted target list holding a `TargetType` the service does not publish,
/// returning the reason each handler words in its own modelled error.
///
/// Every submitted type resolves through [`SUPPORTED_TARGET_TYPES`], so a rule can only
/// ever be wired to a target type the service publishes — and a target listing can only
/// ever report one. The first unpublished type of the list is the one the refusal names,
/// as the event-type rule names the first unresolvable id.
///
/// A target carrying no type at all is not this rule's business: that target is
/// incomplete, which [`rule_targets_from`] refuses with [`incomplete_target`].
pub fn target_types_violation(targets: &[crate::ops::types::Target]) -> Option<String> {
    let unpublished = targets
        .iter()
        .filter_map(|target| target.target_type.as_deref())
        .filter(|target_type| !target_type.is_empty())
        .find(|target_type| !target_type_is_supported(target_type))?;
    Some(unsupported_target_type(unpublished))
}

/// The text this service answers a rule-name conflict with: ONE constant for the class,
/// used wherever a request would take a name the account already holds.
///
/// A SERVICE CONSTANT: it states the name-uniqueness rule and names neither the
/// submitted name — `NotificationRuleName` is `@sensitive`, so its value is not echoed
/// back to a caller — nor the rule that holds it, whose id and ARN belong to a resource
/// this caller did not name.
///
/// This is the text the service is known to emit for the class (the recorded conflict is
/// `CreateNotificationRule`'s). The RENAME path — where `UpdateNotificationRule` would
/// move a rule onto a name another rule holds — states the SAME text rather than a second
/// variant: nothing records a separate sentence for it, and authoring one would be this
/// emulator's wording rather than the service's. Only the error SHAPE differs there,
/// because `UpdateNotificationRule` models no `ResourceAlreadyExistsException`
/// (`smithy_query(query="operation",operation="UpdateNotificationRule")` lists
/// `ConfigurationException`, `ResourceNotFoundException` and `ValidationException`), so
/// that path answers the `ValidationException` it does model.
pub const RULE_NAME_ALREADY_IN_USE: &str =
    "The notification rule was not created because another notification rule already \
     exists with the same name. Notification rule names must be unique within an AWS \
     account. This helps prevent exceeding the maximum allowed number of notification \
     rules.";

/// How the REPORTING paths state that no rule matches the ARN a request named: the rule
/// ID that ARN carries, and the sentence telling the caller to check it.
///
/// Built from the REQUEST, which is what makes it actionable — a caller reading the
/// message learns which rule id missed — and from nothing else: no other resource and no
/// stored value appears in it.
pub fn no_rule_with_id(arn: &str) -> String {
    format!(
        "A notification rule with the following ID cannot be found: {}. Verify that the \
         notification rule ID is correct, and then try again.",
        rule_id_of_arn(arn)
    )
}

/// How the MUTATING paths state the same absence: `A notification rule with the Id
/// <identifier> was not found.`
///
/// `identifier` is what the calling operation names the rule by, which is the one thing
/// that differs between them — `UpdateNotificationRule` names it by the id its ARN
/// carries ([`rule_id_of_arn`]), `Subscribe` by the whole ARN it was given — so the slot
/// is the caller's, not this function's.
pub fn no_rule_with_identifier(identifier: &str) -> String {
    format!("A notification rule with the Id {identifier} was not found.")
}

/// How long a minted `NotificationRuleId` is: forty lowercase hexadecimal characters,
/// which is the whole width the member allows
/// (`smithy_query(query="shape",shape="NotificationRuleId")`: `@length` min 1 max 40,
/// with no pattern — the characters themselves are the service's choice, not the model's).
pub const RULE_ID_LENGTH: usize = 40;

/// Mint a `NotificationRuleId`: [`RULE_ID_LENGTH`] lowercase hexadecimal characters, which
/// is the form a notification rule's identifier is reported in, both on its own and as
/// the resource segment of the rule's ARN ([`notification_rule_arn`]).
///
/// The characters are the hex rendering of `RULE_ID_LENGTH / 2` freshly drawn random
/// bytes, so every bit of the id is random: the id is unique however two rules were
/// created, and it is not a function of anything this service knows (not the creation
/// order, not the clock, not the request), so no two ids of one account are related and
/// nothing about a rule can be inferred from the one it got.
///
/// The id is OPAQUE: nothing may be parsed back out of it, and no handler may derive
/// anything from one — it is only ever compared for equality or used as the ARN's
/// resource segment.
pub fn new_rule_id() -> String {
    use ::rand::RngCore;

    let mut bytes = [0u8; RULE_ID_LENGTH / 2];
    ::rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// The canonical form a collection member enters a [`fingerprint`] in: its entries in
/// sorted order.
///
/// A collection whose STORED form carries no order — a list the handler keys by one of
/// its members, or a map — is a set as far as an idempotent replay is concerned, so the
/// incidental order the request happened to list it in must not reach the hash: two
/// requests whose parameters are equal fingerprint equal, however each listed them.
pub fn canonical_collection(entries: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut entries: Vec<String> = entries.into_iter().collect();
    entries.sort();
    entries
}

/// Encode ONE value as a self-describing fingerprint part: the value's length in bytes, a
/// `:`, then the value itself.
///
/// A reader takes the digits, then exactly that many bytes, so nothing a value holds can
/// be read as the boundary between parts: the encoding of a sequence of values determines
/// that sequence, whatever characters the values contain. A delimiter character cannot
/// give that, because it is only unambiguous for as long as no value may contain it — and
/// which characters a value may contain is the model's choice, not this encoding's.
fn length_prefixed(value: &str) -> String {
    format!("{}:{value}", value.len())
}

/// Encode a sequence of values into ONE fingerprint field, so that the field determines
/// the values and their order: every part enters [`length_prefixed`].
///
/// This is how a value with STRUCTURE enters a fingerprint — a structure's members, a map
/// entry's key and its value — rather than as its parts pasted together around a
/// separator character the parts are themselves allowed to contain.
pub fn fingerprint_parts<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    parts.into_iter().map(length_prefixed).collect()
}

/// Encode a whole COLLECTION member into ONE fingerprint field: its entries in canonical
/// order ([`canonical_collection`]), each length-prefixed.
///
/// A collection occupies a single field of the fingerprint, so an entry of one collection
/// can never stand in for an entry of another: two collection members are two parameters,
/// and a request that leaves one empty and fills the other is not the request that did the
/// reverse.
pub fn fingerprint_collection(entries: impl IntoIterator<Item = String>) -> String {
    let entries = canonical_collection(entries);
    fingerprint_parts(entries.iter().map(String::as_str))
}

/// A stable fingerprint of the parameters a request carried, used to tell a genuine
/// idempotent replay (same token, same parameters) from a token reused with a changed
/// parameter.
///
/// The fingerprint is INJECTIVE in the parameters: requests that differ in any parameter
/// fingerprint differently, because every field enters [`fingerprint_parts`]
/// length-prefixed, and a field holding a collection or a structure is itself built that
/// way ([`fingerprint_collection`]). Each collection member folded in here goes through
/// [`canonical_collection`] first, so the fingerprint is a function of the parameters and
/// not of the order they were listed in on the wire.
pub fn fingerprint(fields: &[String]) -> String {
    sha256_hex(&fingerprint_parts(fields.iter().map(String::as_str)))
}

fn sha256_hex(input: &str) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// Encode the position a page ended at into an opaque `NextToken`, scoped to the LISTING
/// that minted it (`listing` is the operation's own name).
///
/// Hex keeps the token inside `NextToken`'s `^[\w/+=]+$` pattern, the version prefix is
/// what makes a token from anywhere else fail to decode, and the listing name is what
/// makes a token one listing minted fail to decode for another: the position a token
/// carries only means anything in the total order its own listing pages over.
pub fn encode_page_token(listing: &str, next_position: u64) -> String {
    hex::encode(format!("v1:{listing}:{next_position}"))
}

/// Decode a `NextToken` back into the position it marks within `listing`'s own order.
/// `None` for anything this listing did not mint — a token this service never issued, and
/// a token another of its listings issued — and the caller gets
/// `InvalidNextTokenException`.
pub fn decode_page_token(listing: &str, token: &str) -> Option<u64> {
    let decoded = hex::decode(token).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (minted_by, position) = text.strip_prefix("v1:")?.rsplit_once(':')?;
    if minted_by != listing {
        return None;
    }
    position.parse::<u64>().ok()
}

/// What a listing states when a `NextToken` does not decode: the input member that was
/// rejected, followed by the token the request submitted, verbatim.
///
/// The shape's own documentation sentence ("The value for the enumeration token used in
/// the request to return the next batch of the results is not valid") documents the
/// CONDITION; the wire message names the parameter and echoes its value, which is the
/// only part of this error that tells a caller WHICH token was refused. The token is the
/// one variable part and comes from the request — nothing stored is named — and it is
/// safe to echo because `NextToken` is not `@sensitive` and is the caller's own input.
///
/// ONE text for the class, so every paginated operation of this service refuses a token
/// it did not mint the same way.
pub fn invalid_next_token(token: &str) -> String {
    format!("Invalid nextToken parameter {token}.")
}

/// Where a listing resumes: the position the request's `NextToken` marks, or the start of
/// the order when the request carries none. `listing` is the operation's own name, the
/// scope a token is only valid within.
///
/// `Err` carries [`invalid_next_token`]'s text for a token this listing did not mint — one
/// this service never issued, or one another of its listings issued, whose position names
/// a place in an order this listing does not page over — which each listing answers with
/// its own modelled `InvalidNextTokenException`. ONE decode for every paginated operation,
/// so no listing can resume a token another one minted.
pub fn page_start(listing: &str, next_token: Option<&str>) -> Result<u64, String> {
    match next_token {
        None => Ok(0),
        Some(token) => decode_page_token(listing, token).ok_or_else(|| invalid_next_token(token)),
    }
}

/// The items one page answers with, and the `NextToken` that page ends on.
///
/// `matching` is every item the request matched, each beside its POSITION in the stable
/// total order the listing pages over, from the position the request resumed at; holding
/// more than `page_size` of them is what says something was left over. `listing` is the
/// operation's own name, which the minted token carries so only this listing resumes it.
///
/// The token resumes one position past the item the page ended on, so the next page starts
/// exactly where this one stopped, and it is minted only when something was left over, so
/// the walk ends on the page that empties the order. ONE computation for every paginated
/// operation, whatever each one pages over.
pub fn take_page<T>(
    listing: &str,
    matching: Vec<(u64, T)>,
    page_size: usize,
) -> (Vec<T>, Option<String>) {
    let has_more = matching.len() > page_size;
    let page: Vec<(u64, T)> = matching.into_iter().take(page_size).collect();
    let next_token = match (has_more, page.last()) {
        (true, Some((position, _))) => Some(encode_page_token(listing, position + 1)),
        _ => None,
    };
    (page.into_iter().map(|(_, item)| item).collect(), next_token)
}

/// The page size a listing uses when the request carries no `MaxResults`: the modelled
/// maximum (`MaxResults`: `@range(min: 1, max: 100)`), so an unpaginated client sees as
/// much as one page can hold and a `NextToken` for the rest.
pub const DEFAULT_PAGE_SIZE: usize = 100;

/// The most `Filters` entries one listing request may carry. `Filters` carries no
/// modelled length, and the filter count is the one request-chosen factor the per-item
/// matching work multiplies by, so this service caps it: the cap is CHOSEN, well above
/// any real query (each filter name has only a handful of values to OR over) and far
/// below a figure that would let one request occupy the store lock.
pub const MAX_FILTERS: usize = 32;

/// How many items one page of a listing holds, for the `MaxResults` a request carried and
/// the default the operation publishes for a request that carries none.
///
/// An operation whose `MaxResults` documents its own default (`ListEventTypes`) passes that
/// default here; [`page_size`] is this with the service-wide [`DEFAULT_PAGE_SIZE`].
pub fn page_size_with_default(max_results: Option<i32>, default: usize) -> usize {
    max_results.map_or(default, |max| {
        usize::try_from(max).unwrap_or(default).max(1)
    })
}

/// How many items one page of a listing holds, for the `MaxResults` a request carried.
pub fn page_size(max_results: Option<i32>) -> usize {
    page_size_with_default(max_results, DEFAULT_PAGE_SIZE)
}

/// Collapse a listing's `Filters` into one entry per filter NAME, holding the values
/// given for it: a name's values are ORed and the names are ANDed, as `Filters`
/// documents, so a later match is one pass over the collapsed list rather than a re-scan
/// of the request per item per name.
///
/// `allowed_names` is the operation's own filter-name enum (`*_FILTER_NAME_VALUES`).
/// `Err` carries the reason a request is refused — too many entries, or a name the enum
/// does not list — which each handler words in its own modelled `ValidationException`.
pub fn grouped_filters<'a>(
    filters: &[(&'a str, &'a str)],
    allowed_names: &[&str],
) -> Result<Vec<(&'a str, Vec<&'a str>)>, String> {
    if filters.len() > MAX_FILTERS {
        return Err(format!(
            "Filters carries at most {MAX_FILTERS} entries, got {}",
            filters.len()
        ));
    }
    let mut grouped: Vec<(&'a str, Vec<&'a str>)> = Vec::new();
    for (name, value) in filters {
        if let Some(reason) = enum_violation("Filters name", name, allowed_names) {
            return Err(reason);
        }
        match grouped.iter_mut().find(|(grouped, _)| grouped == name) {
            Some((_, values)) => values.push(value),
            None => grouped.push((name, vec![value])),
        }
    }
    Ok(grouped)
}

/// Now, as a modelled timestamp.
pub fn now_timestamp() -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from(SystemTime::now())
}

/// The ledger key for an idempotency token: the REGION the request was signed for and
/// the OPERATION as well as the token, so one token used on two operations cannot hand
/// either of them the other's resource, and a token first used at one regional endpoint
/// has no memory at another.
///
/// The region belongs in the key for the reason the rule store itself is read per region
/// (see
/// [`ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::rule_in_region`]):
/// a notification rule is held by the region whose endpoint minted it, so a ledger
/// shared across regions would answer a replay with a resource the endpoint that served
/// the replay does not hold, and would refuse a token this region has never seen.
fn idempotency_key(region: &str, operation: &str, token: &str) -> String {
    // Length-prefixed, the way a fingerprint's fields are: the key determines the triple
    // it was built from whatever characters the parts hold, so two different triples
    // cannot collide on one key.
    fingerprint_parts([region, operation, token])
}

/// Refuse a value a modelled enum does not list, returning the reason each handler then
/// words in its own modelled error. `allowed` is the generated `*_VALUES` slice, which
/// is the enum's own member list.
pub fn enum_violation(member: &str, value: &str, allowed: &[&str]) -> Option<String> {
    (!allowed.contains(&value))
        .then(|| format!("{member} must be one of {allowed:?}, got {value:?}"))
}

/// The modelled maximum number of targets a notification rule carries
/// (`Targets`: `@length(min: 0, max: 10)`).
pub const MAX_TARGETS_PER_RULE: usize = 10;

/// The most tags one notification rule holds at once.
///
/// `Tags` carries no modelled length, and tagging is the one path by which a caller can
/// grow a stored rule without creating another resource, so this service caps it: the
/// figure is CHOSEN to bound that growth, not to reproduce an AWS quota, and the model
/// declares `LimitExceededException` for exactly this class ("Limits apply to accounts,
/// notification rules, notifications, resources, and targets").
pub const MAX_TAGS_PER_RULE: usize = 50;

/// How this service states that a request would take a notification rule past
/// [`MAX_TAGS_PER_RULE`], or names more tag keys than one rule can hold: ONE text for the
/// class, so every tagging path states the bound the same way. It interpolates the bound
/// itself and nothing of the request.
pub fn over_tag_limit() -> String {
    format!("A notification rule holds at most {MAX_TAGS_PER_RULE} tags")
}

/// How this service states that a target did not carry one of its two members: ONE text
/// for the class, naming the MEMBER the target is missing and nothing of the request.
///
/// The missing member is the whole of what a caller acts on, and the submitted values are
/// no part of it: `Target$TargetAddress` targets the `TargetAddress` shape, which the
/// model marks `@sensitive` (`smithy_query(query="shape",shape="Target")`), so echoing a
/// target's address would put a value the model says not to disclose into every client log
/// that records an error body — which is the same rule the framework refusal of that
/// member's own `@length` already applies (`crate::service::validation`). Stating both
/// members through one function is what keeps the two refusals of this class from drifting
/// apart.
pub fn incomplete_target(member: &str) -> String {
    format!("Target.{member} is required for every target")
}

/// Turn the wire `Target` list into the rule's stored targets: every target must carry
/// both of its members, and an address appears once (a repeated address is one
/// subscription, with the type last given for it).
///
/// The VALUE of each type is the business of [`target_types_violation`], which every
/// caller of this function applies first, so no target reaches the store carrying a type
/// the service does not publish.
///
/// `Err` carries the reason ([`incomplete_target`]), which each handler words in its own
/// modelled error.
pub fn rule_targets_from(
    targets: &[crate::ops::types::Target],
) -> Result<Vec<RuleTarget>, String> {
    let mut normalized: Vec<RuleTarget> = Vec::with_capacity(targets.len());
    for target in targets {
        let address = target
            .target_address
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| incomplete_target("TargetAddress"))?;
        let target_type = target
            .target_type
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| incomplete_target("TargetType"))?;
        match normalized
            .iter_mut()
            .find(|existing| existing.target_address == address)
        {
            Some(existing) => existing.target_type = target_type.to_string(),
            None => normalized.push(RuleTarget {
                target_address: address.to_string(),
                target_type: target_type.to_string(),
            }),
        }
    }
    Ok(normalized)
}

/// The character sequence a tag key may not begin with, because the service keeps the
/// keys carrying it for itself.
///
/// `Tags` documents the condition as "Key names cannot start with \"aws\"", and the
/// service's own refusal names the characters it reserves: the four characters `aws:`.
/// A key that merely begins with the letters `aws` and no colon (`awsome`) is an ordinary
/// caller key, so only the colon-terminated prefix is reserved.
pub const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// Whether a submitted tag key carries [`RESERVED_TAG_KEY_PREFIX`] — the one test every
/// tagging path applies to a key.
pub fn is_reserved_tag_key(key: &str) -> bool {
    key.to_ascii_lowercase()
        .starts_with(RESERVED_TAG_KEY_PREFIX)
}

/// How this service states that a request named tag keys it keeps for itself: ONE text
/// for the class, so every tagging path words the refusal the same way. The only variable
/// part is the list of submitted keys that carry the reserved prefix, in key order.
pub fn reserved_tag_keys(keys: &[String]) -> String {
    format!(
        "One or more of the following tag keys is reserved: [{}]. \
         Tag keys cannot begin with the characters \"{RESERVED_TAG_KEY_PREFIX}\". \
         For more information, see the AWS CodeStar Notifications API Reference.",
        keys.join(", ")
    )
}

/// The refusal for a submitted set of tag keys, or `None` when the service reserves none
/// of them.
///
/// This is the ONE place a caller-supplied set of tag keys is tested, so every path that
/// takes tag keys from a caller — naming them to apply or to remove — applies the same
/// test and states the same refusal. The keys the refusal lists are the submitted ones
/// that carry [`RESERVED_TAG_KEY_PREFIX`], as submitted, in key order and without
/// repeats, so the text does not depend on the order or the multiplicity the request
/// happened to name them in.
///
/// `Some` carries the reason, which each handler words in its own modelled error.
pub fn reserved_tag_key_refusal<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let reserved: BTreeSet<&str> = keys
        .into_iter()
        .filter(|key| is_reserved_tag_key(key))
        .collect();
    if reserved.is_empty() {
        return None;
    }
    let listed: Vec<String> = reserved.into_iter().map(str::to_string).collect();
    Some(reserved_tag_keys(&listed))
}

/// Why a caller-supplied set of tag keys is refused — which carries, besides the text,
/// the error CLASS the condition belongs to, because the two conditions a submitted set
/// of keys can break are two different modelled errors.
///
/// Each handler words the variant in its own operation's error enum, so one condition is
/// answered with one error code wherever a caller supplies tag keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagKeysRefusal {
    /// The request names more tag keys than one rule holds at all — the per-rule count
    /// bound, which every path words as `LimitExceededException`.
    OverLimit(String),
    /// The request names one or more tag keys the service keeps for itself, which every
    /// path words as `ValidationException`.
    ReservedKey(String),
}

impl TagKeysRefusal {
    /// The refusal text, which the handler puts in the modelled error of its own class.
    pub fn into_message(self) -> String {
        match self {
            Self::OverLimit(message) | Self::ReservedKey(message) => message,
        }
    }
}

/// The DISTINCT keys a caller-supplied set of tag keys names, in key order.
///
/// The bound every tagging path applies is on the tags one RULE holds, and a key the same
/// request names more than once names one tag of that rule, so what a request names is a
/// SET of keys whatever the multiplicity of the member that carried them: a query-string
/// list reaches a handler with its repeats intact, a map has already collapsed them.
/// Collapsing them ONCE, here, is what lets both tests and the work a path then does read
/// the same set — and it is what bounds that work, because the set a path walks is at most
/// [`MAX_TAGS_PER_RULE`] keys wide once [`tag_keys_refusal`] has let the request through.
pub fn distinct_tag_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> BTreeSet<&'a str> {
    keys.into_iter().collect()
}

/// The refusal for a caller-supplied set of tag keys, in the ONE order this service
/// applies the two tests, or `None` when the set breaks neither.
///
/// This is the one place that ORDER lives, so no path that supplies tag keys — naming
/// them to apply or to remove — can answer a given violated condition with a different
/// error than another path does. It is also the one place the COUNT lives, and it counts
/// the DISTINCT keys the request names, so neither refusal depends on the order or the
/// multiplicity the request happened to name them in.
pub fn tag_keys_refusal<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<TagKeysRefusal> {
    let distinct = distinct_tag_keys(keys);
    if distinct.len() > MAX_TAGS_PER_RULE {
        return Some(TagKeysRefusal::OverLimit(over_tag_limit()));
    }
    reserved_tag_key_refusal(distinct).map(TagKeysRefusal::ReservedKey)
}

/// The tags a rule stores, refusing the key names the API documents as reserved.
///
/// `CreateNotificationRule$Tags`: "A list of tags to apply to this notification rule.
/// Key names cannot start with \"aws\"." — the keys the service keeps for itself are the
/// ones carrying [`RESERVED_TAG_KEY_PREFIX`], and the refusal names EVERY submitted key
/// that carries it rather than stopping at the first.
///
/// `Err` carries the refusal ([`tag_keys_refusal`]), which each handler words in the
/// modelled error of the class the refusal names.
pub fn rule_tags_from(
    tags: Option<&HashMap<String, String>>,
) -> Result<BTreeMap<String, String>, TagKeysRefusal> {
    let mut stored = BTreeMap::new();
    for (key, value) in tags.into_iter().flatten() {
        stored.insert(key.clone(), value.clone());
    }
    // Both tests are the ones every tagging path applies, through the one helper, in the
    // one order: the count bound first, then the keys. Which keys the refusal lists — and
    // in which order — does not depend on the order the request's map happened to iterate
    // in.
    if let Some(refusal) = tag_keys_refusal(stored.keys().map(String::as_str)) {
        return Err(refusal);
    }
    Ok(stored)
}

/// One entry of the event-type catalog: an event type id, the service it belongs to,
/// the resource type it fires on and its display NAME.
///
/// Every member is catalog DATA, recorded as the service publishes it. In particular the
/// display name is not derivable from the id — AWS groups each event under a category
/// ("Pull request", "Branches and tags", "Build state") whose word boundary the id's
/// hyphenated slug does not mark — so it is stored here rather than computed.
#[derive(Debug, Clone, Copy)]
pub struct EventTypeCatalogEntry {
    pub event_type_id: &'static str,
    pub service_name: &'static str,
    pub resource_type: &'static str,
    pub event_type_name: &'static str,
}

/// The seeded event-type catalog `EventTypeIds` resolve through.
///
/// Source: the event types listed under "Notification concepts" in the Developer
/// Tools Console User Guide, the page `EventTypeSummary$EventTypeId`'s own
/// documentation links to
/// (<https://docs.aws.amazon.com/codestar-notifications/latest/userguide/concepts.html#concepts-api>),
/// whose "Event type" column is the `EventTypeName` the API reports and whose resource
/// types are the capitalised singular nouns (`Repository`, `Project`, `Application`,
/// `Pipeline`) `ListEventTypes` answers with.
///
/// The table's ORDER is the order the service publishes the catalog in, and that order is
/// the stable total order `ListEventTypes` pages walk — so an entry sits where the
/// published catalog puts it, which is not necessarily beside the other entries of its
/// service: an event type the service gained after the first catalog was published follows
/// the entries that predate it.
///
/// This is the ONE set of event types the service publishes: `ListEventTypes` reports it,
/// and an `EventTypeIds` entry it does not hold names no event, so the create and update
/// paths refuse it ([`event_type_ids_violation`]) rather than storing a rule that could
/// never fire.
pub const EVENT_TYPE_CATALOG: &[EventTypeCatalogEntry] = &[
    entry("codecommit-repository-comments-on-commits", "CodeCommit", "Repository", "Comments: On commits"),
    entry("codecommit-repository-comments-on-pull-requests", "CodeCommit", "Repository", "Comments: On pull requests"),
    entry("codecommit-repository-approvals-status-changed", "CodeCommit", "Repository", "Approvals: Status changed"),
    entry("codecommit-repository-approvals-rule-override", "CodeCommit", "Repository", "Approvals: Rule override"),
    entry("codecommit-repository-pull-request-created", "CodeCommit", "Repository", "Pull request: Created"),
    entry("codecommit-repository-pull-request-status-changed", "CodeCommit", "Repository", "Pull request: Status changed"),
    entry("codecommit-repository-pull-request-merged", "CodeCommit", "Repository", "Pull request: Merged"),
    entry("codecommit-repository-pull-request-source-updated", "CodeCommit", "Repository", "Pull request: Source updated"),
    entry("codecommit-repository-branches-and-tags-created", "CodeCommit", "Repository", "Branches and tags: Created"),
    entry("codecommit-repository-branches-and-tags-deleted", "CodeCommit", "Repository", "Branches and tags: Deleted"),
    entry("codecommit-repository-branches-and-tags-updated", "CodeCommit", "Repository", "Branches and tags: Updated"),
    entry("codebuild-project-build-state-failed", "CodeBuild", "Project", "Build state: Failed"),
    entry("codebuild-project-build-state-succeeded", "CodeBuild", "Project", "Build state: Succeeded"),
    entry("codebuild-project-build-state-stopped", "CodeBuild", "Project", "Build state: Stopped"),
    entry("codebuild-project-build-phase-failure", "CodeBuild", "Project", "Build phase: Failure"),
    entry("codebuild-project-build-phase-success", "CodeBuild", "Project", "Build phase: Success"),
    entry("codedeploy-application-deployment-failed", "CodeDeploy", "Application", "Deployment: Failed"),
    entry("codedeploy-application-deployment-succeeded", "CodeDeploy", "Application", "Deployment: Succeeded"),
    entry("codedeploy-application-deployment-started", "CodeDeploy", "Application", "Deployment: Started"),
    entry("codepipeline-pipeline-pipeline-execution-failed", "CodePipeline", "Pipeline", "Pipeline execution: Failed"),
    entry("codepipeline-pipeline-pipeline-execution-canceled", "CodePipeline", "Pipeline", "Pipeline execution: Canceled"),
    entry("codepipeline-pipeline-pipeline-execution-started", "CodePipeline", "Pipeline", "Pipeline execution: Started"),
    entry("codepipeline-pipeline-pipeline-execution-resumed", "CodePipeline", "Pipeline", "Pipeline execution: Resumed"),
    entry("codepipeline-pipeline-pipeline-execution-succeeded", "CodePipeline", "Pipeline", "Pipeline execution: Succeeded"),
    entry("codepipeline-pipeline-pipeline-execution-superseded", "CodePipeline", "Pipeline", "Pipeline execution: Superseded"),
    entry("codepipeline-pipeline-manual-approval-failed", "CodePipeline", "Pipeline", "Manual approval: Failed"),
    entry("codepipeline-pipeline-manual-approval-needed", "CodePipeline", "Pipeline", "Manual approval: Needed"),
    entry("codepipeline-pipeline-manual-approval-succeeded", "CodePipeline", "Pipeline", "Manual approval: Succeeded"),
    entry("codebuild-project-build-state-in-progress", "CodeBuild", "Project", "Build state: In-progress"),
    entry("codepipeline-pipeline-action-execution-succeeded", "CodePipeline", "Pipeline", "Action execution: Succeeded"),
    entry("codepipeline-pipeline-action-execution-failed", "CodePipeline", "Pipeline", "Action execution: Failed"),
    entry("codepipeline-pipeline-action-execution-canceled", "CodePipeline", "Pipeline", "Action execution: Canceled"),
    entry("codepipeline-pipeline-action-execution-started", "CodePipeline", "Pipeline", "Action execution: Started"),
    entry("codepipeline-pipeline-stage-execution-started", "CodePipeline", "Pipeline", "Stage execution: Started"),
    entry("codepipeline-pipeline-stage-execution-succeeded", "CodePipeline", "Pipeline", "Stage execution: Succeeded"),
    entry("codepipeline-pipeline-stage-execution-resumed", "CodePipeline", "Pipeline", "Stage execution: Resumed"),
    entry("codepipeline-pipeline-stage-execution-canceled", "CodePipeline", "Pipeline", "Stage execution: Canceled"),
    entry("codepipeline-pipeline-stage-execution-failed", "CodePipeline", "Pipeline", "Stage execution: Failed"),
];

const fn entry(
    event_type_id: &'static str,
    service_name: &'static str,
    resource_type: &'static str,
    event_type_name: &'static str,
) -> EventTypeCatalogEntry {
    EventTypeCatalogEntry {
        event_type_id,
        service_name,
        resource_type,
        event_type_name,
    }
}

/// Resolve one stored `EventTypeId` into the summary the API reports.
///
/// For a catalogued id every member is reported from the catalog entry, verbatim: the
/// name and resource type are the service's own published values, never rendered from
/// the id. For an id the catalog does not hold, the id — the one fact that would be
/// known about it — is returned and nothing else is invented; the create and update paths
/// refuse such an id ([`event_type_ids_violation`]), so no stored rule carries one.
pub fn resolve_event_type(event_type_id: &str) -> ResolvedEventType {
    let Some(found) = EVENT_TYPE_CATALOG
        .iter()
        .find(|entry| entry.event_type_id == event_type_id)
    else {
        return ResolvedEventType {
            event_type_id: event_type_id.to_string(),
            service_name: None,
            event_type_name: None,
            resource_type: None,
        };
    };
    ResolvedEventType {
        event_type_id: event_type_id.to_string(),
        service_name: Some(found.service_name.to_string()),
        event_type_name: Some(found.event_type_name.to_string()),
        resource_type: Some(found.resource_type.to_string()),
    }
}

/// A resolved event type, in the members `EventTypeSummary` declares.
#[derive(Debug, Clone)]
pub struct ResolvedEventType {
    pub event_type_id: String,
    pub service_name: Option<String>,
    pub event_type_name: Option<String>,
    pub resource_type: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_token_round_trips_and_a_foreign_one_does_not_decode() {
        assert_eq!(
            decode_page_token("ListTargets", &encode_page_token("ListTargets", 7)),
            Some(7)
        );
        assert_eq!(decode_page_token("ListTargets", "not-a-token"), None);
        // Valid hex, but not a token this service minted.
        assert_eq!(decode_page_token("ListTargets", &hex::encode("v9:3")), None);
        // A token of this service's OTHER listing: its position names a place in an order
        // this listing does not page over, so it does not decode here.
        assert_eq!(
            decode_page_token("ListTargets", &encode_page_token("ListEventTypes", 7)),
            None
        );
        // A listing resuming its own token is unaffected by another listing minting one
        // at the same position.
        assert_eq!(
            decode_page_token("ListEventTypes", &encode_page_token("ListEventTypes", 7)),
            Some(7)
        );
    }

    #[test]
    fn a_rule_id_fits_the_modelled_length() {
        let id = new_rule_id();
        assert!(
            (1..=40).contains(&id.len()),
            "NotificationRuleId is len 1..40, got {} for {id}",
            id.len()
        );
    }

    #[test]
    fn a_catalogued_event_type_reports_the_catalogs_own_values() {
        let resolved = resolve_event_type("codecommit-repository-comments-on-commits");
        assert_eq!(
            resolved.event_type_name.as_deref(),
            Some("Comments: On commits"),
            "got {resolved:?}"
        );
        assert_eq!(resolved.resource_type.as_deref(), Some("Repository"));
        assert_eq!(resolved.service_name.as_deref(), Some("CodeCommit"));

        // An id the catalog does not hold reports nothing but the id.
        let unknown = resolve_event_type("codecommit-repository-not-in-the-catalog");
        assert!(
            unknown.event_type_name.is_none()
                && unknown.resource_type.is_none()
                && unknown.service_name.is_none(),
            "an uncatalogued id resolves nothing but its id, got {unknown:?}"
        );
    }

    #[test]
    fn the_idempotency_ledger_is_bounded_and_keeps_the_newest_tokens() {
        let mut state = ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
        let total = MAX_IDEMPOTENCY_TOKENS + 25;
        for index in 0..total {
            state.remember_idempotent_request(
                "us-east-1",
                "CreateNotificationRule",
                &format!("token-{index}"),
                IdempotentRequest {
                    arn: format!("arn-{index}"),
                    fingerprint: String::new(),
                    subscribed_target: None,
                },
            );
        }
        assert!(
            state.idempotency.len() <= MAX_IDEMPOTENCY_TOKENS,
            "case {total} tokens: the ledger must stay within {MAX_IDEMPOTENCY_TOKENS}, got {}",
            state.idempotency.len()
        );
        assert!(
            state
                .idempotent_request(
                    "us-east-1",
                    "CreateNotificationRule",
                    &format!("token-{}", total - 1),
                )
                .is_some(),
            "case {total} tokens: the newest token must still be remembered"
        );
        assert!(
            state
                .idempotent_request("us-east-1", "CreateNotificationRule", "token-0")
                .is_none(),
            "case {total} tokens: the oldest token must have been forgotten"
        );
    }

    #[test]
    fn one_token_on_two_operations_keeps_two_records() {
        let mut state = ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
        for operation in ["CreateNotificationRule", "Subscribe"] {
            state.remember_idempotent_request(
                "us-east-1",
                operation,
                "shared-token",
                IdempotentRequest {
                    arn: format!("arn-for-{operation}"),
                    fingerprint: operation.to_string(),
                    subscribed_target: None,
                },
            );
        }
        for operation in ["CreateNotificationRule", "Subscribe"] {
            let record = state
                .idempotent_request("us-east-1", operation, "shared-token")
                .expect("each operation keeps its own record");
            assert_eq!(
                record.arn,
                format!("arn-for-{operation}"),
                "case {operation:?}: one token on two operations must not alias, got {record:?}"
            );
        }
    }

    #[test]
    fn a_target_entry_is_released_when_its_last_rule_unsubscribes() {
        let mut state = ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
        let target = RuleTarget {
            target_address: "arn:aws:sns:us-east-1:123456789012:topic".to_string(),
            target_type: "SNS".to_string(),
        };
        state.register_target("rule-a", &target);
        state.register_target("rule-b", &target);

        state.unregister_target("rule-a", &target.target_address);
        assert!(
            state.targets.contains_key(&target.target_address),
            "a target another rule still subscribes to stays registered, got {:?}",
            state.targets
        );
        state.unregister_target("rule-b", &target.target_address);
        assert!(
            state.targets.is_empty(),
            "the last unsubscribe releases the entry, got {:?}",
            state.targets
        );
    }

    #[test]
    fn a_registered_subscription_keeps_the_type_its_own_rule_gave() {
        // The rows differ in the type the second rule subscribes the SHARED address with,
        // and so in how many subscriptions the one entry then holds.
        let address = "arn:aws:sns:us-east-1:123456789012:shared";
        for (case, second_type, expected) in [
            ("the same type is one subscription", "SNS", vec!["SNS"]),
            (
                "another type is a second subscription",
                "AWSChatbotSlack",
                vec!["AWSChatbotSlack", "SNS"],
            ),
        ] {
            let mut state =
                ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
            state.register_target(
                "rule-a",
                &RuleTarget {
                    target_address: address.to_string(),
                    target_type: "SNS".to_string(),
                },
            );
            state.register_target(
                "rule-b",
                &RuleTarget {
                    target_address: address.to_string(),
                    target_type: second_type.to_string(),
                },
            );
            let entry = state
                .targets
                .get(address)
                .expect("the address is registered");
            let types: Vec<&str> = entry.subscriptions.keys().map(String::as_str).collect();
            assert_eq!(
                types, expected,
                "case {case:?}: expected {expected:?}, got {entry:?}"
            );

            // Dropping the second rule leaves the first rule's own type standing.
            state.unregister_target("rule-b", address);
            let entry = state
                .targets
                .get(address)
                .expect("the first rule still subscribes");
            let types: Vec<&str> = entry.subscriptions.keys().map(String::as_str).collect();
            assert_eq!(
                types,
                vec!["SNS"],
                "case {case:?}: the remaining rule's type must survive, got {entry:?}"
            );
        }
    }

    #[test]
    fn dropping_a_subscription_forgets_only_the_tokens_that_wrote_it() {
        let dropped = "arn:aws:sns:us-east-1:123456789012:dropped";
        let kept = "arn:aws:sns:us-east-1:123456789012:kept";
        // The rows differ in which record the dropped subscription must leave standing:
        // one whose write is a rule (no subscription), one that subscribed ANOTHER address
        // to the same rule, and one that subscribed the SAME address to another rule.
        for (case, arn, subscribed) in [
            ("a record whose write is the rule", "rule-a", None),
            ("another address on this rule", "rule-a", Some((kept, "SNS"))),
            (
                "the same address on another rule",
                "rule-b",
                Some((dropped, "SNS")),
            ),
        ] {
            let mut state =
                ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
            state.remember_idempotent_request(
                "us-east-1",
                "Subscribe",
                "dropped-token",
                IdempotentRequest {
                    arn: "rule-a".to_string(),
                    fingerprint: "dropped".to_string(),
                    subscribed_target: Some(RuleTarget {
                        target_address: dropped.to_string(),
                        target_type: "SNS".to_string(),
                    }),
                },
            );
            state.remember_idempotent_request(
                "us-east-1",
                "Subscribe",
                "other-token",
                IdempotentRequest {
                    arn: arn.to_string(),
                    fingerprint: "other".to_string(),
                    subscribed_target: subscribed.map(|(address, target_type)| RuleTarget {
                        target_address: address.to_string(),
                        target_type: target_type.to_string(),
                    }),
                },
            );

            state.unregister_target("rule-a", dropped);

            assert!(
                state
                    .idempotent_request("us-east-1", "Subscribe", "dropped-token")
                    .is_none(),
                "case {case:?}: the token that subscribed the dropped address must be \
                 forgotten, got {:?}",
                state.idempotency
            );
            assert!(
                state
                    .idempotent_request("us-east-1", "Subscribe", "other-token")
                    .is_some(),
                "case {case:?}: an unrelated record must keep its memory, got {:?}",
                state.idempotency
            );
            assert_eq!(
                state.idempotency.len(),
                1,
                "case {case:?}: exactly the dropped subscription's record leaves the \
                 ledger, got {:?}",
                state.idempotency
            );
        }
    }

    #[test]
    fn retyping_an_address_forgets_only_the_token_that_wrote_the_type_it_left() {
        let address = "arn:aws:sns:us-east-1:123456789012:retyped";
        // The rows differ in the type the subscription is moved TO, and so in which of the
        // records naming this address on this rule is the one the move drops. The types are
        // `Target$TargetType`'s own documented values.
        for (case, moved_to) in [
            ("moved to a Slack client", "AWSChatbotSlack"),
            ("moved to a Microsoft Teams client", "AWSChatbotMicrosoftTeams"),
            ("restated with the type it already has", "SNS"),
        ] {
            let mut state =
                ComAmazonawsCodestarnotificationsCodestarnotifications20191015State::default();
            state.register_target(
                "rule-a",
                &RuleTarget {
                    target_address: address.to_string(),
                    target_type: "SNS".to_string(),
                },
            );
            for (token, arn, target_type) in [
                ("sns-on-this-rule", "rule-a", "SNS"),
                ("moved-to-on-this-rule", "rule-a", moved_to),
                ("sns-on-another-rule", "rule-b", "SNS"),
            ] {
                state.remember_idempotent_request(
                    "us-east-1",
                    "Subscribe",
                    token,
                    IdempotentRequest {
                        arn: arn.to_string(),
                        fingerprint: token.to_string(),
                        subscribed_target: Some(RuleTarget {
                            target_address: address.to_string(),
                            target_type: target_type.to_string(),
                        }),
                    },
                );
            }

            state.register_target(
                "rule-a",
                &RuleTarget {
                    target_address: address.to_string(),
                    target_type: moved_to.to_string(),
                },
            );

            // Only the subscription this rule moved AWAY from is gone, so only the record
            // that wrote it is forgotten; the record for the type the rule now holds, and
            // every record of another rule, keep their memory.
            let forgotten = moved_to != "SNS";
            assert_eq!(
                state
                    .idempotent_request("us-east-1", "Subscribe", "sns-on-this-rule")
                    .is_none(),
                forgotten,
                "case {case:?}: expected the record of the type left behind to be \
                 {}, got {:?}",
                if forgotten { "forgotten" } else { "remembered" },
                state.idempotency
            );
            for token in ["moved-to-on-this-rule", "sns-on-another-rule"] {
                assert!(
                    state
                        .idempotent_request("us-east-1", "Subscribe", token)
                        .is_some(),
                    "case {case:?}: {token:?} wrote a subscription the store still holds \
                     and must keep its memory, got {:?}",
                    state.idempotency
                );
            }
        }
    }
}
