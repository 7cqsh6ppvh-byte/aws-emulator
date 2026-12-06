// SPDX-License-Identifier: CC0-1.0

//! What a parameter POLICY DOES when it comes due: the expiry that deletes the parameter, the
//! notifications that do not, and the policy-action event each of them publishes.
//!
//! # The rule this module implements
//!
//! A policy a `PutParameter` stored is a standing instruction with an instant attached, and at
//! that instant Parameter Store ACTS on it and announces the action on the account's default
//! event bus under the `detail-type` of a policy action ([`POLICY_ACTION`]), naming the
//! parameter and the policy type that acted. Which instant, and what acting means, is the
//! policy's own statement:
//!
//! * [`super::POLICY_TYPE_EXPIRATION`] — "this policy deletes the parameter after it expires.
//!   When you create the policy, you specify the expiration date […] When the expiration time
//!   is reached, Parameter Store deletes the parameter" (`PutParameter`'s `Policies` doc), so
//!   its instant is the `Timestamp` its attributes state and its action removes the parameter
//!   whole, every retained version of it with it.
//! * [`super::POLICY_TYPE_EXPIRATION_NOTIFICATION`] — "you can receive notification before or
//!   after the expiration time is reached" (same doc), so the instant it STATES is that many
//!   of the stated units before the expiration the parameter also carries, and its action is
//!   the event alone: the parameter is left exactly as it stands.
//! * [`super::POLICY_TYPE_NO_CHANGE_NOTIFICATION`] — "initiates a CloudWatch Events event if a
//!   parameter hasn't been modified for a specified period of time" (same doc), so the instant
//!   it STATES is that many units after the parameter was last written, and its action is the
//!   event alone.
//!
//! An action is the CLOCK's and not a caller's: it was due at its instant whether or not
//! anybody called, so the whole of it is materialised from the instant a reader asks about
//! ([`super::ComAmazonawsSsmAmazonssmState::materialize_parameter_policies`]) and performed
//! exactly once ([`super::ComAmazonawsSsmAmazonssmState::performed_policy_actions`]) however
//! often that materialisation runs. Nothing here waits for an instant to come: the instant is
//! computed from the stored document, so a parameter whose expiry passed long before anybody
//! read it is already gone by the time the read resolves.
//!
//! # An action is OF the instant its policy states, however soon it is announced
//!
//! A notification states its lead or its period "in units of days or hours" (same doc), and
//! the announcement is the whole of what it does — it changes nothing any read reports about
//! the parameter. A span of hours or days is one nothing observing an emulator can wait out,
//! so the announcement is MADE within [`ANNOUNCE_WITHIN`] of the write that stored the policy
//! and never later than the instant the policy states ([`announced_at`]): a notification that
//! warns about an expiration therefore still announces itself strictly before that expiration
//! and while the parameter is still there, which is the ORDER the policy exists for. The
//! expiration itself keeps the instant its `Timestamp` states to the second, because that
//! instant is how long the caller asked for the parameter to live.
//!
//! What the announcement is OF, though, is the policy's OWN instant and not the write that
//! stored it: the lead and the expiration a notification is measured back from are both the
//! caller's, so the instant it STATES ([`DuePolicy::stated_at`]) is derived from them and is
//! what the event reports as its own `time` — a client that rotates on the warning reads the
//! instant the policy warns about, never the instant of the write it was stored by. The two
//! instants are therefore kept apart: [`DuePolicy::stated_at`] is the instant the action is
//! of, [`DuePolicy::performed_at`] the instant this store carries it out at.
//!
//! # How the event reaches EventBridge
//!
//! The action is performed under this store's lock and the event it publishes is not: reaching
//! EventBridge is a call into another service, and a target of a rule it matches may call back
//! into this one. So a performed action is recorded as OWED
//! ([`super::ComAmazonawsSsmAmazonssmState::owed_policy_actions`]) and published with no guard
//! held, by whichever request next reports Parameter Store
//! ([`advance_parameter_policies`]) — and, so that an action nothing happens to read still
//! announces itself at its own instant, by a task armed for that instant when the policy is
//! stored ([`arm_parameter_policies`]). Both go through the one performance, so an action
//! announces itself once however it was reached.
//!
//! Publication is best effort, as every event this service publishes is: an emulator with no
//! EventBridge mounted has nowhere to publish, so a failure is logged and the action the store
//! already performed stands.

use ::std::sync::Arc;
use ::std::time::{Duration, SystemTime};

use ::serde_json::Value;
use ::smithy_server_runtime::EmbeddedEmulator;

use super::parameter_events::{DEFAULT_EVENT_BUS, EVENT_SOURCE};
use super::ComAmazonawsSsmAmazonssmState;

/// The `detail-type` of the event published when a parameter policy acts.
pub const POLICY_ACTION: &str = "Parameter Store Policy Action";

