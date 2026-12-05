// SPDX-License-Identifier: CC0-1.0

//! The index-management plugin's MANAGED INDEXES, driven over the real wire path: a request
//! addressed to the endpoint a domain published, through the multi-service router, into the
//! mounted service. What is asserted is what a client sees.
//!
//! One rule, over a SET of policies rather than one recorded call:
//!
//! > a stored index-management policy does nothing until an index is ATTACHED to it; the
//! > plugin's add API attaches it per index and reports which indexes it changed and which it
//! > could not, its explain API reports where the policy's state machine has got to on each,
//! > and its remove API detaches it. The state machine itself is run by the CLOCK: each run
//! > carries out one step — initialising the index into the policy's default state, running
//! > the next action of the state it is in, and moving it to the first state whose transition
//! > conditions the index's own contents satisfy — and what a step reports as done is what
//! > the index then carries.
//!
//! Every expectation is read off the policy the case wrote and the documents it indexed, so
//! no assertion repeats a value the emulator happened to answer, and every wait is for the
//! CONDITION the clock owes rather than for a stretch of time
//! ([`super::domain_lifecycle::poll_until`]). The control-plane harness comes from
//! [`super::domain_lifecycle`] and the data-plane dispatch from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of either.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::domain_lifecycle::{poll_until, Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// Create the domain every case of this suite runs against.
async fn given_domain(emulator: &Emulator, domain: &str) {
    let created = emulator.create(json!({ "DomainName": domain })).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
}

/// Store one index-management policy, asserting it was created.
async fn given_policy(emulator: &Emulator, domain: &str, id: &str, policy: Value) {
    let written = rest_prefixed(
        emulator,
        domain,
        "PUT",
        &format!("/_plugins/_ism/policies/{id}"),
        Some(json!({ "policy": policy })),
    )
    .await;
    assert_eq!(
        written.status, 201,
        "case \"store policy {id}\": expected 201, got {} with {:?}",
        written.status, written.body
    );
}

