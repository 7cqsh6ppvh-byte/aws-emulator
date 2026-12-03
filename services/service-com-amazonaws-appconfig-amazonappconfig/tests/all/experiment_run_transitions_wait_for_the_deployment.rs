// SPDX-License-Identifier: CC0-1.0

//! An experiment-run transition waits for the deployment its environment is already
//! working on, and the stop words a run number nothing issued in its own template.
//!
//! RULE 1: an environment carries ONE deployment at a time, so a call that deploys into an
//! environment still working on one is refused with the modelled `ConflictException` (HTTP
//! 409) naming the ENVIRONMENT and the member name of the state it is in, and writes
//! nothing. A transition does not deploy by itself — it asks AppConfig to deploy the
//! configuration its run delivers — so the refusal it reads is that INNER call's, relayed:
//! the sentence followed by the clause an SDK layer states around a failed call (the service
//! that answered, the status, the code, that call's own request id and no proxy), while a
//! caller that deploys directly reads the sentence alone
//! (`crate::start_deployment_live_state_gate` pins that one). Every transition of an experiment run is delivered BY such a deployment — the
//! run's treatments are the configuration the environment serves, which is why
//! `StartExperimentRun`, `UpdateExperimentRun` and `StopExperimentRun` each carry
//! `DeploymentParameters`, "the deployment parameters for an experiment run"
//! (`smithy_query(query="doc", shape="DeploymentParameters")`), and each models
//! `ConflictException` 409 (`smithy_query(query="operation",
//! operation="StopExperimentRun")`) — so each of them is refused while the definition's
//! environment is deploying, and goes through once it is free.
//!
//! RULE 2: a `ResourceNotFoundException` message is the OPERATION's own template.
//! `StopExperimentRun` words a run number its definition never issued with the run first and
//! the definition and application as prepositional phrases — `Experiment run <run> not found
//! for experiment definition <definition> in application <application> for account
//! <account>.` — which is NOT the wording the operations that read a run use
//! (`crate::experiment_run_refusal_messages` pins theirs), so the two are asserted against
//! each other here.
//!
//! The rows span what the rules generalise over rather than one recorded call: WHICH phase of
//! its flight the deployment holding the environment is in (still rolling out, or monitoring
//! its final bake time — both are work AppConfig has not finished), WHICH transition is
//! refused and what its body carries, whether the resources are addressed by minted id or by
//! the name they were created under (both path members are `Identifier`s, documented as the
//! resource's "ID or name"), and WHICH run number addresses nothing (the next one, a far one
//! and the 32-bit upper end of `PositiveInteger`, `range min 1`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_workflow::{
    account, create_application, create_environment, create_flags_profile, deployment_in_state,
    host_version, instant_deployment_strategy, json_call, router, Answer,
    TERMINAL_DEPLOYMENT_STATES,
};
use crate::deployment_wire_fidelity::{create_strategy, Row};
use crate::experiment_definitions::Scope;
use service_common::query_error_envelope::is_request_id;
use crate::resource_tags::pct;
use crate::start_experiment_run::{
    assert_refused, create_test_definition, get_run, id_of, start_run,
};
use crate::stop_experiment_run::stop_run;

/// `PATCH .../experimentruns/{Run}/update`, this operation's modelled URI.
async fn update_run(
    router: &MultiServiceRouter,
    application: &str,
    definition: &str,
    run: i64,
    body: &Value,
) -> Answer {
    json_call(
        router,
        "PATCH",
        &format!(
            "/applications/{}/experimentdefinitions/{}/experimentruns/{run}/update",
            pct(application),
            pct(definition)
        ),
        body,
    )
    .await
}

/// `POST /applications/{ApplicationId}/environments/{EnvironmentId}/deployments`.
async fn start_deployment(
    router: &MultiServiceRouter,
    application: &str,
    environment: &str,
    profile: &str,
    strategy: &str,
) -> Answer {
    json_call(
        router,
        "POST",
        &format!("/applications/{application}/environments/{environment}/deployments"),
        &json!({
            "DeploymentStrategyId": strategy,
            "ConfigurationProfileId": profile,
            "ConfigurationVersion": "1",
        }),
    )
    .await
}

