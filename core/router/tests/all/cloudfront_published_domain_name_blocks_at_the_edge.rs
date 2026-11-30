// SPDX-License-Identifier: CC0-1.0

//! A `CLOUDFRONT`-scope WAFv2 web ACL decided at the address a distribution PUBLISHES, dialled
//! on a real socket over a PRIVATE Amazon S3 origin, across CloudFront, WAFv2 and S3 on one
//! engine.
//!
//! RULE: the address a service publishes for a resource's data plane is an address this emulator
//! itself answers on, dialled AS GIVEN by a client that resolves no name —
//! `Distribution$DomainName` is "the distribution's CloudFront domain name. For example:
//! `d111111abcdef8.cloudfront.net`", the one value a viewer composes `<scheme>://<it>/<object>`
//! from — and what answers there is that distribution's own edge: the web ACL its configuration
//! names decides every viewer request BEFORE the cache is read and before the origin request is
//! made, so a request a terminating action does not let through is answered by the edge itself
//! with HTTP 403 ("CloudFront responds to requests either with the requested content or with an
//! HTTP 403 status code (Forbidden)") carrying none of the origin object's bytes, a request it
//! allows is served the origin's own object, and each decision joins the population
//! `GetSampledRequests` draws its sample from for the deciding dimension's metric.
//!
//! Why this suite is cross-service, and why it dials: the published address is CloudFront's, the
//! rule tree and the sample are WAFv2's, and the object is Amazon S3's, so only here do the
//! three meet; and the enforcement has to hold on the SOCKET the published value names, which is
//! the one thing an in-process dispatch carrying a `Host` header says nothing about — a published
//! value a client cannot open a connection to leaves a protected distribution and an unprotected
//! one indistinguishable, both failing at the connect. `cloudfront_associated_web_acl_refuses_a_private_s3_origin_path`
//! states the enforcement over a dispatched request, and
//! `cloudfront_dialled_edge_address_over_a_private_s3_origin` states that the dialled address
//! serves a private origin with nothing in front of it; neither states that the refusal lands at
//! the dialled address, nor that WAF reports the request it refused there.
//!
//! The rows differ along what the rule generalises over: the request component the blocking rule
//! inspects (a single viewer header, the URI path, the query string — three `FieldToMatch`
//! members, each the `smithy_query(query="shape",shape="FieldToMatch")` member of that name) and
//! a web ACL carrying no rule at all whose `DefaultAction` refuses everything; each row is probed
//! with requests its web ACL matches and requests it does not, at the same published address. The
//! recorded case — a `ByteMatchStatement` matching the single header `x-sim-block` `EXACTLY` `1`
//! over a private origin's object — is one row.
//!
//! The managed `CachingDisabled` cache policy is on every default behaviour, so each served
//! answer is the origin's own rather than a copy held at the edge.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_origin_access_control, edge_listener_authority,
    emulator, is_published_edge_address, origin_domain, policy, put_bucket_policy, put_object,
    API_VERSION, CLOUDFRONT_HOST, CLOUDFRONT_PRINCIPAL,
};
// The WAFv2 wire, the statement builder, the rule builder, the dial and the status a `Block` is
// served under, reused rather than copied: a second reading of how a blob member travels in an
// awsJson body, or of what makes a published address dialable, would be a second thing to keep
// right.
use crate::elbv2_published_address_enforces_its_web_acl::{
    byte_match, exchange, rule, waf_ok, BLOCK_STATUS,
};

/// The scope a web ACL that fronts a distribution is created in: "for an Amazon CloudFront
/// distribution, use CLOUDFRONT" (`CreateWebACLRequest$Scope`).
const SCOPE_CLOUDFRONT: &str = "CLOUDFRONT";

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every viewer
/// request under it reaches the origin, so no answer below comes out of the edge cache.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The origin id each row's one origin carries, and the one its behaviour targets.
const ORIGIN_ID: &str = "origin-bucket";

/// The fragment CloudFront reports its own involvement by in `X-Cache`, on an answer it served
/// from an origin fetch and on one it produced itself.
const REPORTED_BY_CLOUDFRONT: &str = "from cloudfront";

