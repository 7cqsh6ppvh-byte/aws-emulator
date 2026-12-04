// SPDX-License-Identifier: CC0-1.0

//! What a client WATCHING an Auto Scaling group sees while a stack update governed by an
//! `UpdatePolicy`'s `AutoScalingRollingUpdate` works through the group's instances.
//!
//! The RULE under test: **a rolling update is PACED, and the pacing is what a reader of the
//! group sees.** Each batch takes at most `MaxBatchSize` of the group's instances OUT of
//! service before their replacements are launched — this policy replaces in place, so the
//! group is never taken past the capacity the replacement works at — and the group holds that
//! dip for the span a replacement takes to come up
//! (`service_com_amazonaws_cloudformation_cloudformation::state::rolling_update::BATCH_REPLACEMENT`),
//! so a client reading `DescribeAutoScalingGroups` while the stack reports
//! `UPDATE_IN_PROGRESS` observes, batch after batch, an in-service count held at exactly
//! `DesiredCapacity` minus that batch and never below the `MinInstancesInService` the policy
//! states. The update then reaches a terminal status with every instance of the earlier
//! configuration replaced.
//!
//! Why a client cares: `AutoScalingRollingUpdate` exists to make a deploy observable and
//! stoppable — a load balancer keeps serving from the instances the floor holds back, and a
//! canary or a deployment gate watching the group is what catches a bad revision at the first
//! batch. An update that swaps the whole group inside one look of such a watcher honours
//! neither: the floor cannot be checked, and there is no batch boundary at which anything
//! could have been stopped.
//!
//! The rows span what the rule generalises over: how many instances the group holds (one, two
//! and three), how many one batch takes (one and two), the floor that must stay in service
//! (none, one, and one that leaves the group nothing to spare so it has to borrow capacity),
//! how many batches the replacement therefore takes (one and two), whether the policy waits on
//! the replacements' own signals, and whether the clients reporting the stack's progress are one
//! or several at the same instant. Nothing here waits for a span to pass: every wait, the WATCH
//! of the group included, polls for the CONDITION it is about, and
//! the counts asserted are what those polls saw — floors on the reads a dip answers rather than
//! a measure of how fast the host took them, so a loaded host takes fewer and larger looks and
//! every row holds all the same. Every such wait GIVES UP after a number of LOOKS ([`LOOKS`])
//! rather than at an instant of the wall clock, for the same
//! reason: the passes that carry a replacement forward are driven by those very looks, so a
//! host that answers reads more slowly needs FEWER of them, and a budget counted in looks is
//! the same wait on every host where one counted in seconds is a race against how much of it
//! the host had left. The one SPAN a row holds the emulator to is the one the emulator itself
//! holds: a batch's dip must still be there a good fraction of `BATCH_REPLACEMENT` after the
//! look that first found it.
//!
//! `cloudformation_asg_rolling_update_batches.rs` beside this file is the suite for the batch
//! BOUNDARIES themselves — which instances one batch may take, and what the signal gate decides
//! — and `signalling_instance_gates.rs` in the CloudFormation crate is the suite for the
//! signals an estate's own instances send; neither is re-pinned by these rows.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::rolling_update::BATCH_REPLACEMENT;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{block_of, element, elements, form_encode, members_of, outputs_of};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The API versions the two services' query requests carry.
const CFN_VERSION: &str = "2010-05-15";
const ASG_VERSION: &str = "2011-01-01";

/// The image and instance type the declared launch data names.
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The lifecycle state a group reports an instance of its own capacity in once it is serving
/// ("`InService` — The instance is running and in service", `Instance$LifecycleState`).
const IN_SERVICE: &str = "InService";

/// The logical id the template declares the group under, which is what a signal names it by
/// (`SignalResource$LogicalResourceId`).
const GROUP: &str = "Asg";

/// How many looks a row must get IN TOTAL per batch, how many of them must find a batch holding
/// the group below the capacity the replacement works at, and how many of THOSE must come one
/// after another, before the counts a row observed say anything.
///
/// Each is a floor on the READS a dip answers, never a measure of how quickly the host took
/// them: a look is taken every time the cadence below comes round, so a host doing other work as
/// well takes fewer and larger looks and the floors still hold. How LONG the dip those looks
/// found was held for is [`HELD_AT_LEAST`]'s to hold the emulator to, which is where the span
/// the policy's floor is a floor under is pinned.
const LOOKS_PER_BATCH: usize = 3;
const DIPPED_LOOKS_PER_BATCH: usize = 2;

