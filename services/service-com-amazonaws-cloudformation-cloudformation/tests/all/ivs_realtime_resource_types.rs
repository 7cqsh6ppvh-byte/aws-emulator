// SPDX-License-Identifier: CC0-1.0

//! The five `AWS::IVS::*` real-time resource types are types a template may DECLARE, and the
//! catalogue entries that decide what a stack then does with such a declaration are the ones
//! each type's own contract publishes — end to end over the awsQuery wire.
//!
//! The rule under test: **a resource type Amazon Web Services publishes belongs to the
//! catalogue a submitted template is held to, so a body declaring it is admitted and the
//! declaration is judged by that type's own published contract instead.** It is the mirror of
//! `unrecognized_resource_types.rs`, which pins the other direction: a type CloudFormation does
//! NOT know is refused `Template format error: Unrecognized resource types: [<types>]`, and
//! that refusal must never be the answer for a type AWS publishes.
//!
//! What a stack then DOES with an admitted declaration — the call to that service's own
//! `CreateEncoderConfiguration`, `ImportPublicKey`, `CreateStage`, `CreateIngestConfiguration`
//! and `CreateStorageConfiguration`, the ARNs it mints, the resources' removal with the stack
//! and the refusals it answers — needs that service mounted beside this one, so it lives in the
//! router's own cross-service suite
//! (`core/router/tests/all/cloudformation_provisions_ivs_realtime_resources.rs`). This suite
//! asserts admission, the catalogue an admitted declaration is read through, and the one
//! pre-deployment stage CloudFormation decides WITHOUT asking any owning service: the numeric
//! bounds the `AWS::IVS::EncoderConfiguration` schema states for its `Video` members.
//!
//! The admission rows differ along what the rule generalises over: which of the five types the
//! body declares, which of each type's properties the declaration states, the template spelling
//! (JSON and YAML), how many resources one body declares, and whether the declaration stands
//! beside a resource of another type.
//!
//! The range rows differ along which `Video` member states the bound, which end of the range is
//! broken, by how much, and the published bounds themselves — each bound read from the
//! catalogue the stage judges against rather than restated here.

use service_com_amazonaws_cloudformation_cloudformation::state::primary_identifier;
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::ranged_properties::{
    maximum_failure_reason, minimum_failure_reason, RANGED_PROPERTIES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::PROPERTY_VALIDATION;
use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    identity_is_service_assigned, name_is_create_only, published_attribute_names,
    replacement_properties, IMPLEMENTED_RESOURCE_TYPES, IVS_ENCODER_CONFIGURATION,
    IVS_INGEST_CONFIGURATION, IVS_PUBLIC_KEY, IVS_STAGE, IVS_STORAGE_CONFIGURATION,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, router, settled_stack_status, xml_blocks, xml_text, REGION,
};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The `EventType` a validation result is reported under, from the model's own `EventType`
/// enum (`smithy_query(query="shape", shape="EventType")`).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationStatus` for a validation the declaration did not pass, and
/// `OperationEvent$ValidationFailureMode` for one whose failure was handled by FAILING the
/// operation.
const FAILED: &str = "FAILED";
const FAIL: &str = "FAIL";

/// A public key in the PEM `PUBLIC KEY` block an `AWS::IVS::PublicKey` declares its material
/// as. The catalogue stage never decodes it — that is the owning service's own check, exercised
/// in the router suite — so a well-formed block serves here.
const PUBLIC_KEY_MATERIAL: &str = "-----BEGIN PUBLIC KEY-----\n\
     MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEEVs/o5+uQbTjL3chynL4wXgUg2R9\n\
     q9UU8I5mEovUf86QZ7kOBIjJwqnzD1omageEHWwHdBO6B+dFabmdT9POxg==\n\
     -----END PUBLIC KEY-----\n";

/// A stage ARN of this account and Region, as an `AWS::IVS::IngestConfiguration` declaration
/// states the stage it is attached to. The catalogue stage never resolves it.
fn stage_arn() -> String {
    format!(
        "arn:aws:ivs:{REGION}:{}:stage/abcdef123456",
        engine::emulator_account_id()
    )
}

