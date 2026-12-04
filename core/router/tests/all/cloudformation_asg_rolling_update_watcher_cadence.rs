// SPDX-License-Identifier: CC0-1.0

//! What a client watching a deploy ON ITS OWN CADENCE sees while a stack update governed by an
//! `UpdatePolicy`'s `AutoScalingRollingUpdate` replaces an Auto Scaling group's instances.
//!
//! The RULE under test: **a state this emulator's clock holds a resource in SO THAT a client can
//! read it has to outlast several LOOKS of the client that state exists for** — a hold shorter
//! than one look is missed by a watcher whose looks straddle it, and the state is then modelled
//! but unobservable. A rolling update's batch is exactly such a state: the policy exists so the
//! replacement is PACED, and the pacing is only a guarantee while a client can read it. So a
//! client that reads `DescribeAutoScalingGroups` every [`WATCHER_LOOK`] — the cadence a canary, a
//! health check or a deployment gate watches a replacement of this length on — gets several looks
//! per batch while the stack reports `UPDATE_IN_PROGRESS`, finds the group held at
//! `DesiredCapacity` minus the batch the policy allows in them, never below the
//! `MinInstancesInService` the policy states and never above the capacity the replacement works
//! at — and sees the stack SETTLE inside the looks it gives one deploy ([`PATIENT_LOOKS`]), since
//! none of what the policy promises can be read off a stack that has not settled.
//!
//! The looks here are the CLIENT's own: this suite's cadence is written from what such a client
//! does rather than derived from the emulator's state, so a replacement that fitted between two
//! looks would fail these rows however fast the emulator ran. That is the one thing
//! `cloudformation_asg_rolling_update_pacing.rs` beside this file cannot say — its looks follow
//! the emulator's own span — and the batch BOUNDARIES themselves are
//! `cloudformation_asg_rolling_update_batches.rs`'s, which neither row here re-pins.
//!
//! Nothing in this suite releases a batch: every instance signals through its OWN boot
//! configuration, exactly as the bootstrap AWS documents does ("you can use the `cfn-signal`
//! helper script … to signal", `aws cloudformation signal-resource` for an instance with the
//! CLI), so each batch is gated on the replacements' own signals under
//! `MinSuccessfulInstancesPercent: 100` and `WaitOnResourceSignals`.
//!
//! The rows span what the rule generalises over: how many instances the group holds (one and
//! two), the floor that must stay in service (none and one), how many batches the replacement
//! therefore takes (one and two), and what the replacements' bootstrap REPORTS — the success
//! that carries the update through to every instance of the new configuration, and the failure
//! that cancels it and leaves the group on the configuration it was serving before.
//!
//! Every wait polls for the CONDITION it is about; no row asserts on elapsed time.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{block_of, element, elements, form_encode, members_of, outputs_of};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The Availability Zone of that Region the rows' groups hold their capacity in.
const ZONE: &str = "us-west-2a";

/// The API versions the three services' query requests carry.
const CFN_VERSION: &str = "2010-05-15";
const ASG_VERSION: &str = "2011-01-01";
const EC2_VERSION: &str = "2016-11-15";

/// The image and instance type the declared launch data names.
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The lifecycle state a group reports an instance of its own capacity in once it is serving
/// ("`InService` — The instance is running and in service", `Instance$LifecycleState`).
const IN_SERVICE: &str = "InService";

/// The state Amazon EC2 reports an instance that is up in (`InstanceState$Name`), which is what
/// every instance the replacement left the group with has to be in.
const RUNNING: &str = "running";

/// The logical ids the templates declare the group and its launch template under.
const GROUP: &str = "Asg";
const LAUNCH_TEMPLATE: &str = "Lt";

/// How often a client WATCHING a deploy looks at the group.
///
/// The cadence belongs to the CLIENT, not to the emulator: a canary, a health check or a
/// deployment gate holding an update to the floor its policy promises reads the group every few
/// seconds while the stack reports the update in flight. It is what the batch's hold has to
/// outlast, so it is written here rather than derived from the emulator's own span.
///
/// A couple of seconds rather than the tens a client watching a fleet replaced over MINUTES
/// would use, because the whole replacement is over in tens of seconds here: the operation has to
/// reach a terminal status inside the wait the client that started it gives a deploy, so its
/// batches share one bounded window rather than each taking a span of its own, and a watcher of
/// such a replacement looks at the rate the thing it is watching moves. A client whose looks are
/// slower than its own deploy is a client that sees the deploy's outcome, not its pacing.
const WATCHER_LOOK: Duration = Duration::from_secs(2);

