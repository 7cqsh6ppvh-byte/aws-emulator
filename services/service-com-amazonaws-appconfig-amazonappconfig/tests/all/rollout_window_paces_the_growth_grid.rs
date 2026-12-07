// SPDX-License-Identifier: CC0-1.0

//! The WINDOW a deployment strategy declares is the window its rollout is paced over, and
//! the growth grid is spread across it — so every share between the first growth step and
//! the last is in service for one interval of that window, and not for a span of the
//! emulator's choosing.
//!
//! RULE: `DeploymentDurationInMinutes` is the "total amount of time for a deployment to
//! last" and `GrowthFactor` is "the percentage of targets to receive a deployed
//! configuration during each interval"
//! (`smithy_query(query="shape",shape="DeploymentStrategy")`), so a rollout lasts the window
//! its strategy declares and ONE growth interval is that window divided across the steps its
//! growth type takes to reach every target — `LINEAR` adding the factor per step and
//! `EXPONENTIAL` reaching `G*(2^N)` at step `N`, both capped at every target
//! (`smithy_query(query="doc",shape="CreateDeploymentStrategyRequest",member="GrowthType")`).
//! AppConfig's own published strategies state that division in their names: 50% linear
//! across a one-minute window is `Linear50PercentEvery30Seconds` and 20% linear across a
//! 30-minute window is `Linear20PercentEvery6Minutes`. The share a rollout has reached is
//! what the data plane serves — `PercentageComplete` is "the percentage of targets for which
//! the deployment is available"
//! (`smithy_query(query="doc",shape="Deployment",member="PercentageComplete")`) — so while a
//! rollout is part-way through its declared window, that share of the consumers is served
//! the new version's exact bytes and the rest the previous version's, and the fleet converges
//! only when the window is over.
//!
//! The rows span what the rule generalises over: both `GrowthType` values, growth factors
//! that take a different number of steps (including both published bounds of `Percentage`,
//! `range 1..100`, and a fractional one), and declared windows across the range of
//! `MinutesBetween0And24Hours` (`range 0..1440`) — both published bounds and values between
//! them — plus the whole published catalogue of predefined strategies, whose own names say
//! what their interval must be. The last test drives the rule over HTTP: a rollout paced
//! over its declared window is read at each share it passes through, and the fleet is split
//! while it is.
//!
//! Nothing here waits a declared window out: a growth interval falls due at an instant, so
//! the in-process rows read the records at those instants and the HTTP test drives the clock
//! they are measured on (`crate::appconfig_workflow::bring_the_schedule_forward`) and then
//! waits for the CONDITION each share makes true.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_appconfig_amazonappconfig::state::{
    self, Deployment, DeploymentStrategy, RolloutBucket, PREDEFINED_DEPLOYMENT_STRATEGIES,
};

use crate::appconfig_workflow::{
    bring_the_schedule_forward, create_application, create_environment, create_profile,
    deployment_in_state, json_call, new_deployment, router_on, send, Answer,
};
use crate::deployment_wire_fidelity::{create_strategy, event_log, event_types, member, Row};

/// How far two spans or percentages may differ and still be the same one: a window divided
/// across its steps is truncated to whole nanoseconds, and the percentages are floats.
const SLACK: Duration = Duration::from_millis(1);
/// See [`SLACK`].
const PERCENTAGE_SLACK: f32 = 0.01;

/// A strategy record as `CreateDeploymentStrategy` stores one, with the pacing a row
/// declares.
fn strategy(
    growth_type: &str,
    growth_factor: f32,
    window_in_minutes: i32,
    bake_in_minutes: i32,
) -> DeploymentStrategy {
    DeploymentStrategy {
        id: "pace001".to_string(),
        name: "paced".to_string(),
        description: None,
        deployment_duration_in_minutes: window_in_minutes,
        growth_type: growth_type.to_string(),
        growth_factor,
        final_bake_time_in_minutes: bake_in_minutes,
        replicate_to: state::REPLICATE_TO_NONE.to_string(),
        tags: HashMap::new(),
    }
}

/// One paced rollout: how its strategy grows, the window it declares, and the cumulative
/// shares of the targets its growth reaches.
///
/// The grid is the model's own formula for the growth type rather than this emulator's, so a
/// row states the schedule its window is divided across instead of reading it back from the
/// code under test.
struct Paced {
    case: &'static str,
    growth_type: &'static str,
    growth_factor: f32,
    window_in_minutes: i32,
    bake_in_minutes: i32,
    grid: &'static [f32],
}

