// SPDX-License-Identifier: CC0-1.0

//! The ONE `ResourceArn` decision every operation addressed by a resource ARN makes, driven
//! end to end over HTTP through each of those operations.
//!
//! The rule: a resource ARN is judged for its SYNTAX first — a value outside the published
//! `ResourceARN` form is no resource ARN at all, so it is refused with the modelled
//! `ValidationException` (422) quoting that form — and only then for AUTHORIZATION, which is
//! evaluated on the ARN before anything is looked up, so a well-formed ARN naming no
//! resource of this catalog in this account is refused with the modelled
//! `AccessDeniedException` (403) naming the denied principal, the IAM action of the
//! operation that was called and the resource the ARN named. An ARN that passes both names
//! the resource the operation then acts on.
//!
//! The rows differ along what the rule generalises over: which operation is called (every
//! one addressed by a `ResourceArn`, which is also one per former copy of this decision),
//! its HTTP binding (a body-bound or a query-bound ARN), and the class of ARN — the way a
//! value leaves the syntax (fields, prefix, namespace, account, length) and the way a
//! well-formed ARN names nothing here (account, catalog, resource form), at the published
//! length bound and one past it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`): it is
/// what routes a request here, and its region is what the ARNs this service mints name.
const SIGNED_FOR_AP_SOUTH_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/ap-south-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The region [`SIGNED_FOR_AP_SOUTH_1`] signs for.
const REGION: &str = "ap-south-1";

/// The account every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// The principal every request of this emulator authenticates as, which an authorization
/// refusal names as the identity it denied.
const CALLER: &str = "arn:aws:iam::000000000000:user/emulator";

/// The IAM service prefix of this service, which an authorization refusal names ahead of
/// the action it denied.
const IAM_PREFIX: &str = "aws-marketplace";

/// The `ResourceARN` `@pattern` the model declares for every `ResourceArn` member
/// (`smithy_query(query="shape", shape="ResourceARN")`), written out here so a wrong
/// implementation cannot make this suite pass by quoting its own pattern back.
const RESOURCE_ARN_PATTERN: &str =
    r"^arn:[\w+=/,.@-]+:aws-marketplace:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$";

/// The maximum a resource ARN may be: `ResourceARN`'s modelled
/// `@length(min: 1, max: 255)` (`smithy_query(query="shape", shape="ResourceARN")`), which
/// [`RESOURCE_ARN_PATTERN`] does not state.
const RESOURCE_ARN_MAX: usize = 255;

/// The restJson1 document media type: `application/json`, for both answers and refusals.
const JSON: &str = "application/json";

/// A resource-based policy document inside `ResourcePolicyJson`'s length bound: one
/// statement stating its effect, its action and the principal it is granted to.
const POLICY_DOCUMENT: &str = "{\"Version\":\"2012-10-17\",\"Statement\":\
     [{\"Effect\":\"Allow\",\"Principal\":\"*\",\"Action\":\"aws-marketplace:DescribeEntity\"}]}";

/// Every operation this service addresses by a `ResourceArn` — one per handler that used to
/// carry its own copy of the decision under test.
const ARN_ADDRESSED_OPERATIONS: [&str; 6] = [
    "ListTagsForResource",
    "TagResource",
    "UntagResource",
    "PutResourcePolicy",
    "GetResourcePolicy",
    "DeleteResourcePolicy",
];

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the status, the JSON body and the two headers a restJson1
/// client reads an error from.
struct Answer {
    status: u16,
    body: Value,
    content_type: String,
    errortype: String,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw)
    }

    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `Message` of a refusal, under either casing a protocol spells it.
    fn message(&self) -> String {
        let lower = self.text("/message");
        if lower.is_empty() {
            self.text("/Message")
        } else {
            lower
        }
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.ap-south-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AP_SOUTH_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", JSON);
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let content_type = header("content-type");
    let errortype = header("x-amzn-errortype");
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer {
        status,
        body,
        content_type,
        errortype,
    }
}

