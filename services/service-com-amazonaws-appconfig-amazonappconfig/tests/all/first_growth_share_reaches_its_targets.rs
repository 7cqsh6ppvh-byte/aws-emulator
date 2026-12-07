// SPDX-License-Identifier: CC0-1.0

//! EVERY interval of a paced rollout has a share of targets that received the configuration
//! during it — the FIRST interval included — so a rollout under way is observable, and
//! stoppable, from seconds after it began rather than only after a whole interval of the
//! declared window has run out.
//!
//! RULE: a strategy's `GrowthFactor` is "the percentage of targets that received a deployed
//! configuration during each interval" and a deployment's `PercentageComplete` is "the
//! percentage of targets for which the deployment is available"
//! (`smithy_query(query="shape", shape="DeploymentStrategy")`,
//! `smithy_query(query="doc", shape="Deployment", member="PercentageComplete")`), so each
//! interval of the rollout window has its own share and that share has RECEIVED the
//! configuration during that interval: within seconds of a rollout beginning the share its
//! growth factor names is available — a value inside the `Percentage` range the member
//! targets, `@range min 1 max 100` — and in force for exactly that share of the targets,
//! while the rollout still lasts the `DeploymentDurationInMinutes` the deployment reports.
//! The share the deployment reports and the share its readers serve at are the same one, so
//! a fleet reading while the rollout is part-way through is SPLIT between the two versions.
//!
//! The start itself is not one of those instants: reaching a share of the targets is a
//! transition AppConfig performs AFTER the call that asked for the deployment, which answers
//! `DEPLOYING` with no target reached — that is what the recorded service answers — and the
//! first share follows it one owed transition later.
//!
//! The rows differ along what the rule generalises over: both `GrowthType` values, growth
//! factors from the smallest the model admits to the largest and a fractional one, and
//! declared windows at both published bounds of `MinutesBetween0And24Hours` (`range
//! 0..1440`) and between them — so the rows cover rollouts whose first interval is minutes
//! long and ones whose intervals are shorter than the span the first share is owed at.
//!
//! Nothing here waits a declared window out: the record rows are read at instants this file
//! names, and the leg that goes over the wire polls for the CONDITION — a share strictly
//! between the two ends — rather than for a span.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_appconfig_amazonappconfig::state::{
    self, Deployment, DeploymentStrategy, RolloutBucket,
};

use crate::appconfig_workflow::{
    create_application, create_environment, create_profile, deployment_in_state, host_version,
    instant_deployment_strategy, json_call, new_deployment, router_on, send, Answer,
    TERMINAL_DEPLOYMENT_STATES,
};
use crate::deployment_wire_fidelity::{create_strategy, Row};

/// How soon after a rollout begins its first share must be available: a ceiling on the
/// OWED transition, not a span this file waits for — nothing here sleeps for it and the
/// record rows read the schedule at instants of their own.
const PROMPTLY: Duration = Duration::from_secs(5);

/// How far two percentages may differ and still be the same share: the share is a float.
const SHARE_SLACK: f32 = 0.01;

/// How far two spans may differ and still be the same one: a window divided across its
/// growth steps is truncated to whole nanoseconds.
const SPAN_SLACK: Duration = Duration::from_millis(1);

/// The percentage points each row's targets are probed at: both ends of the range a
/// target's position can hold, and points below, at and above the shares the rows pass
/// through.
const PROBES: &[f32] = &[0.0, 0.5, 0.9, 1.0, 9.9, 10.0, 19.9, 20.0, 33.2, 50.0, 99.9];

/// One paced rollout: how its strategy grows, the window and bake it declares, and the
/// cumulative share its FIRST growth interval receives.
///
/// The first share is the model's own formula for the growth type rather than this
/// emulator's: `LINEAR` "deploys the configuration to the targets at a constant rate" and
/// `EXPONENTIAL` "grows the deployment following the equation `G*(2^N)`"
/// (`smithy_query(query="shape", shape="GrowthType")`), and at interval `N = 0` both are
/// the growth factor itself.
struct Paced {
    case: &'static str,
    growth_type: &'static str,
    growth_factor: f32,
    window_in_minutes: i32,
    bake_in_minutes: i32,
    first_share: f32,
}