/// The `detail.action-status` of an action Parameter Store carried out.
pub const ACTION_STATUS_SUCCESS: &str = "SUCCESS";

/// The attribute an [`super::POLICY_TYPE_EXPIRATION_NOTIFICATION`] states its LEAD in: how
/// long before the expiration the notification is raised.
pub const POLICY_ATTRIBUTE_BEFORE: &str = "Before";

/// The attribute an [`super::POLICY_TYPE_NO_CHANGE_NOTIFICATION`] states its PERIOD in: how
/// long after the last change to the parameter the notification is raised.
pub const POLICY_ATTRIBUTE_AFTER: &str = "After";

/// How many owed policy actions this store holds before the oldest are dropped.
///
/// The EMULATOR's own ceiling: an emulator with no EventBridge mounted drains none of them, so
/// without a ceiling the queue would grow for as long as the process runs.
pub const MAX_OWED_POLICY_ACTIONS: usize = 256;

/// How many performed actions this store remembers.
///
/// The EMULATOR's own ceiling, for the same reason: the record of an action having been
/// performed is what keeps it from acting twice, and it is kept for every policy of every
/// parameter. Past it the records of parameters this store no longer holds go first, and then
/// the oldest ([`ComAmazonawsSsmAmazonssmState::bound_performed_policy_actions`]).
pub const MAX_PERFORMED_POLICY_ACTIONS: usize = 4_096;

/// How many armed announcements this process holds at once.
///
/// The EMULATOR's own ceiling, as [`MAX_OWED_POLICY_ACTIONS`] is: a put arms one task, callers
/// may put as often as they like, and a task waits for an instant up to [`ARM_HORIZON`] away —
/// so without a ceiling the tasks a Region holds would grow with the puts made. Past it a put
/// arms nothing and the actions it stored are performed and announced by the next read of that
/// parameter instead ([`advance_parameter_policies`]).
pub const MAX_ARMED_POLICY_TASKS: usize = 64;

/// How many entries one `PutEvents` request carries (the bound the serving service's
/// `PutEventsRequestEntryList` declares, `@length(min: 1, max: 10)`).
const MAX_PUT_EVENTS_ENTRIES: usize = 10;

/// How far ahead a put ARMS the task that announces a policy action at its own instant.
///
/// CHOSEN by this emulator, not an AWS figure: the task exists so an action nothing reads
/// still announces itself, and a process that would have to hold one waiting for a year's
/// expiry gains nothing by it — an action further out than this is materialised and announced
/// by the next read of that parameter instead ([`advance_parameter_policies`]).
pub const ARM_HORIZON: Duration = Duration::from_secs(2 * 60 * 60);

/// How soon after the write that stored it a NOTIFICATION policy announces itself.
///
/// CHOSEN by this emulator, not an AWS figure, and applied to the notifications alone: their
/// lead and their period are stated "in units of days or hours", a span nothing observing an
/// emulator can wait out, and the announcement is their whole effect — no read of the
/// parameter reports anything differently for one. So a notification is announced this far
/// after the write that stored it, or at the instant its own attributes state when that comes
/// first ([`announced_at`]). The expiration is NOT compressed: its `Timestamp` is how long the
/// caller asked for the parameter to live, so it keeps that instant to the second and the
/// notification warning about it still lands strictly before it.
pub const ANNOUNCE_WITHIN: Duration = Duration::from_secs(3);

/// How many actions ONE armed task waits for before it ends.
///
/// CHOSEN: a parameter carries at most [`super::MAX_POLICIES`] policies, so this is the whole
/// of what one put can have armed.
const ARMED_WAKES: usize = super::MAX_POLICIES;

/// A little past the due instant, so the task that wakes for an action finds the clock already
/// at or past it rather than a moment short of it.
const DUE_SLACK: Duration = Duration::from_millis(250);

/// ONE action a parameter policy really performed, waiting to be announced.
///
/// Every field is read off the stored policy and the parameter it was attached to, so the
/// event reports the parameter a read of the same instant reports and never a second,
/// invented copy of it.
#[derive(Debug, Clone)]
pub struct PolicyAction {
    /// The Region the parameter lives in, which is the Region the event is published in.
    pub region: String,
    /// The parameter's name as the store holds it ([`super::reported_name`]), which is what
    /// every read of it reports and what its ARN is built from.
    pub name: String,
    /// The parameter's `Type` — a `ParameterType` value — as the version the policy was
    /// attached to carries it, which is what a read of the parameter reports for it.
    pub parameter_type: String,
    /// Which policy acted — one of [`super::POLICY_TYPES`].
    pub policy_type: String,
    /// "The JSON text of the policy" that acted (`ParameterInlinePolicy$PolicyText`), as the
    /// document the put stored states it — which is what names the policy among the several a
    /// parameter may carry.
    pub policy_content: String,
    /// The instant the policy STATES its action falls due at ([`DuePolicy::stated_at`]) —
    /// read off the policy's own attributes and the expiration it is measured against, never
    /// off the write that stored it — which is the instant the action is of and what the
    /// event announcing it reports as its `time`.
    pub stated_at: SystemTime,
}

