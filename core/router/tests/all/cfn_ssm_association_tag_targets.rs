// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation-deployed Systems Manager estate, on the whole assembled emulator a client
//! talks to: the managed node the stack's `AWS::EC2::Instance` becomes, and what each of the
//! stack's `AWS::SSM::Association` resources reports having reached.
//!
//! RULE under test: a stack's resources are not CloudFormation's own, so an instance a
//! template launches is the instance Amazon EC2's own `RunInstances` launches and an
//! association a template declares is the association Systems Manager's own
//! `CreateAssociation` creates. Two things follow, and they are what this suite pins. An
//! instance held running whose instance profile carries a role Amazon EC2 may act as, whose
//! policies let the agent perform the call it registers with, is a MANAGED NODE: a
//! `DescribeInstanceInformation` narrowed to its id reports one entry for it with `PingStatus`
//! `Online` (`smithy_query(query="shape", shape="PingStatus")`: `Online | ConnectionLost |
//! Inactive`), however that instance was launched. And an association's `Targets` are CRITERIA
//! over the tags the account's managed nodes carry, so the run State Manager dispatches when
//! the association is created reports — through `AssociationExecution$ResourceCountByStatus`,
//! "an aggregate status of the resources in the execution based on the status type" — the
//! count of the nodes those criteria actually select: the empty aggregate `{}` for a selection
//! that holds of no node, and `{<Status>=<count>}` over the nodes it holds of. That is the one
//! reading that lets a client tell a tag filter matching nothing from one matching something.
//!
//! This suite drives the ASSEMBLED router — every service mounted on one engine, as
//! `core/router/src/lib.rs` assembles it — because that is the emulator a client reaches and
//! because the estate is derived across four of those services: CloudFormation deploys the
//! template, IAM holds the role and the instance profile, Amazon EC2 launches the instance
//! from an image resolved through a Systems Manager public parameter, and Systems Manager
//! registers the node, holds the baseline and holds the associations. Nothing reaches into a
//! state struct; every fact is written and read through the service that owns it. Assembling
//! the whole router costs stack (see `boot_serve.rs`), so it is built — and the requests
//! driven — on a sized thread.
//!
//! The rows differ along what the rule generalises over: which tag key the association's
//! target names (the patch-group key the estate is scoped by, and the `Name` key the same
//! instance also carries), whether the value it names is the one the instance carries, and a
//! key no node carries at all — the selection, not the association, is what differs.
//!
//! The sibling suites hold the other halves of this estate: which instances register at all
//! (`ssm_managed_nodes_of_launched_instances.rs`) and what a stack's patch baseline then
//! patches (`cfn_ssm_patch_baseline_estate.rs`). What this one adds is the join between them —
//! the node a STACK's instance becomes, and the targeting decision a stack's associations
//! record about it.
//!
//! Nothing here waits a fixed time: every span this suite crosses — the stack's own
//! provisioning, Amazon EC2's move to `running`, the managed-node registration and the run of
//! each association — is a stored due instant, so a case LOOKS AGAIN until the condition holds
//! or [`DEADLINE`] passes, and no assertion is made about elapsed time.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The form encoder and the XML readers an awsQuery/ec2Query suite needs live ONCE in the test
// crate, in `query_wire`.
use crate::query_wire::{block_of, elements, form_encode, items_of, members_of, outputs_of};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// How long a case is given for a condition another component's clock owes.
///
/// Generous on purpose: each span is a stored due instant and nothing sleeps for one, so a
/// case looks again until the condition holds. All this bound is for is that a move that never
/// comes fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before polling again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The stack this suite deploys.
const STACK_NAME: &str = "cfn-ssm-targeting";

/// The patch group the stack's instance belongs to and its baseline is registered for, which
/// is the value of the instance's `Patch Group` tag.
const PATCH_GROUP: &str = "cfn-ssm-targeting-production";

/// The value of the second tag the instance carries, which another association targets.
const NAME_TAG: &str = "cfn-ssm-targeting-node";

/// The `PingStatus` of a node whose agent is reaching the service.
const ONLINE: &str = "Online";

/// The `ResourceType` of a managed node that is an Amazon EC2 instance.
const RESOURCE_TYPE_EC2: &str = "EC2Instance";

/// The instance state a client's `instance_running` waiter waits for.
const RUNNING: &str = "running";

/// The aggregate an execution that counted no resource reports: the EMPTY Java-map rendering
/// of `AssociationExecution$ResourceCountByStatus`.
const NO_RESOURCES: &str = "{}";

