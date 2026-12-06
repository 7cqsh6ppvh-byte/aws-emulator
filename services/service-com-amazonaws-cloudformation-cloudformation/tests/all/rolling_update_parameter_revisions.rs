// SPDX-License-Identifier: CC0-1.0

//! The batched replacement an `UpdatePolicy`'s `AutoScalingRollingUpdate` asks for when the
//! revision that triggers it is stated by a template PARAMETER rather than by new template
//! text.
//!
//! RULE: **a batched replacement of an Auto Scaling group's instances is carried out whenever
//! the update REWRITES the configuration the group launches from, whatever states that
//! revision — new template text, or a new value for a parameter the template reads the
//! instances' boot configuration from, submitted with the body again or against the stack's own
//! template — and each leg of the flow a client drives reaches its terminal status inside the
//! wait that client gives a deploy: the signalled create completes on the signals the group's
//! own instances send, the paced update is readable while it runs and completes with the fleet
//! replaced, and the update whose replacements report their own bootstrap failed is rolled
//! back.** What CloudFormation paces is the change to the group's launch configuration — "to
//! specify how CloudFormation handles rolling updates for an Auto Scaling group, use the
//! `AutoScalingRollingUpdate` policy" — and a parameter is one of the three ways an update
//! states a revision (`UpdateStack` takes `TemplateBody`, `TemplateURL` or
//! `UsePreviousTemplate`, each "evaluated under the parameter values" the same call carries),
//! so which of them rewrote the boot configuration decides nothing about how the replacement
//! runs.
//!
//! Why a client cares: the deploy this policy exists for is a parameter bump — one template
//! kept under review, rolled forward by giving it a new revision value — and the client blocks
//! on `DescribeStacks` for each leg of it. An update that reaches no terminal status leaves
//! every waiter, deployment gate and canary hanging with nothing graded: not whether the fleet
//! was replaced, not whether the in-service floor held, not whether the failed signal rolled it
//! back. An update that reports success without replacing anything is worse, because a client
//! cannot tell it apart from the deploy it asked for.
//!
//! The rows span what the rule generalises over: how the update states the revision (the
//! template body submitted again, and the stack's own template reused), how many instances the
//! group holds and how many of them one batch takes. Every row resolves the AMI its instances
//! launch from the way a client does — the newest Amazon-owned AL2023 image Amazon EC2 reports
//! for the architecture it asks for — and reads the group through the service that OWNS it
//! while the stack reports the update in flight.

use std::time::{Duration, Instant};

use service_com_amazonaws_cloudformation_cloudformation::state::rolling_update::PACED_REPLACEMENT_WINDOW;
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    autoscaling, call, create_stack, ec2, member, router, xml_blocks, xml_text, xml_texts, REGION,
};

/// The logical ids the template below declares, which the signals name and the reads resolve.
const GROUP: &str = "Group";
const LAUNCH: &str = "Launch";

/// The lifecycle state a SERVING instance of a group is reported in ("`InService` — the instance
/// is running and in service", `Instance$LifecycleState`), and the state Amazon EC2 reports a
/// running instance in.
const IN_SERVICE: &str = "InService";
const RUNNING: &str = "running";

/// How a client resolves the image its instances boot from: the newest AVAILABLE image the
/// `amazon` owner publishes under the Amazon Linux 2023 name family, for one architecture.
///
/// The family's name form is Amazon EC2's own
/// (`al2023-ami-<version>-kernel-<kernel>-<architecture>`, as the published catalog of
/// `DescribeImages` reports it), and `Owner`/`Filter` are that call's own request members
/// (`smithy_query(query="operation", operation="DescribeImages")`: `Owners` is sent as `Owner`,
/// `Filters` as `Filter`).
const AMAZON: &str = "amazon";
const AVAILABLE: &str = "available";
const ARCHITECTURE: &str = "x86_64";
const AL2023_NAME_PATTERN: &str = "al2023-ami-2*-kernel-*-x86_64";

/// A published instance type, which is what Amazon EC2 launches from.
const INSTANCE_TYPE: &str = "t3.micro";

/// The availability zone the group is declared in, inside the Region these suites deploy in.
const ZONE: &str = "us-east-1a";

