// SPDX-License-Identifier: CC0-1.0

//! The INDEX-MANAGEMENT (ISM) plugin's MANAGED INDEXES: the indexes a stored policy has been
//! attached to, and the state machine the plugin runs over each of them.
//!
//! A stored policy ([`super::IsmPolicy`]) is a document; it does nothing until an index is
//! ATTACHED to it, which is what the plugin's add API does. From then on the index is a
//! MANAGED INDEX: the plugin runs a job over it, and each run carries out one step of the
//! policy — initialising it into the policy's default state, running the next action of the
//! state it is in, then evaluating that state's transitions and moving the index to the state
//! whose conditions hold.
//!
//! That job is the CLOCK's, not a caller's: a run is owed every [`PLUGIN_JOB_INTERVAL`], so
//! an index attached to a policy reaches the state the policy sends it to whether or not
//! anybody looks ([`super::Domain::settle_managed_indexes`], reached from
//! [`super::Domain::settle`] like every other move the clock owes this domain). Nothing
//! sleeps for it, and a caller that reads the index straight after attaching it sees the
//! managed index before its first run — which is the state the plugin's own explain API
//! reports for a policy it has not initialised yet.
//!
//! What a step DOES is written into the one copy of the index this emulator holds: the
//! `read_only` action puts the engine's own write block on the index through its settings
//! ([`super::index_blocks`]), so a write refused afterwards is refused by the same block a
//! client that wrote that setting itself would have put there, and a search of the index is
//! unaffected. The same goes for every other action below — nothing is recorded as done that
//! the index does not carry.

use std::time::{Duration, SystemTime};

use ::serde_json::{json, Map, Value};

use super::{Domain, Index};

/// How often the plugin runs its job over one managed index — the span one STEP of a policy
/// is owed by the clock.
///
/// The emulator's own span for a move the clock owes, the one every other asynchronous move
/// of this service is paced by ([`super::DOMAIN_WORK`]): the real plugin's job interval is
/// minutes, which no caller of an emulator waits for, and the span is never zero so a caller
/// that looks straight after attaching a policy still sees the managed index before its first
/// run.
pub const PLUGIN_JOB_INTERVAL: Duration = super::DOMAIN_WORK;

/// How many steps ONE settling may carry out per managed index.
///
/// The clock can owe several runs at once — nothing ran while nobody called — and each is
/// carried out here, so what a read reports is what the clock had already made due. Bounded so
/// one call's work is bounded however long this process has been idle; the steps still owed
/// are carried out by the next read.
const MAX_STEPS_PER_SETTLE: usize = 32;

/// The members a policy document carries its parts under.
const DEFAULT_STATE: &str = "default_state";
const STATES: &str = "states";
const NAME: &str = "name";
const ACTIONS: &str = "actions";
const TRANSITIONS: &str = "transitions";
const STATE_NAME: &str = "state_name";
const CONDITIONS: &str = "conditions";

/// The members an action declaration carries beside the one naming its type, which name no
/// action: the retry policy the plugin applies to it ([`crate::service::domain_rest`]'s
/// policy normalisation) and the per-action timeout.
const ACTION_RESERVED: [&str; 2] = ["retry", "timeout"];

/// The step statuses the plugin reports, as its own enum spells them.
pub const STEP_COMPLETED: &str = "completed";
pub const STEP_CONDITION_NOT_MET: &str = "condition_not_met";
pub const STEP_FAILED: &str = "failed";

/// The plugin's own name for the step that evaluates a state's transitions, which is the
/// step a managed index sits in once the actions of its state are done.
const TRANSITION_STEP: &str = "attempt_transition_step";

/// The action name the plugin reports while it is evaluating transitions rather than running
/// one of the state's own actions.
const TRANSITION_ACTION: &str = "transition";

/// One ACTION the plugin runs on a managed index: the name a policy declares it under, and
/// the plugin's own name for the step that carries it out.
#[derive(Debug, Clone, Copy)]
struct ManagedAction {
    declared: &'static str,
    step: &'static str,
}

/// The actions this plugin runs, each with the step that carries it out.
///
/// Every one of them is a change to the index's own settings or to the index itself, so what
/// the step reports as done is what the index then carries: the two write blocks a lifecycle
/// puts on and takes off, the replica count it sets, and the delete it ends with.
const MANAGED_ACTIONS: [ManagedAction; 4] = [
    ManagedAction {
        declared: "read_only",
        step: "set_read_only",
    },
    ManagedAction {
        declared: "read_write",
        step: "set_read_write",
    },
    ManagedAction {
        declared: "replica_count",
        step: "attempt_set_replica_count",
    },
    ManagedAction {
        declared: "delete",
        step: "attempt_delete",
    },
];

