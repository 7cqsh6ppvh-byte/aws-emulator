// SPDX-License-Identifier: CC0-1.0

//! A parent whose nested stacks are wired to EACH OTHER: one child publishes, its SIBLINGS
//! consume what it published, end to end over the awsQuery wire.
//!
//! RULE: a property of an `AWS::CloudFormation::Stack` resource that reads a SIBLING nested
//! stack's `Outputs.<NestedStackOutputName>` is resolved against the value that sibling
//! published, before the stack that reads it is created — so the producing child is deployed
//! first, its `Outputs` are materialised with an `OutputValue` beside every `OutputKey`, the
//! resolved text is what the consuming children's `Parameters` carry, and EVERY stack of the
//! tree leaves `*_IN_PROGRESS` for a terminal status, the root `CREATE_COMPLETE`, with each
//! child reported by `DescribeStackResource` under the child's own stack id.
//!
//! `nested_platform_stack_outputs.rs` holds the rule over a CHAIN — each child wired to the one
//! before it; this suite holds it over the FAN-OUT a producer/consumer layout is: several
//! siblings at the SAME level, all reading one producer, which is what a stack that never
//! settles leaves a client unable to observe at all.
//!
//! Every observation is one a client makes over a service's own wire: the stack operations
//! through CloudFormation's awsQuery endpoint, the topic the producing child created read back
//! through Amazon SNS's own `GetTopicAttributes`, and the parameter each consuming child created
//! out of the value passed down read back through AWS Systems Manager's own `GetParameter` — so
//! the wired value really reached the service that owns the resource built from it.
//!
//! The rows differ along what the rule generalises over: how many siblings read the producer
//! (one, two, three), which SPELLING of `Fn::GetAtt` wires each of them (the two-part array form
//! and the dotted short form), how many of the producer's outputs one sibling reads (one, two),
//! and whether the value a sibling is passed is the output read directly or one COMPOSED out of
//! it with `Fn::Join`.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::change_set_lifecycle::settle_the_store;
use crate::dynamic_references::ssm;
use crate::harness::{create_stack, router_with_engine, REGION};
use crate::nested_stacks::{physical_resource_id, staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::{describe_stack, sns, xml_text, ACCOUNT_ID};
use crate::stack_outputs::{wire_outputs, WireOutput};
use crate::template_by_reference::{create_staging_bucket, stage};

/// The staged keys of the two child templates every row deploys: one producer, and the one
/// consumer template each sibling is created from with `Parameters` of its own.
const PRODUCER_KEY: &str = "sibling-wired-producer.json";
const CONSUMER_KEY: &str = "sibling-wired-consumer.json";

/// The output keys the producing child publishes: the identity of the topic it created, and
/// that topic's name.
const TOPIC_ARN: &str = "TopicArn";
const TOPIC_NAME: &str = "TopicName";

/// The parameters a consuming child declares: the value passed down from the sibling, and the
/// name of the parameter it creates out of it.
const WIRED: &str = "Wired";
const LABEL: &str = "Label";

/// The output keys a consuming child publishes: the name Systems Manager holds its parameter
/// under, and the value it was passed.
const HELD_NAME: &str = "HeldName";
const HELD_VALUE: &str = "HeldValue";

/// The producing child's template: one topic, and one output per KIND of value a sibling may be
/// wired to — the identity the owning service assigned, and an attribute it publishes.
fn producer_template() -> String {
    json!({
        "Resources": {"Topic": {"Type": "AWS::SNS::Topic", "Properties": {}}},
        "Outputs": {
            TOPIC_ARN: {"Value": {"Ref": "Topic"}},
            TOPIC_NAME: {"Value": {"Fn::GetAtt": ["Topic", TOPIC_NAME]}}
        }
    })
    .to_string()
}

/// A consuming child's template: it takes the sibling's value as a `String` parameter and
/// really creates a resource out of it, so what the parent resolved is readable in the service
/// that owns that resource rather than only in the stack's own record.
fn consumer_template() -> String {
    json!({
        "Parameters": {WIRED: {"Type": "String"}, LABEL: {"Type": "String"}},
        "Resources": {
            "Held": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": {"Ref": LABEL},
                    "Type": "String",
                    "Value": {"Ref": WIRED}
                }
            }
        },
        "Outputs": {
            HELD_NAME: {"Value": {"Ref": "Held"}},
            HELD_VALUE: {"Value": {"Ref": WIRED}}
        }
    })
    .to_string()
}

