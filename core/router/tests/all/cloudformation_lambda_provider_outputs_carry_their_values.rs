// SPDX-License-Identifier: CC0-1.0

//! What a client reads back from a stack whose values come from a LAMBDA-BACKED custom resource:
//! the deployment settles on the provider's answer, and every `Outputs` entry of the settled
//! stack carries its value.
//!
//! RULE under test: **a custom resource whose `ServiceToken` names an AWS Lambda function is held
//! until that function PUTs its answer to the request's `ResponseURL`, and a `SUCCESS` answer
//! takes the stack to `CREATE_COMPLETE` with the answer's `PhysicalResourceId` recorded for the
//! resource and its `Data` readable through `Fn::GetAtt`; `DescribeStacks` then reports ONE
//! `Output` per declared output, each carrying its `OutputKey` AND the `OutputValue` the declared
//! expression resolved to — plus the `Description` and `ExportName` the declaration states, and
//! neither where it states none — so the `{OutputKey: OutputValue}` mapping every client builds
//! over the whole list has a value for every key.**
//!
//! Why it matters: a stack's outputs are the hand-off between a deployment and everything
//! downstream of it, and a Lambda-backed provider is where a stack's values come from whenever the
//! template's own resource types are not enough (which is what every CDK and SAM custom-resource
//! construct emits). An entry reported with a key and no value is not a missing value a caller can
//! route around: a client indexing the documented member raises instead, so nothing downstream of
//! the deploy can be wired up at all.
//!
//! Three crates have to agree for the rule to hold, which is why the suite lives here:
//! CloudFormation sends the lifecycle request, holds the resource until the answer lands and
//! resolves the outputs, AWS Lambda RUNS the provider that answers, and Amazon SQS owns the queue
//! the template declares beside it — the resource whose own identity the stack publishes, and the
//! only service that can say the published address really addresses something.
//!
//! The rows differ along what the rule generalises over: how the custom resource's type is spelled
//! (an author's own `Custom::<Name>` and the generic `AWS::CloudFormation::CustomResource`), how
//! many `Data` entries the provider publishes and what they carry (a plain word, and a sentence
//! with punctuation and `<markup>` the XML envelope has to escape), what each output's `Value` is
//! declared as (the provider's `Data`, a `Ref` to the provider's own resource, a `Ref` and an
//! `Fn::GetAtt` on the queue, and an `Fn::Join` mixing a provider value with a resource value), and
//! whether the declaration carries a `Description` and an `Export`.
//!
//! What this suite does NOT repeat: the invariant every entry is held to is
//! `cloudformation_completed_stack_output_values`' own
//! ([`outputs_of_a_completed_stack`]), the deploy-and-settle poll is that module's
//! [`completed_stack`], the Amazon SQS caller is `sns_sqs_pipeline_absent_queue_refusal`'s
//! [`sqs_ok`], and the whole provider-request/answer protocol — the request's members, its
//! pre-signed URL, and the `Delete` a teardown re-issues — is
//! `cloudformation_custom_resource_lifecycle_signals`'. What is here and nowhere else is the
//! invariant applied to a stack whose published values are the ones a PROVIDER answered with.
//!
//! Nothing here sleeps a span on a service's behalf: the only wait is the poll for the stack's
//! settled status that `completed_stack` performs, which waits for the CONDITION under a deadline
//! far longer than the spans this emulator gives these transitions, so a loaded host cannot decide
//! a row.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_completed_stack_output_values::{
    cloudformation, completed_stack, emulator, outputs_of_a_completed_stack, ACCOUNT, REGION,
};
use crate::query_wire::{block_of, pairs_of, physical_ids_of};
use crate::sns_sqs_pipeline_absent_queue_refusal::sqs_ok;

/// The logical ids every row declares: the provider function, the role it runs as, the queue whose
/// identity the stack publishes, and the custom resource the provider backs.
const PROVIDER_ROLE: &str = "ProviderRole";
const PROVIDER: &str = "Provider";
const QUEUE: &str = "Queue";
const CUSTOM: &str = "Thing";

/// The output keys every row declares beside one per published `Data` member: the id the provider
/// minted, the queue's own address and ARN, and one value JOINED out of a provider value and a
/// resource value.
const PHYSICAL_ID_OUTPUT: &str = "ThingPhysicalId";
const QUEUE_URL_OUTPUT: &str = "QueueUrl";
const QUEUE_ARN_OUTPUT: &str = "QueueArn";
const SUMMARY_OUTPUT: &str = "Summary";

/// The separator the joined output is declared with.
const JOIN_SEPARATOR: &str = "|";

/// The `Description` the exporting row declares beside its value, and the suffix it exports that
/// value under.
const DECLARED_DESCRIPTION: &str = "the ARN the deployed queue is addressed by";
const EXPORT_SUFFIX: &str = "-queue-arn";