/// The rows: both growth types, growth factors from the smallest the model allows to the
/// largest, a fractional one, and declared windows at both published bounds and between
/// them.
const PACED: &[Paced] = &[
    Paced {
        case: "the exponential canary over four minutes",
        growth_type: state::GROWTH_EXPONENTIAL,
        growth_factor: 10.0,
        window_in_minutes: 4,
        bake_in_minutes: 0,
        grid: &[10.0, 20.0, 40.0, 80.0, 100.0],
    },
    Paced {
        case: "a tenth of the fleet per interval over four minutes",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 10.0,
        window_in_minutes: 4,
        bake_in_minutes: 0,
        grid: &[
            10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0,
        ],
    },
    Paced {
        case: "half the fleet per interval over the shortest window the model allows",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 50.0,
        window_in_minutes: 1,
        bake_in_minutes: 0,
        grid: &[50.0, 100.0],
    },
    Paced {
        case: "a fractional share per interval over ten minutes, with a bake after it",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 33.3,
        window_in_minutes: 10,
        bake_in_minutes: 10,
        grid: &[33.3, 66.6, 99.9, 100.0],
    },
    Paced {
        case: "the smallest growth factor the model allows, doubling over an hour",
        growth_type: state::GROWTH_EXPONENTIAL,
        growth_factor: 1.0,
        window_in_minutes: 60,
        bake_in_minutes: 0,
        grid: &[1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 100.0],
    },
    Paced {
        case: "the largest growth factor over the longest window the model allows",
        growth_type: state::GROWTH_LINEAR,
        growth_factor: 100.0,
        window_in_minutes: 1440,
        bake_in_minutes: 0,
        grid: &[100.0],
    },
];

/// RULE: one growth interval is the declared window divided across the growth grid, so the
/// rollout lasts exactly the window the strategy declares and each share it passes through
/// is the share in force for one whole interval of it.
#[test]
fn a_rollout_is_paced_over_the_window_its_strategy_declares() {
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);

    for row in PACED {
        let case = row.case;
        let paced_by = strategy(
            row.growth_type,
            row.growth_factor,
            row.window_in_minutes,
            row.bake_in_minutes,
        );
        let deployment = Deployment::start(new_deployment(), &paced_by, started_at);
        let window = state::rollout_window(row.window_in_minutes);
        let steps = u32::try_from(row.grid.len()).expect("a grid length fits");

        let interval = deployment.growth_interval();
        let expected = window / steps;
        assert!(
            interval.abs_diff(expected) < SLACK,
            "case {case:?}: one growth interval of a {} minute window across {} steps must be \
             {expected:?}, got {interval:?}",
            row.window_in_minutes,
            row.grid.len()
        );
        let rollout = deployment.rollout_duration();
        assert!(
            rollout.abs_diff(window) < SLACK * steps,
            "case {case:?}: a rollout lasts the window its strategy declares, {window:?}, got \
             {rollout:?}"
        );

        // Each interval's share RECEIVES the configuration during that interval, one owed
        // transition's span into it (`state::STAGE_DURATION`, or the whole interval when the
        // window is divided more finely), and stands until the next interval's share falls
        // due — which is what makes a partial rollout observable for as long as the declared
        // window gives it, the FIRST share included.
        let settles_after = state::STAGE_DURATION.min(interval);
        for (step, reached) in row.grid.iter().enumerate() {
            let index = u32::try_from(step).expect("a step index fits");
            let due = started_at + interval * index + settles_after;
            let before = *row.grid.get(step.wrapping_sub(1)).unwrap_or(&0.0);

            let mut just_before = Deployment::start(new_deployment(), &paced_by, started_at);
            just_before.materialize(due - SLACK);
            assert!(
                (just_before.percentage_complete - before).abs() < PERCENTAGE_SLACK,
                "case {case:?} step {step}: just before this interval's share fell due the \
                 rollout had reached {before}% of its targets, got {}",
                just_before.percentage_complete
            );

            let mut at_the_step = Deployment::start(new_deployment(), &paced_by, started_at);
            at_the_step.materialize(due + SLACK);
            assert!(
                (at_the_step.percentage_complete - reached).abs() < PERCENTAGE_SLACK,
                "case {case:?} step {step}: inside this interval the rollout must have \
                 reached {reached}% of its targets, got {}",
                at_the_step.percentage_complete
            );

            // And the share is a SERVING decision: a target below it is served this
            // deployment's configuration and one at or above it is not, so a rollout
            // part-way through is partial in what consumers receive.
            if *reached < 100.0 {
                let inside = RolloutBucket::at_percentile(f64::from(reached / 2.0));
                let outside = RolloutBucket::at_percentile(f64::from(*reached));
                assert!(
                    at_the_step.serves_the_configuration_to(inside),
                    "case {case:?} step {step}: a target at {}% must be served by a rollout \
                     that has reached {reached}%",
                    reached / 2.0
                );
                assert!(
                    !at_the_step.serves_the_configuration_to(outside),
                    "case {case:?} step {step}: a target at {reached}% is not inside the \
                     {reached}% the rollout has reached"
                );
            }
        }

        // Half way through the declared window the rollout is half way through its grid, and
        // still short of every target whenever it takes more than one interval.
        let mut half_way = Deployment::start(new_deployment(), &paced_by, started_at);
        half_way.materialize(started_at + window / 2);
        if row.grid.len() > 1 {
            assert!(
                half_way.percentage_complete > 0.0 && half_way.percentage_complete < 100.0,
                "case {case:?}: half way through its declared window a rollout of {} intervals \
                 has reached part of its targets, got {}",
                row.grid.len(),
                half_way.percentage_complete
            );
        }

        // At the end of the window every target has been reached, and not before it.
        let mut at_the_end = Deployment::start(new_deployment(), &paced_by, started_at);
        at_the_end.materialize(started_at + window + SLACK);
        assert!(
            (at_the_end.percentage_complete - 100.0).abs() < PERCENTAGE_SLACK,
            "case {case:?}: at the end of its declared window the rollout has reached every \
             target, got {}",
            at_the_end.percentage_complete
        );
    }
}

