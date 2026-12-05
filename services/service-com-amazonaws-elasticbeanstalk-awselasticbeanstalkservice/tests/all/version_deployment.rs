// SPDX-License-Identifier: CC0-1.0

//! The DEPLOYMENT `UpdateEnvironment` carries out on a running environment: the
//! window it takes, what the environment answers while it runs, and the event
//! its landing records.
//!
//! Two rules are under test, both about what a client can OBSERVE of a
//! deployment:
//!
//! 1. a deployment is carried out one batch of the environment's instances at a
//!    time, as the `aws:elasticbeanstalk:command` `DeploymentPolicy` with its
//!    `BatchSize`/`BatchSizeType` has it batched, so the environment is
//!    `Updating` for a window a client can sample rather than finishing
//!    instantly — and the policy decides what it answers in that window: a
//!    batched policy keeps the instances outside the running batch in service and
//!    goes on answering, while `AllAtOnce` ("deploy the new version to all
//!    instances simultaneously") leaves none in service and answers nothing until
//!    the deployment finishes. Which of the two a client gets is the whole reason
//!    the option exists, so the suite samples the published address throughout
//!    one deployment of each kind;
//! 2. a deployment that lands an application VERSION records the event Elastic
//!    Beanstalk logs for it, once per deployment, between the
//!    `updateEnvironment is starting.`/`updateEnvironment completed
//!    successfully.` pair of the call that asked for it — while an update that
//!    deploys only a configuration change lands no release and records no such
//!    event.
//!
//! Nothing here asserts on elapsed time and nothing sleeps outside a poll loop:
//! the window is observed by LOOKING AGAIN until the environment is ready, and
//! what is asserted is what every look saw.
//!
//! The bundle, its probe server, the upload and the launch are
//! `running_application_process.rs`'s, which owns one copy of each in this same
//! test binary.

use std::time::{Duration, Instant};

use crate::harness::{wait_for_status, Emulator};
use crate::lifecycle::{POLL_INTERVAL, TEST_REGION};
use crate::running_application_process::{answered, launched, published};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The namespace the deployment options sit in, as Elastic Beanstalk's own
/// configuration-option reference names it.
const COMMAND_NAMESPACE: &str = "aws:elasticbeanstalk:command";

/// The namespace and option that fix how many instances the environment runs, so
/// a deployment has several batches to be carried out in.
const ASG_NAMESPACE: &str = "aws:autoscaling:asg";
/// See [`ASG_NAMESPACE`].
const MIN_SIZE: &str = "MinSize";

/// How many instances the sampled environments run: enough that a one-instance
/// batch is several batches, and well inside the instances one environment may
/// have.
const INSTANCES: usize = 4;

/// How long a sampling loop is given before it gives up. GENEROUS: it bounds
/// nothing this suite asserts — the loop ends when the environment reports it is
/// ready again — it only stops a deployment that never finishes from hanging the
/// target.
const SAMPLING_DEADLINE: Duration = Duration::from_secs(120);

/// What a load balancer answers when the deployment has taken every instance out
/// of service: the status the plane renders for an environment with nothing left
/// to answer.
const NO_INSTANCE_IN_SERVICE: u16 = 503;

/// What the probe application answers a request at its root.
const APPLICATION_ANSWERED: u16 = 200;

/// One sample a client takes while a deployment runs: the status the environment
/// reported and the status its published address answered with.
#[derive(Debug, Clone)]
struct Sample {
    environment_status: String,
    answered: u16,
}

/// One deployment policy, and what a client sampling the address throughout a
/// deployment under it must see.
struct PolicyRow {
    case: &'static str,
    /// The environment (and CNAME prefix) the row deploys to.
    environment: &'static str,
    /// The `DeploymentPolicy` value, and the batch size beside it.
    policy: &'static str,
    batch_size: &'static str,
    batch_size_type: &'static str,
    /// The status the published address must answer with while the deployment
    /// runs for a policy that takes every instance out of service, and `None`
    /// for one that keeps answering — where what is held is that no sample is
    /// the out-of-service answer and the application itself answered at least
    /// one of them.
    while_deploying: Option<u16>,
}