/// The header the single-header row's rule inspects, and the value it matches `EXACTLY`.
const BLOCK_HEADER: &str = "x-sim-block";
const BLOCK_VALUE: &str = "1";

/// How far either way of the call instant the sample window reaches, and how many samples one
/// report may answer with. The window is far wider than the span between a dial and the read that
/// follows it, so nothing here depends on how fast the host runs; `GetSampledRequests` narrows it
/// to the horizon it retains samples for.
const WINDOW_SECONDS: i64 = 600;
const MAX_SAMPLES: i64 = 100;

/// The two objects every row's private bucket holds: the key and the bytes a viewer that is
/// allowed through is served, and that one refused at the edge must not carry.
const OBJECTS: &[(&str, &str)] = &[
    ("index.json", "{\"object\":\"the public document\"}"),
    ("private/secret.json", "{\"object\":\"the private document\"}"),
];

/// One viewer request a row dials the published address with.
struct Probe {
    label: &'static str,
    /// The request target, query string included — which is also the `Request.URI` a sample of it
    /// reports ("the path with the query string the client sent", `HTTPRequest$URI`).
    target: &'static str,
    /// The viewer headers the request carries beside its host.
    headers: &'static [(&'static str, &'static str)],
    /// The object bytes this request is served when the web ACL lets it through.
    served: &'static str,
    /// Whether the row's web ACL refuses it.
    refused: bool,
}

/// One row: the web ACL a distribution is created behind, the dimension `GetSampledRequests`
/// reports its refusals under, and the requests it then decides at the published address.
struct Row {
    case: &'static str,
    /// WAFv2's own name for the web ACL, which is its identity there and its own metric.
    web_acl: &'static str,
    /// `WebACL$DefaultAction`, the action for a request no rule matched.
    default_action: Value,
    /// `WebACL$Rules`, empty for a web ACL with no rules at all.
    rules: Value,
    /// `GetSampledRequests$RuleMetricName` for whatever refused: the blocking rule's own metric,
    /// or the web ACL's where its default action decided.
    blocking_metric: &'static str,
    probes: &'static [Probe],
}

/// A `VisibilityConfig` that KEEPS the sample: `SampledRequestsEnabled` is "indicates whether WAF
/// should store a sampling of the web requests that match the rules", which is the population
/// `GetSampledRequests` draws from, and `MetricName` is the dimension it is drawn per.
fn visibility(metric: &str) -> Value {
    json!({
        "SampledRequestsEnabled": true,
        "CloudWatchMetricsEnabled": true,
        "MetricName": metric,
    })
}

/// The requests the single-header row dials: the object with no such header, the same object
/// carrying the header the rule matches, and the header carrying another value.
const HEADER_PROBES: &[Probe] = &[
    Probe {
        label: "the object carrying no such header",
        target: "/index.json",
        headers: &[],
        served: OBJECTS[0].1,
        refused: false,
    },
    Probe {
        label: "the same object carrying the header the rule matches",
        target: "/index.json",
        headers: &[(BLOCK_HEADER, BLOCK_VALUE)],
        served: OBJECTS[0].1,
        refused: true,
    },
    Probe {
        label: "the header carrying another value",
        target: "/index.json",
        headers: &[(BLOCK_HEADER, "2")],
        served: OBJECTS[0].1,
        refused: false,
    },
];

/// The requests the URI-path row dials: a path its rule does not match, and the nested path it
/// does.
const URI_PATH_PROBES: &[Probe] = &[
    Probe {
        label: "a path the rule does not match",
        target: "/index.json",
        headers: &[],
        served: OBJECTS[0].1,
        refused: false,
    },
    Probe {
        label: "the nested path the rule matches",
        target: "/private/secret.json",
        headers: &[],
        served: OBJECTS[1].1,
        refused: true,
    },
];

/// The requests the query-string row dials: one object asked for under a query string its rule
/// does not match, and under the one it does.
const QUERY_STRING_PROBES: &[Probe] = &[
    Probe {
        label: "a query string the rule does not match",
        target: "/index.json?keep=1",
        headers: &[],
        served: OBJECTS[0].1,
        refused: false,
    },
    Probe {
        label: "the query string the rule matches",
        target: "/index.json?refuse=1",
        headers: &[],
        served: OBJECTS[0].1,
        refused: true,
    },
];

