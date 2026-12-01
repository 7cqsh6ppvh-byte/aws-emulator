// SPDX-License-Identifier: CC0-1.0

//! WHERE a VPC flow log publishes is named ONCE — asserted across the services that own a
//! destination, over the wire EC2 speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML; README.md / OPERATIONS.md "Wire protocol").
//!
//! RULE: `LogGroupName` and `LogDestination` are two ways of naming the ONE destination a flow
//! log publishes to — "specify the ARN of a CloudWatch Logs log group … Alternatively, use the
//! LogGroupName parameter" (`CreateFlowLogsRequest$LogDestination`) — so a `CreateFlowLogs`
//! that carries BOTH has named two destinations for one delivery and is refused: HTTP 400,
//! error code `InvalidParameter`, and the one sentence AWS words for that conflict, which names
//! the two members and takes no part from the request or from state. Nothing is stored, so no
//! later `DescribeFlowLogs` reports a flow log for a resource the refused call named. Either
//! member ALONE names the destination and is served.
//!
//! The destination of such a request belongs to ANOTHER service, so Amazon S3 is mounted on the
//! SAME engine EC2 is served from and each bucket below is created through that service's own
//! wire: the rows then cover a destination its owner really holds beside one nothing ever
//! created, which pins that the refusal is a fact of the REQUEST and precedes resolving the
//! destination against its owner at all.
//!
//! The rows differ along what the rule generalises over: the destination TYPE in force (each of
//! the three the model admits, and the one left to its documented default), the kind of ARN the
//! second member carries (a bucket, a bucket with a subfolder, a log group, a delivery stream),
//! whether the destination's owner holds it, and how many resources one call monitors.
//!
//! Beside `flow_log_request_member_agreement.rs`, which holds the same rule over EC2 ALONE and
//! against the store: that suite cannot say whether the refusal survives a destination its
//! owner really holds, because no owner is mounted in it, and it reads the store rather than
//! the service's own report. Both of those are this suite's subject, so the two are kept
//! apart rather than one of them growing a second emulator.

use std::sync::Arc;

use bytes::Bytes;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_query::{call, element, elements, error_code, error_message};
use crate::wire::{self, param, Param};

/// The Region every call here is signed for. It is also the one Region an Amazon S3
/// `CreateBucket` with no `CreateBucketConfiguration` places a bucket in.
const REGION: &str = "us-east-1";

/// The sentence AWS words for a request that named its destination twice: wholly fixed text
/// naming both modelled members, with no part taken from the request.
const EXPECTED_MESSAGE: &str = "Please only provide LogGroupName or only provide LogDestination.";

/// A bucket Amazon S3 really holds, created through that service's own wire below.
const HELD_BUCKET: &str = "ec2-flow-log-named-once-held";

/// A bucket nothing ever created, so Amazon S3 holds no such destination.
const ABSENT_BUCKET: &str = "ec2-flow-log-named-once-never-created";

/// The log group every create here names by name: "a new or existing CloudWatch Logs log group"
/// (`CreateFlowLogsRequest$LogGroupName`), so EC2 resolves nothing for it.
const LOG_GROUP: &str = "/aws/vpc/flow-log-named-once";

/// That same group named the other documented way: "specify the ARN of a CloudWatch Logs log
/// group. For example: arn:aws:logs:region:account_id:log-group:my_group"
/// (`CreateFlowLogsRequest$LogDestination`).
const LOG_GROUP_ARN: &str =
    "arn:aws:logs:us-east-1:000000000000:log-group:/aws/vpc/flow-log-named-once";

/// A Kinesis Data Firehose destination, as that same member documents one. No Firehose service
/// is mounted here: a request naming two destinations is refused before any destination is
/// resolved against its owner, which is part of what these rows assert.
const STREAM_ARN: &str = "arn:aws:firehose:us-east-1:000000000000:deliverystream:flow-named-once";

/// The delivery role a CloudWatch Logs flow log requires: "this parameter is required if the
/// destination type is cloud-watch-logs" (`CreateFlowLogsRequest$DeliverLogsPermissionArn`).
const DELIVER_LOGS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/flow-logs-delivery";

/// The `LogDestinationType` members, spelled as the model spells them
/// (`smithy_query(query="shape",shape="LogDestinationType")`).
const S3: &str = "s3";
const CLOUD_WATCH_LOGS: &str = "cloud-watch-logs";
const KINESIS_DATA_FIREHOSE: &str = "kinesis-data-firehose";