/// Create one index and write `documents` documents into it, so the readings a transition's
/// conditions are evaluated against are the ones the case chose.
async fn given_index(emulator: &Emulator, domain: &str, index: &str, documents: usize) {
    let created = rest_prefixed(
        emulator,
        domain,
        "PUT",
        &format!("/{index}"),
        Some(json!({
            "settings": { "index": { "number_of_shards": 1, "number_of_replicas": 0 } }
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"create index {index}\": expected 200, got {} with {:?}",
        created.status, created.body
    );
    for at in 0..documents {
        let written = rest_prefixed(
            emulator,
            domain,
            "PUT",
            &format!("/{index}/_doc/{at}?refresh=true"),
            Some(json!({ "message": format!("document {at}") })),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case \"write document {at} into {index}\": expected 201, got {} with {:?}",
            written.status, written.body
        );
    }
}

/// Make the plugin's next run over every managed index of `domain` DUE.
///
/// The plugin runs its job every `PLUGIN_JOB_INTERVAL`, and a case waits for the STEP that run
/// carries out rather than for the interval: bringing the due instant forward is the one thing
/// written here, so the step lands on the next request and the case converges on the
/// condition instead of on how fast the host runs.
fn plugin_job_due(emulator: &Emulator, domain: &str) {
    let due = SystemTime::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let store = emulator.store();
    let mut guard = store.lock();
    let held = guard
        .domains
        .get_mut(domain)
        .unwrap_or_else(|| panic!("case plugin_job_due({domain:?}): the domain must exist"));
    for managed in held.managed_indexes.values_mut() {
        managed.due_at = due;
    }
}

/// `POST /_plugins/_ism/add/{index}`.
async fn add(emulator: &Emulator, domain: &str, named: &str, policy_id: &str) -> Answer {
    rest_prefixed(
        emulator,
        domain,
        "POST",
        &format!("/_plugins/_ism/add/{named}"),
        Some(json!({ "policy_id": policy_id })),
    )
    .await
}

/// `GET /_plugins/_ism/explain/{index}`, with the plugin's next run brought forward first so
/// the step the clock owes is carried out for this read.
async fn explain(emulator: &Emulator, domain: &str, named: &str) -> Answer {
    plugin_job_due(emulator, domain);
    rest_prefixed(
        emulator,
        domain,
        "GET",
        &format!("/_plugins/_ism/explain/{named}"),
        None,
    )
    .await
}

/// The policy the lifecycle case runs: a state the index is writable in that transitions to a
/// locked state once the index holds `min_doc_count` documents, and a locked state whose one
/// action makes the index read-only.
fn lifecycle_policy(min_doc_count: usize) -> Value {
    json!({
        "description": "lock an index once it has filled",
        "default_state": "writable",
        "states": [
            {
                "name": "writable",
                "actions": [],
                "transitions": [
                    { "state_name": "locked", "conditions": { "min_doc_count": min_doc_count } }
                ],
            },
            { "name": "locked", "actions": [{ "read_only": {} }], "transitions": [] },
        ],
    })
}

/// How many documents the locking transition of [`lifecycle_policy`] waits for.
const LOCK_AT: usize = 2;

/// RULE: an add attaches a stored policy to each index the path resolves, the plugin's own job
/// then runs that policy over each of them, and explain reports where it has got to — the
/// index whose contents satisfy the transition reaches the later state and carries out its
/// action, while the one whose contents do not stays where it is and says so.
#[tokio::test]
async fn an_attached_policy_runs_over_the_index_the_clock_owes_it() {
    let emulator = Emulator::new();
    let domain = "ism-lifecycle";
    given_domain(&emulator, domain).await;
    given_policy(&emulator, domain, "lock-when-full", lifecycle_policy(LOCK_AT)).await;
    // One index holding enough documents for the transition and one holding too few, so the
    // same policy is driven down both arms of its own condition.
    given_index(&emulator, domain, "filled", LOCK_AT).await;
    given_index(&emulator, domain, "sparse", LOCK_AT - 1).await;

    let attached = add(&emulator, domain, "filled,sparse", "lock-when-full").await;
    assert_eq!(
        (
            attached.status,
            attached.body["updated_indices"].clone(),
            attached.body["failures"].clone(),
            attached.body["failed_indices"].clone(),
        ),
        (200, json!(2), json!(false), json!([])),
        "case \"attach the policy to both indexes\": expected both updated with no failure, \
         got {} with {:?}",
        attached.status,
        attached.body
    );

    // Straight after the add, the plugin has run nothing: the index is MANAGED and carries no
    // state yet, which is what the span the clock owes the first run means.
    let fresh = rest_prefixed(
        &emulator,
        domain,
        "GET",
        "/_plugins/_ism/explain/filled",
        None,
    )
    .await;
    assert_eq!(
        (
            fresh.status,
            fresh.body["filled"]["policy_id"].clone(),
            fresh.body["filled"]["enabled"].clone(),
            fresh.body["total_managed_indices"].clone(),
        ),
        (200, json!("lock-when-full"), json!(true), json!(1)),
        "case \"explain before the first run\": expected the index managed and uninitialised, \
         got {} with {:?}",
        fresh.status,
        fresh.body
    );
    assert!(
        fresh.body["filled"]["state"].is_null(),
        "case \"explain before the first run\": expected no state yet, got {:?}",
        fresh.body["filled"]
    );

    // The filled index reaches the locked state and carries out its action.
    poll_until("the filled index reaches the locked state", || async {
        let reported = explain(&emulator, domain, "filled").await;
        reported.body["filled"]["state"]["name"] == json!("locked")
            && reported.body["filled"]["step"]["step_status"] == json!("completed")
    })
    .await;
    let locked = explain(&emulator, domain, "filled").await;
    let entry = locked.body["filled"].clone();
    assert_eq!(
        (
            entry["state"]["name"].clone(),
            entry["action"]["name"].clone(),
            entry["action"]["failed"].clone(),
            entry["step"]["name"].clone(),
            entry["step"]["step_status"].clone(),
            entry["info"]["message"].clone(),
        ),
        (
            json!("locked"),
            json!("read_only"),
            json!(false),
            json!("set_read_only"),
            json!("completed"),
            json!("Successfully set index to read-only [index=filled]"),
        ),
        "case \"the filled index after the policy ran\": expected the read-only action \
         completed, got {entry:?}"
    );

    // What the action reported as done is what the index CARRIES: the engine's own write
    // block, so a write is refused by the same block a client that wrote the setting would
    // have put there — and a search of the index is unaffected.
    let settings = rest_prefixed(&emulator, domain, "GET", "/filled/_settings", None).await;
    assert_eq!(
        settings.body["filled"]["settings"]["index"]["blocks"]["write"],
        json!("true"),
        "case \"the locked index's settings\": expected the engine's write block in force, \
         got {:?}",
        settings.body
    );
    let refused = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        "/filled/_doc/blocked",
        Some(json!({ "message": "after the lock" })),
    )
    .await;
    assert_eq!(
        (refused.status, error_type(&refused)),
        (403, "cluster_block_exception".to_string()),
        "case \"a write into the locked index\": expected the block to refuse it, got {} with \
         {:?}",
        refused.status,
        refused.body
    );
    let searched = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/filled/_search",
        Some(json!({ "query": { "match_all": {} } })),
    )
    .await;
    assert_eq!(
        (searched.status, searched.body["hits"]["total"]["value"].clone()),
        (200, json!(LOCK_AT)),
        "case \"a search of the locked index\": expected every document still searchable, \
         got {} with {:?}",
        searched.status,
        searched.body
    );

    // The sparse index's condition is not met, so it stays where it is and the step says so —
    // and it is still writable.
    poll_until("the sparse index reports its condition unmet", || async {
        let reported = explain(&emulator, domain, "sparse").await;
        reported.body["sparse"]["step"]["step_status"] == json!("condition_not_met")
    })
    .await;
    let waiting = explain(&emulator, domain, "sparse").await;
    let entry = waiting.body["sparse"].clone();
    assert_eq!(
        (
            entry["state"]["name"].clone(),
            entry["action"]["name"].clone(),
            entry["step"]["name"].clone(),
            entry["step"]["step_status"].clone(),
            entry["info"]["message"].clone(),
        ),
        (
            json!("writable"),
            json!("transition"),
            json!("attempt_transition_step"),
            json!("condition_not_met"),
            json!("Evaluating transition conditions [index=sparse]"),
        ),
        "case \"the sparse index while its condition is unmet\": expected it waiting in the \
         first state, got {entry:?}"
    );
    let served = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        "/sparse/_doc/still-writable",
        Some(json!({ "message": "while unlocked" })),
    )
    .await;
    assert_eq!(
        served.status, 201,
        "case \"a write into the index whose condition is unmet\": expected it served, got {} \
         with {:?}",
        served.status, served.body
    );

    // A second add of an index the plugin already manages is a per-index FAILURE naming the
    // API that changes a managed index's policy, while the answer is still 200.
    let again = add(&emulator, domain, "filled", "lock-when-full").await;
    assert_eq!(
        (
            again.status,
            again.body["updated_indices"].clone(),
            again.body["failures"].clone(),
            again.body["failed_indices"][0]["index_name"].clone(),
            again.body["failed_indices"][0]["reason"].clone(),
        ),
        (
            200,
            json!(0),
            json!(true),
            json!("filled"),
            json!(
                "This index already has a policy, use the update policy API to update index \
                 policies"
            ),
        ),
        "case \"a second add of the same index\": expected the per-index failure, got {} with \
         {:?}",
        again.status,
        again.body
    );

    // REMOVE detaches the policy: the index is no longer managed, and explain reports it with
    // no policy at all.
    let removed = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/_plugins/_ism/remove/filled",
        None,
    )
    .await;
    assert_eq!(
        (
            removed.status,
            removed.body["updated_indices"].clone(),
            removed.body["failures"].clone(),
            removed.body["failed_indices"].clone(),
        ),
        (200, json!(1), json!(false), json!([])),
        "case \"detach the policy\": expected the index updated with no failure, got {} with \
         {:?}",
        removed.status,
        removed.body
    );
    let detached = explain(&emulator, domain, "filled").await;
    assert_eq!(
        (
            detached.body["filled"]["policy_id"].clone(),
            detached.body["filled"]["enabled"].clone(),
            detached.body["total_managed_indices"].clone(),
        ),
        (Value::Null, Value::Null, json!(0)),
        "case \"explain after the detach\": expected no policy at all, got {:?}",
        detached.body
    );
}

