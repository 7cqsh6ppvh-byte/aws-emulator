// SPDX-License-Identifier: CC0-1.0

//! What becomes of the Amazon EBS volume an ECS launch configured AT LAUNCH once the task it
//! was created for has stopped.
//!
//! RULE: such a volume is one "Amazon ECS creates and manages on your behalf ... with one
//! volume created for each task" (`TaskManagedEBSVolumeConfiguration`), so Amazon ECS manages
//! it for the life of THAT task and releases it when the task reaches the terminal status:
//! `TaskManagedEBSVolumeTerminationPolicy$deleteOnTermination` is "whether the volume should be
//! deleted on when the task stops. If a value of `true` is specified, Amazon ECS deletes the
//! Amazon EBS volume on your behalf when the task goes into the `STOPPED` state. If no value is
//! specified, the default value is `true` is used. When set to `false`, Amazon ECS leaves the
//! volume in your account." So once the task is `STOPPED`, the volume of a launch that asked
//! for deletion (or asked for nothing) is gone from the account — Amazon EC2's own
//! `DescribeVolumes` refuses its id with `InvalidVolume.NotFound` and the sentence that service
//! words a volume it does not hold with — and the volume of a launch that asked for it to be
//! kept is left in the account, detached from a task that no longer exists. While the task is
//! RUNNING the volume is neither: it is `in-use`, attached to that task.
//!
//! Which matters because a client that gives a task a volume has no other way to learn what
//! happened to the storage it paid for: a deploy script, an IaC provider or an operator waits
//! for the volume to disappear after the task stops, and one that never does is a leak the
//! account goes on holding and a wait that never resolves.
//!
//! This suite lives beside the router because the volume is Amazon EC2's: it is read back
//! through that service's own `DescribeVolumes` on the SAME engine that serves Amazon ECS, so
//! every id asserted on is one Amazon EC2 minted, and so is the subnet whose Availability Zone
//! the volume lives in and the internet gateway route that lets the task's image be fetched.
//!
//! The rows differ along what the rule generalises over: what the configuration says about the
//! termination policy (nothing at all, which is the documented default, an explicit `true` and
//! an explicit `false`), the SIZE and TYPE of the volume behind it, and HOW the task reaches
//! the terminal status (a caller's `StopTask`, and the task's own essential container exiting
//! on its own).
//!
//! Sources: `smithy_query(query="shape", shape="com.amazonaws.ecs#TaskManagedEBSVolumeConfiguration")`,
//! `smithy_query(query="doc", shape="com.amazonaws.ecs#TaskManagedEBSVolumeTerminationPolicy", member="deleteOnTermination")`,
//! `smithy_query(query="doc", shape="com.amazonaws.ecs#Attachment", member="status")` for the
//! statuses an attachment reports, and
//! `smithy_query(query="shape", shape="com.amazonaws.ec2#VolumeAttachment")` for what Amazon
//! EC2 reports for a volume attached to an Amazon Web Services-managed resource.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode, items_of, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The zone the one subnet below is in, which is where every volume of a task placed into it
/// has to be created.
const ZONE: &str = "us-west-2a";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The cluster every launch below runs in.
const CLUSTER: &str = "ebsrelease";

/// The volume every revision below declares `configuredAtLaunch`, under this name.
const VOLUME: &str = "data";

/// The two revisions the rows run: one whose container stays up until something stops it, and
/// one whose essential container ends on its own.
const SERVING_FAMILY: &str = "ebsreleaseserving";
const ENDING_FAMILY: &str = "ebsreleaseending";

/// The programs those two containers run.
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];
const ENDS: [&str; 3] = ["sh", "-c", "exit 0"];

/// The image both containers start from: one held in a public registry, which is why the
/// subnet below is routed to an internet gateway.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The infrastructure role each configuration associates with its volume
/// (`TaskManagedEBSVolumeConfiguration$roleArn`, which is required).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/ecsInfrastructureRole";

/// The tag key every row's configuration asks for, so each row finds its own volume by the
/// value it gave it.
const RUN_TAG_KEY: &str = "EbsRelease";

/// `Attachment$type` of the volume a launch configured at launch, and the `details` key its
/// volume is named under.
const EBS_ATTACHMENT_TYPE: &str = "AmazonElasticBlockStorage";
const DETAIL_VOLUME_ID: &str = "volumeId";

/// `Attachment$status` of an attachment whose resource is in place, of one whose resource is
/// gone, and of one whose resource is no longer attached — three of the values that member
/// lists ("`PRECREATED`, `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`, `DETACHED`,
/// `DELETED`, and `FAILED`"), spelled out here rather than imported so a wrong constant in the
/// implementation cannot make a row pass.
const ATTACHED: &str = "ATTACHED";
const DELETED: &str = "DELETED";
const DETACHED: &str = "DETACHED";