/// How often a row LOOKS at the group while the update runs, which is also how often every
/// other wait in this suite looks again at whatever condition it is about.
///
/// A POLL cadence and not a span a row waits out: a look IS the poll of the one condition the
/// wait is about, the stack settling or the group holding a capacity. The quarter-second is the
/// cadence of the suites beside this one — fast enough that what a row observes of a batch's
/// hold is a matter of how long the emulator holds it rather than of how quickly the host
/// answers a read, and slow enough that a look is not a busy wait. ONE cadence for every wait,
/// so one budget below covers them all.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// How many times one wait of this suite LOOKS for the condition it is about before it gives up.
///
/// A COUNT of looks rather than an instant of the wall clock, because the progress each wait is
/// about is carried out by the passes those very looks drive: a host that answers reads more
/// slowly takes fewer, larger looks over the same replacement, so it needs FEWER of these —
/// where a budget of seconds is spent on the host's own slowness and fails a replacement that
/// was proceeding perfectly well. Sized at several times the looks the longest wait here needs:
/// a row's whole replacement takes about one of the emulator's own batch spans per batch
/// ([`BATCH_REPLACEMENT`] is the ceiling on one) over the two batches a row takes at most, plus
/// the transitions the group makes either side of them, so a hundred-odd looks at the cadence
/// above carry it — this is the looks ten of those spans afford, which is several times that.
/// Only here so a failure is a failure rather than a hang, and small enough that the failure is
/// REPORTED — the diagnosis each wait panics with — rather than leaving the suite looking for a
/// condition that is never going to arrive.
const LOOKS: usize = 400;

/// The least of a batch's dip a row may OBSERVE before it holds the emulator to having HELD it:
/// half the span the emulator gives a batch's replacements to come up
/// ([`BATCH_REPLACEMENT`]), which is the span the group holds the capacity a batch took out of
/// service for.
///
/// A lower bound on a span the EMULATOR holds, which is the one kind of span a row can hold it
/// to without asking anything of the host: the hold is ended by the emulator's own clock, and
/// all a slow host costs the row is the gap before the first look that found the dip and the gap
/// after the last. Half the span leaves room for a host answering reads a hundred times slower
/// than the cadence above, while still failing a batch whose dip is a moment rather than the
/// span a client watching the group has to be able to read it over.
const HELD_AT_LEAST: Duration =
    Duration::from_millis((BATCH_REPLACEMENT.as_millis() / 2) as u64);

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// Call one query operation of `service`, answered with its status and XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One CloudFormation operation that must succeed.
async fn cfn(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "cloudformation", CFN_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "CloudFormation {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One Amazon EC2 Auto Scaling operation that must succeed.
async fn asg(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "autoscaling", ASG_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "Auto Scaling {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One row: a group of `desired` instances whose declaration asks for the batch size, the floor
/// and the signal gate named here.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    pub(crate) stack: &'static str,
    /// `DesiredCapacity`: how many instances the group holds, and the size the replacement
    /// leaves it at.
    pub(crate) desired: usize,
    /// `MaxSize`: "the maximum size of the group".
    pub(crate) max_size: usize,
    /// `MaxBatchSize`: "the maximum number of instances that CloudFormation updates".
    pub(crate) max_batch_size: usize,
    /// `MinInstancesInService`: "the minimum number of instances that must be in service
    /// within the Auto Scaling group while CloudFormation updates old instances".
    pub(crate) min_instances_in_service: usize,
    /// `WaitOnResourceSignals`: whether each batch's replacements have to signal before the
    /// next batch starts, which this suite then sends for them as their own bootstrap would.
    pub(crate) wait_on_signals: bool,
    /// How many instances the FIRST batch of this row really replaces: `MaxBatchSize`, capped
    /// by what the group can spare above `MinInstancesInService`. It is the deepest the group
    /// is taken, so it decides the in-service count the dip is held at.
    pub(crate) batch: usize,
    /// How many instances the group holds WHILE the replacement runs: its declared capacity,
    /// or more where the floor leaves it nothing to spare — a group that must keep every
    /// instance it has in service launches the replacement before it terminates anything, up to
    /// `MaxSize`, which is why "this value must be less than the `MaxSize` of the Auto Scaling
    /// group".
    pub(crate) working: usize,
    /// How many batches the whole replacement takes.
    pub(crate) batches: usize,
}

impl Row {
    /// The in-service count the group is held at while a batch of this row is replaced: the
    /// capacity the replacement works at, less that batch.
    fn dipped_to(&self) -> usize {
        self.working.saturating_sub(self.batch)
    }

    /// The template this row deploys, with `generation` deciding the launch template's
    /// `UserData` — part of the launch template's data, so changing it gives the template a new
    /// VERSION and the group's own `LaunchTemplate` property a new version to point at: a
    /// change to the launch configuration, which is what the policy applies to.
    fn template(&self, generation: &str) -> String {
        let Row {
            stack,
            desired,
            max_size,
            max_batch_size,
            min_instances_in_service,
            wait_on_signals,
            ..
        } = self;
        // `PauseTime` is what "CloudFormation should wait for the Auto Scaling group to
        // receive the required number of signals" in, so a signalled row states a span far
        // longer than this suite takes to signal: the gate is released by the signal, never by
        // a span running out.
        let pause_time = if *wait_on_signals { "PT10M" } else { "PT0S" };
        format!(
            r#"{{"Resources":{{
  "Vpc":{{"Type":"AWS::EC2::VPC","Properties":{{"CidrBlock":"10.0.0.0/16"}}}},
  "Subnet":{{"Type":"AWS::EC2::Subnet","Properties":{{
    "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.0.0.0/24","AvailabilityZone":"{REGION}a"}}}},
  "Lt":{{"Type":"AWS::EC2::LaunchTemplate","Properties":{{
    "LaunchTemplateName":"{stack}-lt",
    "LaunchTemplateData":{{"ImageId":"{IMAGE_ID}","InstanceType":"{INSTANCE_TYPE}",
      "UserData":{{"Fn::Base64":"generation {generation}"}}}}}}}},
  "{GROUP}":{{"Type":"AWS::AutoScaling::AutoScalingGroup",
    "UpdatePolicy":{{"AutoScalingRollingUpdate":{{
      "MaxBatchSize":{max_batch_size},
      "MinInstancesInService":{min_instances_in_service},
      "MinSuccessfulInstancesPercent":100,
      "PauseTime":"{pause_time}",
      "WaitOnResourceSignals":{wait_on_signals}}}}},
    "Properties":{{
    "MinSize":"1","MaxSize":"{max_size}","DesiredCapacity":"{desired}",
    "LaunchTemplate":{{"LaunchTemplateId":{{"Ref":"Lt"}},
      "Version":{{"Fn::GetAtt":["Lt","LatestVersionNumber"]}}}},
    "VPCZoneIdentifier":[{{"Ref":"Subnet"}}]}}}}}},
  "Outputs":{{"AsgName":{{"Value":{{"Ref":"{GROUP}"}}}}}}}}"#
        )
    }
}