/// The index setting the two write actions above write: the engine's own write block, which
/// a `read_only` action puts in force and a `read_write` action lifts.
const BLOCKS_WRITE: &str = "blocks.write";

/// The setting a `replica_count` action writes, and the member its declaration names the
/// count under.
const NUMBER_OF_REPLICAS: &str = "number_of_replicas";

/// One managed index: the policy it was attached to, and where the plugin's own state machine
/// has got to with it.
#[derive(Debug, Clone)]
pub struct ManagedIndex {
    /// The index this manages — the key the domain's map holds it under.
    pub index_name: String,
    /// The policy the index was attached to.
    pub policy_id: String,
    /// The policy DOCUMENT as it stood when the index was attached: the plugin snapshots the
    /// policy onto the managed index, so a later edit of the policy does not change what is
    /// already running.
    pub policy: Value,
    /// The revision of the policy that was snapshotted, which explain reports.
    pub policy_seq_no: i64,
    pub policy_primary_term: i64,
    /// When the index was attached, which is where the first run's span is measured from.
    pub added_at: SystemTime,
    /// When the plugin's next run over this index is due.
    pub due_at: SystemTime,
    /// Where the policy has got to, or `None` before the plugin's first run initialised it.
    pub run: Option<PolicyRun>,
}

/// What the plugin has done with one managed index so far: the state it is in, how much of
/// that state it has carried out, and what the last step came to.
#[derive(Debug, Clone)]
pub struct PolicyRun {
    /// The state the index is in.
    pub state_name: String,
    /// When it entered that state.
    pub state_started_at: SystemTime,
    /// How many of that state's actions the plugin has already carried out.
    pub actions_done: usize,
    /// The action the last step was part of, and the step itself; `None` for a managed index
    /// the plugin has only initialised.
    pub action: Option<ActionRun>,
    pub step: Option<StepRun>,
    /// Whether the policy has FAILED on this index, which stops the plugin running it
    /// further — the plugin retries an action it could not carry out and then gives up.
    pub failed: bool,
    /// Whether the policy has nothing left to do on this index: the state it is in declares
    /// no transition, so no later state can be reached and the plugin takes no further step.
    /// What the LAST step came to stays reported, which is what a client reads back.
    pub completed: bool,
    /// What the plugin reports about the last step it took.
    pub message: String,
}

/// The action one step was part of.
#[derive(Debug, Clone)]
pub struct ActionRun {
    pub name: String,
    pub started_at: SystemTime,
    /// Which action of the state's own list it is, counted from 0.
    pub at: usize,
    pub failed: bool,
}

/// One step of an action.
#[derive(Debug, Clone)]
pub struct StepRun {
    pub name: String,
    pub started_at: SystemTime,
    pub status: &'static str,
}

/// What one step of a policy asks of the INDEX it manages.
#[derive(Debug, Clone)]
enum Effect {
    /// Write one of the index's own settings, or take it out where there is no value.
    Setting {
        name: &'static str,
        value: Option<Value>,
    },
    /// Remove the index from the cluster.
    Delete,
}

/// What a transition's conditions are evaluated against: the readings of the index the policy
/// manages that this plugin takes.
#[derive(Debug, Clone, Copy)]
struct Reading {
    /// How many documents the index holds.
    documents: u64,
    /// How many bytes those documents are, which is the store size of the index here.
    bytes: u64,
}

impl ManagedIndex {
    /// The managed index an ADD mints: attached to `policy`, with its first run owed by the
    /// clock rather than taken now.
    #[must_use]
    pub fn attached(
        index_name: &str,
        policy: &super::IsmPolicy,
        now: SystemTime,
    ) -> Self {
        Self {
            index_name: index_name.to_string(),
            policy_id: policy.policy_id.clone(),
            policy: policy.definition.clone(),
            policy_seq_no: policy.seq_no,
            policy_primary_term: policy.primary_term,
            added_at: now,
            due_at: now
                .checked_add(PLUGIN_JOB_INTERVAL)
                .unwrap_or(now),
            run: None,
        }
    }
}

