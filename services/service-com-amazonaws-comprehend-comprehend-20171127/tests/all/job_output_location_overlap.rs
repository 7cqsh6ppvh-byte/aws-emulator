// SPDX-License-Identifier: CC0-1.0

//! Where an asynchronous analysis job may WRITE, relative to where it READS:
//! `Start*DetectionJob`'s reading of the pair `InputDataConfig$S3Uri` /
//! `OutputDataConfig$S3Uri`.
//!
//! THE RULE, asserted over a SET of location pairs and over every family whose
//! `Start*DetectionJob` is implemented rather than over one recorded submission: a
//! submission whose OUTPUT location lies under its INPUT location — the input S3 URI being
//! a prefix of the output S3 URI — is refused with HTTP 400, `InvalidRequestException` and
//! the service's fixed `INPUT_S3_URI_INVALID` sentence, and mints NO job, so the family's
//! `List*DetectionJobs` reports nothing under the refused `JobName`. A submission whose two
//! locations are in different buckets, or whose output is a sibling of the input — a
//! sibling whose name merely STARTS with the input's prefix included — is accepted and
//! mints a job.
//!
//! The pairs differ along what the rule generalises over: how deep the output sits under
//! the input, whether either URI carries a trailing separator, whether the input is the
//! bucket ROOT, whether the two URIs are identical, whether the output is a sibling or the
//! parent of the input, and whether the buckets differ. The REFUSAL sentence carries no
//! part of either URI, so the suite asserts the whole string and that neither bucket nor
//! prefix appears in it.

use serde_json::{json, Value};

use crate::comprehend_client::{error_code, error_message, Comprehend};

/// The error code the service refuses a submission whose locations overlap with: the
/// modelled client-input error every `Start*DetectionJob` declares.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";

/// The whole sentence that refusal carries. Fixed text: the refusal is about the RELATION
/// between the two locations, so nothing the caller submitted appears in it.
const INPUT_PREFIX_OF_OUTPUT_MESSAGE: &str =
    "INPUT_S3_URI_INVALID: Input S3 URI cannot be a prefix of Output S3 URI.";

/// The bucket both locations of a pair name, unless the pair is about two buckets.
const BUCKET: &str = "overlap-bucket";

/// One `Start*DetectionJob` family, with the members its own request requires and the
/// `List*DetectionJobs` that enumerates its jobs — `None` where that operation is still a
/// scaffold stub, so the "no job was minted" half is asserted through the families that
/// can answer it.
struct Family {
    start: &'static str,
    /// The `LanguageCode` the family's request requires, or `None` for the
    /// dominant-language family, whose job DETECTS the language, and for the
    /// document-classification family, whose model decides it.
    language_code: Option<&'static str>,
    /// Any further required member of this family's request, as `(member, value)`.
    extra: Option<(&'static str, &'static str)>,
    /// Whether a submission these locations do not overlap in MINTS a job. False for the
    /// document-classification family, whose submission must also name a custom
    /// classifier this account holds — a precondition read AFTER the locations, and one a
    /// fresh store satisfies for nobody — so for that family the accepted half of the
    /// rule is that the answer is not the overlap refusal.
    mints_job: bool,
    list: Option<&'static str>,
    properties_list: Option<&'static str>,
}

/// Every family whose `Start*DetectionJob` is implemented. The rule holds for each: the
/// reading is the one every family shares.
const FAMILIES: &[Family] = &[
    Family {
        start: "StartKeyPhrasesDetectionJob",
        language_code: Some("en"),
        extra: None,
        mints_job: true,
        list: Some("ListKeyPhrasesDetectionJobs"),
        properties_list: Some("KeyPhrasesDetectionJobPropertiesList"),
    },
    Family {
        start: "StartSentimentDetectionJob",
        language_code: Some("en"),
        extra: None,
        mints_job: true,
        list: Some("ListSentimentDetectionJobs"),
        properties_list: Some("SentimentDetectionJobPropertiesList"),
    },
    Family {
        start: "StartDominantLanguageDetectionJob",
        language_code: None,
        extra: None,
        mints_job: true,
        list: Some("ListDominantLanguageDetectionJobs"),
        properties_list: Some("DominantLanguageDetectionJobPropertiesList"),
    },
    Family {
        start: "StartTargetedSentimentDetectionJob",
        language_code: Some("en"),
        extra: None,
        mints_job: true,
        list: Some("ListTargetedSentimentDetectionJobs"),
        properties_list: Some("TargetedSentimentDetectionJobPropertiesList"),
    },
    Family {
        // `Mode` is `@required` on this family's request alone.
        start: "StartPiiEntitiesDetectionJob",
        language_code: Some("en"),
        extra: Some(("Mode", "ONLY_OFFSETS")),
        mints_job: true,
        // `ListPiiEntitiesDetectionJobs` is still a scaffold stub.
        list: None,
        properties_list: None,
    },
    Family {
        start: "StartEntitiesDetectionJob",
        language_code: Some("en"),
        extra: None,
        mints_job: true,
        // `ListEntitiesDetectionJobs` is still a scaffold stub.
        list: None,
        properties_list: None,
    },
    Family {
        // Classification is performed BY a custom classifier, which this submission must
        // name and this account must hold, so a submission past the locations is still
        // refused for the model it names rather than minting a job.
        start: "StartDocumentClassificationJob",
        language_code: None,
        extra: None,
        mints_job: false,
        // `ListDocumentClassificationJobs` is still a scaffold stub.
        list: None,
        properties_list: None,
    },
];