/// Whether a stack status is one the stack settles at, rather than one it passes through.
fn settled(status: &str) -> bool {
    status.ends_with("_COMPLETE") || status.ends_with("_FAILED")
}

/// The stack's status right now.
async fn stack_status(router: &MultiServiceRouter, stack: &str) -> String {
    let body = cfn(router, "DescribeStacks", &[("StackName", stack)]).await;
    element(&body, "StackStatus")
}

/// The stack's FAILED resource events, each as `logical id: status: reason` — what a
/// deployment that did not get where it was going has to say for itself.
async fn failed_events(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let body = cfn(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    members_of(&body)
        .into_iter()
        .filter_map(|event| {
            let status = elements(event, "ResourceStatus").into_iter().next()?;
            if !status.contains("FAILED") {
                return None;
            }
            let logical_id = elements(event, "LogicalResourceId").into_iter().next()?;
            let reason = elements(event, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some(format!("{logical_id}: {status}: {reason}"))
        })
        .collect()
}

/// The ids of the instances the group reports IN SERVICE right now.
///
/// Each entry is read inside the `<member>` that carries BOTH its id and its lifecycle state,
/// scoped to the group's own `Instances` list, so an id is never paired with another entry's
/// state.
async fn in_service(router: &MultiServiceRouter, group: &str) -> BTreeSet<String> {
    let body = asg(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    let mut serving = BTreeSet::new();
    for entry in block_of(&body, "Instances")
        .map(members_of)
        .unwrap_or_default()
    {
        let state = elements(entry, "LifecycleState").into_iter().next();
        let instance_id = elements(entry, "InstanceId").into_iter().next();
        if let (Some(state), Some(instance_id)) = (state, instance_id) {
            if state == IN_SERVICE {
                serving.insert(instance_id);
            }
        }
    }
    serving
}

/// Wait the cadence out before the NEXT look of a wait that has just taken look number `look`
/// of its [`LOOKS`] — and nothing at all when that was the last one, since what follows the
/// budget's final look is the wait's diagnosis rather than another cadence.
async fn before_the_next_look(look: usize) {
    if look + 1 < LOOKS {
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Poll the group until it reports `wanted` instances in service, answering their ids.
async fn wait_for_capacity(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: usize,
) -> BTreeSet<String> {
    let mut serving = BTreeSet::new();
    for look in 0..LOOKS {
        serving = in_service(router, group).await;
        if serving.len() >= wanted {
            return serving;
        }
        before_the_next_look(look).await;
    }
    panic!(
        "case {case:?}: looked {LOOKS} time(s) for {group} to report {wanted} {IN_SERVICE} \
         instance(s), the last look finding {serving:?}"
    );
}

/// Poll `DescribeStacks` until the stack reports a settled status, answering it.
async fn wait_for_settled(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let mut status = String::new();
    for look in 0..LOOKS {
        status = stack_status(router, stack).await;
        if settled(&status) {
            return status;
        }
        before_the_next_look(look).await;
    }
    panic!(
        "case {case:?}: looked {LOOKS} time(s) for the stack to settle: it is {status:?}, \
         with the failures {:?}",
        failed_events(router, stack).await
    );
}

/// Send one signal to the group, exactly as an instance's own bootstrap sends it: keyed by the
/// instance's id ("when you signal Amazon EC2 instances or Auto Scaling groups, specify the
/// instance ID that you are signaling as the unique ID").
async fn signal(router: &MultiServiceRouter, stack: &str, instance_id: &str) {
    cfn(
        router,
        "SignalResource",
        &[
            ("StackName", stack),
            ("LogicalResourceId", GROUP),
            ("UniqueId", instance_id),
            ("Status", "SUCCESS"),
        ],
    )
    .await;
}

/// The scaling processes the group reports as SUSPENDED right now
/// (`AutoScalingGroup$SuspendedProcesses`), by process name.
///
/// What this is read for is that the group is left able to LAUNCH: a replacement holds the
/// group's `Launch` process back while a batch's instances leave service, and a group that
/// never gets it back never reaches the capacity it is configured for again.
async fn suspended_processes(router: &MultiServiceRouter, group: &str) -> BTreeSet<String> {
    let body = asg(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    block_of(&body, "SuspendedProcesses")
        .map(members_of)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| elements(entry, "ProcessName").into_iter().next())
        .collect()
}

/// Deploy one row's stack and answer the group's name and the instances it is serving with.
async fn deployed(router: &MultiServiceRouter, row: &Row) -> (String, BTreeSet<String>) {
    cfn(
        router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template("1").as_str()),
        ],
    )
    .await;
    let status = wait_for_settled(router, row.case, row.stack).await;
    assert_eq!(
        status, "CREATE_COMPLETE",
        "case {:?}: expected the stack to create, with the failures {:?}",
        row.case,
        failed_events(router, row.stack).await
    );
    let body = cfn(router, "DescribeStacks", &[("StackName", row.stack)]).await;
    let group = outputs_of(&body)
        .get("AsgName")
        .unwrap_or_else(|| panic!("case {:?}: the stack publishes its group's name", row.case))
        .clone();
    let serving = wait_for_capacity(router, row.case, &group, row.desired).await;
    (group, serving)
}

/// ONE look at the group: what a single read of it reported, and when it was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Look {
    /// The instant the look was taken, which is what a dip's observed HOLD is read off
    /// ([`Watched::held`]). Only ever read as a lower bound on a span the emulator holds.
    at: Instant,
    /// How many instances the group reported in service.
    serving: usize,
    /// Whether the replacement had taken any of the instances the group started with out of
    /// service by the time of this look, which is what tells a batch's DIP apart from the group
    /// not yet holding the capacity a replacement borrows.
    replacing: bool,
}

/// The shape a run of looks saw, for a failure to report: each run of looks reporting the same
/// in-service count as that count and how many looks it was held for. What a reader moved
/// through, rather than one entry per look.
fn shape(looks: &[Look]) -> Vec<(usize, usize)> {
    let mut shape: Vec<(usize, usize)> = Vec::new();
    for look in looks {
        match shape.last_mut() {
            Some((serving, held)) if *serving == look.serving => *held += 1,
            _ => shape.push((look.serving, 1)),
        }
    }
    shape
}

/// What a client watching the group through the whole update saw.
struct Watched {
    /// The status the stack settled at.
    settled_at: String,
    /// Every look, in the order they were taken.
    looks: Vec<Look>,
}

/// What one run of looks that all found the same dip saw of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Held {
    /// How many looks IN A ROW found it: a dip the group HOLDS answers one read after another,
    /// where one it merely passes through is caught at most once.
    looks: usize,
    /// How long the run spanned, from its first look to its last. A LOWER bound on the span the
    /// emulator held the dip for: it leaves out whatever passed before the run's first look and
    /// after its last, so a host answering reads slowly observes less of the hold, never more.
    span: Duration,
}

impl Watched {
    /// How many looks found a batch holding the group below the capacity the replacement works
    /// at.
    fn dipped(&self, working: usize) -> usize {
        self.looks
            .iter()
            .filter(|look| look.replacing && look.serving < working)
            .count()
    }

    /// The most of a dip to `serving` instances any one run of looks saw: the run of consecutive
    /// looks that found the group held there, with a batch of it out of service, that spanned
    /// the longest.
    fn held(&self, serving: usize) -> Held {
        let mut longest = Held::default();
        let mut run: Option<(Instant, usize)> = None;
        for look in &self.looks {
            if !(look.replacing && look.serving == serving) {
                run = None;
                continue;
            }
            let (first, looks) = run.map_or((look.at, 1), |(first, looks)| (first, looks + 1));
            run = Some((first, looks));
            let held = Held {
                looks,
                span: look.at.saturating_duration_since(first),
            };
            if held.span >= longest.span {
                longest = held;
            }
        }
        longest
    }

    /// The lowest in-service count any look reported.
    fn floor(&self, default: usize) -> usize {
        self.looks
            .iter()
            .map(|look| look.serving)
            .min()
            .unwrap_or(default)
    }

    /// The highest in-service count any look reported.
    fn ceiling(&self) -> usize {
        self.looks
            .iter()
            .map(|look| look.serving)
            .max()
            .unwrap_or_default()
    }
}

/// Update one row's stack and WATCH the group until the stack settles: a look every
/// [`LOOK_AGAIN_AFTER`], each recording what the group reported and when, signalling any
/// replacement a signalled row's gate is waiting for exactly as that instance's own bootstrap
/// would.
///
/// The looks ARE the poll of the one condition this watch is about — the stack reaching a
/// settled status — so nothing here waits a span out: how many looks a row gets, and how much
/// of each batch's hold they find, is a matter of how long the emulator holds the batch and not
/// of how quickly the host answers a read.
async fn watched_update(
    router: &MultiServiceRouter,
    row: &Row,
    group: &str,
    originals: &BTreeSet<String>,
) -> Watched {
    cfn(
        router,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template("2").as_str()),
        ],
    )
    .await;
    let mut looks: Vec<Look> = Vec::new();
    let mut signalled: BTreeSet<String> = BTreeSet::new();
    let mut status = String::new();
    for look in 0..LOOKS {
        let serving = in_service(router, group).await;
        looks.push(Look {
            at: Instant::now(),
            serving: serving.len(),
            replacing: !originals.is_subset(&serving),
        });
        if row.wait_on_signals {
            for instance_id in serving.difference(originals) {
                if signalled.insert(instance_id.clone()) {
                    signal(router, row.stack, instance_id).await;
                }
            }
        }
        status = stack_status(router, row.stack).await;
        if settled(&status) {
            return Watched {
                settled_at: status,
                looks,
            };
        }
        before_the_next_look(look).await;
    }
    panic!(
        "case {:?}: looked {LOOKS} time(s) for the update to settle: it is {status:?} after \
         the in-service counts {:?}, with the failures {:?}",
        row.case,
        shape(&looks),
        failed_events(router, row.stack).await
    );
}

