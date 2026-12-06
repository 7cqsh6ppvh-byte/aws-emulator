// SPDX-License-Identifier: CC0-1.0

//! The Clean Rooms and Clean Rooms ML resources a stack declares, end to end: all four types
//! are types a template may DECLARE, each declaration is deployed by calling the service that
//! owns it, the handles the stack publishes resolve there, a declaration one of those services
//! refuses rolls the stack back with its own words, an update that drops one resource deletes
//! only that one, and deleting the stack takes the rest away.
//!
//! RULE: a resource type AWS publishes is one a template may declare, and a declaration of it
//! is DEPLOYED by calling the service that owns the type — so `CreateStack` never answers
//! `Template format error: Unrecognized resource types` for one, the handle the stack publishes
//! (`Ref`) resolves in that service, the values the type publishes are the ones that service
//! reported, and a value that service refuses fails the RESOURCE rather than the submission.
//!
//! The rows differ along what the rule generalises over: which of the four types the body
//! declares and how many of each, whether the role the algorithm runs under is a resource of
//! the same stack or an ARN stated literally, how many abilities the creator takes and how many
//! other members the collaboration admits, whether the optional descriptions, log settings,
//! analytics engine, container entrypoint, inference container, privacy configuration and the
//! types' own `Tags` are stated at all, and which published return value each `Outputs` block
//! reads back.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs`
//! builds — the CloudFormation calls over its awsQuery wire, the Clean Rooms and Clean Rooms ML
//! calls over those services' own `restJson1` wires — so what is asserted is what a client that
//! deploys the template and then calls those services observes.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized,
};

use crate::harness::{
    call, create_stack, member, router, settled_stack_status, stack_event_reasons, REGION,
    SETTLE_DEADLINE, SETTLE_POLL_INTERVAL,
};
use crate::stack_lifecycle::{describe_stack, form_encode, iam, output_value, ACCOUNT_ID};

/// The four resource types under test, as a template spells them.
const COLLABORATION: &str = "AWS::CleanRooms::Collaboration";
const MEMBERSHIP: &str = "AWS::CleanRooms::Membership";
const ALGORITHM: &str = "AWS::CleanRoomsML::ConfiguredModelAlgorithm";
const ASSOCIATION: &str = "AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with: the
/// refusal no deploy row of this suite may ever see, and the one the misspelling table expects
/// verbatim.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The IAM role an algorithm runs its training container under, of the form `IamRoleArn`'s own
/// pattern admits (`^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$`).
///
/// Clean Rooms ML resolves the role BEFORE it records the algorithm — it is the role that
/// service acts as — so the role has to exist and admit that service's own principal; a row
/// that states the ARN literally creates it through IAM's own wire first
/// ([`a_training_role`]), which is the only difference from a row whose role is a resource of
/// the stack itself.
const LITERAL_ROLE_NAME: &str = "cleanrooms-ml-training";
const LITERAL_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/cleanrooms-ml-training";

/// The service principal Clean Rooms ML takes a caller-supplied role on as, from that model's
/// own `aws.api#service` (`cloudTrailEventSource: cleanrooms-ml.amazonaws.com`) — the principal
/// a role's trust policy has to admit for the service to assume it.
const CLEANROOMS_ML_PRINCIPAL: &str = "cleanrooms-ml.amazonaws.com";

/// Create [`LITERAL_ROLE_NAME`] through IAM's own wire, so a row that names its ARN literally
/// names a role that exists. Idempotent across the rows of one router: a name IAM already holds
/// is left as it is.
async fn a_training_role(router: &MultiServiceRouter, case: &str) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": CLEANROOMS_ML_PRINCIPAL},
            "Action": "sts:AssumeRole"
        }]
    })
    .to_string();
    let (status, body) = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", LITERAL_ROLE_NAME),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    assert!(
        status == 200 || body.contains("EntityAlreadyExists"),
        "case {case:?}: expected IAM to hold the role {LITERAL_ROLE_NAME:?}, got {status} with \
         {body}"
    );
}

/// A container image path of the one form Clean Rooms ML admits
/// (`ContainerConfig$imageUri`: "Clean Rooms ML currently only supports the
/// `registry/repository[:tag]` image path format").
const TRAINING_IMAGE: &str = "000000000000.dkr.ecr.us-east-1.amazonaws.com/trainer:1";
const INFERENCE_IMAGE: &str = "000000000000.dkr.ecr.us-east-1.amazonaws.com/inference:1";

/// The key a stack of this suite carries its own tag under, which CloudFormation propagates to
/// every resource it creates.
const STACK_TAG_KEY: &str = "sim2real";

/// The status Clean Rooms reports for a membership whose collaboration has been deleted
/// (`MembershipStatus`:
/// `smithy_query(query="shape",shape="MembershipStatus",model_path="services/\
/// service-com-amazonaws-cleanrooms-awsbastioncontrolplaneservicelambda/smithy-model/\
/// com-amazonaws-cleanrooms-awsbastioncontrolplaneservicelambda.json")` publishes `ACTIVE`,
/// `REMOVED` and `COLLABORATION_DELETED`).
const MEMBERSHIP_ACTIVE: &str = "ACTIVE";
const MEMBERSHIP_COLLABORATION_DELETED: &str = "COLLABORATION_DELETED";

