// SPDX-License-Identifier: CC0-1.0

//! The drift an out-of-band change leaves on a stack's Amazon CloudFront resources, end to end
//! over each service's own wire.
//!
//! **The rule under test.** A stack resource whose owning service serves a read of the
//! configuration the template declared is COMPARED against that read on every drift detection:
//! a resource that service reports as declared is `IN_SYNC`, and one it reports differently is
//! `MODIFIED`, carrying one `PropertyDifference` per declared leaf the two sides disagree
//! about — that leaf's fully-qualified path, the template's value, the service's value and
//! `NOT_EQUAL` — which makes the stack `DRIFTED` with that resource counted in
//! `DriftedStackResourceCount`. Putting the resource back the way the template declares it
//! makes the next detection report it `IN_SYNC` again, so drift is read off the owning service
//! on every check rather than latched.
//!
//! The rows differ along what the rule generalises over rather than repeating one recorded
//! case: WHICH CloudFront type is changed outside the stack (a cache policy, an origin request
//! policy, an origin access control and a legacy origin access identity — each declared as the
//! one configuration structure its own `Get…Config` read answers), WHICH member of that
//! configuration is changed and at what DEPTH of the declaration (a number, a comment, a
//! description and a behaviour three levels down), which URI that type's update is bound to
//! (the resource itself, or its configuration), and a stack nothing was changed on at all —
//! whose declaration carries the name LISTS a template writes as plain lists and CloudFront
//! wraps in its own containers, so a policy nobody touched is not reported as drifted by the
//! two spellings of one list.
//!
//! Everything goes through the one router `harness.rs` builds: CloudFormation over awsQuery,
//! Amazon CloudFront over the restXml wire it speaks.