impl Domain {
    /// Carry out every step of every managed index's policy the clock has made due by `now`.
    ///
    /// The only write a reporting call makes about this domain's managed indexes, and it
    /// writes only what was already owed at the same instant had nobody called: the plugin's
    /// job runs on its own schedule, so the state a read reports is the one that schedule has
    /// reached. A managed index whose index the cluster no longer holds is dropped — there is
    /// nothing left to manage.
    pub(crate) fn settle_managed_indexes(&mut self, now: SystemTime) {
        self.managed_indexes
            .retain(|index_name, _| self.indexes.contains_key(index_name));
        let managed: Vec<String> = self.managed_indexes.keys().cloned().collect();
        for index_name in managed {
            for _ in 0..MAX_STEPS_PER_SETTLE {
                if !self.step_managed_index(&index_name, now) {
                    break;
                }
            }
        }
    }

    /// Carry out ONE step of the policy running over `index_name`, where the clock has made
    /// one due; `true` when a step was taken, so the caller can carry out the ones still owed.
    fn step_managed_index(&mut self, index_name: &str, now: SystemTime) -> bool {
        let Some(managed) = self.managed_indexes.get(index_name) else {
            return false;
        };
        if now < managed.due_at
            || managed
                .run
                .as_ref()
                .is_some_and(|run| run.failed || run.completed)
        {
            return false;
        }
        let Some(reading) = self.indexes.get(index_name).map(reading_of) else {
            return false;
        };
        let mut managed = managed.clone();
        // The policy is read as the snapshot it is, so the step below can hold the run it
        // writes into mutably.
        let policy = managed.policy.clone();
        managed.due_at = now
            .checked_add(PLUGIN_JOB_INTERVAL)
            .unwrap_or(now);
        let effect = advanced(
            &policy,
            &managed.policy_id,
            index_name,
            &mut managed.run,
            now,
            &reading,
        );
        self.managed_indexes
            .insert(index_name.to_string(), managed);
        match effect {
            Some(Effect::Setting { name, value }) => {
                self.write_index_setting(index_name, name, value);
            }
            Some(Effect::Delete) => {
                self.indexes.remove(index_name);
                self.managed_indexes.remove(index_name);
            }
            None => {}
        }
        true
    }

    /// Write one of `index_name`'s own settings, through the one reader and writer of an
    /// index's settings — so a setting an action wrote is the setting the settings API reports
    /// and the blocks registry reads.
    fn write_index_setting(&mut self, index_name: &str, name: &str, value: Option<Value>) {
        let Some(index) = self.indexes.get(index_name) else {
            return;
        };
        let updates = [(name.to_string(), value)];
        // The only refusal this can answer is a setting name deeper than a schema may nest,
        // and every name above is one section deep.
        if let Ok(schema) = super::with_index_settings(&index.schema, &updates) {
            if let Some(index) = self.indexes.get_mut(index_name) {
                index.schema = schema;
            }
        }
    }
}

/// The readings of `index` a transition's conditions are evaluated against.
fn reading_of(index: &Index) -> Reading {
    Reading {
        documents: index.documents.len() as u64,
        bytes: index
            .documents
            .values()
            .map(|document| {
                ::serde_json::to_vec(&document.source)
                    .map_or(0, |rendered| rendered.len() as u64)
            })
            .sum(),
    }
}

/// Carry out ONE step of `policy` over the index `index_name`, writing where the policy has
/// got to into `run`, and answer what that step asks of the index itself.
///
/// The steps, in the order the plugin takes them: a managed index with no run yet is
/// INITIALISED into the policy's default state; a state with actions left runs its next one;
/// and a state whose actions are all done has its TRANSITIONS evaluated, moving the index to
/// the first state whose conditions hold — and ENTERING a state is entering its first action,
/// so the run that takes a transition also runs the first action the state it entered
/// declares. That is what makes the action a client reads for a state the action the index is
/// really in there, rather than the transition that brought it.
fn advanced(
    policy: &Value,
    policy_id: &str,
    index_name: &str,
    run: &mut Option<PolicyRun>,
    now: SystemTime,
    reading: &Reading,
) -> Option<Effect> {
    let Some(current) = run.as_mut() else {
        let Some(state_name) = default_state(policy) else {
            // A policy naming no state at all is one the plugin cannot run: the index is
            // reported as having failed to load it rather than as managed by nothing.
            *run = Some(failed_to_load(policy_id, now));
            return None;
        };
        *run = Some(PolicyRun {
            state_name,
            state_started_at: now,
            actions_done: 0,
            action: None,
            step: None,
            failed: false,
            completed: false,
            message: format!("Successfully initialized policy: {policy_id}"),
        });
        return None;
    };
    let Some(state) = state_named(policy, &current.state_name) else {
        *run = Some(failed_to_load(policy_id, now));
        return None;
    };
    if let Some(action) = declared_actions(state).get(current.actions_done) {
        return ran_action(current, action, index_name, now);
    }
    if !evaluated_transitions(current, policy, state, index_name, now, reading) {
        return None;
    }
    // The state the transition entered, and the first action it declares: the plugin's run
    // carries the index into the state and starts it there.
    let entered = state_named(policy, &current.state_name)?;
    let first = declared_actions(entered).first().copied()?;
    ran_action(current, first, index_name, now)
}