/// The error code Clean Rooms ML answers for a resource it does not hold, and the status that
/// error carries (the modelled 404 of every read of one).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// One Clean Rooms call over the `restJson1` wire its model declares, on the method and URI that
/// operation's own `@http` binding names, signed for `cleanrooms` — that model's own `sigv4Name`
/// — in the Region the stack's resources live in.
async fn cleanrooms(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    rest_json(router, "cleanrooms", method, uri, body).await
}

/// One Clean Rooms ML call over the same wire, signed for `cleanrooms-ml` — that model's own
/// `sigv4Name`.
async fn cleanrooms_ml(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    rest_json(router, "cleanrooms-ml", method, uri, body).await
}

/// The one REST-JSON call both of the two above are.
async fn rest_json(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Clean Rooms' own read of one collaboration, unwrapped from the member it answers one in.
async fn get_collaboration(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    let (status, answered) = cleanrooms(router, "GET", &format!("/collaborations/{id}"), None).await;
    (status, unwrapped(answered, "collaboration"))
}

/// Clean Rooms' own read of one membership, unwrapped the same way.
async fn get_membership(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    let (status, answered) = cleanrooms(router, "GET", &format!("/memberships/{id}"), None).await;
    (status, unwrapped(answered, "membership"))
}

/// Clean Rooms ML's own read of one configured model algorithm, by the ARN it minted.
async fn get_algorithm(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    cleanrooms_ml(
        router,
        "GET",
        &format!("/configured-model-algorithms/{}", form_encode(arn)),
        None,
    )
    .await
}

/// Clean Rooms ML's own read of one association, addressed under the membership it was made
/// under — the two `@httpLabel`s of that operation's binding.
async fn get_association(
    router: &MultiServiceRouter,
    membership: &str,
    arn: &str,
) -> (u16, Value) {
    cleanrooms_ml(
        router,
        "GET",
        &format!(
            "/memberships/{membership}/configured-model-algorithm-associations/{}",
            form_encode(arn)
        ),
        None,
    )
    .await
}

/// Every association ARN Clean Rooms ML lists for one membership, which is what says an
/// association the stack claims to have created is one a client's own listing finds.
async fn listed_associations(router: &MultiServiceRouter, membership: &str) -> Vec<String> {
    let (status, page) = cleanrooms_ml(
        router,
        "GET",
        &format!("/memberships/{membership}/configured-model-algorithm-associations"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected ListConfiguredModelAlgorithmAssociations for {membership} to answer, got \
         {status} with {page}"
    );
    page.get("configuredModelAlgorithmAssociations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("configuredModelAlgorithmAssociationArn")
                        .and_then(Value::as_str)
                })
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The tags Clean Rooms holds on one resource, by the ARN every tagging call addresses one by.
async fn cleanrooms_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (status, answered) =
        cleanrooms(router, "GET", &format!("/tags/{}", form_encode(arn)), None).await;
    assert_eq!(
        status, 200,
        "expected ListTagsForResource for {arn} to answer, got {status} with {answered}"
    );
    tag_map(&answered)
}

/// The tags Clean Rooms ML holds on one resource, read the same way off its own tagging path.
async fn cleanrooms_ml_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (status, answered) =
        cleanrooms_ml(router, "GET", &format!("/tags/{}", form_encode(arn)), None).await;
    assert_eq!(
        status, 200,
        "expected ListTagsForResource for {arn} to answer, got {status} with {answered}"
    );
    tag_map(&answered)
}