/// Amazon EC2 and Amazon S3 over ONE shared engine, exactly as the assembled router mounts
/// them — so a bucket created through Amazon S3 is the destination EC2 resolves.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the emulator's own concern and is exercised elsewhere;
        // these cases are about these two services' behaviour.
        router.set_request_authentication(false);
        router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// The SigV4 `Authorization` header of a request signed for `service`, which is how the
    /// router picks the service a request belongs to.
    fn authorization(service: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTESTEC2/20260101/{REGION}/{service}/\
             aws4_request, SignedHeaders=host;x-amz-date, Signature=00"
        )
    }

    /// One of EC2's own ec2Query actions, as its HTTP status and XML body.
    async fn ec2_call(&self, action: &str, params: &[Param]) -> (u16, String) {
        call(&self.router, REGION, action, params).await
    }

    /// `PUT /<bucket>` — Amazon S3's `CreateBucket`, path style and with no
    /// `CreateBucketConfiguration`, which places the bucket in [`REGION`].
    async fn given_bucket(&self, name: &str) {
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("/{name}"))
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("authorization", Self::authorization("s3"))
            .body(Bytes::new())
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, 200,
            "setup: CreateBucket({name:?}) must answer 200, got {status} with body {body}"
        );
    }

    /// One VPC of the account, through EC2's own `CreateVpc`: a flow log monitors a resource
    /// this account holds. `octet` picks the row's own address range, so no two rows share one.
    async fn given_vpc(&self, octet: u8) -> String {
        let cidr_block = format!("10.{octet}.0.0/16");
        let (status, body) = self
            .ec2_call("CreateVpc", &[param("CidrBlock", &cidr_block)])
            .await;
        assert_eq!(
            status, 200,
            "setup: CreateVpc({cidr_block}) must answer 200, got {status} with body {body}"
        );
        element(&body, "vpcId")
            .unwrap_or_else(|| panic!("setup: CreateVpc({cidr_block}) reported no vpcId: {body}"))
    }

    /// The flow logs `DescribeFlowLogs` reports for the monitored resource `resource_id`, as
    /// the answer and the `flowLogId`s in it — the read a client audits its coverage with.
    async fn described_for_resource(&self, case: &str, resource_id: &str) -> (String, Vec<String>) {
        let (status, body) = self
            .ec2_call(
                "DescribeFlowLogs",
                &[
                    param("Filter.1.Name", "resource-id"),
                    param("Filter.1.Value.1", resource_id),
                ],
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeFlowLogs for {resource_id} must answer 200, got {status} \
             with body {body}"
        );
        let ids = elements(&body, "flowLogId");
        (body, ids)
    }
}

/// The ids a `CreateFlowLogs` answer reports under `flowLogIdSet`.
fn created_ids(case: &str, body: &str) -> Vec<String> {
    let document = wire::document(case, body);
    wire::set_items(document.root_element(), "flowLogIdSet")
        .into_iter()
        .map(|item| item.text().unwrap_or_default().to_string())
        .collect()
}

/// The monitored resources a `CreateFlowLogs` answer reports as `unsuccessful`.
fn unsuccessful_resources(case: &str, body: &str) -> Vec<String> {
    let document = wire::document(case, body);
    wire::set_items(document.root_element(), "unsuccessful")
        .into_iter()
        .map(|item| wire::child_text(item, "resourceId").unwrap_or_default())
        .collect()
}

/// One row of the destination-named-twice table: the case, the destination type the request
/// names (`None` for the member's documented default), the ARN it carries beside the log group
/// NAME, and how many resources the one call monitors.
struct NamedTwiceRow {
    case: &'static str,
    log_destination_type: Option<&'static str>,
    log_destination: String,
    monitored: usize,
}

