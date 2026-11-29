// SPDX-License-Identifier: CC0-1.0

//! The S3 `Object Created` -> EventBridge -> Lambda -> `CreateInvalidation` chain, wired by hand
//! through the public APIs against the emulator a client STARTS: the built binary, on its own
//! port, with request authentication on, reached over TLS with SigV4-signed calls.
//!
//! RULE: a write into a bucket whose notification configuration carries an
//! `EventBridgeConfiguration` ("enables delivery of events to Amazon EventBridge",
//! `NotificationConfiguration$EventBridgeConfiguration`) publishes an `aws.s3` event whose
//! `detail-type` is `Object Created`, whose envelope lists the bucket's own ARN under
//! `resources` and whose `detail.object.key` is the written key; every ENABLED rule whose
//! `EventPattern` matches that envelope hands it to each of its targets, and a Lambda function
//! target is handed it only while that FUNCTION's own resource-based policy admits
//! `events.amazonaws.com` the `lambda:InvokeFunction` of the rule the handover is made for
//! ("for Lambda functions … EventBridge relies on resource-based policies", `PutTargets`). Each
//! hop is decided from the state its service holds AT THE INSTANT the event is published, so a
//! fault corrected afterwards withholds the event published while it stood and admits the next
//! one, with nothing re-delivered. Whatever the running handler then does is the called
//! service's own state: a `CreateInvalidation` it submits (`POST
//! /2020-05-31/distribution/{DistributionId}/invalidation`, 201, output `Invalidation`) is what
//! `ListInvalidations` reports and `GetInvalidation` reads back under the same `Id`, carrying the
//! batch's own `Paths` and a `Status` that is `InProgress` until the batch has finished and
//! `Completed` after ("when the invalidation batch is finished, the status is `Completed`",
//! `smithy_query(query="shape",shape="Invalidation")`).
//!
//! Only a cross-service suite can state this: the object and the notification configuration are
//! Amazon S3's, the pattern match and the handover EventBridge's, the resource-based policy, the
//! handler and its runtime Lambda's, the execution role and its grant IAM's, the stack
//! CloudFormation's, and the invalidation CloudFront's.
//!
//! Every sibling suite of this chain drives a router assembled inside the test process, with
//! authentication off, on a runtime the test chose: [`super::s3_object_created_invalidates_the_distribution_edge`]
//! pins the chain with a permitted and an un-permitted target of one rule, and
//! [`super::s3_eventbridge_pipeline_repair_delivers_the_next_event`] pins what a repair applied
//! to a live chain does to the events on either side of it. The emulator a client RUNS is a
//! different configuration of the same code: the credentials are verified, every call arrives
//! over its own TLS connection, the publication, the handover and the handler's run all happen on
//! the binary's own multi-thread runtime, and one process serves the write, the match, the
//! invocation and the invalidation. This suite is the one that pins the chain THERE, so a chain
//! that holds in process and not on the started emulator is a failure a test reports rather than
//! one only a client sees. Each assertion quotes the emulator's own log, which is where a
//! handover that was withheld says so.
//!
//! The rows differ along what the rule generalises over: WHICH hop is broken and then repaired —
//! the function's own resource-based policy (no statement at all) and the rule's `EventPattern`
//! (scoped to another bucket's ARN) — and, with it, the FORM of the written key, which is what
//! the invalidated path is made of (a key under a prefix, and a deeply nested key carrying dots
//! and dashes). Each row carries its own control: the key written while the fault stood, which
//! must still be invalidated by nothing once the repair has carried the next event.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, Started, REGION};
use crate::query_wire::{element, elements};

/// CloudFront's API version, which every route of it is under.
const API_VERSION: &str = "2020-05-31";

/// The account this emulator serves, which the execution role's grant names the distribution of.
const ACCOUNT: &str = "000000000000";

/// Where Lambda's function routes are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The S3 document namespace a notification configuration is written in.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `source` and `detail-type` of the event a write into an EventBridge-enabled bucket
/// publishes, which is what each row's rule matches on.
const S3_SOURCE: &str = "aws.s3";
const OBJECT_CREATED: &str = "Object Created";

