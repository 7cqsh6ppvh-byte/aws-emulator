// SPDX-License-Identifier: CC0-1.0

//! What a stack reports when Amazon CloudFront refuses the create of a KEY or IDENTITY resource
//! one of its templates declares — end to end over each service's own wire.
//!
//! **The rule under test.** A CloudFront resource provider is written against the
//! CloudFormation resource-provider plugin, so it re-raises a refusal of the REQUEST as that
//! plugin's invalid-request exception and leaves a refusal of any OTHER class as the owning
//! service worded it. The `ResourceStatusReason` the failed resource records therefore reads
//! `Resource handler returned message: "Invalid request provided: <the resource type the
//! template declared>: <the owning service's own sentence> <its SDK's diagnostic of the call>"
//! (RequestToken: <token>, HandlerErrorCode: InvalidRequest)`, while a refusal of another class
//! carries that service's sentence and diagnostic with NO such prefix, under the class the
//! error code it answered falls in.
//!
//! The fixed text is `Invalid request provided: `, the `: ` after the type and the SDK's own
//! `(Service: …, Status Code: …, Request ID: …) (SDK Attempt Count: …)`; the variable parts are
//! the type the TEMPLATE declared, the sentence the refusing CloudFront operation worded, and
//! the per-run request id, token and attempt count — read for their FORM and never compared
//! literally.
//!
//! The rows differ along what the rule generalises over: which CloudFront type the provider
//! manages (a public key, a key group and an origin access identity), which member of the
//! declared configuration the service refuses (`EncodedKey`, `Items`, `Comment`), the FORM of
//! the material refused (text that is no PEM at all, a PEM envelope around what is no key, and
//! an empty value), and — in the second case — the CLASS the refusal falls in, where a conflict
//! CloudFront answers is reported in that service's own words rather than through the plugin's
//! exception.
//!
//! The positive control is the identity that second case conflicts WITH: a declaration
//! CloudFront takes reaches `CREATE_COMPLETE` and is readable back from CloudFront itself under
//! the id the stack published, so these rows are refusals of what is otherwise served rather
//! than a deployment that fails for everything.
//!
//! Everything goes through the one router `harness.rs` builds: CloudFormation over awsQuery,
//! Amazon CloudFront over the restXml wire it speaks.