/// The requests the row whose default action blocks dials: both objects of the origin, neither of
/// which any rule decides.
const EVERY_OBJECT_PROBES: &[Probe] = &[
    Probe {
        label: "one object of the origin",
        target: "/index.json",
        headers: &[],
        served: OBJECTS[0].1,
        refused: true,
    },
    Probe {
        label: "the other object of the origin",
        target: "/private/secret.json",
        headers: &[],
        served: OBJECTS[1].1,
        refused: true,
    },
];

/// The table: one row per request component a blocking rule inspects, plus one web ACL that
/// refuses everything by its default action.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a Block rule on a single viewer header",
            web_acl: "dialled-edge-block-header",
            default_action: json!({ "Allow": {} }),
            rules: json!([rule(
                "dialled-edge-block-header-rule",
                byte_match(
                    json!({ "SingleHeader": { "Name": BLOCK_HEADER } }),
                    BLOCK_VALUE,
                    "EXACTLY",
                ),
                json!({ "Block": {} }),
            )]),
            blocking_metric: "dialled-edge-block-header-rule",
            probes: HEADER_PROBES,
        },
        Row {
            case: "a Block rule on the URI path",
            web_acl: "dialled-edge-block-uri-path",
            default_action: json!({ "Allow": {} }),
            rules: json!([rule(
                "dialled-edge-block-uri-path-rule",
                byte_match(json!({ "UriPath": {} }), "private", "CONTAINS"),
                json!({ "Block": {} }),
            )]),
            blocking_metric: "dialled-edge-block-uri-path-rule",
            probes: URI_PATH_PROBES,
        },
        Row {
            case: "a Block rule on the query string",
            web_acl: "dialled-edge-block-query-string",
            default_action: json!({ "Allow": {} }),
            rules: json!([rule(
                "dialled-edge-block-query-string-rule",
                byte_match(json!({ "QueryString": {} }), "refuse=1", "CONTAINS"),
                json!({ "Block": {} }),
            )]),
            blocking_metric: "dialled-edge-block-query-string-rule",
            probes: QUERY_STRING_PROBES,
        },
        Row {
            case: "no rules at all and a DefaultAction that blocks",
            web_acl: "dialled-edge-block-everything",
            default_action: json!({ "Block": {} }),
            rules: json!([]),
            blocking_metric: "dialled-edge-block-everything",
            probes: EVERY_OBJECT_PROBES,
        },
    ]
}

/// The plane every control-plane call of this suite goes through: CloudFront, Amazon S3 and WAFv2
/// on one engine, with request authentication off — so each call carries a credential scope
/// (which is what routes it and names the Region) without a computed signature. The VIEWER
/// requests cross a socket instead, carrying no credential at all.
fn setup_plane(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = emulator(engine, false);
    router.register_service(
        ::service_com_amazonaws_wafv2_awswaf_20190729::EmulatedService::new(Arc::clone(engine)),
    );
    router
}

/// Seconds since the Unix epoch, now: the instant a sample window is stated around.
fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
}

/// `wafv2:CreateWebACL` in the `CLOUDFRONT` scope, answering the ARN a distribution names its web
/// ACL by — the identifier WAFv2 minted, never one built here.
async fn create_web_acl(router: &MultiServiceRouter, row: &Row) -> String {
    let created = waf_ok(
        router,
        "CreateWebACL",
        json!({
            "Name": row.web_acl,
            "Scope": SCOPE_CLOUDFRONT,
            "DefaultAction": row.default_action,
            "Rules": row.rules,
            "VisibilityConfig": visibility(row.web_acl),
        }),
    )
    .await;
    created["Summary"]["ARN"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: CreateWebACL must answer Summary.ARN, got {created}",
                row.case
            )
        })
        .to_string()
}

