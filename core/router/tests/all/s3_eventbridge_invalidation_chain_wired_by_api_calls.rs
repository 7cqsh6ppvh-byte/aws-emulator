// SPDX-License-Identifier: CC0-1.0

//! The S3 `Object Created` -> EventBridge -> Lambda -> `CreateInvalidation` chain WIRED BY API
//! CALLS: the execution role and its grant are IAM's own `CreateRole`/`PutRolePolicy` records,
//! the rule and its target are `PutRule`/`PutTargets`, and the invoke grant is
//! `lambda:AddPermission` — no estate declares any of them.
//!
//! RULE: every hop of a published event is decided from the state the DECIDING service holds at
//! the instant the event is published — the bucket's `EventBridgeConfiguration` ("enables
//! delivery of events to Amazon EventBridge",
//! `NotificationConfiguration$EventBridgeConfiguration`), the rule's own `EventPattern` against
//! the envelope the write published (`source` `aws.s3`, `detail-type` `Object Created`,
//! `resources` naming the bucket's ARN, `detail.object.key` the written key), the target
//! function's resource-based policy ("for Lambda functions … EventBridge relies on
//! resource-based policies", `PutTargets`), and the identity policy in force on the execution
//! role the handler's own call is made under — and by NOTHING ELSE: which API wrote those
//! records never enters the decision, so a chain whose role, role policy, rule, target and
//! invoke grant were each written through the owning service's own API behaves exactly as a
//! stack-declared one. A fault in any one of those hops withholds the event published while it
//! stands and the SAME write made after the repair carries all the way through, leaving
//! CloudFront's own record: `ListInvalidations` reports the invalidation and `GetInvalidation`
//! reads it back under that `Id` with the batch's own `Paths` and a `Status` of `InProgress`
//! until the batch has finished and `Completed` after it ("when the invalidation batch is
//! finished, the status is `Completed`", `smithy_query(query="shape",shape="Invalidation")`).
//!
//! Only a cross-service suite can state this: the event is Amazon S3's, the pattern match and
//! the handover EventBridge's, the resource-based policy and the running handler Lambda's, the
//! execution role and its identity policy IAM's, and the invalidation CloudFront's.
//! [`super::s3_eventbridge_pipeline_repair_delivers_the_next_event`] and
//! [`super::s3_object_created_invalidation_chain_on_a_started_emulator`] drive this chain with
//! the role AND the function declared by a CloudFormation estate, so neither can say whether an
//! API-wired role or an API-written role policy carries the same weight; this suite's third row
//! breaks and repairs the IAM hop those two cannot reach at all.
//!
//! The rows differ along WHICH hop is broken and then repaired — the target function's
//! resource-based policy (no statement at all), the rule's `EventPattern` (`resources` scoped to
//! another bucket's ARN) and the execution role's identity policy (no `cloudfront:CreateInvalidation`
//! grant) — and, with them, the form of the written key, which is what the invalidated path is
//! made of. Each row carries its own control: the key written while the fault stood, which the
//! repair must not invalidate.
//!
//! The function itself still comes from a one-resource estate, because `core/router/Cargo.toml`
//! is a pinned path and this test crate can take no archive writer of its own — a template's
//! `Code.ZipFile` is the only way a suite here turns handler SOURCE into a deployment package
//! this emulator can run. Its `Role` is the literal ARN of the role IAM minted above, which is
//! the point: nothing about the role is declared.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lambda_handler_invalidates_its_distribution::{
    authorization, build_router, cloudfront, deployed, query, s3, wait_until_active, API_VERSION,
    REGION,
};
use crate::query_wire::{element, elements};

/// IAM's own API version, which every form body below states.
const IAM_VERSION: &str = "2010-05-08";

/// Where Lambda's function routes are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The S3 document namespace a notification configuration is written in.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `source` and `detail-type` of the event a write into an EventBridge-enabled bucket
/// publishes, which is what every row's rule matches on.
const S3_SOURCE: &str = "aws.s3";
const OBJECT_CREATED: &str = "Object Created";

/// The service principal EventBridge hands a function target over as, and the action a grant for
/// it has to name.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The action a handler's own submission performs, which the execution role has to allow.
const INVALIDATE_ACTION: &str = "cloudfront:CreateInvalidation";

/// The two `Status` values an invalidation is reported under: the transient one a batch that has
/// not finished carries, and the terminal one the model's own documentation names.
const IN_PROGRESS: &str = "InProgress";
const COMPLETED: &str = "Completed";

