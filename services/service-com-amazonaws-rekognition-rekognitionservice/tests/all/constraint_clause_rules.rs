// SPDX-License-Identifier: CC0-1.0

//! The CLAUSE a request refused before any handler ran is stated with, end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.<Operation>`),
//! dispatched through the same multi-service router the production emulator mounts.
//!
//! Three rules, each asserted over a TABLE spanning what it generalises over rather than over
//! the one member a report cites:
//!
//! 1. a constraint broken by an ELEMENT of a list member is stated at THAT LIST MEMBER — no
//!    element position and no `member` step in the path — quoting the whole list the request
//!    sent and nesting the element shape's WHOLE declared constraint set inside
//!    `Member must satisfy constraint: [ … ]`, so two offending elements of one list, and a
//!    list that also carries a well-formed element, are ONE validation error about one
//!    member. The rows span the element shape's constraint classes (a pattern alone, a length
//!    pair with a pattern, an enumerated value set), where the list sits (an input's own
//!    member, one, two and three structures deep), which operation carries it, and two
//!    operations that declare ONE member name over DIFFERENT element shapes. A clause about
//!    the LIST ITSELF — its own `@length` — quotes the list that member held, the empty
//!    rendering included, where the framework's walk has only its own `<n> items` summary;
//! 2. a `@pattern` requirement quotes the expression the service PUBLISHES for the member's
//!    shape: with the whole-value `^`/`$` pair for the shapes published that way, and without
//!    it for every other. The rows span both forms, several operations per form, two shapes
//!    sharing one expression, and one operation carrying a member of each form;
//! 3. a required parameter whose modelled constraints ADMIT a blank value is refused as a
//!    violated constraint on that parameter — `InvalidParameterException`, naming the member —
//!    before any state is read, rather than looked up and reported as a resource that could
//!    not be found.

use serde_json::{json, Value};

// The router harness, the dispatch helper and the reduced reply come from the
// collection-lifecycle suite rather than being built a second time here.
use crate::face_collections::{call, harness, Reply};

/// A `FaceId` of the modelled form
/// (`smithy_query(query="shape",shape="FaceId")`: `pattern
/// ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`).
const A_FACE_ID: &str = "deadbeef-0000-4000-8000-0123456789ab";

/// The expression `FaceId` is PUBLISHED with: the modelled pattern above without the `^`/`$`
/// pair the model writes around a whole-value match.
const FACE_ID_PATTERN: &str =
    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";

/// The expression `ProjectName` and `VersionName` are published with
/// (`smithy_query(query="shape",shape="ProjectNames,VersionNames")`: both lists' member is
/// `length 1..255, pattern ^[a-zA-Z0-9_.\-]+$`).
const NAME_PATTERN: &str = r"[a-zA-Z0-9_.\-]+";

/// The expression `TagKey` is published with
/// (`smithy_query(query="shape",shape="TagKey")`: `length 1..128, pattern
/// ^(?!aws:)[\p{L}\p{Z}\p{N}_.:/=+\-@]*$`).
const TAG_KEY_PATTERN: &str = r"(?!aws:)[\p{L}\p{Z}\p{N}_.:/=+\-@]*";

/// The expression `GeneralLabelsFilterValue` is published with
/// (`smithy_query(query="shape",shape="GeneralLabelsFilterList")`: the member is
/// `length 0..50, pattern ^[A-Za-z0-9àâèçñó'-_(). ]*$`).
const LABEL_FILTER_PATTERN: &str = r"[A-Za-z0-9àâèçñó'-_(). ]*";

/// The expression `DatasetLabel` is published with
/// (`smithy_query(query="shape",shape="DatasetLabel")`: `length 1..255, pattern ^.{1,}$`).
const DATASET_LABEL_PATTERN: &str = r".{1,}";

/// The expression `JobId`, `MediaAnalysisJobId` and `ClientRequestToken` are published with:
/// the modelled pattern AS DECLARED, anchors included
/// (`smithy_query(query="shape",shape="JobId,MediaAnalysisJobId,ClientRequestToken")`: all
/// three are `pattern ^[a-zA-Z0-9-_]+$`).
const JOB_ID_PATTERN: &str = "^[a-zA-Z0-9-_]+$";