/// One transition-condition case: the conditions the transition declares, how many documents
/// the index holds, and whether the transition is taken.
struct ConditionRow {
    case: &'static str,
    index: &'static str,
    conditions: Value,
    documents: usize,
    /// The state name the index must come to rest in.
    state: &'static str,
    /// The step status explain must report there.
    step_status: &'static str,
}

/// The table: the transition conditions the plugin evaluates, from what the index itself
/// holds — the document count and the size of the documents — on both sides of each
/// condition, plus a transition declaring none and a condition the plugin cannot evaluate.
///
/// The sizes are chosen against the documents [`given_index`] writes, which are a few tens of
/// bytes each: `1b` is met by any index holding a document and `1gb` by none of them.
fn condition_rows() -> Vec<ConditionRow> {
    vec![
        ConditionRow {
            case: "a transition declaring no condition at all",
            index: "cond-none",
            conditions: json!({}),
            documents: 1,
            state: "later",
            step_status: "completed",
        },
        ConditionRow {
            case: "min_doc_count met exactly",
            index: "cond-count-met",
            conditions: json!({ "min_doc_count": 3 }),
            documents: 3,
            state: "later",
            step_status: "completed",
        },
        ConditionRow {
            case: "min_doc_count one document short",
            index: "cond-count-short",
            conditions: json!({ "min_doc_count": 3 }),
            documents: 2,
            state: "first",
            step_status: "condition_not_met",
        },
        ConditionRow {
            case: "min_doc_count of zero, which any index meets",
            index: "cond-count-zero",
            conditions: json!({ "min_doc_count": 0 }),
            documents: 0,
            state: "later",
            step_status: "completed",
        },
        ConditionRow {
            case: "min_size met by one document",
            index: "cond-size-met",
            conditions: json!({ "min_size": "1b" }),
            documents: 1,
            state: "later",
            step_status: "completed",
        },
        ConditionRow {
            case: "min_size no index of this case reaches",
            index: "cond-size-short",
            conditions: json!({ "min_size": "1gb" }),
            documents: 2,
            state: "first",
            step_status: "condition_not_met",
        },
        ConditionRow {
            case: "two conditions, of which one does not hold",
            index: "cond-both",
            conditions: json!({ "min_doc_count": 1, "min_size": "1gb" }),
            documents: 2,
            state: "first",
            step_status: "condition_not_met",
        },
        ConditionRow {
            case: "a condition the plugin cannot evaluate, which fails the policy",
            index: "cond-unknown",
            conditions: json!({ "min_rollover_age": "30d" }),
            documents: 1,
            state: "first",
            step_status: "failed",
        },
    ]
}