/// The rows: both growth types, growth factors at both published bounds of `Percentage`
/// plus a fractional one, and windows at both published bounds of the declared duration and
/// between them.
const PACED: &[Paced] = &[
    Paced {
        case: "a fifth of the fleet per interval over five minutes",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 20.0,
        window_in_minutes: 5,
        bake_in_minutes: 0,
        first_share: 20.0,
    },
    Paced {
        case: "the smallest growth factor the model allows, over the longest window",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 1.0,
        window_in_minutes: 1440,
        bake_in_minutes: 0,
        first_share: 1.0,
    },
    Paced {
        case: "the smallest growth factor over the shortest window, in intervals shorter \
               than one owed transition",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 1.0,
        window_in_minutes: 1,
        bake_in_minutes: 0,
        first_share: 1.0,
    },
    Paced {
        case: "a fractional share per interval over ten minutes, with a bake after it",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 33.3,
        window_in_minutes: 10,
        bake_in_minutes: 10,
        first_share: 33.3,
    },
    Paced {
        case: "the largest growth factor the model allows, over a declared window",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 100.0,
        window_in_minutes: 5,
        bake_in_minutes: 0,
        first_share: 100.0,
    },
    Paced {
        case: "an exponential canary over twenty minutes",
        growth_type: state::GROWTH_EXPONENTIAL,
        growth_factor: 10.0,
        window_in_minutes: 20,
        bake_in_minutes: 0,
        first_share: 10.0,
    },
    Paced {
        case: "an exponential canary over the shortest window",
        growth_type: state::GROWTH_EXPONENTIAL,
        growth_factor: 25.0,
        window_in_minutes: 1,
        bake_in_minutes: 0,
        first_share: 25.0,
    },
];

/// A strategy record as `CreateDeploymentStrategy` stores one, with the pacing a row
/// declares.
fn strategy(row: &Paced) -> DeploymentStrategy {
    DeploymentStrategy {
        id: "first01".to_string(),
        name: "first".to_string(),
        description: None,
        deployment_duration_in_minutes: row.window_in_minutes,
        growth_type: row.growth_type.to_string(),
        growth_factor: row.growth_factor,
        final_bake_time_in_minutes: row.bake_in_minutes,
        replicate_to: state::REPLICATE_TO_NONE.to_string(),
        tags: HashMap::new(),
    }
}