/// A strategy that declares NO rollout window has no window to divide: its rollout is one
/// owed transition, so it takes one stage span when the strategy paces a stage at all and no
/// time when it paces none.
#[test]
fn a_strategy_that_declares_no_window_paces_its_rollout_as_one_owed_transition() {
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    // The rows are the two strategies the other published bound of
    // `MinutesBetween0And24Hours` admits: no window with a bake to monitor afterwards, and
    // no window and nothing to monitor either.
    let rows: [(&str, i32, Duration); 2] = [
        (
            "no window, but a bake to monitor afterwards",
            10,
            state::STAGE_DURATION,
        ),
        ("neither a window nor a bake", 0, Duration::ZERO),
    ];

    for (case, bake_in_minutes, expected) in rows {
        let paced_by = strategy(state::GROWTH_LINEAR, 100.0, 0, bake_in_minutes);
        let deployment = Deployment::start(new_deployment(), &paced_by, started_at);
        assert_eq!(
            deployment.growth_interval(),
            expected,
            "case {case:?}: expected a growth interval of {expected:?}, got {:?}",
            deployment.growth_interval()
        );
        assert_eq!(
            deployment.rollout_duration(),
            expected,
            "case {case:?}: a rollout of one interval lasts that interval, expected \
             {expected:?}, got {:?}",
            deployment.rollout_duration()
        );
    }
}

/// The published interval of one predefined strategy: what the AWS AppConfig User Guide's
/// "Predefined deployment strategies" table, and the strategy's own name, say its growth
/// steps are spaced by. `None` for a strategy that declares no rollout window, which has no
/// window to divide.
///
/// Written out by hand from that published table rather than from the code under test, and it
/// covers the WHOLE catalogue (`state::PREDEFINED_DEPLOYMENT_STRATEGIES`).
fn published_interval(id: &str) -> Option<Duration> {
    match id {
        // 10 minutes of bake, no rollout window: nothing to divide.
        "AppConfig.AllAtOnce" => None,
        // The name states the cadence: 50% of the targets every 30 seconds.
        "AppConfig.Linear50PercentEvery30Seconds" => Some(Duration::from_secs(30)),
        // A 10% canary doubling to every target over 20 minutes: 10, 20, 40, 80, 100 — five
        // steps, so four minutes apart.
        "AppConfig.Canary10Percent20Minutes" => Some(Duration::from_secs(4 * 60)),
        // The name states this one too: 20% of the targets every 6 minutes.
        "AppConfig.Linear20PercentEvery6Minutes" => Some(Duration::from_secs(6 * 60)),
        other => panic!(
            "the predefined strategy {other:?} has no published interval in this table; add \
             it from the published catalogue"
        ),
    }
}