/// RULE: a transition is taken once every condition it declares holds of what the index itself
/// holds; one whose conditions do not hold leaves the index where it is and says so, and one
/// naming a condition the plugin cannot evaluate FAILS the policy rather than leaving the
/// index waiting on something nothing will decide.
#[tokio::test]
async fn a_transition_is_taken_once_its_conditions_hold_of_the_index() {
    let emulator = Emulator::new();
    let domain = "ism-conditions";
    given_domain(&emulator, domain).await;

    for row in condition_rows() {
        let case = row.case;
        let policy_id = format!("policy-{}", row.index);
        given_policy(
            &emulator,
            domain,
            &policy_id,
            json!({
                "description": case,
                "default_state": "first",
                "states": [
                    {
                        "name": "first",
                        "actions": [],
                        "transitions": [
                            { "state_name": "later", "conditions": row.conditions.clone() }
                        ],
                    },
                    { "name": "later", "actions": [], "transitions": [] },
                ],
            }),
        )
        .await;
        given_index(&emulator, domain, row.index, row.documents).await;
        let attached = add(&emulator, domain, row.index, &policy_id).await;
        assert_eq!(
            (attached.status, attached.body["updated_indices"].clone()),
            (200, json!(1)),
            "case {case:?}: expected the attach to take, got {} with {:?}",
            attached.status,
            attached.body
        );
        let index = row.index;
        let expected_status = row.step_status;
        poll_until(case, || async {
            let reported = explain(&emulator, domain, index).await;
            reported.body[index]["step"]["step_status"] == json!(expected_status)
        })
        .await;
        let reported = explain(&emulator, domain, row.index).await;
        let entry = reported.body[row.index].clone();
        assert_eq!(
            (
                entry["state"]["name"].clone(),
                entry["step"]["step_status"].clone(),
            ),
            (json!(row.state), json!(row.step_status)),
            "case {case:?}: expected the index to rest in state {:?} with step status {:?}, \
             got {entry:?}",
            row.state,
            row.step_status
        );
    }
}