use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_network_stack_drift::{drift_report, record_of, settled_detection};
use crate::harness::{
    physical_resource_id, settled_stack_status, CLOUDFRONT_API_VERSION, CLOUDFRONT_HOST,
};
use crate::stack_lifecycle::{call, create_stack, member, router, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::{
    drift::difference_type, drift_detection_status, resource_drift_status, status,
    DRIFT_STATUS_DRIFTED, DRIFT_STATUS_IN_SYNC,
};

/// The logical id every row's CloudFront resource is declared under.
const SUBJECT: &str = "Subject";

/// One deployment, and the change made to its CloudFront resource outside the stack.
struct DriftRow {
    case: &'static str,
    stack: &'static str,
    /// The resource type the row declares.
    resource_type: &'static str,
    /// The one property that type publishes, which is also the element its configuration read
    /// answers.
    property: &'static str,
    /// The declared configuration, as the template writes it.
    declared: &'static str,
    /// The configuration document the out-of-band call submits instead, or `None` for a stack
    /// nothing was changed on.
    changed: Option<&'static str>,
    /// The collection this type's resources live under, from the HTTP bindings CloudFront's
    /// model declares for them.
    collection: &'static str,
    /// Whether that type's UPDATE is bound to the resource's CONFIGURATION rather than to the
    /// resource itself (`UpdateCloudFrontOriginAccessIdentity` is
    /// `PUT /2020-05-31/origin-access-identity/cloudfront/{Id}/config`, while
    /// `UpdateCachePolicy` is `PUT /2020-05-31/cache-policy/{Id}`).
    update_on_config_path: bool,
    /// The leaf the comparison must report: its path, the template's value and the live one.
    difference: Option<(&'static str, &'static str, &'static str)>,
}

/// The declarations the rule is asserted over.
const DRIFT_ROWS: &[DriftRow] = &[
    DriftRow {
        case: "a cache policy's minimum TTL raised outside the stack",
        stack: "cf-drift-cache-policy",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        declared: r#"{"Name":"cf-drift-min-ttl","MinTTL":1,"DefaultTTL":100,"MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        changed: Some(
            "<CachePolicyConfig><Name>cf-drift-min-ttl</Name>\
             <DefaultTTL>100</DefaultTTL><MaxTTL>1000</MaxTTL><MinTTL>5</MinTTL>\
             <ParametersInCacheKeyAndForwardedToOrigin>\
             <EnableAcceptEncodingGzip>false</EnableAcceptEncodingGzip>\
             <HeadersConfig><HeaderBehavior>none</HeaderBehavior></HeadersConfig>\
             <CookiesConfig><CookieBehavior>none</CookieBehavior></CookiesConfig>\
             <QueryStringsConfig><QueryStringBehavior>none</QueryStringBehavior>\
             </QueryStringsConfig></ParametersInCacheKeyAndForwardedToOrigin>\
             </CachePolicyConfig>",
        ),
        collection: "cache-policy",
        update_on_config_path: false,
        difference: Some(("/CachePolicyConfig/MinTTL", "1", "5")),
    },
    DriftRow {
        case: "a cache policy's forwarded-cookie behaviour changed outside the stack",
        stack: "cf-drift-cache-behaviour",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        declared: r#"{"Name":"cf-drift-behaviour","MinTTL":2,"DefaultTTL":200,"MaxTTL":2000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        changed: Some(
            "<CachePolicyConfig><Name>cf-drift-behaviour</Name>\
             <DefaultTTL>200</DefaultTTL><MaxTTL>2000</MaxTTL><MinTTL>2</MinTTL>\
             <ParametersInCacheKeyAndForwardedToOrigin>\
             <EnableAcceptEncodingGzip>false</EnableAcceptEncodingGzip>\
             <HeadersConfig><HeaderBehavior>none</HeaderBehavior></HeadersConfig>\
             <CookiesConfig><CookieBehavior>all</CookieBehavior></CookiesConfig>\
             <QueryStringsConfig><QueryStringBehavior>none</QueryStringBehavior>\
             </QueryStringsConfig></ParametersInCacheKeyAndForwardedToOrigin>\
             </CachePolicyConfig>",
        ),
        collection: "cache-policy",
        update_on_config_path: false,
        difference: Some((
            "/CachePolicyConfig/ParametersInCacheKeyAndForwardedToOrigin/CookiesConfig/\
             CookieBehavior",
            "none",
            "all",
        )),
    },
    DriftRow {
        case: "an origin request policy's comment changed outside the stack",
        stack: "cf-drift-origin-request",
        resource_type: "AWS::CloudFront::OriginRequestPolicy",
        property: "OriginRequestPolicyConfig",
        declared: r#"{"Name":"cf-drift-origin-request","Comment":"as declared",
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}"#,
        changed: Some(
            "<OriginRequestPolicyConfig><Comment>edited out of band</Comment>\
             <Name>cf-drift-origin-request</Name>\
             <HeadersConfig><HeaderBehavior>none</HeaderBehavior></HeadersConfig>\
             <CookiesConfig><CookieBehavior>none</CookieBehavior></CookiesConfig>\
             <QueryStringsConfig><QueryStringBehavior>none</QueryStringBehavior>\
             </QueryStringsConfig></OriginRequestPolicyConfig>",
        ),
        collection: "origin-request-policy",
        update_on_config_path: false,
        difference: Some((
            "/OriginRequestPolicyConfig/Comment",
            "as declared",
            "edited out of band",
        )),
    },
    DriftRow {
        case: "an origin access control's description changed outside the stack",
        stack: "cf-drift-origin-access-control",
        resource_type: "AWS::CloudFront::OriginAccessControl",
        property: "OriginAccessControlConfig",
        declared: r#"{"Name":"cf-drift-oac","Description":"as declared",
            "OriginAccessControlOriginType":"s3","SigningBehavior":"always",
            "SigningProtocol":"sigv4"}"#,
        changed: Some(
            "<OriginAccessControlConfig><Name>cf-drift-oac</Name>\
             <Description>edited out of band</Description>\
             <SigningProtocol>sigv4</SigningProtocol><SigningBehavior>always</SigningBehavior>\
             <OriginAccessControlOriginType>s3</OriginAccessControlOriginType>\
             </OriginAccessControlConfig>",
        ),
        collection: "origin-access-control",
        update_on_config_path: true,
        difference: Some((
            "/OriginAccessControlConfig/Description",
            "as declared",
            "edited out of band",
        )),
    },
    DriftRow {
        case: "an origin access identity's comment changed outside the stack, on the \
               configuration path",
        stack: "cf-drift-origin-access-identity",
        resource_type: "AWS::CloudFront::CloudFrontOriginAccessIdentity",
        property: "CloudFrontOriginAccessIdentityConfig",
        declared: r#"{"CallerReference":"cf-drift-oai","Comment":"as declared"}"#,
        changed: Some(
            "<CloudFrontOriginAccessIdentityConfig>\
             <CallerReference>cf-drift-oai</CallerReference>\
             <Comment>edited out of band</Comment>\
             </CloudFrontOriginAccessIdentityConfig>",
        ),
        collection: "origin-access-identity/cloudfront",
        update_on_config_path: true,
        difference: Some((
            "/CloudFrontOriginAccessIdentityConfig/Comment",
            "as declared",
            "edited out of band",
        )),
    },
    DriftRow {
        case: "a cache policy declaring cache-key name lists that nothing was changed on",
        stack: "cf-drift-untouched",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        declared: r#"{"Name":"cf-drift-untouched","MinTTL":3,"DefaultTTL":300,"MaxTTL":3000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":true,
            "HeadersConfig":{"HeaderBehavior":"whitelist","Headers":["x-one","x-two"]},
            "CookiesConfig":{"CookieBehavior":"whitelist","Cookies":["session"]},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        changed: None,
        collection: "cache-policy",
        update_on_config_path: false,
        difference: None,
    },
];