/// How many of those looks one batch must leave a client, and how many of them must find the
/// group held below the capacity the replacement works at.
///
/// More than one look per batch, because a hold caught at most once is a hold a watcher whose
/// looks fall either side of it misses; and at least one of them inside the dip, which is what
/// makes the floor something a client can check rather than infer.
const LOOKS_PER_BATCH: usize = 2;
const DIPPED_LOOKS_PER_BATCH: usize = 1;

/// How many looks such a client gives ONE replacement before it calls the deploy hung.
///
/// The other half of the same rule: a pacing a client can read is worth nothing on an operation
/// that outlasts the wait that client gives it. A deployment gate, a canary or a waiter blocks on
/// the stack reaching a terminal `UPDATE_*` status, and nothing the policy promises — the floor
/// under each dip, the ceiling the group never surges past, the rollback a failed signal earns —
/// can be read off a stack that has not settled. So the batches of one replacement share a
/// bounded window rather than each taking a span of its own, and a client watching it reads the
/// group a bounded number of times before it settles. Generous: several times the looks a
/// replacement of these rows' size takes.
const PATIENT_LOOKS: usize = 30;

/// How long a row gives one stack operation, and how often it polls for a condition that is not
/// a client's own look. Generous — a replacement takes about one span per batch — and only here
/// so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(50);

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

/// One Amazon EC2 operation that must succeed.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "ec2", EC2_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "Amazon EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// What the replacements' own bootstrap REPORTS: the success of an instance that came up, or the
/// failure of its own bootstrap — "the status of the signal, which is either success or failure"
/// (`SignalResource$Status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bootstrap {
    Succeeds,
    Fails,
}

impl Bootstrap {
    /// The status the invocation states.
    fn status(self) -> &'static str {
        match self {
            Self::Succeeds => "SUCCESS",
            Self::Fails => "FAILURE",
        }
    }
}

/// One row: a group of `desired` instances whose declaration asks for the batch size and the
/// floor named here, replaced onto a configuration whose instances report `reports`.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `DesiredCapacity`: how many instances the group holds, and the size the replacement
    /// leaves it at.
    desired: usize,
    /// `MaxSize`: "the maximum size of the group".
    max_size: usize,
    /// `MaxBatchSize`: "the maximum number of instances that CloudFormation updates".
    max_batch_size: usize,
    /// `MinInstancesInService`: "the minimum number of instances that must be in service within
    /// the Auto Scaling group while CloudFormation updates old instances".
    min_instances_in_service: usize,
    /// How many batches the whole replacement takes.
    batches: usize,
    /// What the instances of the configuration the UPDATE puts in force report.
    reports: Bootstrap,
}

impl Row {
    /// The in-service count the group is held at while one batch is replaced: its capacity less
    /// the batch the policy allows, which is capped by what the group can spare above its floor.
    fn dipped_to(&self) -> usize {
        let batch = self
            .max_batch_size
            .min(self.desired - self.min_instances_in_service);
        self.desired - batch
    }

    /// The boot configuration of an instance of `generation`, which signals the group it belongs
    /// to exactly as an instance with the CLI does.
    fn boot_program(&self, generation: &str, reports: Bootstrap) -> String {
        format!(
            "#!/bin/bash\\n# generation {generation}\\nINSTANCE_ID=$(curl -s \
             http://169.254.169.254/latest/meta-data/instance-id)\\naws cloudformation \
             signal-resource --stack-name {stack} --logical-resource-id {GROUP} --unique-id \
             $INSTANCE_ID --status {status}\\n",
            stack = self.stack,
            status = reports.status(),
        )
    }

