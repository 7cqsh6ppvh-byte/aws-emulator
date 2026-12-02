// SPDX-License-Identifier: CC0-1.0

//! What an Application Load Balancer does with a `forward` whose target group holds a
//! registration its health checks have reached NO VERDICT about yet, and which of the two 5XX
//! families the answer is counted into.
//!
//! The rule under test: **a `forward` is sent to a registration the target group HOLDS — one the
//! checks found healthy, one they found failing, and one they have decided nothing about yet
//! alike — so the client is answered by the TARGET and that status is counted into the target
//! class series of the group that answered and into none of the load balancer's own; only a group
//! with no registration to send the request to at all earns the load balancer's own `503`, which
//! is the answer counted into its own 5XX class and status series.**
//!
//! `TargetHealth$State` words the state of a registration whose health is not decided yet as
//! `initial` — "the load balancer is still sending the target the minimum number of health checks
//! required to determine its health status", reported under `Elb.RegistrationInProgress` while
//! the registration is being made and `Elb.InitialHealthChecking` while that run of checks is
//! being sent
//! (`smithy_query(query="shape",shape="TargetHealth")`). Elastic Load Balancing's own
//! troubleshooting of a load-balancer-generated `HTTP 503: Service unavailable` names the
//! condition behind it as the target groups for the load balancer having NO REGISTERED TARGETS,
//! and its target-group health-check documentation states the fail open a group whose targets are
//! all failing their checks keeps serving under. So a registered target is a target the load
//! balancer has to send the request to whatever its checks have found so far, and the 503 is the
//! answer of a group that holds none.
//!
//! Why the split matters to a client: `HTTPCode_ELB_5XX_Count` is the series that separates "the
//! load balancer could not reach my application" from "my application answered an error", which
//! is `HTTPCode_Target_5XX_Count`. A load balancer that answers its own 5XX for traffic AWS sends
//! to the target publishes a datapoint in the first series for an application failure, so an
//! alarm or a dashboard over it reads an infrastructure fault that never happened.
//!
//! The rows differ along what the rule generalises over: the TARGET TYPE of the group the request
//! reaches (an `ip` registration, answered by the server the workload runs, and a `lambda` one,
//! answered by invoking the function), which of the two `initial` readings the registration is
//! held at (the registration being made, and the run of checks that decides it still being sent),
//! the status CLASS the target answers with (2XX, 4XX, 5XX, and a second 5XX status so no
//! expectation can be met by keying on one code), the SERIES read and the resource it is read
//! ABOUT (the load balancer, the group that answered, a group that answered nothing) — with the
//! group that holds NO registration beside them, which is the one row the load balancer's own
//! 503 belongs to.
//!
//! Every resource is written through the owning API, every request is driven over the address the
//! load balancer published carrying no AWS credential, and every series is read back through
//! CloudWatch's own `GetMetricStatistics` on the shared engine, as `(Sum, datapoints)` — so a
//! series the traffic gave no value to is asserted to hold no datapoint at all, which is what
//! these series' reporting criteria make of a count of nothing. That the Lambda target really ran
//! is asserted where nothing of this service can fake it: the handler reports every invocation to
//! an Amazon SQS queue through its own SDK before it decides what to return.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ::service_common::served_http_addresses::{AddressAnswer, ServedAddresses, ServesHttp};
use serde_json::{json, Value};
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::ComAmazonawsElasticloadbalancingv2ElasticloadbalancingV10State as ElbState;
use smithy_server_runtime::MultiServiceRouter;

use crate::alb_data_plane::{
    add_rule, create_listener, create_load_balancer, forward_to, health_reaching, ip_target_group,
    path_pattern, register_address, seed_workload_interface, send, WORKLOAD_ADDRESS, WORKLOAD_VPC,
};
use crate::alb_lambda_target_published_address::{
    activate_functions, execution_role, lambda, reported, sqs, HANDLER, RUNTIME,
};
use crate::alb_request_metrics::package;
use crate::alb_target_metric_rate_alarms::{
    emulator, load_balancer_dimension, now_secs, statistic, target_group_dimension,
    APPLICATION_NAMESPACE, LOAD_BALANCER_DIMENSION, PERIOD, TARGET_GROUP_DIMENSION, TOLERANCE,
};
use crate::provisioning_loop::{action, call, p};

