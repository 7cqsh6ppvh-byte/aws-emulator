// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares one of the four `AWS::AppStream::*` types deploys: the
//! streaming fleet, the stack users connect through, the association that wires one to the
//! other and the image builder an image is produced on are created in Amazon AppStream 2.0's
//! own control plane, the stack publishes the name each resource is addressed by, deleting the
//! stack takes every one of them away — and a declaration that service REFUSES fails the
//! individual resource and rolls the stack back, never the template at parse time.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is a handle that service's own read resolves, and what that service refuses is a
//! failed resource with its own sentence rather than a template-format error.** Two crates
//! have to agree for that to hold (CloudFormation submits the template and makes the calls,
//! Amazon AppStream 2.0 serves them), so the suite lives here: a crate-local test can only
//! ever see one side of it.
//!
//! The rows of the deploy table differ along what the rule generalises over: WHICH of the four
//! types the stack declares and how many of them one body declares, whether the resource is
//! NAMED by its declaration or takes the generated `<stack>-<logical id>-<unique id>`, the
//! declared properties (a fleet's compute capacity and timeouts, a stack's user settings and
//! storage connectors, an image builder's display name and agent version), how the image is
//! selected (by name and by ARN), whether the declaration carries the type's own `Tags`,
//! whether one declaration DEPENDS on another in the same stack, and the template spelling
//! (JSON with long-form intrinsics, YAML with the short-form tags).
//!
//! The refusal rows differ along WHO refuses and over which property: an image builder naming
//! an image the account's catalog does not hold, and an association naming a fleet nothing
//! created. Neither may ever see the `Template format error: Unrecognized resource types`
//! refusal a type CloudFormation does not know is answered with.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{elements, form_encode, opt_element, outputs_of};

/// The separator CloudFormation joins the parts of a COMPOSITE physical resource id with, read
/// off the crate so the test tracks what this service really joins with.
const COMPOSITE_IDENTITY_SEPARATOR: &str =
    service_com_amazonaws_cloudformation_cloudformation::state::template::COMPOSITE_IDENTITY_SEPARATOR;

/// The region every request here is signed for, and so the region the stacks belong to.
const REGION: &str = "us-east-1";