use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, cloudfront, failed_resource_reason, physical_resource_id,
    quoted_and_class, settled_stack_status,
};
use crate::stack_lifecycle::{create_stack, router, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::MAX_ORIGIN_ACCESS_IDENTITY_COMMENT;

/// The logical id every case declares its CloudFront resource under.
const SUBJECT: &str = "Subject";

/// The fixed text the resource-provider plugin's invalid-request exception opens with.
const INVALID_REQUEST_PROVIDED: &str = "Invalid request provided: ";

/// The `HandlerErrorCode` a refused REQUEST is classified under.
const HANDLER_ERROR_INVALID_REQUEST: &str = "InvalidRequest";

/// The `HandlerErrorCode` a NAME or reference another resource of the account already holds is
/// classified under — the class of CloudFront's `CloudFrontOriginAccessIdentityAlreadyExists`.
const HANDLER_ERROR_ALREADY_EXISTS: &str = "AlreadyExists";

/// The SDK's own name for Amazon CloudFront, which its diagnostic names the called service by.
const CLOUDFRONT_SDK_NAME: &str = "CloudFront";

/// The status CloudFront answers a refusal of the request with (`InvalidArgument`, client,
/// `httpError` 400 — `smithy_query(query="operation",operation="CreatePublicKey")`).
const REFUSED_REQUEST_STATUS: u16 = 400;

/// The status CloudFront answers a conflict with (`CloudFrontOriginAccessIdentityAlreadyExists`,
/// client, `httpError` 409 —
/// `smithy_query(query="operation",operation="CreateCloudFrontOriginAccessIdentity")`).
const CONFLICT_STATUS: u16 = 409;

/// The sentence CloudFront refuses `PublicKeyConfig$EncodedKey` material it cannot take with,
/// spelled out here rather than read off that crate's constant so the WORDING is what these rows
/// are held to. Fixed service text: it states the condition of the member and carries nothing of
/// the request.
const INVALID_ENCODED_KEY: &str = "Your request contains empty/invalid/out of limits RSA Encoded Key";

/// The API version every CloudFront operation of this service is bound under.
const API_VERSION: &str = "2020-05-31";

/// One refused declaration: the type it declares, the configuration it declares it with and the
/// sentence CloudFront is expected to refuse it with, where that sentence is fixed service text.
struct RefusedRow {
    case: &'static str,
    stack: &'static str,
    /// The type whose provider the reason must name.
    resource_type: &'static str,
    /// The one property that type publishes, which is the create's own payload.
    property: &'static str,
    /// The configuration the template declares under it.
    config: String,
    /// CloudFront's own sentence, for a row whose refusal is worded in fixed service text, or
    /// `None` where only the SHAPE of the reason is under test.
    sentence: Option<&'static str>,
}

/// Every refused declaration, built here because one row's configuration is as long as the
/// bound it is past.
fn refused_rows() -> Vec<RefusedRow> {
    vec![
        RefusedRow {
            case: "a public key whose material is no PEM document at all",
            stack: "cf-key-refused-not-a-pem",
            resource_type: "AWS::CloudFront::PublicKey",
            property: "PublicKeyConfig",
            config: r#"{"Name":"cf-key-refused-not-a-pem",
                "EncodedKey":"this is not a public key"}"#
                .to_string(),
            sentence: Some(INVALID_ENCODED_KEY),
        },
        RefusedRow {
            case: "a public key whose PEM envelope holds what is no key",
            stack: "cf-key-refused-empty-envelope",
            resource_type: "AWS::CloudFront::PublicKey",
            property: "PublicKeyConfig",
            config: r#"{"Name":"cf-key-refused-empty-envelope",
                "EncodedKey":"-----BEGIN PUBLIC KEY-----\nMEE=\n-----END PUBLIC KEY-----\n"}"#
                .to_string(),
            sentence: Some(INVALID_ENCODED_KEY),
        },
        RefusedRow {
            case: "a public key declaring no material at all",
            stack: "cf-key-refused-empty-material",
            resource_type: "AWS::CloudFront::PublicKey",
            property: "PublicKeyConfig",
            config: r#"{"Name":"cf-key-refused-empty-material","EncodedKey":""}"#.to_string(),
            sentence: Some(INVALID_ENCODED_KEY),
        },
        RefusedRow {
            case: "a key group listing a public key the account holds none of",
            stack: "cf-key-refused-absent-member",
            resource_type: "AWS::CloudFront::KeyGroup",
            property: "KeyGroupConfig",
            config: r#"{"Name":"cf-key-refused-absent-member","Items":["K1ABSENTKEYID9"]}"#
                .to_string(),
            sentence: None,
        },
        RefusedRow {
            case: "an origin access identity whose comment is past the documented bound",
            stack: "cf-key-refused-long-comment",
            resource_type: IDENTITY_TYPE,
            property: IDENTITY_PROPERTY,
            // One character past the bound CloudFront documents for the comment of an origin
            // access identity ("the comment cannot be longer than 128 characters", that
            // service's own `state::MAX_ORIGIN_ACCESS_IDENTITY_COMMENT`).
            config: format!(
                r#"{{"CallerReference":"cf-key-refused-long-comment","Comment":"{}"}}"#,
                "C".repeat(MAX_ORIGIN_ACCESS_IDENTITY_COMMENT + 1)
            ),
            sentence: None,
        },
    ]
}

/// The template one case deploys: the declared type carrying `config` as its one property.
fn template(resource_type: &str, property: &str, config: &str) -> String {
    format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"{resource_type}",
           "Properties":{{"{property}":{config}}}}}}}}}"#
    )
}

/// Deploy `stack` and answer the status its creation settled in.
async fn deploy(case: &str, router: &MultiServiceRouter, stack: &str, template: &str) -> String {
    let (code, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack answered {code} with {body}"
    );
    settled_stack_status(case, router, REGION, stack).await
}