/// The rows: the policy that keeps the environment serving, and the one that does
/// not.
const POLICY_ROWS: &[PolicyRow] = &[
    PolicyRow {
        case: "a rolling deployment, one instance at a time",
        environment: "deploy-rolling",
        policy: "Rolling",
        batch_size: "1",
        batch_size_type: "Fixed",
        while_deploying: None,
    },
    PolicyRow {
        case: "a deployment to every instance at once",
        environment: "deploy-at-once",
        policy: "AllAtOnce",
        batch_size: "100",
        batch_size_type: "Percentage",
        while_deploying: Some(NO_INSTANCE_IN_SERVICE),
    },
];

/// RULE: a deployment is carried out one batch of instances at a time, so a
/// client sampling the environment's published address while it runs takes
/// several samples — and what those samples are answered with is the policy's
/// doing: a batched policy keeps the environment answering, and the all-at-once
/// policy leaves nothing in service until the deployment has finished.
#[tokio::test]
async fn a_deployment_takes_a_window_whose_availability_follows_the_policy() {
    let case = "a sampled deployment";
    let emulator = Emulator::with_object_storage();
    published(&emulator, case, "v-sampled-1", &[]).await;
    published(&emulator, case, "v-sampled-2", &[]).await;

    for row in POLICY_ROWS {
        let settings = [
            (ASG_NAMESPACE, MIN_SIZE, INSTANCES.to_string()),
            (COMMAND_NAMESPACE, "DeploymentPolicy", row.policy.to_string()),
            (COMMAND_NAMESPACE, "BatchSize", row.batch_size.to_string()),
            (
                COMMAND_NAMESPACE,
                "BatchSizeType",
                row.batch_size_type.to_string(),
            ),
        ];
        let borrowed: Vec<(&str, &str, &str)> = settings
            .iter()
            .map(|(namespace, option, value)| (*namespace, *option, value.as_str()))
            .collect();
        launched(&emulator, row.case, row.environment, "v-sampled-1", &borrowed).await;
        // The address is answered by the application BEFORE the deployment, with
        // its process already started: what the samples below then show is the
        // deployment's doing and not a cold start's.
        let before = answered(&emulator, row.case, row.environment, "/").await;
        assert_eq!(
            before.status, APPLICATION_ANSWERED,
            "case {:?}: expected the application to answer before the deployment, got {} and \
             body {}",
            row.case, before.status, before.body
        );

        let deployed = emulator
            .call(
                "UpdateEnvironment",
                &[
                    ("EnvironmentName", row.environment),
                    ("VersionLabel", "v-sampled-2"),
                ],
            )
            .await;
        assert_eq!(
            deployed.status, 200,
            "case {:?}: expected 200 from UpdateEnvironment, got {} and body {}",
            row.case, deployed.status, deployed.body
        );

        // Sample until the environment reports it is ready again — the CONDITION
        // the window ends with — and hold every sample taken inside it to the
        // rule.
        let samples = sampled_until_ready(&emulator, row).await;
        let while_deploying: Vec<&Sample> = samples
            .iter()
            .filter(|sample| sample.environment_status == eb::state::STATUS_UPDATING)
            .collect();
        assert!(
            while_deploying.len() > 1,
            "case {:?}: the deployment must have a window a client can sample more than once, \
             got {samples:?}",
            row.case
        );
        for sample in &while_deploying {
            match row.while_deploying {
                // The policy that takes every instance out of service: nothing
                // is left to answer, so every sample is the load balancer's own
                // answer.
                Some(expected) => assert_eq!(
                    sample.answered, expected,
                    "case {:?}: expected the address to answer {expected} while the deployment \
                     runs, got {sample:?}",
                    row.case
                ),
                // A batched policy keeps the instances outside the running
                // batch in service, so no sample is ever told there is none.
                None => assert_ne!(
                    sample.answered, NO_INSTANCE_IN_SERVICE,
                    "case {:?}: expected the environment to keep answering while the deployment \
                     runs, got {sample:?}",
                    row.case
                ),
            }
        }
        if row.while_deploying.is_none() {
            assert!(
                while_deploying
                    .iter()
                    .any(|sample| sample.answered == APPLICATION_ANSWERED),
                "case {:?}: expected the application itself to answer while the deployment runs, \
                 got {samples:?}",
                row.case
            );
        }
        // And once it has landed, the address is answered by the application
        // again whichever policy carried it out.
        let after = answered(&emulator, row.case, row.environment, "/").await;
        assert_eq!(
            after.status, APPLICATION_ANSWERED,
            "case {:?}: expected the application to answer once the deployment landed, got {} \
             and body {}",
            row.case, after.status, after.body
        );
    }
}