/// The `VolumeState` a volume something holds reports, and the one a volume nothing holds
/// reports (`Volume$State` over `VolumeState`'s members).
const VOLUME_IN_USE: &str = "in-use";
const VOLUME_AVAILABLE: &str = "available";

/// Every value `VolumeState` lists
/// (`smithy_query(query="shape", shape="com.amazonaws.ec2#VolumeState")`), which is what tells
/// a volume's own state from an attachment's where both are written under one element name.
const VOLUME_STATES: [&str; 6] = [
    "creating",
    "available",
    "in-use",
    "deleting",
    "deleted",
    "error",
];

/// The code and the status Amazon EC2 refuses a volume id it holds no volume for with.
const INVALID_VOLUME_NOT_FOUND: &str = "InvalidVolume.NotFound";
const BAD_REQUEST: u16 = 400;

/// The `lastStatus` a task reports once it is up, and the terminal one.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// How often a poll looks again at the condition it waits on, and how long it keeps looking.
/// The deadline is generous on purpose: it is only here so a transition that never arrives
/// fails the row instead of hanging it, and nothing below asserts on how long anything took.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// One emulator carrying Amazon EC2 and Amazon ECS over ONE shared engine, as the production
/// router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request here; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One ec2Query action, answered with its HTTP status and its body.
async fn ec2_call(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// One ec2Query action that must succeed, as its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, text) = ec2_call(router, action, params).await;
    assert_eq!(
        status, 200,
        "EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// One awsJson1_1 call to Amazon ECS, answered with its HTTP status and the parsed body.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ecs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        )
        .header("authorization", authorization("ecs"))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that must answer 200, as its body.
async fn ecs_ok(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = ecs(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// The subnet every launch places its task in: one of a VPC routed to an internet gateway, so
/// the image the containers run can be fetched from where the task is placed, in the zone every
/// volume is then created in.
async fn routed_subnet(router: &MultiServiceRouter) -> String {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.91.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.91.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        )
        .await,
        "subnetId",
    );
    // "To use an internet gateway, your subnet's route table must contain a route that directs
    // internet-bound traffic to the internet gateway" (Amazon VPC User Guide).
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", vpc.as_str())]).await,
        "routeTableId",
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", table.as_str()),
            ("SubnetId", subnet.as_str()),
        ],
    )
    .await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway.as_str()),
        ],
    )
    .await;
    subnet
}

/// Create the cluster and register the two revisions the rows launch, each declaring the one
/// volume the LAUNCH configures.
async fn seed_ecs(router: &MultiServiceRouter) {
    ecs_ok(
        router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        "setup",
    )
    .await;
    for (family, command) in [(SERVING_FAMILY, STAYS_UP), (ENDING_FAMILY, ENDS)] {
        ecs_ok(
            router,
            "RegisterTaskDefinition",
            json!({
                "family": family,
                "networkMode": "awsvpc",
                "requiresCompatibilities": ["FARGATE"],
                "cpu": "256",
                "memory": "512",
                "volumes": [{ "name": VOLUME, "configuredAtLaunch": true }],
                "containerDefinitions": [{
                    "name": "app",
                    "image": IMAGE,
                    "essential": true,
                    "command": command,
                }],
            }),
            "setup",
        )
        .await;
    }
}

/// One row: what the launch configures, how its task reaches the terminal status, and what the
/// account must then hold.
struct Row {
    case: &'static str,
    /// The revision it runs, which decides whether the container stays up.
    family: &'static str,
    /// `TaskManagedEBSVolumeConfiguration$sizeInGiB`.
    size_in_gib: u32,
    /// `TaskManagedEBSVolumeConfiguration$volumeType`, or `None` to take Amazon EC2's own
    /// default.
    volume_type: Option<&'static str>,
    /// What the configuration says about `deleteOnTermination`, and `None` for one that states
    /// no termination policy at all.
    delete_on_termination: Option<bool>,
    /// Whether a caller's `StopTask` is what stops the task, rather than its own essential
    /// container ending.
    stopped_by_caller: bool,
    /// Whether the account must then hold the volume no longer.
    volume_deleted: bool,
}