/// Call `operation` with `resource_arn`, each one the way its own HTTP binding carries the
/// ARN — in the body for the three POSTs, in the query string for the report and the clear.
async fn invoke(router: &MultiServiceRouter, operation: &str, resource_arn: &str) -> Answer {
    match operation {
        "ListTagsForResource" => {
            call(
                router,
                "POST",
                "/ListTagsForResource",
                Some(json!({"ResourceArn": resource_arn})),
            )
            .await
        }
        "TagResource" => {
            call(
                router,
                "POST",
                "/TagResource",
                Some(json!({
                    "ResourceArn": resource_arn,
                    "Tags": [{"Key": "env", "Value": "test"}],
                })),
            )
            .await
        }
        "UntagResource" => {
            call(
                router,
                "POST",
                "/UntagResource",
                Some(json!({"ResourceArn": resource_arn, "TagKeys": ["env"]})),
            )
            .await
        }
        "PutResourcePolicy" => {
            call(
                router,
                "POST",
                "/PutResourcePolicy",
                Some(json!({"ResourceArn": resource_arn, "Policy": POLICY_DOCUMENT})),
            )
            .await
        }
        "GetResourcePolicy" => {
            call(
                router,
                "GET",
                &format!("/GetResourcePolicy?resourceArn={resource_arn}"),
                None,
            )
            .await
        }
        "DeleteResourcePolicy" => {
            call(
                router,
                "DELETE",
                &format!("/DeleteResourcePolicy?resourceArn={resource_arn}"),
                None,
            )
            .await
        }
        other => panic!("case {other}: not an operation addressed by a resource ARN"),
    }
}

/// A resource ARN of `catalog` whose last segment is padded so the whole value is exactly
/// `length` characters — how a case addresses the published length bound, and one past it,
/// without pinning either to a hand-counted string.
fn arn_of_length(catalog: &str, length: usize) -> String {
    let head = format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:{catalog}/AmiProduct/prod-");
    let padding = length
        .checked_sub(head.chars().count())
        .expect("the padded ARN must be longer than its own fixed part");
    format!("{head}{}", "a".repeat(padding))
}

/// The ARN of an entity the catalog really holds: one `CreateProduct` change set's entity,
/// read back through `DescribeEntity` under the ARN the service itself minted for it.
///
/// A change set is asynchronous, so its status is looked at AGAIN until it says `SUCCEEDED`
/// — never for a fixed time — and the deadline is generous, since what is under test is the
/// ARN decision and not how fast the host settles a change set.
async fn stored_entity_arn(router: &MultiServiceRouter) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": "CreateProduct",
                "Entity": {"Type": "AmiProduct@1.0"},
                "Details": json!({"ProductTitle": "AmiProduct"}).to_string(),
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "StartChangeSet must answer 200, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");

    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={change_set_id}"),
            None,
        )
        .await;
        if described.text("/Status") == "SUCCEEDED" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "change set {change_set_id} must reach SUCCEEDED, last saw {:?}",
            described.body
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let listed = call(router, "POST", "/ListChangeSets", Some(json!({"Catalog": CATALOG}))).await;
    let entity_id = listed
        .body
        .pointer("/ChangeSetSummaryList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|item| item["ChangeSetId"] == json!(change_set_id))
        .and_then(|item| item["EntityIdList"][0].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            panic!(
                "change set {change_set_id} must report its entity: {:?}",
                listed.body
            )
        });

    let entity = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        entity.status, 200,
        "DescribeEntity must report the created entity, got {} with {:?}",
        entity.status, entity.body
    );
    let arn = entity.text("/EntityArn");
    assert!(
        !arn.is_empty(),
        "the created entity must carry an ARN, got {:?}",
        entity.body
    );
    arn
}