/// `cloudfront:CreateDistribution` over the private S3 origin `bucket`, with the origin access
/// control `control` on its origin and `web_acl_arn` as its `WebACLId` — answering the
/// distribution's `(id, DomainName, ARN)`.
///
/// `DistributionConfig$WebACLId` is "a unique identifier that specifies the WAF web ACL, if any,
/// to associate with this distribution. To specify a web ACL created using the latest version of
/// WAF, use the ACL ARN", so the web ACL is in front of this distribution from the create on.
async fn create_distribution_behind(
    router: &MultiServiceRouter,
    case: &str,
    caller_reference: &str,
    bucket: &str,
    control: &str,
    web_acl_arn: &str,
) -> (String, String, String) {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>{ORIGIN_ID}</Id><DomainName>{}</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         <OriginAccessControlId>{control}</OriginAccessControlId>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>{ORIGIN_ID}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a web acl at the published edge address</Comment>\
         <Enabled>true</Enabled>\
         <WebACLId>{web_acl_arn}</WebACLId>\
         </DistributionConfig>",
        origin_domain(bucket)
    );
    let created = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        &[("content-type", "application/xml")],
        Bytes::from(body),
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
    assert_eq!(
        created.element("WebACLId"),
        web_acl_arn,
        "case {case:?}: the created distribution must report the web ACL in front of it, got {:?}",
        created.text()
    );
    (id, domain, arn)
}

/// `cloudfront:GetDistribution`, as `(the DomainName it reports, the WebACLId it reports)`.
async fn read_distribution(router: &MultiServiceRouter, case: &str, id: &str) -> (String, String) {
    let read = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetDistribution must succeed, got {} with {:?}",
        read.status,
        read.text()
    );
    (read.element("DomainName"), read.element("WebACLId"))
}

/// The sample `GetSampledRequests` draws for the `metric` dimension of `web_acl_arn`, over a
/// window around the call instant.
async fn sampled(router: &MultiServiceRouter, web_acl_arn: &str, metric: &str) -> Value {
    let now = now_seconds();
    waf_ok(
        router,
        "GetSampledRequests",
        json!({
            "WebAclArn": web_acl_arn,
            "RuleMetricName": metric,
            "Scope": SCOPE_CLOUDFRONT,
            "MaxItems": MAX_SAMPLES,
            "TimeWindow": {
                "StartTime": now - WINDOW_SECONDS,
                "EndTime": now + WINDOW_SECONDS,
            },
        }),
    )
    .await
}

/// Assert WAF reports the request the edge refused: the deciding dimension's population is not
/// empty, and it holds this request under the action that refused it, with the viewer headers
/// that triggered it.
async fn assert_sampled_as_blocked(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    web_acl_arn: &str,
    probe: &Probe,
) {
    let report = sampled(router, web_acl_arn, row.blocking_metric).await;
    let population = report["PopulationSize"].as_i64().unwrap_or_default();
    assert!(
        population > 0,
        "case {case:?} ({}): expected the refused request in the population of {:?}, got \
         PopulationSize {population} in {report}",
        probe.label,
        row.blocking_metric
    );
    let samples = report["SampledRequests"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let sample = samples
        .iter()
        .find(|sample| sample["Request"]["URI"].as_str() == Some(probe.target))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?} ({}): expected a sample whose Request.URI is {:?}, got {report}",
                probe.label, probe.target
            )
        });
    assert_eq!(
        sample["Action"].as_str(),
        Some("BLOCK"),
        "case {case:?} ({}): expected the sample to report the action that refused the request, \
         got {sample}",
        probe.label
    );
    let carried = sample["Request"]["Headers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for (name, value) in probe.headers {
        let present = carried.iter().any(|header| {
            header["Name"]
                .as_str()
                .is_some_and(|carried| carried.eq_ignore_ascii_case(name))
                && header["Value"].as_str() == Some(*value)
        });
        assert!(
            present,
            "case {case:?} ({}): expected the sample to carry the header {name}={value} the rule \
             matched, got {sample}",
            probe.label
        );
    }
}