/// One admission row: a template body declaring one or more of the types, and the name of the
/// stack it is submitted under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own body: all five types in one template, with the stage's recording
        // configuration pointing at the storage configuration beside it.
        Row {
            case: "all five real-time types in one body, with every return value read back",
            stack_name: "ivsrt-all-five",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{
                       "Encoder": {{"Type": "{IVS_ENCODER_CONFIGURATION}",
                         "Properties": {{"Name": "ivsrt-encoder",
                           "Video": {{"Width": 1280, "Height": 720, "Framerate": 30,
                                      "Bitrate": 2500000}}}}}},
                       "Signing": {{"Type": "{IVS_PUBLIC_KEY}",
                         "Properties": {{"Name": "ivsrt-key",
                           "PublicKeyMaterial": {}}}}},
                       "Recordings": {{"Type": "{IVS_STORAGE_CONFIGURATION}",
                         "Properties": {{"Name": "ivsrt-store",
                           "S3": {{"BucketName": "ivsrt-recordings-bucket"}}}}}},
                       "Room": {{"Type": "{IVS_STAGE}",
                         "Properties": {{"Name": "ivsrt-stage",
                           "AutoParticipantRecordingConfiguration": {{
                             "StorageConfigurationArn": {{"Fn::GetAtt": ["Recordings", "Arn"]}},
                             "MediaTypes": ["AUDIO_VIDEO"]}}}}}},
                       "Ingest": {{"Type": "{IVS_INGEST_CONFIGURATION}",
                         "Properties": {{"Name": "ivsrt-ingest", "IngestProtocol": "RTMPS",
                           "StageArn": {{"Fn::GetAtt": ["Room", "Arn"]}}}}}}}},
                     "Outputs": {{
                       "EncoderArn": {{"Value": {{"Fn::GetAtt": ["Encoder", "Arn"]}}}},
                       "KeyFingerprint": {{"Value": {{"Fn::GetAtt": ["Signing", "Fingerprint"]}}}},
                       "StageRef": {{"Value": {{"Ref": "Room"}}}},
                       "StageSession": {{"Value": {{"Fn::GetAtt": ["Room", "ActiveSessionId"]}}}},
                       "IngestState": {{"Value": {{"Fn::GetAtt": ["Ingest", "State"]}}}},
                       "StoreArn": {{"Value": {{"Fn::GetAtt": ["Recordings", "Arn"]}}}}}}}}"#,
                serde_json::Value::String(PUBLIC_KEY_MATERIAL.to_string())
            ),
        },
        // One encoder configuration stating NO properties at all: every property of the type
        // is optional, so a declaration that leaves the video settings to that service's own
        // documented defaults is still a body the catalogue admits.
        Row {
            case: "an encoder configuration declaring no property at all",
            stack_name: "ivsrt-encoder-bare",
            template: format!(
                r#"{{"Resources": {{"Encoder": {{"Type": "{IVS_ENCODER_CONFIGURATION}"}}}}}}"#
            ),
        },
        // The YAML spelling, with a short-form intrinsic and each type's own `Tags`.
        Row {
            case: "the YAML spelling, with each type's own Tags",
            stack_name: "ivsrt-yaml-tags",
            template: format!(
                "\
Resources:
  Recordings:
    Type: {IVS_STORAGE_CONFIGURATION}
    Properties:
      Name: ivsrt-yaml-store
      S3:
        BucketName: ivsrt-yaml-bucket
      Tags:
        - Key: team
          Value: realtime
  Room:
    Type: {IVS_STAGE}
    Properties:
      Name: ivsrt-yaml-stage
      Tags:
        - Key: team
          Value: realtime
Outputs:
  StageArn:
    Value: !GetAtt Room.Arn
  StoreArn:
    Value: !GetAtt Recordings.Arn
"
            ),
        },
        // Two stages in one body, beside a resource of another type: the catalogue admits
        // every type a body declares or none of them.
        Row {
            case: "two stages beside a resource of another type",
            stack_name: "ivsrt-mixed",
            template: format!(
                r#"{{"Resources": {{
                     "Room": {{"Type": "{IVS_STAGE}",
                       "Properties": {{"Name": "ivsrt-first"}}}},
                     "Second": {{"Type": "{IVS_STAGE}",
                       "Properties": {{"Name": "ivsrt-second"}}}},
                     "Topic": {{"Type": "AWS::SNS::Topic",
                       "Properties": {{"TopicName": "ivsrt-topic"}}}}}}}}"#
            ),
        },
        // An ingest configuration stating every property its type publishes, including the
        // two booleans and the stage ARN of an existing stage.
        Row {
            case: "an ingest configuration stating every property the type publishes",
            stack_name: "ivsrt-ingest-full",
            template: format!(
                r#"{{"Resources": {{"Ingest": {{"Type": "{IVS_INGEST_CONFIGURATION}",
                     "Properties": {{"Name": "ivsrt-ingest-full", "IngestProtocol": "RTMP",
                       "InsecureIngest": true, "UserId": "publisher-7",
                       "StageArn": "{}"}}}}}},
                     "Outputs": {{"IngestRef": {{"Value": {{"Ref": "Ingest"}}}},
                       "StreamKey": {{"Value": {{"Fn::GetAtt": ["Ingest", "StreamKey"]}}}},
                       "Participant": {{"Value": {{"Fn::GetAtt": ["Ingest", "ParticipantId"]}}}}}}}}"#,
                stage_arn()
            ),
        },
    ]
}

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a body declaring a published type, got {status} \
         with body {body}"
    );
}