/// The name of the inline policy a row's repair writes onto its role.
const ROLE_POLICY: &str = "invalidate-the-distribution";

/// The trust policy every role here carries: the service that RUNS the function is the principal
/// that assumes it, which is what `CreateFunction` checks.
const LAMBDA_TRUST: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// How long a row's observable end state is waited for, how long the half that must observe
/// NOTHING keeps looking, and how often either looks again.
///
/// Generous: no row measures a deadline, only the outcome. The quiet window rests on the
/// re-check at the end of each row as well — an invalidation that arrived late would be found by
/// it — so neither half of a row depends on how fast this host runs.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const QUIET_BUDGET: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// The handler every function here runs: it reads the written key out of the event it was handed
/// and submits an invalidation for the path it makes of it, through the AWS SDK the managed
/// runtime supplies. The event's own `id` is the batch's `CallerReference`, so one row's
/// invalidation is the one the event it published drove.
const INVALIDATING_HANDLER: &str = r#"
import boto3

DISTRIBUTION = "__DISTRIBUTION__"


def lambda_handler(event, context):
    key = event["detail"]["object"]["key"]
    client = boto3.client("cloudfront")
    submitted = client.create_invalidation(
        DistributionId=DISTRIBUTION,
        InvalidationBatch={
            "Paths": {"Quantity": 1, "Items": ["/" + key]},
            "CallerReference": event["id"],
        },
    )
    return {"invalidation": submitted["Invalidation"]["Id"]}
"#;

/// The bucket ARN a row's broken pattern is scoped to: one no bucket of this suite has, so the
/// pattern names a resource no event published here can carry.
const ANOTHER_BUCKET: &str = "api-wired-invalidation-some-other-bucket";

/// The ARN of a bucket, which is what an `aws.s3` event's envelope lists under `resources`.
fn bucket_arn(bucket: &str) -> String {
    format!("arn:aws:s3:::{bucket}")
}

/// One Lambda `restJson1` call, answered with the status and the body as text.
async fn lambda(router: &MultiServiceRouter, method: &str, uri: &str, body: &str) -> (u16, String) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let host = format!("events.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("authorization", authorization("events"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: EventBridge {operation} must answer 200, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// `s3:CreateBucket` followed by the `PUT /<bucket>?notification` that enables EventBridge
/// delivery for it.
async fn create_event_bridge_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = s3(router, "PUT", &format!("/{bucket}"), "").await;
    assert_eq!(
        created.status, 200,
        "setup: CreateBucket({bucket:?}) must succeed, got {} with {}",
        created.status, created.body
    );
    let body = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\">\
         <EventBridgeConfiguration></EventBridgeConfiguration>\
         </NotificationConfiguration>"
    );
    let stored = s3(router, "PUT", &format!("/{bucket}?notification"), &body).await;
    assert_eq!(
        stored.status, 200,
        "setup: enabling EventBridge notifications on {bucket:?} must succeed, got {} with {}",
        stored.status, stored.body
    );
}

/// `s3:PutObject`, the write whose event a row's chain carries.
async fn put_object(router: &MultiServiceRouter, case: &str, bucket: &str, key: &str) {
    let written = s3(
        router,
        "PUT",
        &format!("/{bucket}/{key}"),
        "the published asset",
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case {case:?}: PutObject({key:?}) must succeed, got {} with {}",
        written.status, written.body
    );
}

/// `cloudfront:CreateDistribution` over `bucket` as a plain S3 origin, answering its id. No row
/// fetches through this distribution: what they read is the INVALIDATION state the chain leaves.
async fn create_distribution(router: &MultiServiceRouter, bucket: &str) -> String {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>api-wired-invalidation-chain</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>origin-bucket</Id>\
         <DomainName>{bucket}.s3.{REGION}.amazonaws.com</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>origin-bucket</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <ForwardedValues><QueryString>false</QueryString>\
         <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
         <MinTTL>0</MinTTL>\
         </DefaultCacheBehavior>\
         <Comment>the distribution an object write invalidates</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    );
    let created = cloudfront(router, "POST", &format!("/{API_VERSION}/distribution"), &body).await;
    assert_eq!(
        created.status, 201,
        "setup: CreateDistribution must succeed, got {} with {}",
        created.status, created.body
    );
    let id = created.element("Id");
    assert!(
        !id.is_empty(),
        "setup: the created distribution reports no Id: {}",
        created.body
    );
    id
}