/// A `CreateFlowLogs` that names its destination TWICE is refused `InvalidParameter` with the
/// one sentence AWS words for it, and stores nothing — whichever destination type is in force,
/// whichever ARN the second member carries, and whether or not that destination's owner holds
/// it.
#[tokio::test]
async fn a_destination_named_twice_is_refused_whether_or_not_its_owner_holds_it() {
    let emulator = Emulator::new();
    emulator.given_bucket(HELD_BUCKET).await;

    let rows = vec![
        NamedTwiceRow {
            case: "a log group name and a bucket Amazon S3 holds, under s3",
            log_destination_type: Some(S3),
            log_destination: format!("arn:aws:s3:::{HELD_BUCKET}"),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "a log group name and a held bucket with a subfolder, under s3",
            log_destination_type: Some(S3),
            log_destination: format!("arn:aws:s3:::{HELD_BUCKET}/vpc/"),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "a log group name and a bucket nothing created, under s3",
            log_destination_type: Some(S3),
            log_destination: format!("arn:aws:s3:::{ABSENT_BUCKET}"),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "a log group name and a log group ARN, under cloud-watch-logs",
            log_destination_type: Some(CLOUD_WATCH_LOGS),
            log_destination: LOG_GROUP_ARN.to_string(),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "a log group name and a log group ARN, under the default destination type",
            log_destination_type: None,
            log_destination: LOG_GROUP_ARN.to_string(),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "a log group name and a delivery stream ARN, under kinesis-data-firehose",
            log_destination_type: Some(KINESIS_DATA_FIREHOSE),
            log_destination: STREAM_ARN.to_string(),
            monitored: 1,
        },
        NamedTwiceRow {
            case: "two monitored VPCs, a log group name and a held bucket, under s3",
            log_destination_type: Some(S3),
            log_destination: format!("arn:aws:s3:::{HELD_BUCKET}"),
            monitored: 2,
        },
    ];

    // Each row monitors VPCs of its own, so what a later read reports for them is this row's
    // own answer.
    let mut next_octet: u8 = 40;
    for row in &rows {
        let NamedTwiceRow {
            case,
            log_destination_type,
            log_destination,
            monitored,
        } = row;

        let mut vpc_ids = Vec::new();
        for _ in 0..*monitored {
            vpc_ids.push(emulator.given_vpc(next_octet).await);
            next_octet += 1;
        }

        let mut params = vec![
            param("ResourceType", "VPC"),
            param("TrafficType", "ALL"),
            param("LogGroupName", LOG_GROUP),
            param("LogDestination", log_destination),
        ];
        for (index, vpc_id) in vpc_ids.iter().enumerate() {
            params.push(param(&format!("ResourceId.{}", index + 1), vpc_id));
        }
        match log_destination_type {
            Some(log_destination_type) => {
                params.push(param("LogDestinationType", log_destination_type))
            }
            // The default destination type is cloud-watch-logs, whose delivery requires this
            // role — carried so that the request is otherwise a well-formed one.
            None => params.push(param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN)),
        }

        let (status, body) = emulator.ec2_call("CreateFlowLogs", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "InvalidParameter",
            "case {case:?}: expected the code \"InvalidParameter\", got {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, EXPECTED_MESSAGE,
            "case {case:?}: expected the message {EXPECTED_MESSAGE:?}, got {message:?}"
        );

        for vpc_id in &vpc_ids {
            let (described, ids) = emulator.described_for_resource(case, vpc_id).await;
            assert!(
                ids.is_empty(),
                "case {case:?}: a refused create must store nothing, but DescribeFlowLogs \
                 reports {ids:?} for {vpc_id} in {described}"
            );
        }
    }
}

