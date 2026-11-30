// SPDX-License-Identifier: CC0-1.0

//! WHICH endpoint of a real-time log configuration receives the record of a served viewer
//! request — end to end over HTTP, with CloudFront, Kinesis and IAM on one engine.
//!
//! RULE: **the record of every viewer request the edge serves for a cache behaviour that names a
//! real-time log configuration is written to an endpoint of that configuration only where the
//! role that endpoint names is allowed, at the moment of delivery, to put a record on the stream
//! that endpoint names** (`KinesisStreamConfig$RoleARN` is "the ARN of an IAM role that
//! CloudFront can use to send real-time log data to your Kinesis data stream"). An endpoint whose
//! role is not allowed that write — because no statement grants it, because the grant is on
//! another resource, or because a statement denies it — receives NOTHING, for every request
//! served while that is so, and the delivery that is withheld is that endpoint's alone: every
//! other endpoint of the same configuration still receives one record per served request.
//!
//! The sibling [`crate::edge_realtime_logs`] suite pins that rule for ONE served request, and
//! [`crate::edge_realtime_logs_over_an_s3_origin`] pins the record's values for a request served
//! out of a private bucket. Neither can say that the absence a client measures is an absence
//! over a WINDOW rather than a race with one delivery: a client that cannot observe its records
//! reads the stream again after each of several requests, and what identifies a withheld
//! delivery is that the stream behind the under-privileged role stays empty across all of them
//! while the control endpoints beside it count up one record per request. That is what this
//! suite drives, and it spans the shapes a role's policy decides the write by: the resource named
//! exactly, through the whole-element wildcard and as ANOTHER stream's ARN, and the refusal
//! arriving as an omission, as a deny of the action and as a deny of every action of the service.
//!
//! The harness is [`crate::edge_realtime_logs`]'s — the router carrying Kinesis and IAM, the
//! stream, role, configuration and distribution builders, the viewer request and the record
//! reader with its field-by-field check — so this suite states only what it drives differently.
//! Every record it reads is read from KINESIS itself, which is what a client polling the stream
//! sees.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{awaited_deployment, call, API_VERSION, HOST};
use crate::edge_realtime_logs::{
    assert_record, awaited_active, data_stream, delivery_role, emulator_with_kinesis_and_iam,
    policy, realtime_log_config, stream_records, view, window, EndPoint, Probe,
    DEFAULT_BEHAVIOR_PATTERN,
};

/// The fields every endpoint's configuration includes: the set a client polling for its first
/// log line configures, plus the identifier the edge stamped on the answer it served — which is
/// what ties one record to one of the requests driven. Every name is one of the service's
/// published catalogue (`crate::state::REALTIME_LOG_FIELDS`).
const FIELDS: &[&str] = &[
    "timestamp",
    "c-ip",
    "cs-uri-stem",
    "sc-status",
    "x-edge-response-result-type",
    "x-edge-request-id",
];

/// `SamplingRate` 100: "a whole number between 1 and 100 (inclusive) to determine the percentage
/// of viewer requests that are represented in the real-time log data", so every request the
/// behaviour covers is represented and what an empty stream reports is the delivery and not the
/// sampling.
const EVERY_REQUEST: i64 = 100;

/// How the edge classified an answer the ORIGIN produced for the request.
const MISS: &str = "Miss";

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose `MinTTL`, `DefaultTTL` and
/// `MaxTTL` are all zero (`crate::state::MANAGED_CACHE_POLICIES`): under it the edge cache holds
/// nothing, so every round's request reaches the origin and is classified a miss, however many
/// rounds ask for the same path.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// Which resource a role's policy states its grant or its refusal ON.
enum Scope {
    /// The stream this endpoint itself delivers to.
    Own,
    /// Every resource, through the whole-element wildcard.
    Any,
    /// ANOTHER stream of the same configuration — the one the first row delivers to — so the
    /// grant is a grant on a resource this write is not made to.
    Another,
}