/// The actions one state of a policy declares, in the order it declares them.
fn declared_actions(state: &Value) -> Vec<&Value> {
    state
        .get(ACTIONS)
        .and_then(Value::as_array)
        .map(|actions| actions.iter().collect())
        .unwrap_or_default()
}

/// The run of a managed index whose policy the plugin could not load — a policy naming no
/// state, or a state the policy does not declare.
fn failed_to_load(policy_id: &str, now: SystemTime) -> PolicyRun {
    PolicyRun {
        state_name: String::new(),
        state_started_at: now,
        actions_done: 0,
        action: None,
        step: None,
        failed: true,
        completed: false,
        message: format!("Fail to load policy: {policy_id}"),
    }
}

/// Run the next action of the state the managed index is in, and answer what it asks of the
/// index.
///
/// An action type this plugin does not run FAILS the policy on this index rather than being
/// skipped: a policy that is running is a policy whose every step the index really took.
fn ran_action(
    run: &mut PolicyRun,
    declared: &Value,
    index_name: &str,
    now: SystemTime,
) -> Option<Effect> {
    let at = run.actions_done;
    let named = action_type(declared);
    let Some((name, options)) = named else {
        run.failed = true;
        run.action = Some(ActionRun {
            name: String::new(),
            started_at: now,
            at,
            failed: true,
        });
        run.step = None;
        run.message = format!("Failed to run action [index={index_name}]");
        return None;
    };
    let Some(managed) = MANAGED_ACTIONS
        .iter()
        .find(|managed| managed.declared == name)
    else {
        run.failed = true;
        run.action = Some(ActionRun {
            name: name.to_string(),
            started_at: now,
            at,
            failed: true,
        });
        run.step = None;
        run.message = format!("Failed to run action [action={name}, index={index_name}]");
        return None;
    };
    let (effect, message) = match managed.declared {
        "read_only" => (
            Effect::Setting {
                name: BLOCKS_WRITE,
                value: Some(json!(true)),
            },
            format!("Successfully set index to read-only [index={index_name}]"),
        ),
        "read_write" => (
            Effect::Setting {
                name: BLOCKS_WRITE,
                value: Some(json!(false)),
            },
            format!("Successfully set index to read-write [index={index_name}]"),
        ),
        "replica_count" => {
            let count = options
                .get(NUMBER_OF_REPLICAS)
                .and_then(Value::as_i64)
                .filter(|count| *count >= 0);
            match count {
                Some(count) => (
                    Effect::Setting {
                        name: NUMBER_OF_REPLICAS,
                        value: Some(json!(count)),
                    },
                    format!(
                        "Successfully set number_of_replicas to {count} [index={index_name}]"
                    ),
                ),
                None => {
                    run.failed = true;
                    run.action = Some(ActionRun {
                        name: name.to_string(),
                        started_at: now,
                        at,
                        failed: true,
                    });
                    run.step = Some(StepRun {
                        name: managed.step.to_string(),
                        started_at: now,
                        status: STEP_FAILED,
                    });
                    run.message =
                        format!("Failed to set number_of_replicas [index={index_name}]");
                    return None;
                }
            }
        }
        _ => (
            Effect::Delete,
            format!("Successfully deleted index [index={index_name}]"),
        ),
    };
    run.actions_done = at.saturating_add(1);
    run.action = Some(ActionRun {
        name: name.to_string(),
        started_at: now,
        at,
        failed: false,
    });
    run.step = Some(StepRun {
        name: managed.step.to_string(),
        started_at: now,
        status: STEP_COMPLETED,
    });
    run.message = message;
    Some(effect)
}