/// The status a run of a State Manager association that has finished reports
/// (`AssociationExecution$Status`), which is also the status the aggregate counts its
/// resources under.
const SUCCESS: &str = "Success";

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and where its Region comes from; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// The emulator this suite drives: the whole router over one engine, and the runtime its
/// requests are blocked on.
struct Emulator {
    router: MultiServiceRouter,
    runtime: tokio::runtime::Runtime,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let mut router = build_router(engine);
        // Signatures are not what this suite is about; the router still reads the SigV4
        // credential scope, which is where each call's Region comes from.
        router.set_request_authentication(false);
        Self {
            router,
            // Timers enabled, as the emulator's own boot path builds its runtime
            // (`core/router/src/main.rs`): the services this suite drives own clock-owed work
            // that wakes on a timer.
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime"),
        }
    }

    /// One request at `signing_name`'s endpoint, as `(status, body)`.
    fn send(&self, signing_name: &str, headers: &[(&str, &str)], body: Vec<u8>) -> (u16, String) {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let mut builder = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/"))
            .header("host", host)
            .header("authorization", authorization(signing_name));
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.runtime.block_on(self.router.dispatch(request));
        let status = response.status().as_u16();
        (
            status,
            String::from_utf8_lossy(&response.into_body()).into_owned(),
        )
    }

    /// A form body carrying `action`, `version` and the parameters as written.
    fn form_body(action: &str, version: &str, parameters: &[(&str, &str)]) -> Vec<u8> {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in parameters {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        body.into_bytes()
    }

    /// One awsQuery CloudFormation action: `POST /` with the members form-encoded.
    fn cloudformation(&self, action: &str, members: &[(&str, &str)]) -> (u16, String) {
        self.send(
            "cloudformation",
            &[("content-type", "application/x-www-form-urlencoded")],
            Self::form_body(action, "2010-05-15", members),
        )
    }

    /// One ec2Query action of Amazon EC2 that must be served, as its XML body.
    fn ec2_ok(&self, case: &str, action: &str, parameters: &[(&str, &str)]) -> String {
        let (status, body) = self.send(
            "ec2",
            &[("content-type", "application/x-www-form-urlencoded")],
            Self::form_body(action, EC2_API_VERSION, parameters),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: Amazon EC2 {action} must be served, got {status} with {body}"
        );
        body
    }

    /// One Systems Manager operation over its awsJson1_1 wire that must be served, as its
    /// parsed body.
    fn ssm_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, text) = self.send(
            "ssm",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", &format!("AmazonSSM.{operation}")),
            ],
            body.to_string().into_bytes(),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: Systems Manager {operation} must be served, got {status} with {text}"
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
}

