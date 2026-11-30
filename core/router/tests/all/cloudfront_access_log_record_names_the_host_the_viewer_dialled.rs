// SPDX-License-Identifier: CC0-1.0

//! STANDARD LOGGING v2 into a LOG GROUP: the access-log record a CloudFront distribution's edge
//! delivers for one served viewer request states the NAME THAT VIEWER DIALLED the distribution by.
//!
//! RULE: an access-log record describes the request the edge answered, so every field is read off
//! THAT request — `x-host-header` is "the value that the viewer included in the Host header for
//! this request", `cs-uri-stem` is "the portion of the URI that identifies the path and object"
//! and `sc-status` is "the HTTP status code of the response" — and a distribution answers to
//! several names at once: the `DomainName` CloudFront assigned it ("the domain name that
//! CloudFront assigned to the distribution") and each alternate domain name its `Aliases` carry
//! ("the CNAMEs, if any, for this distribution"). So two viewer requests to ONE distribution that
//! dialled two of its names produce records that differ in `x-host-header` — each naming the host
//! that viewer sent, verbatim, DNS names being matched case-insensitively — while the distribution
//! they describe, and the delivery that carries them, are the same.
//!
//! Only a cross-service suite can pin this: the sending side is CloudFront's edge over a private
//! Amazon S3 origin, and the record lands in a log group of CloudWatch Logs' own store, so the
//! answer and the record that describes it live in different services of one engine.
//! [`super::cloudfront_access_log_deliveries_carry_each_edge_request`] pins that EVERY live
//! delivery of a source carries one record per served request, with its own field layout, and
//! [`super::cloudfront_access_log_projections_join_across_destination_kinds`] pins the join across
//! destination kinds; neither varies the NAME the viewer addressed the distribution by, so neither
//! can tell a record that reports the dialled host from one that reports a constant of the
//! distribution.
//!
//! The rows span what the rule generalises over: the name dialled (the assigned domain, an
//! alternate domain name, another alternate domain name under a different top-level domain and at a
//! deeper label, and an alternate domain name dialled in another letter case), crossed with the
//! answer the request got (an object the origin serves at a bare key, one under a nested prefix,
//! and a key the bucket does not hold, whose grant does not let the edge list it — two statuses).
//!
//! No case sleeps a wait out or reads the wall clock: the distribution is polled until CloudFront
//! reports it deployed and the log group until it holds the records the pipeline owes, each under a
//! deadline far past every span the clock owes them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_access_log_deliveries_carry_each_edge_request::{
    is_date, is_time, records_until,
};
use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_origin_access_control, origin_domain, policy,
    put_bucket_policy, put_object, view, API_VERSION, CLOUDFRONT_HOST, CLOUDFRONT_PRINCIPAL, REGION,
};
use crate::logs_delivery_source_cloudfront_resource::logs;

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every viewer
/// request under it reaches the origin, so each one is a request of its own to be logged rather
/// than an answer the edge cache repeated.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The one `logType` a CloudFront delivery source sends ("For CloudFront, the valid value is
/// ACCESS_LOGS", `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
const LOG_TYPE: &str = "ACCESS_LOGS";

/// `DeliveryDestination$deliveryDestinationType` for a destination that is a log group
/// (`smithy_query(query="shape",shape="DeliveryDestinationType")`).
const CWL: &str = "CWL";

/// `DeliveryDestination$outputFormat` the destination here is created under: one of
/// `OutputFormat`'s own values (`smithy_query(query="shape",shape="OutputFormat")`), and the
/// structured one, so each record is a JSON object of its fields.
const OUTPUT_FORMAT: &str = "json";

/// The origin bucket, and the two objects it holds.
const BUCKET: &str = "cloudfront-host-header-origin";
const KEY: &str = "present.txt";
const PAYLOAD: &str = "the object the edge serves and logs";
const NESTED_KEY: &str = "reports/2026/held.csv";
const NESTED_PAYLOAD: &str = "the nested object the edge serves and logs";

/// The alternate domain names the distribution is also served on: customer domains, differing in
/// label depth and top-level domain, which is what makes them two names for the rule to tell apart.
const ALIAS: &str = "cdn.example.com";
const DEEP_ALIAS: &str = "assets.edge.example.net";