/// Deploy one row, update it while watching the group, and hold the whole replacement to the
/// rule: the dip is held at the capacity the batch leaves, a reader sees it there read after
/// read and for a good fraction of the span a batch's replacements take to come up, the floor is
/// never breached, the group is never taken past the capacity it works at, and the update
/// completes with every instance of the earlier configuration replaced.
pub(crate) async fn a_watched_rolling_update(row: &Row) {
    let case = row.case;
    let router = router();
    let (group, originals) = deployed(&router, row).await;
    assert_eq!(
        originals.len(),
        row.desired,
        "case {case:?}: expected the group to serve its desired capacity, got {originals:?}"
    );

    let watched = watched_update(&router, row, &group, &originals).await;
    // The in-service counts the looks reported, as the runs a reader moved through: what every
    // failure below prints.
    let counts = shape(&watched.looks);
    assert_eq!(
        watched.settled_at, "UPDATE_COMPLETE",
        "case {case:?}: expected the paced replacement to complete, got {:?} after the \
         in-service counts {counts:?}, with the failures {:?}",
        watched.settled_at,
        failed_events(&router, row.stack).await
    );

    // A reader got to look at the group several times per batch, which is what makes the
    // counts below evidence rather than one glance at a swap.
    let looks = watched.looks.len();
    assert!(
        looks >= LOOKS_PER_BATCH * row.batches,
        "case {case:?}: a client polling the group must get at least {LOOKS_PER_BATCH} look(s) \
         per batch of the {} this replacement takes, got {looks} ({counts:?})",
        row.batches
    );
    let dipped = watched.dipped(row.working);
    assert!(
        dipped >= DIPPED_LOOKS_PER_BATCH * row.batches,
        "case {case:?}: at least {DIPPED_LOOKS_PER_BATCH} look(s) per batch must find the group \
         held below the {} instance(s) it works at, got {dipped} of {looks} ({counts:?})",
        row.working
    );
    // ...and the dip is HELD rather than passed through: looks ONE AFTER ANOTHER found the group
    // at the count the batch leaves it at, and they span at least half the span the emulator
    // gives a batch's replacements to come up — the dip a canary or a deployment gate reading the
    // group has to be able to catch and then keep reading, which a dip of a moment is not.
    let held = watched.held(row.dipped_to());
    assert!(
        held.looks >= DIPPED_LOOKS_PER_BATCH,
        "case {case:?}: the dip to {} in-service instance(s) must be held across at least \
         {DIPPED_LOOKS_PER_BATCH} look(s) in a row, the longest held run being {} ({counts:?})",
        row.dipped_to(),
        held.looks
    );
    assert!(
        held.span >= HELD_AT_LEAST,
        "case {case:?}: the dip to {} in-service instance(s) must be held for at least \
         {HELD_AT_LEAST:?} of the {BATCH_REPLACEMENT:?} a batch's replacements take to come up, \
         and the looks that found it span only {:?} ({counts:?})",
        row.dipped_to(),
        held.span
    );

    // The deepest the group was taken is exactly the batch the policy allows: a lower count
    // means a batch larger than `MaxBatchSize`, and the capacity it works at means nothing was
    // ever taken out of service — the replacements were launched before the instances they
    // replace left, which this policy does not do.
    let floor = watched.floor(row.working);
    assert_eq!(
        floor,
        row.dipped_to(),
        "case {case:?}: expected the replacement to hold the group at {} in-service \
         instance(s) — the {} it works at less the batch of {} — got {floor} ({counts:?})",
        row.dipped_to(),
        row.working,
        row.batch
    );
    assert!(
        floor >= row.min_instances_in_service,
        "case {case:?}: the replacement must keep at least {} instance(s) in service, got \
         {floor} ({counts:?})",
        row.min_instances_in_service
    );
    // ...and it never took the group PAST the capacity it works at: this policy replaces in
    // place, and borrows capacity only where the floor leaves it nothing to spare — which its
    // `MaxSize` is the ceiling on.
    let ceiling = watched.ceiling();
    assert!(
        ceiling <= row.working && row.working <= row.max_size,
        "case {case:?}: the replacement must not take the group past the {} instance(s) it \
         works at (its MaxSize is {}), got {ceiling} ({counts:?})",
        row.working,
        row.max_size
    );

    // The replacement really happened: the group is back to its capacity, serving none of the
    // instances it started with.
    let serving = wait_for_capacity(&router, case, &group, row.desired).await;
    assert_eq!(
        serving.len(),
        row.desired,
        "case {case:?}: the group must be back to its desired capacity, got {serving:?}"
    );
    assert!(
        serving.is_disjoint(&originals),
        "case {case:?}: the replacement must leave none of the original instances {originals:?} \
         in the group, which is serving {serving:?}"
    );
    // ...and the group is left able to LAUNCH: what paced the batches is a hold on the process
    // that launches, and a hold the replacement did not lift would leave the group unable to
    // reach the capacity it is configured for ever again.
    let suspended = suspended_processes(&router, &group).await;
    assert!(
        suspended.is_empty(),
        "case {case:?}: the finished replacement must leave the group's scaling processes \
         running, got {suspended:?} suspended"
    );
}