/// RULE: every operation addressed by a `ResourceArn` judges the value for its syntax
/// first, with the modelled `ValidationException` and its 422 quoting the published form,
/// and only then for authorization on the ARN, with the modelled `AccessDeniedException`
/// and its 403 naming the principal, this operation's IAM action and the resource the ARN
/// named — one answer per operation for the same value, since the decision is made in one
/// place.
#[tokio::test]
async fn every_arn_addressed_operation_refuses_an_arn_by_syntax_then_authorization() {
    let router = emulator();

    // (case, value) — each row leaves the published syntax a different way.
    let malformed: Vec<(&str, String)> = vec![
        ("stops at the service segment", "arn:aws:aws-marketplace".to_string()),
        ("no arn prefix at all", "sim2real-behav-1b187cbd960a".to_string()),
        ("one character, which is no ARN", "a".to_string()),
        (
            "an empty account, which the pattern requires to be [0-9]+",
            format!("arn:aws:aws-marketplace:{REGION}::{CATALOG}/AmiProduct/prod-1"),
        ),
        (
            "a non-numeric account",
            format!("arn:aws:aws-marketplace:{REGION}:acct-1:{CATALOG}/AmiProduct/prod-1"),
        ),
        (
            "another service's namespace",
            format!("arn:aws:s3:{REGION}:{ACCOUNT}:bucket"),
        ),
        (
            "an empty partition, which the pattern requires to be non-empty",
            format!("arn::aws-marketplace:{REGION}:{ACCOUNT}:{CATALOG}/AmiProduct/prod-1"),
        ),
        (
            "an empty resource segment",
            format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:{CATALOG}//prod-1"),
        ),
        (
            "one character past the published maximum length",
            arn_of_length("OtherCatalog", RESOURCE_ARN_MAX + 1),
        ),
    ];

    // (case, value) — each row is INSIDE the published syntax and names no resource of this
    // catalog in this account, so each is an authorization refusal rather than a syntax one.
    let unauthorized: Vec<(&str, String)> = vec![
        (
            "a resource portion this catalog does not name",
            format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:sim2real-behav-1b187cbd960a"),
        ),
        (
            "a catalog-shaped resource in another account",
            format!("arn:aws:aws-marketplace:{REGION}:210987654321:{CATALOG}/AmiProduct/prod-1"),
        ),
        (
            "this account, but another catalog",
            format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:OtherCatalog/AmiProduct/prod-1"),
        ),
        (
            "too few resource segments to name a resource",
            format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:{CATALOG}/AmiProduct"),
        ),
        (
            "more resource segments than a resource of this catalog has",
            format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:{CATALOG}/AmiProduct/prod-1/v2"),
        ),
        (
            "another catalog, at the published maximum length",
            arn_of_length("OtherCatalog", RESOURCE_ARN_MAX),
        ),
    ];

    for operation in ARN_ADDRESSED_OPERATIONS {
        for (case, arn) in &malformed {
            let refused = invoke(&router, operation, arn).await;
            assert_eq!(
                (
                    refused.status,
                    refused.error_code(),
                    refused.content_type.as_str(),
                    refused.errortype.as_str(),
                ),
                (422, "ValidationException", JSON, "ValidationException"),
                "case {operation}/{case}: {arn:?} is outside the published resource-ARN \
                 syntax and must be refused 422 ValidationException as application/json, \
                 got {} {:?} with {:?}",
                refused.status,
                refused.error_code(),
                refused.body
            );
            assert_eq!(
                refused.message(),
                format!(
                    "[Requested resource arn '{arn}' is invalid. It should match with \
                     {RESOURCE_ARN_PATTERN}.]"
                ),
                "case {operation}/{case}: the refusal must name the rejected value and the \
                 published syntax, got {:?}",
                refused.message()
            );
        }

        for (case, arn) in &unauthorized {
            let refused = invoke(&router, operation, arn).await;
            assert_eq!(
                (
                    refused.status,
                    refused.error_code(),
                    refused.content_type.as_str(),
                    refused.errortype.as_str(),
                ),
                (403, "AccessDeniedException", JSON, "AccessDeniedException"),
                "case {operation}/{case}: {arn:?} is well formed and names no resource of \
                 this catalog, so it must be refused 403 AccessDeniedException as \
                 application/json, got {} {:?} with {:?}",
                refused.status,
                refused.error_code(),
                refused.body
            );
            let resource_id = arn.rsplit('/').next().unwrap_or(arn.as_str());
            let resource_id = resource_id.rsplit(':').next().unwrap_or(resource_id);
            assert_eq!(
                refused.message(),
                format!(
                    "User: {CALLER} is not authorized to perform: {IAM_PREFIX}:{operation} \
                     on resource: {resource_id} because no resource-based policy allows the \
                     {IAM_PREFIX}:{operation} action"
                ),
                "case {operation}/{case}: the refusal must name the denied principal, this \
                 operation's IAM action and the resource the ARN named, got {:?}",
                refused.message()
            );
        }
    }
}

/// RULE, continued: an ARN inside the published syntax that names a resource of this
/// catalog is never refused by either branch — every one of these operations acts on the
/// resource it names.
#[tokio::test]
async fn every_arn_addressed_operation_acts_on_the_resource_a_well_formed_arn_names() {
    let router = emulator();
    let arn = stored_entity_arn(&router).await;

    for operation in ARN_ADDRESSED_OPERATIONS {
        let answered = invoke(&router, operation, &arn).await;
        assert_eq!(
            (answered.status, answered.content_type.as_str()),
            (200, JSON),
            "case {operation}: the ARN the service minted for a stored entity names a \
             resource of this catalog and must be served 200 application/json, got {} {:?} \
             with {:?}",
            answered.status,
            answered.content_type,
            answered.body
        );
        assert_eq!(
            answered.error_code(),
            "",
            "case {operation}: a resource ARN of this catalog must raise neither branch of \
             the refusal, got {:?} with {:?}",
            answered.error_code(),
            answered.body
        );
    }
}