/// RULE: a viewer that DIALS the address a distribution published — and nothing else — is served
/// the private origin's object for a request the `CLOUDFRONT`-scope web ACL in front of that
/// distribution allows, is refused 403 by the edge itself, with none of the object's bytes, for
/// one it does not, and each decision is reported by `GetSampledRequests` under the dimension
/// that made it.
#[tokio::test]
async fn the_published_domain_name_answers_its_web_acls_decision_over_a_private_s3_origin() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let setup = setup_plane(&engine);

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let web_acl_arn = create_web_acl(&setup, &row).await;

        // A bucket of this row's own, so one row's grant cannot admit another row's read.
        let bucket = format!("dialled-waf-edge-{index}");
        create_bucket(&setup, case, &bucket).await;
        for (key, body) in OBJECTS {
            put_object(&setup, case, &bucket, key, body, &[]).await;
        }
        let control = create_origin_access_control(
            &setup,
            case,
            &format!("dialled-waf-edge-oac-{index}"),
            "always",
        )
        .await;
        let (id, domain, arn) = create_distribution_behind(
            &setup,
            case,
            &format!("dialled-waf-edge-reference-{index}"),
            &bucket,
            &control,
            &web_acl_arn,
        )
        .await;

        // What the issue is about: the value a client is handed has to be an address this
        // emulator answers on, and the one it opened for THIS distribution.
        assert!(
            is_published_edge_address(&domain),
            "case {case:?}: expected an address this emulator answers on (host:port, with no \
             scheme and no URI path) as the published DomainName, got {domain:?}"
        );
        let opened = edge_listener_authority(&engine, &id).unwrap_or_else(|| {
            panic!("case {case:?}: this emulator opened no address for the distribution {id}")
        });
        assert_eq!(
            domain, opened,
            "case {case:?}: expected the published DomainName to be the address this emulator \
             opened for the distribution ({opened:?}), got {domain:?}"
        );

        // The grant is scoped to the distribution's own ARN, so it can only be written once that
        // distribution exists — the order a client has to follow.
        put_bucket_policy(
            &setup,
            case,
            &bucket,
            &policy(
                CLOUDFRONT_PRINCIPAL,
                "s3:GetObject",
                &format!("arn:aws:s3:::{bucket}/*"),
                Some(&format!(
                    "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
                )),
            ),
        )
        .await;
        awaited_deployment(&setup, case, &id).await;

        // The address belongs to the RECORD, not to the create's answer, and so does the web ACL
        // in front of it: a client that reads the distribution later dials the same value.
        let (read_domain, named) = read_distribution(&setup, case, &id).await;
        assert_eq!(
            read_domain, domain,
            "case {case:?}: expected GetDistribution to report the published {domain:?}, got \
             {read_domain:?}"
        );
        assert_eq!(
            named, web_acl_arn,
            "case {case:?}: expected the distribution to name the web ACL in front of it, got \
             {named:?}"
        );

        for probe in row.probes {
            let answer = exchange(case, &domain, "GET", probe.target, probe.headers).await;
            // Whatever the answer is, it came from the edge: CloudFront reports its own
            // involvement, which is what says the dialled address is this distribution's data
            // plane and not some other listener that accepted the connection.
            assert!(
                answer
                    .raw
                    .to_ascii_lowercase()
                    .contains(REPORTED_BY_CLOUDFRONT),
                "case {case:?} ({}): expected CloudFront's own report on the answer from \
                 {domain}, got {:?}",
                probe.label,
                answer.raw
            );
            if probe.refused {
                assert_eq!(
                    answer.status, BLOCK_STATUS,
                    "case {case:?} ({}): expected the edge to refuse the request at the \
                     published {domain} with {BLOCK_STATUS}, got {} with {:?}",
                    probe.label, answer.status, answer.raw
                );
                for (key, body) in OBJECTS {
                    assert!(
                        !answer.raw.contains(body),
                        "case {case:?} ({}): a refusal the edge produced carries none of \
                         {key:?}'s bytes, got {:?}",
                        probe.label,
                        answer.raw
                    );
                }
                assert_sampled_as_blocked(&setup, case, &row, &web_acl_arn, probe).await;
            } else {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} ({}): expected the origin's object at the published {domain}, \
                     got {} with {:?}",
                    probe.label, answer.status, answer.raw
                );
                assert!(
                    answer.raw.contains(probe.served),
                    "case {case:?} ({}): expected the origin's own bytes {:?} at the published \
                     {domain}, got {:?}",
                    probe.label,
                    probe.served,
                    answer.raw
                );
            }
        }
    }
}