impl PolicyAction {
    /// The event `detail` this action is reported in.
    ///
    /// Public because it IS the contract: the members a rule's `EventPattern` filters on,
    /// which is what a suite holds the published event to.
    #[must_use]
    pub fn detail(&self) -> Value {
        let mut detail = ::serde_json::Map::new();
        detail.insert(
            "parameter-name".to_string(),
            Value::String(self.name.clone()),
        );
        detail.insert(
            "parameter-type".to_string(),
            Value::String(self.parameter_type.clone()),
        );
        detail.insert(
            "policy-type".to_string(),
            Value::String(self.policy_type.clone()),
        );
        detail.insert(
            "policy-content".to_string(),
            Value::String(self.policy_content.clone()),
        );
        // The action was carried out — nothing here announces one that was not — so there is
        // no failure to give a reason for.
        detail.insert(
            "action-status".to_string(),
            Value::String(ACTION_STATUS_SUCCESS.to_string()),
        );
        Value::Object(detail)
    }
}

/// ONE policy of a stored document, as the clock reads it: what it is, what it states, and
/// the text the put stored it as — which is what names the policy that acted in the event the
/// action is announced with.
#[derive(Debug, Clone)]
pub struct DuePolicy {
    /// One of [`super::POLICY_TYPES`].
    pub policy_type: String,
    /// "The JSON text of the policy" (`ParameterInlinePolicy$PolicyText`), as the document
    /// stored it.
    pub policy_content: String,
    /// The instant this policy STATES its action falls due at: the `Timestamp` its own
    /// attributes state for an expiration, that timestamp less the lead the attributes state
    /// for an expiration notification, and the write plus the period they state for a
    /// no-change notification. Every part of it comes from the request, so this is the instant
    /// the action is OF whenever the store gets round to performing it.
    pub stated_at: SystemTime,
    /// The instant this store PERFORMS the action at: the instant stated for an expiration,
    /// and for a notification — whose action is the announcement alone — the earlier of that
    /// instant and [`ANNOUNCE_WITHIN`] past the write that stored it ([`announced_at`]).
    pub performed_at: SystemTime,
}

/// The policies of `document` that come due, the instant each STATES and the instant each is
/// performed at.
///
/// `last_modified` is when the parameter was last written, which is what a
/// [`super::POLICY_TYPE_NO_CHANGE_NOTIFICATION`] measures its period from and what a
/// notification's announcement is held within ([`ANNOUNCE_WITHIN`]); the expiration a
/// notification is measured BACK from is the one the same document states, which is why the
/// whole document is read rather than one policy of it.
///
/// A policy whose attributes state no instant this reading can place yields NOTHING rather
/// than an instant of its own invention: such a document is refused by the put that stored it
/// ([`crate::ops::put_parameter`]), so this is a backstop and never a guess.
#[must_use]
pub fn due_actions(document: Option<&str>, last_modified: SystemTime) -> Vec<DuePolicy> {
    let policies = parsed_policies(document);
    let expires_at = policies
        .iter()
        .find(|(policy_type, _, _)| policy_type == super::POLICY_TYPE_EXPIRATION)
        .and_then(|(_, attributes, _)| timestamp_attribute(attributes));
    let mut due = Vec::new();
    for (policy_type, attributes, content) in &policies {
        // The instant the POLICY states, every part of it read off the request: the attributes
        // of this policy and, for a lead, the expiration the same document states.
        let stated = match policy_type.as_str() {
            super::POLICY_TYPE_EXPIRATION => expires_at,
            super::POLICY_TYPE_EXPIRATION_NOTIFICATION => expires_at.and_then(|expires_at| {
                span_attribute(attributes, POLICY_ATTRIBUTE_BEFORE)
                    .and_then(|lead| expires_at.checked_sub(lead))
            }),
            super::POLICY_TYPE_NO_CHANGE_NOTIFICATION => {
                span_attribute(attributes, POLICY_ATTRIBUTE_AFTER)
                    .and_then(|period| last_modified.checked_add(period))
            }
            _ => None,
        };
        let Some(stated_at) = stated else {
            continue;
        };
        // An expiration is performed at the instant it states, because that instant is how
        // long the caller asked for the parameter to live. A notification, whose action is the
        // announcement alone, is performed within this emulator's span of the write
        // ([`ANNOUNCE_WITHIN`]) — what it announces is still the instant it states.
        let performed_at = if policy_type == super::POLICY_TYPE_EXPIRATION {
            stated_at
        } else {
            announced_at(stated_at, last_modified)
        };
        due.push(DuePolicy {
            policy_type: policy_type.clone(),
            policy_content: content.clone(),
            stated_at,
            performed_at,
        });
    }
    due
}

