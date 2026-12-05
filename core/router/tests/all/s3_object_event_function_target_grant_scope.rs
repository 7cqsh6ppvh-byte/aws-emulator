// SPDX-License-Identifier: CC0-1.0

//! WHICH grant on a rule's Lambda function target admits the handover of one published S3
//! object event — and what the admitted handlers then leave behind in CloudFront.
//!
//! RULE: "for Lambda functions … EventBridge relies on resource-based policies"
//! (`PutTargets`), so a matched event is handed to a function target exactly when a statement
//! of THAT FUNCTION's own resource-based policy admits `lambda:InvokeFunction` to the
//! `events.amazonaws.com` principal FOR THE DELIVERING RULE: a statement whose `SourceArn`
//! names that rule admits it, a statement carrying no `SourceArn` admits the deliveries of
//! every rule, a statement scoped to another rule admits none, and a function carrying no
//! statement at all has granted this service nothing — so of several targets of ONE rule,
//! exactly the covered ones run, and whatever a run then does is the called service's own
//! state from that moment (a `CreateInvalidation` it submits is what `ListInvalidations` lists
//! and `GetInvalidation` reports, with the batch's own `Paths`). The decision is taken when the
//! event is published, from the policy the function carries at that instant, so a grant added
//! after a write admits the NEXT write and never the one already withheld.
//!
//! Only a cross-service suite can state this: the event is Amazon S3's, the pattern match and
//! the handover EventBridge's, the resource-based policy and the running handler Lambda's, the
//! execution role IAM's, the estate that turns handler source into a deployment package
//! CloudFormation's, and the invalidation CloudFront's.
//!
//! What is reached only here: the sibling suites pin the boundary with a grant PRESENT or
//! ABSENT — [`super::s3_object_created_invalidates_the_distribution_edge`] over a permitted and
//! an un-permitted target of one rule, and
//! [`super::s3_eventbridge_pipeline_repair_delivers_the_next_event`] and
//! [`super::s3_eventbridge_invalidation_chain_wired_by_api_calls`] over a chain whose function
//! carries no statement until the repair. None of them states what the SCOPE of a statement
//! that IS there decides, which is the whole of the security-relevant question: a client that
//! writes `AddPermission` for the wrong rule, or for none, has written a document that looks
//! like a grant and is not one. So the rows here differ along the FORM of the grant the target
//! carries — no statement, a statement scoped to another rule, a statement scoped to this rule,
//! and an unscoped statement — driven by ONE write to ONE bucket through ONE rule, so nothing
//! but the grant form differs between a target that ran and a target that did not.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lambda_handler_invalidates_its_distribution::{
    authorization, build_router, cloudfront, deployed, query, s3, wait_until_active, API_VERSION,
    REGION,
};
use crate::query_wire::element;
use crate::s3_object_created_invalidates_the_distribution_edge::invalidations;

/// IAM's own API version, which the form bodies below state.
const IAM_VERSION: &str = "2010-05-08";

/// Where Lambda's function routes are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The S3 document namespace a notification configuration is written in.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `source` and `detail-type` of the event a write into an EventBridge-enabled bucket
/// publishes, which the rule below matches on.
const S3_SOURCE: &str = "aws.s3";
const OBJECT_CREATED: &str = "Object Created";

/// The service principal EventBridge hands a function target over as, and the action a grant
/// for it has to name.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The action the admitted handlers perform, which their execution role has to allow.
const INVALIDATE_ACTION: &str = "cloudfront:CreateInvalidation";

/// The trust policy the execution role carries: the service that RUNS a function is the
/// principal that assumes its role, which is what `CreateFunction` checks.
const LAMBDA_TRUST: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The bucket whose writes publish, the rule that matches them, and the names of the role, its
/// inline policy and the stack that deploys the handlers.
const BUCKET: &str = "grant-scope-origin";
const RULE: &str = "grant-scope-rule";
const ROLE: &str = "grant-scope-exec";
const ROLE_POLICY: &str = "invalidate-the-distribution";
const STACK: &str = "xsvc-s3-event-grant-scope";

