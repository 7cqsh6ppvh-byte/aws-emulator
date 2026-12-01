// SPDX-License-Identifier: CC0-1.0

//! The release-then-experiment sequence a client drives end to end: start a deployment of a
//! feature-flag configuration, re-read `GetDeployment` until the rollout has settled, and
//! only then call the experiment operations that are gated behind "the configuration is
//! live".
//!
//! The rule under test: a modelled enum member goes on the wire as the value the model gives
//! it, and `DeploymentState`'s members (`BAKING | VALIDATING | DEPLOYING | COMPLETE |
//! ROLLING_BACK | ROLLED_BACK | REVERTED`, `smithy_query(query="shape",
//! shape="DeploymentState")`) carry no `@enumValue` override, so each member's wire token IS
//! its name — on the 201 `StartDeployment` answers and on every later `GetDeployment` read
//! alike. A client that re-reads a deployment until `State` is one of the members no further
//! transition follows therefore releases as soon as the rollout settles, and what it finds
//! there is `COMPLETE`, beside the completion instant and the fully-rolled-out percentage.
//! The sibling `Environment$State` is the one enum of this service NOT served that way (its
//! token is the CamelCase spelling of the member), so the same release is read through two
//! different forms and neither borrows the other's.
//!
//! What this suite adds to `crate::deployment_state_wire_form` and
//! `crate::deployment_state_barrier_releases`, which pin the token itself: here the barrier
//! is followed by the operations a caller runs only AFTER it releases, so the whole sequence
//! — release a feature-flag configuration, wait for it, run an experiment on it, end the
//! experiment, be refused a second ending — is driven in one go. Each of those operations is
//! asserted against the answer the model declares for it: the start that assigns an entity
//! to a treatment the experiment does not define is HTTP 400 `BadRequestException` and
//! creates no run, the start that assigns a defined one is HTTP 201 with the run `RUNNING`,
//! the stop ends it, and the second stop of the run the experiment has already finished with
//! is HTTP 400 `BadRequestException` that writes nothing — after which the definition takes
//! the next run.
//!
//! The rows span what the rule generalises over: how the release being waited for is paced
//! (nothing to pace, exponential growth, growth in halves), and WHICH form of
//! never-defined treatment name the refused start assigns (a name no experiment defines, the
//! wrong case of a defined key, a defined key with a character appended).

use serde_json::{json, Map, Value};

use service_com_amazonaws_appconfig_amazonappconfig::ops::types::DEPLOYMENT_STATE_VALUES;

use crate::appconfig_workflow::{
    create_application, create_environment, create_flags_profile, deployment_in_state,
    host_version, router, TERMINAL_DEPLOYMENT_STATES,
};
use crate::deployment_state_wire_form::is_a_published_deployment_state;
use crate::deployment_wire_fidelity::{create_strategy, member, Row};
use crate::experiment_definitions::{body, create_definition, flag, treatment, Scope};
use crate::experiment_run_treatment_assignment::{defined_keys, expected_message};
use crate::start_experiment_run::{assert_refused, get_run, id_of, start_run};
use crate::stop_deployment::{environment_state, get_deployment, start};
use crate::stop_experiment_run::stop_run;

/// The CamelCase token `Environment$State` reports for an environment that is ready to take
/// another deployment — the OTHER form, read off the same release as the deployment's.
/// `crate::environment_state_wire_form` owns the rule; it is named here because a client
/// that releases and then releases again reads it from this very sequence.
const ENVIRONMENT_READY: &str = "ReadyForDeployment";

/// Which never-defined treatment name a row's refused start assigns, derived from the keys
/// the service minted for the experiment so the row depends on no single spelling.
#[derive(Clone, Copy, Debug)]
enum NeverDefined {
    /// A name of the right shape that no experiment of this service defines.
    Unrelated,
    /// A defined key in the other case. `TreatmentKey` is `^[a-zA-Z0-9]{1,8}$`, so the
    /// upper-case spelling is a well-formed name — of no treatment.
    WrongCase,
    /// A defined key with one more character, i.e. a near miss of a real name.
    NearMiss,
}

impl NeverDefined {
    /// The name to assign, given the keys the experiment actually defines.
    fn name(self, defined: &[String]) -> String {
        match self {
            Self::Unrelated => "nosuchtx".to_string(),
            Self::WrongCase => defined[0].to_uppercase(),
            Self::NearMiss => format!("{}z", defined[0]),
        }
    }
}