/// The `tags` map one tagging answer carries.
fn tag_map(answered: &Value) -> BTreeMap<String, String> {
    answered
        .get("tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One answer's record, unwrapped from the member it is carried in.
fn unwrapped(answered: Value, member: &str) -> Value {
    answered.get(member).cloned().unwrap_or(answered)
}

/// Whether `value` is of the `UUID` form both services mint an identity in
/// (`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`).
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(width, group)| group.len() == *width)
        && value
            .chars()
            .all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// What one row expects of the collaboration it declares.
struct DeclaredCollaboration {
    name: &'static str,
    description: Option<&'static str>,
    creator_display_name: &'static str,
    query_log_status: &'static str,
    job_log_status: Option<&'static str>,
    /// The tags its own declaration asks for, beside the stack's.
    declared_tags: &'static [(&'static str, &'static str)],
}

/// What one row expects of the algorithm it declares.
struct DeclaredAlgorithm {
    name: &'static str,
    description: Option<&'static str>,
    role_arn: &'static str,
    training_image: &'static str,
    inference_image: Option<&'static str>,
}

/// One row: a template body, the capabilities its submission acknowledges, and what the four
/// resources it declares must be.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    capabilities: &'static [&'static str],
    collaboration: DeclaredCollaboration,
    algorithm: DeclaredAlgorithm,
    /// The membership's own declared log status, and the association's declared name.
    membership_query_log_status: &'static str,
    association_name: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        // The whole estate with an IAM role of the SAME stack behind the algorithm, nothing
        // optional stated, no other member in the collaboration and every published return
        // value read back.
        Row {
            case: "the estate with the role a resource of the same stack, nothing optional",
            stack_name: "cleanrooms-estate-round-trip",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Role": {
                        "Type": "AWS::IAM::Role",
                        "Properties": {
                            "AssumeRolePolicyDocument": {
                                "Version": "2012-10-17",
                                "Statement": [{
                                    "Effect": "Allow",
                                    "Principal": {"Service": "cleanrooms-ml.amazonaws.com"},
                                    "Action": "sts:AssumeRole"
                                }]
                            }
                        }
                    },
                    "Algorithm": {
                        "Type": ALGORITHM,
                        "Properties": {
                            "Name": "round-trip-algorithm",
                            "RoleArn": {"Fn::GetAtt": ["Role", "Arn"]},
                            "TrainingContainerConfig": {"ImageUri": TRAINING_IMAGE}
                        }
                    },
                    "Collab": {
                        "Type": COLLABORATION,
                        "Properties": {
                            "Name": "round-trip-collaboration",
                            "Description": "A collaboration a stack deployed.",
                            "CreatorDisplayName": "Creator One",
                            "QueryLogStatus": "DISABLED",
                            "CreatorMemberAbilities": ["CAN_QUERY", "CAN_RECEIVE_RESULTS"],
                            "CreatorMLMemberAbilities": {
                                "CustomMLMemberAbilities": ["CAN_RECEIVE_MODEL_OUTPUT"]
                            },
                            "Members": []
                        }
                    },
                    "Membership": {
                        "Type": MEMBERSHIP,
                        "Properties": {
                            "CollaborationIdentifier": {"Ref": "Collab"},
                            "QueryLogStatus": "DISABLED"
                        }
                    },
                    "Association": {
                        "Type": ASSOCIATION,
                        "Properties": {
                            "MembershipIdentifier": {"Ref": "Membership"},
                            "ConfiguredModelAlgorithmArn": {"Ref": "Algorithm"},
                            "Name": "round-trip-association"
                        }
                    }
                },
                "Outputs": {
                    "CollabRef": {"Value": {"Ref": "Collab"}},
                    "CollabArn": {"Value": {"Fn::GetAtt": ["Collab", "Arn"]}},
                    "CollabId": {
                        "Value": {"Fn::GetAtt": ["Collab", "CollaborationIdentifier"]}
                    },
                    "MembershipRef": {"Value": {"Ref": "Membership"}},
                    "MembershipArn": {"Value": {"Fn::GetAtt": ["Membership", "Arn"]}},
                    "MembershipId": {
                        "Value": {"Fn::GetAtt": ["Membership", "MembershipIdentifier"]}
                    },
                    "MembershipCollabArn": {
                        "Value": {"Fn::GetAtt": ["Membership", "CollaborationArn"]}
                    },
                    "MembershipCreator": {
                        "Value": {
                            "Fn::GetAtt": ["Membership", "CollaborationCreatorAccountId"]
                        }
                    },
                    "AlgorithmRef": {"Value": {"Ref": "Algorithm"}},
                    "AlgorithmArn": {
                        "Value": {"Fn::GetAtt": ["Algorithm", "ConfiguredModelAlgorithmArn"]}
                    },
                    "AssociationRef": {"Value": {"Ref": "Association"}},
                    "AssociationArn": {
                        "Value": {
                            "Fn::GetAtt": [
                                "Association",
                                "ConfiguredModelAlgorithmAssociationArn"
                            ]
                        }
                    },
                    "AssociationCollabId": {
                        "Value": {"Fn::GetAtt": ["Association", "CollaborationIdentifier"]}
                    },
                    "AssociationMembershipId": {
                        "Value": {"Fn::GetAtt": ["Association", "MembershipIdentifier"]}
                    }
                }
            })
            .to_string(),
            capabilities: &["CAPABILITY_IAM"],
            collaboration: DeclaredCollaboration {
                name: "round-trip-collaboration",
                description: Some("A collaboration a stack deployed."),
                creator_display_name: "Creator One",
                query_log_status: "DISABLED",
                job_log_status: None,
                declared_tags: &[],
            },
            algorithm: DeclaredAlgorithm {
                name: "round-trip-algorithm",
                description: None,
                role_arn: "",
                training_image: TRAINING_IMAGE,
                inference_image: None,
            },
            membership_query_log_status: "DISABLED",
            association_name: "round-trip-association",
        },
        // The other end of every axis: a role ARN stated literally, a third ability and a
        // second MEMBER in the collaboration (whose `MLMemberAbilities` is the one property
        // whose API member a lower-cased initial does not spell), both log settings and the
        // analytics engine stated, the algorithm carrying a description, an entrypoint,
        // arguments, metric definitions and an inference container, the association carrying a
        // description and a privacy configuration, and the types' own `Tags` on each.
        Row {
            case: "a literal role ARN, a second member, every optional property and Tags",
            stack_name: "cleanrooms-estate-full",
            template: json!({
                "Resources": {
                    "Algorithm": {
                        "Type": ALGORITHM,
                        "Properties": {
                            "Name": "full-algorithm",
                            "Description": "Every optional property stated.",
                            "RoleArn": LITERAL_ROLE_ARN,
                            "TrainingContainerConfig": {
                                "ImageUri": TRAINING_IMAGE,
                                "Entrypoint": ["python3", "/opt/train.py"],
                                "Arguments": ["--epochs", "3"],
                                "MetricDefinitions": [
                                    {"Name": "loss", "Regex": "loss=(.*?);"}
                                ]
                            },
                            "InferenceContainerConfig": {"ImageUri": INFERENCE_IMAGE},
                            "Tags": [{"Key": "tier", "Value": "gold"}]
                        }
                    },
                    "Collab": {
                        "Type": COLLABORATION,
                        "Properties": {
                            "Name": "full-collaboration",
                            "CreatorDisplayName": "Creator Two",
                            "QueryLogStatus": "ENABLED",
                            "JobLogStatus": "ENABLED",
                            "AnalyticsEngine": "SPARK",
                            "CreatorMemberAbilities": [
                                "CAN_QUERY", "CAN_RECEIVE_RESULTS", "CAN_RUN_JOB"
                            ],
                            "CreatorMLMemberAbilities": {
                                "CustomMLMemberAbilities": [
                                    "CAN_RECEIVE_MODEL_OUTPUT",
                                    "CAN_RECEIVE_INFERENCE_OUTPUT"
                                ]
                            },
                            "Members": [{
                                "AccountId": "111122223333",
                                "DisplayName": "Partner",
                                "MemberAbilities": ["CAN_QUERY"],
                                "MLMemberAbilities": {
                                    "CustomMLMemberAbilities": ["CAN_RECEIVE_MODEL_OUTPUT"]
                                }
                            }],
                            "Tags": [{"Key": "tier", "Value": "gold"}]
                        }
                    },
                    "Membership": {
                        "Type": MEMBERSHIP,
                        "Properties": {
                            "CollaborationIdentifier": {"Ref": "Collab"},
                            "QueryLogStatus": "ENABLED",
                            "JobLogStatus": "ENABLED",
                            "Tags": [{"Key": "tier", "Value": "gold"}]
                        }
                    },
                    "Association": {
                        "Type": ASSOCIATION,
                        "Properties": {
                            "MembershipIdentifier": {"Ref": "Membership"},
                            "ConfiguredModelAlgorithmArn": {"Ref": "Algorithm"},
                            "Name": "full-association",
                            "Description": "An association a stack deployed.",
                            "PrivacyConfiguration": {
                                "Policies": {
                                    "TrainedModelExports": {
                                        "MaxSize": {"Unit": "GB", "Value": 5},
                                        "FilesToExport": ["MODEL"]
                                    }
                                }
                            },
                            "Tags": [{"Key": "tier", "Value": "gold"}]
                        }
                    }
                },
                "Outputs": {
                    "CollabRef": {"Value": {"Ref": "Collab"}},
                    "CollabArn": {"Value": {"Fn::GetAtt": ["Collab", "Arn"]}},
                    "MembershipRef": {"Value": {"Ref": "Membership"}},
                    "MembershipArn": {"Value": {"Fn::GetAtt": ["Membership", "Arn"]}},
                    "MembershipCollabArn": {
                        "Value": {"Fn::GetAtt": ["Membership", "CollaborationArn"]}
                    },
                    "MembershipCreator": {
                        "Value": {
                            "Fn::GetAtt": ["Membership", "CollaborationCreatorAccountId"]
                        }
                    },
                    "AlgorithmRef": {"Value": {"Ref": "Algorithm"}},
                    "AssociationRef": {"Value": {"Ref": "Association"}},
                    "AssociationCollabId": {
                        "Value": {"Fn::GetAtt": ["Association", "CollaborationIdentifier"]}
                    },
                    "AssociationMembershipId": {
                        "Value": {"Fn::GetAtt": ["Association", "MembershipIdentifier"]}
                    }
                }
            })
            .to_string(),
            capabilities: &[],
            collaboration: DeclaredCollaboration {
                name: "full-collaboration",
                // The declaration states none, and `CreateCollaborationInput$description` is
                // modelled with a `@default` of the empty string, so that is what Clean Rooms
                // records and reports for one.
                description: Some(""),
                creator_display_name: "Creator Two",
                query_log_status: "ENABLED",
                job_log_status: Some("ENABLED"),
                declared_tags: &[("tier", "gold")],
            },
            algorithm: DeclaredAlgorithm {
                name: "full-algorithm",
                description: Some("Every optional property stated."),
                role_arn: LITERAL_ROLE_ARN,
                training_image: TRAINING_IMAGE,
                inference_image: Some(INFERENCE_IMAGE),
            },
            membership_query_log_status: "ENABLED",
            association_name: "full-association",
        },
    ]
}