/// One pair of locations and whether the submission naming it is refused.
struct Pair {
    case: &'static str,
    input: &'static str,
    output: &'static str,
    refused: bool,
}

/// The pairs the rule is asserted over.
const PAIRS: &[Pair] = &[
    Pair {
        case: "the output one level under the input prefix",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/input/results/",
        refused: true,
    },
    Pair {
        case: "the output deep under the input prefix",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/input/2026/04/results/",
        refused: true,
    },
    Pair {
        case: "the input written without a trailing separator",
        input: "s3://overlap-bucket/input",
        output: "s3://overlap-bucket/input/results/",
        refused: true,
    },
    Pair {
        case: "the output written without a trailing separator",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/input/results",
        refused: true,
    },
    Pair {
        case: "two URIs naming the same place",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/input/",
        refused: true,
    },
    Pair {
        case: "the same place spelled with and without the separator",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/input",
        refused: true,
    },
    Pair {
        case: "the input naming the bucket root, which holds everything in it",
        input: "s3://overlap-bucket",
        output: "s3://overlap-bucket/results/",
        refused: true,
    },
    Pair {
        case: "the input naming the bucket root with a bare separator",
        input: "s3://overlap-bucket/",
        output: "s3://overlap-bucket/results/",
        refused: true,
    },
    Pair {
        case: "the input naming one object the output sits beside",
        input: "s3://overlap-bucket/corpus.txt",
        output: "s3://overlap-bucket/corpus.txt/out/",
        refused: true,
    },
    Pair {
        case: "a sibling prefix",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-bucket/results/",
        refused: false,
    },
    Pair {
        case: "a sibling whose name starts with the input's",
        input: "s3://overlap-bucket/corpus/",
        output: "s3://overlap-bucket/corpus-out/",
        refused: false,
    },
    Pair {
        case: "a sibling one segment deeper",
        input: "s3://overlap-bucket/in/2026/",
        output: "s3://overlap-bucket/in/2026-out/",
        refused: false,
    },
    Pair {
        case: "the output ABOVE the input, which the job does not read",
        input: "s3://overlap-bucket/in/deep/",
        output: "s3://overlap-bucket/in/",
        refused: false,
    },
    Pair {
        case: "the same prefix in another bucket",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-other/input/results/",
        refused: false,
    },
    Pair {
        case: "the bucket root of another bucket",
        input: "s3://overlap-bucket/input/",
        output: "s3://overlap-other/",
        refused: false,
    },
    Pair {
        case: "the input object named inside another bucket's prefix",
        input: "s3://overlap-bucket/corpus.txt",
        output: "s3://overlap-other/corpus.txt/out/",
        refused: false,
    },
];

/// The submission body for `family` naming `pair`'s locations under `job_name`.
///
/// Every member but the two locations is one the family accepts, so a refusal below can
/// only be about the pair.
fn submission(family: &Family, pair: &Pair, job_name: &str) -> Value {
    let mut body = json!({
        "JobName": job_name,
        "InputDataConfig": { "S3Uri": pair.input },
        "OutputDataConfig": { "S3Uri": pair.output },
        "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
    });
    if let Some(language_code) = family.language_code {
        body["LanguageCode"] = json!(language_code);
    }
    if let Some((member, value)) = family.extra {
        body[member] = json!(value);
    }
    body
}

/// The jobs `family` lists under `job_name`, for a family whose `List*DetectionJobs` is
/// implemented.
async fn listed(comprehend: &Comprehend, family: &Family, job_name: &str) -> Option<Vec<Value>> {
    let (list, properties_list) = (family.list?, family.properties_list?);
    let (status, body) = comprehend
        .call(list, &json!({ "Filter": { "JobName": job_name } }))
        .await;
    assert_eq!(
        status, 200,
        "case {list}/{job_name}: expected 200, got {status}: {body}"
    );
    Some(body[properties_list].as_array().cloned().unwrap_or_default())
}