/// The document a role's inline policy carries to let the handler submit an invalidation of
/// `distribution` — the resource the submission is judged against being the distribution's own
/// ARN, the one CloudFront hands a client back.
fn invalidation_policy(distribution_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [INVALIDATE_ACTION],
            "Resource": distribution_arn,
        }],
    })
    .to_string()
}

/// `iam:CreateRole` for an execution role trusted by Lambda, answering the ARN IAM minted for
/// it — read back off IAM's own answer rather than built here.
async fn create_execution_role(router: &MultiServiceRouter, case: &str, role: &str) -> String {
    let (status, body) = query(
        router,
        "iam",
        IAM_VERSION,
        "CreateRole",
        &[
            ("RoleName", role),
            ("AssumeRolePolicyDocument", LAMBDA_TRUST),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole({role:?}) must answer 200, got {status} with {body}"
    );
    let arn = element(&body, "Arn");
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateRole({role:?}) reports no Arn: {body}"
    );
    arn
}

/// `iam:PutRolePolicy`, which is the ONLY place a row's handler is granted the invalidation.
async fn put_role_policy(router: &MultiServiceRouter, case: &str, role: &str, document: &str) {
    let (status, body) = query(
        router,
        "iam",
        IAM_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", ROLE_POLICY),
            ("PolicyDocument", document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy({role:?}) must answer 200, got {status} with {body}"
    );
}

/// `lambda:AddPermission` for the EventBridge service principal, scoped to `rule_arn` — the
/// statement a rule's handover of a matched event to a function target needs.
async fn grant_events_invoke(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    rule_arn: &str,
) {
    let (status, body) = lambda(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        &json!({
            "StatementId": "events-invoke",
            "Action": INVOKE_ACTION,
            "Principal": EVENTS_PRINCIPAL,
            "SourceArn": rule_arn,
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission({function:?}) must answer 201, got {status} with {body}"
    );
}

/// The ARN Lambda holds for `name`, read back from the service rather than built here.
async fn function_arn(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = lambda(router, "GET", &format!("{FUNCTIONS_URI}/{name}"), "").await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    parsed["Configuration"]["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("setup: GetFunction({name:?}) answered {status} with no FunctionArn: {body}")
        })
        .to_string()
}

/// The one-resource-per-row estate that turns the handler SOURCE into a deployment package this
/// emulator can run. Every function names the literal ARN of the role IAM minted for its row, so
/// no role, no role policy and no grant is declared here.
fn function_estate(distribution: &str, functions: &[(String, String)]) -> String {
    let mut resources = Map::new();
    for (index, (function, role_arn)) in functions.iter().enumerate() {
        resources.insert(
            format!("Function{index}"),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.lambda_handler",
                    "Role": role_arn,
                    "Timeout": 30,
                    "Code": {
                        "ZipFile": INVALIDATING_HANDLER.replace("__DISTRIBUTION__", distribution),
                    },
                },
            }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
    })
    .to_string()
}

/// Every invalidation CloudFront holds for `distribution`, as the paths its batch named and the
/// status it reports, keyed by the batch's own `CallerReference` — read through the service's own
/// `ListInvalidations` and `GetInvalidation`, which is where an invalidation has to exist.
async fn invalidations(
    router: &MultiServiceRouter,
    distribution: &str,
) -> BTreeMap<String, (Vec<String>, String)> {
    let listed = cloudfront(
        router,
        "GET",
        &format!("/{API_VERSION}/distribution/{distribution}/invalidation"),
        "",
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "ListInvalidations({distribution}) must answer 200, got {} with {}",
        listed.status, listed.body
    );
    let mut held = BTreeMap::new();
    for id in elements(&listed.body, "Id") {
        let read = cloudfront(
            router,
            "GET",
            &format!("/{API_VERSION}/distribution/{distribution}/invalidation/{id}"),
            "",
        )
        .await;
        assert_eq!(
            read.status, 200,
            "GetInvalidation({id}) must answer 200, got {} with {}",
            read.status, read.body
        );
        held.insert(
            element(&read.body, "CallerReference"),
            (
                elements(&read.body, "Path"),
                element(&read.body, "Status"),
            ),
        );
    }
    held
}