/// How long ONE leg of the flow is given to reach a terminal stack status.
///
/// Twice the window a whole batched replacement is paced over, plus room for the stack's own
/// transitions and the calls each batch makes on a loaded host — so what a row holds the
/// emulator to is the BOUND the rule states (a leg settles inside the wait a client gives a
/// deploy) with generous room inside it, and what each leg waits for is the STATUS rather than
/// any span of time.
const LEG_WINDOW: Duration = Duration::from_secs(PACED_REPLACEMENT_WINDOW.as_secs() * 2 + 10);

/// How often the client of this suite LOOKS at the stack and at the group: the cadence a
/// deployment gate reads them on while a deploy runs.
const LOOK: Duration = Duration::from_secs(1);

/// The template every row deploys, with the estate's sizes written in by [`template`].
///
/// The revision the rows roll forward is the `Generation` parameter the instances' boot
/// configuration reads, and the outcome those instances report is the `SignalExitCode`
/// parameter a conditional of that configuration turns into the status it signals — the shape
/// AWS documents the signalled bootstrap in (`cfn-init`, a test, then the signal carrying its
/// outcome), so the word the stack acts on is never a literal on the signalling line.
const TEMPLATE: &str = r#"
Parameters:
  Generation:
    Type: Number
    Default: 1
  SignalExitCode:
    Type: Number
    Default: 0
Resources:
  Launch:
    Type: AWS::EC2::LaunchTemplate
    Properties:
      LaunchTemplateData:
        ImageId: __IMAGE__
        InstanceType: __INSTANCE_TYPE__
        UserData:
          Fn::Base64: !Sub |
            #!/bin/bash
            set -u
            # revision ${Generation}
            EXIT_CODE=${SignalExitCode}
            if [ "$EXIT_CODE" = "0" ]; then
              STATUS=SUCCESS
            else
              STATUS=FAILURE
            fi
            INSTANCE_ID=$(curl -sS http://169.254.169.254/latest/meta-data/instance-id || echo "")
            aws cloudformation signal-resource --region __REGION__ --stack-name ${AWS::StackName} --logical-resource-id Group --unique-id "$INSTANCE_ID" --status "$STATUS"
  Group:
    Type: AWS::AutoScaling::AutoScalingGroup
    Properties:
      MinSize: "1"
      MaxSize: "__MAX_SIZE__"
      DesiredCapacity: "__DESIRED__"
      AvailabilityZones:
        - __ZONE__
      LaunchTemplate:
        LaunchTemplateId: !Ref Launch
        Version: !GetAtt Launch.LatestVersionNumber
    CreationPolicy:
      ResourceSignal:
        Count: __DESIRED__
        Timeout: PT15M
    UpdatePolicy:
      AutoScalingRollingUpdate:
        MaxBatchSize: __MAX_BATCH__
        MinInstancesInService: __MIN_IN_SERVICE__
        MinSuccessfulInstancesPercent: 100
        WaitOnResourceSignals: true
"#;

/// One row: a group whose instances a parameter-stated revision replaces.
struct Row {
    case: &'static str,
    /// The stack the row deploys, one of its own so the rows share nothing.
    stack: &'static str,
    /// How many instances the group holds, which is also the `DesiredCapacity` it is declared
    /// with and the `Count` its `CreationPolicy` waits for.
    instances: usize,
    /// `MaxBatchSize` and `MinInstancesInService`, as the policy states them.
    max_batch_size: usize,
    min_instances_in_service: usize,
    /// Whether the update SUBMITS the template body again, or states its revision against the
    /// stack's own template (`UsePreviousTemplate`).
    resubmits_the_body: bool,
}

/// The template of `row`, launching from `image`.
fn template(row: &Row, image: &str) -> String {
    TEMPLATE
        .replace("__IMAGE__", image)
        .replace("__INSTANCE_TYPE__", INSTANCE_TYPE)
        .replace("__REGION__", REGION)
        .replace("__ZONE__", ZONE)
        .replace("__MAX_SIZE__", &(row.instances * 2).to_string())
        .replace("__DESIRED__", &row.instances.to_string())
        .replace("__MAX_BATCH__", &row.max_batch_size.to_string())
        .replace("__MIN_IN_SERVICE__", &row.min_instances_in_service.to_string())
}

/// The parameter values one leg passes: the revision it rolls to, and the outcome its instances
/// report.
fn parameters(generation: u32, signal_exit_code: u32) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", "Generation"),
        member("Parameters.member.1.ParameterValue", &generation.to_string()),
        member("Parameters.member.2.ParameterKey", "SignalExitCode"),
        member(
            "Parameters.member.2.ParameterValue",
            &signal_exit_code.to_string(),
        ),
    ]
}