/// One endpoint of the configuration: what the role it names is allowed on the stream it names,
/// and whether it therefore receives the record of each served viewer request.
struct Row {
    case: &'static str,
    /// The `(effect, action)` pairs the role's one inline policy carries, each on the resource
    /// `scope` names.
    statements: &'static [(&'static str, &'static str)],
    scope: Scope,
    /// Whether this endpoint receives one record per served viewer request.
    delivers: bool,
}

/// The endpoints driven, differing along what their roles' policies state: the write granted on
/// the endpoint's own stream and on every resource; and the four ways a policy withholds it —
/// naming only other actions, granting it on another stream, denying the action beside a wildcard
/// allow, and denying every action of the service.
fn rows() -> &'static [Row] {
    &[
        Row {
            case: "a role allowed the put on its own stream",
            statements: &[("Allow", "kinesis:PutRecord")],
            scope: Scope::Own,
            delivers: true,
        },
        Row {
            case: "a role allowed the put on every resource",
            statements: &[("Allow", "kinesis:PutRecord")],
            scope: Scope::Any,
            delivers: true,
        },
        Row {
            case: "a role granted only the stream's describes",
            statements: &[
                ("Allow", "kinesis:DescribeStream"),
                ("Allow", "kinesis:DescribeStreamSummary"),
            ],
            scope: Scope::Own,
            delivers: false,
        },
        Row {
            case: "a role allowed the put on another stream only",
            statements: &[("Allow", "kinesis:PutRecord")],
            scope: Scope::Another,
            delivers: false,
        },
        Row {
            case: "a role explicitly denied the put beside a wildcard allow",
            statements: &[("Allow", "kinesis:*"), ("Deny", "kinesis:PutRecord")],
            scope: Scope::Own,
            delivers: false,
        },
        Row {
            case: "a role denied every action of the service beside the put it is allowed",
            statements: &[("Allow", "kinesis:PutRecord"), ("Deny", "kinesis:*")],
            scope: Scope::Own,
            delivers: false,
        },
    ]
}

/// The data stream of the row at `index`.
fn stream_name(index: usize) -> String {
    format!("rtl-delivery-role-{index}")
}

/// The delivery role of the row at `index`.
fn role_name(index: usize) -> String {
    format!("cf-rtl-delivery-role-{index}")
}

/// One distribution over the origin this service serves itself, whose DEFAULT cache behaviour
/// names `realtime_log_config_arn` and the AWS-managed caching-disabled cache policy, answering
/// the identifier its deployment is polled by and the domain name a viewer dials it at.
///
/// Stated here rather than taken from the sibling harness because the non-caching is part of what
/// this suite drives: the rounds have to each reach the origin, and it is the cache POLICY that
/// says so rather than an absent legacy TTL.
async fn uncached_distribution(
    router: &MultiServiceRouter,
    reference: &str,
    realtime_log_config_arn: &str,
) -> (String, String) {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>{HOST}</DomainName></Origin>\
         </Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         <RealtimeLogConfigArn>{realtime_log_config_arn}</RealtimeLogConfigArn>\
         </DefaultCacheBehavior>\
         <Comment>{reference}</Comment>\
         <PriceClass>PriceClass_All</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    );
    let answer = call(
        router,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        Some(&body),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "case {reference}: expected HTTP 201 creating the distribution, got {} with {}",
        answer.status, answer.raw
    );
    let id = answer
        .root()
        .find_text("Id")
        .unwrap_or_else(|| panic!("case {reference}: the create carries no Id: {}", answer.raw))
        .to_string();
    let domain = answer
        .root()
        .find_text("DomainName")
        .unwrap_or_else(|| {
            panic!(
                "case {reference}: the create carries no DomainName: {}",
                answer.raw
            )
        })
        .to_string();
    (id, domain)
}