/// The stack-level tag every stack of this suite carries, which CloudFormation propagates to
/// the resources it creates, plus whatever capabilities the row acknowledges.
fn submission(stack_name: &str, capabilities: &[&str]) -> Vec<(String, String)> {
    let mut members = vec![
        member("Tags.member.1.Key", STACK_TAG_KEY),
        member("Tags.member.1.Value", stack_name),
    ];
    for (index, capability) in capabilities.iter().enumerate() {
        members.push(member(
            &format!("Capabilities.member.{}", index + 1),
            capability,
        ));
    }
    members
}

/// Submit `template` and assert the submission is ACCEPTED: none of the four types may ever be
/// answered with the template-format refusal.
async fn submitted(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
    capabilities: &[&str],
) {
    a_training_role(router, case).await;
    let (status, body) = create_stack(
        router,
        stack_name,
        template,
        &submission(stack_name, capabilities),
    )
    .await;
    assert!(
        !body.contains(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected the four types Amazon Web Services publishes to be recognised, \
         got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — {COLLABORATION}, {MEMBERSHIP}, \
         {ALGORITHM} and {ASSOCIATION} are types a template may declare — got {status} with body \
         {body}"
    );
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the COMPLETED
/// stack, quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
    capabilities: &[&str],
) -> String {
    submitted(router, case, stack_name, template, capabilities).await;
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
    );
    described
}