/// The id of the newest available Amazon-owned image of the AL2023 family for [`ARCHITECTURE`],
/// resolved the way a client resolves one.
async fn newest_al2023_image(case: &str, router: &MultiServiceRouter) -> String {
    let (code, body) = ec2(
        router,
        "DescribeImages",
        &[
            ("Owner.1", AMAZON),
            ("Filter.1.Name", "name"),
            ("Filter.1.Value.1", AL2023_NAME_PATTERN),
            ("Filter.2.Name", "state"),
            ("Filter.2.Value.1", AVAILABLE),
            ("Filter.3.Name", "architecture"),
            ("Filter.3.Value.1", ARCHITECTURE),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 to describe its images, got {code} {body}"
    );
    let newest = xml_texts(&body, "imageId")
        .into_iter()
        .zip(xml_texts(&body, "creationDate"))
        .max_by(|left, right| left.1.cmp(&right.1))
        .map(|(image_id, _)| image_id);
    newest.unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected an available {ARCHITECTURE} image named \
             {AL2023_NAME_PATTERN:?} published by {AMAZON}, got {body}"
        )
    })
}

/// The `StackStatus` the stack reports right now.
async fn stack_status(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStacks({stack}) to answer, got {code} {body}"
    );
    xml_text(&body, "StackStatus").unwrap_or_default()
}

/// One `DescribeAutoScalingGroups` answer about `group`.
async fn described(case: &str, router: &MultiServiceRouter, group: &str) -> String {
    let (code, body) = autoscaling(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 Auto Scaling to describe {group}, got {code} {body}"
    );
    body
}

/// The ids the group's owning service reports IN SERVICE in it, sorted.
async fn in_service(case: &str, router: &MultiServiceRouter, group: &str) -> Vec<String> {
    let body = described(case, router, group).await;
    let mut serving: Vec<String> = xml_texts(&body, "InstanceId")
        .into_iter()
        .zip(xml_texts(&body, "LifecycleState"))
        .filter(|(_, state)| state == IN_SERVICE)
        .map(|(instance_id, _)| instance_id)
        .collect();
    serving.sort();
    serving
}

/// The launch template version the GROUP itself launches from, read off its own
/// `LaunchTemplate` — the first one the answer carries, ahead of the specification each instance
/// reports.
async fn group_version(case: &str, router: &MultiServiceRouter, group: &str) -> String {
    let body = described(case, router, group).await;
    xml_blocks(&body, "LaunchTemplate")
        .first()
        .and_then(|specification| xml_text(specification, "Version"))
        .unwrap_or_else(|| panic!("case {case:?}: the group reports no launch template version: {body}"))
}