const ROWS: &[Row] = &[
    Row {
        // "If no value is specified, the default value is `true` is used."
        case: "a configuration stating no termination policy, stopped by its caller",
        family: SERVING_FAMILY,
        size_in_gib: 4,
        volume_type: Some("gp3"),
        delete_on_termination: None,
        stopped_by_caller: true,
        volume_deleted: true,
    },
    Row {
        case: "a configuration deleting the volume on termination, stopped by its caller",
        family: SERVING_FAMILY,
        size_in_gib: 1,
        volume_type: None,
        delete_on_termination: Some(true),
        stopped_by_caller: true,
        volume_deleted: true,
    },
    Row {
        // "When set to `false`, Amazon ECS leaves the volume in your account."
        case: "a configuration keeping the volume, stopped by its caller",
        family: SERVING_FAMILY,
        size_in_gib: 2,
        volume_type: Some("gp3"),
        delete_on_termination: Some(false),
        stopped_by_caller: true,
        volume_deleted: false,
    },
    Row {
        case: "a task whose own essential container ends, with no termination policy stated",
        family: ENDING_FAMILY,
        size_in_gib: 8,
        volume_type: None,
        delete_on_termination: None,
        stopped_by_caller: false,
        volume_deleted: true,
    },
];

/// The `RunTask` body one row sends.
fn run_task_body(row: &Row, subnet: &str, run_tag: &str) -> Value {
    let mut managed = json!({
        "roleArn": ROLE_ARN,
        "sizeInGiB": row.size_in_gib,
        "tagSpecifications": [{
            "resourceType": "volume",
            "tags": [{ "key": RUN_TAG_KEY, "value": run_tag }],
        }],
    });
    if let Some(volume_type) = row.volume_type {
        managed["volumeType"] = json!(volume_type);
    }
    if let Some(delete_on_termination) = row.delete_on_termination {
        managed["terminationPolicy"] = json!({ "deleteOnTermination": delete_on_termination });
    }
    json!({
        "cluster": CLUSTER,
        "taskDefinition": row.family,
        "launchType": "FARGATE",
        "count": 1,
        "networkConfiguration": { "awsvpcConfiguration": {
            "subnets": [subnet],
            "assignPublicIp": "ENABLED",
        } },
        "volumeConfigurations": [{ "name": VOLUME, "managedEBSVolume": managed }],
    })
}

/// The one task `DescribeTasks` reports for `arn`.
async fn described_task(router: &MultiServiceRouter, arn: &str, case: &str) -> Value {
    let read = ecs_ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [arn] }),
        case,
    )
    .await;
    read["tasks"][0].clone()
}

/// The `AmazonElasticBlockStorage` attachment of one task view, as `(status, volumeId)`.
fn ebs_attachment(task: &Value) -> Option<(String, Option<String>)> {
    task["attachments"]
        .as_array()?
        .iter()
        .find(|attachment| attachment["type"].as_str() == Some(EBS_ATTACHMENT_TYPE))
        .map(|attachment| {
            let volume_id = attachment["details"]
                .as_array()
                .and_then(|details| {
                    details
                        .iter()
                        .find(|detail| detail["name"].as_str() == Some(DETAIL_VOLUME_ID))
                        .and_then(|detail| detail["value"].as_str().map(str::to_string))
                })
                .filter(|volume_id| !volume_id.is_empty());
            (
                attachment["status"].as_str().unwrap_or_default().to_string(),
                volume_id,
            )
        })
}