/// The `TargetHealth$State` value a registration whose health the checks have not decided is
/// reported in, which every row below drives its traffic while the group's registration is
/// reported in.
const UNGRADED_STATE: &str = "initial";

/// How far out of reach the instants a held registration's checks and its move out of `initial`
/// are placed: far longer than the traffic below takes, so the registration is still ungraded
/// when the last request of a row is answered however slowly the host runs. Placed rather than
/// waited for — nothing here sleeps for a span the clock owes.
const HELD_FOR: Duration = Duration::from_secs(3_600);

/// The port the `ip` registration receives traffic on, which is the port the workload's own
/// server is published at.
const TARGET_PORT: i32 = 80;

/// How the workload's server and the function answer: the LAST SEGMENT of the path asks for one
/// status each — anything else, the health check's own destination among it, is a success — so one
/// server and one handler serve every row.
const MISSING_SEGMENT: &str = "missing";
const FAILED_SEGMENT: &str = "fail";
const BUSY_SEGMENT: &str = "busy";

/// The paths the traffic asks for: one per status the chosen target answers, and the one whose
/// rule forwards to a group holding no registration.
const SERVED_PREFIX: &str = "/served/*";
const SERVED_SUCCESS_PATH: &str = "/served/ok";
const SERVED_MISSING_PATH: &str = "/served/missing";
const SERVED_FAILED_PATH: &str = "/served/fail";
const SERVED_BUSY_PATH: &str = "/served/busy";
const EMPTY_GROUP_PATH: &str = "/nothing-registered";

/// The status the load balancer itself answers a `forward` to a group it has no registration to
/// send the request to, and the series that one answer feeds.
const NO_TARGET_STATUS: u16 = 503;

/// The series this suite reads back, from Elastic Load Balancing's published CloudWatch metrics
/// for the Application Load Balancer family.
const REQUEST_COUNT: &str = "RequestCount";
const TARGET_2XX: &str = "HTTPCode_Target_2XX_Count";
const TARGET_4XX: &str = "HTTPCode_Target_4XX_Count";
const TARGET_5XX: &str = "HTTPCode_Target_5XX_Count";
const ELB_4XX: &str = "HTTPCode_ELB_4XX_Count";
const ELB_5XX: &str = "HTTPCode_ELB_5XX_Count";
const ELB_502: &str = "HTTPCode_ELB_502_Count";
const ELB_503: &str = "HTTPCode_ELB_503_Count";
const LAMBDA_USER_ERROR: &str = "LambdaUserError";

/// How long a wait for work the clock owes may take before it is a failure. Generous on purpose:
/// everything waited for happens in this process, and the deadline is only here so a failure is a
/// failure rather than a hang.
const BUDGET: Duration = Duration::from_secs(180);

/// The server the workload behind the registered address listens with, published exactly where
/// the service that RUNS a workload publishes one — so the load balancer resolves it through the
/// same seam a real registration is resolved through.
#[derive(Debug)]
struct Workload;

impl ServesHttp for Workload {
    fn serve(&self, _method: &str, path: &str) -> Option<AddressAnswer> {
        let status = match path.rsplit('/').next().unwrap_or_default() {
            MISSING_SEGMENT => 404,
            FAILED_SEGMENT => 500,
            BUSY_SEGMENT => 503,
            _ => 200,
        };
        Some(AddressAnswer {
            status,
            content_type: Some("text/plain".to_string()),
            body: format!("served-by-the-workload-with-{status}").into_bytes(),
        })
    }
}

/// Which resource a series is read ABOUT.
#[derive(Clone, Copy, Debug)]
enum About {
    /// The load balancer alone, which is what a count of what IT carried is keyed by.
    LoadBalancer,
    /// The group whose ungraded registration answered, as the `TargetGroup` + `LoadBalancer`
    /// pair.
    ServingGroup,
    /// A group of the same load balancer that holds no registration at all, as the same pair.
    EmptyGroup,
}

/// Every dimension set a read below carries, resolved once the resources exist.
#[derive(Debug)]
struct Keys {
    load_balancer: Value,
    serving_group: Value,
    empty_group: Value,
}