/// When a notification that STATES the instant `states`, stored by a write at `last_modified`,
/// announces itself: the earlier of the two, so a lead or a period of hours or days is
/// announced within [`ANNOUNCE_WITHIN`] of the write while one already due, or due sooner than
/// that, keeps its own instant.
#[must_use]
pub fn announced_at(states: SystemTime, last_modified: SystemTime) -> SystemTime {
    last_modified
        .checked_add(ANNOUNCE_WITHIN)
        .map_or(states, |within| within.min(states))
}

/// The policies `document` carries, as `(type, attributes, the policy's own JSON text)`.
///
/// A document that is not a JSON array of policy objects carries none: the put that stored one
/// refused anything else, so the arms that give up here are backstops.
fn parsed_policies(
    document: Option<&str>,
) -> Vec<(String, ::serde_json::Map<String, Value>, String)> {
    let Some(document) = document.filter(|document| !document.trim().is_empty()) else {
        return Vec::new();
    };
    let Ok(parsed) = ::serde_json::from_str::<Value>(document) else {
        return Vec::new();
    };
    let Some(entries) = parsed.as_array() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let policy = entry.as_object()?;
            let policy_type = policy.get("Type").and_then(Value::as_str)?;
            let attributes = policy
                .get("Attributes")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            Some((policy_type.to_string(), attributes, entry.to_string()))
        })
        .collect()
}

/// The instant the `Timestamp` attribute states, read by the one reading of a policy instant
/// this crate has ([`super::is_policy_timestamp`] admits exactly these two forms).
fn timestamp_attribute(attributes: &::serde_json::Map<String, Value>) -> Option<SystemTime> {
    let stated = attributes
        .get(super::POLICY_ATTRIBUTE_TIMESTAMP)
        .and_then(Value::as_str)?;
    let instant = ::chrono::DateTime::parse_from_rfc3339(stated)
        .map(|at| at.with_timezone(&::chrono::Utc))
        .or_else(|_| {
            ::chrono::NaiveDateTime::parse_from_str(stated, "%Y-%m-%dT%H:%M:%S%.f")
                .map(|at| at.and_utc())
        })
        .ok()?;
    let since_epoch = u64::try_from(instant.timestamp()).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch))
}

/// The span the attribute `name` states: its number of the units the `Unit` attribute names
/// ([`super::POLICY_NOTIFICATION_UNITS`]).
///
/// A number stated as JSON text or as a JSON number alike, because a policy document states a
/// period either way and the period is the same one.
fn span_attribute(attributes: &::serde_json::Map<String, Value>, name: &str) -> Option<Duration> {
    let stated = attributes.get(name)?;
    let count = match stated {
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        Value::Number(number) => number.as_u64()?,
        _ => return None,
    };
    let unit = attributes
        .get(super::POLICY_ATTRIBUTE_UNIT)
        .and_then(Value::as_str)
        .unwrap_or_default();
    let seconds = if unit.eq_ignore_ascii_case("Days") {
        24 * 60 * 60
    } else if unit.eq_ignore_ascii_case("Hours") {
        60 * 60
    } else {
        return None;
    };
    Some(Duration::from_secs(count.saturating_mul(seconds)))
}

impl ComAmazonawsSsmAmazonssmState {
    /// Perform every parameter-policy action the clock already owes at `now`: the expiries
    /// that delete their parameters, and the notifications that only announce themselves.
    ///
    /// Each action performed is recorded as owed to EventBridge, for publication with no guard
    /// held ([`advance_parameter_policies`]), and recorded as performed, so it acts once
    /// however often this runs.
    pub fn materialize_parameter_policies(&mut self, now: SystemTime) {
        let held: Vec<(String, String)> = self.parameters.keys().cloned().collect();
        // Each performed action beside the store KEY of the parameter it acted on: the key is
        // what an expiry removes the parameter by, and what the record of an action having
        // been performed is held against, while the action itself names the parameter the way
        // every read of it does ([`super::reported_name`]).
        let mut performed: Vec<((String, String), PolicyAction)> = Vec::new();
        for key in held {
            let Some(record) = self.parameters.get(&key) else {
                continue;
            };
            let Some(latest) = record.latest() else {
                continue;
            };
            let (region, name) = (record.region.clone(), record.name.clone());
            let parameter_type = latest.type_.clone();
            for due in due_actions(latest.policies.as_deref(), latest.last_modified_date) {
                if due.performed_at > now {
                    continue;
                }
                let stamp = (
                    key.0.clone(),
                    key.1.clone(),
                    due.policy_type.clone(),
                    due_seconds(due.performed_at),
                );
                if !self.performed_policy_actions.insert(stamp) {
                    continue;
                }
                performed.push((
                    key.clone(),
                    PolicyAction {
                        region: region.clone(),
                        name: name.clone(),
                        parameter_type: parameter_type.clone(),
                        policy_type: due.policy_type,
                        policy_content: due.policy_content,
                        stated_at: due.stated_at,
                    },
                ));
            }
        }
        for (key, action) in performed {
            // "When the expiration time is reached, Parameter Store deletes the parameter":
            // the ONE action that changes the store, and it removes the parameter whole.
            if action.policy_type == super::POLICY_TYPE_EXPIRATION {
                self.parameters.remove(&key);
            }
            self.owe_policy_action(action);
        }
        self.bound_performed_policy_actions();
    }