/// `Delivery$recordFields` — "the list of record fields to be delivered to the destination, in
/// order". Every name is one this log type's record schema carries, with the two calendar fields
/// of the serving instant the schema states as required first.
const FIELDS: &[&str] = &[
    "date",
    "time",
    "x-host-header",
    "cs-uri-stem",
    "sc-status",
    "x-edge-request-id",
];

/// The `ViewerCertificate` a configuration that declares an alternate domain name has to carry:
/// `ViewerCertificate` states that a distribution using `Aliases` names one of `ACMCertificateArn`
/// or `IAMCertificateId`, because CloudFront's own default certificate validates no domain name of
/// the caller's. Certificate Manager is not mounted here, so nothing resolves the value and the
/// configuration is accepted as written.
const CUSTOM_VIEWER_CERTIFICATE: &str = "<ViewerCertificate>\
     <ACMCertificateArn>arn:aws:acm:us-east-1:000000000000:certificate/\
     11111111-2222-3333-4444-555555555555</ACMCertificateArn>\
     <SSLSupportMethod>sni-only</SSLSupportMethod>\
     <MinimumProtocolVersion>TLSv1.2_2021</MinimumProtocolVersion></ViewerCertificate>";

/// The three services this suite exercises, mounted on `engine` exactly as the router mounts them,
/// with request authentication as `authenticated` says.
fn emulator(engine: &Arc<engine::InMemoryEngine>, authenticated: bool) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(authenticated);
    router.register_service(
        service_com_amazonaws_cloudfront_cloudfront2020_05_31::EmulatedService::new(Arc::clone(
            engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(engine)),
    );
    router
}

/// An ARN of a log group of this Region, which is what a delivery destination names.
fn log_group_arn(group: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{group}",
        engine::emulator_account_id()
    )
}

/// `cloudfront:CreateDistribution` over the S3 origin `bucket` under the origin access control
/// `control`, served on the alternate domain names `aliases` beside the name CloudFront assigns it,
/// answering the distribution's `(id, DomainName, ARN)`.
///
/// A create of its own rather than the sibling suites' shared one: `Aliases` is the member this
/// rule varies, and no shared helper states it.
async fn create_distribution_with_aliases(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    control: &str,
    aliases: &[&str],
) -> (String, String, String) {
    // `AliasList`'s member is named `CNAME` in XML.
    let mut alias_items = String::new();
    for alias in aliases {
        alias_items.push_str(&format!("<CNAME>{alias}</CNAME>"));
    }
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{bucket}-host-header</CallerReference>\
         <Aliases><Quantity>{}</Quantity><Items>{alias_items}</Items></Aliases>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>origin-bucket</Id><DomainName>{}</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         <OriginAccessControlId>{control}</OriginAccessControlId>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>origin-bucket</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a distribution served on its own name and on two others</Comment>\
         <Enabled>true</Enabled>\
         {CUSTOM_VIEWER_CERTIFICATE}\
         </DistributionConfig>",
        aliases.len(),
        origin_domain(bucket)
    );
    let created = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        &[("content-type", "application/xml")],
        ::bytes::Bytes::from(body),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateDistribution must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
    let (id, domain, arn) = (
        created.element("Id"),
        created.element("DomainName"),
        created.element("ARN"),
    );
    for (member, value) in [("Id", &id), ("DomainName", &domain), ("ARN", &arn)] {
        assert!(
            !value.is_empty(),
            "case {case:?}: the created distribution reports no {member}: {:?}",
            created.text()
        );
    }
    (id, domain, arn)
}

/// One viewer request of the table: the name it dialled the distribution by, what it asked for and
/// what it has to be answered.
struct Row {
    case: &'static str,
    /// The `Host` the viewer sent, or `None` for the domain name CloudFront assigned — which is
    /// only known once the distribution exists.
    host: Option<&'static str>,
    /// The path asked for, which is what `cs-uri-stem` states.
    path: &'static str,
    /// `sc-status` — the status the viewer was answered with.
    status: u16,
    /// The bytes the viewer has to be served, for a request the origin answers.
    body: Option<&'static str>,
}