/// One output of a settled stack, or an explanation naming the body it is missing from.
fn published(case: &str, described: &str, key: &str) -> String {
    output_value(described, key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {described}"))
}

/// One member of a reported record, as the text it carries.
fn reported(case: &str, record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no {member} in {record}"))
        .to_string()
}

/// THE RULE, the positive direction: every resource the stack reports as created is a record
/// the owning service holds, under the handle the stack published, configured as the template
/// declared — and the values the type publishes are the ones that service reported.
#[tokio::test]
async fn a_deployed_stack_publishes_the_estate_the_owning_services_created() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let described = deployed(
            &router,
            case,
            row.stack_name,
            &row.template,
            row.capabilities,
        )
        .await;

        // The COLLABORATION: its `Ref` is the uuid Clean Rooms minted, and that service holds
        // the collaboration the template declared under it.
        let collaboration_id = published(case, &described, "CollabRef");
        assert!(
            is_uuid(&collaboration_id),
            "case {case:?}: expected the published handle to be the uuid Clean Rooms mints, got \
             {collaboration_id:?}"
        );
        let (status, collaboration) = get_collaboration(&router, &collaboration_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Clean Rooms to report the collaboration the stack created \
             under {collaboration_id:?}, got {status} with {collaboration}"
        );
        assert_eq!(
            (
                reported(case, &collaboration, "id"),
                reported(case, &collaboration, "name"),
                reported(case, &collaboration, "creatorDisplayName"),
                reported(case, &collaboration, "queryLogStatus"),
            ),
            (
                collaboration_id.clone(),
                row.collaboration.name.to_string(),
                row.collaboration.creator_display_name.to_string(),
                row.collaboration.query_log_status.to_string(),
            ),
            "case {case:?}: expected the declared collaboration, got {collaboration}"
        );
        assert_eq!(
            collaboration.get("description").and_then(Value::as_str),
            row.collaboration.description,
            "case {case:?}: expected the declared description, got {collaboration}"
        );
        assert_eq!(
            collaboration.get("jobLogStatus").and_then(Value::as_str),
            row.collaboration.job_log_status,
            "case {case:?}: expected the declared job log status, got {collaboration}"
        );
        let collaboration_arn = published(case, &described, "CollabArn");
        assert_eq!(
            collaboration_arn,
            reported(case, &collaboration, "arn"),
            "case {case:?}: expected the published Arn to be the one Clean Rooms built, got \
             {collaboration}"
        );

        // The MEMBERSHIP: its `Ref` is the uuid Clean Rooms minted, and the collaboration it
        // publishes is the one the declaration referenced.
        let membership_id = published(case, &described, "MembershipRef");
        assert!(
            is_uuid(&membership_id),
            "case {case:?}: expected the published handle to be the uuid Clean Rooms mints, got \
             {membership_id:?}"
        );
        let (status, membership) = get_membership(&router, &membership_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Clean Rooms to report the membership the stack created \
             under {membership_id:?}, got {status} with {membership}"
        );
        assert_eq!(
            (
                reported(case, &membership, "id"),
                reported(case, &membership, "collaborationId"),
                reported(case, &membership, "queryLogStatus"),
                reported(case, &membership, "status"),
            ),
            (
                membership_id.clone(),
                collaboration_id.clone(),
                row.membership_query_log_status.to_string(),
                MEMBERSHIP_ACTIVE.to_string(),
            ),
            "case {case:?}: expected the membership to join the declared collaboration, got \
             {membership}"
        );
        let membership_arn = published(case, &described, "MembershipArn");
        assert_eq!(
            (
                membership_arn.clone(),
                published(case, &described, "MembershipCollabArn"),
                published(case, &described, "MembershipCreator"),
            ),
            (
                reported(case, &membership, "arn"),
                collaboration_arn.clone(),
                ACCOUNT_ID.to_string(),
            ),
            "case {case:?}: expected the published membership values to be the ones Clean Rooms \
             reported, got {membership}"
        );

        // The ALGORITHM: its `Ref` is the ARN Clean Rooms ML minted, and that service holds the
        // algorithm the template declared under it.
        let algorithm_arn = published(case, &described, "AlgorithmRef");
        let (status, algorithm) = get_algorithm(&router, &algorithm_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Clean Rooms ML to report the algorithm the stack created \
             under {algorithm_arn:?}, got {status} with {algorithm}"
        );
        assert_eq!(
            (
                reported(case, &algorithm, "configuredModelAlgorithmArn"),
                reported(case, &algorithm, "name"),
            ),
            (algorithm_arn.clone(), row.algorithm.name.to_string()),
            "case {case:?}: expected the declared algorithm, got {algorithm}"
        );
        assert_eq!(
            algorithm.get("description").and_then(Value::as_str),
            row.algorithm.description,
            "case {case:?}: expected the declared description, got {algorithm}"
        );
        assert_eq!(
            algorithm
                .pointer("/trainingContainerConfig/imageUri")
                .and_then(Value::as_str),
            Some(row.algorithm.training_image),
            "case {case:?}: expected the declared training image, got {algorithm}"
        );
        assert_eq!(
            algorithm
                .pointer("/inferenceContainerConfig/imageUri")
                .and_then(Value::as_str),
            row.algorithm.inference_image,
            "case {case:?}: expected the declared inference image, got {algorithm}"
        );
        // A role stated literally reaches that service verbatim; one read off a resource of the
        // same stack is that resource's own ARN, which is the IAM role the stack created.
        let role_arn = reported(case, &algorithm, "roleArn");
        if row.algorithm.role_arn.is_empty() {
            assert!(
                role_arn.starts_with("arn:aws:iam::") && role_arn.contains(":role/"),
                "case {case:?}: expected the role read off the stack's own IAM role, got \
                 {role_arn:?}"
            );
        } else {
            assert_eq!(
                role_arn, row.algorithm.role_arn,
                "case {case:?}: expected the declared role, got {algorithm}"
            );
        }

        // The ASSOCIATION: its `Ref` is the ARN Clean Rooms ML minted, that service holds it
        // under the membership the declaration named, and the collaboration it publishes is the
        // one that service resolved from that membership.
        let association_arn = published(case, &described, "AssociationRef");
        let (status, association) =
            get_association(&router, &membership_id, &association_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Clean Rooms ML to report the association the stack created \
             under {association_arn:?}, got {status} with {association}"
        );
        assert_eq!(
            (
                reported(case, &association, "configuredModelAlgorithmAssociationArn"),
                reported(case, &association, "configuredModelAlgorithmArn"),
                reported(case, &association, "name"),
                reported(case, &association, "membershipIdentifier"),
                reported(case, &association, "collaborationIdentifier"),
            ),
            (
                association_arn.clone(),
                algorithm_arn.clone(),
                row.association_name.to_string(),
                membership_id.clone(),
                collaboration_id.clone(),
            ),
            "case {case:?}: expected the declared association, got {association}"
        );
        assert_eq!(
            (
                published(case, &described, "AssociationCollabId"),
                published(case, &described, "AssociationMembershipId"),
            ),
            (collaboration_id.clone(), membership_id.clone()),
            "case {case:?}: expected the published association identifiers to be the ones Clean \
             Rooms ML reported, got {association}"
        );
        assert!(
            listed_associations(&router, &membership_id)
                .await
                .contains(&association_arn),
            "case {case:?}: expected {association_arn:?} in that service's own listing for \
             {membership_id:?}"
        );

        // The tags each resource carries are the declaration's own beside the stack's, in the
        // service that owns the resource.
        for (label, arn, held) in [
            (
                "collaboration",
                collaboration_arn.clone(),
                cleanrooms_tags(&router, &collaboration_arn).await,
            ),
            (
                "membership",
                membership_arn.clone(),
                cleanrooms_tags(&router, &membership_arn).await,
            ),
            (
                "algorithm",
                algorithm_arn.clone(),
                cleanrooms_ml_tags(&router, &algorithm_arn).await,
            ),
            (
                "association",
                association_arn.clone(),
                cleanrooms_ml_tags(&router, &association_arn).await,
            ),
        ] {
            assert_eq!(
                held.get(STACK_TAG_KEY).map(String::as_str),
                Some(row.stack_name),
                "case {case:?}: expected the stack's own tag on the {label} {arn:?}, got {held:?}"
            );
            for (key, value) in row.collaboration.declared_tags {
                assert_eq!(
                    held.get(*key).map(String::as_str),
                    Some(*value),
                    "case {case:?}: expected the declared tag {key:?} on the {label} {arn:?}, \
                     got {held:?}"
                );
            }
        }
    }
}