/// The service principal EventBridge hands a function target over as, and the action a grant for
/// it has to name.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The two `Status` values an invalidation is reported under: the transient one a batch that has
/// not finished carries, and the terminal one the model's own documentation names.
const IN_PROGRESS: &str = "InProgress";
const COMPLETED: &str = "Completed";

/// The stack that leaves behind the execution role and both rows' functions, and the bucket ARN
/// no bucket of this suite has — what a row's broken pattern is scoped to.
const STACK: &str = "xsvc-started-object-created-invalidation";
const ANOTHER_BUCKET: &str = "started-object-created-some-other-bucket";

/// How long the chain's observable end is waited for, how long the half that must observe
/// NOTHING keeps looking before concluding nothing came, and how often either looks again.
///
/// Generous: no row measures a deadline, only the outcome. The quiet window rests on the
/// re-check at the end of each row as well — an invalidation that arrived late would be found by
/// it — so neither half of a row depends on how fast this host runs.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const QUIET_BUDGET: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// The handler every function here runs: it reads the written key out of the event it was handed
/// and submits an invalidation for the path it makes of it, through the AWS SDK the managed
/// runtime supplies. The event's own `id` is the batch's `CallerReference`, so the invalidation a
/// row reads back is the one the event it published drove.
const INVALIDATING_HANDLER: &str = r#"
import boto3

DISTRIBUTION = "__DISTRIBUTION__"

CLIENT = boto3.client("cloudfront")


def lambda_handler(event, context):
    key = event["detail"]["object"]["key"]
    submitted = CLIENT.create_invalidation(
        DistributionId=DISTRIBUTION,
        InvalidationBatch={
            "Paths": {"Quantity": 1, "Items": ["/" + key]},
            "CallerReference": event["id"],
        },
    )
    return {"invalidation": submitted["Invalidation"]["Id"]}
"#;

/// The ARN of a bucket, which is what an `aws.s3` event's envelope lists under `resources`.
fn bucket_arn(bucket: &str) -> String {
    format!("arn:aws:s3:::{bucket}")
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200, parsed.
fn events(
    emulator: &Started,
    case: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, answered) = emulator.rpc(
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} with {answered}"
    );
    serde_json::from_str(&answered).unwrap_or(serde_json::Value::Null)
}

/// One Lambda call (`restJson1`), answered with its status and the parsed body.
fn lambda(
    emulator: &Started,
    method: &str,
    uri: &str,
    body: Option<&serde_json::Value>,
) -> (u16, serde_json::Value) {
    let payload = body
        .map(|body| body.to_string().into_bytes())
        .unwrap_or_default();
    let (status, answered) = emulator.call(
        "lambda",
        method,
        uri,
        &[("content-type", "application/json")],
        payload,
    );
    (
        status,
        serde_json::from_str(&answered).unwrap_or(serde_json::Value::String(answered)),
    )
}

/// The bucket every row writes into, with EventBridge delivery enabled on it.
fn create_event_bridge_bucket(emulator: &Started, case: &str, bucket: &str) {
    let (status, body) = emulator.s3("PUT", &format!("/{bucket}"), "");
    assert_eq!(
        status, 200,
        "case {case:?}: CreateBucket({bucket:?}) must succeed, got {status} with {body}"
    );
    let configuration = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\">\
         <EventBridgeConfiguration></EventBridgeConfiguration>\
         </NotificationConfiguration>"
    );
    let (status, body) = emulator.call(
        "s3",
        "PUT",
        &format!("/{bucket}?notification"),
        &[("content-type", "application/xml")],
        configuration.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: PutBucketNotificationConfiguration({bucket:?}) must succeed, got \
         {status} with {body}"
    );
}

/// The distribution every row's handler invalidates, answering its id.
fn create_distribution(emulator: &Started, origin_bucket: &str) -> String {
    let configuration = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>started-object-created-invalidation</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>origin-bucket</Id>\
         <DomainName>{origin_bucket}.s3.{REGION}.amazonaws.com</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>origin-bucket</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <ForwardedValues><QueryString>false</QueryString>\
         <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
         <MinTTL>0</MinTTL>\
         </DefaultCacheBehavior>\
         <Comment>the distribution an object event invalidates</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    );
    let (status, body) = emulator.call(
        "cloudfront",
        "POST",
        &format!("/{API_VERSION}/distribution"),
        &[("content-type", "application/xml")],
        configuration.into_bytes(),
    );
    assert_eq!(
        status, 201,
        "setup: CreateDistribution must answer 201, got {status} with {body}"
    );
    let id = element(&body, "Id");
    assert!(
        !id.is_empty(),
        "setup: the created distribution reports no Id: {body}"
    );
    id
}