/// How the parent SPELLS a read of a sibling's output.
#[derive(Debug, Clone, Copy)]
enum Form {
    /// `{"Fn::GetAtt": ["<sibling>", "Outputs.<key>"]}`.
    Array,
    /// `{"Fn::GetAtt": "<sibling>.Outputs.<key>"}`.
    Dotted,
}

impl Form {
    /// The declaration that reads `key` off the sibling `producer`.
    fn read(self, producer: &str, key: &str) -> Value {
        match self {
            Self::Array => json!({"Fn::GetAtt": [producer, format!("Outputs.{key}")]}),
            Self::Dotted => json!({"Fn::GetAtt": format!("{producer}.Outputs.{key}")}),
        }
    }
}

/// What a sibling is passed as its `Wired` parameter, and therefore what the parameter it
/// creates must hold.
#[derive(Debug, Clone, Copy)]
enum Wired {
    /// The producer's output read on its own.
    Output(&'static str),
    /// The producer's output composed into a longer value with this separator and suffix.
    Composed {
        key: &'static str,
        separator: &'static str,
        suffix: &'static str,
    },
}

/// One consuming sibling of a row.
#[derive(Debug, Clone)]
struct Sibling {
    /// The logical id the parent declares it under.
    logical_id: &'static str,
    /// How its `Wired` parameter reads the producer.
    form: Form,
    /// What its `Wired` parameter is wired to.
    wired: Wired,
    /// The name it creates its parameter under, which also says WHICH sibling a read of
    /// Systems Manager is about.
    label: &'static str,
}

/// One row: a parent stack, the producing child it declares, and the siblings wired to it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The logical id of the producing nested stack.
    producer: &'static str,
    siblings: Vec<Sibling>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one sibling wired to the producer's identity output",
            stack: "sibling-wired-one",
            producer: "Producer",
            siblings: vec![Sibling {
                logical_id: "Reader",
                form: Form::Array,
                wired: Wired::Output(TOPIC_ARN),
                label: "sibling-wired-one-reader",
            }],
        },
        Row {
            // The shape a producer/consumer layout fans out in: two siblings at the same
            // level, both reading the SAME output of the same producer, spelled each way.
            case: "two siblings reading one producer, spelled both ways",
            stack: "sibling-wired-two",
            producer: "Producer",
            siblings: vec![
                Sibling {
                    logical_id: "Good",
                    form: Form::Array,
                    wired: Wired::Output(TOPIC_ARN),
                    label: "sibling-wired-two-good",
                },
                Sibling {
                    logical_id: "Bad",
                    form: Form::Dotted,
                    wired: Wired::Output(TOPIC_ARN),
                    label: "sibling-wired-two-bad",
                },
            ],
        },
        Row {
            // Three siblings, one of them wired to the producer's OTHER output and one to a
            // value composed out of it: what a sibling reads is an expression like any other.
            case: "three siblings, two output keys and one composed value",
            stack: "sibling-wired-three",
            producer: "Base",
            siblings: vec![
                Sibling {
                    logical_id: "ByArn",
                    form: Form::Array,
                    wired: Wired::Output(TOPIC_ARN),
                    label: "sibling-wired-three-arn",
                },
                Sibling {
                    logical_id: "ByName",
                    form: Form::Dotted,
                    wired: Wired::Output(TOPIC_NAME),
                    label: "sibling-wired-three-name",
                },
                Sibling {
                    logical_id: "Composed",
                    form: Form::Array,
                    wired: Wired::Composed {
                        key: TOPIC_NAME,
                        separator: "/",
                        suffix: "queue",
                    },
                    label: "sibling-wired-three-composed",
                },
            ],
        },
    ]
}