/// The template the refusal and lifecycle cases below deploy: the estate with the membership
/// RETAINED and the algorithm ARN of the association chosen by the caller, so the one axis a
/// case varies is which algorithm the association points at.
fn estate_template(association_algorithm: Value, with_association: bool) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "Algorithm".to_string(),
        json!({
            "Type": ALGORITHM,
            "Properties": {
                "Name": "lifecycle-algorithm",
                "RoleArn": LITERAL_ROLE_ARN,
                "TrainingContainerConfig": {"ImageUri": TRAINING_IMAGE}
            }
        }),
    );
    resources.insert(
        "Collab".to_string(),
        json!({
            "Type": COLLABORATION,
            "Properties": {
                "Name": "lifecycle-collaboration",
                "CreatorDisplayName": "Lifecycle Creator",
                "QueryLogStatus": "DISABLED",
                "CreatorMemberAbilities": ["CAN_QUERY", "CAN_RECEIVE_RESULTS"],
                "Members": []
            }
        }),
    );
    resources.insert(
        "Membership".to_string(),
        json!({
            "Type": MEMBERSHIP,
            "DeletionPolicy": "Retain",
            "Properties": {
                "CollaborationIdentifier": {"Ref": "Collab"},
                "QueryLogStatus": "DISABLED"
            }
        }),
    );
    let mut outputs = json!({
        "CollabRef": {"Value": {"Ref": "Collab"}},
        "CollabArn": {"Value": {"Fn::GetAtt": ["Collab", "Arn"]}},
        "MembershipRef": {"Value": {"Ref": "Membership"}},
        "AlgorithmRef": {"Value": {"Ref": "Algorithm"}}
    });
    if with_association {
        resources.insert(
            "Association".to_string(),
            json!({
                "Type": ASSOCIATION,
                "Properties": {
                    "MembershipIdentifier": {"Ref": "Membership"},
                    "ConfiguredModelAlgorithmArn": association_algorithm,
                    "Name": "lifecycle-association"
                }
            }),
        );
        outputs.as_object_mut().expect("an outputs object").insert(
            "AssociationRef".to_string(),
            json!({"Value": {"Ref": "Association"}}),
        );
    }
    json!({"Resources": Value::Object(resources), "Outputs": outputs}).to_string()
}