/// What a role may do on the stream its endpoint names decides whether that endpoint receives
/// each served request's record, over the whole window a client reads the stream across: the
/// endpoints whose roles allow the write count up one record per served request, in the order
/// the requests were served, while the endpoints whose roles do not stay empty throughout.
#[tokio::test]
async fn an_endpoints_deliveries_follow_what_its_role_may_do_on_the_stream_it_names() {
    let router = emulator_with_kinesis_and_iam();
    let rows = rows();

    // Every stream is created before any of them is waited for: the clock owes each stream its
    // creation from the moment that stream was asked for, so the table waits about as long as
    // one stream does.
    let mut stream_arns: Vec<String> = Vec::new();
    for index in 0..rows.len() {
        stream_arns.push(data_stream(&router, &stream_name(index)).await);
    }

    // One endpoint per row, each naming its OWN stream and a role whose policy states this
    // row's grant or refusal — on its own stream, on every resource, or on the stream of the
    // first row, which is a resource its own write is not made to.
    let mut end_points: Vec<EndPoint> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let resource = match row.scope {
            Scope::Own => stream_arns[index].clone(),
            Scope::Any => "*".to_string(),
            Scope::Another => stream_arns[0].clone(),
        };
        let role_arn =
            delivery_role(&router, &role_name(index), &policy(row.statements, &resource)).await;
        end_points.push(EndPoint {
            role_arn,
            stream_arn: stream_arns[index].clone(),
        });
    }

    // ONE configuration naming every endpoint, on ONE distribution's default cache behaviour:
    // what decides each stream's outcome is its own endpoint's role and nothing else.
    let (config_arn, reported) = realtime_log_config(
        &router,
        "delivery-role-authorization",
        EVERY_REQUEST,
        FIELDS,
        &end_points,
    )
    .await;
    // Under the caching-disabled cache policy the behaviour holds nothing, so each round's
    // request is answered by the origin and owes its own record.
    let (distribution_id, domain) = uncached_distribution(
        &router,
        "realtime-logs-delivery-role-authorization",
        &config_arn,
    )
    .await;
    for index in 0..rows.len() {
        awaited_active(&router, &stream_name(index)).await;
    }
    awaited_deployment(&router, "delivery-role-authorization", &distribution_id).await;

    // The rounds a client measuring an absence drives: several requests through the edge, with
    // the streams read again after each of them. The paths differ between rounds and one repeats,
    // so a record is tied to its round by more than its order.
    let rounds: [String; 3] = [
        format!("/{API_VERSION}/distribution"),
        format!("/{API_VERSION}/origin-access-control"),
        format!("/{API_VERSION}/distribution"),
    ];
    let window = window();
    let mut served: Vec<Probe> = Vec::new();
    for (round, path) in rounds.iter().enumerate() {
        let answer = view(&router, &domain, "GET", path).await;
        assert_eq!(
            answer.status, 200,
            "round {round}: expected the origin's answer to the viewer request for {path}, got {}",
            answer.status
        );
        served.push(Probe {
            method: "GET",
            path: path.clone(),
            query: "",
            domain: domain.clone(),
            status: 200,
            result_type: MISS,
            request_id: answer.request_id,
            pattern: DEFAULT_BEHAVIOR_PATTERN.to_string(),
            window,
        });

        for (index, row) in rows.iter().enumerate() {
            let records = stream_records(&router, &stream_arns[index]).await;
            let owed = if row.delivers { served.len() } else { 0 };
            assert_eq!(
                records.len(),
                owed,
                "case {} (after {} served request(s)): expected {owed} record(s) on this \
                 stream, got {records:?}",
                row.case,
                served.len()
            );
            // Each record describes the request of its own round, read by the field list the
            // configuration reported — so a stream receiving another round's record, or a value
            // from another request, fails the row.
            for (record, probe) in records.iter().zip(&served) {
                assert_record(row.case, &reported, record, probe);
            }
        }
    }
}