#[tokio::test]
async fn a_single_batch_rolling_update_holds_the_group_out_of_service_while_it_replaces() {
    a_watched_rolling_update(&Row {
        case: "one instance replaced in one batch, nothing having to stay in service",
        stack: "rolling-pacing-one-by-one",
        desired: 1,
        max_size: 2,
        max_batch_size: 1,
        min_instances_in_service: 0,
        wait_on_signals: false,
        batch: 1,
        // The group can spare its one instance, so it replaces in place and never holds more
        // than it was declared with.
        working: 1,
        batches: 1,
    })
    .await;
}

#[tokio::test]
async fn a_rolling_update_holds_each_batchs_dip_at_the_floor_it_declares() {
    a_watched_rolling_update(&Row {
        case: "two instances replaced one at a time, one of them always in service",
        stack: "rolling-pacing-two-by-one",
        desired: 2,
        max_size: 3,
        max_batch_size: 1,
        min_instances_in_service: 1,
        wait_on_signals: false,
        batch: 1,
        working: 2,
        batches: 2,
    })
    .await;
}

#[tokio::test]
async fn a_signal_gated_rolling_update_is_paced_batch_by_batch_as_well() {
    a_watched_rolling_update(&Row {
        case: "three instances replaced two at a time, each batch gated on its own signals",
        stack: "rolling-pacing-three-by-two",
        desired: 3,
        max_size: 4,
        max_batch_size: 2,
        min_instances_in_service: 1,
        wait_on_signals: true,
        // The group can spare two above its floor, so the first batch takes two and the last
        // instance is the second batch's.
        batch: 2,
        working: 3,
        batches: 2,
    })
    .await;
}