impl Keys {
    /// The dimension sets of one load balancer, the group that answers its traffic and a group of
    /// it that answers none.
    fn of(lb_arn: &str, serving: &str, empty: &str) -> Self {
        let load_balancer = json!([
            { "Name": LOAD_BALANCER_DIMENSION, "Value": load_balancer_dimension(lb_arn) },
        ]);
        let pair = |group: &str| {
            json!([
                { "Name": TARGET_GROUP_DIMENSION, "Value": target_group_dimension(group) },
                { "Name": LOAD_BALANCER_DIMENSION, "Value": load_balancer_dimension(lb_arn) },
            ])
        };
        Self {
            load_balancer,
            serving_group: pair(serving),
            empty_group: pair(empty),
        }
    }

    /// The `Dimensions` list a read about `about` carries.
    fn about(&self, about: About) -> Value {
        match about {
            About::LoadBalancer => self.load_balancer.clone(),
            About::ServingGroup => self.serving_group.clone(),
            About::EmptyGroup => self.empty_group.clone(),
        }
    }
}

/// One batch of traffic: the path it asks for, the status every request of it must be answered
/// with, and how many requests it makes.
#[derive(Debug)]
struct Batch {
    case: &'static str,
    path: &'static str,
    status: u16,
    count: usize,
}

/// One row of the series table: the series, the resource it is read about, and the `Sum` the
/// traffic must have left in it — `0.0` meaning the series holds NO datapoint at all, which is
/// what these series' reporting criteria make of a count of nothing.
#[derive(Debug)]
struct SeriesRow {
    case: &'static str,
    metric: &'static str,
    about: About,
    expected: f64,
}

/// Place the load balancer's move to `active` in the past, so its listeners serve the name it
/// published, and hold every registration of every group its listeners forward to in the
/// `initial` the model words for a health nothing has decided.
///
/// `registration_in_progress` picks WHICH of the two `initial` readings the registrations are
/// held at: the move out of the registration being made (`Elb.RegistrationInProgress`) placed out
/// of reach, or that move already made and the first check of the run that decides the health
/// placed out of reach instead (`Elb.InitialHealthChecking`). Both are a health the checks have
/// not decided, and a row drives its traffic at one of them.
///
/// Written through this service's own store, exactly as the suites that place a clock-owed instant
/// do: the instants are what the clock would have reached on its own, so nothing here invents a
/// state a reader would not report.
fn active_with_ungraded_registrations(
    engine: &Arc<engine::InMemoryEngine>,
    lb_arn: &str,
    registration_in_progress: bool,
) {
    let now = SystemTime::now();
    let state = engine.state::<ElbState>();
    let mut store = state.lock();
    if let Some(record) = store.load_balancers.get_mut(lb_arn) {
        record.active_at = now - Duration::from_secs(1);
    }
    for group in store.target_groups.values_mut() {
        for target in group.targets.values_mut() {
            if registration_in_progress {
                target.healthy_at = now + HELD_FOR;
            } else {
                target.healthy_at = now - Duration::from_secs(1);
            }
            target.checks_due_at = now + HELD_FOR;
        }
    }
}

/// Send one batch of traffic over the address the load balancer published, asserting every
/// request of it is answered the status the row expects.
async fn traffic(router: &MultiServiceRouter, published: &str, batch: &Batch) {
    for index in 0..batch.count {
        let answered = send(router, "GET", published, batch.path, &[]).await;
        assert_eq!(
            answered.status, batch.status,
            "case {:?} request {index}: expected HTTP {}, got {} body {:?}",
            batch.case, batch.status, answered.status, answered.body
        );
    }
}

/// Assert every row of a series table over `window`, and that a row expecting nothing holds no
/// datapoint at all.
async fn series_reads(
    router: &MultiServiceRouter,
    keys: &Keys,
    rows: &[SeriesRow],
    window: (f64, f64),
) {
    for row in rows {
        let (total, points) =
            statistic(router, row.metric, &keys.about(row.about), window.0, window.1).await;
        assert!(
            (total - row.expected).abs() < TOLERANCE,
            "case {:?}: expected {} of {APPLICATION_NAMESPACE} about {:?} to sum to {}, got \
             {total} over {points} datapoint(s)",
            row.case,
            row.metric,
            row.about,
            row.expected
        );
        if row.expected == 0.0 {
            assert_eq!(
                points, 0,
                "case {:?}: a series no request gave a value must hold no datapoint, got {points}",
                row.case
            );
        }
    }
}