/// RULE over the published catalogue: a predefined strategy's growth interval is the cadence
/// its own published name states, which is its declared window divided across its grid.
#[test]
fn the_predefined_strategies_are_paced_at_the_cadence_their_names_state() {
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);

    for predefined in PREDEFINED_DEPLOYMENT_STRATEGIES {
        let case = predefined.id;
        let paced_by: DeploymentStrategy = predefined.into();
        let deployment = Deployment::start(new_deployment(), &paced_by, started_at);
        let interval = deployment.growth_interval();

        match published_interval(predefined.id) {
            Some(published) => {
                assert!(
                    interval.abs_diff(published) < SLACK,
                    "case {case:?}: the published strategy's growth interval is {published:?}, \
                     got {interval:?}"
                );
                let window = state::rollout_window(predefined.deployment_duration_in_minutes);
                assert!(
                    deployment.rollout_duration().abs_diff(window) < SLACK,
                    "case {case:?}: its rollout lasts the {} minutes it declares, got {:?}",
                    predefined.deployment_duration_in_minutes,
                    deployment.rollout_duration()
                );
            }
            None => {
                assert_eq!(
                    interval,
                    state::STAGE_DURATION,
                    "case {case:?}: a published strategy with no rollout window has no window \
                     to divide, so its one interval is a stage span, got {interval:?}"
                );
            }
        }
    }
}

/// The two hosted versions the HTTP test deploys, told apart by their bytes.
const PREVIOUS: &[u8] = br#"{"tier":"one"}"#;
/// See [`PREVIOUS`].
const NEW: &[u8] = br#"{"tier":"two"}"#;

/// How many clients the fleet is swept with at each share the rollout reaches.
///
/// Each client's place in the rollout is independent of every other's, so a sweep is a
/// SAMPLE: this many makes the chance that a rollout part-way through draws a fleet entirely
/// on one version vanishing.
const CLIENTS: usize = 60;

/// The strategy the HTTP test paces its rollout with: the exponential canary the model's own
/// `GrowthType` documentation describes, over a four-minute window and with no bake after
/// it.
const WINDOW_IN_MINUTES: i32 = 4;
/// See [`WINDOW_IN_MINUTES`]: the shares `10*(2^N)` reaches, capped at every target.
const CANARY_GRID: &[f64] = &[10.0, 20.0, 40.0, 80.0, 100.0];

/// RULE over HTTP, end to end: a rollout paced over its declared window is read at each
/// share its grid prescribes, the fleet is SPLIT at every share short of every target — some
/// clients served the new version's exact bytes and the rest the previous version's — and the
/// deployment completes at the end of the window with the whole fleet on the new version.
#[tokio::test]
async fn a_rollout_over_its_declared_window_splits_the_fleet_at_every_share() {
    let case = "the exponential canary over its declared window";
    // The engine behind the router, because the rollout is paced over the window the strategy
    // declares and this test drives that clock rather than waiting it out.
    let shared: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&shared);
    let application = create_application(&router, "paced-canary").await;
    let environment = create_environment(&router, &application, "production").await;
    let profile = create_profile(&router, &application, "flags").await;
    host(&router, &application, &profile, PREVIOUS).await;
    host(&router, &application, &profile, NEW).await;

    // Version 1 goes out with a strategy that paces nothing — no window and no bake — so it
    // is in force for the whole fleet before the gradual rollout starts.
    let seeding: Row = ("the version already in force", 0, 100.0, "LINEAR", 0);
    let instant = create_strategy(&router, 1, &seeding).await;
    let seeded = deploy(
        &router,
        case,
        &application,
        &environment,
        &profile,
        &instant,
        "1",
    )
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
    let before = sweep(&router, &application, &environment, &profile).await;
    assert_eq!(
        before.on_new, 0,
        "case {case:?}: before the rollout every client is on the previous version, {} of \
         {CLIENTS} were not",
        before.on_new
    );

    // Version 2 then rolls out over the declared window, one growth interval at a time.
    let criteria: Row = (case, WINDOW_IN_MINUTES, 10.0, "EXPONENTIAL", 0);
    let strategy = create_strategy(&router, 0, &criteria).await;
    let number = deploy(
        &router,
        case,
        &application,
        &environment,
        &profile,
        &strategy,
        "2",
    )
    .await;
    let document = read_deployment(&router, case, &application, &environment, number).await;
    assert_eq!(
        member(&document, "PercentageComplete").as_f64(),
        Some(0.0),
        "case {case:?}: a rollout nothing has elapsed for has reached no target, got {document}"
    );

    let interval = state::rollout_window(WINDOW_IN_MINUTES)
        / u32::try_from(CANARY_GRID.len()).expect("a grid length fits");
    let mut split_at: Vec<f64> = Vec::new();
    for reached in CANARY_GRID {
        // One interval of the declared window at a time: the share the rollout reaches is
        // the service's own working, read back over the wire.
        bring_the_schedule_forward(
            &shared,
            case,
            &application,
            &environment,
            number,
            interval,
        );
        let document = read_deployment(&router, case, &application, &environment, number).await;
        let reported = member(&document, "PercentageComplete")
            .as_f64()
            .unwrap_or_default();
        assert!(
            (reported - reached).abs() < f64::from(PERCENTAGE_SLACK),
            "case {case:?}: the interval that fell due must reach {reached}% of the targets, \
             got {reported} in {document}"
        );

        let share = sweep(&router, &application, &environment, &profile).await;
        assert_eq!(
            share.unexpected, 0,
            "case {case:?} at {reached}%: every client is served one deployed version's exact \
             bytes, {} of {CLIENTS} were served something else",
            share.unexpected
        );
        if *reached < 100.0 {
            assert!(
                share.on_new > 0 && share.on_new < CLIENTS,
                "case {case:?} at {reached}%: a rollout part-way through serves BOTH versions, \
                 got {} of {CLIENTS} on the new version",
                share.on_new
            );
            split_at.push(*reached);
        } else {
            assert_eq!(
                share.on_new, CLIENTS,
                "case {case:?}: a rollout that has reached every target serves the new version \
                 to all of them, got {} of {CLIENTS}",
                share.on_new
            );
        }
    }
    assert_eq!(
        split_at.len(),
        CANARY_GRID.len() - 1,
        "case {case:?}: every share short of every target must have split the fleet, got \
         {split_at:?}"
    );

    // And the deployment completes out of the window it was paced over, with one event per
    // share it reached.
    let completed = deployment_in_state(
        &router,
        case,
        &application,
        &environment,
        number,
        &["COMPLETE"],
    )
    .await;
    let logged = event_types(&event_log(case, "GetDeployment", &completed));
    let shares = logged
        .iter()
        .filter(|event| event.as_str() == "PERCENTAGE_UPDATED")
        .count();
    assert_eq!(
        shares,
        CANARY_GRID.len(),
        "case {case:?}: one PERCENTAGE_UPDATED is logged per share the rollout reached, got \
         {logged:?}"
    );
}