#[tokio::test]
async fn an_output_location_under_the_input_location_mints_no_job() {
    for family in FAMILIES {
        for pair in PAIRS {
            // One emulator per submission, so what a family lists under the job name is
            // this submission's own.
            let comprehend = Comprehend::new();
            let job_name = "overlap-probe";
            let label = format!("{}: {}", family.start, pair.case);
            let (status, response) = comprehend
                .call(family.start, &submission(family, pair, job_name))
                .await;

            if !pair.refused {
                if !family.mints_job {
                    // This family's submission is refused for the model it must name,
                    // which is a precondition READ AFTER the locations: what the rule
                    // asserts here is that these locations are not the reason.
                    assert_ne!(
                        error_message(&response),
                        INPUT_PREFIX_OF_OUTPUT_MESSAGE,
                        "case {label:?}: these locations do not overlap, so the refusal \
                         must not be the overlap one, got {status}: {response}"
                    );
                    continue;
                }
                assert_eq!(
                    status, 200,
                    "case {label:?}: these locations do not overlap, expected 200, got \
                     {status}: {response}"
                );
                assert!(
                    response["JobId"].as_str().is_some_and(|id| !id.is_empty()),
                    "case {label:?}: an accepted submission mints a job, got {response}"
                );
                if let Some(page) = listed(&comprehend, family, job_name).await {
                    assert_eq!(
                        page.len(),
                        1,
                        "case {label:?}: expected the one job this submission minted, got \
                         {page:?}"
                    );
                }
                continue;
            }

            assert_eq!(
                status, 400,
                "case {label:?}: expected 400, got {status}: {response}"
            );
            assert_eq!(
                error_code(&response),
                INVALID_REQUEST_EXCEPTION,
                "case {label:?}: expected {INVALID_REQUEST_EXCEPTION}, got {response}"
            );
            let message = error_message(&response);
            assert_eq!(
                message, INPUT_PREFIX_OF_OUTPUT_MESSAGE,
                "case {label:?}: unexpected refusal sentence, got {message:?}"
            );
            // The sentence states the relation, never the locations: no part of either
            // URI is echoed back.
            for echoed in [BUCKET, pair.input, pair.output, job_name] {
                assert!(
                    !message.contains(echoed),
                    "case {label:?}: the refusal echoed {echoed:?}: {message:?}"
                );
            }
            // Nothing was persisted, so the family lists no job under the name the
            // refused submission carried.
            if let Some(page) = listed(&comprehend, family, job_name).await {
                assert!(
                    page.is_empty(),
                    "case {label:?}: a refused submission mints no job, got {page:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_overlap_is_read_before_the_submission_is_persisted() {
    // The relation between the two locations is a precondition of the REQUEST, so it is
    // answered whatever else the submission carries and whichever input format splits the
    // input: rows span the optional members a submission may set and both input formats.
    let comprehend = Comprehend::new();
    let overlapping = json!({
        "S3Uri": format!("s3://{BUCKET}/input/"),
        "InputFormat": "ONE_DOC_PER_LINE",
    });
    let rows: Vec<(&str, Value)> = vec![
        (
            "the required members alone",
            json!({
                "LanguageCode": "en",
                "InputDataConfig": { "S3Uri": format!("s3://{BUCKET}/input/") },
                "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/input/out/") },
                "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
            }),
        ),
        (
            "every optional member set",
            json!({
                "JobName": "overlap-full",
                "LanguageCode": "en",
                "InputDataConfig": overlapping,
                "OutputDataConfig": {
                    "S3Uri": format!("s3://{BUCKET}/input/out/"),
                    "KmsKeyId": "arn:aws:kms:eu-west-1:000000000000:key/9876-5432",
                },
                "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
                "VolumeKmsKeyId": "abcd1234-12ab-34cd-56ef-1234567890ab",
                "VpcConfig": {
                    "SecurityGroupIds": ["sg-00112233445566778"],
                    "Subnets": ["subnet-00112233445566778"],
                },
                "ClientRequestToken": "overlap-token",
                "Tags": [{ "Key": "team", "Value": "nlp" }],
            }),
        ),
        (
            "a document-reader input, which is its own refusal when the format differs",
            json!({
                "JobName": "overlap-reader",
                "LanguageCode": "en",
                "InputDataConfig": {
                    "S3Uri": format!("s3://{BUCKET}/input/"),
                    "InputFormat": "ONE_DOC_PER_FILE",
                    "DocumentReaderConfig": { "DocumentReadAction": "TEXTRACT_DETECT_DOCUMENT_TEXT" },
                },
                "OutputDataConfig": { "S3Uri": format!("s3://{BUCKET}/input/out/") },
                "DataAccessRoleArn": "arn:aws:iam::123456789012:role/ComprehendRole",
            }),
        ),
    ];

    for (case, body) in rows {
        let (status, response) = comprehend
            .call("StartKeyPhrasesDetectionJob", &body)
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            INVALID_REQUEST_EXCEPTION,
            "case {case:?}: expected {INVALID_REQUEST_EXCEPTION}, got {response}"
        );
        assert_eq!(
            error_message(&response),
            INPUT_PREFIX_OF_OUTPUT_MESSAGE,
            "case {case:?}: unexpected refusal sentence, got {response}"
        );
    }

    // Nothing above was persisted, under any name.
    let (status, body) = comprehend
        .call("ListKeyPhrasesDetectionJobs", &json!({}))
        .await;
    assert_eq!(status, 200, "the listing must answer, got {status}: {body}");
    let page = body["KeyPhrasesDetectionJobPropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        page.is_empty(),
        "expected no job at all from refused submissions, got {page:?}"
    );
}