/// Look for an invalidation of `distribution` whose batch names exactly `[path]` for as long as
/// `within`, answering as soon as one is held — and `None` when none ever is.
async fn invalidation_for(
    router: &MultiServiceRouter,
    distribution: &str,
    path: &str,
    within: Duration,
) -> Option<(Vec<String>, String)> {
    let wanted = vec![path.to_string()];
    let deadline = Instant::now() + within;
    loop {
        let held = invalidations(router, distribution).await;
        if let Some(found) = held.into_values().find(|(paths, _status)| *paths == wanted) {
            return Some(found);
        }
        if Instant::now() >= deadline {
            return None;
        }
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Which hop of the chain a row breaks and then repairs, each with the API call that repairs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The function carries no resource-based statement for the EventBridge principal, so the
    /// rule's handover is withheld by the function's own policy; the repair is
    /// `lambda:AddPermission`.
    NoInvokeGrant,
    /// The rule's pattern names ANOTHER bucket's ARN under `resources`, so this bucket's event
    /// matches nothing; the repair is an `events:PutRule` carrying the bucket's own ARN.
    PatternNamesAnotherBucket,
    /// The execution role carries no statement allowing the invalidation, so the handler RUNS and
    /// its own call is refused; the repair is an `iam:PutRolePolicy`.
    RoleWithholdsTheInvalidation,
}

/// One row: the rule and the function it drives, the keys on either side of the repair, and the
/// hop it breaks.
struct Row {
    case: &'static str,
    /// The row's OWN EventBridge-enabled bucket: one bucket per row, so the write a row makes
    /// publishes an envelope no other row's rule names under `resources`.
    bucket: &'static str,
    rule: &'static str,
    function: &'static str,
    role: &'static str,
    /// The key written BEFORE the repair, whose event the broken chain must withhold, and the one
    /// written after it, whose event the repaired chain must carry.
    before: &'static str,
    after: &'static str,
    fault: Fault,
}

const ROWS: &[Row] = &[
    Row {
        case: "the target function's resource policy withholds the EventBridge principal",
        bucket: "api-wired-no-grant-origin",
        rule: "api-wired-no-grant-rule",
        function: "api-wired-no-grant-invalidator",
        role: "api-wired-no-grant-role",
        before: "no-permission/object.txt",
        after: "with-permission/object.txt",
        fault: Fault::NoInvokeGrant,
    },
    Row {
        case: "the rule's pattern names another bucket's ARN",
        bucket: "api-wired-wrong-arn-origin",
        rule: "api-wired-wrong-arn-rule",
        function: "api-wired-wrong-arn-invalidator",
        role: "api-wired-wrong-arn-role",
        before: "wrong-arn/object.txt",
        after: "correct-arn/index.min.js",
        fault: Fault::PatternNamesAnotherBucket,
    },
    Row {
        case: "the execution role allows the handler no invalidation",
        bucket: "api-wired-no-role-grant-origin",
        rule: "api-wired-no-role-grant-rule",
        function: "api-wired-no-role-grant-invalidator",
        role: "api-wired-no-role-grant-role",
        before: "ungranted/object.txt",
        after: "granted/deeply/nested-asset.v2.css",
        fault: Fault::RoleWithholdsTheInvalidation,
    },
];

/// A fault in ANY one hop of an API-wired chain withholds the event published while it stands,
/// and the repair carries the next one all the way to the distribution's invalidation.
#[tokio::test]
async fn an_api_wired_chain_delivers_once_each_hop_admits_it() {
    let router = build_router();
    for row in ROWS {
        create_event_bridge_bucket(&router, row.bucket).await;
    }
    let distribution = create_distribution(&router, ROWS[0].bucket).await;
    let distribution_arn = cloudfront(
        &router,
        "GET",
        &format!("/{API_VERSION}/distribution/{distribution}"),
        "",
    )
    .await
    .element("ARN");
    assert!(
        !distribution_arn.is_empty(),
        "setup: GetDistribution({distribution}) reports no ARN"
    );

    // Every role is IAM's own record, and the grant the handler's call is judged against is
    // written by `PutRolePolicy` — except on the row whose fault is that it is not.
    let mut functions: Vec<(String, String)> = Vec::new();
    for row in ROWS {
        let role_arn = create_execution_role(&router, row.case, row.role).await;
        if row.fault != Fault::RoleWithholdsTheInvalidation {
            put_role_policy(
                &router,
                row.case,
                row.role,
                &invalidation_policy(&distribution_arn),
            )
            .await;
        }
        functions.push((row.function.to_string(), role_arn));
    }
    deployed(
        &router,
        "xsvc-api-wired-invalidation-chain",
        &function_estate(&distribution, &functions),
    )
    .await;
    for row in ROWS {
        wait_until_active(&router, row.function).await;
    }

    for row in ROWS {
        let case = row.case;
        let matched_arn = bucket_arn(row.bucket);
        let pattern = |resource: &str| {
            json!({
                "source": [S3_SOURCE],
                "detail-type": [OBJECT_CREATED],
                "resources": [resource],
            })
            .to_string()
        };

        // The chain as the row leaves it BROKEN: the rule, its target, and the invoke grant every
        // row but the first one carries.
        let broken_resource = if row.fault == Fault::PatternNamesAnotherBucket {
            bucket_arn(ANOTHER_BUCKET)
        } else {
            matched_arn.clone()
        };
        let ruled = events(
            &router,
            case,
            "PutRule",
            &json!({
                "Name": row.rule,
                "EventPattern": pattern(&broken_resource),
                "State": "ENABLED",
            }),
        )
        .await;
        let rule_arn = ruled["RuleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: PutRule reports no RuleArn: {ruled}"))
            .to_string();

        let target_arn = function_arn(&router, row.function).await;
        let wired = events(
            &router,
            case,
            "PutTargets",
            &json!({
                "Rule": row.rule,
                "Targets": [{ "Id": "invalidator", "Arn": target_arn }],
            }),
        )
        .await;
        assert_eq!(
            wired["FailedEntryCount"],
            json!(0),
            "case {case:?}: the target must be accepted, got {wired}"
        );
        if row.fault != Fault::NoInvokeGrant {
            grant_events_invoke(&router, case, row.function, &rule_arn).await;
        }

        // The write made while the fault stands reaches no invalidation. This window is a BOUND
        // on the wait, not a measurement: a delivery that arrived after it would still be caught
        // by the re-check at the end of the row, which is why that re-check has to stay.
        put_object(&router, case, row.bucket, row.before).await;
        let withheld_path = format!("/{}", row.before);
        let withheld =
            invalidation_for(&router, &distribution, &withheld_path, QUIET_BUDGET).await;
        assert_eq!(
            withheld, None,
            "case {case:?}: the chain is broken, so the write of {:?} must invalidate nothing, \
             got {withheld:?}",
            row.before
        );

        // The repair, which touches ONLY the hop the row broke — through the API that owns it.
        match row.fault {
            Fault::NoInvokeGrant => {
                grant_events_invoke(&router, case, row.function, &rule_arn).await;
            }
            Fault::PatternNamesAnotherBucket => {
                events(
                    &router,
                    case,
                    "PutRule",
                    &json!({
                        "Name": row.rule,
                        "EventPattern": pattern(&matched_arn),
                        "State": "ENABLED",
                    }),
                )
                .await;
            }
            Fault::RoleWithholdsTheInvalidation => {
                put_role_policy(
                    &router,
                    case,
                    row.role,
                    &invalidation_policy(&distribution_arn),
                )
                .await;
            }
        }

        // BACKED: the invalidation is CloudFront's own record, read through `ListInvalidations`
        // and `GetInvalidation` rather than out of anything the handler said.
        put_object(&router, case, row.bucket, row.after).await;
        let wanted = format!("/{}", row.after);
        let carried = invalidation_for(&router, &distribution, &wanted, DELIVERY_BUDGET).await;
        let Some((paths, status)) = carried else {
            panic!(
                "case {case:?}: the repaired chain must invalidate {wanted:?} for the write of \
                 {:?}, got nothing",
                row.after
            );
        };
        assert_eq!(
            paths,
            vec![wanted.clone()],
            "case {case:?}: the invalidation must name exactly {wanted:?}, got {paths:?}"
        );
        assert!(
            status == IN_PROGRESS || status == COMPLETED,
            "case {case:?}: the invalidation of {wanted:?} must report {IN_PROGRESS} or \
             {COMPLETED}, got {status:?}"
        );

        // The event the broken DELIVERY withheld is not handed over by the repair: what it would
        // have invalidated is still absent. Asked only of the two rows whose fault stopped the
        // handover itself — the row whose handler RAN and was refused by its own role holds a
        // failed asynchronous invocation, and what Lambda does with that afterwards is that
        // service's own retry contract rather than anything this rule states.
        if row.fault != Fault::RoleWithholdsTheInvalidation {
            let still =
                invalidation_for(&router, &distribution, &withheld_path, Duration::ZERO).await;
            assert_eq!(
                still, None,
                "case {case:?}: the repair must not invalidate the key written before it, got \
                 {still:?}"
            );
        }
    }
}