/// The template one row deploys: its CloudFront resource and nothing else, so the stack's drift
/// is that resource's.
fn template(row: &DriftRow) -> String {
    format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"{}","Properties":{{"{}":{}}}}}}}}}"#,
        row.resource_type, row.property, row.declared
    )
}

/// The `Authorization` a CloudFront request of this suite carries: a credential scope naming
/// that service's signing name, which is what routes the call to it.
fn cloudfront_authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/cloudfront/aws4_request, \
         SignedHeaders=host, Signature=0123456789abcdef"
    )
}

/// One CloudFront request, answered with the status, the `ETag` it reported and the body.
///
/// The harness's own CloudFront call sends no body, no `If-Match` and reports no header, and
/// every mutation of a CloudFront resource takes the first two while every read reports the
/// third — so this suite sends and reads them here.
async fn cloudfront_call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&str>,
    if_match: Option<&str>,
) -> (u16, String, String) {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{CLOUDFRONT_HOST}{path}"))
        .header("host", CLOUDFRONT_HOST)
        .header("authorization", cloudfront_authorization());
    if body.is_some() {
        request = request.header("content-type", "application/xml");
    }
    if let Some(version) = if_match {
        request = request.header("if-match", version);
    }
    let request = request
        .body(bytes::Bytes::from(body.unwrap_or_default().to_string()))
        .expect("a well-formed CloudFront request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let etag = response
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, etag, body)
}

/// The configuration CloudFront holds for one resource, and the version it reports it under —
/// the two halves every mutation of it needs.
async fn held_configuration(
    case: &str,
    router: &MultiServiceRouter,
    row: &DriftRow,
    id: &str,
) -> (String, String) {
    let (code, etag, body) = cloudfront_call(
        router,
        "GET",
        &format!(
            "/{CLOUDFRONT_API_VERSION}/{}/{id}/config",
            row.collection
        ),
        None,
        None,
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the configuration read of {id} must answer 200, got {code} {body}"
    );
    assert!(
        !etag.is_empty(),
        "case {case:?}: the configuration read of {id} must report a version, got {body}"
    );
    (etag, body)
}

/// Submit `document` as the resource's configuration, the way a client makes a change outside
/// the stack: that type's own update, conditional on the version the read reported.
async fn write_configuration(
    case: &str,
    router: &MultiServiceRouter,
    row: &DriftRow,
    id: &str,
    document: &str,
    version: &str,
) {
    let suffix = if row.update_on_config_path {
        "/config"
    } else {
        ""
    };
    let (code, _, body) = cloudfront_call(
        router,
        "PUT",
        &format!(
            "/{CLOUDFRONT_API_VERSION}/{}/{id}{suffix}",
            row.collection
        ),
        Some(document),
        Some(version),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the out-of-band update of {id} must be applied, got {code} {body}"
    );
}

/// Deploy one row's template and hold it to a completed create.
async fn deploy(case: &str, router: &MultiServiceRouter, stack: &str, template: &str) {
    let (code, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack answered {code} with {body}"
    );
    let settled = settled_stack_status(case, router, REGION, stack).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {settled:?}"
    );
}

/// What one settled detection said, as the three members a client reads it by.
async fn detected(case: &str, router: &MultiServiceRouter, stack: &str) -> (String, String, String) {
    settled_detection(case, router, stack).await
}