/// Which transition of an experiment run a row makes.
#[derive(Clone, Copy, Debug)]
enum Transition {
    /// A start of a run of a definition that has none in flight.
    Start,
    /// An update of the exposure the run in flight is delivering at.
    Update,
    /// A stop of the run in flight.
    Stop,
}

impl Transition {
    /// The operation's name, for the case label.
    fn operation(self) -> &'static str {
        match self {
            Self::Start => "StartExperimentRun",
            Self::Update => "UpdateExperimentRun",
            Self::Stop => "StopExperimentRun",
        }
    }

    /// Make this transition against `definition`, addressing `run` where the transition
    /// takes a run number. Each body carries `DeploymentParameters` too, because that is the
    /// member through which the caller paces the deployment the transition drives.
    async fn call(
        self,
        router: &MultiServiceRouter,
        application: &str,
        definition: &str,
        run: i64,
    ) -> Answer {
        let parameters = json!({ "Tags": { "release": "canary" } });
        match self {
            Self::Start => {
                start_run(
                    router,
                    application,
                    definition,
                    &json!({ "ExposurePercentage": 10.0, "DeploymentParameters": parameters }),
                )
                .await
            }
            Self::Update => {
                update_run(
                    router,
                    application,
                    definition,
                    run,
                    &json!({ "ExposurePercentage": 75.0, "DeploymentParameters": parameters }),
                )
                .await
            }
            Self::Stop => {
                stop_run(
                    router,
                    application,
                    definition,
                    run,
                    &json!({
                        "Result": { "ExecutiveSummary": "stopped while the environment deploys" },
                        "DeploymentParameters": parameters,
                    }),
                )
                .await
            }
        }
    }
}

/// One phase of the holding deployment's flight: the strategy criteria that put it there
/// (`crate::deployment_wire_fidelity::Row` — the case, `DeploymentDurationInMinutes`,
/// `GrowthFactor`, `GrowthType`, `FinalBakeTimeInMinutes`), the `DeploymentState` it reports
/// in that phase, and the `EnvironmentState` MEMBER NAME the refusal must name while it does.
struct Phase {
    row: Row,
    deployment_state: &'static str,
    environment_member: &'static str,
}

/// The phases a deployment holds its environment through, with criteria inside the model's
/// own bounds (`MinutesBetween0And24Hours` is `range 0..1440`, `GrowthFactor` targets
/// `Percentage`, `range 1..100`). `DEPLOYING` is the only member `EnvironmentState` has for a
/// deployment in flight, so a rollout and a bake are the same conflict.
const PHASES: &[Phase] = &[
    Phase {
        // The longest rollout the model allows, grown one percent at a time: still rolling
        // out for the whole case.
        row: ("still rolling out", 1440, 1.0, "LINEAR", 0),
        deployment_state: "DEPLOYING",
        environment_member: "DEPLOYING",
    },
    Phase {
        // No rollout window and the longest final bake: the rollout is over after its one
        // growth interval and the bake holds the deployment, in a state of its own.
        row: ("monitoring its final bake time", 0, 100.0, "LINEAR", 1440),
        deployment_state: "BAKING",
        environment_member: "DEPLOYING",
    },
];

/// The refusal AppConfig states for a call that would deploy into an environment it is still
/// working on: the environment's id and the member name of the state it is in.
fn expected_conflict(environment: &str, state_member: &str) -> String {
    format!(
        "Environment {environment} currently has a state of {state_member}. The current \
         deployment must finish before a new deployment can be started."
    )
}

/// The clause the relayed refusal carries after that sentence, up to the request id: the
/// service that answered the inner call, the status its class carries and the code it
/// answered under.
fn expected_relay_opening() -> String {
    " (Service: AmazonAppConfig; Status Code: 409; Error Code: ConflictException; Request ID: "
        .to_string()
}