/// How long one invocation is given, as the provider's own `Timeout`: well past what a run needs on
/// any host, because what is under test is the answer and not how fast an interpreter reaches it.
const PROVIDER_TIMEOUT: u64 = 120;

/// The provider, written the way AWS documents one: it answers the request it was sent at that
/// request's own `ResponseURL`, with the HTTP client the managed runtime carries, reporting
/// `SUCCESS`, a `PhysicalResourceId` it mints from what its declaration gave it, and the `Data` its
/// declaration asked it to publish.
const PROVIDER_SOURCE: &str = r#"
import json
import urllib.request


def handler(event, context):
    properties = event["ResourceProperties"]
    physical = event.get("PhysicalResourceId") or (
        properties["IdPrefix"] + event["LogicalResourceId"]
    )
    answer = {
        "Status": "SUCCESS",
        "PhysicalResourceId": physical,
        "StackId": event["StackId"],
        "RequestId": event["RequestId"],
        "LogicalResourceId": event["LogicalResourceId"],
        "Data": json.loads(properties["Published"]),
    }
    request = urllib.request.Request(
        event["ResponseURL"],
        data=json.dumps(answer).encode("utf-8"),
        headers={"content-type": ""},
        method="PUT",
    )
    with urllib.request.urlopen(request) as answered:
        answered.read()
    return {}
"#;

/// One row: how the custom resource's type is spelled, the prefix its provider mints its id under,
/// the `Data` that provider publishes, the queue the stack declares beside it, and whether the
/// declaration carries a `Description` and an `Export`.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue_name: &'static str,
    resource_type: &'static str,
    id_prefix: &'static str,
    /// The `Data` members the provider's answer carries, each read back through an `Fn::GetAtt` of
    /// its own.
    published: &'static [(&'static str, &'static str)],
    exported: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an author's own Custom::<Name>, publishing two Data entries, one exported output",
        stack: "provider-outputs-authored",
        queue_name: "provider-outputs-authored-queue",
        resource_type: "Custom::Echo",
        id_prefix: "authored-echo-",
        published: &[
            ("Echo", "the value this deployment asked to have echoed"),
            ("Note", "a sentence with punctuation, an & and <markup> in it"),
        ],
        exported: true,
    },
    Row {
        case: "the generic AWS::CloudFormation::CustomResource, one Data entry, nothing exported",
        stack: "provider-outputs-generic",
        queue_name: "provider-outputs-generic-queue",
        resource_type: "AWS::CloudFormation::CustomResource",
        id_prefix: "generic-echo-",
        published: &[("Echo", "generic")],
        exported: false,
    },
];

/// The output key a row reads the `Data` member `key` back through.
fn echoed_output(key: &str) -> String {
    format!("Echoed{key}")
}

/// The name a row exports its queue's ARN under.
fn export_name(row: &Row) -> String {
    format!("{}{EXPORT_SUFFIX}", row.stack)
}

/// The template one row deploys: the execution role the provider runs as, the provider itself, the
/// queue whose identity the stack publishes, the custom resource the provider backs, and one output
/// per value a client reads the deployment by.
fn template(row: &Row) -> String {
    let published: Map<String, Value> = row
        .published
        .iter()
        .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
        .collect();

    let mut outputs = Map::new();
    for (key, _) in row.published {
        outputs.insert(
            echoed_output(key),
            json!({ "Value": { "Fn::GetAtt": [CUSTOM, key] } }),
        );
    }
    outputs.insert(
        PHYSICAL_ID_OUTPUT.to_string(),
        json!({ "Value": { "Ref": CUSTOM } }),
    );
    outputs.insert(
        QUEUE_URL_OUTPUT.to_string(),
        json!({ "Value": { "Ref": QUEUE } }),
    );
    let mut queue_arn = Map::new();
    queue_arn.insert(
        "Value".to_string(),
        json!({ "Fn::GetAtt": [QUEUE, "Arn"] }),
    );
    if row.exported {
        queue_arn.insert(
            "Description".to_string(),
            Value::String(DECLARED_DESCRIPTION.to_string()),
        );
        queue_arn.insert(
            "Export".to_string(),
            json!({ "Name": export_name(row) }),
        );
    }
    outputs.insert(QUEUE_ARN_OUTPUT.to_string(), Value::Object(queue_arn));
    let (first_key, _) = row.published[0];
    outputs.insert(
        SUMMARY_OUTPUT.to_string(),
        json!({
            "Value": {
                "Fn::Join": [
                    JOIN_SEPARATOR,
                    [
                        { "Fn::GetAtt": [CUSTOM, first_key] },
                        { "Fn::GetAtt": [QUEUE, "QueueName"] },
                    ],
                ],
            },
        }),
    );

    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            PROVIDER_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Action": "sts:AssumeRole",
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                        }],
                    },
                },
            },
            PROVIDER: {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Code": { "ZipFile": PROVIDER_SOURCE },
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": [PROVIDER_ROLE, "Arn"] },
                    "Runtime": "python3.12",
                    "Timeout": PROVIDER_TIMEOUT,
                },
            },
            QUEUE: {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": row.queue_name },
            },
            CUSTOM: {
                "Type": row.resource_type,
                "Properties": {
                    "ServiceToken": { "Fn::GetAtt": [PROVIDER, "Arn"] },
                    "IdPrefix": row.id_prefix,
                    "Published": Value::Object(published).to_string(),
                },
            },
        },
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// The address Amazon SQS itself gives the queue the row declares — which is also what says the
/// queue the stack published an address for really exists in the service that owns it.
async fn queue_url(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answered = sqs_ok(router, case, "GetQueueUrl", &json!({ "QueueName": name })).await;
    answered["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: GetQueueUrl({name:?}) must answer the queue's URL, got {answered}")
        })
        .to_string()
}