/// Evaluate the TRANSITIONS of the state the managed index is in, moving it to the first state
/// whose conditions hold; `true` when it moved, which is what tells the caller to start the
/// index in the state it entered.
///
/// A state declaring NO transition at all is where the policy ends: there is no later state
/// for the index to reach, so the plugin has nothing further to do with it and the last step
/// it took stays reported. A state whose transitions the readings do not satisfy stays where
/// it is, and the step reports exactly that — which is what a client polling the plugin's
/// explain API reads while it waits. A transition naming a condition this plugin cannot
/// evaluate from what the index holds, or a state the policy does not declare, FAILS the
/// policy rather than leaving the index waiting for a condition nothing will ever decide.
fn evaluated_transitions(
    run: &mut PolicyRun,
    policy: &Value,
    state: &Value,
    index_name: &str,
    now: SystemTime,
    reading: &Reading,
) -> bool {
    let declared: Vec<&Value> = state
        .get(TRANSITIONS)
        .and_then(Value::as_array)
        .map(|transitions| transitions.iter().collect())
        .unwrap_or_default();
    if declared.is_empty() {
        run.completed = true;
        return false;
    }
    run.action = Some(ActionRun {
        name: TRANSITION_ACTION.to_string(),
        started_at: now,
        at: run.actions_done,
        failed: false,
    });
    let failing = |run: &mut PolicyRun| {
        run.failed = true;
        run.action = Some(ActionRun {
            name: TRANSITION_ACTION.to_string(),
            started_at: now,
            at: run.actions_done,
            failed: true,
        });
        run.step = Some(StepRun {
            name: TRANSITION_STEP.to_string(),
            started_at: now,
            status: STEP_FAILED,
        });
        run.message = format!("Failed to transition index [index={index_name}]");
    };
    for transition in declared {
        // A transition naming no state, or one the policy does not declare, is one the
        // plugin cannot take: the policy fails rather than the index waiting on a state
        // that does not exist.
        let target = transition
            .get(STATE_NAME)
            .and_then(Value::as_str)
            .filter(|target| state_named(policy, target).is_some());
        let Some(target) = target else {
            failing(run);
            return false;
        };
        match met(transition.get(CONDITIONS), reading) {
            Some(true) => {
                run.state_name = target.to_string();
                run.state_started_at = now;
                run.actions_done = 0;
                run.step = Some(StepRun {
                    name: TRANSITION_STEP.to_string(),
                    started_at: now,
                    status: STEP_COMPLETED,
                });
                run.message = format!("Transitioning to {target} [index={index_name}]");
                return true;
            }
            Some(false) => {}
            None => {
                failing(run);
                return false;
            }
        }
    }
    run.step = Some(StepRun {
        name: TRANSITION_STEP.to_string(),
        started_at: now,
        status: STEP_CONDITION_NOT_MET,
    });
    run.message = format!("Evaluating transition conditions [index={index_name}]");
    false
}

/// Whether the conditions `declared` names hold of `reading`; `None` for a condition this
/// plugin cannot evaluate.
///
/// "conditions: the conditions for when the index should transition": a transition declaring
/// none is taken as soon as the state's actions are done, and one declaring several is taken
/// when every one of them holds. The conditions evaluated are the ones the index's own
/// contents decide — how many documents it holds and how large they are.
fn met(declared: Option<&Value>, reading: &Reading) -> Option<bool> {
    let Some(declared) = declared else {
        return Some(true);
    };
    if declared.is_null() {
        return Some(true);
    }
    let named = declared.as_object()?;
    let mut holds = true;
    for (condition, value) in named {
        match condition.as_str() {
            "min_doc_count" => holds &= reading.documents >= u64::try_from(value.as_i64()?).ok()?,
            "min_size" => holds &= reading.bytes >= byte_size(value.as_str()?)?,
            _ => return None,
        }
    }
    Some(holds)
}

/// The bytes an engine BYTE-SIZE value states, or `None` for a value in no unit it takes.
///
/// The units are the engine's own byte-size suffixes; a bare number is bytes, which is what
/// the engine reads one as.
fn byte_size(value: &str) -> Option<u64> {
    let value = value.trim();
    for (suffix, unit) in [
        ("pb", 1_024_u64.pow(5)),
        ("tb", 1_024_u64.pow(4)),
        ("gb", 1_024_u64.pow(3)),
        ("mb", 1_024_u64.pow(2)),
        ("kb", 1_024),
        ("b", 1),
    ] {
        if let Some(count) = value.strip_suffix(suffix) {
            return count.trim().parse::<u64>().ok()?.checked_mul(unit);
        }
    }
    value.parse::<u64>().ok()
}