/// The physical id the stack reports for one of its resources.
async fn physical_id(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
    logical: &str,
) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackResource({logical}) to answer, got {code} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// The state Amazon EC2 reports one instance in.
async fn instance_state(case: &str, router: &MultiServiceRouter, instance_id: &str) -> String {
    let (code, body) = ec2(router, "DescribeInstances", &[("InstanceId.1", instance_id)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeInstances({instance_id}) to answer, got {code} {body}"
    );
    // Read inside the instance's own `instanceState`, since `name` is an element many members
    // carry.
    xml_blocks(&body, "instanceState")
        .into_iter()
        .next()
        .and_then(|state| xml_text(&state, "name"))
        .unwrap_or_default()
}

/// Every `logical:status:reason` triple the stack's event stream carries, which is the diagnosis
/// a failing assertion reports.
async fn event_trail(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    xml_blocks(&body, "member")
        .iter()
        .map(|event| {
            format!(
                "{}:{}:{}",
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                xml_text(event, "ResourceStatus").unwrap_or_default(),
                xml_text(event, "ResourceStatusReason").unwrap_or_default()
            )
        })
        .collect()
}

/// What a client watching one leg of the flow SAW: the status it settled in, and how many
/// instances the group was serving at each look while it ran.
struct Watched {
    settled: String,
    samples: Vec<usize>,
}

/// Poll the stack the way a client's waiter does — sampling the group at every look — and answer
/// what settled, failing the case when the leg is still in flight after [`LEG_WINDOW`].
async fn watched(case: &str, router: &MultiServiceRouter, stack: &str, group: &str) -> Watched {
    let deadline = Instant::now() + LEG_WINDOW;
    let mut samples = Vec::new();
    loop {
        samples.push(in_service(case, router, group).await.len());
        let status = stack_status(case, router, stack).await;
        if !status.ends_with("_IN_PROGRESS") {
            return Watched {
                settled: status,
                samples,
            };
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the leg to reach a terminal status within {LEG_WINDOW:?}, \
             got {status:?} after the samples {samples:?}; events {:?}",
            event_trail(router, stack).await
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Poll the stack until it settles, for a leg whose group is not being sampled.
async fn settled_within(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let deadline = Instant::now() + LEG_WINDOW;
    loop {
        let status = stack_status(case, router, stack).await;
        if !status.ends_with("_IN_PROGRESS") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the leg to reach a terminal status within {LEG_WINDOW:?}, \
             got {status:?}; events {:?}",
            event_trail(router, stack).await
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Drive the whole flow of one row: the signalled create, the paced update its revision
/// parameter triggers, and the update whose replacements report their bootstrap failed.
async fn drive(row: &Row) {
    let case = row.case;
    let router = router();
    let image = newest_al2023_image(case, &router).await;
    let body = template(row, &image);

    // The create: the group's instances signal their own bootstrap, which is what the
    // `CreationPolicy` waits for.
    let (code, answer) = create_stack(&router, row.stack, &body, &parameters(1, 0)).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to succeed, got {code} {answer}"
    );
    let created = settled_within(case, &router, row.stack).await;
    assert_eq!(
        created, "CREATE_COMPLETE",
        "case {case:?}: expected the signalled create to complete, got {created:?}; events {:?}",
        event_trail(&router, row.stack).await
    );
    let group = physical_id(case, &router, row.stack, GROUP).await;
    let before = in_service(case, &router, &group).await;
    assert_eq!(
        before.len(),
        row.instances,
        "case {case:?}: expected the group to serve {} instance(s) after the create, got {before:?}",
        row.instances
    );
    let created_version = group_version(case, &router, &group).await;

    // The update: a new value for the revision parameter the boot configuration reads, which is
    // a new launch template version and so a change to the group's own `LaunchTemplate`.
    let mut members = vec![member("StackName", row.stack)];
    if row.resubmits_the_body {
        members.push(member("TemplateBody", &body));
    } else {
        members.push(member("UsePreviousTemplate", "true"));
    }
    members.extend(parameters(2, 0));
    let (code, answer) = call(&router, "UpdateStack", &members).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected UpdateStack to be accepted, got {code} {answer}"
    );

    // ...watched the way a client watching a deploy watches it.
    let paced = watched(case, &router, row.stack, &group).await;
    assert_eq!(
        paced.settled, "UPDATE_COMPLETE",
        "case {case:?}: expected the paced update to complete, got {:?}; events {:?}",
        paced.settled,
        event_trail(&router, row.stack).await
    );

    // What those samples must show: the group was found below the capacity it holds while a
    // batch was held, exactly one batch deep, never below the floor the policy states and never
    // above that capacity.
    let floor = paced.samples.iter().copied().min().unwrap_or_default();
    let ceiling = paced.samples.iter().copied().max().unwrap_or_default();
    let dipped = paced
        .samples
        .iter()
        .filter(|serving| **serving < row.instances)
        .count();
    let batches = row.instances.div_ceil(row.max_batch_size);
    assert_eq!(
        floor,
        row.instances - row.max_batch_size,
        "case {case:?}: expected the group to be seen serving {} instance(s) while a batch of \
         {} was held, got the samples {:?}",
        row.instances - row.max_batch_size,
        row.max_batch_size,
        paced.samples
    );
    assert!(
        floor >= row.min_instances_in_service,
        "case {case:?}: expected the group never to be seen below its floor of {}, got the \
         samples {:?}",
        row.min_instances_in_service,
        paced.samples
    );
    assert_eq!(
        ceiling, row.instances,
        "case {case:?}: expected the group never to be seen above the {} instance(s) it was \
         declared with, got the samples {:?}",
        row.instances, paced.samples
    );
    assert!(
        dipped >= batches,
        "case {case:?}: expected each of the {batches} batch(es) to be found held by a look of \
         a client watching the group, got the samples {:?}",
        paced.samples
    );

    // ...and the update really replaced the fleet onto the revision the parameter stated: every
    // instance of the earlier configuration is gone, the group holds the capacity it was
    // declared with out of instances Amazon EC2 is running, and it launches from the new version.
    let after = in_service(case, &router, &group).await;
    assert_eq!(
        after.len(),
        row.instances,
        "case {case:?}: expected the group to serve {} instance(s) after the update, got {after:?}",
        row.instances
    );
    let kept: Vec<&String> = after.iter().filter(|held| before.contains(held)).collect();
    assert!(
        kept.is_empty(),
        "case {case:?}: expected every pre-update instance to be replaced, got {kept:?} still \
         serving out of {before:?}"
    );
    let updated_version = group_version(case, &router, &group).await;
    assert_ne!(
        updated_version, created_version,
        "case {case:?}: expected the group to be pinned to the launch template version the \
         revision created, got {updated_version:?} against {created_version:?}"
    );
    for instance_id in &after {
        let state = instance_state(case, &router, instance_id).await;
        assert_eq!(
            state, RUNNING,
            "case {case:?}: expected Amazon EC2 to report {instance_id} {RUNNING}, got {state:?}"
        );
    }

    // The last leg: a revision whose instances report their own bootstrap FAILED, stated by the
    // same parameters. "A failure signal causes CloudFormation to immediately fail the stack
    // creation or update", so the update is cancelled and rolled back to the configuration it
    // started from.
    let mut members = vec![member("StackName", row.stack)];
    if row.resubmits_the_body {
        members.push(member("TemplateBody", &body));
    } else {
        members.push(member("UsePreviousTemplate", "true"));
    }
    members.extend(parameters(3, 1));
    let (code, answer) = call(&router, "UpdateStack", &members).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the failing UpdateStack to be accepted, got {code} {answer}"
    );
    let rolled_back = settled_within(case, &router, row.stack).await;
    assert_eq!(
        rolled_back, "UPDATE_ROLLBACK_COMPLETE",
        "case {case:?}: expected the failed signal to roll the update back, got \
         {rolled_back:?}; events {:?}",
        event_trail(&router, row.stack).await
    );
    let restored_version = group_version(case, &router, &group).await;
    assert_eq!(
        restored_version, updated_version,
        "case {case:?}: expected the rollback to restore the launch template version the group \
         had, got {restored_version:?} against {updated_version:?}"
    );
    let settled = in_service(case, &router, &group).await;
    assert_eq!(
        settled.len(),
        row.instances,
        "case {case:?}: expected the group to settle back at {} instance(s), got {settled:?}",
        row.instances
    );
    let blamed: Vec<String> = event_trail(&router, row.stack)
        .await
        .into_iter()
        .filter(|event| event.starts_with(&format!("{GROUP}:")))
        .filter(|event| event.to_lowercase().contains("signal"))
        .collect();
    assert!(
        !blamed.is_empty(),
        "case {case:?}: expected an event of the group to blame the signal, got {:?}",
        event_trail(&router, row.stack).await
    );
    // The launch template the revisions rewrote is the stack's own, so the whole flow ran
    // against one resource rather than a replacement of it.
    let launch_template = physical_id(case, &router, row.stack, LAUNCH).await;
    assert!(
        launch_template.starts_with("lt-"),
        "case {case:?}: expected the stack to report its launch template's id, got \
         {launch_template:?}"
    );
}

/// RULE, for a revision the update submits the template body again with.
#[tokio::test]
async fn a_resubmitted_body_whose_parameter_changed_is_paced_batch_by_batch() {
    drive(&Row {
        case: "three instances replaced one at a time, the body submitted again",
        stack: "rolling-update-parameter-body",
        instances: 3,
        max_batch_size: 1,
        min_instances_in_service: 1,
        resubmits_the_body: true,
    })
    .await;
}

/// RULE, for a revision stated against the stack's own template.
#[tokio::test]
async fn the_stacks_own_template_under_a_new_parameter_is_paced_batch_by_batch() {
    drive(&Row {
        case: "four instances replaced two at a time, the stack's own template reused",
        stack: "rolling-update-parameter-previous",
        instances: 4,
        max_batch_size: 2,
        min_instances_in_service: 1,
        resubmits_the_body: false,
    })
    .await;
}