/// An ARN of exactly the form `ConfiguredModelAlgorithmArn` admits that names no algorithm this
/// endpoint holds: the pattern's own shape with a resource path no create ever minted.
fn absent_algorithm_arn() -> String {
    format!(
        "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT_ID}:configured-model-algorithm/\
         00000000-0000-0000-0000-000000000000"
    )
}

/// An association whose declared algorithm does not exist is refused by CLEAN ROOMS ML: the
/// resource fails with that service's own sentence, the stack rolls back, and the submission
/// itself was never refused.
#[tokio::test]
async fn an_association_naming_an_absent_algorithm_rolls_the_stack_back_with_that_services_refusal(
) {
    let router = router();
    let case = "an association pointing at an algorithm Clean Rooms ML does not hold";
    let stack_name = "cleanrooms-estate-absent-algorithm";
    let absent = absent_algorithm_arn();
    let template = estate_template(json!(absent), true);

    submitted(&router, case, stack_name, &template, &[]).await;
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "ROLLBACK_COMPLETE",
        "case {case:?}: expected the failed create to be rolled back rather than publish an \
         association Clean Rooms ML never minted, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );

    // The failure is that service's OWN refusal, naming the algorithm the declaration
    // referenced, and never a refusal of the template.
    let (_, events) = call(
        &router,
        "DescribeStackEvents",
        &[member("StackName", stack_name)],
    )
    .await;
    assert!(
        !events.contains(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected no template-format error for types AWS publishes, got {events}"
    );
    let reasons = stack_event_reasons(&router, REGION, stack_name).await;
    let sentence = format!("Configured Model Algorithm: {absent} not found.");
    assert!(
        reasons.iter().any(|reason| reason.contains(&sentence)),
        "case {case:?}: expected a failure reason carrying {sentence:?}, got {reasons:?}"
    );
    assert!(
        reasons.iter().any(|reason| {
            reason.contains(&sentence)
                && reason.contains("(Service: CleanRoomsMl, Status Code: 404, Request ID: ")
        }),
        "case {case:?}: expected that service's own SDK diagnostic beside its sentence, got \
         {reasons:?}"
    );

    // And nothing of the association was left behind: the membership the rollback RETAINED
    // holds none.
    let (_, described) = describe_stack(&router, stack_name).await;
    assert_eq!(
        output_value(&described, "AssociationRef"),
        None,
        "case {case:?}: expected no output for a resource nothing created, got {described}"
    );
}

/// An update that DROPS the association deletes only the association: the collaboration, the
/// membership and the algorithm keep the identities the first deployment published, and Clean
/// Rooms ML lists no association for the membership any more.
#[tokio::test]
async fn an_update_that_removes_the_association_deletes_only_the_association() {
    let router = router();
    let case = "the association removed from the template";
    let stack_name = "cleanrooms-estate-updated";
    let before = estate_template(json!({"Ref": "Algorithm"}), true);

    let described = deployed(&router, case, stack_name, &before, &[]).await;
    let collaboration_id = published(case, &described, "CollabRef");
    let membership_id = published(case, &described, "MembershipRef");
    let algorithm_arn = published(case, &described, "AlgorithmRef");
    let association_arn = published(case, &described, "AssociationRef");
    assert!(
        listed_associations(&router, &membership_id)
            .await
            .contains(&association_arn),
        "case {case:?}: expected the association to exist before the update"
    );

    let after = estate_template(json!({"Ref": "Algorithm"}), false);
    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member("TemplateBody", &after),
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with {body}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );

    // The association is gone from the service that owned it...
    let listed = listed_associations(&router, &membership_id).await;
    assert!(
        !listed.contains(&association_arn),
        "case {case:?}: expected {association_arn:?} to be removed, got {listed:?}"
    );
    let (status, answered) = get_association(&router, &membership_id, &association_arn).await;
    assert_eq!(
        (status, answered.get("__type").and_then(Value::as_str)),
        (NOT_FOUND_STATUS, Some(RESOURCE_NOT_FOUND)),
        "case {case:?}: expected that service's own not-found refusal for the removed \
         association, got {status} with {answered}"
    );

    // ...and ONLY the association: the three resources the template still declares are the
    // ones the first deployment created, under the identities it published.
    let (status, collaboration) = get_collaboration(&router, &collaboration_id).await;
    assert_eq!(
        (status, reported(case, &collaboration, "id")),
        (200, collaboration_id.clone()),
        "case {case:?}: expected the collaboration to survive the update, got {collaboration}"
    );
    let (status, membership) = get_membership(&router, &membership_id).await;
    assert_eq!(
        (
            status,
            reported(case, &membership, "id"),
            reported(case, &membership, "status"),
        ),
        (200, membership_id.clone(), MEMBERSHIP_ACTIVE.to_string()),
        "case {case:?}: expected the membership to survive the update, got {membership}"
    );
    let (status, algorithm) = get_algorithm(&router, &algorithm_arn).await;
    assert_eq!(
        (
            status,
            reported(case, &algorithm, "configuredModelAlgorithmArn"),
        ),
        (200, algorithm_arn.clone()),
        "case {case:?}: expected the algorithm to survive the update, got {algorithm}"
    );
}