/// The row the CANCELLED replacement is driven on: one instance replaced at a time, so the
/// cancellation lands while a batch is being held.
const CANCELLED: Row = Row {
    case: "a replacement cancelled while a batch is holding the group below its capacity",
    stack: "rolling-pacing-cancelled",
    desired: 2,
    max_size: 3,
    max_batch_size: 1,
    min_instances_in_service: 1,
    wait_on_signals: false,
    batch: 1,
    working: 2,
    batches: 2,
};

#[tokio::test]
async fn a_replacement_cancelled_mid_batch_leaves_the_group_able_to_launch_again() {
    let row = &CANCELLED;
    let case = row.case;
    let router = router();
    let (group, originals) = deployed(&router, row).await;
    cfn(
        &router,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template("2").as_str()),
        ],
    )
    .await;

    // Wait for a batch to be IN the hold: the group is below the capacity it is configured
    // for, which is where the replacement is holding its launches back.
    let mut in_the_hold = false;
    for look in 0..LOOKS {
        let serving = in_service(&router, &group).await;
        if serving.len() < row.desired {
            in_the_hold = true;
            break;
        }
        before_the_next_look(look).await;
    }
    assert!(
        in_the_hold,
        "case {case:?}: looked {LOOKS} time(s) for a batch to take the group below its \
         capacity of {}, with the stack at {:?}",
        row.desired,
        stack_status(&router, row.stack).await
    );

    // "CancelUpdateStack cancels an update on the specified stack": the operation that was
    // holding the group's launches back is over, so what it was holding back is owed to the
    // group whatever became of that operation.
    cfn(
        &router,
        "CancelUpdateStack",
        &[("StackName", row.stack)],
    )
    .await;
    let status = wait_for_settled(&router, case, row.stack).await;
    assert_eq!(
        status, "UPDATE_ROLLBACK_COMPLETE",
        "case {case:?}: expected the cancelled update to roll back, got {status:?} with the \
         failures {:?}",
        failed_events(&router, row.stack).await
    );
    let suspended = suspended_processes(&router, &group).await;
    assert!(
        suspended.is_empty(),
        "case {case:?}: the cancelled replacement must leave the group's scaling processes \
         running, got {suspended:?} suspended"
    );
    // ...which is what lets the group reach the capacity it is configured for again, the batch
    // that was in flight replaced or not.
    let serving = wait_for_capacity(&router, case, &group, row.desired).await;
    assert_eq!(
        serving.len(),
        row.desired,
        "case {case:?}: the group must reach its desired capacity again after the cancellation, \
         got {serving:?} against the original {originals:?}"
    );
}