/// Every operation that submits a template for deployment admits a body declaring the types,
/// and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_ivs_real_time_types() {
    for row in rows() {
        let router = router();
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert_admitted(row.case, status, &body);
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {:?}: expected CreateStack to answer a stack id, got {body}",
            row.case
        );

        let (status, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &row.template)],
        )
        .await;
        assert_admitted(row.case, status, &body);

        let (status, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", &format!("{}-change-set", row.stack_name)),
                member("ChangeSetName", "a-change-set"),
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", &row.template),
            ],
        )
        .await;
        assert_admitted(row.case, status, &body);
    }
}

/// The catalogue entries the rule rests on: each of the five types is published and
/// recognised, a near-miss spelling of one still is not, and each type reports the identity and
/// the return values its own "Return values" section publishes.
#[test]
fn the_catalogue_publishes_the_five_real_time_types_and_what_they_return() {
    // (type, the attributes it publishes, its create-only properties beyond its name, whether
    // its name is fixed when the resource is created).
    let expected: &[(&str, &[&str], &[&str], bool)] = &[
        (IVS_ENCODER_CONFIGURATION, &["Arn"], &["Video"], true),
        (
            IVS_PUBLIC_KEY,
            &["Arn", "Fingerprint"],
            &["PublicKeyMaterial"],
            true,
        ),
        // `UpdateStage` takes the stage's ARN together with a new name, so a stage is RENAMED
        // in place and no property of the type is create-only.
        (IVS_STAGE, &["ActiveSessionId", "Arn"], &[], false),
        (
            IVS_INGEST_CONFIGURATION,
            &["Arn", "ParticipantId", "State", "StreamKey"],
            &["IngestProtocol", "InsecureIngest", "UserId"],
            true,
        ),
        (IVS_STORAGE_CONFIGURATION, &["Arn"], &["S3"], true),
    ];
    for (resource_type, attributes, create_only, name_fixed) in expected {
        assert!(
            AWS_RESOURCE_TYPES.contains(resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
        assert!(
            IMPLEMENTED_RESOURCE_TYPES.contains(resource_type),
            "expected {resource_type:?} among the types whose return values are carried, it is \
             absent"
        );
        // That service mints the ARN every one of these resources is addressed by, so the
        // identifier in force is the one it answered rather than a name computed here.
        assert!(
            identity_is_service_assigned(resource_type),
            "expected {resource_type:?} to take the identity that service assigns, it does not"
        );
        assert_eq!(
            primary_identifier::properties(resource_type),
            vec!["Arn".to_string()],
            "expected the ARN to be {resource_type:?}'s primary identifier, got {:?}",
            primary_identifier::properties(resource_type)
        );
        assert_eq!(
            published_attribute_names(resource_type),
            *attributes,
            "expected {resource_type:?} to publish {attributes:?}, got {:?}",
            published_attribute_names(resource_type)
        );
        assert_eq!(
            replacement_properties(resource_type),
            *create_only,
            "expected {resource_type:?}'s create-only properties {create_only:?}, got {:?}",
            replacement_properties(resource_type)
        );
        assert_eq!(
            name_is_create_only(resource_type),
            *name_fixed,
            "expected {resource_type:?}'s name to be create-only: {name_fixed}, it is not"
        );
    }
    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::IVS::EncoderConfigurations",
        "AWS::IVS::Stages",
        "AWS::IVS::PublicKeys",
        "AWS::IVS::IngestConfig",
        "AWS::IVS::StorageConfig",
        "AWS::IVS::Composition",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
}

/// The bounds the `AWS::IVS::EncoderConfiguration` schema states for one `Video` member, read
/// from the catalogue the stage judges against rather than restated here.
fn published_range(member: &str) -> (i64, i64) {
    let row = RANGED_PROPERTIES
        .iter()
        .find(|row| {
            row.resource_type == IVS_ENCODER_CONFIGURATION && row.property == ["Video", member]
        })
        .unwrap_or_else(|| panic!("the schema's Video/{member} range is catalogued"));
    (
        row.minimum.expect("a published minimum"),
        row.maximum.expect("a published maximum"),
    )
}

/// What the stage must make of one declared `Video` member: the verdict the schema's range owes
/// it.
enum Verdict {
    /// The range admits the value.
    Admitted,
    /// The value is above the member's published `maximum`, which is that bound.
    AboveMaximum(i64),
    /// ...and below its published `minimum`.
    BelowMinimum(i64),
}

/// One range row: which `Video` member the declaration states, the number it states for it, and
/// the verdict the published range owes that number.
struct RangeRow {
    case: &'static str,
    stack_name: &'static str,
    member: &'static str,
    value: i64,
    verdict: Verdict,
}

fn range_rows() -> Vec<RangeRow> {
    let (min_bitrate, max_bitrate) = published_range("Bitrate");
    let (min_framerate, max_framerate) = published_range("Framerate");
    let (min_resolution, max_resolution) = published_range("Width");
    vec![
        // The issue's own row: a bitrate above the maximum the schema states.
        RangeRow {
            case: "a bitrate far above the ceiling the schema states",
            stack_name: "ivsrt-bitrate-far-above",
            member: "Bitrate",
            value: max_bitrate * 2,
            verdict: Verdict::AboveMaximum(max_bitrate),
        },
        RangeRow {
            case: "a bitrate one past that ceiling",
            stack_name: "ivsrt-bitrate-one-above",
            member: "Bitrate",
            value: max_bitrate + 1,
            verdict: Verdict::AboveMaximum(max_bitrate),
        },
        RangeRow {
            case: "a bitrate that IS the ceiling",
            stack_name: "ivsrt-bitrate-at-ceiling",
            member: "Bitrate",
            value: max_bitrate,
            verdict: Verdict::Admitted,
        },
        RangeRow {
            case: "a bitrate below the floor the schema states",
            stack_name: "ivsrt-bitrate-below",
            member: "Bitrate",
            value: min_bitrate - 1,
            verdict: Verdict::BelowMinimum(min_bitrate),
        },
        RangeRow {
            case: "a bitrate that IS the floor",
            stack_name: "ivsrt-bitrate-at-floor",
            member: "Bitrate",
            value: min_bitrate,
            verdict: Verdict::Admitted,
        },
        // The OTHER bounded members of the same structured property, which the report that led
        // here did not cite: each judged at its own member.
        RangeRow {
            case: "a frame rate one past its own ceiling",
            stack_name: "ivsrt-framerate-above",
            member: "Framerate",
            value: max_framerate + 1,
            verdict: Verdict::AboveMaximum(max_framerate),
        },
        RangeRow {
            case: "a frame rate below its own floor",
            stack_name: "ivsrt-framerate-below",
            member: "Framerate",
            value: min_framerate - 1,
            verdict: Verdict::BelowMinimum(min_framerate),
        },
        RangeRow {
            case: "a width one past the resolution ceiling",
            stack_name: "ivsrt-width-above",
            member: "Width",
            value: max_resolution + 1,
            verdict: Verdict::AboveMaximum(max_resolution),
        },
        RangeRow {
            case: "a height that IS the resolution floor",
            stack_name: "ivsrt-height-at-floor",
            member: "Height",
            value: min_resolution,
            verdict: Verdict::Admitted,
        },
    ]
}

/// The validation RESULTS the operation's own events report for `stack`: one tuple per event
/// carrying a validation, in the order they are reported.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String, String, String, String)> {
    let (code, body) = call(router, "DescribeEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the operation's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "EventType").as_deref() == Some(VALIDATION_ERROR))
        .map(|event| {
            (
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                xml_text(event, "ValidationName").unwrap_or_default(),
                xml_text(event, "ValidationStatus").unwrap_or_default(),
                xml_text(event, "ValidationFailureMode").unwrap_or_default(),
                xml_text(event, "ValidationStatusReason").unwrap_or_default(),
                xml_text(event, "ValidationPath").unwrap_or_default(),
            )
        })
        .collect()
}

/// RULE: a `Video` member carrying a number outside the closed range its type's schema states
/// fails the create at the pre-deployment stage — the stack rolls back and the validation
/// result names the member, the number and the bound it broke — while a number the range admits
/// — each published bound included — reaches no validation failure at all.
///
/// The owning service is NOT mounted here: this stage runs before any provider is invoked, so
/// which verdict it reaches cannot depend on that service at all, and a row whose number the
/// range admits is asserted to produce no validation result rather than a completed stack.
#[tokio::test]
async fn a_video_number_outside_its_schemas_range_fails_the_create() {
    /// The logical id every range row declares its encoder configuration under.
    const ENCODER: &str = "Encoder";

    for row in range_rows() {
        let case = row.case;
        let router = router();
        let template = format!(
            r#"{{"Resources": {{"{ENCODER}": {{"Type": "{IVS_ENCODER_CONFIGURATION}",
                 "Properties": {{"Name": "ivsrt-range", "Video": {{"{}": {}}}}}}}}}}}"#,
            row.member, row.value
        );
        let (code, created) = create_stack(&router, row.stack_name, &template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} with body {created}"
        );

        let settled = settled_stack_status(case, &router, REGION, row.stack_name).await;
        let results = validation_results(&router, case, row.stack_name).await;
        let reason = match row.verdict {
            Verdict::Admitted => {
                assert!(
                    results.is_empty(),
                    "case {case:?}: expected no validation failure for a number the range \
                     admits, got {results:?}"
                );
                continue;
            }
            Verdict::AboveMaximum(maximum) => maximum_failure_reason(
                &["Video", row.member],
                &row.value.to_string(),
                maximum,
            ),
            Verdict::BelowMinimum(minimum) => minimum_failure_reason(
                &["Video", row.member],
                &row.value.to_string(),
                minimum,
            ),
        };
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: expected a number outside the schema's range to roll the create \
             back, got {settled:?}"
        );
        assert_eq!(
            results,
            vec![(
                ENCODER.to_string(),
                PROPERTY_VALIDATION.to_string(),
                FAILED.to_string(),
                FAIL.to_string(),
                reason.clone(),
                format!("/Resources/{ENCODER}/Properties/Video/{}", row.member),
            )],
            "case {case:?}: expected one validation result carrying {reason:?}, got {results:?}"
        );
    }
}
