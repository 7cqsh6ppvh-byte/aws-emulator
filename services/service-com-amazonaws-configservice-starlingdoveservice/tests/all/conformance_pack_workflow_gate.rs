// SPDX-License-Identifier: CC0-1.0

//! The workflow gate every conformance pack write passes, end to end over the wire.
//!
//! The rule pinned here: **while a conformance pack's deployment workflow has not
//! settled — whichever call started it, the pack's creation or a redeploy of a pack that
//! had already settled — every call that would start another workflow for that pack
//! (`PutConformancePack`, `DeleteConformancePack`) is refused 400
//! `ResourceInUseException` naming that pack, and the refusal changes nothing: the pack
//! is still reported by `DescribeConformancePackStatus`, the workflow in flight still
//! reaches a terminal `ConformancePackState` with the resources its template declared,
//! and only once it has settled does a delete of that pack answer 200 with an empty
//! body.**
//!
//! The rows differ along what the rule generalises over: WHICH workflow holds the pack
//! (the one its creation started, the one a redeploy of a settled pack starts), WHICH
//! call the gate refuses (the put, the delete), and HOW that workflow settles (a
//! deployment the account can perform, and one it cannot) — the gate is about a workflow
//! being in flight, not about which call is asking or how the deployment will end.
//!
//! Every case drives the emulator the way a client does — an `awsJson1_1` `POST /`
//! through the same `MultiServiceRouter` the production router builds — reusing the
//! `Emulator` harness `config_setup_and_rule_loop` defines, the `refusal` helper
//! `config_connectors` shares, the template helpers `conformance_packs` shares, the
//! refusal wording `conformance_pack_in_use_message` pins, the account's rule read
//! `conformance_pack_rule_names` shares, and the poll-until-settled helper
//! `conformance_pack_type_and_stack_identity` shares.

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    conformance_pack_rule_name, CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
    CONFORMANCE_PACK_STATE_CREATE_FAILED, GENERATED_CONFIG_RULE_NAME_MAX_LENGTH,
};

use crate::config_connectors::refusal;
use crate::config_setup_and_rule_loop::Emulator;
use crate::conformance_pack_in_use_message::in_use_message;
use crate::conformance_pack_rule_names::rule_names;
use crate::conformance_pack_type_and_stack_identity::{settled, status};
use crate::conformance_packs::{pack_from_body, rule_template};

/// Every value of `ConformancePackState`, from
/// `smithy_query(query="shape", shape="ConformancePackState")` on this service's model:
/// `CREATE_IN_PROGRESS`, `CREATE_COMPLETE`, `CREATE_FAILED`, `UPDATE_IN_PROGRESS`,
/// `UPDATE_COMPLETE`, `UPDATE_FAILED`, `DELETE_IN_PROGRESS`, `DELETE_FAILED`. A state a
/// read reports has to be one of them, and the ones a workflow is still running in are
/// the three spelled `..._IN_PROGRESS`.
const CONFORMANCE_PACK_STATES: [&str; 8] = [
    "CREATE_IN_PROGRESS",
    "CREATE_COMPLETE",
    "CREATE_FAILED",
    "UPDATE_IN_PROGRESS",
    "UPDATE_COMPLETE",
    "UPDATE_FAILED",
    "DELETE_IN_PROGRESS",
    "DELETE_FAILED",
];

/// The conformance pack name every case deploys under; the refusal's one variable part
/// is pinned over a span of names by `conformance_pack_in_use_message`.
const PACK: &str = "workflow-gate-pack";

/// The rule name the template of a deployment the account CAN perform declares.
const DEPLOYED_RULE: &str = "gate-rule";

/// Which workflow of the pack the gate is asked about.
#[derive(Debug, Clone, Copy)]
enum Workflow {
    /// The workflow the pack's creation started.
    Create,
    /// The workflow a redeploy of a pack whose previous workflow had settled started.
    Update,
}