/// One action case: the action a state declares, and the setting the index must then carry —
/// or no index at all, for the action that removes it.
struct ActionRow {
    case: &'static str,
    index: &'static str,
    action: Value,
    /// The step that carries the action out, as explain names it.
    step: &'static str,
    /// The setting path below `index.` the action wrote, and the value it wrote, or `None` for
    /// an action that leaves no index to read.
    setting: Option<(&'static str, &'static str, Value)>,
}

/// The table: the actions the plugin runs on a managed index, each a change to the index's own
/// settings or to the index itself.
fn action_rows() -> Vec<ActionRow> {
    vec![
        ActionRow {
            case: "read_only puts the engine's write block on",
            index: "action-read-only",
            action: json!({ "read_only": {} }),
            step: "set_read_only",
            setting: Some(("blocks", "write", json!("true"))),
        },
        ActionRow {
            case: "read_write lifts it again",
            index: "action-read-write",
            action: json!({ "read_write": {} }),
            step: "set_read_write",
            setting: Some(("blocks", "write", json!("false"))),
        },
        ActionRow {
            case: "replica_count writes the index's replica setting",
            index: "action-replicas",
            action: json!({ "replica_count": { "number_of_replicas": 2 } }),
            step: "attempt_set_replica_count",
            setting: Some(("number_of_replicas", "", json!("2"))),
        },
        ActionRow {
            case: "delete removes the index",
            index: "action-delete",
            action: json!({ "delete": {} }),
            step: "attempt_delete",
            setting: None,
        },
    ]
}

/// RULE: the action a state declares is CARRIED OUT on the index — what the step reports as
/// done is what the index then carries — and an action type the plugin does not run fails the
/// policy rather than being skipped.
#[tokio::test]
async fn the_action_a_state_declares_is_carried_out_on_the_index() {
    let emulator = Emulator::new();
    let domain = "ism-actions";
    given_domain(&emulator, domain).await;

    for row in action_rows() {
        let case = row.case;
        let policy_id = format!("policy-{}", row.index);
        given_policy(
            &emulator,
            domain,
            &policy_id,
            json!({
                "description": case,
                "default_state": "acting",
                "states": [
                    { "name": "acting", "actions": [row.action.clone()], "transitions": [] }
                ],
            }),
        )
        .await;
        given_index(&emulator, domain, row.index, 1).await;
        let attached = add(&emulator, domain, row.index, &policy_id).await;
        assert_eq!(
            (attached.status, attached.body["updated_indices"].clone()),
            (200, json!(1)),
            "case {case:?}: expected the attach to take, got {} with {:?}",
            attached.status,
            attached.body
        );
        let index = row.index;
        let step = row.step;
        let removed = row.setting.is_none();
        poll_until(case, || async {
            if removed {
                // The action that removes the index leaves nothing to explain, so the
                // condition is the index itself being gone.
                plugin_job_due(&emulator, domain);
                let read = rest_prefixed(&emulator, domain, "GET", &format!("/{index}"), None)
                    .await;
                return read.status == 404;
            }
            let reported = explain(&emulator, domain, index).await;
            reported.body[index]["step"]["name"] == json!(step)
                && reported.body[index]["step"]["step_status"] == json!("completed")
        })
        .await;
        let Some((section, member, value)) = row.setting else {
            // The index is gone, and with it the managed index: the plugin manages nothing
            // for a name the cluster no longer holds.
            let absent = rest_prefixed(&emulator, domain, "GET", &format!("/{index}"), None).await;
            assert_eq!(
                absent.status, 404,
                "case {case:?}: expected the index removed, got {} with {:?}",
                absent.status, absent.body
            );
            continue;
        };
        let settings = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/{index}/_settings"),
            None,
        )
        .await;
        let held = &settings.body[row.index]["settings"]["index"][section];
        let held = if member.is_empty() {
            held.clone()
        } else {
            held[member].clone()
        };
        assert_eq!(
            held, value,
            "case {case:?}: expected the index to carry {section}{}{member} = {value:?}, got \
             {:?}",
            if member.is_empty() { "" } else { "." },
            settings.body
        );
    }
}