/// The expression `JobTag` is published with
/// (`smithy_query(query="shape",shape="JobTag")`: `length 1..1024, pattern
/// ^[a-zA-Z0-9_.\-:+=\/]+$`).
const JOB_TAG_PATTERN: &str = r"[a-zA-Z0-9_.\-:+=\/]+";

/// The expression `StreamProcessorName` is published with
/// (`smithy_query(query="shape",shape="StreamProcessorName")`: `length 1..128, pattern
/// ^[a-zA-Z0-9_.\-]+$`).
const STREAM_PROCESSOR_NAME_PATTERN: &str = r"[a-zA-Z0-9_.\-]+";

/// Every value `Attribute` admits, in the order the model declares them
/// (`smithy_query(query="shape",shape="Attribute")`).
const ATTRIBUTE_VALUES: &[&str] = &[
    "DEFAULT",
    "ALL",
    "AGE_RANGE",
    "BEARD",
    "EMOTIONS",
    "EYE_DIRECTION",
    "EYEGLASSES",
    "EYES_OPEN",
    "GENDER",
    "MOUTH_OPEN",
    "MUSTACHE",
    "FACE_OCCLUDED",
    "SMILE",
    "SUNGLASSES",
];

/// A `ProjectArn` of the modelled form, and a `DatasetArn` of its own
/// (`smithy_query(query="shape",shape="ProjectArn,DatasetArn")`), so a row about a LIST member
/// of those operations breaks that one member's constraint and nothing else.
const A_PROJECT_ARN: &str = "arn:aws:rekognition:us-east-1:123456789012:project/a-project/1";
const A_DATASET_ARN: &str =
    "arn:aws:rekognition:us-east-1:123456789012:project/a-project/dataset/train/1";

/// A `ResourceArn`, which the model constrains by `length 20..2048` alone
/// (`smithy_query(query="shape",shape="ResourceArn")`).
const A_RESOURCE_ARN: &str = "arn:aws:rekognition:us-east-1:123456789012:collection/a-collection";

/// A `RoleArn` of the modelled form
/// (`smithy_query(query="shape",shape="RoleArn")`: `pattern
/// ^arn:aws:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`).
const A_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/rekognition-stream";