/// The state a policy starts a managed index in: its `default_state`, or the first state it
/// declares where it names none.
fn default_state(policy: &Value) -> Option<String> {
    if let Some(named) = policy.get(DEFAULT_STATE).and_then(Value::as_str) {
        return state_named(policy, named).map(|_| named.to_string());
    }
    policy
        .get(STATES)
        .and_then(Value::as_array)
        .and_then(|states| states.first())
        .and_then(|state| state.get(NAME))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The state `policy` declares under `name`.
fn state_named<'p>(policy: &'p Value, name: &str) -> Option<&'p Value> {
    policy
        .get(STATES)
        .and_then(Value::as_array)?
        .iter()
        .find(|state| state.get(NAME).and_then(Value::as_str) == Some(name))
}

/// The TYPE one action declaration names, and the options it names under it.
///
/// An action is an object naming its type, beside the members the plugin itself fills in
/// ([`ACTION_RESERVED`]) — so those name no action and the one member left does.
fn action_type(declared: &Value) -> Option<(&str, &Map<String, Value>)> {
    let empty: &'static Map<String, Value> = {
        static EMPTY: ::std::sync::OnceLock<Map<String, Value>> = ::std::sync::OnceLock::new();
        EMPTY.get_or_init(Map::new)
    };
    let named = declared.as_object()?;
    let (name, options) = named
        .iter()
        .find(|(name, _)| !ACTION_RESERVED.contains(&name.as_str()))?;
    Some((name.as_str(), options.as_object().unwrap_or(empty)))
}

/// What the plugin's EXPLAIN API reports about one managed index, and the empty report for an
/// index no policy manages.
///
/// Every member comes from the managed index the plugin holds: the policy it was attached to
/// and its revision, where the state machine has got to, and what the last step came to.
#[must_use]
pub fn explained(managed: Option<&ManagedIndex>, index_name: &str, index_uuid: &str) -> Value {
    let Some(managed) = managed else {
        return json!({
            CURRENT_POLICY_ID_SETTING: Value::Null,
            LEGACY_POLICY_ID_SETTING: Value::Null,
            "enabled": Value::Null,
        });
    };
    let mut reported = Map::new();
    reported.insert(
        CURRENT_POLICY_ID_SETTING.to_string(),
        json!(managed.policy_id),
    );
    reported.insert(
        LEGACY_POLICY_ID_SETTING.to_string(),
        json!(managed.policy_id),
    );
    reported.insert("index".to_string(), json!(index_name));
    reported.insert("index_uuid".to_string(), json!(index_uuid));
    reported.insert("policy_id".to_string(), json!(managed.policy_id));
    reported.insert("policy_seq_no".to_string(), json!(managed.policy_seq_no));
    reported.insert(
        "policy_primary_term".to_string(),
        json!(managed.policy_primary_term),
    );
    reported.insert("enabled".to_string(), json!(true));
    if let Some(run) = &managed.run {
        reported.insert(
            "state".to_string(),
            json!({
                "name": run.state_name,
                "start_time": super::epoch_millis(run.state_started_at),
            }),
        );
        if let Some(action) = &run.action {
            reported.insert(
                "action".to_string(),
                json!({
                    "name": action.name,
                    "start_time": super::epoch_millis(action.started_at),
                    "index": action.at,
                    "failed": action.failed,
                    // Nothing here retries an action: a step either carries its change out
                    // or fails, so no attempt was spent before the one reported.
                    "consumed_retries": 0,
                }),
            );
        }
        if let Some(step) = &run.step {
            reported.insert(
                "step".to_string(),
                json!({
                    "name": step.name,
                    "start_time": super::epoch_millis(step.started_at),
                    "step_status": step.status,
                }),
            );
        }
        reported.insert(
            "retry_info".to_string(),
            json!({ "failed": run.failed, "consumed_retries": 0 }),
        );
        if run.completed {
            reported.insert("policy_completed".to_string(), json!(true));
        }
        reported.insert("info".to_string(), json!({ "message": run.message }));
    }
    Value::Object(reported)
}

/// The index setting the plugin records a managed index's policy under, in its current
/// spelling and in the one it had in the Open Distro era — explain reports both, as the
/// plugin does.
const CURRENT_POLICY_ID_SETTING: &str = "index.plugins.index_state_management.policy_id";
const LEGACY_POLICY_ID_SETTING: &str = "index.opendistro.index_state_management.policy_id";