/// Everything the relayed refusal must state: the inner call's sentence, then the clause
/// naming that call, whose request id is of the form a request id has and belongs to this
/// call alone. Answers the request id, so a caller can assert two calls never report one.
fn assert_relayed_conflict(case: &str, answer: &Answer, environment: &str, state_member: &str) -> String {
    let actual = message(case, answer);
    let head = format!(
        "{}{}",
        expected_conflict(environment, state_member),
        expected_relay_opening()
    );
    assert!(
        actual.starts_with(&head),
        "case {case:?}: expected the refusal to start {head:?}, got {actual:?}"
    );
    assert!(
        actual.ends_with("; Proxy: null)"),
        "case {case:?}: expected the refusal to end \"; Proxy: null)\", got {actual:?}"
    );
    let request_id = actual
        .strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix("; Proxy: null)"))
        .unwrap_or_default()
        .to_string();
    assert!(
        is_request_id(&request_id),
        "case {case:?}: expected the clause to name the relayed call by a request id, got \
         {request_id:?}"
    );
    request_id
}

/// The feature-flag document the configuration profile hosts, in the authoring form a
/// profile of the feature-flag type stores.
fn flag_document() -> Vec<u8> {
    json!({
        "version": "1",
        "flags": { "checkout-flow": { "name": "checkout-flow" } },
        "values": { "checkout-flow": { "enabled": true } },
    })
    .to_string()
    .into_bytes()
}

/// The `Message` of a refusal, or a panic carrying the body.
fn message(case: &str, answer: &Answer) -> String {
    answer.string("Message").unwrap_or_else(|| {
        panic!(
            "case {case:?}: the refusal carried no Message: {}",
            String::from_utf8_lossy(&answer.body)
        )
    })
}