/// One row: the pacing of the release to wait for, and the form of never-defined treatment
/// name the start behind the barrier assigns.
struct Case {
    label: &'static str,
    strategy: Row,
    never_defined: NeverDefined,
}

/// A feature-flag document declaring the flag the experiment definitions below target, in
/// the authoring form a profile of the feature-flag type stores.
fn flag_document() -> Vec<u8> {
    json!({
        "version": "1",
        "flags": { "checkout-flow": { "name": "checkout-flow" } },
        "values": { "checkout-flow": { "enabled": true } },
    })
    .to_string()
    .into_bytes()
}

/// An inline `TreatmentOverrides` payload assigning one entity to `treatment`.
fn assigning(entity: &str, treatment: &str) -> Value {
    let mut inline = Map::new();
    inline.insert(entity.to_string(), Value::from(treatment));
    json!({ "Inline": Value::Object(inline) })
}

/// A string member of a document, or a panic naming the case and the document.
fn text(case: &str, document_name: &str, document: &Value, name: &str) -> String {
    document
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: {document_name} reported no {name}: {document}")
        })
        .to_string()
}

/// Everything the rule requires of one `Deployment$State` token, wherever it was read: it is
/// a member the model declares, served as the value the model gives that member.
fn assert_modelled_state(case: &str, document_name: &str, token: &str) {
    assert!(
        DEPLOYMENT_STATE_VALUES.contains(&token),
        "case {case:?}: {document_name} must serve Deployment$State as a DeploymentState \
         member, and {token:?} is not among {DEPLOYMENT_STATE_VALUES:?}"
    );
    assert!(
        is_a_published_deployment_state(token),
        "case {case:?}: {document_name} must serve a published DeploymentState wire value, got \
         {token:?}"
    );
}