/// The rule a NON-COVERING grant is scoped to: a name no rule of this suite carries, so the
/// statement is a grant for a delivery that never happens.
const ANOTHER_RULE: &str = "grant-scope-some-other-rule";

/// How long the invalidations the admitted handlers submit are waited for, and how often that
/// wait looks again.
///
/// Generous, and never a MEASUREMENT: every wait here ends on the CONDITION it waits for — the
/// paths the covered targets leave behind — and the absence the uncovered rows are about is
/// read at those same fences rather than after a span, so nothing in this suite depends on how
/// fast this host runs.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// The handler every function here runs: it reads the written key out of the event it was
/// handed and submits an invalidation for the path it makes of that key under its OWN tag, so
/// the invalidations CloudFront holds say WHICH targets ran. The caller reference carries the
/// tag beside the event's own id, so two targets handed one event submit two distinct batches.
const INVALIDATING_HANDLER: &str = r#"
import boto3

DISTRIBUTION = "__DISTRIBUTION__"
TAG = "__TAG__"

CLIENT = boto3.client("cloudfront")


def lambda_handler(event, context):
    key = event["detail"]["object"]["key"]
    submitted = CLIENT.create_invalidation(
        DistributionId=DISTRIBUTION,
        InvalidationBatch={
            "Paths": {"Quantity": 1, "Items": ["/" + TAG + "/" + key]},
            "CallerReference": TAG + "-" + event["id"],
        },
    )
    return {"invalidation": submitted["Invalidation"]["Id"]}
"#;

/// The form of the statement a row's target carries for the EventBridge principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// No statement at all: the function has granted this service nothing.
    None,
    /// A statement scoped by `SourceArn` to ANOTHER rule — a grant that covers no delivery of
    /// the rule below.
    AnotherRule,
    /// A statement scoped by `SourceArn` to the delivering rule.
    ThisRule,
    /// A statement carrying no `SourceArn`, which admits the deliveries of every rule.
    Unscoped,
}

/// One row: the grant form its target carries, the target's own id, the tag its handler writes
/// its invalidated paths under, and whether the handover is admitted.
struct Row {
    case: &'static str,
    grant: Grant,
    target_id: &'static str,
    tag: &'static str,
    admitted: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the target carries no statement for the EventBridge principal",
        grant: Grant::None,
        target_id: "no-statement",
        tag: "no-statement",
        admitted: false,
    },
    Row {
        case: "the target's statement is scoped to another rule's ARN",
        grant: Grant::AnotherRule,
        target_id: "another-rule",
        tag: "another-rule",
        admitted: false,
    },
    Row {
        case: "the target's statement is scoped to the delivering rule's ARN",
        grant: Grant::ThisRule,
        target_id: "this-rule",
        tag: "this-rule",
        admitted: true,
    },
    Row {
        case: "the target's statement carries no SourceArn at all",
        grant: Grant::Unscoped,
        target_id: "unscoped",
        tag: "unscoped",
        admitted: true,
    },
];

/// The key written while every row's grant stands as the table states it, and the key written
/// after the repair that widens one withheld row's grant.
const FIRST_KEY: &str = "assets/app.js";
const SECOND_KEY: &str = "assets/second.js";

/// The function name a row's target is, which is also the name its handler is deployed under.
fn function_of(row: &Row) -> String {
    format!("grant-scope-{}", row.tag)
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
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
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
        "setup: EventBridge {operation} must answer 200, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// `s3:CreateBucket` followed by the `PUT /<bucket>?notification` that "enables delivery of
/// events to Amazon EventBridge" for it (`NotificationConfiguration$EventBridgeConfiguration`).
async fn create_event_bridge_bucket(router: &MultiServiceRouter) {
    let created = s3(router, "PUT", &format!("/{BUCKET}"), "").await;
    assert_eq!(
        created.status, 200,
        "setup: CreateBucket({BUCKET:?}) must succeed, got {} with {}",
        created.status, created.body
    );
    let body = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\">\
         <EventBridgeConfiguration></EventBridgeConfiguration>\
         </NotificationConfiguration>"
    );
    let stored = s3(router, "PUT", &format!("/{BUCKET}?notification"), &body).await;
    assert_eq!(
        stored.status, 200,
        "setup: enabling EventBridge notifications on {BUCKET:?} must succeed, got {} with {}",
        stored.status, stored.body
    );
}