/// The template this suite deploys: a role an SSM-managed node's agent can register with, the
/// instance profile carrying it, one instance running as that profile carrying two tags, the
/// patch baseline registered for the instance's patch group, and four State Manager
/// associations whose targets differ only in the tag selection they name.
const TEMPLATE: &str = r#"{
 "Parameters": {
  "ImageId": {
   "Type": "AWS::SSM::Parameter::Value<AWS::EC2::Image::Id>",
   "Default": "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64"
  }
 },
 "Resources": {
  "InstanceRole": {
   "Type": "AWS::IAM::Role",
   "Properties": {
    "AssumeRolePolicyDocument": {
     "Version": "2012-10-17",
     "Statement": [
      {
       "Effect": "Allow",
       "Principal": { "Service": "ec2.amazonaws.com" },
       "Action": "sts:AssumeRole"
      }
     ]
    },
    "ManagedPolicyArns": ["arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore"]
   }
  },
  "InstanceProfile": {
   "Type": "AWS::IAM::InstanceProfile",
   "Properties": { "Roles": [ { "Ref": "InstanceRole" } ] }
  },
  "Node": {
   "Type": "AWS::EC2::Instance",
   "Properties": {
    "ImageId": { "Ref": "ImageId" },
    "InstanceType": "t3.micro",
    "IamInstanceProfile": { "Ref": "InstanceProfile" },
    "Tags": [
     { "Key": "Patch Group", "Value": "cfn-ssm-targeting-production" },
     { "Key": "Name", "Value": "cfn-ssm-targeting-node" }
    ]
   }
  },
  "Baseline": {
   "Type": "AWS::SSM::PatchBaseline",
   "Properties": {
    "Name": "cfn-ssm-targeting-baseline",
    "OperatingSystem": "AMAZON_LINUX_2023",
    "ApprovedPatches": [ "kernel" ],
    "PatchGroups": [ "cfn-ssm-targeting-production" ]
   }
  },
  "AssocGood": {
   "Type": "AWS::SSM::Association",
   "Properties": {
    "Name": "AWS-RunPatchBaseline",
    "Targets": [
     { "Key": "tag:Patch Group", "Values": [ "cfn-ssm-targeting-production" ] }
    ],
    "Parameters": { "Operation": [ "Scan" ] },
    "ScheduleExpression": "rate(30 minutes)"
   }
  },
  "AssocBad": {
   "Type": "AWS::SSM::Association",
   "Properties": {
    "Name": "AWS-RunPatchBaseline",
    "Targets": [
     { "Key": "tag:Patch Group", "Values": [ "cfn-ssm-targeting-staging" ] }
    ],
    "Parameters": { "Operation": [ "Scan" ] },
    "ScheduleExpression": "rate(30 minutes)"
   }
  },
  "AssocUnknownKey": {
   "Type": "AWS::SSM::Association",
   "Properties": {
    "Name": "AWS-RunPatchBaseline",
    "Targets": [
     { "Key": "tag:Fleet", "Values": [ "cfn-ssm-targeting-production" ] }
    ],
    "Parameters": { "Operation": [ "Scan" ] }
   }
  },
  "AssocNameTag": {
   "Type": "AWS::SSM::Association",
   "Properties": {
    "Name": "AWS-RunPatchBaseline",
    "Targets": [
     { "Key": "tag:Name", "Values": [ "cfn-ssm-targeting-node" ] }
    ],
    "Parameters": { "Operation": [ "Scan" ] }
   }
  }
 },
 "Outputs": {
  "NodeId": { "Value": { "Ref": "Node" } },
  "BaselineId": { "Value": { "Ref": "Baseline" } },
  "AssocGoodId": { "Value": { "Ref": "AssocGood" } },
  "AssocBadId": { "Value": { "Ref": "AssocBad" } },
  "AssocUnknownKeyId": { "Value": { "Ref": "AssocUnknownKey" } },
  "AssocNameTagId": { "Value": { "Ref": "AssocNameTag" } }
 }
}"#;

/// One row of the table: an association the stack declared, the tag selection its targets
/// name, and whether that selection holds of the stack's one instance.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The stack output carrying the association id Systems Manager minted.
    output: &'static str,
    /// Whether the association's targets select the stack's instance.
    selects: bool,
}

/// The rows, one per association the template declares.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "targets naming the patch-group tag value the instance carries",
            output: "AssocGoodId",
            selects: true,
        },
        Case {
            case: "targets naming another value of the same tag key",
            output: "AssocBadId",
            selects: false,
        },
        Case {
            case: "targets naming a tag key no node carries",
            output: "AssocUnknownKeyId",
            selects: false,
        },
        Case {
            case: "targets naming a different tag key the same instance carries",
            output: "AssocNameTagId",
            selects: true,
        },
    ]
}