impl Sibling {
    /// The `Wired` value the parent passes this sibling down.
    fn declaration(&self, producer: &str) -> Value {
        match self.wired {
            Wired::Output(key) => self.form.read(producer, key),
            Wired::Composed {
                key,
                separator,
                suffix,
            } => json!({"Fn::Join": [separator, [self.form.read(producer, key), suffix]]}),
        }
    }

    /// What that value must resolve to, given the outputs the producing child published.
    fn expected(&self, published: &dyn Fn(&str) -> String) -> String {
        match self.wired {
            Wired::Output(key) => published(key),
            Wired::Composed {
                key,
                separator,
                suffix,
            } => format!("{}{separator}{suffix}", published(key)),
        }
    }
}

/// The parent template one row deploys: the producing nested stack, one nested stack per
/// sibling wired to it, and an output over each of the producer's own output keys.
fn parent_template(row: &Row) -> String {
    let mut resources = Map::new();
    resources.insert(
        row.producer.to_string(),
        json!({
            "Type": STACK_RESOURCE_TYPE,
            "Properties": {"TemplateURL": staged_url(PRODUCER_KEY)}
        }),
    );
    for sibling in &row.siblings {
        resources.insert(
            sibling.logical_id.to_string(),
            json!({
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {
                    "TemplateURL": staged_url(CONSUMER_KEY),
                    "Parameters": {
                        WIRED: sibling.declaration(row.producer),
                        LABEL: sibling.label
                    }
                }
            }),
        );
    }
    let mut outputs = Map::new();
    for key in [TOPIC_ARN, TOPIC_NAME] {
        outputs.insert(
            key.to_string(),
            json!({"Value": Form::Array.read(row.producer, key)}),
        );
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// How many settling passes one row is given before the tree is called a hang.
///
/// Every transition this emulator owes is pulled into the past and materialised by a READ
/// ([`settle_the_store`]), one level of nesting per pass, so nothing here waits on the wall
/// clock; the count is generous over the two levels these rows declare.
const SETTLING_PASSES: usize = 40;

/// Settle the store until `stack` reports a status no operation is still in flight in, and
/// answer the body that reported it.
async fn settled(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stack: &str,
) -> String {
    let mut last = String::new();
    for _ in 0..SETTLING_PASSES {
        settle_the_store(router, engine).await;
        let (code, body) = describe_stack(router, stack).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer, got {code} {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
        last = body;
    }
    panic!("case {case:?}: {stack:?} never left an in-progress status; last was {last}");
}

/// Every output one `DescribeStacks` answer reports, with the status it reported, holding BOTH
/// modelled members of each entry: an `OutputKey` and the `OutputValue` beside it.
fn published_outputs(case: &str, what: &str, body: &str) -> Vec<WireOutput> {
    let outputs = wire_outputs(body);
    assert!(
        !outputs.is_empty(),
        "case {case:?}: expected {what} to report the outputs its template declares, got {body}"
    );
    for output in &outputs {
        assert!(
            output.key.as_ref().is_some_and(|key| !key.is_empty()),
            "case {case:?}: an output of {what} carries no OutputKey, got {output:?}"
        );
        assert!(
            output.value.as_ref().is_some_and(|value| !value.is_empty()),
            "case {case:?}: the output {:?} of {what} carries no OutputValue, got {body}",
            output.key
        );
    }
    outputs
}

/// The value one of those entries published under `key`.
fn published(case: &str, what: &str, outputs: &[WireOutput], key: &str) -> String {
    outputs
        .iter()
        .find(|output| output.key.as_deref() == Some(key))
        .and_then(|output| output.value.clone())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected {what} to publish {key:?}, got {outputs:?}")
        })
}

/// The value Systems Manager holds under `name`, or `None` where it holds no such parameter.
async fn parameter_value(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (code, body) = ssm(router, "GetParameter", &json!({"Name": name})).await;
    if code != 200 {
        return None;
    }
    body.pointer("/Parameter/Value")
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[tokio::test]
async fn a_sibling_nested_stack_is_created_from_the_output_its_sibling_published() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    stage(&router, PRODUCER_KEY, &producer_template()).await;
    stage(&router, CONSUMER_KEY, &consumer_template()).await;

    for row in rows() {
        let case = row.case;
        let (code, body) = create_stack(&router, row.stack, &parent_template(&row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the parent must be accepted, got {code} {body}"
        );

        // The whole tree settles: the root reaches the status its operation asked for rather
        // than resting in one that is still in flight, which is what a client's waiter is
        // polling for.
        let root = settled(case, &router, &engine, row.stack).await;
        assert_eq!(
            xml_text(&root, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the root complete, got {root}"
        );

        // The producing child: its stack id is what the parent's resource reports for it, and
        // the stack under that id published both of its outputs, each with a value.
        let producer_id = physical_resource_id(case, &router, row.stack, row.producer).await;
        let producer_body = settled(case, &router, &engine, &producer_id).await;
        assert_eq!(
            xml_text(&producer_body, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the producing child complete, got {producer_body}"
        );
        let producer_outputs = published_outputs(case, "the producing child", &producer_body);
        let topic_arn = published(case, "the producing child", &producer_outputs, TOPIC_ARN);
        let topic_name = published(case, "the producing child", &producer_outputs, TOPIC_NAME);
        // The value the siblings are wired to is BACKED: the service that owns the topic
        // answers for the identity the child published.
        assert_eq!(
            topic_arn,
            format!("arn:aws:sns:{REGION}:{ACCOUNT_ID}:{topic_name}"),
            "case {case:?}: expected the published identity to be the topic's ARN, got \
             {topic_arn:?} beside {topic_name:?}"
        );
        let (code, attributes) =
            sns(&router, "GetTopicAttributes", &[("TopicArn", &topic_arn)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected Amazon SNS to answer for {topic_arn:?}, got {code} \
             {attributes}"
        );
        // The parent's own outputs read the same producer, so they report what it published.
        let parent_outputs = published_outputs(case, "the parent", &root);
        assert_eq!(
            published(case, "the parent", &parent_outputs, TOPIC_ARN),
            topic_arn,
            "case {case:?}: expected the parent to report the producer's identity, got {root}"
        );

        let published_by_the_producer = |key: &str| match key {
            TOPIC_ARN => topic_arn.clone(),
            TOPIC_NAME => topic_name.clone(),
            other => panic!("case {case:?}: no row reads {other:?} off the producer"),
        };

        for sibling in &row.siblings {
            let logical_id = sibling.logical_id;
            let expected = sibling.expected(&published_by_the_producer);
            let child_id = physical_resource_id(case, &router, row.stack, logical_id).await;
            assert_ne!(
                child_id, producer_id,
                "case {case:?}: each child must be reported under its own stack id, got \
                 {child_id:?} for {logical_id:?}"
            );
            let child_body = settled(case, &router, &engine, &child_id).await;
            assert_eq!(
                xml_text(&child_body, "StackStatus").as_deref(),
                Some(status::CREATE_COMPLETE),
                "case {case:?}: expected the sibling {logical_id:?} complete, got {child_body}"
            );
            let child_outputs = published_outputs(case, logical_id, &child_body);
            assert_eq!(
                published(case, logical_id, &child_outputs, HELD_VALUE),
                expected,
                "case {case:?}: expected the sibling {logical_id:?} to have been created with \
                 {expected:?}, got {child_body}"
            );
            let held_name = published(case, logical_id, &child_outputs, HELD_NAME);
            assert_eq!(
                held_name, sibling.label,
                "case {case:?}: expected the sibling {logical_id:?} to hold its parameter \
                 under {:?}, got {held_name:?}",
                sibling.label
            );
            // ...and the resolved value really reached the service that owns the resource the
            // sibling's template built out of it.
            assert_eq!(
                parameter_value(&router, &held_name).await.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected Systems Manager to hold {expected:?} under \
                 {held_name:?} for the sibling {logical_id:?}"
            );
        }
    }
}