/// The whole sequence: release a feature-flag configuration, wait for the release on
/// `Deployment$State`, then run and end one experiment on it.
#[tokio::test]
async fn an_experiment_runs_once_the_release_it_waits_on_reports_a_modelled_terminal_state() {
    // Rows differ along how the release is paced — which is what the barrier generalises
    // over — and along the form of never-defined treatment name the start behind it assigns.
    // Every strategy here declares no rollout window and no bake, so each row waits only for
    // the stages the rollout itself owes.
    let cases = [
        Case {
            label: "a release with nothing to pace, assigning a name no experiment defines",
            strategy: ("nothing to pace", 0, 100.0, "LINEAR", 0),
            never_defined: NeverDefined::Unrelated,
        },
        Case {
            label: "an exponential release, assigning the wrong case of a defined key",
            strategy: ("exponential, nothing to pace", 0, 100.0, "EXPONENTIAL", 0),
            never_defined: NeverDefined::WrongCase,
        },
        Case {
            label: "a release that grows in halves, assigning a near miss of a defined key",
            strategy: ("growth in halves", 0, 50.0, "LINEAR", 0),
            never_defined: NeverDefined::NearMiss,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let router = router();
        let application = create_application(&router, &format!("released-{index}")).await;
        let environment = create_environment(&router, &application, &format!("env-{index}")).await;
        let profile = create_flags_profile(&router, &application, &format!("flags-{index}")).await;
        host_version(
            &router,
            &application,
            &profile,
            label,
            &flag_document(),
            None,
        )
        .await;
        let strategy = create_strategy(&router, index, &case.strategy).await;

        // The client's own release, and the token it branches on before any poll.
        let started = start(&router, &application, &environment, &strategy, &profile).await;
        assert_eq!(
            started.status,
            201,
            "case {label:?}: StartDeployment expected 201, got {} / {}",
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let accepted = started.json();
        let accepted_state = text(label, "StartDeployment", &accepted, "State");
        // The token is of the deployment enum whichever stage the release is at when the
        // call answers: a strategy that paces no stage may already have finished it here,
        // and one that paces a stage is still in flight.
        assert_modelled_state(label, "StartDeployment", &accepted_state);
        let number = accepted
            .get("DeploymentNumber")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {label:?}: StartDeployment reported no DeploymentNumber: {accepted}")
            });

        // The barrier: re-read until the rollout has settled. It releases on a token of the
        // deployment enum, and what it settles on is the completed member.
        let settled = deployment_in_state(
            &router,
            label,
            &application,
            &environment,
            number,
            TERMINAL_DEPLOYMENT_STATES,
        )
        .await;
        let settled_state = text(label, "GetDeployment", &settled, "State");
        assert_modelled_state(label, "GetDeployment", &settled_state);
        assert_eq!(
            settled_state, "COMPLETE",
            "case {label:?}: a release nothing stopped settles in the completed member, got \
             {settled_state:?}"
        );
        assert_eq!(
            settled.get("PercentageComplete").and_then(Value::as_f64),
            Some(100.0),
            "case {label:?}: a completed release has reached its whole audience, got {settled}"
        );
        assert!(
            settled.get("CompletedAt").and_then(Value::as_str).is_some(),
            "case {label:?}: a completed release reports when it completed, got {settled}"
        );

        // Reading the settled deployment again reports the same document: the barrier's own
        // polling moves nothing.
        let reread = get_deployment(&router, &application, &environment, number as i32).await;
        assert_eq!(
            reread.status,
            200,
            "case {label:?}: GetDeployment expected 200, got {} / {}",
            reread.status,
            String::from_utf8_lossy(&reread.body)
        );
        assert_eq!(
            reread.json(),
            settled,
            "case {label:?}: re-reading a settled deployment must report the same document, got \
             {}",
            reread.json()
        );

        // The environment the release went into reports the OTHER form of state token, and
        // is ready to take the next release.
        assert_eq!(
            environment_state(&router, &application, &environment)
                .await
                .as_deref(),
            Some(ENVIRONMENT_READY),
            "case {label:?}: once the release settled the environment is ready for the next one"
        );

        // Everything below is what a caller does only after the barrier released.
        let scope = Scope {
            application: application.clone(),
            environment: environment.clone(),
            profile: profile.clone(),
        };
        let definition_name = format!("experiment-{index}");
        let created = create_definition(
            &router,
            &application,
            &body(
                &scope,
                &definition_name,
                vec![treatment(50.0, Some("the released flow"), flag(true))],
                treatment(50.0, Some("today's experience"), flag(false)),
            ),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {label:?}: CreateExperimentDefinition expected 201, got {} / {}",
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        let definition = created.json();
        let definition_id = id_of(label, &definition);
        let defined = defined_keys(label, &definition);
        let assigned = case.never_defined.name(&defined);
        assert!(
            !defined.contains(&assigned),
            "case {label:?}: the row must assign a name the experiment does NOT define, and \
             {assigned:?} is among {defined:?}"
        );

        // A start that assigns an entity to a treatment of no experiment is refused, and
        // issues no run number.
        let refused = start_run(
            &router,
            &application,
            &definition_id,
            &json!({ "TreatmentOverrides": assigning("entity-1", &assigned) }),
        )
        .await;
        assert_refused(label, &refused, 400, "BadRequestException");
        assert_eq!(
            refused.string("Message").as_deref(),
            Some(expected_message(&assigned, &defined).as_str()),
            "case {label:?}: expected the refusal to state the name sent and the names the \
             experiment defines, got {:?}",
            refused.string("Message")
        );
        let missing = get_run(&router, &application, &definition_id, 1).await;
        assert_eq!(
            missing.status,
            404,
            "case {label:?}: a refused start creates no run, got {} / {}",
            missing.status,
            String::from_utf8_lossy(&missing.body)
        );

        // The same start naming a treatment the experiment DOES define runs the experiment
        // on the configuration the release made live.
        let running = start_run(
            &router,
            &application,
            &definition_id,
            &json!({
                "ExposurePercentage": 50.0,
                "TreatmentOverrides": assigning("entity-1", &defined[0]),
            }),
        )
        .await;
        assert_eq!(
            running.status,
            201,
            "case {label:?}: StartExperimentRun expected 201, got {} / {}",
            running.status,
            String::from_utf8_lossy(&running.body)
        );
        let run = running.json();
        assert_eq!(
            run.get("Run").and_then(Value::as_i64),
            Some(1),
            "case {label:?}: the first run the definition issues is numbered 1, got {run}"
        );
        assert_eq!(
            member(&run, "Status"),
            Value::from("RUNNING"),
            "case {label:?}: a started run is delivering treatments, got {run}"
        );

        // Ending the run, and the second ending the experiment has no run left for.
        let stopped = stop_run(
            &router,
            &application,
            &definition_id,
            1,
            &json!({ "Result": { "ExecutiveSummary": "the released flow converted better" } }),
        )
        .await;
        assert_eq!(
            stopped.status,
            200,
            "case {label:?}: StopExperimentRun expected 200, got {} / {}",
            stopped.status,
            String::from_utf8_lossy(&stopped.body)
        );
        let ended = stopped.json();
        assert_eq!(
            member(&ended, "Status"),
            Value::from("DONE"),
            "case {label:?}: a stopped run is over, got {ended}"
        );
        assert!(
            ended.get("EndedAt").and_then(Value::as_str).is_some(),
            "case {label:?}: a stopped run reports when it ended, got {ended}"
        );

        let again = stop_run(&router, &application, &definition_id, 1, &json!({})).await;
        assert_refused(label, &again, 400, "BadRequestException");
        assert_eq!(
            again.string("Message").as_deref(),
            Some(
                format!(
                    "Experiment run 1 for experiment definition {definition_id} is not running."
                )
                .as_str()
            ),
            "case {label:?}: expected the refusal to name the run and the definition as the \
             request addressed them, got {:?}",
            again.string("Message")
        );
        let read_back = get_run(&router, &application, &definition_id, 1).await;
        assert_eq!(
            read_back.json(),
            ended,
            "case {label:?}: a refused second stop must write nothing, expected {ended}, got {}",
            read_back.json()
        );

        // The refusal did not wedge the definition: the next experiment run of it starts.
        let next = start_run(&router, &application, &definition_id, &json!({})).await;
        assert_eq!(
            next.status,
            201,
            "case {label:?}: the definition takes another run once the first ended, got {} / {}",
            next.status,
            String::from_utf8_lossy(&next.body)
        );
        assert_eq!(
            next.json().get("Run").and_then(Value::as_i64),
            Some(2),
            "case {label:?}: a run number is never reissued, got {}",
            next.json()
        );
    }
}

/// A client may also wait on the environment's own state, which is served in the OTHER form:
/// the two tokens read off one settled release are the member name for the deployment and
/// the CamelCase spelling for the environment, and neither is the other's form.
#[tokio::test]
async fn one_settled_release_reports_its_two_states_in_their_own_forms() {
    const LABEL: &str = "two forms off one release";
    let router = router();
    let application = create_application(&router, "released-forms").await;
    let environment = create_environment(&router, &application, "env-forms").await;
    let profile = create_flags_profile(&router, &application, "flags-forms").await;
    host_version(
        &router,
        &application,
        &profile,
        LABEL,
        &flag_document(),
        None,
    )
    .await;
    let strategy = create_strategy(&router, 9, &("nothing to pace", 0, 100.0, "LINEAR", 0)).await;

    let started = start(&router, &application, &environment, &strategy, &profile).await;
    assert_eq!(
        started.status,
        201,
        "case {LABEL:?}: StartDeployment expected 201, got {} / {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let number = started
        .json()
        .get("DeploymentNumber")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {LABEL:?}: StartDeployment reported no DeploymentNumber"));

    let settled = deployment_in_state(
        &router,
        LABEL,
        &application,
        &environment,
        number,
        TERMINAL_DEPLOYMENT_STATES,
    )
    .await;
    let deployment_token = text(LABEL, "GetDeployment", &settled, "State");
    let environment_token = environment_state(&router, &application, &environment)
        .await
        .unwrap_or_else(|| panic!("case {LABEL:?}: GetEnvironment reported no State"));

    assert_modelled_state(LABEL, "GetDeployment", &deployment_token);
    assert_eq!(
        environment_token, ENVIRONMENT_READY,
        "case {LABEL:?}: the environment of a settled release is ready for the next one, got \
         {environment_token:?}"
    );
    assert_ne!(
        deployment_token, environment_token,
        "case {LABEL:?}: the two enums are served in different forms, so one settled release \
         cannot report the same token for both, got {deployment_token:?}"
    );
    assert!(
        !is_a_published_deployment_state(&environment_token),
        "case {LABEL:?}: Environment$State is not served in the deployment enum's form, got \
         {environment_token:?}"
    );
}