/// An out-of-band change to a stack's CloudFront resource is reported as that resource's drift,
/// with exactly the one leaf it changed; a stack nothing was changed on stays `IN_SYNC`.
#[tokio::test]
async fn an_out_of_band_cloudfront_change_is_reported_as_that_resources_drift() {
    let router = router();
    for row in DRIFT_ROWS {
        let case = row.case;
        deploy(case, &router, row.stack, &template(row)).await;
        let id = physical_resource_id(&router, case, row.stack, SUBJECT).await;

        // The baseline: nothing has been changed yet, so the resource is as declared — which
        // is what says the two spellings of a declared list are not read as a difference.
        let (detection, drift, drifted) = detected(case, &router, row.stack).await;
        assert_eq!(
            (detection.as_str(), drift.as_str(), drifted.as_str()),
            (
                drift_detection_status::DETECTION_COMPLETE,
                DRIFT_STATUS_IN_SYNC,
                "0"
            ),
            "case {case:?}: a fresh stack must be in sync, got {detection:?} {drift:?} \
             {drifted:?}"
        );
        let report = drift_report(case, &router, row.stack).await;
        let record = record_of(case, &report, SUBJECT);
        assert_eq!(
            record.status,
            resource_drift_status::IN_SYNC,
            "case {case:?}: the freshly deployed resource must be compared and in sync, got \
             {:?} with {:?}",
            record.status,
            record.differences
        );

        // The configuration CloudFront holds as the template declared it, which is what the
        // restoring write below submits back.
        let (version, as_declared) = held_configuration(case, &router, row, &id).await;

        let Some(document) = row.changed else {
            continue;
        };

        // The change, made the way a client makes one outside the stack.
        write_configuration(case, &router, row, &id, document, &version).await;

        let (detection, drift, drifted) = detected(case, &router, row.stack).await;
        assert_eq!(
            (detection.as_str(), drift.as_str(), drifted.as_str()),
            (
                drift_detection_status::DETECTION_COMPLETE,
                DRIFT_STATUS_DRIFTED,
                "1"
            ),
            "case {case:?}: the stack must be drifted after the change, got {detection:?} \
             {drift:?} {drifted:?}"
        );

        let report = drift_report(case, &router, row.stack).await;
        let record = record_of(case, &report, SUBJECT);
        assert_eq!(
            record.status,
            resource_drift_status::MODIFIED,
            "case {case:?}: the changed resource must be modified, got {:?}",
            record.status
        );
        assert_eq!(
            record.physical_resource_id, id,
            "case {case:?}: the record must name the resource the stack published, got {:?}",
            record.physical_resource_id
        );
        let (path, expected, actual) = row
            .difference
            .expect("a row that changes something names the leaf it changed");
        let differences: Vec<(&str, &str, &str, &str)> = record
            .differences
            .iter()
            .map(|(path, expected, actual, kind)| {
                (
                    path.as_str(),
                    expected.as_str(),
                    actual.as_str(),
                    kind.as_str(),
                )
            })
            .collect();
        assert_eq!(
            differences,
            vec![(path, expected, actual, difference_type::NOT_EQUAL)],
            "case {case:?}: expected exactly the leaf that changed, got {differences:?}"
        );

        // Drift is read off the owning service on every check rather than latched: putting the
        // configuration back the way the template declares it makes the next detection report
        // the stack in sync again.
        let (version, _) = held_configuration(case, &router, row, &id).await;
        write_configuration(case, &router, row, &id, &as_declared, &version).await;
        let (detection, drift, drifted) = detected(case, &router, row.stack).await;
        assert_eq!(
            (detection.as_str(), drift.as_str(), drifted.as_str()),
            (
                drift_detection_status::DETECTION_COMPLETE,
                DRIFT_STATUS_IN_SYNC,
                "0"
            ),
            "case {case:?}: the restored stack must be in sync again, got {detection:?} \
             {drift:?} {drifted:?}"
        );
    }
}

/// A CloudFront resource the OWNING service no longer holds is reported as `DELETED` rather
/// than as in sync: the read answers that service's own not-found code, which is what says the
/// resource is gone.
#[tokio::test]
async fn a_cloudfront_resource_deleted_outside_the_stack_is_reported_deleted() {
    let router = router();
    let row = &DRIFT_ROWS[0];
    let case = "a cache policy deleted outside the stack";
    let stack = "cf-drift-deleted";
    deploy(case, &router, stack, &template(row)).await;
    let id = physical_resource_id(&router, case, stack, SUBJECT).await;

    let (version, _) = held_configuration(case, &router, row, &id).await;
    let (code, _, body) = cloudfront_call(
        &router,
        "DELETE",
        &format!("/{CLOUDFRONT_API_VERSION}/{}/{id}", row.collection),
        None,
        Some(&version),
    )
    .await;
    assert_eq!(
        code, 204,
        "case {case:?}: the out-of-band delete must be accepted, got {code} {body}"
    );

    let (detection, drift, drifted) = detected(case, &router, stack).await;
    assert_eq!(
        (detection.as_str(), drift.as_str(), drifted.as_str()),
        (
            drift_detection_status::DETECTION_COMPLETE,
            DRIFT_STATUS_DRIFTED,
            "1"
        ),
        "case {case:?}: a stack whose resource is gone must be drifted, got {detection:?} \
         {drift:?} {drifted:?}"
    );
    let report = drift_report(case, &router, stack).await;
    let record = record_of(case, &report, SUBJECT);
    assert_eq!(
        record.status,
        resource_drift_status::DELETED,
        "case {case:?}: the resource the service no longer holds must be reported deleted, \
         got {:?}",
        record.status
    );
    // The stack itself still reports the detection it ran, so nothing of the stack's own
    // record was changed by reading its resources.
    let (code, body) = call(&router, "DescribeStacks", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStacks must still answer for the stack, got {code} {body}"
    );
}