/// How long a wait for a condition may run before the test gives up. Generous on purpose: what
/// is asserted is the condition, never the wall clock.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long to leave between two looks at a condition that has not held yet.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which is what the defect this suite pins answered for the four types AWS publishes.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The `ImageBuilderState` a builder whose instance is up is in: "the initial state of the
/// builder is PENDING. When it is ready, the state is RUNNING" (`CreateImageBuilder`'s own
/// documentation), so this is the state the stack holds the resource open until.
const IMAGE_BUILDER_RUNNING: &str = "RUNNING";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_appstream_photonadminproxyservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one Amazon AppStream 2.0 operation over the awsJson1_1 wire its model declares.
async fn appstream(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("appstream2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("PhotonAdminProxyService.{operation}"),
        )
        .header("authorization", authorization("appstream"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The names of the base images this account can see, in the order that service reports them —
/// read through the front door, so a row names an image the catalog really holds.
async fn published_images(router: &MultiServiceRouter) -> Vec<String> {
    let (status, answered) = appstream(router, "DescribeImages", &json!({})).await;
    assert_eq!(
        status, 200,
        "reading the published image catalog must succeed, got {status} with {answered}"
    );
    answered
        .get("Images")
        .and_then(Value::as_array)
        .map(|images| {
            images
                .iter()
                .filter_map(|image| image["Name"].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The ARN that service reports for the image called `name`.
async fn published_image_arn(router: &MultiServiceRouter, name: &str) -> String {
    let (status, answered) = appstream(router, "DescribeImages", &json!({"Names": [name]})).await;
    assert_eq!(
        status, 200,
        "reading the image {name} must succeed, got {status} with {answered}"
    );
    answered
        .pointer("/Images/0/Arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no ARN reported for the image {name}: {answered}"))
        .to_string()
}

/// The `DescribeStacks` answer for a stack whose operation has settled in a terminal status.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never left {reported}, last body {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Submit one template and wait for the deployment to settle, answering the `DescribeStacks`
/// body. The create itself must be ACCEPTED: a published resource type is never refused as a
/// template-format error.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — every AWS::AppStream::* type AWS \
         publishes is one a template may declare — got {status} with body {body}"
    );
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected every declared type to be recognised, got {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// Which of the three NAMED AppStream resources a row declares, and how it is read back.
#[derive(Clone, Copy)]
enum Kind {
    /// `DescribeFleets { Names: [<name>] }` -> `Fleets`.
    Fleet,
    /// `DescribeStacks { Names: [<name>] }` -> `Stacks`.
    Stack,
    /// `DescribeImageBuilders { Names: [<name>] }` -> `ImageBuilders`.
    ImageBuilder,
}

impl Kind {
    fn read(self) -> (&'static str, &'static str) {
        match self {
            Self::Fleet => ("DescribeFleets", "Fleets"),
            Self::Stack => ("DescribeStacks", "Stacks"),
            Self::ImageBuilder => ("DescribeImageBuilders", "ImageBuilders"),
        }
    }

    /// The `resource-type` segment the ARN of such a resource carries.
    fn arn_infix(self) -> &'static str {
        match self {
            Self::Fleet => ":fleet/",
            Self::Stack => ":stack/",
            Self::ImageBuilder => ":image-builder/",
        }
    }
}

/// The record Amazon AppStream 2.0 reports for one named resource, or `None` where it holds
/// none — its `ResourceNotFoundException`, or an answer the name is simply absent from.
async fn described(router: &MultiServiceRouter, kind: Kind, name: &str) -> Option<Value> {
    let (operation, member) = kind.read();
    let (status, answered) = appstream(router, operation, &json!({"Names": [name]})).await;
    if status != 200 {
        return None;
    }
    answered
        .get(member)
        .and_then(Value::as_array)
        .and_then(|records| {
            records
                .iter()
                .find(|record| record["Name"].as_str() == Some(name))
                .cloned()
        })
}

/// One resource a row declares: what the stack publishes for it and what that service must
/// report back.
struct Declared {
    /// The output key carrying what `Ref` resolved to — the name the resource is addressed by.
    name_output: &'static str,
    kind: Kind,
    /// The members the record that service reports has to carry, each the value the template
    /// declared (or the value that service resolved for it).
    reported: Value,
}

/// The outputs of a row that declares an ASSOCIATION: the keys carrying the stack's name, the
/// fleet's name, and what the association's own `Ref` resolved to.
struct Association {
    stack_output: &'static str,
    fleet_output: &'static str,
    ref_output: &'static str,
}

/// One row: a template, the resources it declares, and — where the row declares one — the
/// association the row must be able to read back.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    declared: Vec<Declared>,
    association: Option<Association>,
}

fn rows(image: &str, image_arn: &str, other_image: &str) -> Vec<Row> {
    vec![
        // The issue's own estate: a fleet, a stack and the association between them in one
        // body, every name stated by the declaration, with the fleet's own `Tags`.
        Row {
            case: "a fleet, a stack and the association between them, JSON spelling",
            stack_name: "appstream-estate",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Fleet": {
                        "Type": "AWS::AppStream::Fleet",
                        "Properties": {
                            "Name": "demo-fleet",
                            "ImageName": image,
                            "InstanceType": "stream.standard.small",
                            "FleetType": "ON_DEMAND",
                            "ComputeCapacity": {"DesiredInstances": 2},
                            "Description": "the demo fleet",
                            "DisplayName": "Demo fleet",
                            "DisconnectTimeoutInSeconds": 900,
                            "IdleDisconnectTimeoutInSeconds": 600,
                            "Tags": [{"Key": "team", "Value": "platform"}],
                        },
                    },
                    "Stack": {
                        "Type": "AWS::AppStream::Stack",
                        "Properties": {
                            "Name": "demo-stack",
                            "Description": "the demo stack",
                            "DisplayName": "Demo stack",
                            "FeedbackURL": "https://example.com/feedback",
                            "UserSettings": [
                                {"Action": "FILE_UPLOAD", "Permission": "ENABLED"},
                                {"Action": "PRINTING_TO_LOCAL_DEVICE", "Permission": "DISABLED"},
                            ],
                        },
                    },
                    "Association": {
                        "Type": "AWS::AppStream::StackFleetAssociation",
                        "Properties": {
                            "FleetName": {"Ref": "Fleet"},
                            "StackName": {"Ref": "Stack"},
                        },
                    },
                },
                "Outputs": {
                    "FleetRef": {"Value": {"Ref": "Fleet"}},
                    "StackRef": {"Value": {"Ref": "Stack"}},
                    "AssociationRef": {"Value": {"Ref": "Association"}},
                },
            })
            .to_string(),
            declared: vec![
                Declared {
                    name_output: "FleetRef",
                    kind: Kind::Fleet,
                    reported: json!({
                        "InstanceType": "stream.standard.small",
                        "FleetType": "ON_DEMAND",
                        "Description": "the demo fleet",
                        "DisplayName": "Demo fleet",
                        "DisconnectTimeoutInSeconds": 900,
                        "IdleDisconnectTimeoutInSeconds": 600,
                        "ImageName": image,
                    }),
                },
                Declared {
                    name_output: "StackRef",
                    kind: Kind::Stack,
                    reported: json!({
                        "Description": "the demo stack",
                        "DisplayName": "Demo stack",
                        "FeedbackURL": "https://example.com/feedback",
                    }),
                },
            ],
            association: Some(Association {
                stack_output: "StackRef",
                fleet_output: "FleetRef",
                ref_output: "AssociationRef",
            }),
        },
        // An image builder alone, in the YAML spelling, selecting its image by ARN and
        // carrying the type's own `Tags`.
        Row {
            case: "an image builder selecting its image by ARN, YAML spelling",
            stack_name: "appstream-builder-yaml",
            template: format!(
                "\
Resources:
  Builder:
    Type: AWS::AppStream::ImageBuilder
    Properties:
      Name: demo-builder
      ImageArn: {image_arn}
      InstanceType: stream.standard.medium
      Description: the demo builder
      DisplayName: Demo builder
      AppstreamAgentVersion: \"[LATEST]\"
      Tags:
        - Key: owner
          Value: imaging
Outputs:
  BuilderRef:
    Value: !Ref Builder
"
            ),
            declared: vec![Declared {
                name_output: "BuilderRef",
                kind: Kind::ImageBuilder,
                reported: json!({
                    "InstanceType": "stream.standard.medium",
                    "Description": "the demo builder",
                    "DisplayName": "Demo builder",
                    "AppstreamAgentVersion": "[LATEST]",
                    "State": IMAGE_BUILDER_RUNNING,
                }),
            }],
            association: None,
        },
        // Every name GENERATED: no declaration here states one, so each resource takes the
        // `<stack>-<logical id>-<unique id>` CloudFormation builds and fits to that service's
        // own name rules — and the association still wires the two generated names together.
        Row {
            case: "a fleet, a stack and an association with every name generated",
            stack_name: "appstream-generated-names",
            template: json!({
                "Resources": {
                    "StreamingFleet": {
                        "Type": "AWS::AppStream::Fleet",
                        "Properties": {
                            "ImageName": other_image,
                            "InstanceType": "stream.compute.large",
                            "ComputeCapacity": {"DesiredInstances": 1},
                        },
                    },
                    "UserStack": {
                        "Type": "AWS::AppStream::Stack",
                        "Properties": {"RedirectURL": "https://example.com/done"},
                    },
                    "Wiring": {
                        "Type": "AWS::AppStream::StackFleetAssociation",
                        "Properties": {
                            "FleetName": {"Ref": "StreamingFleet"},
                            "StackName": {"Ref": "UserStack"},
                        },
                    },
                },
                "Outputs": {
                    "FleetRef": {"Value": {"Ref": "StreamingFleet"}},
                    "StackRef": {"Value": {"Ref": "UserStack"}},
                    "WiringRef": {"Value": {"Ref": "Wiring"}},
                },
            })
            .to_string(),
            declared: vec![
                Declared {
                    name_output: "FleetRef",
                    kind: Kind::Fleet,
                    reported: json!({
                        "InstanceType": "stream.compute.large",
                        "ImageName": other_image,
                    }),
                },
                Declared {
                    name_output: "StackRef",
                    kind: Kind::Stack,
                    reported: json!({"RedirectURL": "https://example.com/done"}),
                },
            ],
            association: Some(Association {
                stack_output: "StackRef",
                fleet_output: "FleetRef",
                ref_output: "WiringRef",
            }),
        },
    ]
}