/// The rows: the name dialled crossed with the answer the request got.
fn rows() -> [Row; 5] {
    [
        Row {
            case: "the domain name CloudFront assigned the distribution",
            host: None,
            path: "/present.txt",
            status: 200,
            body: Some(PAYLOAD),
        },
        Row {
            case: "an alternate domain name of the same distribution",
            host: Some(ALIAS),
            path: "/present.txt",
            status: 200,
            body: Some(PAYLOAD),
        },
        Row {
            case: "another alternate domain name, a label deeper and under another top-level \
                   domain, asking for a nested key",
            host: Some(DEEP_ALIAS),
            path: "/reports/2026/held.csv",
            status: 200,
            body: Some(NESTED_PAYLOAD),
        },
        Row {
            case: "an alternate domain name dialled in another letter case",
            host: Some("CDN.Example.COM"),
            path: "/present.txt",
            status: 200,
            body: Some(PAYLOAD),
        },
        Row {
            case: "a key the bucket does not hold, dialled by an alternate domain name",
            host: Some(DEEP_ALIAS),
            path: "/absent.txt",
            status: 403,
            body: None,
        },
    ]
}

/// What a record of `row` must state for ONE field, for a request whose answer carried
/// `request_id` and that dialled `host`; `None` for a field whose value is checked by its form.
fn expected_value(row: &Row, host: &str, request_id: &str, field: &str) -> Option<String> {
    match field {
        "x-host-header" => Some(host.to_string()),
        "cs-uri-stem" => Some(row.path.to_string()),
        "sc-status" => Some(row.status.to_string()),
        "x-edge-request-id" => Some(request_id.to_string()),
        _ => None,
    }
}