/// Deploy the template and look again until the stack reaches a terminal status, which must be
/// `CREATE_COMPLETE`; answer its outputs.
fn deploy(emulator: &Emulator) -> BTreeMap<String, String> {
    let (status, body) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", STACK_NAME),
            ("TemplateBody", TEMPLATE),
            // The template declares an IAM role and an instance profile, which CloudFormation
            // creates only under an acknowledgement.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    );
    assert_eq!(
        status, 200,
        "CreateStack must be served, got {status} with body {body}"
    );

    let until = Instant::now() + DEADLINE;
    loop {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", STACK_NAME)]);
        assert_eq!(
            status, 200,
            "DescribeStacks must be served, got {status} with body {body}"
        );
        let reported = elements(&body, "StackStatus")
            .first()
            .cloned()
            .unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            let (_, events) =
                emulator.cloudformation("DescribeStackEvents", &[("StackName", STACK_NAME)]);
            assert_eq!(
                reported, "CREATE_COMPLETE",
                "the estate's stack must reach CREATE_COMPLETE, got {reported}; what failed was \
                 {:?}",
                failures(&events)
            );
            return outputs_of(&body);
        }
        assert!(
            Instant::now() < until,
            "the estate's stack must reach a terminal status, and it reported {reported}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// What a stack event says FAILED: the resource and the reason its own provider reported, for
/// the one assertion a stack that did not complete has to name.
fn failures(events: &str) -> Vec<(String, String)> {
    members_of(events)
        .into_iter()
        .filter(|event| {
            elements(event, "ResourceStatus")
                .iter()
                .any(|status| status.ends_with("_FAILED"))
        })
        .filter_map(|event| {
            let logical_id = elements(event, "LogicalResourceId").into_iter().next()?;
            let reason = elements(event, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some((logical_id, reason))
        })
        .collect()
}

/// One stack output, or a panic naming what the stack reported.
fn output(outputs: &BTreeMap<String, String>, key: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("the stack must report the output {key}, got {outputs:?}"))
}

/// Look again until Amazon EC2 reports `instance_id` running — the ground truth a client's
/// `instance_running` waiter gates on — and answer that instance's own block of the answer.
fn instance_when_running(emulator: &Emulator, case: &str, instance_id: &str) -> String {
    let until = Instant::now() + DEADLINE;
    loop {
        let described = emulator.ec2_ok(case, "DescribeInstances", &[("InstanceId.1", instance_id)]);
        let state = block_of(&described, "instanceState")
            .unwrap_or_default()
            .to_string();
        if elements(&state, "name").iter().any(|name| name == RUNNING) {
            return described;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected Amazon EC2 to report {instance_id} {RUNNING}, got {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The `InstanceInformation` Systems Manager reports for `instance_id`, or `None` when it
/// reports none — read through the filter a client narrows the report with.
fn node(emulator: &Emulator, case: &str, instance_id: &str) -> Option<Value> {
    let reported = emulator.ssm_ok(
        case,
        "DescribeInstanceInformation",
        &json!({ "Filters": [{ "Key": "InstanceIds", "Values": [instance_id] }] }),
    );
    let listed = reported["InstanceInformationList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        listed.len() <= 1,
        "case {case:?}: a report narrowed to {instance_id} carries at most one node, got \
         {reported}"
    );
    listed.first().cloned()
}

/// Look again until Systems Manager reports `instance_id` as a managed node.
fn node_when_registered(emulator: &Emulator, case: &str, instance_id: &str) -> Value {
    let until = Instant::now() + DEADLINE;
    loop {
        if let Some(reported) = node(emulator, case, instance_id) {
            return reported;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the stack's instance {instance_id} to become a managed node, \
             and DescribeInstanceInformation reported none"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The executions Systems Manager reports for `association_id`, most recent first.
fn executions(emulator: &Emulator, case: &str, association_id: &str) -> Vec<Value> {
    emulator.ssm_ok(
        case,
        "DescribeAssociationExecutions",
        &json!({ "AssociationId": association_id }),
    )["AssociationExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Look again until the association's executions satisfy `settled`, or [`DEADLINE`] passes.
fn executions_when(
    emulator: &Emulator,
    case: &str,
    association_id: &str,
    settled: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let until = Instant::now() + DEADLINE;
    loop {
        let reported = executions(emulator, case, association_id);
        if settled(&reported) {
            return reported;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the execution of {association_id} to settle on what its \
             targets select, got {reported:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The targets Systems Manager resolves for one execution of an association.
fn targets_of(emulator: &Emulator, case: &str, association_id: &str, execution_id: &str) -> Vec<Value> {
    emulator.ssm_ok(
        case,
        "DescribeAssociationExecutionTargets",
        &json!({ "AssociationId": association_id, "ExecutionId": execution_id }),
    )["AssociationExecutionTargets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The tags Amazon EC2 reports for the instance of a `DescribeInstances` answer, as the
/// key/value map a client reads its `tagSet` as — an ec2Query list, so each pair is read from
/// the `<item>` carrying BOTH halves.
fn instance_tags(described: &str) -> BTreeMap<String, String> {
    block_of(described, "tagSet")
        .map(|tag_set| {
            items_of(tag_set)
                .into_iter()
                .filter_map(|item| {
                    let key = elements(item, "key").into_iter().next()?;
                    let value = elements(item, "value").into_iter().next()?;
                    Some((key, value))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `ResourceCountByStatus` of one reported execution.
fn counted(entry: &Value) -> String {
    entry["ResourceCountByStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn a_cfn_deployed_node_registers_and_each_stack_association_counts_what_its_targets_select() {
    std::thread::Builder::new()
        .name("cfn-ssm-targeting".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let emulator = Emulator::new();
            let outputs = deploy(&emulator);
            let instance_id = output(&outputs, "NodeId");

            // The ground truth the SSM reading has to agree with: Amazon EC2 holds the
            // stack's instance running, carrying the tags the template declared and the
            // instance profile it was launched with.
            let case = "the instance the stack launched";
            let described = instance_when_running(&emulator, case, &instance_id);
            assert!(
                described.contains(&format!("<instanceId>{instance_id}</instanceId>")),
                "case {case:?}: Amazon EC2 must report the stack's own instance, got {described}"
            );
            assert!(
                block_of(&described, "iamInstanceProfile").is_some(),
                "case {case:?}: the instance must run as the stack's instance profile, got \
                 {described}"
            );
            let tags = instance_tags(&described);
            assert_eq!(
                (
                    tags.get("Patch Group").map(String::as_str),
                    tags.get("Name").map(String::as_str)
                ),
                (Some(PATCH_GROUP), Some(NAME_TAG)),
                "case {case:?}: the instance must carry the tags the template declared, got \
                 {tags:?}"
            );

            // The first half of the rule: that instance is a managed node of this Region,
            // reported Online, whatever launched it.
            let reported = node_when_registered(&emulator, case, &instance_id);
            assert_eq!(
                reported["InstanceId"].as_str(),
                Some(instance_id.as_str()),
                "case {case:?}: expected the node of {instance_id}, got {reported}"
            );
            assert_eq!(
                reported["PingStatus"].as_str(),
                Some(ONLINE),
                "case {case:?}: expected PingStatus {ONLINE}, got {reported}"
            );
            assert_eq!(
                reported["ResourceType"].as_str(),
                Some(RESOURCE_TYPE_EC2),
                "case {case:?}: expected ResourceType {RESOURCE_TYPE_EC2}, got {reported}"
            );

            // The baseline the same stack declared is one Systems Manager really holds, read
            // back by the id the stack published: the estate the associations run over.
            let baseline_id = output(&outputs, "BaselineId");
            let baseline = emulator.ssm_ok(
                "the baseline the stack declared",
                "GetPatchBaseline",
                &json!({ "BaselineId": baseline_id }),
            );
            assert_eq!(
                baseline["PatchGroups"].as_array().map(Vec::as_slice),
                Some([json!(PATCH_GROUP)].as_slice()),
                "the baseline must be registered for the group the template named, got {baseline}"
            );

            // The second half of the rule, one row per association: the run each association
            // was dispatched in counts the nodes its own targets select.
            let table = rows();
            for row in &table {
                let case = row.case;
                let association_id = output(&outputs, row.output);
                // What the rule says this run counted: the one node its targets select, under
                // the status the finished run reports, or the empty aggregate for a selection
                // that holds of no node.
                let expected = if row.selects {
                    format!("{{{SUCCESS}=1}}")
                } else {
                    NO_RESOURCES.to_string()
                };
                let reported = executions_when(&emulator, case, &association_id, |executions| {
                    executions
                        .first()
                        .is_some_and(|entry| counted(entry) == expected)
                });
                assert_eq!(
                    reported.len(),
                    1,
                    "case {case:?}: the stack's create dispatches the association's one run, got \
                     {reported:?}"
                );
                let entry = &reported[0];
                let execution_id = entry["ExecutionId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the execution must report its id, got {entry}")
                    })
                    .to_string();
                assert_eq!(
                    entry["Status"].as_str(),
                    Some(SUCCESS),
                    "case {case:?}: expected the finished run's own status {SUCCESS}, got {entry}"
                );
                let selects = row.selects;

                // And the targets the execution resolves agree with that count: the stack's
                // node for a selection that holds of it, nothing for one that does not.
                let targets = targets_of(&emulator, case, &association_id, &execution_id);
                let resolved: Vec<&str> = targets
                    .iter()
                    .filter_map(|target| target["ResourceId"].as_str())
                    .collect();
                let wanted: Vec<&str> = if selects {
                    vec![instance_id.as_str()]
                } else {
                    Vec::new()
                };
                assert_eq!(
                    resolved, wanted,
                    "case {case:?}: expected the execution to resolve {wanted:?}, got {targets:?}"
                );

                // Reading changes nothing: a second read of the same association reports the
                // same execution, under the same id.
                let again = executions(&emulator, case, &association_id);
                assert_eq!(
                    again.len(),
                    1,
                    "case {case:?}: reading must not dispatch a further run, got {again:?}"
                );
                assert_eq!(
                    again[0]["ExecutionId"].as_str(),
                    Some(execution_id.as_str()),
                    "case {case:?}: expected the same execution {execution_id}, got {:?}",
                    again[0]
                );
            }
        })
        .expect("a sized thread")
        .join()
        .expect("the suite thread");
}