/// Deleting the stack removes every resource it holds, and the one declared `Retain` SURVIVES —
/// a membership whose collaboration went with the stack being reported by Clean Rooms in the
/// status that records exactly that.
#[tokio::test]
async fn deleting_the_stack_removes_the_estate_and_a_retained_membership_survives() {
    let router = router();
    let case = "the estate released with the stack, the membership retained";
    let stack_name = "cleanrooms-estate-released";
    let template = estate_template(json!({"Ref": "Algorithm"}), true);

    let described = deployed(&router, case, stack_name, &template, &[]).await;
    let collaboration_id = published(case, &described, "CollabRef");
    let membership_id = published(case, &described, "MembershipRef");
    let algorithm_arn = published(case, &described, "AlgorithmRef");
    let association_arn = published(case, &described, "AssociationRef");

    let (status, body) = call(&router, "DeleteStack", &[member("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {body}"
    );

    // The algorithm goes with the stack, answered by that service's own not-found refusal for
    // the ARN the stack published. The removal is owed to the stack's own clock, so what is
    // waited for is the CONDITION rather than a span of wall clock, under a generous deadline.
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, answered) = get_algorithm(&router, &algorithm_arn).await;
        if status == NOT_FOUND_STATUS {
            assert_eq!(
                (
                    answered.get("__type").and_then(Value::as_str),
                    answered.get("message").and_then(Value::as_str),
                ),
                (
                    Some(RESOURCE_NOT_FOUND),
                    Some(
                        format!("Configured Model Algorithm: {algorithm_arn} not found.").as_str()
                    ),
                ),
                "case {case:?}: expected that service's own wording for an algorithm it does not \
                 hold, got {answered}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the algorithm {algorithm_arn:?} to be released with the \
             stack, it is still held: {answered}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }

    // The association went with it — it had to, or that delete would have been refused as a
    // dependency — and Clean Rooms ML lists none for the membership.
    let listed = listed_associations(&router, &membership_id).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected no association left for {membership_id:?}, got {listed:?}"
    );
    let (status, answered) = get_association(&router, &membership_id, &association_arn).await;
    assert_eq!(
        status, NOT_FOUND_STATUS,
        "case {case:?}: expected the association to be gone, got {status} with {answered}"
    );

    // The collaboration went too: Clean Rooms reports nothing for the uuid the stack published.
    let (status, answered) = get_collaboration(&router, &collaboration_id).await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected the collaboration {collaboration_id:?} to be released with the \
         stack, it is still reported: {answered}"
    );

    // ...while the RETAINED membership survives, in the status Clean Rooms records for one
    // whose collaboration is gone.
    let (status, membership) = get_membership(&router, &membership_id).await;
    assert_eq!(
        (
            status,
            reported(case, &membership, "id"),
            reported(case, &membership, "status"),
        ),
        (
            200,
            membership_id.clone(),
            MEMBERSHIP_COLLABORATION_DELETED.to_string(),
        ),
        "case {case:?}: expected the retained membership to survive as \
         {MEMBERSHIP_COLLABORATION_DELETED}, got {membership}"
    );
}

/// The published types are ones a template may declare; names in the same namespaces that AWS
/// does NOT publish are refused with the template-format error — the restrictive half of the
/// same rule.
#[tokio::test]
async fn the_published_types_are_recognised_while_neighbouring_names_are_not() {
    let router = router();
    for (case, resource_type, recognised) in [
        ("the published collaboration type", COLLABORATION, true),
        ("the published membership type", MEMBERSHIP, true),
        ("the published algorithm type", ALGORITHM, true),
        ("the published association type", ASSOCIATION, true),
        (
            "a name the Clean Rooms namespace does not publish",
            "AWS::CleanRooms::NotAThing",
            false,
        ),
        (
            "a near miss of the published membership type",
            "AWS::CleanRooms::Memberships",
            false,
        ),
        (
            "a near miss of the published algorithm type",
            "AWS::CleanRoomsML::ConfiguredModelAlgorithms",
            false,
        ),
    ] {
        assert_eq!(
            (is_published(resource_type), is_recognized(resource_type)),
            (recognised, recognised),
            "case {case:?}: expected the catalogue to {} {resource_type}",
            if recognised { "hold" } else { "reject" }
        );
        let template = json!({
            "Resources": {"Probe": {"Type": resource_type, "Properties": {}}}
        })
        .to_string();
        let (status, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &template)],
        )
        .await;
        if recognised {
            assert_eq!(
                (status, body.contains(UNRECOGNIZED_PREFIX)),
                (200, false),
                "case {case:?}: expected {resource_type} to be recognised, got {status} with \
                 {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected {resource_type} to be refused, got {status} with {body}"
            );
            assert!(
                body.contains(&format!("{UNRECOGNIZED_PREFIX}{resource_type}]")),
                "case {case:?}: expected the template-format refusal naming {resource_type}, got \
                 {body}"
            );
        }
    }
}