/// The traffic the `ip` rows send: one batch per status class the chosen target answers, each a
/// different number of requests so a count attributed to the wrong series cannot land on the
/// number the right one expects.
const IP_TRAFFIC: &[Batch] = &[
    Batch {
        case: "the ungraded registration's own server answered a success",
        path: SERVED_SUCCESS_PATH,
        status: 200,
        count: 3,
    },
    Batch {
        case: "and a client error of its own",
        path: SERVED_MISSING_PATH,
        status: 404,
        count: 1,
    },
    Batch {
        case: "and a server error of its own",
        path: SERVED_FAILED_PATH,
        status: 500,
        count: 2,
    },
    Batch {
        case: "and a second 5XX status of its own",
        path: SERVED_BUSY_PATH,
        status: 503,
        count: 4,
    },
];

/// Every request the `ip` rows forwarded, and the two 5XX statuses among them.
const IP_FORWARDED: f64 = 10.0;
const IP_TARGET_5XX: f64 = 6.0;

/// RULE: a `forward` to a group whose registration the checks have not judged yet is SENT to that
/// registration — the target answers the client, and its status is counted into the target class
/// series alone, so the load balancer's own 5XX series holds no datapoint for traffic it did not
/// answer itself.
#[tokio::test]
async fn an_ip_registration_no_check_has_judged_is_sent_the_request() {
    let (router, engine) = emulator();
    seed_workload_interface(&engine);

    let (lb_arn, published) = create_load_balancer(&router, "alb-ungraded-ip").await;
    let listener_arn = create_listener(&router, &lb_arn).await;
    let serving_group = ip_target_group(&router, "alb-ungraded-ip-served", WORKLOAD_VPC).await;
    let empty_group = ip_target_group(&router, "alb-ungraded-ip-empty", WORKLOAD_VPC).await;
    register_address(
        &router,
        "the workload's own address",
        &serving_group,
        WORKLOAD_ADDRESS,
    )
    .await;

    let mut fields = path_pattern(SERVED_PREFIX);
    fields.extend(forward_to(&serving_group));
    add_rule(&router, "the forward to the served group", &listener_arn, 10, &fields).await;
    let mut fields = path_pattern(EMPTY_GROUP_PATH);
    fields.extend(forward_to(&empty_group));
    add_rule(&router, "the forward to the empty group", &listener_arn, 20, &fields).await;

    // The workload's own server, listening for the whole run, so what answers a forwarded
    // request is a server rather than a status this suite chose.
    let addresses = ServedAddresses::of(&*engine).expect("the shared engine vends the records");
    let _listening = addresses.publish(WORKLOAD_ADDRESS, TARGET_PORT, Arc::new(Workload));

    // The load balancer is serving, and its one registration is held at the `initial` of a
    // registration still being made: the health checks have decided nothing about it.
    active_with_ungraded_registrations(&engine, &lb_arn, true);
    let reported_states =
        health_reaching(&router, "the held registration", &serving_group, UNGRADED_STATE).await;
    assert_eq!(
        reported_states,
        vec![UNGRADED_STATE.to_string()],
        "precondition: expected the held registration to be reported {UNGRADED_STATE:?}, got \
         {reported_states:?}"
    );

    let keys = Keys::of(&lb_arn, &serving_group, &empty_group);
    // The window every read folds: wide enough on either side of the traffic that no datapoint of
    // it can fall outside, so the sums are of the whole run however the periods of these series
    // happen to be anchored around it.
    let window = (now_secs() - 2.0 * PERIOD, now_secs() + 2.0 * PERIOD);

    for batch in IP_TRAFFIC {
        traffic(&router, &published, batch).await;
    }

    // Everything above was answered BY THE TARGET, so the load balancer generated no status at
    // all: its own class and status series hold no datapoint, and the target's carry every
    // request.
    let after_the_target: &[SeriesRow] = &[
        SeriesRow {
            case: "every request the ungraded registration was sent is one request processed",
            metric: REQUEST_COUNT,
            about: About::LoadBalancer,
            expected: IP_FORWARDED,
        },
        SeriesRow {
            case: "and one for the group it was forwarded to",
            metric: REQUEST_COUNT,
            about: About::ServingGroup,
            expected: IP_FORWARDED,
        },
        SeriesRow {
            case: "the successes the target answered",
            metric: TARGET_2XX,
            about: About::ServingGroup,
            expected: 3.0,
        },
        SeriesRow {
            case: "the client error the target answered",
            metric: TARGET_4XX,
            about: About::ServingGroup,
            expected: 1.0,
        },
        SeriesRow {
            case: "both 5XX statuses the target answered, counted as the target's own class",
            metric: TARGET_5XX,
            about: About::ServingGroup,
            expected: IP_TARGET_5XX,
        },
        SeriesRow {
            case: "and the same total under the load balancer alone",
            metric: TARGET_5XX,
            about: About::LoadBalancer,
            expected: IP_TARGET_5XX,
        },
        SeriesRow {
            case: "the load balancer generated no 5XX of its own, so that class holds no \
                   datapoint",
            metric: ELB_5XX,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "nor the series of the status it would have answered for a group with nothing \
                   registered",
            metric: ELB_503,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "nor its own client-error class, which the target's 404 is not",
            metric: ELB_4XX,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "the group holding no registration answered nothing",
            metric: REQUEST_COUNT,
            about: About::EmptyGroup,
            expected: 0.0,
        },
    ];
    series_reads(&router, &keys, after_the_target, window).await;

    // And the one row the load balancer's own 503 belongs to: a `forward` to a group that holds no
    // registration at all. The request reached no target, so it is no request processed, and the
    // status is the load balancer's own.
    traffic(
        &router,
        &published,
        &Batch {
            case: "a forward to a group holding no registration",
            path: EMPTY_GROUP_PATH,
            status: NO_TARGET_STATUS,
            count: 1,
        },
    )
    .await;

    let after_the_empty_group: &[SeriesRow] = &[
        SeriesRow {
            case: "the load balancer answered that one itself, so it counts into its own class",
            metric: ELB_5XX,
            about: About::LoadBalancer,
            expected: 1.0,
        },
        SeriesRow {
            case: "and into the series of that one status",
            metric: ELB_503,
            about: About::LoadBalancer,
            expected: 1.0,
        },
        SeriesRow {
            case: "a status the load balancer generated is about no target group",
            metric: ELB_5XX,
            about: About::EmptyGroup,
            expected: 0.0,
        },
        SeriesRow {
            case: "no target was chosen for it, so nothing more was processed",
            metric: REQUEST_COUNT,
            about: About::LoadBalancer,
            expected: IP_FORWARDED,
        },
        SeriesRow {
            case: "and the target class series of the group that served are where they were",
            metric: TARGET_5XX,
            about: About::ServingGroup,
            expected: IP_TARGET_5XX,
        },
    ];
    series_reads(&router, &keys, after_the_empty_group, window).await;
}

