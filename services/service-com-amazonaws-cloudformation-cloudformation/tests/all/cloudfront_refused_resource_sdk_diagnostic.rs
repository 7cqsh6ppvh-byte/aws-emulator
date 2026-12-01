// SPDX-License-Identifier: CC0-1.0

//! What a stack reports when Amazon CloudFront REFUSES the call its resource provider made —
//! end to end over each service's own wire.
//!
//! **The rule under test.** A resource type whose provider is written against the
//! CloudFormation resource-provider plugin re-raises a refusal of the REQUEST as that plugin's
//! invalid-request exception, so the `ResourceStatusReason` the failing resource records quotes
//! `Invalid request provided: <the resource type the handler manages>: <the owning service's
//! own sentence and its SDK's diagnostic of the call>`, under `HandlerErrorCode:
//! InvalidRequest` — and the operation that failed is rolled back. The fixed text is
//! `Invalid request provided: `, the `: ` after the type, and the SDK's own
//! `(Service: …, Status Code: …, Request ID: …) (SDK Attempt Count: …)`; the variable parts are
//! the type the TEMPLATE declared, the sentence the refusing operation worded, and the per-run
//! request id and attempt count, which are read for their FORM and never compared literally.
//!
//! The rows differ along what the rule generalises over: which OPERATION of the stack refuses
//! (a create and an update), which CloudFront type the provider manages (a cache policy and an
//! origin request policy), and which refusal the service answers (a TTL order it will not take,
//! and a behaviour value outside the catalog its model declares).
//!
//! Everything goes through the one router `harness.rs` builds: CloudFormation over awsQuery,
//! Amazon CloudFront over the restXml wire it speaks.

use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class,
    settled_stack_status,
};
use crate::stack_lifecycle::{call, create_stack, member, router, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical id every row declares its CloudFront resource under.
const SUBJECT: &str = "Policy";

/// The fixed text the resource-provider plugin's invalid-request exception opens with.
const INVALID_REQUEST_PROVIDED: &str = "Invalid request provided: ";

/// The `HandlerErrorCode` a refused REQUEST is classified under.
const HANDLER_ERROR_INVALID_REQUEST: &str = "InvalidRequest";

/// The SDK's own name for Amazon CloudFront, which its diagnostic names the called service by.
const CLOUDFRONT_SDK_NAME: &str = "CloudFront";

/// The status a CloudFront refusal of the request answers (`InvalidArgument`, client,
/// `httpError` 400 — `smithy_query(query="operation",operation="UpdateCachePolicy")`).
const REFUSAL_STATUS: u16 = 400;

/// One refused deployment: what the stack declares, and whether the refusal happens on the
/// CREATE or on an UPDATE of the same stack.
struct RefusedRow {
    case: &'static str,
    stack: &'static str,
    /// The type whose provider the reason must name.
    resource_type: &'static str,
    /// The property that type publishes.
    property: &'static str,
    /// The configuration the stack is CREATED with: one the service takes for a row whose
    /// UPDATE is refused, and the refused one itself for a row whose create is.
    created: &'static str,
    /// The configuration an UPDATE submits, or `None` for a row refused on its create.
    updated: Option<&'static str>,
    /// The resource status the failure is recorded under.
    resource_status: &'static str,
    /// The stack status the rolled-back operation settles in.
    stack_status: &'static str,
}

const REFUSED_ROWS: &[RefusedRow] = &[
    RefusedRow {
        case: "an update that sets a default TTL above the maximum",
        stack: "cf-refused-update-ttl",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        created: r#"{"Name":"cf-refused-update-ttl","MinTTL":1,"DefaultTTL":100,"MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        updated: Some(
            r#"{"Name":"cf-refused-update-ttl","MinTTL":1,"DefaultTTL":2000,"MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        ),
        resource_status: "UPDATE_FAILED",
        stack_status: status::UPDATE_ROLLBACK_COMPLETE,
    },
    RefusedRow {
        case: "an update that sets a minimum TTL above the default",
        stack: "cf-refused-update-min-ttl",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        created: r#"{"Name":"cf-refused-update-min-ttl","MinTTL":1,"DefaultTTL":100,
            "MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        updated: Some(
            r#"{"Name":"cf-refused-update-min-ttl","MinTTL":500,"DefaultTTL":100,
            "MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        ),
        resource_status: "UPDATE_FAILED",
        stack_status: status::UPDATE_ROLLBACK_COMPLETE,
    },
    RefusedRow {
        case: "a create whose TTLs are in no order the service takes",
        stack: "cf-refused-create-ttl",
        resource_type: "AWS::CloudFront::CachePolicy",
        property: "CachePolicyConfig",
        created: r#"{"Name":"cf-refused-create-ttl","MinTTL":5000,"DefaultTTL":100,
            "MaxTTL":1000,
            "ParametersInCacheKeyAndForwardedToOrigin":{"EnableAcceptEncodingGzip":false,
            "HeadersConfig":{"HeaderBehavior":"none"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}}"#,
        updated: None,
        resource_status: "CREATE_FAILED",
        stack_status: status::ROLLBACK_COMPLETE,
    },
    RefusedRow {
        case: "a create whose origin request policy names a behaviour outside the catalog",
        stack: "cf-refused-create-behaviour",
        resource_type: "AWS::CloudFront::OriginRequestPolicy",
        property: "OriginRequestPolicyConfig",
        created: r#"{"Name":"cf-refused-create-behaviour",
            "HeadersConfig":{"HeaderBehavior":"everything"},
            "CookiesConfig":{"CookieBehavior":"none"},
            "QueryStringsConfig":{"QueryStringBehavior":"none"}}"#,
        updated: None,
        resource_status: "CREATE_FAILED",
        stack_status: status::ROLLBACK_COMPLETE,
    },
];