    /// The template this row deploys. `generation` decides the launch template's `UserData` —
    /// part of the launch template's data, so changing it gives the template a new VERSION and
    /// the group's own `LaunchTemplate` property a new version to point at: a change to the
    /// launch configuration, which is what the policy applies to.
    fn template(&self, generation: &str, reports: Bootstrap) -> String {
        let Row {
            desired,
            max_size,
            max_batch_size,
            min_instances_in_service,
            ..
        } = self;
        let boot = self.boot_program(generation, reports);
        format!(
            r#"{{"Resources":{{
  "{LAUNCH_TEMPLATE}":{{"Type":"AWS::EC2::LaunchTemplate","Properties":{{
    "LaunchTemplateData":{{"ImageId":"{IMAGE_ID}","InstanceType":"{INSTANCE_TYPE}",
      "UserData":{{"Fn::Base64":"{boot}"}}}}}}}},
  "{GROUP}":{{"Type":"AWS::AutoScaling::AutoScalingGroup",
    "CreationPolicy":{{"ResourceSignal":{{"Count":{desired},"Timeout":"PT15M"}}}},
    "UpdatePolicy":{{"AutoScalingRollingUpdate":{{
      "MaxBatchSize":{max_batch_size},
      "MinInstancesInService":{min_instances_in_service},
      "MinSuccessfulInstancesPercent":100,
      "PauseTime":"PT10M",
      "WaitOnResourceSignals":true}}}},
    "Properties":{{
      "MinSize":"1","MaxSize":"{max_size}","DesiredCapacity":"{desired}",
      "AvailabilityZones":["{ZONE}"],
      "LaunchTemplate":{{"LaunchTemplateId":{{"Ref":"{LAUNCH_TEMPLATE}"}},
        "Version":{{"Fn::GetAtt":["{LAUNCH_TEMPLATE}","LatestVersionNumber"]}}}}}}}}}},
  "Outputs":{{"AsgName":{{"Value":{{"Ref":"{GROUP}"}}}},
    "LtId":{{"Value":{{"Ref":"{LAUNCH_TEMPLATE}"}}}}}}}}"#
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

/// The stack's FAILED resource events, each as `logical id: status: reason` — what a deployment
/// that did not get where it was going has to say for itself.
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