    /// Record that `action` was performed and is OWED to EventBridge.
    ///
    /// Bounded by [`MAX_OWED_POLICY_ACTIONS`]: past it the oldest owed action is dropped, so
    /// this store is bounded with nothing draining the queue.
    pub fn owe_policy_action(&mut self, action: PolicyAction) {
        self.owed_policy_actions.push(action);
        while self.owed_policy_actions.len() > MAX_OWED_POLICY_ACTIONS {
            self.owed_policy_actions.remove(0);
        }
    }

    /// Take every owed action of `region`, leaving the others owed.
    ///
    /// Taken rather than copied: an action this hands back is announced by the caller, and one
    /// announced twice would reach a rule's targets twice.
    pub fn take_owed_policy_actions(&mut self, region: &str) -> Vec<PolicyAction> {
        let mut taken = Vec::new();
        let mut kept = Vec::new();
        for action in self.owed_policy_actions.drain(..) {
            if action.region == region {
                taken.push(action);
            } else {
                kept.push(action);
            }
        }
        self.owed_policy_actions = kept;
        taken
    }

    /// Hold the record of what has already acted to [`MAX_PERFORMED_POLICY_ACTIONS`]: the
    /// records of parameters this store no longer holds go first, since nothing can act for
    /// them again, and then the oldest.
    fn bound_performed_policy_actions(&mut self) {
        if self.performed_policy_actions.len() <= MAX_PERFORMED_POLICY_ACTIONS {
            return;
        }
        let held: ::std::collections::BTreeSet<(String, String)> =
            self.parameters.keys().cloned().collect();
        self.performed_policy_actions
            .retain(|(region, name, _, _)| held.contains(&(region.clone(), name.clone())));
        while self.performed_policy_actions.len() > MAX_PERFORMED_POLICY_ACTIONS {
            let Some(oldest) = self.performed_policy_actions.iter().next().cloned() else {
                break;
            };
            self.performed_policy_actions.remove(&oldest);
        }
    }
}

/// The instant an action was performed at, as the whole seconds the record of a performed
/// action is keyed by: two readings of one policy produce one key, and a policy an update moved
/// to another instant is an action of its own.
fn due_seconds(performed_at: SystemTime) -> u64 {
    performed_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// One armed announcement's place in [`MAX_ARMED_POLICY_TASKS`], given back however the task
/// that holds it ends — including one dropped at runtime shutdown or unwound by a panic, which
/// a trailing statement would leak.
struct Armed {
    /// The store the count is held on, so the place is given back to the one that took it.
    state: ::engine::ServiceState<ComAmazonawsSsmAmazonssmState>,
}

impl Armed {
    /// Take one place, or `None` when this process already holds
    /// [`MAX_ARMED_POLICY_TASKS`] of them.
    ///
    /// Counted BEFORE the task starts, so two puts arriving together cannot each see a free
    /// place.
    fn take<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        let state = super::service_state(engine)?;
        {
            let mut store = state.lock();
            if store.armed_policy_tasks >= MAX_ARMED_POLICY_TASKS {
                return None;
            }
            store.armed_policy_tasks = store.armed_policy_tasks.saturating_add(1);
        }
        Some(Self { state })
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        let mut store = self.state.lock();
        store.armed_policy_tasks = store.armed_policy_tasks.saturating_sub(1);
    }
}

/// Perform what `region`'s parameter policies are owed at this instant and announce every
/// action performed.
///
/// Called by the operations that report Parameter Store, BEFORE they read the store, with no
/// guard held: the lock is taken to perform the actions and released before EventBridge is
/// reached.
pub async fn advance_parameter_policies<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &EmbeddedEmulator,
    region: &str,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    let owed = {
        let mut store = state.lock();
        store.materialize_parameter_policies(SystemTime::now());
        store.take_owed_policy_actions(region)
    };
    publish(callback, region, &owed).await;
}

