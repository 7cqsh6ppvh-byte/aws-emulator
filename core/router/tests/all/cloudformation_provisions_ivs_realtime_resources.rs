// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares the Amazon IVS real-time (stages) resource types
//! deploys: each resource is created in that service's own control plane, the stack publishes
//! the ARN and the read-only values that service answered, deleting the stack takes the
//! resources away — and a declaration that service REFUSES fails the resource with its own
//! refusal and rolls the stack back.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is what that service answered, and what that service refuses is a FAILED RESOURCE
//! rather than a template-format error.** Two crates have to agree for that to hold
//! (CloudFormation submits the template and makes the calls, Amazon IVS real-time serves them),
//! so the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows of the deploy table differ along what the rule generalises over: which of the five
//! types the body declares, which of each type's properties the declaration states (every one
//! it publishes, the required ones alone, and none at all — so that service's own documented
//! defaults are what the resource comes up with), whether one declaration READS another's
//! published ARN, which published return value the output reads (`Ref`, each `Fn::GetAtt`
//! attribute), the template spelling (JSON with long-form intrinsics, YAML with short-form
//! tags), and whether the declaration carries the type's own `Tags`.
//!
//! The refusal rows differ along the CLASS of declaration that is refused and WHERE it is
//! refused: a number outside the closed range the type's SCHEMA states, which CloudFormation
//! refuses before any provider is invoked, against three refusals of the OWNING service — a
//! resolution it does not accept, a total pixel count above its limit, key material it cannot
//! decode and a stage reference it resolves nothing for. None of them is ever the
//! `Template format error: Unrecognized resource types` a type CloudFormation does not know is
//! refused with, which no row of either table may see.
//!
//! Nothing here waits out a span: every stack is polled until it rests in a terminal status or
//! a generous deadline passes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{elements, form_encode, members_of, opt_element, outputs_of};

/// The Region every row deploys in, which is the Region the resources are created in and the
/// one their ARNs carry.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// How long a wait for a stack to reach a terminal status may run before the suite calls it a
/// failure. Generous by design: what the rows are about is WHICH status the stack rests in, not
/// how fast the host reached it.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait before looking at the stack again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The terminal `StackStatus` values the rows expect, from the model's own `StackStatus` enum.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which is what the defect this suite pins answered for types AWS publishes.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The error code Amazon IVS real-time answers for a resource it does not hold, the modelled
/// 404 of every read it publishes.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// A public key in the PEM `PUBLIC KEY` block an `AWS::IVS::PublicKey` declares its material
/// as: one P-256 (`id-ecPublicKey`) `SubjectPublicKeyInfo`, which is the key kind that service
/// signs stage participant tokens with.
const PUBLIC_KEY_MATERIAL: &str = "-----BEGIN PUBLIC KEY-----\n\
     MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEEVs/o5+uQbTjL3chynL4wXgUg2R9\n\
     q9UU8I5mEovUf86QZ7kOBIjJwqnzD1omageEHWwHdBO6B+dFabmdT9POxg==\n\
     -----END PUBLIC KEY-----\n";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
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
        service_com_amazonaws_ivsrealtime_amazoninteractivevideoservicerealtime::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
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

/// Call one Amazon IVS real-time operation over its restJson1 wire: `POST /<Operation>`, which
/// is the binding every operation of that surface but its tagging calls declares. That surface
/// signs as `ivs`, the name it shares with the low-latency one, and is told apart by the path.
async fn ivs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    send_to_ivs(router, "POST", &format!("/{operation}"), Some(body)).await
}

/// The tags Amazon IVS real-time reports for one resource, by the ARN the stack published:
/// `ListTagsForResource`, which is bound to `GET /tags/{resourceArn}` with the ARN as ONE path
/// segment.
async fn ivs_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (_, answered) =
        send_to_ivs(router, "GET", &format!("/tags/{}", form_encode(arn)), None).await;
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