/// RULE: an action type this plugin does not run FAILS the policy on the index it was asked
/// for, so the failure is reported rather than the index appearing to be managed by a policy
/// nothing carried out.
#[tokio::test]
async fn an_action_the_plugin_does_not_run_fails_the_policy() {
    let emulator = Emulator::new();
    let domain = "ism-unknown-action";
    given_domain(&emulator, domain).await;
    given_policy(
        &emulator,
        domain,
        "unrunnable",
        json!({
            "description": "an action this plugin does not run",
            "default_state": "acting",
            "states": [
                { "name": "acting", "actions": [{ "rollover": {} }], "transitions": [] }
            ],
        }),
    )
    .await;
    given_index(&emulator, domain, "unrunnable-index", 1).await;
    let attached = add(&emulator, domain, "unrunnable-index", "unrunnable").await;
    assert_eq!(
        (attached.status, attached.body["updated_indices"].clone()),
        (200, json!(1)),
        "case \"attach the unrunnable policy\": expected the attach to take, got {} with {:?}",
        attached.status,
        attached.body
    );
    poll_until("the policy fails on the action it cannot run", || async {
        let reported = explain(&emulator, domain, "unrunnable-index").await;
        reported.body["unrunnable-index"]["retry_info"]["failed"] == json!(true)
    })
    .await;
    let reported = explain(&emulator, domain, "unrunnable-index").await;
    let entry = reported.body["unrunnable-index"].clone();
    assert_eq!(
        (
            entry["action"]["name"].clone(),
            entry["action"]["failed"].clone(),
            entry["retry_info"]["failed"].clone(),
        ),
        (json!("rollover"), json!(true), json!(true)),
        "case \"the policy after the action it cannot run\": expected it reported failed, got \
         {entry:?}"
    );
}