/// `s3:PutObject`, the write whose one event every target of the rule is decided against.
async fn put_object(router: &MultiServiceRouter, key: &str) {
    let written = s3(
        router,
        "PUT",
        &format!("/{BUCKET}/{key}"),
        "the published asset",
    )
    .await;
    assert_eq!(
        written.status, 200,
        "setup: PutObject({key:?}) must succeed, got {} with {}",
        written.status, written.body
    );
}

/// `cloudfront:CreateDistribution` over that bucket, answering the distribution's id and the
/// ARN CloudFront minted for it — the resource the handlers' own submissions are judged
/// against. No row fetches through this distribution: what they read is the INVALIDATION state
/// the admitted handlers leave.
async fn create_distribution(router: &MultiServiceRouter) -> (String, String) {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>s3-event-grant-scope</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>origin-bucket</Id>\
         <DomainName>{BUCKET}.s3.{REGION}.amazonaws.com</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>origin-bucket</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <ForwardedValues><QueryString>false</QueryString>\
         <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
         <MinTTL>0</MinTTL>\
         </DefaultCacheBehavior>\
         <Comment>the distribution an admitted target invalidates</Comment>\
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
    let arn = created.element("ARN");
    assert!(
        !id.is_empty() && !arn.is_empty(),
        "setup: the created distribution must report an Id and an ARN, got {}",
        created.body
    );
    (id, arn)
}

/// `iam:CreateRole` for an execution role trusted by Lambda, answering the ARN IAM minted —
/// read back off IAM's own answer rather than built here.
async fn create_execution_role(router: &MultiServiceRouter) -> String {
    let (status, body) = query(
        router,
        "iam",
        IAM_VERSION,
        "CreateRole",
        &[
            ("RoleName", ROLE),
            ("AssumeRolePolicyDocument", LAMBDA_TRUST),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole({ROLE:?}) must answer 200, got {status} with {body}"
    );
    let arn = element(&body, "Arn");
    assert!(
        !arn.is_empty(),
        "setup: CreateRole({ROLE:?}) reports no Arn: {body}"
    );
    arn
}

/// `iam:PutRolePolicy`, which is the only place the handlers are granted the invalidation —
/// scoped to the distribution's own ARN, the one CloudFront handed back.
async fn grant_invalidation(router: &MultiServiceRouter, distribution_arn: &str) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [INVALIDATE_ACTION],
            "Resource": distribution_arn,
        }],
    })
    .to_string();
    let (status, body) = query(
        router,
        "iam",
        IAM_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", ROLE_POLICY),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: PutRolePolicy({ROLE:?}) must answer 200, got {status} with {body}"
    );
}