/// Arm the announcement of `region`'s parameter policies for the instants they come due at.
///
/// Returns at once: the put that stored the policy has to answer while the policy is still
/// pending, so the actions are performed from a task of its own. The task waits for the
/// instant the clock owes an action — it does not stand in for it, because
/// [`ComAmazonawsSsmAmazonssmState::materialize_parameter_policies`] is what performs every
/// action however it was reached — and then performs and announces whatever the store owes at
/// that instant, so a parameter that is gone or whose policies were replaced announces
/// nothing.
///
/// A due instant further ahead than [`ARM_HORIZON`] is left to the next read of that
/// parameter, and nothing is armed at all for a put that stored no policy.
pub fn arm_parameter_policies<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    callback: &EmbeddedEmulator,
    region: &str,
    document: Option<&str>,
    last_modified: SystemTime,
) {
    let now = SystemTime::now();
    // The INSTANTS the actions are PERFORMED at, not the spans to them: the task waits for
    // each in turn, and a wait measured again from the clock at each wake cannot accumulate
    // the overrun of the one before it.
    let mut due_at: Vec<SystemTime> = due_actions(document, last_modified)
        .into_iter()
        .map(|due| due.performed_at)
        .filter(|due_at| due_at.duration_since(now).unwrap_or_default() <= ARM_HORIZON)
        .collect();
    if due_at.is_empty() {
        return;
    }
    due_at.sort_unstable();
    due_at.truncate(ARMED_WAKES);
    // The place this task holds among the armed ones, taken before it starts and given back
    // however it ends: past the ceiling nothing is armed, and the actions stay owed for the
    // next read of the parameter.
    let Some(armed) = Armed::take(&*engine) else {
        ::tracing::warn!(
            region = %region,
            "{MAX_ARMED_POLICY_TASKS} parameter-policy announcements are already waiting in this \
             process; these policies act and are announced on the next read of their parameter"
        );
        return;
    };
    let callback = callback.clone();
    let region = region.to_string();
    ::tokio::spawn(async move {
        let _armed = armed;
        for due_at in due_at {
            // What is LEFT until that instant, read off the clock at this wake: a wait that
            // overran leaves the next one shorter rather than pushing it out, and an instant
            // already reached is waited for only the slack that puts the clock past it.
            let left = due_at
                .duration_since(SystemTime::now())
                .unwrap_or_default()
                .min(ARM_HORIZON);
            ::tokio::time::sleep(left.saturating_add(DUE_SLACK)).await;
            advance_parameter_policies(&*engine, &callback, &region).await;
        }
    });
}