/// Whether `name` is one Amazon AppStream 2.0's `Name` member admits: at most 101 characters,
/// the first an alphanumeric and the rest alphanumerics, underscores, dots or hyphens —
/// `^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,100}$` (`smithy_query(query="operation",
/// operation="CreateFleet")`), which is the bound CloudFormation fits a generated name to.
fn fits_appstream_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && name.chars().count() <= 101
        && characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The resource-provider plugin's own not-found sentence, which names the CloudFormation type
/// the provider manages and the identifier the handler holds for the resource — the wording
/// every type built on that plugin reports such a failure in, read off the crate so the test
/// tracks that one sentence rather than a copy of it.
fn provider_not_found(resource_type: &str, identifier: &str) -> String {
    service_com_amazonaws_cloudformation_cloudformation::state::early_validation::not_found(
        resource_type,
        identifier,
    )
}

/// The fleets Amazon AppStream 2.0 reports as associated with one stack.
async fn associated_fleets(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
    let (status, answered) =
        appstream(router, "ListAssociatedFleets", &json!({"StackName": stack})).await;
    if status != 200 {
        return Vec::new();
    }
    answered
        .get("Names")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no Names in {answered}"))
}

/// Every row deploys, the resources are in Amazon AppStream 2.0 under the names the stack
/// published, and deleting the stack takes every one of them away.
#[tokio::test]
async fn every_appstream_type_deploys_reads_back_and_is_removed_with_the_stack() {
    let router = build_router();
    let catalog = published_images(&router).await;
    let image = catalog
        .first()
        .cloned()
        .expect("the seeded catalog publishes base images");
    let other_image = catalog.get(1).cloned().unwrap_or_else(|| image.clone());
    let image_arn = published_image_arn(&router, &image).await;

    for row in rows(&image, &image_arn, &other_image) {
        let case = row.case;
        let body = create_and_settle(&router, case, row.stack_name, &row.template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {body}"
        );
        let outputs: BTreeMap<String, String> = outputs_of(&body);

        let mut published: Vec<(String, Kind)> = Vec::new();
        for declared in &row.declared {
            let name = outputs
                .get(declared.name_output)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: no {} output in {body}",
                        declared.name_output
                    )
                })
                .clone();
            assert!(
                !name.is_empty(),
                "case {case:?}: expected a non-empty published name for {}",
                declared.name_output
            );
            // Whether the declaration stated the name or CloudFormation generated it, the
            // name has to be one that service's own `Name` member admits — pattern
            // `^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,100}$` (`smithy_query(query="operation",
            // operation="CreateFleet")`) — or the resource could not have been created
            // under it at all.
            assert!(
                fits_appstream_name(&name),
                "case {case:?}: expected the published name to be one AppStream's Name member \
                 admits, got {name:?}"
            );

            // The resource is in the service that OWNS it, under the name the stack
            // published: that is what makes the deployment real rather than bookkeeping.
            let record = described(&router, declared.kind, &name)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: Amazon AppStream 2.0 holds no record under the \
                         published name {name:?}"
                    )
                });
            for (member, expected) in declared
                .reported
                .as_object()
                .expect("each row states the members it expects")
            {
                assert_eq!(
                    record.get(member),
                    Some(expected),
                    "case {case:?}: expected the record to report {member} as {expected}, got \
                     {record}"
                );
            }

            // The ARN that service reports is built around the name the stack published, so
            // the handle a client holds addresses exactly this resource.
            let arn = record["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no Arn in {record}"));
            assert!(
                arn.contains(declared.kind.arn_infix()) && arn.ends_with(&name),
                "case {case:?}: expected the reported ARN to carry {} and the published name, \
                 got {arn:?}",
                declared.kind.arn_infix()
            );
            published.push((name, declared.kind));
        }

        // The association the row declares is one that service reports for the stack, and what
        // the binding's own `Ref` resolved to is the PAIR it binds: the association declares
        // no name and that service mints no identifier for one, so the two names joined are
        // what identifies it.
        if let Some(association) = row.association {
            let stack = outputs.get(association.stack_output).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no {} output in {body}",
                    association.stack_output
                )
            });
            let fleet = outputs.get(association.fleet_output).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no {} output in {body}",
                    association.fleet_output
                )
            });
            let associated = associated_fleets(&router, case, stack).await;
            assert!(
                associated.contains(fleet),
                "case {case:?}: expected Amazon AppStream 2.0 to report {fleet:?} associated \
                 with {stack:?}, got {associated:?}"
            );
            let published = outputs.get(association.ref_output).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no {} output in {body}",
                    association.ref_output
                )
            });
            assert_eq!(
                published,
                &format!("{fleet}{COMPOSITE_IDENTITY_SEPARATOR}{stack}"),
                "case {case:?}: expected the association's Ref to be the pair it binds"
            );
        }

        // Deleting the stack takes every resource away in the service that held them: its own
        // read of each name then finds nothing.
        let (status, deleted) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        for (name, kind) in &published {
            let deadline = Instant::now() + DEADLINE;
            let mut gone = false;
            loop {
                if described(&router, *kind, name).await.is_none() {
                    gone = true;
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            assert!(
                gone,
                "case {case:?}: expected {name} to be gone from Amazon AppStream 2.0 after the \
                 stack was deleted"
            );
        }
    }
}