/// What one sweep of the fleet was served.
struct Sweep {
    /// How many clients were served the new version's bytes.
    on_new: usize,
    /// How many were served neither deployed version's bytes.
    unexpected: usize,
}

/// Read the configuration once for each of [`CLIENTS`] clients and report what they were
/// served.
///
/// `ClientId` is what AppConfig places a target by — it "enables AppConfig to deploy the
/// configuration in intervals, as defined in the deployment strategy"
/// (`smithy_query(query="doc",shape="GetConfigurationRequest",member="ClientId")`) — so each
/// client here is one target of the rollout.
async fn sweep(
    router: &MultiServiceRouter,
    application: &str,
    environment: &str,
    profile: &str,
) -> Sweep {
    let mut swept = Sweep {
        on_new: 0,
        unexpected: 0,
    };
    for client in 0..CLIENTS {
        let answer = send(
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
            answer.status, 200,
            "client client-{client:04}: GetConfiguration must answer 200, got {} / {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        match answer.body.as_ref() {
            bytes if bytes == NEW => swept.on_new += 1,
            bytes if bytes == PREVIOUS => {}
            _ => swept.unexpected += 1,
        }
    }
    swept
}

/// Write one hosted configuration version.
async fn host(router: &MultiServiceRouter, application: &str, profile: &str, content: &[u8]) {
    let answer = send(
        router,
        "POST",
        &format!(
            "/applications/{application}/configurationprofiles/{profile}\
             /hostedconfigurationversions"
        ),
        "application/json",
        content.to_vec(),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "CreateHostedConfigurationVersion must answer 201, got {} / {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
}

/// `StartDeployment` of one hosted version, answering the deployment number it minted.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    profile: &str,
    strategy: &str,
    version: &str,
) -> i64 {
    let answer: Answer = json_call(
        router,
        "POST",
        &format!("/applications/{application}/environments/{environment}/deployments"),
        &serde_json::json!({
            "DeploymentStrategyId": strategy,
            "ConfigurationProfileId": profile,
            "ConfigurationVersion": version,
        }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "case {case:?}: StartDeployment must answer 201, got {} / {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    member(&answer.json(), "DeploymentNumber")
        .as_i64()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: StartDeployment answered no DeploymentNumber, got {}",
                answer.json()
            )
        })
}

/// `GetDeployment`, asserted to answer 200, as the document it served.
async fn read_deployment(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    number: i64,
) -> Value {
    let answer = json_call(
        router,
        "GET",
        &format!("/applications/{application}/environments/{environment}/deployments/{number}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: GetDeployment must answer 200, got {} / {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    answer.json()
}