/// Announce `actions` on the account's default EventBridge bus.
///
/// Called with NO store lock held, after the actions were performed: a publication reaches
/// EventBridge's own handler, which matches the event against the account's rules and delivers
/// it to their targets — and a target may call back into this service, so holding this store's
/// lock across it would deadlock the very call the event set off.
pub async fn publish(callback: &EmbeddedEmulator, region: &str, actions: &[PolicyAction]) {
    if actions.is_empty() {
        return;
    }
    let client = ::service_common::eventbridge_client::eventbridge_client(callback, region);
    for window in actions.chunks(MAX_PUT_EVENTS_ENTRIES) {
        let mut request = client.put_events();
        for action in window {
            let entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                .event_bus_name(DEFAULT_EVENT_BUS)
                .source(EVENT_SOURCE)
                .detail_type(POLICY_ACTION)
                // "The time stamp of the event, per RFC3339. If no time stamp is provided, the
                // time stamp of the PutEvents call is used"
                // (`PutEventsRequestEntry$Time`): the instant the POLICY states its action
                // falls due at, which is the instant the action is of.
                .time(::aws_sdk_eventbridge::primitives::DateTime::from(
                    action.stated_at,
                ))
                // "The Amazon Resource Names (ARNs) that identify the resources that are
                // involved in the event" — the parameter the policy acted on, named by the one
                // ARN every read of it reports ([`super::parameter_arn`]).
                .resources(super::parameter_arn(region, &action.name))
                .detail(action.detail().to_string())
                .build();
            request = request.entries(entry);
        }
        if let Err(error) = request.send().await {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a Parameter Store policy action could not be published to EventBridge"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of policy documents rather than one. What the
    //! whole surface answers — a stored policy deleting its parameter and announcing the
    //! action — is driven through real requests in
    //! `core/router/tests/all/ssm_parameter_policies_act_and_publish.rs`.

    use super::*;

    /// A clock reading `seconds` after the epoch.
    fn epoch(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The instant `seconds` after the epoch, as a policy document states one.
    fn stated(seconds: u64) -> String {
        let at = ::chrono::DateTime::from_timestamp(i64::try_from(seconds).unwrap_or_default(), 0)
            .expect("the row's instant is in range");
        at.to_rfc3339_opts(::chrono::SecondsFormat::Millis, true)
    }

    /// One row of [`a_policy_states_its_own_instant_and_is_announced_within_its_span`]: the
    /// case, the policy document, when the parameter was last written and, per policy type,
    /// the instant it STATES beside the instant it is performed at.
    type DueRow = (
        &'static str,
        String,
        SystemTime,
        Vec<(&'static str, SystemTime, SystemTime)>,
    );

    /// RULE: a policy STATES its own instant — the `Timestamp` an expiration states, that
    /// timestamp less the lead an expiration notification states, the last write plus the
    /// period a no-change notification states — and that instant is read off the request
    /// alone, never off the write that stored the policy. An expiration is performed at the
    /// instant it states; a notification, whose action is the announcement alone, is performed
    /// at the EARLIER of the instant it states and [`ANNOUNCE_WITHIN`] past that write, so a
    /// lead or period stated in days or hours is still announced before the expiration it
    /// warns about.
    ///
    /// The rows differ along what the rule generalises over: the policy types, the COUNT and
    /// the UNIT a span is stated in, the form the count is stated in, and where the stated
    /// instant falls relative to the write — beyond the announcement span, inside it, and
    /// already past.
    #[test]
    fn a_policy_states_its_own_instant_and_is_announced_within_its_span() {
        let day = 24 * 60 * 60;
        let hour = 60 * 60;
        // (case, the document, when the parameter was last written, the instants expected)
        let rows: Vec<DueRow> = vec![
            (
                "an expiration alone, which keeps the instant it states",
                format!(
                    r#"[{{"Type":"Expiration","Version":"1.0","Attributes":{{"Timestamp":"{}"}}}}]"#,
                    stated(100 * day)
                ),
                epoch(0),
                vec![(
                    super::super::POLICY_TYPE_EXPIRATION,
                    epoch(100 * day),
                    epoch(100 * day),
                )],
            ),
            (
                "an expiration with a notification a day before it",
                format!(
                    r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                        {{"Type":"ExpirationNotification","Attributes":{{"Before":"1","Unit":"Days"}}}}]"#,
                    stated(100 * day)
                ),
                epoch(0),
                vec![
                    (
                        super::super::POLICY_TYPE_EXPIRATION,
                        epoch(100 * day),
                        epoch(100 * day),
                    ),
                    (
                        super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                        epoch(99 * day),
                        epoch(0) + ANNOUNCE_WITHIN,
                    ),
                ],
            ),
            (
                "a lead stated in hours, and as a JSON number",
                format!(
                    r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                        {{"Type":"ExpirationNotification","Attributes":{{"Before":6,"Unit":"Hours"}}}}]"#,
                    stated(100 * day)
                ),
                epoch(0),
                vec![
                    (
                        super::super::POLICY_TYPE_EXPIRATION,
                        epoch(100 * day),
                        epoch(100 * day),
                    ),
                    (
                        super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                        epoch(100 * day - 6 * hour),
                        epoch(0) + ANNOUNCE_WITHIN,
                    ),
                ],
            ),
            (
                "a lead of twelve hours before an expiration a week out",
                format!(
                    r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                        {{"Type":"ExpirationNotification","Attributes":{{"Before":"12","Unit":"Hours"}}}}]"#,
                    stated(7 * day)
                ),
                epoch(0),
                vec![
                    (
                        super::super::POLICY_TYPE_EXPIRATION,
                        epoch(7 * day),
                        epoch(7 * day),
                    ),
                    (
                        super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                        epoch(7 * day - 12 * hour),
                        epoch(0) + ANNOUNCE_WITHIN,
                    ),
                ],
            ),
            (
                "a notification whose stated instant falls inside that span, which keeps it",
                format!(
                    r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                        {{"Type":"ExpirationNotification","Attributes":{{"Before":"1","Unit":"Days"}}}}]"#,
                    stated(100 * day)
                ),
                epoch(99 * day) - Duration::from_secs(1),
                vec![
                    (
                        super::super::POLICY_TYPE_EXPIRATION,
                        epoch(100 * day),
                        epoch(100 * day),
                    ),
                    (
                        super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                        epoch(99 * day),
                        epoch(99 * day),
                    ),
                ],
            ),
            (
                "a notification whose stated instant has already passed, which keeps it",
                format!(
                    r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                        {{"Type":"ExpirationNotification","Attributes":{{"Before":"1","Unit":"Days"}}}}]"#,
                    stated(100 * day)
                ),
                epoch(100 * day),
                vec![
                    (
                        super::super::POLICY_TYPE_EXPIRATION,
                        epoch(100 * day),
                        epoch(100 * day),
                    ),
                    (
                        super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                        epoch(99 * day),
                        epoch(99 * day),
                    ),
                ],
            ),
            (
                "a no-change notification, announced within the span of the last write",
                r#"[{"Type":"NoChangeNotification","Attributes":{"After":"2","Unit":"Days"}}]"#
                    .to_string(),
                epoch(10 * day),
                vec![(
                    super::super::POLICY_TYPE_NO_CHANGE_NOTIFICATION,
                    epoch(12 * day),
                    epoch(10 * day) + ANNOUNCE_WITHIN,
                )],
            ),
            (
                "no policy document at all",
                String::new(),
                epoch(0),
                Vec::new(),
            ),
            (
                "a document whose attributes state no instant this reading can place",
                r#"[{"Type":"ExpirationNotification","Attributes":{"Before":"1","Unit":"Days"}}]"#
                    .to_string(),
                epoch(0),
                Vec::new(),
            ),
        ];

        for (case, document, last_modified, expected) in rows {
            let mut due: Vec<(String, SystemTime, SystemTime)> =
                due_actions(Some(document.as_str()), last_modified)
                    .into_iter()
                    .map(|held| (held.policy_type, held.stated_at, held.performed_at))
                    .collect();
            due.sort_by_key(|(policy_type, _, _)| policy_type.clone());
            let mut wanted: Vec<(String, SystemTime, SystemTime)> = expected
                .into_iter()
                .map(|(policy_type, states, performed)| {
                    (policy_type.to_string(), states, performed)
                })
                .collect();
            wanted.sort_by_key(|(policy_type, _, _)| policy_type.clone());
            assert_eq!(
                due, wanted,
                "case {case:?}: expected {wanted:?}, got {due:?}"
            );
            // Each policy that comes due carries its OWN text, which is what names it among
            // the several a parameter may carry.
            for held in due_actions(Some(document.as_str()), last_modified) {
                let stated: Value =
                    ::serde_json::from_str(&held.policy_content).unwrap_or(Value::Null);
                assert_eq!(
                    stated.get("Type").and_then(Value::as_str),
                    Some(held.policy_type.as_str()),
                    "case {case:?}: expected the policy's own text, got {}",
                    held.policy_content
                );
            }
        }
    }

    /// RULE: an action acts ONCE — the expiry removes the parameter and owes one event
    /// however often the clock is materialised — and one whose instant the clock has not
    /// reached, the notification's announcement span included, acts not at all.
    #[test]
    fn an_action_is_performed_once_and_only_once_it_is_due() {
        let day = 24 * 60 * 60;
        let document = format!(
            r#"[{{"Type":"Expiration","Attributes":{{"Timestamp":"{}"}}}},
                {{"Type":"ExpirationNotification","Attributes":{{"Before":"1","Unit":"Days"}}}}]"#,
            stated(100 * day)
        );
        let announced = ANNOUNCE_WITHIN.as_secs();
        // (case, when the store is materialised, the policy types expected to have acted,
        //  whether the parameter is still held)
        let rows: [(&str, u64, &[&str], bool); 5] = [
            ("inside the announcement span, before either acts", 1, &[], true),
            (
                "once the notification has been announced",
                announced,
                &[super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION],
                true,
            ),
            (
                "long after the announcement and well before the expiry",
                98 * day,
                &[super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION],
                true,
            ),
            (
                "once the expiry has",
                100 * day,
                &[
                    super::super::POLICY_TYPE_EXPIRATION,
                    super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                ],
                false,
            ),
            (
                "long after both",
                200 * day,
                &[
                    super::super::POLICY_TYPE_EXPIRATION,
                    super::super::POLICY_TYPE_EXPIRATION_NOTIFICATION,
                ],
                false,
            ),
        ];

        for (case, at, expected, still_held) in rows {
            let mut store = ComAmazonawsSsmAmazonssmState::default();
            store.insert_parameter(super::super::ParameterRecord {
                name: "/app/token".to_string(),
                region: "us-west-2".to_string(),
                tags: ::std::collections::BTreeMap::new(),
                versions: vec![super::super::ParameterVersionRecord {
                    version: 1,
                    value: "s3cret".to_string(),
                    type_: super::super::TYPE_STRING.to_string(),
                    data_type: super::super::DEFAULT_DATA_TYPE.to_string(),
                    tier: super::super::TIER_ADVANCED.to_string(),
                    description: None,
                    allowed_pattern: None,
                    key_id: None,
                    policies: Some(document.clone()),
                    last_modified_date: epoch(0),
                    last_modified_user: None,
                    labels: ::std::collections::BTreeSet::new(),
                }],
            });
            // Twice, so an action that acted on the first pass cannot act again on the second.
            store.materialize_parameter_policies(epoch(at));
            store.materialize_parameter_policies(epoch(at));
            let mut acted: Vec<String> = store
                .take_owed_policy_actions("us-west-2")
                .into_iter()
                .map(|action| action.policy_type)
                .collect();
            acted.sort();
            let mut wanted: Vec<String> =
                expected.iter().map(|policy| (*policy).to_string()).collect();
            wanted.sort();
            assert_eq!(
                acted, wanted,
                "case {case:?}: expected the actions {wanted:?}, got {acted:?}"
            );
            assert_eq!(
                store.parameter("us-west-2", "/app/token").is_some(),
                still_held,
                "case {case:?}: expected the parameter held = {still_held}"
            );
        }
    }
}