/// A declaration naming a resource the OWNING service does not hold fails that RESOURCE, in
/// the resource-provider plugin's own not-found sentence — which names the CloudFormation type
/// the provider manages and the identifier the handler holds for it, and carries nothing of
/// AppStream's own wording — with the stack rolled back and nothing left behind. Never a
/// template-format error, and never a success for a resource nothing created.
///
/// The rows differ along which property names something that is not there and along the FORM
/// of the identifier the sentence quotes: an image builder's `ImageName`, selecting an image
/// the account's catalog does not hold, whose handler holds the builder's own name, and an
/// association's `FleetName`, naming a fleet nothing created, whose handler holds the pair the
/// binding IS.
#[tokio::test]
async fn a_declaration_naming_an_absent_resource_fails_the_resource() {
    let rows: Vec<(&str, &str, String, String, Kind, &str)> = vec![
        (
            "an image builder naming an image the catalog does not hold",
            "appstream-bad-image",
            json!({
                "Resources": {
                    "Builder": {
                        "Type": "AWS::AppStream::ImageBuilder",
                        "Properties": {
                            "Name": "doomed-builder",
                            "ImageName": "AppStream-NoSuchImage-01-01-2000",
                            "InstanceType": "stream.standard.small",
                        },
                    }
                }
            })
            .to_string(),
            provider_not_found("AWS::AppStream::ImageBuilder", "doomed-builder"),
            Kind::ImageBuilder,
            "doomed-builder",
        ),
        (
            "an association naming a fleet nothing created",
            "appstream-bad-association",
            json!({
                "Resources": {
                    "Stack": {
                        "Type": "AWS::AppStream::Stack",
                        "Properties": {"Name": "orphan-stack"},
                    },
                    "Association": {
                        "Type": "AWS::AppStream::StackFleetAssociation",
                        "Properties": {
                            "FleetName": "never-created-fleet",
                            "StackName": {"Ref": "Stack"},
                        },
                    },
                }
            })
            .to_string(),
            provider_not_found(
                "AWS::AppStream::StackFleetAssociation",
                "never-created-fleet|orphan-stack",
            ),
            Kind::Stack,
            "orphan-stack",
        ),
    ];

    for (case, stack_name, template, expected_reason, rolled_back, rolled_back_name) in rows {
        let router = build_router();
        let body = create_and_settle(&router, case, stack_name, &template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the failed create to roll back, got {body}"
        );

        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        let reasons = elements(&events, "ResourceStatusReason");
        assert!(
            reasons.iter().any(|reason| reason.contains(&expected_reason)
                && reason.contains("HandlerErrorCode: NotFound")),
            "case {case:?}: expected the provider's not-found sentence {expected_reason:?} on \
             the failed resource, got {reasons:?}"
        );
        assert!(
            !reasons.iter().any(|reason| reason.contains("NotImplemented")),
            "case {case:?}: expected the owning service's own refusal rather than an \
             unimplemented one, got {reasons:?}"
        );

        // The rollback leaves nothing behind: the resource the stack HAD created before the
        // failure is removed from the service that held it.
        let deadline = Instant::now() + DEADLINE;
        let mut gone = false;
        loop {
            if described(&router, rolled_back, rolled_back_name)
                .await
                .is_none()
            {
                gone = true;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        assert!(
            gone,
            "case {case:?}: expected {rolled_back_name} to be gone from Amazon AppStream 2.0 \
             after the rollback"
        );
    }
}