/// The estate that turns the handler SOURCE into a deployment package this emulator can run,
/// one function per row, each running as the role IAM minted above — named by the literal ARN,
/// so nothing about the role, its policy or any grant is declared here.
fn handler_estate(distribution: &str, role_arn: &str) -> String {
    let mut resources = Map::new();
    for row in ROWS {
        resources.insert(
            format!("Function{}", row.tag.replace('-', "")),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function_of(row),
                    "Runtime": "python3.12",
                    "Handler": "index.lambda_handler",
                    "Role": role_arn,
                    "Timeout": 30,
                    "Code": {
                        "ZipFile": INVALIDATING_HANDLER
                            .replace("__DISTRIBUTION__", distribution)
                            .replace("__TAG__", row.tag),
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

/// `lambda:AddPermission` for the EventBridge principal on `function`, scoped as `source_arn`
/// states it — `None` for the unscoped statement.
async fn add_permission(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    statement_id: &str,
    source_arn: Option<&str>,
) {
    let mut document = json!({
        "StatementId": statement_id,
        "Action": INVOKE_ACTION,
        "Principal": EVENTS_PRINCIPAL,
    });
    if let Some(source_arn) = source_arn {
        document["SourceArn"] = json!(source_arn);
    }
    let (status, body) = lambda(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        &document.to_string(),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission({function:?}) must answer 201, got {status} with {body}"
    );
}

/// Every path CloudFront holds an invalidation for on `distribution`, through the ONE reading
/// of that wire this test target has ([`invalidations`], which lists the ids and reads each
/// batch back) — which is where an invalidation has to exist for a client to see it.
async fn invalidated_paths(
    router: &MultiServiceRouter,
    case: &str,
    distribution: &str,
) -> BTreeSet<String> {
    invalidations(router, case, distribution)
        .await
        .into_iter()
        .flat_map(|held| held.paths)
        .collect()
}

/// Wait until every path of `wanted` is invalidated on `distribution`, answering what was held
/// when the wait ended — the paths themselves, never how long they took.
///
/// What it answers is also the FENCE the uncovered rows are read at: a set holding every path
/// the covered targets owe is a set read after this event's fan-out ran.
async fn awaiting_paths(
    router: &MultiServiceRouter,
    case: &str,
    distribution: &str,
    wanted: &BTreeSet<String>,
) -> BTreeSet<String> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let held = invalidated_paths(router, case, distribution).await;
        if wanted.iter().all(|path| held.contains(path)) || Instant::now() >= deadline {
            return held;
        }
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The path a row's handler invalidates for the key `key`.
fn path_of(row: &Row, key: &str) -> String {
    format!("/{}/{key}", row.tag)
}

/// RULE: one published object event reaches exactly the function targets whose own
/// resource-based policy carries a statement COVERING the delivering rule, and a grant widened
/// afterwards admits the next write and not the one already withheld.
#[tokio::test]
async fn the_grant_scope_decides_which_function_targets_run() {
    let router = build_router();
    create_event_bridge_bucket(&router).await;
    let (distribution, distribution_arn) = create_distribution(&router).await;
    let role_arn = create_execution_role(&router).await;
    grant_invalidation(&router, &distribution_arn).await;
    deployed(&router, STACK, &handler_estate(&distribution, &role_arn)).await;
    for row in ROWS {
        wait_until_active(&router, &function_of(row)).await;
    }

    // ONE rule over this bucket's creations, matched on the bucket the event's own detail
    // names, and ONE target per row.
    let pattern = json!({
        "source": [S3_SOURCE],
        "detail-type": [OBJECT_CREATED],
        "detail": { "bucket": { "name": [BUCKET] } },
    })
    .to_string();
    let ruled = events(
        &router,
        "PutRule",
        &json!({ "Name": RULE, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    let rule_arn = ruled["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: PutRule reports no RuleArn: {ruled}"))
        .to_string();
    let another_rule_arn =
        rule_arn.replace(&format!("rule/{RULE}"), &format!("rule/{ANOTHER_RULE}"));
    assert_ne!(
        another_rule_arn, rule_arn,
        "setup: the non-covering grant must name a rule other than {RULE:?}, got \
         {another_rule_arn}"
    );

    let mut targets = Vec::new();
    for row in ROWS {
        targets.push(json!({
            "Id": row.target_id,
            "Arn": function_arn(&router, &function_of(row)).await,
        }));
    }
    let wired = events(
        &router,
        "PutTargets",
        &json!({ "Rule": RULE, "Targets": targets }),
    )
    .await;
    assert_eq!(
        wired["FailedEntryCount"],
        json!(0),
        "setup: every target must be accepted, got {wired}"
    );

    // The grant each row's target carries while the first write is published.
    for row in ROWS {
        let function = function_of(row);
        match row.grant {
            Grant::None => {}
            Grant::AnotherRule => {
                add_permission(
                    &router,
                    row.case,
                    &function,
                    "events-invoke-another-rule",
                    Some(&another_rule_arn),
                )
                .await;
            }
            Grant::ThisRule => {
                add_permission(
                    &router,
                    row.case,
                    &function,
                    "events-invoke-this-rule",
                    Some(&rule_arn),
                )
                .await;
            }
            Grant::Unscoped => {
                add_permission(&router, row.case, &function, "events-invoke-any-rule", None).await;
            }
        }
    }

    put_object(&router, FIRST_KEY).await;

    // The FENCE both halves are read at: the paths the COVERED targets owe for this event. A
    // set holding every one of them is a set read after this event's fan-out ran, so a target
    // that left nothing in it was not handed the event rather than merely slower — and the
    // second wave below re-reads the same absence once a LATER event has been delivered, which
    // is what would catch a delivery that arrived after this fence.
    let admitted: BTreeSet<String> = ROWS
        .iter()
        .filter(|row| row.admitted)
        .map(|row| path_of(row, FIRST_KEY))
        .collect();
    let held = awaiting_paths(&router, "the first write", &distribution, &admitted).await;
    for row in ROWS {
        let path = path_of(row, FIRST_KEY);
        if row.admitted {
            assert!(
                held.contains(&path),
                "case {:?}: the grant covers this rule, so the handover must run this target \
                 and leave {path:?} invalidated; CloudFront holds {held:?}",
                row.case
            );
        } else {
            assert!(
                !held.contains(&path),
                "case {:?}: no statement of this target covers the delivering rule, so nothing \
                 may invalidate {path:?}; CloudFront holds {held:?}",
                row.case
            );
        }
    }

    // The REPAIR, on the row that carried no statement at all: the grant is widened to cover
    // this rule, and nothing else about the chain is touched.
    let repaired = ROWS
        .iter()
        .find(|row| row.grant == Grant::None)
        .expect("the table carries a row with no statement");
    add_permission(
        &router,
        repaired.case,
        &function_of(repaired),
        "events-invoke-this-rule",
        Some(&rule_arn),
    )
    .await;

    put_object(&router, SECOND_KEY).await;
    let wanted: BTreeSet<String> = ROWS
        .iter()
        .filter(|row| row.admitted || row.grant == Grant::None)
        .map(|row| path_of(row, SECOND_KEY))
        .collect();
    let held = awaiting_paths(&router, "the second write", &distribution, &wanted).await;
    // Every target the second event is covered on ran for it: the two whose grant already
    // covered this rule, and the repaired one.
    for row in ROWS.iter().filter(|row| row.admitted) {
        let path = path_of(row, SECOND_KEY);
        assert!(
            held.contains(&path),
            "case {:?}: this target's grant still covers the rule, so the second write must \
             leave {path:?} invalidated too; CloudFront holds {held:?}",
            row.case
        );
    }
    assert!(
        held.contains(&path_of(repaired, SECOND_KEY)),
        "case {:?}: the widened grant covers this rule, so the NEXT write must run this target \
         and leave {:?} invalidated; CloudFront holds {held:?}",
        repaired.case,
        path_of(repaired, SECOND_KEY)
    );
    // The write made while that target carried no statement is not delivered by the repair.
    assert!(
        !held.contains(&path_of(repaired, FIRST_KEY)),
        "case {:?}: the repair must not deliver the event published before it, so {:?} must \
         still be absent; CloudFront holds {held:?}",
        repaired.case,
        path_of(repaired, FIRST_KEY)
    );
    // The row whose statement names another rule is still covered by nothing, for either write.
    let uncovered = ROWS
        .iter()
        .find(|row| row.grant == Grant::AnotherRule)
        .expect("the table carries a row scoped to another rule");
    for key in [FIRST_KEY, SECOND_KEY] {
        let path = path_of(uncovered, key);
        assert!(
            !held.contains(&path),
            "case {:?}: a statement scoped to another rule covers no delivery of {RULE:?}, so \
             {path:?} must be absent; CloudFront holds {held:?}",
            uncovered.case
        );
    }
}