/// The envelope one clause goes in.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// A clause that quotes the value the member held.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value outside a `@pattern` broke.
fn must_match(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirements a value outside a `@length` bound broke.
fn at_most_length(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

fn at_least_length(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The requirement a value outside an enumerated type's value set broke.
fn one_of(values: &[&str]) -> String {
    format!("Member must satisfy enum value set: [{}]", values.join(", "))
}

/// The requirement a clause stated at a COLLECTION member nests: the element shape's whole
/// declared constraint set.
fn element_set(requirements: &[String]) -> String {
    format!("Member must satisfy constraint: [{}]", requirements.join(", "))
}

/// A list of scalars as a clause quotes one: the elements in position order, in brackets.
fn quoted_list(elements: &[&str]) -> String {
    format!("[{}]", elements.join(", "))
}

/// One row: the operation called, the body it is called with, and the message the answer must
/// carry.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    message: String,
}

/// An `Image` the model admits without carrying any bytes, so a row is refused for the member
/// it is about and nothing else: `Image`'s own members are optional.
fn empty_image() -> Value {
    json!({})
}

/// A `Video` the model admits without naming an object, for the same reason.
fn empty_video() -> Value {
    json!({})
}

/// The rows about a constraint broken by a list's ELEMENTS.
fn element_rows() -> Vec<Row> {
    let face_id_set = element_set(&[must_match(FACE_ID_PATTERN)]);
    let name_set = element_set(&[
        at_most_length(255),
        at_least_length(1),
        must_match(NAME_PATTERN),
    ]);
    vec![
        Row {
            case: "a delete naming one malformed face id",
            operation: "DeleteFaces",
            body: json!({ "CollectionId": "a-collection", "FaceIds": ["face-0001"] }),
            message: one_error(&clause(
                &quoted_list(&["face-0001"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a delete naming two malformed face ids is ONE error about one member",
            operation: "DeleteFaces",
            body: json!({
                "CollectionId": "a-collection",
                "FaceIds": ["face-0001", "face-0002"],
            }),
            message: one_error(&clause(
                &quoted_list(&["face-0001", "face-0002"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a delete whose list also carries a well-formed id quotes the whole list",
            operation: "DeleteFaces",
            body: json!({
                "CollectionId": "a-collection",
                "FaceIds": [A_FACE_ID, "face-0001"],
            }),
            message: one_error(&clause(
                &quoted_list(&[A_FACE_ID, "face-0001"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a read filtered by the same list member",
            operation: "ListFaces",
            body: json!({ "CollectionId": "a-collection", "FaceIds": ["not-a-face-id"] }),
            message: one_error(&clause(
                &quoted_list(&["not-a-face-id"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a user association over the same element shape in another list",
            operation: "AssociateFaces",
            body: json!({
                "CollectionId": "a-collection",
                "UserId": "a-user",
                "FaceIds": ["not-a-face-id"],
            }),
            message: one_error(&clause(
                &quoted_list(&["not-a-face-id"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a user disassociation over that same list",
            operation: "DisassociateFaces",
            body: json!({
                "CollectionId": "a-collection",
                "UserId": "a-user",
                "FaceIds": ["not-a-face-id"],
            }),
            message: one_error(&clause(
                &quoted_list(&["not-a-face-id"]),
                "faceIds",
                &face_id_set,
            )),
        },
        Row {
            case: "a project read naming a malformed project name nests a length pair too",
            operation: "DescribeProjects",
            body: json!({ "ProjectNames": ["a project!"] }),
            message: one_error(&clause(
                &quoted_list(&["a project!"]),
                "projectNames",
                &name_set,
            )),
        },
        Row {
            case: "a version read naming a malformed version name",
            operation: "DescribeProjectVersions",
            body: json!({ "ProjectArn": A_PROJECT_ARN, "VersionNames": ["a version!"] }),
            message: one_error(&clause(
                &quoted_list(&["a version!"]),
                "versionNames",
                &name_set,
            )),
        },
        Row {
            case: "a tag removal naming a tag key past the element's length",
            operation: "UntagResource",
            body: json!({ "ResourceArn": A_RESOURCE_ARN, "TagKeys": ["k".repeat(129)] }),
            message: one_error(&clause(
                &quoted_list(&["k".repeat(129).as_str()]),
                "tagKeys",
                &element_set(&[
                    at_most_length(128),
                    at_least_length(1),
                    must_match(TAG_KEY_PATTERN),
                ]),
            )),
        },
        Row {
            case: "a dataset read naming a label past the element's length",
            operation: "ListDatasetEntries",
            body: json!({ "DatasetArn": A_DATASET_ARN, "ContainsLabels": ["l".repeat(256)] }),
            message: one_error(&clause(
                &quoted_list(&["l".repeat(256).as_str()]),
                "containsLabels",
                &element_set(&[
                    at_most_length(255),
                    at_least_length(1),
                    must_match(DATASET_LABEL_PATTERN),
                ]),
            )),
        },
        Row {
            case: "an enumerated element set on an input's own member",
            operation: "DetectFaces",
            body: json!({ "Image": empty_image(), "Attributes": ["BOGUS"] }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "attributes",
                &element_set(&[one_of(ATTRIBUTE_VALUES)]),
            )),
        },
        Row {
            case: "the same element shape under another operation's own member name",
            operation: "IndexFaces",
            body: json!({
                "CollectionId": "a-collection",
                "Image": empty_image(),
                "DetectionAttributes": ["BOGUS"],
            }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "detectionAttributes",
                &element_set(&[one_of(ATTRIBUTE_VALUES)]),
            )),
        },
        Row {
            case: "a member name two operations declare over DIFFERENT element shapes: the \
                   image one",
            operation: "DetectLabels",
            body: json!({ "Image": empty_image(), "Features": ["BOGUS"] }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "features",
                &element_set(&[one_of(&["GENERAL_LABELS", "IMAGE_PROPERTIES"])]),
            )),
        },
        Row {
            case: "...and the video one, which admits fewer values",
            operation: "StartLabelDetection",
            body: json!({ "Video": empty_video(), "Features": ["BOGUS"] }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "features",
                &element_set(&[one_of(&["GENERAL_LABELS"])]),
            )),
        },
        Row {
            case: "a required enumerated list of a video start",
            operation: "StartSegmentDetection",
            body: json!({ "Video": empty_video(), "SegmentTypes": ["BOGUS"] }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "segmentTypes",
                &element_set(&[one_of(&["TECHNICAL_CUE", "SHOT"])]),
            )),
        },
        Row {
            case: "a stream processor's parameter list",
            operation: "UpdateStreamProcessor",
            body: json!({ "Name": "a-processor", "ParametersToDelete": ["BOGUS"] }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "parametersToDelete",
                &element_set(&[one_of(&["ConnectedHomeMinConfidence", "RegionsOfInterest"])]),
            )),
        },
        Row {
            case: "a list one structure deep",
            operation: "DetectProtectiveEquipment",
            body: json!({
                "Image": empty_image(),
                "SummarizationAttributes": {
                    "MinConfidence": 50.0,
                    "RequiredEquipmentTypes": ["BOGUS"],
                },
            }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "summarizationAttributes.requiredEquipmentTypes",
                &element_set(&[one_of(&["FACE_COVER", "HAND_COVER", "HEAD_COVER"])]),
            )),
        },
        Row {
            case: "a list two structures deep",
            operation: "DetectLabels",
            body: json!({
                "Image": empty_image(),
                "Settings": { "GeneralLabels": { "LabelInclusionFilters": ["a filter!"] } },
            }),
            message: one_error(&clause(
                &quoted_list(&["a filter!"]),
                "settings.generalLabels.labelInclusionFilters",
                &element_set(&[
                    at_most_length(50),
                    at_least_length(0),
                    must_match(LABEL_FILTER_PATTERN),
                ]),
            )),
        },
        Row {
            case: "a list two structures deep under another operation",
            operation: "DetectModerationLabels",
            body: json!({
                "Image": empty_image(),
                "HumanLoopConfig": {
                    "HumanLoopName": "a-loop",
                    "FlowDefinitionArn": "arn:aws:sagemaker:us-east-1:123456789012:flow-definition/a",
                    "DataAttributes": { "ContentClassifiers": ["BOGUS"] },
                },
            }),
            message: one_error(&clause(
                &quoted_list(&["BOGUS"]),
                "humanLoopConfig.dataAttributes.contentClassifiers",
                &element_set(&[one_of(&[
                    "FreeOfPersonallyIdentifiableInformation",
                    "FreeOfAdultContent",
                ])]),
            )),
        },
    ]
}

/// The rows about a clause stated about the LIST itself: its own `@length`.
fn collection_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a delete naming no face at all quotes the empty list",
            operation: "DeleteFaces",
            body: json!({ "CollectionId": "a-collection", "FaceIds": [] }),
            message: one_error(&clause(
                &quoted_list(&[]),
                "faceIds",
                &at_least_length(1),
            )),
        },
        Row {
            case: "a read filtered by no face at all",
            operation: "ListFaces",
            body: json!({ "CollectionId": "a-collection", "FaceIds": [] }),
            message: one_error(&clause(
                &quoted_list(&[]),
                "faceIds",
                &at_least_length(1),
            )),
        },
        Row {
            case: "a user association naming no face at all",
            operation: "AssociateFaces",
            body: json!({
                "CollectionId": "a-collection",
                "UserId": "a-user",
                "FaceIds": [],
            }),
            message: one_error(&clause(
                &quoted_list(&[]),
                "faceIds",
                &at_least_length(1),
            )),
        },
        Row {
            case: "a project read naming no project at all",
            operation: "DescribeProjects",
            body: json!({ "ProjectNames": [] }),
            message: one_error(&clause(
                &quoted_list(&[]),
                "projectNames",
                &at_least_length(1),
            )),
        },
        Row {
            case: "a feature list past its maximum quotes the elements the request sent",
            operation: "DetectLabels",
            body: json!({
                "Image": empty_image(),
                "Features": ["GENERAL_LABELS", "IMAGE_PROPERTIES", "GENERAL_LABELS"],
            }),
            message: one_error(&clause(
                &quoted_list(&["GENERAL_LABELS", "IMAGE_PROPERTIES", "GENERAL_LABELS"]),
                "features",
                &at_most_length(2),
            )),
        },
        Row {
            case: "the video feature list past its own, lower maximum",
            operation: "StartLabelDetection",
            body: json!({
                "Video": empty_video(),
                "Features": ["GENERAL_LABELS", "GENERAL_LABELS"],
            }),
            message: one_error(&clause(
                &quoted_list(&["GENERAL_LABELS", "GENERAL_LABELS"]),
                "features",
                &at_most_length(1),
            )),
        },
        Row {
            case: "an empty list one structure deep",
            operation: "CreateStreamProcessor",
            body: json!({
                "Input": {},
                "Output": {},
                "Name": "a-processor",
                "RoleArn": A_ROLE_ARN,
                "Settings": { "ConnectedHome": { "Labels": [] } },
            }),
            message: one_error(&clause(
                &quoted_list(&[]),
                "settings.connectedHome.labels",
                &at_least_length(1),
            )),
        },
    ]
}

/// RULE: a constraint broken by an ELEMENT of a list member is stated at that list member,
/// quoting the whole list the request sent and nesting the element shape's whole declared
/// constraint set — one validation error about one member, however many elements broke it —
/// and a clause about the LIST ITSELF quotes the list that member held, the empty rendering
/// included, where the framework's walk has only its own size summary.
#[tokio::test]
async fn a_broken_element_constraint_is_stated_at_the_list_member() {
    let router = harness();
    for Row {
        case,
        operation,
        body,
        message,
    } in element_rows().into_iter().chain(collection_rows())
    {
        let reply: Reply = call(&router, operation, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: a list carrying an element outside its constraint is refused, got \
             {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            reply.body
        );
        let stated = reply.string("message").unwrap_or_default();
        assert_eq!(
            stated, message,
            "case {case:?}: expected {message:?}, got {stated:?}"
        );
    }
}

/// The rows about the expression a `@pattern` requirement quotes.
fn pattern_rows() -> Vec<Row> {
    /// A clause about the member at `path` whose value `value` broke `expression`.
    fn pattern_error(value: &str, path: &str, expression: &str) -> String {
        one_error(&clause(value, path, &must_match(expression)))
    }
    vec![
        Row {
            case: "a job identifier of a stored-video read",
            operation: "GetContentModeration",
            body: json!({ "JobId": "job!id" }),
            message: pattern_error("job!id", "jobId", JOB_ID_PATTERN),
        },
        Row {
            case: "the same shape under another stored-video read",
            operation: "GetLabelDetection",
            body: json!({ "JobId": "job!id" }),
            message: pattern_error("job!id", "jobId", JOB_ID_PATTERN),
        },
        Row {
            case: "a job identifier carrying a space",
            operation: "GetSegmentDetection",
            body: json!({ "JobId": "job id" }),
            message: pattern_error("job id", "jobId", JOB_ID_PATTERN),
        },
        Row {
            case: "a job identifier carrying a dot",
            operation: "GetFaceDetection",
            body: json!({ "JobId": "job.id" }),
            message: pattern_error("job.id", "jobId", JOB_ID_PATTERN),
        },
        Row {
            case: "another shape publishing the same expression",
            operation: "GetMediaAnalysisJob",
            body: json!({ "JobId": "job.id" }),
            message: pattern_error("job.id", "jobId", JOB_ID_PATTERN),
        },
        Row {
            case: "an idempotency token of a video start",
            operation: "StartCelebrityRecognition",
            body: json!({
                "Video": { "S3Object": { "Bucket": "a-bucket", "Name": "clip.mp4" } },
                "ClientRequestToken": "token with spaces",
            }),
            message: pattern_error("token with spaces", "clientRequestToken", JOB_ID_PATTERN),
        },
        Row {
            case: "the same token shape under another video start",
            operation: "StartContentModeration",
            body: json!({ "Video": empty_video(), "ClientRequestToken": "bad+token" }),
            message: pattern_error("bad+token", "clientRequestToken", JOB_ID_PATTERN),
        },
        Row {
            case: "the same token shape under a collection write",
            operation: "CreateUser",
            body: json!({
                "CollectionId": "a-collection",
                "UserId": "a-user",
                "ClientRequestToken": "bad token",
            }),
            message: pattern_error("bad token", "clientRequestToken", JOB_ID_PATTERN),
        },
        Row {
            case: "a collection id, whose expression is published without the pair",
            operation: "CreateCollection",
            body: json!({ "CollectionId": "a collection!" }),
            message: pattern_error("a collection!", "collectionId", NAME_PATTERN),
        },
        Row {
            case: "a stream processor name, published the same way",
            operation: "DeleteStreamProcessor",
            body: json!({ "Name": "a processor!" }),
            message: pattern_error("a processor!", "name", STREAM_PROCESSOR_NAME_PATTERN),
        },
        Row {
            case: "a job tag of the SAME operation that carries an anchored token shape",
            operation: "StartLabelDetection",
            body: json!({ "Video": empty_video(), "JobTag": "bad tag!" }),
            message: pattern_error("bad tag!", "jobTag", JOB_TAG_PATTERN),
        },
    ]
}

/// RULE: a `@pattern` requirement quotes the expression this service publishes for the
/// member's SHAPE — the model's text for the shapes published with the whole-value `^`/`$`
/// pair, and the expression inside that pair for every other shape — whichever operation and
/// whichever member carried the value.
#[tokio::test]
async fn a_pattern_requirement_quotes_the_expression_the_service_publishes() {
    let router = harness();
    for Row {
        case,
        operation,
        body,
        message,
    } in pattern_rows()
    {
        let reply: Reply = call(&router, operation, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: a value outside its pattern is refused, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            reply.body
        );
        let stated = reply.string("message").unwrap_or_default();
        assert_eq!(
            stated, message,
            "case {case:?}: expected {message:?}, got {stated:?}"
        );
    }
}

/// RULE: a required parameter whose modelled constraints admit a BLANK value — `Id` is
/// `RekognitionUniqueId`, `pattern ^[0-9A-Za-z]*$`, which the empty string satisfies — is
/// refused as a violated constraint on that parameter before any state is read:
/// `InvalidParameterException` naming the member, never the "not found" a lookup of the blank
/// value would have reported. The two classes mean opposite things to a caller, so the test
/// pairs the blank value with a well-formed one that really names nothing, and with the blank
/// value the member's own pattern refuses at the boundary.
#[tokio::test]
async fn a_blank_required_parameter_is_refused_as_a_parameter_violation() {
    let router = harness();
    let reply = call(&router, "GetCelebrityInfo", json!({ "Id": "" })).await;
    assert_eq!(
        reply.status, 400,
        "a blank parameter is refused, got {} with {:?}",
        reply.status, reply.body
    );
    // The class is named twice in a Rekognition error body — in the protocol envelope's
    // `__type` and in the shape's own `Code` member — and a client may read either.
    for named in [reply.error_code(), reply.string("Code").unwrap_or_default()] {
        assert_eq!(
            named, "InvalidParameterException",
            "expected InvalidParameterException, got {:?}",
            reply.body
        );
    }
    assert_eq!(
        reply.string("Message").as_deref(),
        Some("Id cannot be blank"),
        "the refusal names the member that was blank, got {:?}",
        reply.body
    );
    assert!(
        reply.field("Name").is_none() && reply.field("Urls").is_none(),
        "a refusal reports no celebrity, got {:?}",
        reply.body
    );
    // The empty string is the ONLY blank value `RekognitionUniqueId` admits: every other one
    // is outside its pattern and is refused at the boundary, before the handler runs at all.
    let whitespace = call(&router, "GetCelebrityInfo", json!({ "Id": "   " })).await;
    assert_eq!(
        whitespace.error_code(),
        "ValidationException",
        "a value outside the member's pattern is refused at the boundary, got {:?}",
        whitespace.body
    );
    assert_eq!(
        whitespace.string("message"),
        Some(one_error(&clause("   ", "id", &must_match("[0-9A-Za-z]*")))),
        "...in the constraint envelope, got {:?}",
        whitespace.body
    );
    // The same operation handed a well-formed identifier that names nothing still reports the
    // MISS, so the check above refuses the blank parameter rather than the lookup.
    let missing = call(&router, "GetCelebrityInfo", json!({ "Id": "0Zq9" })).await;
    assert_eq!(
        missing.status, 400,
        "an identifier the catalogue does not hold is refused, got {} with {:?}",
        missing.status, missing.body
    );
    assert_eq!(
        missing.error_code(),
        "ResourceNotFoundException",
        "an identifier the catalogue does not hold is a resource that cannot be found, got {:?}",
        missing.body
    );
    assert_eq!(
        missing.string("Message").as_deref(),
        Some("No Celebrity found with passed Id"),
        "the miss keeps its own wording, got {:?}",
        missing.body
    );
}