/// Every refusal of the REQUEST CloudFront answers a key or identity provider is reported as the
/// plugin's invalid-request exception: the type the template declared, the service's own
/// sentence, and that SDK's diagnostic of the call.
#[tokio::test]
async fn a_refused_cloudfront_key_resource_reports_the_providers_invalid_request_exception() {
    let router = router();
    for row in refused_rows() {
        let case = row.case;
        let settled = deploy(
            case,
            &router,
            row.stack,
            &template(row.resource_type, row.property, &row.config),
        )
        .await;
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: the refused create must roll the stack back, got {settled:?}"
        );

        let reason =
            failed_resource_reason(case, &router, REGION, row.stack, SUBJECT, "CREATE_FAILED")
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
        if let Some(expected) = row.sentence {
            assert!(
                sentence.starts_with(expected),
                "case {case:?}: expected the exception to quote {expected:?}, got {sentence:?}"
            );
        }
        assert!(
            !sentence.trim().is_empty(),
            "case {case:?}: expected the service's own sentence inside the exception, got \
             {quoted:?}"
        );
        // The service's sentence, then the diagnostic the SDK appends: the service as its SDK
        // names it, the status it answered, the id of the call and how many attempts were made
        // — each read for its FORM.
        assert_sdk_diagnostic_with_attempts(
            case,
            sentence,
            CLOUDFRONT_SDK_NAME,
            REFUSED_REQUEST_STATUS,
        );
    }
}

/// The identity the conflict case below collides with, and the one it declares against it: the
/// SAME caller reference under a different comment, which is what CloudFront answers a conflict
/// for rather than a second identity.
const HELD_REFERENCE: &str = "cf-identity-held-reference";
const IDENTITY_TYPE: &str = "AWS::CloudFront::CloudFrontOriginAccessIdentity";
const IDENTITY_PROPERTY: &str = "CloudFrontOriginAccessIdentityConfig";

/// A refusal of ANOTHER class is reported as CloudFront worded it — the service's own sentence
/// and its SDK's diagnostic, with no invalid-request wording around them — and the identity the
/// accepted declaration created is readable back from CloudFront under the id the stack
/// published.
#[tokio::test]
async fn a_cloudfront_conflict_is_reported_in_that_services_own_words() {
    let router = router();
    let case = "an origin access identity under a caller reference another stack's identity holds";

    // The positive control: a declaration CloudFront takes is created, and the identity really
    // exists in that service under the id the stack published.
    let held = format!(
        r#"{{"{IDENTITY_PROPERTY}":{{"CallerReference":"{HELD_REFERENCE}",
           "Comment":"the identity that holds the reference"}}}}"#
    );
    let created = format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"{IDENTITY_TYPE}","Properties":{held}}}}}}}"#
    );
    let settled = deploy(case, &router, "cf-identity-held", &created).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: a declaration CloudFront takes must be created, got {settled:?}"
    );
    let id = physical_resource_id(&router, case, "cf-identity-held", SUBJECT).await;
    let (code, body) = cloudfront(
        &router,
        "GET",
        &format!("/{API_VERSION}/origin-access-identity/cloudfront/{id}"),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CloudFront must hold the identity {id}, got {code} {body}"
    );
    assert!(
        body.contains(&id),
        "case {case:?}: expected CloudFront to answer for {id}, got {body}"
    );

    // And the conflict: the same reference under a different configuration.
    let conflicting = format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"{IDENTITY_TYPE}","Properties":
           {{"{IDENTITY_PROPERTY}":{{"CallerReference":"{HELD_REFERENCE}",
           "Comment":"another identity under the same reference"}}}}}}}}}}"#
    );
    let settled = deploy(case, &router, "cf-identity-conflict", &conflicting).await;
    assert_eq!(
        settled,
        status::ROLLBACK_COMPLETE,
        "case {case:?}: the refused create must roll the stack back, got {settled:?}"
    );
    let reason = failed_resource_reason(
        case,
        &router,
        REGION,
        "cf-identity-conflict",
        SUBJECT,
        "CREATE_FAILED",
    )
    .await;
    let (quoted, class) = quoted_and_class(case, &reason);
    assert_eq!(
        class, HANDLER_ERROR_ALREADY_EXISTS,
        "case {case:?}: a conflict must be classified as one, got {reason:?}"
    );
    assert!(
        !quoted.contains(INVALID_REQUEST_PROVIDED),
        "case {case:?}: a refusal outside the request class carries no invalid-request wording, \
         got {quoted:?}"
    );
    assert!(
        !quoted.contains(IDENTITY_TYPE),
        "case {case:?}: a refusal outside the request class names no declared type, got \
         {quoted:?}"
    );
    // CloudFront's own sentence and its SDK's diagnostic of the conflict, read for their form.
    assert_sdk_diagnostic_with_attempts(case, &quoted, CLOUDFRONT_SDK_NAME, CONFLICT_STATUS);
}