/// The traffic the `lambda` rows send: the function answers a success for one path and a server
/// error of its own for another, in different numbers.
const LAMBDA_TRAFFIC: &[Batch] = &[
    Batch {
        case: "the ungraded registration's function answered a success",
        path: SERVED_SUCCESS_PATH,
        status: 200,
        count: 2,
    },
    Batch {
        case: "and a server error of its own",
        path: SERVED_FAILED_PATH,
        status: 500,
        count: 3,
    },
];

/// Every request the `lambda` rows forwarded, and the errors the function answered among them.
const LAMBDA_FORWARDED: f64 = 5.0;
const LAMBDA_TARGET_5XX: f64 = 3.0;

/// RULE, with the target type and the `initial` reading varied: a `forward` to a `lambda` target
/// group whose registration is still waiting for the run of checks that decides its health is
/// sent to that registration — the FUNCTION is invoked and answers the client, its status is the
/// target's, and the load balancer's own 5XX series holds no datapoint.
#[tokio::test]
async fn a_lambda_registration_no_check_has_judged_is_invoked_for_the_request() {
    let (router, engine) = emulator();

    // The side channel the handler reports every invocation to, and the role whose one grant
    // admits that report.
    let (status, queue) = sqs(
        &router,
        "CreateQueue",
        &json!({ "QueueName": "alb-ungraded-lambda-side-channel" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateQueue: expected 200, got {status} {queue}"
    );
    let queue_url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateQueue: no QueueUrl in {queue}"))
        .to_string();
    let (status, attributes) = sqs(
        &router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": queue_url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup GetQueueAttributes: expected 200, got {status} {attributes}"
    );
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup GetQueueAttributes: no QueueArn in {attributes}"))
        .to_string();
    let role = execution_role(&router, "alb-ungraded-lambda-exec", &queue_arn).await;

    let function = "alb-ungraded-lambda-target";
    let (status, created) = lambda(
        &router,
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": function,
            "Role": role,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 30,
            "Environment": { "Variables": { "QUEUE_URL": queue_url } },
            "Code": { "ZipFile": aws_smithy_types::base64::encode(package()) },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected 201, got {status} {created}"
    );
    let function_arn = created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateFunction: no FunctionArn in {created}"))
        .to_string();
    // The activation span Lambda owes the function, placed rather than slept for.
    activate_functions(&engine);

    let (lb_arn, published) = create_load_balancer(&router, "alb-ungraded-lambda").await;
    let listener_arn = create_listener(&router, &lb_arn).await;

    // The `lambda` target group every request reaches, with its health checks ON — "if the target
    // type is lambda, health checks are disabled by default but can be enabled"
    // (`smithy_query(query="shape",shape="CreateTargetGroupInput")`) — so its registration waits
    // for a run of checks before any verdict about it is in.
    let serving_group = checked_lambda_target_group(
        &router,
        "alb-ungraded-lambda-served",
        function,
        &function_arn,
    )
    .await;
    let empty_group =
        checked_lambda_target_group(&router, "alb-ungraded-lambda-empty", function, "").await;

    let mut fields = path_pattern(SERVED_PREFIX);
    fields.extend(forward_to(&serving_group));
    add_rule(&router, "the forward to the served group", &listener_arn, 10, &fields).await;
    let mut fields = path_pattern(EMPTY_GROUP_PATH);
    fields.extend(forward_to(&empty_group));
    add_rule(&router, "the forward to the empty group", &listener_arn, 20, &fields).await;

    // The load balancer is serving, and its registration is held at the other `initial` reading:
    // the registration is made, and the run of health checks that would decide it has not been
    // sent.
    active_with_ungraded_registrations(&engine, &lb_arn, false);
    let reported_states =
        health_reaching(&router, "the held registration", &serving_group, UNGRADED_STATE).await;
    assert_eq!(
        reported_states,
        vec![UNGRADED_STATE.to_string()],
        "precondition: expected the held registration to be reported {UNGRADED_STATE:?}, got \
         {reported_states:?}"
    );

    let keys = Keys::of(&lb_arn, &serving_group, &empty_group);
    let window = (now_secs() - 2.0 * PERIOD, now_secs() + 2.0 * PERIOD);

    let mut invocations = 0usize;
    for batch in LAMBDA_TRAFFIC {
        traffic(&router, &published, batch).await;
        invocations += batch.count;
        // The function RAN for every request of the batch, whatever the load balancer answered:
        // the handler reports before it returns, so the series below are counted off real
        // invocations of an ungraded registration's function.
        let segment = batch
            .path
            .rsplit('/')
            .next()
            .expect("a path names a last segment");
        let seen = reported(&router, batch.case, &queue_url, BUDGET).await;
        assert!(
            !seen.is_empty() && seen.iter().all(|reported| reported == segment),
            "case {:?}: expected every invocation to be reported as {segment:?}, got {seen:?}",
            batch.case
        );
    }
    assert_eq!(
        invocations,
        LAMBDA_FORWARDED as usize,
        "every request of the table is one invocation of the function"
    );

    let rows: &[SeriesRow] = &[
        SeriesRow {
            case: "every request the ungraded registration was sent is one request processed",
            metric: REQUEST_COUNT,
            about: About::ServingGroup,
            expected: LAMBDA_FORWARDED,
        },
        SeriesRow {
            case: "the successes the function answered",
            metric: TARGET_2XX,
            about: About::ServingGroup,
            expected: 2.0,
        },
        SeriesRow {
            case: "the server errors the function answered, counted as the target's own class",
            metric: TARGET_5XX,
            about: About::ServingGroup,
            expected: LAMBDA_TARGET_5XX,
        },
        SeriesRow {
            case: "and the same total under the load balancer alone",
            metric: TARGET_5XX,
            about: About::LoadBalancer,
            expected: LAMBDA_TARGET_5XX,
        },
        SeriesRow {
            case: "the load balancer generated no 5XX of its own, so that class holds no \
                   datapoint",
            metric: ELB_5XX,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "neither the 502 a failure of the function's own making would have earned",
            metric: ELB_502,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "nor the 503 a group with nothing registered would have",
            metric: ELB_503,
            about: About::LoadBalancer,
            expected: 0.0,
        },
        SeriesRow {
            case: "and no failure of the function's own making was counted",
            metric: LAMBDA_USER_ERROR,
            about: About::ServingGroup,
            expected: 0.0,
        },
    ];
    series_reads(&router, &keys, rows, window).await;

    // The same boundary as the `ip` rows, with a `lambda` group: one that holds no registration
    // earns the load balancer's own 503, and that answer is the load balancer's own class.
    traffic(
        &router,
        &published,
        &Batch {
            case: "a forward to a lambda group holding no registration",
            path: EMPTY_GROUP_PATH,
            status: NO_TARGET_STATUS,
            count: 1,
        },
    )
    .await;
    let boundary: &[SeriesRow] = &[
        SeriesRow {
            case: "the load balancer answered that one itself",
            metric: ELB_5XX,
            about: About::LoadBalancer,
            expected: 1.0,
        },
        SeriesRow {
            case: "and into the series of that one status",
            metric: ELB_503,
            about: About::LoadBalancer,
            expected: 1.0,
        },
        SeriesRow {
            case: "no function was invoked for it, so nothing more was processed",
            metric: REQUEST_COUNT,
            about: About::ServingGroup,
            expected: LAMBDA_FORWARDED,
        },
    ];
    series_reads(&router, &keys, boundary, window).await;
}

/// Create a `lambda` target group whose health checks are ON, register `function_arn` with it
/// where one is given, and grant the load balancer the invocation of it.
///
/// The health-check members are the ones a caller configures for such a group: the destination the
/// check requests, the cadence it is made at and the runs of consecutive checks either verdict
/// takes — so the registration below is one whose health a run of checks has to decide.
async fn checked_lambda_target_group(
    router: &MultiServiceRouter,
    name: &str,
    function: &str,
    function_arn: &str,
) -> String {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("TargetType", "lambda"));
    form.push(p("HealthCheckEnabled", "true"));
    form.push(p("HealthCheckPath", "/health"));
    form.push(p("HealthCheckIntervalSeconds", "35"));
    form.push(p("HealthyThresholdCount", "2"));
    form.push(p("UnhealthyThresholdCount", "2"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup CreateTargetGroup {name}: expected 200, got {} body {}",
        reply.status, reply.body
    );
    let tg_arn = reply.text("TargetGroupArn").unwrap_or_else(|| {
        panic!(
            "setup CreateTargetGroup {name}: no TargetGroupArn in {}",
            reply.body
        )
    });
    if function_arn.is_empty() {
        return tg_arn;
    }

    // The grant that admits the invocation is the function's own, narrowed to the target group the
    // request was forwarded to — and it is what admits the REGISTRATION below too.
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        json!({
            "StatementId": format!("elbv2-invoke-{name}"),
            "Action": "lambda:InvokeFunction",
            "Principal": "elasticloadbalancing.amazonaws.com",
            "SourceArn": tg_arn,
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission {name}: expected 201, got {status} {granted}"
    );

    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", &tg_arn));
    form.push(p("Targets.member.1.Id", function_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup RegisterTargets {name}: expected 200, got {} body {}",
        reply.status, reply.body
    );

    tg_arn
}