/// RULE: every refusal of the plugin's managed-index routes is the plugin's own — a policy the
/// cluster does not hold, a request naming none, an index the plugin does not manage, an index
/// the cluster does not hold, and a method the route does not take.
#[tokio::test]
async fn the_managed_index_routes_refuse_what_the_plugin_refuses() {
    let emulator = Emulator::new();
    let domain = "ism-refusals";
    given_domain(&emulator, domain).await;
    given_policy(&emulator, domain, "held", lifecycle_policy(LOCK_AT)).await;
    given_index(&emulator, domain, "present", 1).await;

    let unknown = add(&emulator, domain, "present", "no-such-policy").await;
    assert_eq!(
        (unknown.status, error_type(&unknown)),
        (404, "status_exception".to_string()),
        "case \"an add naming a policy the cluster does not hold\": expected 404, got {} with \
         {:?}",
        unknown.status,
        unknown.body
    );
    assert_eq!(
        unknown.body["error"]["reason"],
        json!("Could not find policy=no-such-policy"),
        "case \"an add naming a policy the cluster does not hold\": expected the plugin's \
         sentence, got {:?}",
        unknown.body
    );

    let unnamed = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/_plugins/_ism/add/present",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (
            unnamed.status,
            error_type(&unnamed),
            unnamed.body["error"]["reason"].clone()
        ),
        (
            400,
            "illegal_argument_exception".to_string(),
            json!("Missing policy_id")
        ),
        "case \"an add naming no policy\": expected the plugin's refusal, got {} with {:?}",
        unnamed.status,
        unnamed.body
    );

    let detach = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/_plugins/_ism/remove/present",
        None,
    )
    .await;
    assert_eq!(
        (
            detach.status,
            detach.body["updated_indices"].clone(),
            detach.body["failures"].clone(),
            detach.body["failed_indices"][0]["reason"].clone(),
        ),
        (
            200,
            json!(0),
            json!(true),
            json!("This index does not have a policy to remove"),
        ),
        "case \"a remove of an index the plugin does not manage\": expected the per-index \
         failure, got {} with {:?}",
        detach.status,
        detach.body
    );

    for (case, method, path) in [
        (
            "an add of an index the cluster does not hold",
            "POST",
            "/_plugins/_ism/add/absent",
        ),
        (
            "an explain of an index the cluster does not hold",
            "GET",
            "/_plugins/_ism/explain/absent",
        ),
        (
            "a remove of an index the cluster does not hold",
            "POST",
            "/_plugins/_ism/remove/absent",
        ),
    ] {
        let body = (method == "POST" && path.contains("/add/"))
            .then(|| json!({ "policy_id": "held" }));
        let answer = rest_prefixed(&emulator, domain, method, path, body).await;
        assert_eq!(
            (answer.status, error_type(&answer)),
            (404, "index_not_found_exception".to_string()),
            "case {case:?}: expected the engine's missing-index refusal, got {} with {:?}",
            answer.status,
            answer.body
        );
    }

    for (case, method, path, allowed) in [
        (
            "an add reached with GET",
            "GET",
            "/_plugins/_ism/add/present",
            "POST",
        ),
        (
            "an explain reached with POST",
            "POST",
            "/_plugins/_ism/explain/present",
            "GET",
        ),
        (
            "a remove reached with DELETE",
            "DELETE",
            "/_plugins/_ism/remove/present",
            "POST",
        ),
    ] {
        let answer = rest_prefixed(&emulator, domain, method, path, None).await;
        assert_eq!(
            answer.status, 405,
            "case {case:?}: expected 405, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = answer.body["error"].as_str().unwrap_or_default().to_string();
        assert!(
            reported.contains(&format!("allowed: [{allowed}]")),
            "case {case:?}: expected the refusal to name the allowed method {allowed}, got \
             {reported:?}"
        );
    }
}

/// RULE: the plugin's managed-index routes answer under the LEGACY `_opendistro` prefix as
/// well as the current `_plugins` one — the same resource under both spellings, which is what
/// tooling written before the rename addresses.
#[tokio::test]
async fn the_managed_index_routes_answer_under_both_plugin_prefixes() {
    let emulator = Emulator::new();
    let domain = "ism-prefixes";
    given_domain(&emulator, domain).await;
    given_policy(&emulator, domain, "held", lifecycle_policy(LOCK_AT)).await;

    for (case, prefix, index) in [
        ("the current prefix", "_plugins", "prefix-current"),
        ("the legacy prefix", "_opendistro", "prefix-legacy"),
    ] {
        given_index(&emulator, domain, index, 1).await;
        let attached = rest_prefixed(
            &emulator,
            domain,
            "POST",
            &format!("/{prefix}/_ism/add/{index}"),
            Some(json!({ "policy_id": "held" })),
        )
        .await;
        assert_eq!(
            (attached.status, attached.body["updated_indices"].clone()),
            (200, json!(1)),
            "case {case:?}: expected the attach to take, got {} with {:?}",
            attached.status,
            attached.body
        );
        let reported = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/{prefix}/_ism/explain/{index}"),
            None,
        )
        .await;
        assert_eq!(
            (reported.status, reported.body[index]["policy_id"].clone()),
            (200, json!("held")),
            "case {case:?}: expected the explain to report the attached policy, got {} with \
             {:?}",
            reported.status,
            reported.body
        );
        let removed = rest_prefixed(
            &emulator,
            domain,
            "POST",
            &format!("/{prefix}/_ism/remove/{index}"),
            None,
        )
        .await;
        assert_eq!(
            (removed.status, removed.body["updated_indices"].clone()),
            (200, json!(1)),
            "case {case:?}: expected the detach to take, got {} with {:?}",
            removed.status,
            removed.body
        );
    }
}