/// The row the CONCURRENTLY WATCHED replacement is driven on: the floor leaves the group
/// nothing to spare, so every batch has to launch before it terminates — the shape where a
/// second batch taken out of service at the same time as the first is visible as a group below
/// the floor its policy states.
const CONCURRENTLY_WATCHED: Row = Row {
    case: "a replacement watched by several clients at once",
    stack: "rolling-pacing-concurrent-readers",
    desired: 2,
    max_size: 3,
    max_batch_size: 1,
    min_instances_in_service: 2,
    wait_on_signals: true,
    batch: 1,
    working: 3,
    batches: 2,
};

/// How many clients report the stack's progress at the same instant in the case below: more
/// than one, which is all the rule needs, and few enough that each round of looks is one round
/// of the replacement's own passes.
const CONCURRENT_READERS: usize = 4;

/// The row the concurrently reported replacement is ALSO driven on: the floor leaves the group
/// one instance to spare, so every batch replaces IN PLACE — the shape where a second batch
/// taken out of service at the same time as the first is visible as a group one below the floor
/// rather than as one that never borrowed the capacity it was going to replace into.
const CONCURRENTLY_WATCHED_IN_PLACE: Row = Row {
    case: "a replacement watched by several clients at once, replacing in place",
    stack: "rolling-pacing-concurrent-readers-in-place",
    desired: 2,
    max_size: 3,
    max_batch_size: 1,
    min_instances_in_service: 1,
    wait_on_signals: false,
    batch: 1,
    working: 2,
    batches: 2,
};