/// Every resource event the stack has recorded, each as `logical id: status: reason` — the
/// whole account of what a deployment did, which is what a row that did not end where it was
/// going reports.
async fn event_trail(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let body = cfn(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    members_of(&body)
        .into_iter()
        .filter_map(|event| {
            let status = elements(event, "ResourceStatus").into_iter().next()?;
            let logical_id = elements(event, "LogicalResourceId").into_iter().next()?;
            let reason = elements(event, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some(format!("{logical_id}: {status}: {reason}"))
        })
        .collect()
}

/// The group as Amazon EC2 Auto Scaling reports it right now.
async fn described(router: &MultiServiceRouter, group: &str) -> String {
    asg(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await
}

/// The ids of the instances the group reports IN SERVICE right now.
///
/// Each entry is read inside the `<member>` that carries BOTH its id and its lifecycle state,
/// scoped to the group's own `Instances` list, so an id is never paired with another entry's
/// state.
fn in_service_of(described: &str) -> BTreeSet<String> {
    let mut serving = BTreeSet::new();
    for entry in block_of(described, "Instances")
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

/// [`in_service_of`] for the group as it is right now.
async fn in_service(router: &MultiServiceRouter, group: &str) -> BTreeSet<String> {
    in_service_of(&described(router, group).await)
}

/// The launch template version the group launches from right now
/// (`LaunchTemplateSpecification$Version`), which is what the group is PINNED to.
async fn launch_template_version(router: &MultiServiceRouter, group: &str) -> String {
    let body = described(router, group).await;
    let specification = block_of(&body, "LaunchTemplate").unwrap_or_default();
    elements(specification, "Version")
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Poll the group until it reports `wanted` instances in service, answering their ids.
async fn wait_for_capacity(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: usize,
) -> BTreeSet<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let serving = in_service(router, group).await;
        if serving.len() >= wanted {
            return serving;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {group} to report {wanted} {IN_SERVICE} instance(s), got \
             {serving:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Poll `DescribeStacks` until the stack reports a settled status, answering it.
async fn wait_for_settled(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let status = stack_status(router, stack).await;
        if settled(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never settled: it is {status:?}, with the failures {:?}",
            failed_events(router, stack).await
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The state Amazon EC2 reports for one instance (`InstanceState$Name`).
///
/// Read out of a `DescribeInstances` that named exactly that instance, inside the instance's own
/// `instanceState` block: a `<name>` elsewhere in the answer is another member's.
async fn instance_state(router: &MultiServiceRouter, instance_id: &str) -> String {
    let body = ec2(router, "DescribeInstances", &[("InstanceId.1", instance_id)]).await;
    block_of(&body, "instanceState")
        .map(|state| element(state, "name"))
        .unwrap_or_default()
}

/// The boot configuration ONE version of a launch template carries, as Amazon EC2 holds it
/// (`ResponseLaunchTemplateData$UserData`, encoded exactly as the declaration encoded it), which
/// is what every instance launched from that version boots with.
async fn user_data_of(router: &MultiServiceRouter, template_id: &str, version: &str) -> String {
    let body = ec2(
        router,
        "DescribeLaunchTemplateVersions",
        &[
            ("LaunchTemplateId", template_id),
            ("LaunchTemplateVersion.1", version),
        ],
    )
    .await;
    element(&body, "userData")
}

/// One value the stack publishes.
async fn stack_output(router: &MultiServiceRouter, row: &Row, key: &str) -> String {
    let body = cfn(router, "DescribeStacks", &[("StackName", row.stack)]).await;
    outputs_of(&body)
        .get(key)
        .unwrap_or_else(|| panic!("case {:?}: the stack publishes {key}", row.case))
        .clone()
}

/// Deploy one row's generation-1 stack and answer its group's name and the instances it serves.
async fn deployed(router: &MultiServiceRouter, row: &Row) -> (String, BTreeSet<String>) {
    cfn(
        router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            (
                "TemplateBody",
                row.template("1", Bootstrap::Succeeds).as_str(),
            ),
        ],
    )
    .await;
    let status = wait_for_settled(router, row.case, row.stack).await;
    assert_eq!(
        status, "CREATE_COMPLETE",
        "case {:?}: expected the signalled create to complete, with the failures {:?}",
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

/// What a client looking every [`WATCHER_LOOK`] saw of the whole update.
struct Watched {
    /// The status the stack settled at.
    settled_at: String,
    /// The in-service count each look reported, in the order they were taken.
    counts: Vec<usize>,
}

/// Update one row's stack onto generation 2 and watch the group on a CLIENT's cadence until the
/// stack settles: one look per [`WATCHER_LOOK`], each recording what that look saw.
async fn watched_update(router: &MultiServiceRouter, row: &Row, group: &str) -> Watched {
    cfn(
        router,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template("2", row.reports).as_str()),
        ],
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    let mut counts = Vec::new();
    loop {
        counts.push(in_service(router, group).await.len());
        let status = stack_status(router, row.stack).await;
        if settled(&status) {
            return Watched {
                settled_at: status,
                counts,
            };
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the update never settled: it is {status:?} after the in-service counts \
             {counts:?}, with the failures {:?}",
            row.case,
            failed_events(router, row.stack).await
        );
        tokio::time::sleep(WATCHER_LOOK).await;
    }
}

/// Hold one row whose replacements report a SUCCESSFUL bootstrap to the rule: a client looking on
/// its own cadence gets several looks per batch, finds the dip the policy allows in them, and the
/// update then leaves every instance replaced, serving, and launched from the new configuration.
async fn a_watched_rolling_update(row: &Row) {
    let case = row.case;
    let router = router();
    let (group, originals) = deployed(&router, row).await;
    assert_eq!(
        originals.len(),
        row.desired,
        "case {case:?}: expected the group to serve its desired capacity, got {originals:?}"
    );
    let created_version = launch_template_version(&router, &group).await;

    let watched = watched_update(&router, row, &group).await;
    let counts = &watched.counts;
    assert_eq!(
        watched.settled_at, "UPDATE_COMPLETE",
        "case {case:?}: expected the paced replacement to complete, got {:?} after the in-service \
         counts {counts:?}, with the failures {:?}",
        watched.settled_at,
        failed_events(&router, row.stack).await
    );

    // A client looking on its OWN cadence got several looks at each batch, which is what makes
    // the counts below evidence rather than one glance at a swap.
    let looks = counts.len();
    assert!(
        looks >= LOOKS_PER_BATCH * row.batches,
        "case {case:?}: a client looking every {WATCHER_LOOK:?} must get at least \
         {LOOKS_PER_BATCH} look(s) per batch of the {} this replacement takes, got {looks} \
         ({counts:?})",
        row.batches
    );
    assert!(
        looks <= PATIENT_LOOKS,
        "case {case:?}: the replacement must settle inside the {PATIENT_LOOKS} look(s) a client \
         watching every {WATCHER_LOOK:?} gives one, got {looks} ({counts:?})"
    );
    let dipped = counts
        .iter()
        .filter(|count| **count < row.desired)
        .count();
    assert!(
        dipped >= DIPPED_LOOKS_PER_BATCH * row.batches,
        "case {case:?}: at least {DIPPED_LOOKS_PER_BATCH} look(s) per batch must find the group \
         held below the {} instance(s) it serves, got {dipped} of {looks} ({counts:?})",
        row.desired
    );

    // The deepest such a client saw the group taken is exactly the batch the policy allows:
    // lower means a batch larger than `MaxBatchSize`, and the capacity it works at means nothing
    // was ever taken out of service — the replacements were launched before the instances they
    // replace left, which this policy does not do.
    let floor = counts.iter().copied().min().unwrap_or(row.desired);
    assert_eq!(
        floor,
        row.dipped_to(),
        "case {case:?}: expected the replacement to hold the group at {} in-service instance(s) \
         — the {} it serves less the batch `MaxBatchSize` of {} allows — got {floor} ({counts:?})",
        row.dipped_to(),
        row.desired,
        row.max_batch_size
    );
    assert!(
        floor >= row.min_instances_in_service,
        "case {case:?}: the replacement must keep at least {} instance(s) in service, got {floor} \
         ({counts:?})",
        row.min_instances_in_service
    );
    let ceiling = counts.iter().copied().max().unwrap_or_default();
    assert!(
        ceiling <= row.desired,
        "case {case:?}: this policy replaces in place, so the group must never be taken past the \
         {} instance(s) it serves, got {ceiling} ({counts:?})",
        row.desired
    );

    // The replacement really happened: the group serves its capacity, none of it from the
    // instances it started with, every one of them running at Amazon EC2 ...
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
    for instance_id in &serving {
        let state = instance_state(&router, instance_id).await;
        assert_eq!(
            state, RUNNING,
            "case {case:?}: Amazon EC2 must report the replacement {instance_id} {RUNNING}, got \
             {state:?}"
        );
    }
    // ... and the group is PINNED to the launch template version the update put in force, whose
    // boot configuration is the one every instance it launches from now on comes up with.
    let updated_version = launch_template_version(&router, &group).await;
    assert_ne!(
        updated_version, created_version,
        "case {case:?}: expected the group to be pinned to a new launch template version, got \
         {updated_version:?} against the {created_version:?} it started on"
    );
    let template_id = stack_output(&router, row, "LtId").await;
    let serving_now = user_data_of(&router, &template_id, &updated_version).await;
    let served_before = user_data_of(&router, &template_id, &created_version).await;
    assert!(
        !serving_now.is_empty() && serving_now != served_before,
        "case {case:?}: expected version {updated_version:?} of {template_id} to carry the boot \
         configuration the update put in force, got {serving_now:?} against the \
         {served_before:?} of {created_version:?}"
    );
}

#[tokio::test]
async fn a_one_batch_rolling_update_is_observable_to_a_client_watching_on_its_own_cadence() {
    a_watched_rolling_update(&Row {
        case: "one instance replaced in one batch, nothing having to stay in service",
        stack: "watcher-cadence-one-by-one",
        desired: 1,
        max_size: 2,
        max_batch_size: 1,
        min_instances_in_service: 0,
        batches: 1,
        reports: Bootstrap::Succeeds,
    })
    .await;
}

#[tokio::test]
async fn every_batch_of_a_rolling_update_is_observable_to_a_client_watching_on_its_own_cadence() {
    a_watched_rolling_update(&Row {
        case: "two instances replaced one at a time, one of them always in service",
        stack: "watcher-cadence-two-by-one",
        desired: 2,
        max_size: 3,
        max_batch_size: 1,
        min_instances_in_service: 1,
        batches: 2,
        reports: Bootstrap::Succeeds,
    })
    .await;
}

/// The row the FAILURE leg is driven on: the instances of the configuration the update puts in
/// force report that their own bootstrap failed, which under `MinSuccessfulInstancesPercent: 100`
/// is the first batch failing the update.
const FAILING: Row = Row {
    case: "the replacements of the first batch report their own bootstrap failed",
    stack: "watcher-cadence-failed-bootstrap",
    desired: 2,
    max_size: 3,
    max_batch_size: 1,
    min_instances_in_service: 1,
    batches: 2,
    reports: Bootstrap::Fails,
};

/// RULE, on the leg the pacing exists for: a bad revision is caught at the FIRST batch. "A
/// failure signal causes CloudFormation to immediately fail the stack creation or update"
/// (`SignalResource$Status`), so the update is cancelled and rolled back — and the group is left
/// serving the launch template version it was serving before, never the one whose instances
/// reported their bootstrap failed.
#[tokio::test]
async fn a_batch_whose_replacements_report_a_failed_bootstrap_rolls_the_update_back() {
    let row = &FAILING;
    let case = row.case;
    let router = router();
    let (group, _originals) = deployed(&router, row).await;
    let template_id = stack_output(&router, row, "LtId").await;
    let created_version = launch_template_version(&router, &group).await;
    // The boot configuration the group was launching from before the update: what the rollback
    // has to leave it launching from, read as Amazon EC2 holds it rather than as the template
    // wrote it.
    let served_before = user_data_of(&router, &template_id, &created_version).await;
    assert!(
        !served_before.is_empty(),
        "case {case:?}: expected Amazon EC2 to hold a boot configuration for version \
         {created_version:?} of {template_id}"
    );

    let watched = watched_update(&router, row, &group).await;
    let counts = &watched.counts;
    assert_eq!(
        watched.settled_at, "UPDATE_ROLLBACK_COMPLETE",
        "case {case:?}: a batch whose replacements report their bootstrap failed must cancel the \
         update and roll the stack back, got {:?} after the in-service counts {counts:?}, with \
         the events {:?}",
        watched.settled_at,
        event_trail(&router, row.stack).await
    );
    // ...inside the looks a client watching the deploy gives it: a revision caught at the first
    // batch is only caught for a client that sees the stack settle.
    assert!(
        counts.len() <= PATIENT_LOOKS,
        "case {case:?}: the cancelled update must settle inside the {PATIENT_LOOKS} look(s) a \
         client watching every {WATCHER_LOOK:?} gives one, got {} ({counts:?})",
        counts.len()
    );
    // Nothing past the batch that failed was replaced, and the group is back to the capacity it
    // is configured for ...
    let serving = wait_for_capacity(&router, case, &group, row.desired).await;
    assert_eq!(
        serving.len(),
        row.desired,
        "case {case:?}: the group must be back to its desired capacity after the rollback, got \
         {serving:?}"
    );
    // ... launching from the CONFIGURATION it was serving before the cancelled update, which is
    // the whole point of catching the revision at the first batch: a group left pointing at the
    // revision whose instances reported their bootstrap failed is a group whose every later
    // launch brings that revision up again. The version NUMBER is not the rule — a revert may
    // put the configuration back as a version of its own — so what is read is the boot
    // configuration the version the group now launches from carries.
    let rolled_back_to = launch_template_version(&router, &group).await;
    let serving_now = user_data_of(&router, &template_id, &rolled_back_to).await;
    assert_eq!(
        serving_now, served_before,
        "case {case:?}: the rolled-back group must launch from the configuration it was serving \
         before the update: it is on version {rolled_back_to:?} of {template_id} (it started on \
         {created_version:?}), whose boot configuration is {serving_now:?} against the \
         {served_before:?} it was serving, with the events {:?}",
        event_trail(&router, row.stack).await
    );
}