/// Look at the task behind `arn` until its `lastStatus` is `wanted`, and answer that view —
/// waiting for the CONDITION, not for a span.
async fn task_at(router: &MultiServiceRouter, arn: &str, wanted: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let task = described_task(router, arn, case).await;
        if task["lastStatus"].as_str() == Some(wanted) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach {wanted}, got {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `DescribeVolumes` answer for ONE volume, which is what every per-volume assertion reads:
/// asking for one volume at a time is what makes each read unambiguous.
async fn describe_volume(router: &MultiServiceRouter, volume_id: &str) -> (u16, String) {
    ec2_call(router, "DescribeVolumes", &[("VolumeId.1", volume_id)]).await
}

/// The attachments one volume's answer reports, as `(state, associatedResource)` pairs.
fn volume_attachments(answer: &str) -> Vec<(String, String)> {
    let Some(set) = opt_element(answer, "attachmentSet") else {
        return Vec::new();
    };
    items_of(&set)
        .into_iter()
        .map(|attachment| {
            (
                elements(attachment, "status")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
                elements(attachment, "associatedResource")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// The `VolumeState` one volume's answer reports.
///
/// Both a volume's own state and an attachment's are written under the element name `status`
/// (`Volume$State` and `VolumeAttachment$State` each carry `xmlName: status`), so the volume's
/// is read as the first `status` carrying one of the values `VolumeState` lists
/// ([`VOLUME_STATES`]) — an attachment's states are its own and are none of them.
fn volume_state(answer: &str) -> String {
    elements(answer, "status")
        .into_iter()
        .find(|status| VOLUME_STATES.contains(&status.as_str()))
        .unwrap_or_default()
}

/// RULE: Amazon ECS manages the volume a launch configured at launch for the life of the task
/// it created it for — `in-use` and attached to that task while it runs, deleted from the
/// account when the task stops unless the launch asked for it to be kept, in which case it is
/// left in the account attached to nothing.
#[tokio::test]
async fn a_stopped_tasks_managed_ebs_volume_is_released_as_its_launch_asked() {
    let router = emulator();
    let subnet = routed_subnet(&router).await;
    seed_ecs(&router).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let run_tag = format!("ebsrelease{index}");
        let launched = ecs_ok(
            &router,
            "RunTask",
            run_task_body(row, &subnet, &run_tag),
            case,
        )
        .await;
        let arn = launched["tasks"][0]["taskArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a task ARN, got {launched}"))
            .to_string();

        // The volume the account holds for this task, as the task itself reports it: the id is
        // Amazon EC2's, so everything below resolves the volume the task was given rather than
        // one this suite made up.
        let deadline = Instant::now() + POLL_BUDGET;
        let volume_id = loop {
            let task = described_task(&router, &arn, case).await;
            if let Some((_, Some(volume_id))) = ebs_attachment(&task) {
                break volume_id;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the task to report the volume it was given, got {task}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        // Which is also the volume the configuration's own tag finds, so the id below is the
        // one a client resolves the task's storage by.
        let tagged = ec2(
            &router,
            "DescribeVolumes",
            &[
                ("Filter.1.Name", &format!("tag:{RUN_TAG_KEY}")),
                ("Filter.1.Value.1", &run_tag),
            ],
        )
        .await;
        let mut tagged_ids = elements(&tagged, "volumeId");
        tagged_ids.sort();
        tagged_ids.dedup();
        assert_eq!(
            tagged_ids,
            vec![volume_id.clone()],
            "case {case:?}: expected exactly the task's own volume under the tag, got {tagged}"
        );

        // A task that is RUNNING holds its volume: it is `in-use`, attached to the task Amazon
        // ECS created it for, and the task's attachment reports it in place.
        if row.stopped_by_caller {
            let running = task_at(&router, &arn, RUNNING, case).await;
            assert_eq!(
                ebs_attachment(&running).map(|(status, _)| status),
                Some(ATTACHED.to_string()),
                "case {case:?}: expected the volume attachment in place, got {running}"
            );
            let (status, held) = describe_volume(&router, &volume_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the running task's volume to resolve, got {held}"
            );
            assert_eq!(
                volume_state(&held),
                VOLUME_IN_USE,
                "case {case:?}: expected the volume in use, got {held}"
            );
            assert_eq!(
                volume_attachments(&held),
                vec![("attached".to_string(), arn.clone())],
                "case {case:?}: expected one attachment, to the task itself, got {held}"
            );

            ecs_ok(
                &router,
                "StopTask",
                json!({ "cluster": CLUSTER, "task": arn.clone(), "reason": "the row is done" }),
                case,
            )
            .await;
        }

        // Once the task has STOPPED the volume is released the way the launch asked.
        task_at(&router, &arn, STOPPED, case).await;
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let (status, answer) = describe_volume(&router, &volume_id).await;
            let task = described_task(&router, &arn, case).await;
            let attachment = ebs_attachment(&task).map(|(status, _)| status);
            let settled = if row.volume_deleted {
                // The volume is gone from the account: the owning service refuses its id the
                // way it refuses any volume it does not hold.
                status != 200
                    && attachment.as_deref() == Some(DELETED)
            } else {
                // The volume is left in the account, attached to nothing.
                status == 200
                    && volume_attachments(&answer).is_empty()
                    && attachment.as_deref() == Some(DETACHED)
            };
            if settled {
                if row.volume_deleted {
                    assert_eq!(
                        status, BAD_REQUEST,
                        "case {case:?}: expected the documented refusal status, got {status} \
                         with {answer}"
                    );
                    assert_eq!(
                        elements(&answer, "Code").into_iter().next().as_deref(),
                        Some(INVALID_VOLUME_NOT_FOUND),
                        "case {case:?}: expected {INVALID_VOLUME_NOT_FOUND}, got {answer}"
                    );
                    assert_eq!(
                        elements(&answer, "Message").into_iter().next(),
                        Some(format!("The volume '{volume_id}' does not exist.")),
                        "case {case:?}: expected the sentence naming the volume, got {answer}"
                    );
                } else {
                    assert_eq!(
                        volume_state(&answer),
                        VOLUME_AVAILABLE,
                        "case {case:?}: expected the kept volume available, got {answer}"
                    );
                    assert_eq!(
                        elements(&answer, "size").into_iter().next(),
                        Some(row.size_in_gib.to_string()),
                        "case {case:?}: expected the kept volume at the size the launch asked \
                         for, got {answer}"
                    );
                }
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the volume released (deleted: {}), got {status} with \
                 {answer} and the attachment {attachment:?}",
                row.volume_deleted
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}