/// The stack both rows' functions come of: the execution role, trusted by Lambda and granted the
/// invalidation action on THIS distribution's ARN — the resource the handler's own call is judged
/// against — and one function per row, each running the inline handler that CloudFormation
/// archives into its deployment package.
fn chain_stack(distribution: &str) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "InvalidatorRole".to_string(),
        json!({
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {"Service": "lambda.amazonaws.com"},
                        "Action": "sts:AssumeRole",
                    }],
                },
                "Policies": [{
                    "PolicyName": "invalidate-the-distribution",
                    "PolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": ["cloudfront:CreateInvalidation"],
                            "Resource": format!(
                                "arn:aws:cloudfront::{ACCOUNT}:distribution/{distribution}"
                            ),
                        }],
                    },
                }],
            },
        }),
    );
    for (index, row) in ROWS.iter().enumerate() {
        resources.insert(
            format!("Invalidator{index}"),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": row.function,
                    "Runtime": "python3.12",
                    "Handler": "index.lambda_handler",
                    "Role": {"Fn::GetAtt": ["InvalidatorRole", "Arn"]},
                    "Timeout": 30,
                    "Code": {
                        "ZipFile": INVALIDATING_HANDLER
                            .replace("__DISTRIBUTION__", distribution),
                    },
                },
            }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": serde_json::Value::Object(resources),
    })
    .to_string()
}

/// The ARN Lambda holds for `name`, read back from the service rather than built here, once it
/// reports the function `Active` — the state an invocation needs. The span a created function
/// spends coming up is that service's own, so nothing here sleeps a fixed span on its behalf.
fn active_function_arn(emulator: &Started, case: &str, name: &str) -> String {
    let giving_up_at = Instant::now() + DELIVERY_BUDGET;
    loop {
        let (status, body) = lambda(emulator, "GET", &format!("{FUNCTIONS_URI}/{name}"), None);
        assert_eq!(
            status, 200,
            "case {case:?}: GetFunction({name:?}) must answer 200, got {status} with {body}"
        );
        let configuration = body["Configuration"].clone();
        if configuration["State"].as_str() == Some("Active") {
            return configuration["FunctionArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: GetFunction({name:?}) reports no ARN: {body}")
                })
                .to_string();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the function {name:?} must reach Active, last reported {body}"
        );
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// `lambda:AddPermission` for the EventBridge service principal, scoped by `SourceArn` to the
/// deliveries of `rule_arn` — the statement a rule's handover to a function target needs.
fn grant_events_invoke(emulator: &Started, case: &str, function: &str, rule_arn: &str) {
    let (status, body) = lambda(
        emulator,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/policy"),
        Some(&json!({
            "StatementId": "events-invoke",
            "Action": INVOKE_ACTION,
            "Principal": EVENTS_PRINCIPAL,
            "SourceArn": rule_arn,
        })),
    );
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission({function:?}) must answer 201, got {status} with {body}"
    );
}