/// RULE, against the state records: a paced rollout is available to the share its first
/// growth interval receives within [`PROMPTLY`] of beginning — a share inside the modelled
/// `Percentage` range and in force for exactly the targets below it — while the window it
/// is paced over keeps the length the deployment reports.
#[test]
fn the_first_growth_interval_reaches_its_share_of_the_targets() {
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);

    for row in PACED {
        let case = row.case;
        let paced_by = strategy(row);
        let window = state::rollout_window(row.window_in_minutes);

        // The call that asked for the deployment answers before any target was reached:
        // reaching one is AppConfig's own later transition.
        let at_start = Deployment::start(new_deployment(), &paced_by, started_at);
        assert_eq!(
            at_start.percentage_complete, 0.0,
            "case {case:?}: the instant the deployment was asked for has reached no target, \
             got {}",
            at_start.percentage_complete
        );

        // And within one owed transition of that instant, the first interval's share has
        // received the configuration.
        let mut promptly = Deployment::start(new_deployment(), &paced_by, started_at);
        promptly.materialize(started_at + PROMPTLY);
        let reached = promptly.percentage_complete;
        assert!(
            reached >= row.first_share - SHARE_SLACK,
            "case {case:?}: {PROMPTLY:?} into the rollout at least the {}% its first \
             interval receives is available, got {reached}",
            row.first_share
        );
        assert!(
            (1.0..=100.0).contains(&reached),
            "case {case:?}: a rollout under way reports a share inside the modelled \
             Percentage range 1..100, got {reached}"
        );
        // An interval longer than that span has nothing but its own share due yet, so the
        // share is EXACTLY the first one.
        let interval = promptly.growth_interval();
        if interval > PROMPTLY {
            assert!(
                (reached - row.first_share).abs() < SHARE_SLACK,
                "case {case:?}: an interval of {interval:?} has only its own share due \
                 {PROMPTLY:?} in, expected {}%, got {reached}",
                row.first_share
            );
        }

        // The share is a SERVING decision: the targets below it hold this deployment's
        // configuration and the others still hold the one that preceded it.
        for probe in PROBES {
            let target = RolloutBucket::at_percentile(f64::from(*probe));
            let expected = *probe < reached;
            assert_eq!(
                promptly.serves_the_configuration_to(target),
                expected,
                "case {case:?}: with {reached}% of the targets reached, the target at \
                 {probe}% expected served={expected}, got served={}",
                promptly.serves_the_configuration_to(target)
            );
        }

        // None of which shortens the rollout: it still lasts the window the strategy
        // declares, and every target is reached at the end of it and not before.
        let rollout = promptly.rollout_duration();
        assert!(
            rollout.abs_diff(window) < SPAN_SLACK * 100,
            "case {case:?}: a rollout lasts the window its strategy declares, {window:?}, \
             got {rollout:?}"
        );
        let mut just_before_the_end = Deployment::start(new_deployment(), &paced_by, started_at);
        just_before_the_end.materialize(started_at + window - SPAN_SLACK);
        assert_eq!(
            just_before_the_end.state,
            state::DEPLOYMENT_DEPLOYING,
            "case {case:?}: a rollout is still under way until its declared window is over, \
             got {:?} at {}% just before it",
            just_before_the_end.state,
            just_before_the_end.percentage_complete
        );
        let mut at_the_end = Deployment::start(new_deployment(), &paced_by, started_at);
        at_the_end.materialize(started_at + window + SPAN_SLACK);
        assert!(
            (at_the_end.percentage_complete - 100.0).abs() < SHARE_SLACK,
            "case {case:?}: at the end of its declared window the rollout has reached every \
             target, got {}",
            at_the_end.percentage_complete
        );
    }
}

/// The two hosted versions the wire leg deploys, told apart by their bytes.
const PREVIOUS: &[u8] = br#"{"tier":"one"}"#;
/// See [`PREVIOUS`].
const NEW: &[u8] = br#"{"tier":"two"}"#;

/// The strategy the wire leg paces its rollout with: a fifth of the fleet per interval over
/// five minutes, with no bake after it.
const WINDOW_IN_MINUTES: i32 = 5;
/// See [`WINDOW_IN_MINUTES`].
const GROWTH_FACTOR: f64 = 20.0;

/// How many clients read the configuration in each sweep.
///
/// A client's place in the rollout follows from its `ClientId` and nothing else, so this is
/// the same fleet on every run; enough of them that a fifth of the fleet holds clients on
/// both sides of the share.
const CLIENTS: usize = 40;

/// How long the wire leg looks for the partial rollout before giving up, and how often it
/// looks again.
///
/// A generous ceiling on the WAIT rather than a statement about when the share falls due: a
/// rollout that has not reached its first share by here is one nothing is advancing.
const OBSERVED_BY: Duration = Duration::from_secs(60);
/// See [`OBSERVED_BY`].
const LOOK_AGAIN_EVERY: Duration = Duration::from_millis(50);