/// Sample the environment's status and its published address, over and over,
/// until the environment reports `Ready` again.
async fn sampled_until_ready(emulator: &Emulator, row: &PolicyRow) -> Vec<Sample> {
    let deadline = Instant::now() + SAMPLING_DEADLINE;
    let mut samples = Vec::new();
    loop {
        let status = reported_status(emulator, row).await;
        let answered = dialled(emulator, row).await;
        let ready = status == eb::state::STATUS_READY;
        samples.push(Sample {
            environment_status: status,
            answered,
        });
        if ready {
            return samples;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the deployment never finished, got {samples:?}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The status `DescribeEnvironments` reports for the row's environment.
async fn reported_status(emulator: &Emulator, row: &PolicyRow) -> String {
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[("EnvironmentNames.member.1", row.environment)],
        )
        .await;
    described
        .value("Environments/member/Status")
        .unwrap_or_default()
        .to_string()
}

/// The status one request to the row environment's published address is answered
/// with — a request a client of that address makes, with no credential of any
/// kind.
async fn dialled(emulator: &Emulator, row: &PolicyRow) -> u16 {
    let url = format!(
        "http://{}/",
        emulator.dialable_name(TEST_REGION, row.environment)
    );
    emulator.get_url(&url).await.status
}

/// One update a client makes, and how many of the deployment events the log must
/// carry once the clock has completed it.
struct EventRow {
    case: &'static str,
    /// The `VersionLabel` the update deploys, where it deploys one.
    version_label: Option<&'static str>,
    /// An option setting the update changes, where it changes one.
    option: Option<(&'static str, &'static str, &'static str)>,
    /// How many deployment events the stream must carry AFTER this update.
    events: usize,
}

/// The rows: a version deployment, a configuration-only update, and a second
/// version deployment — so the count is per DEPLOYMENT and not per call.
const EVENT_ROWS: &[EventRow] = &[
    EventRow {
        case: "a version deployment",
        version_label: Some("v-logged-2"),
        option: None,
        events: 1,
    },
    EventRow {
        case: "a configuration-only update",
        version_label: None,
        option: Some((COMMAND_NAMESPACE, "Timeout", "900")),
        events: 1,
    },
    EventRow {
        case: "a second version deployment",
        version_label: Some("v-logged-1"),
        option: None,
        events: 2,
    },
];

/// RULE: every deployment that lands an application version on a running
/// environment records the event Elastic Beanstalk logs for it — exactly one per
/// deployment, carrying the request id of the call that asked for it, between
/// that call's own start and completion events — while an update that deploys
/// only a configuration change records none.
#[tokio::test]
async fn a_version_deployment_records_the_deployment_event_once() {
    let case = "a logged deployment";
    let environment = "deploy-logged";
    let emulator = Emulator::with_object_storage();
    published(&emulator, case, "v-logged-1", &[]).await;
    published(&emulator, case, "v-logged-2", &[]).await;
    launched(&emulator, case, environment, "v-logged-1", &[]).await;

    // Nothing has been deployed to the instances the launch created, so the
    // stream carries no deployment event yet.
    assert_eq!(
        deployment_events(&emulator, environment).await.len(),
        0,
        "case {case:?}: a launched environment has had no deployment to its running instances, \
         got {:?}",
        logged(&emulator, environment).await
    );

    for row in EVENT_ROWS {
        let mut params: Vec<(String, String)> =
            vec![("EnvironmentName".to_string(), environment.to_string())];
        if let Some(version_label) = row.version_label {
            params.push(("VersionLabel".to_string(), version_label.to_string()));
        }
        if let Some((namespace, option, value)) = row.option {
            params.push((
                "OptionSettings.member.1.Namespace".to_string(),
                namespace.to_string(),
            ));
            params.push((
                "OptionSettings.member.1.OptionName".to_string(),
                option.to_string(),
            ));
            params.push((
                "OptionSettings.member.1.Value".to_string(),
                value.to_string(),
            ));
        }
        let borrowed: Vec<(&str, &str)> = params
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let updated = emulator.call("UpdateEnvironment", &borrowed).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected 200 from UpdateEnvironment, got {} and body {}",
            row.case, updated.status, updated.body
        );
        wait_for_status(
            &emulator,
            row.case,
            environment,
            eb::state::STATUS_READY,
        )
        .await;

        let deployment_events = deployment_events(&emulator, environment).await;
        assert_eq!(
            deployment_events.len(),
            row.events,
            "case {:?}: expected {} deployment event(s) in the stream, got {:?}",
            row.case,
            row.events,
            logged(&emulator, environment).await
        );
        // The event belongs to the activity of the call that asked for the
        // deployment, so it carries the same request id as that call's own start
        // and completion events — and sits between them.
        if let Some((severity, request_id)) = deployment_events.last() {
            assert_eq!(
                severity,
                eb::state::SEVERITY_INFO,
                "case {:?}: expected the deployment event to be informational, got {severity:?}",
                row.case
            );
            let activity: Vec<String> = logged(&emulator, environment)
                .await
                .into_iter()
                .filter(|(_, _, belongs_to)| belongs_to == request_id)
                .map(|(message, _, _)| message)
                .collect();
            for bookend in [
                "updateEnvironment is starting.",
                "updateEnvironment completed successfully.",
            ] {
                assert!(
                    activity.iter().any(|message| message == bookend),
                    "case {:?}: expected the deployment event to belong to the activity \
                     carrying {bookend:?}, got {activity:?}",
                    row.case
                );
            }
        }
    }
}

/// The `(Message, Severity, RequestId)` of every event `DescribeEvents` reports
/// for the environment `environment`, newest first — the stream a client scans.
async fn logged(emulator: &Emulator, environment: &str) -> Vec<(String, String, String)> {
    let described = emulator
        .call("DescribeEvents", &[("EnvironmentName", environment)])
        .await;
    described
        .elements_at("Events/member")
        .into_iter()
        .map(|event| {
            (
                event.value("Message").unwrap_or_default().to_string(),
                event.value("Severity").unwrap_or_default().to_string(),
                event.value("RequestId").unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The `(Severity, RequestId)` of every DEPLOYMENT event in that stream: the ones
/// whose message is the sentence the service logs for a version that reached the
/// instances, read off the crate so the expectation cannot drift from what the
/// service records.
async fn deployment_events(emulator: &Emulator, environment: &str) -> Vec<(String, String)> {
    logged(emulator, environment)
        .await
        .into_iter()
        .filter(|(message, _, _)| message == eb::state::VERSION_DEPLOYED_EVENT)
        .map(|(_, severity, request_id)| (severity, request_id))
        .collect()
}