/// Deploy one row, update it with [`CONCURRENT_READERS`] clients reporting the stack's progress
/// at the same instant, and hold the replacement to the floor its policy states.
///
/// Nothing here waits a span out: every round of reports IS the poll of the one condition this
/// wait is about — the stack settling — and the budget is a count of rounds
/// ([`LOOKS`]) rather than an instant of the wall clock, because the passes that carry the
/// replacement forward are driven by those very reports.
async fn a_concurrently_reported_replacement(row: &Row) {
    let case = row.case;
    let router = router();
    let (group, originals) = deployed(&router, row).await;

    cfn(
        &router,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template("2").as_str()),
        ],
    )
    .await;

    let mut counts: Vec<usize> = Vec::new();
    let mut signalled: BTreeSet<String> = BTreeSet::new();
    let mut settled_at: Option<String> = None;
    let mut reported: [String; CONCURRENT_READERS] = Default::default();
    for look in 0..LOOKS {
        // Several clients report the stack at the same instant, which is several passes of the
        // one replacement deciding what the group owes. As many of them as this round's array
        // holds, which is what [`CONCURRENT_READERS`] states.
        let (first, second, third, fourth) = tokio::join!(
            stack_status(&router, row.stack),
            stack_status(&router, row.stack),
            stack_status(&router, row.stack),
            stack_status(&router, row.stack),
        );
        reported = [first, second, third, fourth];

        let serving = in_service(&router, &group).await;
        counts.push(serving.len());
        if row.wait_on_signals {
            for instance_id in serving.difference(&originals) {
                if signalled.insert(instance_id.clone()) {
                    signal(&router, row.stack, instance_id).await;
                }
            }
        }
        if let Some(status) = reported.iter().find(|status| settled(status)) {
            settled_at = Some(status.clone());
            break;
        }
        before_the_next_look(look).await;
    }
    let Some(settled_at) = settled_at else {
        panic!(
            "case {case:?}: looked {LOOKS} time(s) for the update to settle: it is \
             {reported:?} after the in-service counts {counts:?}, with the failures {:?}",
            failed_events(&router, row.stack).await
        );
    };

    assert_eq!(
        settled_at, "UPDATE_COMPLETE",
        "case {case:?}: expected the paced replacement to complete, got {settled_at:?} after \
         the in-service counts {counts:?}, with the failures {:?}",
        failed_events(&router, row.stack).await
    );
    // The floor is the whole of this case: whatever the looks caught, none of them may have
    // found the group below the capacity the batch its policy allows leaves — which is also at
    // or above the `MinInstancesInService` the policy states.
    let floor = counts.iter().copied().min().unwrap_or(row.working);
    assert!(
        floor >= row.dipped_to(),
        "case {case:?}: expected the group never to be taken below {} in-service instance(s) — \
         the {} it works at less the batch of {} — got {floor} ({counts:?})",
        row.dipped_to(),
        row.working,
        row.batch
    );
    assert!(
        floor >= row.min_instances_in_service,
        "case {case:?}: expected the group never to be taken below the \
         MinInstancesInService of {}, got {floor} ({counts:?})",
        row.min_instances_in_service
    );
    // And the replacement really ran: every instance of the earlier configuration is gone and
    // the group is back to the capacity it was declared with.
    let serving = wait_for_capacity(&router, case, &group, row.desired).await;
    assert!(
        serving.is_disjoint(&originals),
        "case {case:?}: expected every instance of the earlier configuration replaced, got \
         {serving:?} against the original {originals:?}"
    );
}

/// RULE, held under concurrency: the pacing belongs to the REPLACEMENT, not to the client
/// watching it. Every operation that reports a stack's progress drives a pass of the
/// replacement, so several clients reporting it at once decide steps over one group — and the
/// floor the policy states holds whatever that number is, because a batch one pass has taken is
/// a batch the next pass sees. Two passes each taking a batch of their own would put the group
/// below `MinInstancesInService` while `MaxBatchSize` is 1, which is what this case would see.
#[tokio::test]
async fn the_floor_holds_while_several_clients_report_the_stacks_progress_at_once() {
    a_concurrently_reported_replacement(&CONCURRENTLY_WATCHED).await;
}

/// The same rule where the group has an instance to SPARE above its floor, so the batches
/// replace in place and the dip is the group's own capacity less the batch rather than the
/// capacity it borrowed: the concurrency a replacement is decided under is not a property of
/// the shape one row happens to take, and a second pass taking a batch of its own shows here as
/// a group one below the `MinInstancesInService` its policy states.
#[tokio::test]
async fn the_floor_holds_under_concurrent_reports_for_a_replacement_in_place() {
    a_concurrently_reported_replacement(&CONCURRENTLY_WATCHED_IN_PLACE).await;
}