/// The one request writer both of the two above are.
async fn send_to_ivs(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => Bytes::from(serde_json::to_vec(document).expect("the body serializes")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("ivsrealtime.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("ivs"))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, answered)
}

/// Whether `arn` has the form the modelled ARN of a real-time resource under `path` publishes
/// (`^arn:aws:ivs:[a-z0-9-]+:[0-9]+:<path>/[a-zA-Z0-9-]+$`, within the modelled 128-character
/// bound).
fn is_real_time_arn(arn: &str, path: &str) -> bool {
    let prefix = format!("arn:aws:ivs:{REGION}:{ACCOUNT}:{path}/");
    let Some(id) = arn.strip_prefix(&prefix) else {
        return false;
    };
    arn.len() <= 128
        && !id.is_empty()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The stack as `DescribeStacks` answers it once its operation has reached a terminal status —
/// looked at again until it rests there or [`TERMINAL_DEADLINE`] passes, so what the suite
/// asserts never turns on how fast the host ran.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (code, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks must answer 200, got {code} {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack} to rest in a terminal status within \
             {TERMINAL_DEADLINE:?}, last read {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a stack, assert the body was ADMITTED, and answer the settled `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> String {
    let (code, created) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — every AWS::IVS::* real-time type \
         is one a template may declare — got {code} with body {created}"
    );
    assert!(
        !created.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected the types to be recognised, got {created}"
    );
    settled_stack(router, case, stack).await
}

/// What one declared resource must be read back as: the output keys the stack publishes its
/// values under, the ARN path its type's ARN carries, and the operation that reads it.
struct Declared {
    /// The output key whose value is the ARN that service minted.
    arn_output: &'static str,
    /// The segment the ARN carries before the id.
    arn_path: &'static str,
    /// The operation that reads ONE resource of the type.
    read: &'static str,
    /// The member that read answers the resource itself in.
    record: &'static str,
    /// The `name` the resource must report, where the declaration states one.
    name: Option<&'static str>,
    /// `(output key, reported member)` pairs the stack's output and that service's own report
    /// must agree on, member for member.
    agreed: &'static [(&'static str, &'static str)],
    /// The tag the declaration asks for, where it carries `Tags`.
    tag: Option<(&'static str, &'static str)>,
}

/// One deploy row: a template and the resources it declares.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: String,
    declared: Vec<Declared>,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own estate: all five types in one stack, each reading the published ARN
        // of the one it depends on, with every return value read back through `Outputs`.
        Row {
            case: "all five types in one stack, every return value read back",
            stack: "ivsrt-estate",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Encoder": {
                        "Type": "AWS::IVS::EncoderConfiguration",
                        "Properties": {
                            "Name": "ivsrt-estate-encoder",
                            "Video": {
                                "Width": 1280, "Height": 720,
                                "Framerate": 30, "Bitrate": 2_500_000,
                            },
                            "Tags": [{"Key": "team", "Value": "realtime"}],
                        },
                    },
                    "Signing": {
                        "Type": "AWS::IVS::PublicKey",
                        "Properties": {
                            "Name": "ivsrt-estate-key",
                            "PublicKeyMaterial": PUBLIC_KEY_MATERIAL,
                        },
                    },
                    "Recordings": {
                        "Type": "AWS::IVS::StorageConfiguration",
                        "Properties": {
                            "Name": "ivsrt-estate-store",
                            "S3": {"BucketName": "ivsrt-estate-recordings"},
                        },
                    },
                    "Room": {
                        "Type": "AWS::IVS::Stage",
                        "Properties": {
                            "Name": "ivsrt-estate-stage",
                            "AutoParticipantRecordingConfiguration": {
                                "StorageConfigurationArn": {"Fn::GetAtt": ["Recordings", "Arn"]},
                                "MediaTypes": ["AUDIO_VIDEO"],
                            },
                        },
                    },
                    "Ingest": {
                        "Type": "AWS::IVS::IngestConfiguration",
                        "Properties": {
                            "Name": "ivsrt-estate-ingest",
                            "IngestProtocol": "RTMPS",
                            "UserId": "publisher-1",
                            "StageArn": {"Fn::GetAtt": ["Room", "Arn"]},
                        },
                    },
                },
                "Outputs": {
                    "EncoderArn": {"Value": {"Ref": "Encoder"}},
                    "KeyArn": {"Value": {"Fn::GetAtt": ["Signing", "Arn"]}},
                    "KeyFingerprint": {"Value": {"Fn::GetAtt": ["Signing", "Fingerprint"]}},
                    "StoreArn": {"Value": {"Fn::GetAtt": ["Recordings", "Arn"]}},
                    "StageArn": {"Value": {"Ref": "Room"}},
                    "StageSession": {"Value": {"Fn::GetAtt": ["Room", "ActiveSessionId"]}},
                    "IngestArn": {"Value": {"Fn::GetAtt": ["Ingest", "Arn"]}},
                    "IngestState": {"Value": {"Fn::GetAtt": ["Ingest", "State"]}},
                    "IngestParticipant": {"Value": {"Fn::GetAtt": ["Ingest", "ParticipantId"]}},
                    "IngestStreamKey": {"Value": {"Fn::GetAtt": ["Ingest", "StreamKey"]}},
                },
            })
            .to_string(),
            declared: vec![
                Declared {
                    arn_output: "EncoderArn",
                    arn_path: "encoder-configuration",
                    read: "GetEncoderConfiguration",
                    record: "encoderConfiguration",
                    name: Some("ivsrt-estate-encoder"),
                    agreed: &[],
                    tag: Some(("team", "realtime")),
                },
                Declared {
                    arn_output: "KeyArn",
                    arn_path: "public-key",
                    read: "GetPublicKey",
                    record: "publicKey",
                    name: Some("ivsrt-estate-key"),
                    agreed: &[("KeyFingerprint", "fingerprint")],
                    tag: None,
                },
                Declared {
                    arn_output: "StoreArn",
                    arn_path: "storage-configuration",
                    read: "GetStorageConfiguration",
                    record: "storageConfiguration",
                    name: Some("ivsrt-estate-store"),
                    agreed: &[],
                    tag: None,
                },
                Declared {
                    arn_output: "StageArn",
                    arn_path: "stage",
                    read: "GetStage",
                    record: "stage",
                    name: Some("ivsrt-estate-stage"),
                    agreed: &[("StageSession", "activeSessionId")],
                    tag: None,
                },
                Declared {
                    arn_output: "IngestArn",
                    arn_path: "ingest-configuration",
                    read: "GetIngestConfiguration",
                    record: "ingestConfiguration",
                    name: Some("ivsrt-estate-ingest"),
                    agreed: &[
                        ("IngestState", "state"),
                        ("IngestParticipant", "participantId"),
                        ("IngestStreamKey", "streamKey"),
                    ],
                    tag: None,
                },
            ],
        },
        // The YAML spelling with short-form intrinsics, a storage configuration read by a
        // stage beside it, and the type's own `Tags` on both.
        Row {
            case: "a stage recording into its storage configuration, YAML spelling",
            stack: "ivsrt-yaml",
            template: "\
Resources:
  Recordings:
    Type: AWS::IVS::StorageConfiguration
    Properties:
      Name: ivsrt-yaml-store
      S3:
        BucketName: ivsrt-yaml-recordings
      Tags:
        - Key: owner
          Value: broadcast
  Room:
    Type: AWS::IVS::Stage
    Properties:
      Name: ivsrt-yaml-stage
      AutoParticipantRecordingConfiguration:
        StorageConfigurationArn: !GetAtt Recordings.Arn
        MediaTypes:
          - AUDIO_ONLY
      Tags:
        - Key: owner
          Value: broadcast
Outputs:
  StoreArn:
    Value: !GetAtt Recordings.Arn
  StageArn:
    Value: !Ref Room
"
            .to_string(),
            declared: vec![
                Declared {
                    arn_output: "StoreArn",
                    arn_path: "storage-configuration",
                    read: "GetStorageConfiguration",
                    record: "storageConfiguration",
                    name: Some("ivsrt-yaml-store"),
                    agreed: &[],
                    tag: Some(("owner", "broadcast")),
                },
                Declared {
                    arn_output: "StageArn",
                    arn_path: "stage",
                    read: "GetStage",
                    record: "stage",
                    name: Some("ivsrt-yaml-stage"),
                    agreed: &[],
                    tag: Some(("owner", "broadcast")),
                },
            ],
        },
        // A declaration stating NO property at all: every property of an encoder configuration
        // is optional, so the resource comes up with the owning service's own documented
        // defaults rather than with anything CloudFormation invented.
        Row {
            case: "an encoder configuration declaring no property at all",
            stack: "ivsrt-defaults",
            template: json!({
                "Resources": {
                    "Encoder": {"Type": "AWS::IVS::EncoderConfiguration"},
                },
                "Outputs": {"EncoderArn": {"Value": {"Ref": "Encoder"}}},
            })
            .to_string(),
            declared: vec![Declared {
                arn_output: "EncoderArn",
                arn_path: "encoder-configuration",
                read: "GetEncoderConfiguration",
                record: "encoderConfiguration",
                name: None,
                agreed: &[],
                tag: None,
            }],
        },
    ]
}

/// Every deploy row: the stack completes, every published ARN is one the OWNING service
/// resolves, and every read-only value the stack publishes is the value that service reports
/// for the resource.
#[tokio::test]
async fn a_deployed_stack_publishes_the_real_time_resources_that_service_minted() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let described = create_and_settle(&router, case, row.stack, &row.template).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(CREATE_COMPLETE),
            "case {case:?}: expected the create to complete, got {described}"
        );
        let outputs: BTreeMap<String, String> = outputs_of(&described);

        for declared in &row.declared {
            let arn = outputs
                .get(declared.arn_output)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: no {} output in {described}", declared.arn_output)
                })
                .clone();
            assert!(
                is_real_time_arn(&arn, declared.arn_path),
                "case {case:?}: expected {} to be an ARN of the modelled {} form, got {arn:?}",
                declared.arn_output,
                declared.arn_path
            );

            // The identifier the stack published is one the OWNING service resolves, and the
            // resource it resolves to is the one the template declared.
            let (code, answered) = ivs(&router, declared.read, &json!({"arn": arn})).await;
            assert_eq!(
                code, 200,
                "case {case:?}: expected {} to resolve {arn:?}, got {code} {answered}",
                declared.read
            );
            let reported = answered
                .get(declared.record)
                .unwrap_or_else(|| panic!("case {case:?}: no {} in {answered}", declared.record));
            assert_eq!(
                reported.get("arn").and_then(Value::as_str),
                Some(arn.as_str()),
                "case {case:?}: expected the reported resource to carry the published ARN, got \
                 {reported}"
            );
            if let Some(name) = declared.name {
                assert_eq!(
                    reported.get("name").and_then(Value::as_str),
                    Some(name),
                    "case {case:?}: expected the declared name {name:?} on the resource, got \
                     {reported}"
                );
            }
            // ...and every read-only value the type publishes is the one that service reports:
            // a client that reads the stack's output and a client that reads the resource see
            // the same value.
            for (output, member) in declared.agreed {
                let published = outputs
                    .get(*output)
                    .unwrap_or_else(|| panic!("case {case:?}: no {output} output in {described}"));
                let answered = reported
                    .get(*member)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    published.as_str(),
                    answered,
                    "case {case:?}: expected the published {output} to be the {member} that \
                     service reports ({answered:?}), got {published:?}"
                );
            }
            // The tags a declaration asked for reached the resource, so that service's own tag
            // read on the handle the stack published answers with them.
            if let Some((key, value)) = declared.tag {
                let tags = ivs_tags(&router, &arn).await;
                assert_eq!(
                    tags.get(key).map(String::as_str),
                    Some(value),
                    "case {case:?}: expected the declared tag {key}={value} on {arn}, got {tags:?}"
                );
            }
        }
    }
}

/// The stage the estate declares records into the storage configuration beside it, and the
/// ingest configuration it declares is attached to that stage — each reference resolved to the
/// ARN the OWNING service minted for the resource the template named, not to a stand-in.
#[tokio::test]
async fn a_declared_reference_resolves_to_the_arn_that_service_minted() {
    let router = build_router();
    let case = "the estate's own references";
    let row = rows().into_iter().next().expect("the estate row");
    let described = create_and_settle(&router, case, row.stack, &row.template).await;
    let outputs: BTreeMap<String, String> = outputs_of(&described);
    let store_arn = outputs.get("StoreArn").expect("the store's ARN").clone();
    let stage_arn = outputs.get("StageArn").expect("the stage's ARN").clone();
    let ingest_arn = outputs.get("IngestArn").expect("the ingest ARN").clone();

    let (_, answered) = ivs(&router, "GetStage", &json!({"arn": stage_arn})).await;
    assert_eq!(
        answered
            .pointer("/stage/autoParticipantRecordingConfiguration/storageConfigurationArn")
            .and_then(Value::as_str),
        Some(store_arn.as_str()),
        "case {case:?}: expected the stage to record into the declared storage configuration, \
         got {answered}"
    );
    let (_, answered) = ivs(&router, "GetIngestConfiguration", &json!({"arn": ingest_arn})).await;
    assert_eq!(
        answered
            .pointer("/ingestConfiguration/stageArn")
            .and_then(Value::as_str),
        Some(stage_arn.as_str()),
        "case {case:?}: expected the ingest configuration to be attached to the declared stage, \
         got {answered}"
    );
}

/// A stack update applies a changed declaration to the stage the OWNING service holds, through
/// the one call that service publishes for changing one — the stage keeps the identity it was
/// created under.
#[tokio::test]
async fn a_stack_update_applies_the_change_to_the_stage_that_service_holds() {
    let router = build_router();
    let stack = "ivsrt-updated";
    let template = |name: &str| {
        json!({
            "Resources": {
                "Room": {"Type": "AWS::IVS::Stage", "Properties": {"Name": name}},
            },
            "Outputs": {"StageArn": {"Value": {"Ref": "Room"}}},
        })
        .to_string()
    };

    let described =
        create_and_settle(&router, "the first deployment", stack, &template("ivsrt-before")).await;
    let arn = outputs_of(&described)
        .get("StageArn")
        .expect("the stage's ARN")
        .clone();

    for (case, name) in [
        ("renamed once", "ivsrt-after"),
        ("renamed again", "ivsrt-after-again"),
    ] {
        let (code, body) = cloudformation(
            &router,
            "UpdateStack",
            &[("StackName", stack), ("TemplateBody", &template(name))],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {code} with body {body}"
        );
        let described = settled_stack(&router, case, stack).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(UPDATE_COMPLETE),
            "case {case:?}: expected the update to complete, got {described}"
        );
        assert_eq!(
            outputs_of(&described).get("StageArn"),
            Some(&arn),
            "case {case:?}: expected the stage to keep the identity that service minted, got \
             {described}"
        );

        // The change reached the stage THAT service holds, not just the stack's record.
        let (_, answered) = ivs(&router, "GetStage", &json!({"arn": arn.clone()})).await;
        assert_eq!(
            answered.pointer("/stage/name").and_then(Value::as_str),
            Some(name),
            "case {case:?}: expected the renamed stage to report {name:?}, got {answered}"
        );
        let (_, listed) = ivs(&router, "ListStages", &json!({})).await;
        assert_eq!(
            listed
                .get("stages")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default(),
            1,
            "case {case:?}: expected the one stage to be renamed rather than a second one \
             created, got {listed}"
        );
    }
}

/// How many resources of one kind Amazon IVS real-time holds, read through its own listing.
async fn held(router: &MultiServiceRouter, list: &str, member: &str) -> usize {
    let (_, listed) = ivs(router, list, &json!({})).await;
    listed
        .get(member)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default()
}

/// Deleting the stack takes every real-time resource it created away from the owning service.
#[tokio::test]
async fn deleting_the_stack_deletes_the_real_time_resources_it_created() {
    let router = build_router();
    let case = "an estate deleted with its stack";
    let row = rows().into_iter().next().expect("the estate row");
    let described = create_and_settle(&router, case, row.stack, &row.template).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: expected the create to complete, got {described}"
    );
    let outputs: BTreeMap<String, String> = outputs_of(&described);
    let arns: Vec<(&str, String)> = row
        .declared
        .iter()
        .map(|declared| {
            (
                declared.read,
                outputs
                    .get(declared.arn_output)
                    .expect("a published ARN")
                    .clone(),
            )
        })
        .collect();

    let (code, deleted) = cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {code} with body {deleted}"
    );
    // The stack's own deletion is what the suite waits on: once it no longer reports the stack,
    // every resource it created has been handed to its owning service's delete.
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (_, described) =
            cloudformation(&router, "DescribeStacks", &[("StackName", row.stack)]).await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported.is_empty() || reported == "DELETE_COMPLETE" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {} to finish deleting within {TERMINAL_DEADLINE:?}, last \
             read {described}",
            row.stack
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    for (read, arn) in &arns {
        let (code, answered) = ivs(&router, read, &json!({"arn": arn})).await;
        assert_eq!(
            code, 404,
            "case {case:?}: expected {read} to hold nothing for {arn} after the stack was \
             deleted, got {code} {answered}"
        );
        assert_eq!(
            answered.get("__type").and_then(Value::as_str),
            Some(RESOURCE_NOT_FOUND),
            "case {case:?}: expected {RESOURCE_NOT_FOUND} for {arn}, got {answered}"
        );
    }
    for (list, member) in [
        ("ListEncoderConfigurations", "encoderConfigurations"),
        ("ListPublicKeys", "publicKeys"),
        ("ListStorageConfigurations", "storageConfigurations"),
        ("ListStages", "stages"),
        ("ListIngestConfigurations", "ingestConfigurations"),
    ] {
        assert_eq!(
            held(&router, list, member).await,
            0,
            "case {case:?}: expected {list} to report nothing after the stack was deleted"
        );
    }
}

/// Where a refused declaration is refused, which decides what the stack reports about it.
enum RefusedAt {
    /// CloudFormation's own pre-deployment schema validation, which runs before any provider
    /// is invoked: the stack carries the summary over the stage's errors, and the owning
    /// service is asked for nothing at all.
    TheSchema {
        /// The sentence the schema validator words the refusal in.
        reason: &'static str,
    },
    /// The OWNING service, which refused the call the provider made: the resource fails with
    /// that service's own sentence, quoted in the provider's envelope.
    TheOwningService {
        /// The FIXED text of the sentence that service words that class of refusal with.
        sentence: String,
    },
}

/// One refusal row: a declaration that is refused, and where.
struct Refused {
    case: &'static str,
    stack: &'static str,
    resources: Value,
    refused_at: RefusedAt,
}

fn refused_rows() -> Vec<Refused> {
    vec![
        // The issue's own refusal: a bitrate above the maximum the type's SCHEMA states, which
        // CloudFormation refuses before any provider is invoked.
        Refused {
            case: "a bitrate above the maximum the schema states",
            stack: "ivsrt-bad-bitrate",
            resources: json!({
                "Encoder": {
                    "Type": "AWS::IVS::EncoderConfiguration",
                    "Properties": {"Video": {"Bitrate": 20_000_000}},
                },
            }),
            refused_at: RefusedAt::TheSchema {
                reason: "#/Video/Bitrate: 20000000 is not less or equal to 8500000",
            },
        },
        // A resolution the schema's own range admits and the OWNING service does not: its
        // `Video$width`/`$height` documentation requires an even number, a rule no range states.
        Refused {
            case: "an odd video width, which the owning service refuses",
            stack: "ivsrt-odd-width",
            resources: json!({
                "Encoder": {
                    "Type": "AWS::IVS::EncoderConfiguration",
                    "Properties": {"Video": {"Width": 1281, "Height": 720}},
                },
            }),
            refused_at: RefusedAt::TheOwningService {
                sentence: "width is required to be an even number, found 1281".to_string(),
            },
        },
        // Both members inside their own ranges, and their PRODUCT above the total-pixel limit
        // that service's own documentation states — a bound neither member's range can express.
        Refused {
            case: "a resolution whose total pixels exceed the owning service's limit",
            stack: "ivsrt-too-many-pixels",
            resources: json!({
                "Encoder": {
                    "Type": "AWS::IVS::EncoderConfiguration",
                    "Properties": {"Video": {"Width": 1920, "Height": 1920}},
                },
            }),
            refused_at: RefusedAt::TheOwningService {
                sentence: "video resolution exceeded max limit".to_string(),
            },
        },
        // Key material that is a well-formed PEM block and no public key that service can use.
        Refused {
            case: "public key material the owning service cannot decode",
            stack: "ivsrt-bad-key",
            resources: json!({
                "Signing": {
                    "Type": "AWS::IVS::PublicKey",
                    "Properties": {
                        "PublicKeyMaterial":
                            "-----BEGIN PUBLIC KEY-----\nbm90YWtleQ==\n-----END PUBLIC KEY-----\n",
                    },
                },
            }),
            refused_at: RefusedAt::TheOwningService {
                sentence: "could not decode as a PEM file".to_string(),
            },
        },
        // A reference to a stage the account holds none of: the ARN is well-formed, so the
        // declaration reaches that service, which resolves nothing for it.
        Refused {
            case: "an ingest configuration naming a stage that is not there",
            stack: "ivsrt-dangling-stage",
            resources: json!({
                "Ingest": {
                    "Type": "AWS::IVS::IngestConfiguration",
                    "Properties": {
                        "IngestProtocol": "RTMPS",
                        "StageArn": format!("arn:aws:ivs:{REGION}:{ACCOUNT}:stage/abcdef123456"),
                    },
                },
            }),
            refused_at: RefusedAt::TheOwningService {
                sentence: "is required to name a stage this account holds".to_string(),
            },
        },
    ]
}

/// What a stack reports for a failure of any of CloudFormation's pre-deployment validations:
/// the count of errors the stage found and where their detail is read.
fn validation_summary(errors: usize) -> String {
    format!(
        "Validation failed with {errors} error(s). Call DescribeEvents to retrieve the full \
         list of issues with resource and property details, resolve each error, then retry \
         the operation."
    )
}

/// Every refusal row: the stack rolls back, the refusal is reported where it was decided, and
/// the owning service holds nothing the declaration asked for.
#[tokio::test]
async fn a_refused_declaration_rolls_the_stack_back_and_creates_nothing() {
    for row in refused_rows() {
        let router = build_router();
        let case = row.case;
        let template = json!({"Resources": row.resources}).to_string();
        let described = create_and_settle(&router, case, row.stack, &template).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(ROLLBACK_COMPLETE),
            "case {case:?}: expected the failed create to be rolled back rather than publish an \
             ARN nothing minted, got {described}"
        );
        assert!(
            outputs_of(&described).is_empty(),
            "case {case:?}: expected no output for a resource nothing created, got {described}"
        );

        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", row.stack)]).await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        match &row.refused_at {
            // Decided by CloudFormation itself: the stack's own failure event carries the
            // summary over the stage's one error, and the detail is the validator's sentence on
            // an operation event of its own.
            RefusedAt::TheSchema { reason } => {
                let summary = validation_summary(1);
                let stack_failures: Vec<String> = members_of(&events)
                    .into_iter()
                    .filter(|event| {
                        opt_element(event, "LogicalResourceId").as_deref() == Some(row.stack)
                            && opt_element(event, "ResourceStatus").as_deref()
                                == Some("CREATE_FAILED")
                    })
                    .map(|event| opt_element(event, "ResourceStatusReason").unwrap_or_default())
                    .collect();
                assert_eq!(
                    stack_failures,
                    vec![summary.clone()],
                    "case {case:?}: expected the stack's failure event to carry {summary:?}, got \
                     {stack_failures:?}"
                );
                let (_, operation_events) =
                    cloudformation(&router, "DescribeEvents", &[("StackName", row.stack)]).await;
                let reasons = elements(&operation_events, "ValidationStatusReason");
                assert!(
                    reasons.iter().any(|carried| carried == reason),
                    "case {case:?}: expected a validation result carrying {reason:?}, got \
                     {reasons:?}"
                );
            }
            // Decided by the OWNING service: the resource that failed reports that service's
            // own sentence, quoted in the provider's envelope with the class it falls in — and
            // never a refusal of the template.
            RefusedAt::TheOwningService { sentence } => {
                let reasons = elements(&events, "ResourceStatusReason");
                assert!(
                    reasons.iter().any(|reason| reason.contains(sentence.as_str())
                        && reason.contains("HandlerErrorCode: InvalidRequest")),
                    "case {case:?}: expected a failure reason carrying {sentence:?} and the \
                     invalid-request class, got {reasons:?}"
                );
            }
        }

        // And nothing was created: that service holds no resource of any of the five kinds.
        for (list, member) in [
            ("ListEncoderConfigurations", "encoderConfigurations"),
            ("ListPublicKeys", "publicKeys"),
            ("ListStorageConfigurations", "storageConfigurations"),
            ("ListStages", "stages"),
            ("ListIngestConfigurations", "ingestConfigurations"),
        ] {
            assert_eq!(
                held(&router, list, member).await,
                0,
                "case {case:?}: expected {list} to report nothing for a refused declaration"
            );
        }
    }
}