/// The document `GetExperimentRun` reports for `run`, which must be there.
async fn run_document(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    definition: &str,
    run: i64,
) -> Value {
    let read = get_run(router, application, definition, run).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetExperimentRun must answer 200, got {} / {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
}

/// The scaffolding one phase needs: an application with an environment, a feature-flag
/// profile holding one hosted version, a definition whose run is in flight and a second
/// definition with nothing in flight for the start row to aim at.
struct Fixture {
    application: String,
    environment: String,
    profile: String,
    running_definition: String,
    idle_definition: String,
}

/// Build that scaffolding. Every experiment-run transition is gated by the environment, so
/// the run that the update and the stop rows address is started BEFORE any deployment is.
async fn fixture(router: &MultiServiceRouter, label: &str) -> Fixture {
    let application = create_application(router, &format!("gated-{label}")).await;
    let environment = create_environment(router, &application, &format!("env-{label}")).await;
    let profile = create_flags_profile(router, &application, &format!("flags-{label}")).await;
    host_version(
        router,
        &application,
        &profile,
        label,
        &flag_document(),
        None,
    )
    .await;
    let scope = Scope {
        application: application.clone(),
        environment: environment.clone(),
        profile: profile.clone(),
    };

    let running_name = format!("running-{label}");
    let running = create_test_definition(router, &scope, &running_name).await;
    let running_definition = id_of(&running_name, &running);
    let started = start_run(
        router,
        &application,
        &running_definition,
        &json!({ "ExposurePercentage": 25.0 }),
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {label:?}: the run the transitions address must start, got {} / {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );

    let idle_name = format!("idle-{label}");
    let idle = create_test_definition(router, &scope, &idle_name).await;
    let idle_definition = id_of(&idle_name, &idle);

    Fixture {
        application,
        environment,
        profile,
        running_definition,
        idle_definition,
    }
}

/// RULE 1: whichever phase of its flight the deployment holding the environment is in, every
/// experiment-run transition of a definition scoped to that environment is refused with the
/// environment's own conflict, and writes nothing.
#[tokio::test]
async fn an_experiment_run_transition_is_refused_while_the_environment_deploys() {
    for (index, phase) in PHASES.iter().enumerate() {
        let phase_case = phase.row.0;
        let router = router();
        let holding = fixture(&router, &format!("{index}")).await;
        let strategy = create_strategy(&router, 700 + index, &phase.row).await;

        let started = start_deployment(
            &router,
            &holding.application,
            &holding.environment,
            &holding.profile,
            &strategy,
        )
        .await;
        assert_eq!(
            started.status,
            201,
            "case {phase_case:?}: the deployment holding the environment must answer 201, got {} \
             / {}",
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let number = started
            .json()
            .get("DeploymentNumber")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {phase_case:?}: StartDeployment answered no DeploymentNumber")
            });
        // The phase after the one `StartDeployment` answers is owed by the CLOCK, so this
        // waits for the CONDITION rather than for a span.
        deployment_in_state(
            &router,
            phase_case,
            &holding.application,
            &holding.environment,
            number,
            &[phase.deployment_state],
        )
        .await;

        let before = run_document(
            &router,
            phase_case,
            &holding.application,
            &holding.running_definition,
            1,
        )
        .await;
        // Every refusal below names its own relayed call, so none of their ids repeats.
        let mut request_ids = std::collections::HashSet::new();

        for transition in [Transition::Start, Transition::Update, Transition::Stop] {
            let definition = match transition {
                // A start is aimed at the definition with nothing in flight: a definition
                // already running an experiment has a conflict of its OWN, and this row is
                // about the environment's.
                Transition::Start => &holding.idle_definition,
                _ => &holding.running_definition,
            };
            let case = format!("{phase_case} / {}", transition.operation());
            let refused = transition
                .call(&router, &holding.application, definition, 1)
                .await;
            assert_refused(&case, &refused, 409, "ConflictException");
            let request_id = assert_relayed_conflict(
                &case,
                &refused,
                &holding.environment,
                phase.environment_member,
            );
            assert!(
                request_ids.insert(request_id.clone()),
                "case {case:?}: the request id belongs to the relayed call, so no two refusals \
                 may report one, got {request_id:?} twice"
            );

            // The run the transition addressed is exactly as it was: still running, with no
            // end instant and the exposure it was started at.
            let after = run_document(
                &router,
                &case,
                &holding.application,
                &holding.running_definition,
                1,
            )
            .await;
            assert_eq!(
                after, before,
                "case {case:?}: a refused transition writes nothing, expected {before:?}, got \
                 {after:?}"
            );
            assert_eq!(
                after.get("Status").and_then(Value::as_str),
                Some("RUNNING"),
                "case {case:?}: the run must still be running, got {after:?}"
            );
            assert_eq!(
                after.get("EndedAt"),
                None,
                "case {case:?}: the run must carry no EndedAt, got {after:?}"
            );
        }

        // The refused start issued no run number either: the definition it addressed still
        // holds no run.
        let none = get_run(&router, &holding.application, &holding.idle_definition, 1).await;
        assert_refused(
            &format!("{phase_case} / the refused start"),
            &none,
            404,
            "ResourceNotFoundException",
        );
    }
}

/// RULE 1, the other side: with the environment free to take a deployment, the same
/// transitions go through — so the gate refuses a busy environment rather than the calls
/// themselves — and what they wrote reads back.
#[tokio::test]
async fn the_same_transitions_go_through_once_the_deployment_has_settled() {
    const LABEL: &str = "settled";
    let router = router();
    let free = fixture(&router, LABEL).await;
    let strategy = instant_deployment_strategy(&router, "settles-at-once").await;

    let started = start_deployment(
        &router,
        &free.application,
        &free.environment,
        &free.profile,
        &strategy,
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {LABEL:?}: the deployment must answer 201, got {} / {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let number = started
        .json()
        .get("DeploymentNumber")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {LABEL:?}: StartDeployment answered no DeploymentNumber"));
    deployment_in_state(
        &router,
        LABEL,
        &free.application,
        &free.environment,
        number,
        TERMINAL_DEPLOYMENT_STATES,
    )
    .await;

    // The update of the run in flight, then the stop of it, then a start of the next run:
    // every transition the gate refused above.
    let updated = Transition::Update
        .call(&router, &free.application, &free.running_definition, 1)
        .await;
    assert_eq!(
        updated.status,
        200,
        "case {LABEL:?}: UpdateExperimentRun must answer 200 on a free environment, got {} / {}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    assert_eq!(
        updated.json().get("ExposurePercentage").and_then(Value::as_f64),
        Some(75.0),
        "case {LABEL:?}: the update must record the exposure it raised to, got {}",
        updated.json()
    );

    let stopped = Transition::Stop
        .call(&router, &free.application, &free.running_definition, 1)
        .await;
    assert_eq!(
        stopped.status,
        200,
        "case {LABEL:?}: StopExperimentRun must answer 200 on a free environment, got {} / {}",
        stopped.status,
        String::from_utf8_lossy(&stopped.body)
    );
    let ended = stopped.json();
    assert_eq!(
        ended.get("Status").and_then(Value::as_str),
        Some("DONE"),
        "case {LABEL:?}: a stopped run is over, got {ended}"
    );
    assert!(
        ended.get("EndedAt").is_some(),
        "case {LABEL:?}: a stopped run reports when it ended, got {ended}"
    );
    // The round trip: the reader reports what the stop wrote.
    let read_back = run_document(
        &router,
        LABEL,
        &free.application,
        &free.running_definition,
        1,
    )
    .await;
    assert_eq!(
        read_back, ended,
        "case {LABEL:?}: GetExperimentRun must report the stopped run, expected {ended}, got \
         {read_back}"
    );

    let next = Transition::Start
        .call(&router, &free.application, &free.idle_definition, 1)
        .await;
    assert_eq!(
        next.status,
        201,
        "case {LABEL:?}: StartExperimentRun must answer 201 on a free environment, got {} / {}",
        next.status,
        String::from_utf8_lossy(&next.body)
    );
    assert_eq!(
        next.json().get("Run").and_then(Value::as_i64),
        Some(1),
        "case {LABEL:?}: the first run a definition issues is numbered 1, got {}",
        next.json()
    );
}

/// RULE 2: the stop of a run number the definition never issued is 404
/// `ResourceNotFoundException` worded in `StopExperimentRun`'s own template, whichever form
/// addresses the resources and whichever number addresses nothing — and that wording is not
/// the one the operations that READ a run use for the same lookup.
#[tokio::test]
async fn the_stop_words_an_unissued_run_number_in_its_own_template() {
    const LABEL: &str = "unissued";
    let router = router();
    let holding = fixture(&router, LABEL).await;
    let account = account();
    let application_name = format!("gated-{LABEL}");
    let definition_name = format!("running-{LABEL}");

    // The positive control: the number the start DID issue addresses a run, so the rows
    // below exercise the failing lookup and nothing else.
    let found = get_run(
        &router,
        &holding.application,
        &holding.running_definition,
        1,
    )
    .await;
    assert_eq!(
        found.status,
        200,
        "the run the start issued must be found, got {} / {}",
        found.status,
        String::from_utf8_lossy(&found.body)
    );

    for run in [2_i64, 10_000, i64::from(i32::MAX)] {
        for (shape, application, definition) in [
            (
                "both addressed by minted id",
                holding.application.clone(),
                holding.running_definition.clone(),
            ),
            (
                "the definition addressed by name",
                holding.application.clone(),
                definition_name.clone(),
            ),
            (
                "the application addressed by name",
                application_name.clone(),
                holding.running_definition.clone(),
            ),
            (
                "both addressed by name",
                application_name.clone(),
                definition_name.clone(),
            ),
        ] {
            let case = format!("StopExperimentRun with {shape} and run {run}");
            let refused = stop_run(&router, &application, &definition, run, &json!({})).await;
            assert_refused(&case, &refused, 404, "ResourceNotFoundException");
            let expected = format!(
                "Experiment run {run} not found for experiment definition {definition} in \
                 application {application} for account {account}."
            );
            let actual = message(&case, &refused);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );

            // The same lookup made by a READER is worded differently, so neither operation
            // borrows the other's template.
            let read = get_run(&router, &application, &definition, run).await;
            assert_refused(&case, &read, 404, "ResourceNotFoundException");
            let reader = message(&case, &read);
            assert_ne!(
                reader, actual,
                "case {case:?}: the stop and the read word this lookup differently, got \
                 {reader:?} from both"
            );
            assert!(
                !actual.contains("could not be found"),
                "case {case:?}: the stop's template says `not found`, got {actual:?}"
            );
        }
    }
}