/// RULE over the wire, end to end: a client that starts a gradual rollout and polls
/// `GetDeployment` sees a share strictly between the two ends while the deployment is still
/// `DEPLOYING`, the fleet reading at that moment is SPLIT between the two versions, and the
/// stop that then arrives mid-rollout withdraws the new version from every client — which
/// is the partial state a progressive-delivery client exists to act on.
#[tokio::test]
async fn a_gradual_rollout_is_observable_and_stoppable_while_it_is_partial() {
    let case = "a fifth of the fleet per interval over five minutes";
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let application = create_application(&router, "gradual-rollout").await;
    let environment = create_environment(&router, &application, "production").await;
    let profile = create_profile(&router, &application, "flags").await;
    host_version(&router, &application, &profile, case, PREVIOUS, None).await;
    host_version(&router, &application, &profile, case, NEW, None).await;

    // The previous version goes out with a strategy that paces nothing, so the whole fleet
    // holds it before the gradual rollout starts.
    let instant = instant_deployment_strategy(&router, "instant").await;
    let seeded = start_deployment(&router, case, &application, &environment, &profile, &instant, "1")
        .await;
    deployment_in_state(
        &router,
        case,
        &application,
        &environment,
        seeded,
        &["COMPLETE"],
    )
    .await;
    let before = sweep(&router, case, &application, &environment, &profile).await;
    assert_eq!(
        before, 0,
        "case {case:?}: before the rollout every client is on the previous version, {before} \
         of {CLIENTS} were not"
    );

    // The new version then rolls out gradually. The start's own answer reports the phase
    // AppConfig has reached: rolling out, with no target reached yet.
    let criteria: Row = (case, WINDOW_IN_MINUTES, GROWTH_FACTOR, "LINEAR", 0);
    let gradual = create_strategy(&router, 0, &criteria).await;
    let started = start_deployment_answer(
        &router,
        &application,
        &environment,
        &profile,
        &gradual,
        "2",
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: StartDeployment must answer 201, got {} / {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let number = started.json()["DeploymentNumber"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: StartDeployment answered no DeploymentNumber"));
    assert_eq!(
        started.json()["PercentageComplete"].as_f64(),
        Some(0.0),
        "case {case:?}: the start answers before the rollout reached a target, got {}",
        started.json()
    );

    // The first share is AppConfig's own transition, so the client polls for it — and what
    // it finds is a share strictly between the two ends, at least the growth factor's.
    let partial = partial_share(&router, case, &application, &environment, number).await;
    assert!(
        partial >= GROWTH_FACTOR - f64::from(SHARE_SLACK),
        "case {case:?}: the first interval of the window receives {GROWTH_FACTOR}% of the \
         targets, got {partial}"
    );
    assert!(
        partial < 100.0,
        "case {case:?}: a rollout paced over a five-minute window is still short of every \
         target, got {partial}"
    );

    // And that share is what the fleet is served at: both versions are in service.
    let on_new = sweep(&router, case, &application, &environment, &profile).await;
    assert!(
        on_new > 0 && on_new < CLIENTS,
        "case {case:?}: a rollout at {partial}% of its targets must leave BOTH versions in \
         service, got {on_new} of {CLIENTS} on the new version"
    );

    // The stop then arrives mid-rollout and withdraws the new version from everybody.
    let stopped = send(
        &router,
        "DELETE",
        &format!(
            "/applications/{application}/environments/{environment}/deployments/{number}"
        ),
        "application/json",
        Vec::new(),
        &[],
    )
    .await;
    assert_eq!(
        stopped.status,
        202,
        "case {case:?}: StopDeployment must answer 202, got {} / {}",
        stopped.status,
        String::from_utf8_lossy(&stopped.body)
    );
    let document = stopped.json();
    assert_eq!(
        document["State"],
        json!("ROLLED_BACK"),
        "case {case:?}: a stop of a rollout under way answers it rolled back, got {document}"
    );
    assert_eq!(
        document["PercentageComplete"].as_f64(),
        Some(0.0),
        "case {case:?}: a withdrawn deployment is available to no target, got {document}"
    );
    let newest = document["EventLog"][0]["EventType"].clone();
    assert_eq!(
        newest,
        json!("ROLLBACK_COMPLETED"),
        "case {case:?}: the newest event of a stopped rollout is its rollback, got {document}"
    );
    let after = sweep(&router, case, &application, &environment, &profile).await;
    assert_eq!(
        after, 0,
        "case {case:?}: every client must be back on the previous version, {after} of \
         {CLIENTS} were not"
    );

    // A second stop is refused, naming the state the deployment is now in.
    let refused = send(
        &router,
        "DELETE",
        &format!(
            "/applications/{application}/environments/{environment}/deployments/{number}"
        ),
        "application/json",
        Vec::new(),
        &[],
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "case {case:?}: a stop of a deployment already rolled back is refused 400, got {} / {}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert!(
        refused.error_code().contains("BadRequestException"),
        "case {case:?}: expected BadRequestException, got {:?}",
        refused.error_code()
    );
    let expected = format!(
        "Deployment {number} for App {application} and Environment {environment} cannot be \
         stopped, it has a status of ROLLED_BACK."
    );
    assert_eq!(
        refused.string("Message").unwrap_or_default(),
        expected,
        "case {case:?}: expected the refusal {expected:?}, got {:?}",
        refused.string("Message")
    );
}

/// Poll `GetDeployment` until the rollout reports a share strictly between the two ends, and
/// answer that share.
///
/// The share is owed by the CLOCK, so this waits for the CONDITION: it re-reads until the
/// rollout is partial instead of sleeping for a span, and fails the case — naming the last
/// share and state it read — when it never is. The deployment is asserted to be still in
/// flight on every pass, so a rollout that collapsed to a terminal state is reported as
/// that rather than as a timeout.
async fn partial_share(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    number: i64,
) -> f64 {
    let deadline = Instant::now() + OBSERVED_BY;
    loop {
        let read = json_call(
            router,
            "GET",
            &format!(
                "/applications/{application}/environments/{environment}/deployments/{number}"
            ),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetDeployment must answer 200, got {} / {}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let state = read.string("State").unwrap_or_default();
        assert!(
            !TERMINAL_DEPLOYMENT_STATES.contains(&state.as_str()),
            "case {case:?}: a rollout paced over {WINDOW_IN_MINUTES} minutes must still be \
             under way while it is watched, got {state:?} in {}",
            read.json()
        );
        let share = read.json()["PercentageComplete"]
            .as_f64()
            .unwrap_or_default();
        if share > 0.0 && share < 100.0 {
            return share;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: no share strictly between the two ends was ever reported within \
             {}s; the last was {share} in state {state:?}",
            OBSERVED_BY.as_secs()
        );
        tokio::time::sleep(LOOK_AGAIN_EVERY).await;
    }
}

/// Read the configuration once for each of [`CLIENTS`] clients and answer how many were
/// served the NEW version's bytes.
///
/// `ClientId` is what AppConfig places a target by — it "enables AppConfig to deploy the
/// configuration in intervals, as defined in the deployment strategy"
/// (`smithy_query(query="doc", shape="GetConfigurationRequest", member="ClientId")`) — so
/// each client here is one target of the rollout.
async fn sweep(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    profile: &str,
) -> usize {
    let mut on_new = 0;
    for client in 0..CLIENTS {
        let read = send(
            router,
            "GET",
            &format!(
                "/applications/{application}/environments/{environment}/configurations/{profile}\
                 ?client_id=client-{client:04}"
            ),
            "application/json",
            Vec::new(),
            &[],
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetConfiguration for client-{client:04} must answer 200, got {} / {}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let served = read.body.as_ref();
        assert!(
            served == NEW || served == PREVIOUS,
            "case {case:?}: client-{client:04} must be served one of the two deployed \
             versions' exact bytes, got {:?}",
            String::from_utf8_lossy(served)
        );
        if served == NEW {
            on_new += 1;
        }
    }
    on_new
}

/// `StartDeployment` of one hosted version, whatever it answers.
async fn start_deployment_answer(
    router: &MultiServiceRouter,
    application: &str,
    environment: &str,
    profile: &str,
    strategy_id: &str,
    version: &str,
) -> Answer {
    json_call(
        router,
        "POST",
        &format!("/applications/{application}/environments/{environment}/deployments"),
        &json!({
            "DeploymentStrategyId": strategy_id,
            "ConfigurationProfileId": profile,
            "ConfigurationVersion": version,
        }),
    )
    .await
}

/// `StartDeployment`, asserted to answer 201, as the deployment number it minted.
async fn start_deployment(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    profile: &str,
    strategy_id: &str,
    version: &str,
) -> i64 {
    let answer = start_deployment_answer(
        router,
        application,
        environment,
        profile,
        strategy_id,
        version,
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "case {case:?}: StartDeployment({version}) must answer 201, got {} / {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    answer.json()["DeploymentNumber"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: StartDeployment answered no DeploymentNumber"))
}