#[tokio::test]
async fn each_access_log_record_names_the_host_that_viewer_dialled() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let setup = emulator(&engine, false);
    // Viewer requests go through a router with request authentication ON and carry no credential
    // of any kind, exactly as a browser reaches a distribution.
    let viewers = emulator(&engine, true);
    let case = "the wired pipeline";

    create_bucket(&setup, case, BUCKET).await;
    put_object(&setup, case, BUCKET, KEY, PAYLOAD, &[]).await;
    put_object(&setup, case, BUCKET, NESTED_KEY, NESTED_PAYLOAD, &[]).await;
    let control =
        create_origin_access_control(&setup, case, "host-header-control", "always").await;
    let (id, domain, arn) =
        create_distribution_with_aliases(&setup, case, BUCKET, &control, &[ALIAS, DEEP_ALIAS])
            .await;
    // The grant the origin bucket carries for this distribution, written after the create because
    // it is scoped to the distribution's own ARN. It grants the read alone, so a key the bucket
    // does not hold is refused rather than reported absent.
    put_bucket_policy(
        &setup,
        case,
        BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{BUCKET}/*"),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;

    // The pipeline: the distribution is the SENDER, and one delivery carries its records into a log
    // group.
    let source = format!("{BUCKET}-source");
    let (status, answered) = logs(
        &setup,
        "PutDeliverySource",
        &json!({"name": &source, "resourceArn": &arn, "logType": LOG_TYPE}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutDeliverySource must be accepted, got {status} {answered}"
    );
    let group = format!("/aws/vendedlogs/{BUCKET}");
    let (status, answered) = logs(&setup, "CreateLogGroup", &json!({"logGroupName": &group})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLogGroup({group:?}) must succeed, got {status} {answered}"
    );
    let (status, answered) = logs(
        &setup,
        "PutDeliveryDestination",
        &json!({
            "name": format!("{BUCKET}-destination"),
            "outputFormat": OUTPUT_FORMAT,
            "deliveryDestinationConfiguration": {
                "destinationResourceArn": log_group_arn(&group),
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutDeliveryDestination must be accepted, got {status} {answered}"
    );
    assert_eq!(
        answered["deliveryDestination"]["deliveryDestinationType"].as_str(),
        Some(CWL),
        "case {case:?}: expected a {CWL} destination, got {answered}"
    );
    let destination_arn = answered["deliveryDestination"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, answered) = logs(
        &setup,
        "CreateDelivery",
        &json!({
            "deliverySourceName": &source,
            "deliveryDestinationArn": &destination_arn,
            "recordFields": FIELDS,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDelivery must be accepted, got {status} {answered}"
    );

    awaited_deployment(&setup, case, &id).await;

    // Each viewer request, the name it dialled, and the identifier the edge stamped on its answer.
    let rows = rows();
    let mut dialled: Vec<String> = Vec::new();
    let mut request_ids: Vec<String> = Vec::new();
    for row in &rows {
        let host = row.host.unwrap_or(domain.as_str()).to_string();
        let viewed = view(&viewers, &host, row.path).await;
        assert_eq!(
            viewed.status, row.status,
            "case {:?}: expected the edge at {host:?} to answer {}, got {} with {:?}",
            row.case,
            row.status,
            viewed.status,
            viewed.text()
        );
        if let Some(body) = row.body {
            assert_eq!(
                viewed.text(),
                body,
                "case {:?}: expected the origin's exact bytes, got {:?}",
                row.case,
                viewed.text()
            );
        }
        let request_id = viewed.header("x-amz-cf-id");
        assert!(
            !request_id.is_empty(),
            "case {:?}: the edge answered no X-Amz-Cf-Id (status {})",
            row.case,
            viewed.status
        );
        dialled.push(host);
        request_ids.push(request_id);
    }
    let distinct: BTreeSet<&String> = request_ids.iter().collect();
    assert_eq!(
        distinct.len(),
        rows.len(),
        "case the whole phase: expected {} distinct X-Amz-Cf-Id values, got {request_ids:?}",
        rows.len()
    );

    // The log group then carries one record per served request, each naming the host its own
    // viewer dialled.
    let held = records_until(&setup, &group, rows.len()).await;
    assert_eq!(
        held.len(),
        rows.len(),
        "case the destination log group: expected one record per served request ({}), got {held:?}",
        rows.len()
    );
    let wanted_keys: BTreeSet<&str> = FIELDS.iter().copied().collect();
    let mut by_request: BTreeMap<String, &Value> = BTreeMap::new();
    for record in &held {
        let keys: BTreeSet<&str> = record
            .as_object()
            .map(|fields| fields.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            keys, wanted_keys,
            "case the destination log group: expected exactly the delivery's record fields, got \
             {record}"
        );
        let request_id = record["x-edge-request-id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        by_request.insert(request_id, record);
    }
    assert_eq!(
        by_request.len(),
        rows.len(),
        "case the destination log group: expected one record per distinct request, got {held:?}"
    );

    for ((row, host), request_id) in rows.iter().zip(&dialled).zip(&request_ids) {
        let record = by_request.get(request_id).unwrap_or_else(|| {
            panic!(
                "case {:?}: no record joins the answer's X-Amz-Cf-Id {request_id:?}, got {held:?}",
                row.case
            )
        });
        for field in FIELDS {
            let got = record[*field].as_str().unwrap_or_default();
            if let Some(expected) = expected_value(row, host, request_id, field) {
                assert_eq!(
                    got, expected,
                    "case {:?}: expected {field:?} to be {expected:?}, got {got:?} in {record}",
                    row.case
                );
                continue;
            }
            let well_formed = match *field {
                "date" => is_date(got),
                "time" => is_time(got),
                _ => !got.is_empty(),
            };
            assert!(
                well_formed,
                "case {:?}: {field:?} is not written as that field is written, got {got:?} in \
                 {record}",
                row.case
            );
        }
    }

    // The records of two names of ONE distribution differ in that one field alone: the same
    // distribution served them, so a record that reported a constant of the distribution rather
    // than the request's own host could not tell them apart.
    let hosts_reported: BTreeSet<&str> = held
        .iter()
        .filter_map(|record| record["x-host-header"].as_str())
        .collect();
    let hosts_dialled: BTreeSet<&str> = dialled.iter().map(String::as_str).collect();
    assert_eq!(
        hosts_reported, hosts_dialled,
        "case the destination log group: expected the records to name every host dialled \
         {hosts_dialled:?}, got {hosts_reported:?}"
    );
}