/// The template one row deploys, carrying `config` as the one property its type publishes.
fn template(row: &RefusedRow, config: &str) -> String {
    format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"{}","Properties":{{"{}":{config}}}}}}}}}"#,
        row.resource_type, row.property
    )
}

/// Deploy one row and hold the stack to the status its refusal settles it in: the create for a
/// row refused on its create, and the create plus the refused update for the rest.
async fn deploy(case: &str, router: &MultiServiceRouter, row: &RefusedRow) {
    let (code, body) = create_stack(router, row.stack, &template(row, row.created), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack answered {code} with {body}"
    );
    let settled = settled_stack_status(case, router, REGION, row.stack).await;
    let Some(updated) = row.updated else {
        assert_eq!(
            settled, row.stack_status,
            "case {case:?}: the refused create must roll the stack back, got {settled:?}"
        );
        return;
    };
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the stack must be created before the refused update, got {settled:?}"
    );
    let (code, body) = call(
        router,
        "UpdateStack",
        &[
            member("StackName", row.stack),
            member("TemplateBody", &template(row, updated)),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must be accepted, got {code} {body}"
    );
    let settled = settled_stack_status(case, router, REGION, row.stack).await;
    assert_eq!(
        settled, row.stack_status,
        "case {case:?}: the refused update must roll the stack back, got {settled:?}"
    );
}

/// Every refusal CloudFront answers a CloudFront resource provider is reported as that
/// plugin's invalid-request exception: the type the handler manages, the service's own
/// sentence, and the SDK's diagnostic of the call.
#[tokio::test]
async fn a_refused_cloudfront_call_is_reported_as_the_providers_invalid_request_exception() {
    let router = router();
    for row in REFUSED_ROWS {
        let case = row.case;
        deploy(case, &router, row).await;

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            SUBJECT,
            row.resource_status,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_eq!(
            class, HANDLER_ERROR_INVALID_REQUEST,
            "case {case:?}: a refused request must be classified as one, got {reason:?}"
        );
        let opens = format!("{INVALID_REQUEST_PROVIDED}{}: ", row.resource_type);
        let sentence = quoted.strip_prefix(&opens).unwrap_or_else(|| {
            panic!("case {case:?}: expected the reason to open with {opens:?}, got {quoted:?}")
        });
        assert!(
            !sentence.trim().is_empty(),
            "case {case:?}: expected the service's own sentence inside the exception, got \
             {quoted:?}"
        );
        // The service's own sentence, then the diagnostic of the call the SDK appends: the
        // service as its SDK names it, the status it answered, the id of the call and how many
        // attempts were made — each read for its FORM.
        assert_sdk_diagnostic_with_attempts(case, sentence, CLOUDFRONT_SDK_NAME, REFUSAL_STATUS);
    }
}