/// Every invalidation CloudFront holds for `distribution`, as the `Status` and the paths its
/// batch named keyed by the batch's own `CallerReference` — read through the service's own
/// `ListInvalidations` and `GetInvalidation`, which is where an invalidation has to exist.
fn invalidations(
    emulator: &Started,
    distribution: &str,
) -> BTreeMap<String, (String, Vec<String>)> {
    let (status, listed) = emulator.call(
        "cloudfront",
        "GET",
        &format!("/{API_VERSION}/distribution/{distribution}/invalidation"),
        &[],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "ListInvalidations({distribution}) must answer 200, got {status} with {listed}"
    );
    let mut held = BTreeMap::new();
    for id in elements(&listed, "Id") {
        let (status, read) = emulator.call(
            "cloudfront",
            "GET",
            &format!("/{API_VERSION}/distribution/{distribution}/invalidation/{id}"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "GetInvalidation({id}) must answer 200, got {status} with {read}"
        );
        held.insert(
            element(&read, "CallerReference"),
            (element(&read, "Status"), elements(&read, "Path")),
        );
    }
    held
}

/// Look for an invalidation of `distribution` whose batch names exactly `[path]` for as long as
/// `within`, answering its `Status` as soon as one is held — and `None` when none ever is.
fn invalidation_for(
    emulator: &Started,
    distribution: &str,
    path: &str,
    within: Duration,
) -> Option<String> {
    let wanted = vec![path.to_string()];
    let giving_up_at = Instant::now() + within;
    loop {
        let found = invalidations(emulator, distribution)
            .into_values()
            .find(|(_status, paths)| *paths == wanted)
            .map(|(status, _paths)| status);
        if found.is_some() {
            return found;
        }
        if Instant::now() >= giving_up_at {
            return None;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Which hop of the chain a row breaks and then repairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The function carries no resource-based statement for the EventBridge principal, so the
    /// rule's handover is withheld by the function's own policy; the repair is `AddPermission`.
    NoInvokeGrant,
    /// The rule's pattern names ANOTHER bucket's ARN under `resources`, so this bucket's event
    /// matches nothing; the repair is a `PutRule` carrying the bucket's own ARN.
    PatternNamesAnotherBucket,
}

/// One row: the bucket, the rule and the function it drives, the fault it repairs, and the keys
/// written on either side of the repair.
struct Row {
    case: &'static str,
    bucket: &'static str,
    rule: &'static str,
    function: &'static str,
    /// The key written BEFORE the repair, whose event the broken chain must withhold, and the
    /// one written after it, whose event the repaired chain must carry — differing in FORM,
    /// which is what the invalidated path is made of.
    before: &'static str,
    after: &'static str,
    fault: Fault,
}

const ROWS: &[Row] = &[
    Row {
        case: "the target function's resource policy withholds the EventBridge principal",
        bucket: "started-object-created-no-grant",
        rule: "started-object-created-no-grant-rule",
        function: "started-object-created-no-grant-invalidator",
        before: "no-permission/object.txt",
        after: "with-permission/object.txt",
        fault: Fault::NoInvokeGrant,
    },
    Row {
        case: "the rule's pattern names another bucket's ARN",
        bucket: "started-object-created-wrong-arn",
        rule: "started-object-created-wrong-arn-rule",
        function: "started-object-created-wrong-arn-invalidator",
        before: "wrong-arn/edge/app.bundle-v1.min.js",
        after: "correct-arn/edge/assets/app.bundle-v2.min.js",
        fault: Fault::PatternNamesAnotherBucket,
    },
];

/// The whole chain on the emulator a client starts: a write into an EventBridge-enabled bucket
/// drives the matched rule's permitted Lambda target, whose `CreateInvalidation` is CloudFront's
/// own invalidation — and the hop a row leaves broken withholds the write made while it stood.
#[test]
fn an_object_event_invalidates_through_the_emulator_a_client_starts() {
    let emulator = Started::start();

    for row in ROWS {
        create_event_bridge_bucket(&emulator, row.case, row.bucket);
    }
    let distribution = create_distribution(&emulator, ROWS[0].bucket);
    deployed(
        &emulator,
        "the chain's role and functions",
        STACK,
        &chain_stack(&distribution),
    );

    for row in ROWS {
        let case = row.case;
        let function_arn = active_function_arn(&emulator, case, row.function);
        let matched_arn = bucket_arn(row.bucket);
        let pattern = |resource: &str| {
            json!({
                "source": [S3_SOURCE],
                "detail-type": [OBJECT_CREATED],
                "resources": [resource],
            })
            .to_string()
        };

        // The chain as the row leaves it BROKEN: the rule, its target, and the grant the row
        // whose fault is elsewhere carries from the start.
        let broken_resource = if row.fault == Fault::PatternNamesAnotherBucket {
            bucket_arn(ANOTHER_BUCKET)
        } else {
            matched_arn.clone()
        };
        let ruled = events(
            &emulator,
            case,
            "PutRule",
            &json!({
                "Name": row.rule,
                "EventPattern": pattern(&broken_resource),
                "State": "ENABLED",
            }),
        );
        let rule_arn = ruled["RuleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: PutRule reports no RuleArn: {ruled}"))
            .to_string();
        let wired = events(
            &emulator,
            case,
            "PutTargets",
            &json!({
                "Rule": row.rule,
                "Targets": [{"Id": "invalidator", "Arn": function_arn}],
            }),
        );
        assert_eq!(
            wired["FailedEntryCount"],
            json!(0),
            "case {case:?}: the target must be accepted, got {wired}"
        );
        if row.fault != Fault::NoInvokeGrant {
            grant_events_invoke(&emulator, case, row.function, &rule_arn);
        }

        // The write made while the fault stands reaches no handler, so nothing is invalidated
        // for it. This window is a BOUND on the wait, not a measurement: a delivery that
        // arrived after it would still be caught by the re-check at the end of the row, which
        // is why that re-check has to stay.
        let (status, body) = emulator.s3(
            "PUT",
            &format!("/{}/{}", row.bucket, row.before),
            "the object written while the chain is broken",
        );
        assert_eq!(
            status, 200,
            "case {case:?}: PutObject({:?}) must succeed, got {status} with {body}",
            row.before
        );
        let withheld_path = format!("/{}", row.before);
        let withheld = invalidation_for(&emulator, &distribution, &withheld_path, QUIET_BUDGET);
        assert_eq!(
            withheld, None,
            "case {case:?}: the chain is broken, so the write of {:?} must invalidate nothing, \
             got {withheld:?}; the emulator's log:\n{}",
            row.before,
            emulator.log()
        );

        // The repair, which touches ONLY the hop the row broke.
        match row.fault {
            Fault::NoInvokeGrant => {
                grant_events_invoke(&emulator, case, row.function, &rule_arn);
            }
            Fault::PatternNamesAnotherBucket => {
                events(
                    &emulator,
                    case,
                    "PutRule",
                    &json!({
                        "Name": row.rule,
                        "EventPattern": pattern(&matched_arn),
                        "State": "ENABLED",
                    }),
                );
            }
        }

        // BACKED: the invalidation is CloudFront's own record, read through CloudFront's own API
        // rather than out of anything the handler said.
        let (status, body) = emulator.s3(
            "PUT",
            &format!("/{}/{}", row.bucket, row.after),
            "the object whose event the repaired chain carries",
        );
        assert_eq!(
            status, 200,
            "case {case:?}: PutObject({:?}) must succeed, got {status} with {body}",
            row.after
        );
        let wanted = format!("/{}", row.after);
        let reported = invalidation_for(&emulator, &distribution, &wanted, DELIVERY_BUDGET)
            .unwrap_or_else(|| {
                // What each hop of this chain holds, so a failure here names WHICH hop withheld
                // the event rather than only that the effect is absent: the function's own
                // policy, the rule and its targets, the invalidations CloudFront does hold, what
                // the handler logged, and what the emulator itself reported.
                let (_status, policy) = lambda(
                    &emulator,
                    "GET",
                    &format!("{FUNCTIONS_URI}/{}/policy", row.function),
                    None,
                );
                let targets =
                    events(&emulator, case, "ListTargetsByRule", &json!({"Rule": row.rule}));
                let described =
                    events(&emulator, case, "DescribeRule", &json!({"Name": row.rule}));
                panic!(
                    "case {case:?}: the repaired chain must invalidate {wanted:?} for the write \
                     of {:?}, got none.\nthe function's policy: {policy}\nthe rule: \
                     {described}\nits targets: {targets}\nthe invalidations held: {:?}\n{}\nthe \
                     emulator's log:\n{}",
                    row.after,
                    invalidations(&emulator, &distribution),
                    emulator.logged(row.function),
                    emulator.log()
                )
            });
        assert!(
            reported == IN_PROGRESS || reported == COMPLETED,
            "case {case:?}: the invalidation of {wanted:?} must report {IN_PROGRESS} or \
             {COMPLETED}, got {reported:?}"
        );

        // The withheld event is not re-delivered by the repair: what it would have invalidated
        // is still absent.
        let still = invalidation_for(&emulator, &distribution, &withheld_path, Duration::ZERO);
        assert_eq!(
            still, None,
            "case {case:?}: the repair must not re-deliver the event published before it, got \
             {still:?}"
        );
    }
}