/// How the workflow the gate refused is going to settle.
#[derive(Debug, Clone, Copy)]
enum Settles {
    /// A deployment this account can perform.
    Deployed,
    /// A deployment it cannot: the declared rule name leaves no room beside the suffix
    /// Config gives a pack's rule under the published bound on a Config rule's name, so
    /// the deployment creates nothing and the pack settles failed.
    Unperformable,
}

impl Settles {
    /// The terminal `ConformancePackState` the workflow of such a deployment settles in.
    fn terminal_state(self) -> &'static str {
        match self {
            Self::Deployed => CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
            Self::Unperformable => CONFORMANCE_PACK_STATE_CREATE_FAILED,
        }
    }
}

/// Which of the two calls the gate refuses a row makes while a workflow holds the pack.
#[derive(Debug, Clone, Copy)]
enum Gated {
    Put,
    Delete,
}

impl Gated {
    /// The operation name the call is made as.
    fn operation(self) -> &'static str {
        match self {
            Self::Put => "PutConformancePack",
            Self::Delete => "DeleteConformancePack",
        }
    }

    /// The request body the call carries about the pack `name`: a put carries the
    /// template it would deploy, a delete only the name.
    fn request(self, name: &str, settles: Settles) -> Value {
        match self {
            Self::Put => pack_from_body(name, &template(settles)),
            Self::Delete => json!({ "ConformancePackName": name }),
        }
    }
}

/// The template a row's deployment carries.
fn template(settles: Settles) -> String {
    match settles {
        Settles::Deployed => rule_template(DEPLOYED_RULE),
        Settles::Unperformable => {
            // The declared name is past the published bound on a Config rule's name, so no
            // Config rule may carry it and the deployment cannot create the rule.
            rule_template(&"r".repeat(GENERATED_CONFIG_RULE_NAME_MAX_LENGTH + 1))
        }
    }
}

/// Deploy the pack `PACK` and leave the workflow `workflow` names in flight.
async fn with_a_workflow_in_flight(
    case: &str,
    emulator: &Emulator,
    workflow: Workflow,
    settles: Settles,
) {
    let body = pack_from_body(PACK, &template(settles));
    emulator.ok("PutConformancePack", &body).await;
    if matches!(workflow, Workflow::Update) {
        // The workflow the creation started has to be FINISHED before the redeploy that
        // starts the next one: a condition, polled, never a fixed wait.
        settled(case, emulator, PACK).await;
        emulator.ok("PutConformancePack", &body).await;
    }
}