/// What every output of one row must report, computed from what that row declares and from what the
/// owning service answers for the resources it deployed.
async fn expected_outputs(
    router: &MultiServiceRouter,
    row: &Row,
) -> BTreeMap<String, String> {
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in row.published {
        expected.insert(echoed_output(key), (*value).to_string());
    }
    expected.insert(
        PHYSICAL_ID_OUTPUT.to_string(),
        format!("{}{CUSTOM}", row.id_prefix),
    );
    expected.insert(
        QUEUE_URL_OUTPUT.to_string(),
        queue_url(router, row.case, row.queue_name).await,
    );
    expected.insert(
        QUEUE_ARN_OUTPUT.to_string(),
        format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{}", row.queue_name),
    );
    let (_, first_value) = row.published[0];
    expected.insert(
        SUMMARY_OUTPUT.to_string(),
        format!("{first_value}{JOIN_SEPARATOR}{}", row.queue_name),
    );
    expected
}

/// Deploy one row and hold everything the settled stack reports to the rule.
async fn outputs_of(row: &Row) {
    let case = row.case;
    let router = emulator();

    // 1. The deployment SETTLES at CREATE_COMPLETE — which it can only reach on the answer the
    //    provider PUT to the request's ResponseURL.
    let described = completed_stack(&router, case, row.stack, &template(row), &[]).await;

    // 2. Every entry of the Outputs list carries its key AND its value, and the list is exactly
    //    the one the template publishes.
    let expected = expected_outputs(&router, row).await;
    let keys: Vec<&str> = expected.keys().map(String::as_str).collect();
    let reported = outputs_of_a_completed_stack(case, &described, &keys);
    assert_eq!(
        reported, expected,
        "case {case:?}: expected each output to carry the value its declaration resolves to, got \
         {reported:?} in {described}"
    );

    // 3. The two members an output carries BESIDE its value are reported where the declaration
    //    states them, and nowhere else.
    let outputs = block_of(&described, "Outputs").unwrap_or_default();
    let descriptions = pairs_of(outputs, "OutputKey", "Description");
    let exports = pairs_of(outputs, "OutputKey", "ExportName");
    let (expected_descriptions, expected_exports): (
        BTreeMap<String, String>,
        BTreeMap<String, String>,
    ) = match row.exported {
        true => (
            BTreeMap::from([(
                QUEUE_ARN_OUTPUT.to_string(),
                DECLARED_DESCRIPTION.to_string(),
            )]),
            BTreeMap::from([(QUEUE_ARN_OUTPUT.to_string(), export_name(row))]),
        ),
        false => (BTreeMap::new(), BTreeMap::new()),
    };
    assert_eq!(
        descriptions, expected_descriptions,
        "case {case:?}: expected the declared Description beside its own value and no other, got \
         {descriptions:?} in {described}"
    );
    assert_eq!(
        exports, expected_exports,
        "case {case:?}: expected the declared ExportName beside its own value and no other, got \
         {exports:?} in {described}"
    );

    // 4. The provider's answer IS the resource: the id it reported is what the stack records for
    //    the custom resource, which is what the published Ref resolved to.
    let resources =
        cloudformation(&router, "DescribeStackResources", &[("StackName", row.stack)]).await;
    assert_eq!(
        resources.status,
        200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {} with {}",
        resources.status,
        resources.text()
    );
    let held = physical_ids_of(&resources.text());
    assert_eq!(
        held.get(CUSTOM),
        expected.get(PHYSICAL_ID_OUTPUT),
        "case {case:?}: expected the stack to record the id the provider answered with for \
         {CUSTOM}, got {held:?}"
    );
}

#[tokio::test]
async fn an_authored_providers_published_values_are_all_readable_as_outputs() {
    outputs_of(&ROWS[0]).await;
}

#[tokio::test]
async fn a_generic_providers_published_value_is_readable_as_an_output() {
    outputs_of(&ROWS[1]).await;
}