/// One row of the served table: the case, the destination type the request names (`None` for
/// the default), the ONE member that names the destination, whether that destination type
/// requires the delivery role, and what a later `DescribeFlowLogs` must report for the
/// destination.
struct ServedRow {
    case: &'static str,
    log_destination_type: Option<&'static str>,
    destination_member: (&'static str, String),
    needs_delivery_role: bool,
    expected_type: &'static str,
    expected_log_destination: Option<String>,
    expected_log_group_name: Option<&'static str>,
}

/// The other side of that rule: EITHER member on its own names the destination, is served, and
/// reads back through `DescribeFlowLogs` as the request named it — so the refusal above is
/// about naming the destination twice and not about either member.
#[tokio::test]
async fn either_destination_member_alone_is_served_and_reads_back() {
    let emulator = Emulator::new();
    emulator.given_bucket(HELD_BUCKET).await;

    let rows: [ServedRow; 4] = [
        ServedRow {
            case: "a bucket Amazon S3 holds, named by LogDestination alone",
            log_destination_type: Some(S3),
            destination_member: ("LogDestination", format!("arn:aws:s3:::{HELD_BUCKET}")),
            needs_delivery_role: false,
            expected_type: S3,
            expected_log_destination: Some(format!("arn:aws:s3:::{HELD_BUCKET}")),
            expected_log_group_name: None,
        },
        ServedRow {
            case: "a held bucket with a subfolder, named by LogDestination alone",
            log_destination_type: Some(S3),
            destination_member: ("LogDestination", format!("arn:aws:s3:::{HELD_BUCKET}/vpc/")),
            needs_delivery_role: false,
            expected_type: S3,
            expected_log_destination: Some(format!("arn:aws:s3:::{HELD_BUCKET}/vpc/")),
            expected_log_group_name: None,
        },
        ServedRow {
            case: "a log group named by LogGroupName alone",
            log_destination_type: Some(CLOUD_WATCH_LOGS),
            destination_member: ("LogGroupName", LOG_GROUP.to_string()),
            needs_delivery_role: true,
            expected_type: CLOUD_WATCH_LOGS,
            // An ARN takes a Region and an account id the request never gave, so a group named
            // by name leaves the destination member unset.
            expected_log_destination: None,
            expected_log_group_name: Some(LOG_GROUP),
        },
        ServedRow {
            case: "a log group named by LogDestination alone, under the default type",
            log_destination_type: None,
            destination_member: ("LogDestination", LOG_GROUP_ARN.to_string()),
            needs_delivery_role: true,
            expected_type: CLOUD_WATCH_LOGS,
            expected_log_destination: Some(LOG_GROUP_ARN.to_string()),
            // The group's NAME is the segment of that ARN which names it.
            expected_log_group_name: Some(LOG_GROUP),
        },
    ];

    // Each row takes the next address range, so no two rows share a VPC.
    for (next_octet, row) in (60_u8..).zip(rows.iter()) {
        let ServedRow {
            case,
            log_destination_type,
            destination_member: (member, value),
            needs_delivery_role,
            expected_type,
            expected_log_destination,
            expected_log_group_name,
        } = row;

        // One VPC per row: one resource carries one flow log of a given configuration and
        // destination.
        let vpc_id = emulator.given_vpc(next_octet).await;

        let mut params = vec![
            param("ResourceType", "VPC"),
            param("ResourceId.1", &vpc_id),
            param("TrafficType", "ALL"),
            param(member, value),
        ];
        if let Some(log_destination_type) = log_destination_type {
            params.push(param("LogDestinationType", log_destination_type));
        }
        if *needs_delivery_role {
            params.push(param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN));
        }

        let (status, body) = emulator.ec2_call("CreateFlowLogs", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let failed = unsuccessful_resources(case, &body);
        assert!(
            failed.is_empty(),
            "case {case:?}: expected no unsuccessful item, got {failed:?} in {body}"
        );
        let ids = created_ids(case, &body);
        assert_eq!(
            ids.len(),
            1,
            "case {case:?}: expected exactly one flow log id, got {ids:?} in {body}"
        );
        let expected_prefix = format!("{}-", ec2::state::FLOW_LOG_ID_PREFIX);
        assert!(
            ids[0].starts_with(&expected_prefix),
            "case {case:?}: expected an id prefixed {expected_prefix:?}, got {ids:?}"
        );

        let (described, described_ids) = emulator.described_for_resource(case, &vpc_id).await;
        assert_eq!(
            described_ids, ids,
            "case {case:?}: DescribeFlowLogs must report the created flow log {ids:?}, got \
             {described_ids:?} in {described}"
        );
        let reported_type = element(&described, "logDestinationType");
        assert_eq!(
            reported_type.as_deref(),
            Some(*expected_type),
            "case {case:?}: expected the destination type {expected_type:?}, got \
             {reported_type:?} in {described}"
        );
        let reported_destination = element(&described, "logDestination");
        assert_eq!(
            reported_destination.as_deref(),
            expected_log_destination.as_deref(),
            "case {case:?}: expected logDestination {expected_log_destination:?}, got \
             {reported_destination:?} in {described}"
        );
        let reported_group = element(&described, "logGroupName");
        assert_eq!(
            reported_group.as_deref(),
            *expected_log_group_name,
            "case {case:?}: expected logGroupName {expected_log_group_name:?}, got \
             {reported_group:?} in {described}"
        );
    }
}