/// Assert `detail` reports a state of the published `ConformancePackState` enum and
/// answer it.
fn reported_state(case: &str, detail: &Value) -> String {
    let state = detail["ConformancePackState"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a status detail carries a state, got {detail}"))
        .to_string();
    assert!(
        CONFORMANCE_PACK_STATES.contains(&state.as_str()),
        "case {case:?}: expected one of the published states {CONFORMANCE_PACK_STATES:?}, got \
         {state:?}"
    );
    state
}

/// Every row the gate is driven over: which workflow holds the pack, which call is made
/// while it does, and how that workflow is going to settle.
fn cases() -> Vec<(String, Workflow, Gated, Settles)> {
    let mut rows = Vec::new();
    for (workflow_label, workflow) in [
        ("the workflow its creation started", Workflow::Create),
        ("the workflow a redeploy started", Workflow::Update),
    ] {
        for gated in [Gated::Put, Gated::Delete] {
            for (settles_label, settles) in [
                ("a deployment the account can perform", Settles::Deployed),
                ("a deployment it cannot", Settles::Unperformable),
            ] {
                rows.push((
                    format!(
                        "{} during {workflow_label}, {settles_label}",
                        gated.operation()
                    ),
                    workflow,
                    gated,
                    settles,
                ));
            }
        }
    }
    rows
}

#[tokio::test]
async fn a_call_that_would_start_another_workflow_is_refused_while_one_is_in_flight() {
    for (case, workflow, gated, settles) in cases() {
        let case = case.as_str();
        let emulator = Emulator::new();
        with_a_workflow_in_flight(case, &emulator, workflow, settles).await;

        let (status_code, code, message) =
            refusal(&emulator, gated.operation(), &gated.request(PACK, settles)).await;
        assert_eq!(
            (status_code, code.as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: expected 400 ResourceInUseException while a workflow holds the pack, \
             got {status_code} {code} {message:?}"
        );
        let expected = in_use_message(PACK);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );

        // The refusal removed nothing and started nothing: the pack is still reported by
        // the status read, in a state of the published enum.
        let detail = status(case, &emulator, PACK).await;
        let state = reported_state(case, &detail);
        assert_eq!(
            detail["ConformancePackName"].as_str(),
            Some(PACK),
            "case {case:?}: the refused call leaves the pack reported, got {detail}"
        );

        // The workflow the refusal left in flight still reaches the TERMINAL state its
        // own deployment settles in: a caller waiting for the pack to settle is never
        // left polling a pack that is gone or stuck in flight, and the refused call did
        // not change what the deployment in flight was going to do.
        let settled_detail = settled(case, &emulator, PACK).await;
        let settled_state = reported_state(case, &settled_detail);
        let expected_terminal = settles.terminal_state();
        assert_eq!(
            settled_state, expected_terminal,
            "case {case:?}: expected the workflow to settle in {expected_terminal:?} (it was \
             {state:?} at the refusal), got {settled_state:?}"
        );
    }
}

#[tokio::test]
async fn the_pack_the_gate_protected_still_holds_its_resources_and_deletes_with_an_empty_200() {
    // The positive controls the refusal masked, and what causes the gate exists for: the
    // pack the refused delete would have destroyed keeps the rule its deployment created,
    // and its real delete — the one made once the workflow has settled — answers 200 with
    // an empty body (`DeleteConformancePack`'s output is Unit) and takes the pack with it.
    for (case, workflow) in [
        ("the workflow its creation started", Workflow::Create),
        ("the workflow a redeploy started", Workflow::Update),
    ] {
        let emulator = Emulator::new();
        with_a_workflow_in_flight(case, &emulator, workflow, Settles::Deployed).await;

        let (status_code, code, _) = refusal(
            &emulator,
            "DeleteConformancePack",
            &json!({ "ConformancePackName": PACK }),
        )
        .await;
        assert_eq!(
            (status_code, code.as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: the delete made while the workflow holds the pack is refused, got \
             {status_code} {code}"
        );

        let detail = settled(case, &emulator, PACK).await;
        let id = detail["ConformancePackId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the pack carries an id, got {detail}"))
            .to_string();
        let deployed = conformance_pack_rule_name(DEPLOYED_RULE, &id);
        let held = rule_names(case, &emulator).await;
        assert!(
            held.contains(&deployed),
            "case {case:?}: expected the pack the refusal protected to keep its rule \
             {deployed:?}, got {held:?}"
        );

        let (status_code, answered) = emulator
            .call(
                "DeleteConformancePack",
                &json!({ "ConformancePackName": PACK }),
            )
            .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: the delete of a settled pack is served, got {status_code} with \
             {answered}"
        );
        assert!(
            answered.as_object().is_none_or(serde_json::Map::is_empty),
            "case {case:?}: expected an empty body, got {answered}"
        );

        let (status_code, gone) = emulator
            .call(
                "DescribeConformancePacks",
                &json!({ "ConformancePackNames": [PACK] }),
            )
            .await;
        assert_eq!(
            status_code, 400,
            "case {case:?}: the deleted pack is gone, got {status_code} with {gone}"
        );
        let held = rule_names(case, &emulator).await;
        assert!(
            !held.contains(&deployed),
            "case {case:?}: the rule the pack deployed went with it, got {held:?}"
        );
    }
}
