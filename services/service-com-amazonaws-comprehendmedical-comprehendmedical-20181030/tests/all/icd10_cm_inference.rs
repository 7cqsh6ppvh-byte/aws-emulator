// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ICD-10-CM inference: the synchronous `InferICD10CM` ontology
//! linking that places medical-condition mentions in clinical text and links each one to
//! the ICD-10-CM codes it could refer to, and the asynchronous job family
//! (`StartICD10CMInferenceJob` / `DescribeICD10CMInferenceJob` /
//! `StopICD10CMInferenceJob` / `ListICD10CMInferenceJobs`) that applies the SAME pass to
//! every document of a submitted
//! input folder.
//!
//! The rule under test for the synchronous operation is that the answer is computed from
//! the SUBMITTED TEXT: every
//! reported entity is a stretch of that text, its offsets delimit exactly the characters
//! it reports, the context around it decides its traits and attributes, and a text that
//! names no condition reports no entity. Each table below therefore spans a class of
//! input — several conditions, several written forms of one condition, both ends of the
//! accepted length, each context cue, each attribute type — rather than one document.
//!
//! The rule under test for the job family is that a started job's terminal status reports
//! what its RUN did: the documents under the submitted `InputDataConfig` are read, analysed
//! by that same pass and written back under the submitted `OutputDataConfig`, and the
//! stored record a describe reports is exactly what the start call was given. A LIST of the
//! family reports those same stored records: narrowed by every member the caller set on the
//! filter, in the order the filter documents, cut at `MaxResults` and resumed by the opaque
//! `NextToken` the previous page returned.
//!
//! Every request goes over the wire the service actually speaks (awsJson1_1, `POST /`
//! with `X-Amz-Target: ComprehendMedical_20181030.<Operation>`) through the same
//! `MultiServiceRouter` the emulator's front doors use, so these tests exercise routing,
//! validation, the handler and serialization together.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The `X-Amz-Target` prefix from the service's wire protocol.
const TARGET_PREFIX: &str = "ComprehendMedical_20181030";

/// A router carrying only this service, over its own engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_comprehendmedical_comprehendmedical_20181030::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Call `operation` with `body` and return the HTTP status and the parsed JSON answer.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header("content-type", "application/x-amz-json-1.1")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Infer against `text` and return the whole answer, asserting the call succeeded.
async fn infer(router: &MultiServiceRouter, text: &str) -> Value {
    let (status, answer) = call(router, "InferICD10CM", &json!({"Text": text})).await;
    assert_eq!(
        status, 200,
        "case {text:?}: expected 200, got {status} {answer}"
    );
    answer
}

/// The entities of an answer.
fn entities(answer: &Value) -> Vec<Value> {
    answer["Entities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("an answer must carry an Entities list, got {answer}"))
}

/// The characters `begin..end` of `text`, which is what a reported offset pair
/// delimits: the modelled `BeginOffset`/`EndOffset` are 0-based character offsets, and a
/// character of this service's offsets is a UTF-16 code unit, so a character outside the
/// Basic Multilingual Plane advances an offset by two.
fn by_characters(text: &str, begin: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let begin = begin.min(units.len());
    let end = end.clamp(begin, units.len());
    String::from_utf16_lossy(units.get(begin..end).unwrap_or_default())
}

/// Every offset pair in `answer` delimits exactly the `Text` it is reported with, on
/// entities and on their attributes alike.
fn assert_offsets_delimit_their_text(case: &str, text: &str, answer: &Value) {
    for entity in entities(answer) {
        let mut spans = vec![entity.clone()];
        spans.extend(
            entity["Attributes"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        for span in spans {
            let reported = span["Text"].as_str().unwrap_or_default();
            let begin = span["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = span["EndOffset"].as_u64().unwrap_or_default() as usize;
            let written = by_characters(text, begin, end);
            assert_eq!(
                written, reported,
                "case {case:?}: the offsets {begin}..{end} must delimit the reported text, \
                 got {written:?} for {reported:?} in {span}"
            );
        }
    }
}

/// Whether `code` is written the way an ICD-10-CM code is: a letter, two digits, and
/// optionally a dotted extension. Source: the structure of the ICD-10-CM tabular list
/// (a category of one letter and two characters, optionally extended after a period).
fn is_icd10cm_code(code: &str) -> bool {
    let characters: Vec<char> = code.chars().collect();
    if characters.len() < 3 {
        return false;
    }
    if !characters[0].is_ascii_uppercase()
        || !characters[1].is_ascii_digit()
        || !characters[2].is_ascii_alphanumeric()
    {
        return false;
    }
    match characters.len() {
        3 => true,
        _ => {
            characters[3] == '.'
                && characters.len() > 4
                && characters[4..].iter().all(|c| c.is_ascii_alphanumeric())
        }
    }
}

/// The names of an entity's or attribute's traits.
fn trait_names(span: &Value) -> Vec<String> {
    span["Traits"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry["Name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A medical-condition mention is reported as the stretch of text that names it, typed
/// `DX_NAME` in the `MEDICAL_CONDITION` category, and linked to the ICD-10-CM concepts
/// that mention could refer to — most likely first.
///
/// The rows span several body systems, several written forms of one condition (full
/// name, short name, abbreviation), and both a diagnosis name and a symptom name, so a
/// handler that answered for one document rather than computing from the text fails
/// here.
#[tokio::test]
async fn a_condition_mention_is_linked_to_its_icd10cm_concepts() {
    let router = router();
    // (text, the mention as written, the code a coder reaches first, the trait a bare
    // mention licenses)
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        (
            "Patient has type 2 diabetes mellitus.",
            "diabetes mellitus",
            "E11.9",
            "DIAGNOSIS",
        ),
        (
            "The patient was diagnosed with diabetes.",
            "diabetes",
            "E11.9",
            "DIAGNOSIS",
        ),
        ("History of T2DM.", "T2DM", "E11.9", "DIAGNOSIS"),
        (
            "Patient has type 1 diabetes.",
            "diabetes",
            "E10.9",
            "DIAGNOSIS",
        ),
        ("Known hypertension.", "hypertension", "I10", "DIAGNOSIS"),
        ("He has COPD.", "COPD", "J44.9", "DIAGNOSIS"),
        (
            "Treated for a urinary tract infection.",
            "urinary tract infection",
            "N39.0",
            "DIAGNOSIS",
        ),
        ("Patient reports fever.", "fever", "R50.9", "SYMPTOM"),
        ("Cough noted.", "Cough", "R05.9", "SYMPTOM"),
        (
            "Pitting edema on examination.",
            "edema",
            "R60.9",
            "SIGN",
        ),
    ];

    for (text, mention, code, base_trait) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = found
            .iter()
            .find(|entity| entity["Text"].as_str() == Some(mention))
            .unwrap_or_else(|| {
                panic!("case {text:?}: expected the mention {mention:?}, got {answer}")
            });
        assert_eq!(
            entity["Category"].as_str(),
            Some("MEDICAL_CONDITION"),
            "case {text:?}: a condition is in the MEDICAL_CONDITION category, got {entity}"
        );
        assert_eq!(
            entity["Type"].as_str(),
            Some("DX_NAME"),
            "case {text:?}: a condition mention is typed DX_NAME, got {entity}"
        );
        let score = entity["Score"].as_f64().unwrap_or_default();
        assert!(
            score > 0.0 && score <= 1.0,
            "case {text:?}: the confidence must be in (0, 1], got {score}"
        );
        let concepts = entity["ICD10CMConcepts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            concepts.first().and_then(|concept| concept["Code"].as_str()),
            Some(code),
            "case {text:?}: expected {code} first, got {entity}"
        );
        assert!(
            trait_names(entity).contains(&base_trait.to_string()),
            "case {text:?}: expected the trait {base_trait}, got {:?}",
            trait_names(entity)
        );
        assert_offsets_delimit_their_text(text, text, &answer);
    }
}

/// Every candidate an entity reports is a well-formed ICD-10-CM code with its long
/// description, the list is ordered by descending likelihood, and it is bounded.
#[tokio::test]
async fn concept_candidates_are_well_formed_ranked_and_bounded() {
    let router = router();
    let cases = [
        "Patient has diabetes, hypertension and asthma.",
        "Reports chest pain and shortness of breath.",
        "Assessment: congestive heart failure with chronic kidney disease.",
        "Patient has a migraine and reports nausea.",
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        assert!(
            !found.is_empty(),
            "case {text:?}: the text names conditions, got {answer}"
        );
        for entity in found {
            let concepts = entity["ICD10CMConcepts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !concepts.is_empty() && concepts.len() <= 5,
                "case {text:?}: expected between 1 and 5 candidates, got {}",
                concepts.len()
            );
            let mut previous = f64::INFINITY;
            for concept in &concepts {
                let code = concept["Code"].as_str().unwrap_or_default();
                assert!(
                    is_icd10cm_code(code),
                    "case {text:?}: {code:?} is not written as an ICD-10-CM code"
                );
                assert!(
                    concept["Description"]
                        .as_str()
                        .is_some_and(|description| !description.is_empty()),
                    "case {text:?}: every candidate carries its long description, got {concept}"
                );
                let score = concept["Score"].as_f64().unwrap_or_default();
                assert!(
                    score > 0.0 && score < previous,
                    "case {text:?}: candidate scores must descend, got {score} after {previous}"
                );
                previous = score;
            }
        }
    }
}

/// A longer written form of the same concept is a more specific mention of it, so it is
/// reported with the higher confidence.
#[tokio::test]
async fn a_more_specific_written_form_is_reported_with_more_confidence() {
    let router = router();
    let pairs = [
        ("Patient has diabetes.", "Patient has type 2 diabetes."),
        (
            "Patient has type 2 diabetes.",
            "Patient has type 2 diabetes mellitus.",
        ),
    ];
    for (shorter, longer) in pairs {
        let short_score = entities(&infer(&router, shorter).await)[0]["Score"]
            .as_f64()
            .unwrap_or_default();
        let long_score = entities(&infer(&router, longer).await)[0]["Score"]
            .as_f64()
            .unwrap_or_default();
        assert!(
            long_score > short_score,
            "case {longer:?} against {shorter:?}: the more specific mention must score \
             higher, got {long_score} against {short_score}"
        );
    }
}

/// Offsets are CHARACTER offsets into the submitted text, not byte offsets: a text
/// carrying multi-byte characters before the mention still reports offsets that
/// delimit it.
#[tokio::test]
async fn offsets_are_character_offsets_into_the_submitted_text() {
    let router = router();
    let cases = [
        "Patient reports fever.",
        "Patiënt — naïve to treatment — reports fever.",
        "\u{1f321} 39°C: fever.",
        "Notes:\n  severe left chest pain\n  chronic cough",
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        assert!(
            !entities(&answer).is_empty(),
            "case {text:?}: the text names a condition, got {answer}"
        );
        assert_offsets_delimit_their_text(text, text, &answer);
    }
}

/// The words around a mention license its contextual traits, and a cue never reaches
/// past the clause it is written in.
#[tokio::test]
async fn context_cues_license_the_traits_they_scope() {
    let router = router();
    // (text, the mention, the trait the context licenses)
    let cases: Vec<(&str, &str, &str)> = vec![
        ("Patient denies chest pain.", "chest pain", "NEGATION"),
        ("No fever.", "fever", "NEGATION"),
        ("Negative for pneumonia.", "pneumonia", "NEGATION"),
        ("Family history of diabetes.", "diabetes", "PERTAINS_TO_FAMILY"),
        ("Mother had a stroke.", "stroke", "PERTAINS_TO_FAMILY"),
        ("At risk of diabetes.", "diabetes", "HYPOTHETICAL"),
        ("Possible pneumonia.", "pneumonia", "LOW_CONFIDENCE"),
        ("Suspected influenza.", "influenza", "LOW_CONFIDENCE"),
    ];
    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = found
            .iter()
            .find(|entity| entity["Text"].as_str() == Some(mention))
            .unwrap_or_else(|| {
                panic!("case {text:?}: expected the mention {mention:?}, got {answer}")
            });
        assert!(
            trait_names(entity).contains(&expected.to_string()),
            "case {text:?}: expected the trait {expected}, got {:?}",
            trait_names(entity)
        );
    }

    // A mention with nothing hedging it carries only the trait its own written form
    // licenses, and a cue in one clause does not reach the next.
    for (text, mention) in [
        ("Patient has pneumonia.", "pneumonia"),
        ("No fever. Patient has pneumonia.", "pneumonia"),
    ] {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = found
            .iter()
            .find(|entity| entity["Text"].as_str() == Some(mention))
            .unwrap_or_else(|| {
                panic!("case {text:?}: expected the mention {mention:?}, got {answer}")
            });
        assert_eq!(
            trait_names(entity),
            vec!["DIAGNOSIS".to_string()],
            "case {text:?}: nothing in this clause hedges the mention, got {entity}"
        );
    }
}

/// One attribute row: the modelled attribute type and the modifier as it is written.
type ExpectedAttribute = (&'static str, &'static str);

/// One case of the attribute table: the text, the mention, and the attributes the
/// mention must carry.
type AttributeCase = (&'static str, &'static str, Vec<ExpectedAttribute>);

/// A modifier standing beside a mention is reported as an attribute of it, with the
/// attribute type its vocabulary carries and the relationship that type has to a
/// condition.
#[tokio::test]
async fn a_modifier_beside_a_mention_is_reported_as_its_attribute() {
    let router = router();
    // (text, the mention, the attribute type -> the modifier as written)
    let cases: Vec<AttributeCase> = vec![
        (
            "Severe left chest pain.",
            "chest pain",
            vec![("QUALITY", "Severe"), ("DIRECTION", "left")],
        ),
        (
            "Chronic cough for three weeks.",
            "cough",
            vec![("ACUITY", "Chronic"), ("TIME_TO_DX_NAME", "three weeks")],
        ),
        (
            "Left lower lung pneumonia.",
            "pneumonia",
            vec![
                ("DIRECTION", "Left"),
                ("DIRECTION", "lower"),
                ("SYSTEM_ORGAN_SITE", "lung"),
            ],
        ),
        (
            "Two seizure episodes yesterday.",
            "seizure",
            vec![("QUANTITY", "Two"), ("TIME_TO_DX_NAME", "yesterday")],
        ),
    ];

    // How the modelled relationship type reports each attribute type.
    let relationship = BTreeMap::from([
        ("QUALITY", "QUALITY"),
        ("SYSTEM_ORGAN_SITE", "SYSTEM_ORGAN_SITE"),
        ("DIRECTION", "OVERLAP"),
        ("ACUITY", "OVERLAP"),
        ("QUANTITY", "OVERLAP"),
        ("TIME_TO_DX_NAME", "OVERLAP"),
    ]);

    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = found
            .iter()
            .find(|entity| entity["Text"].as_str() == Some(mention))
            .unwrap_or_else(|| {
                panic!("case {text:?}: expected the mention {mention:?}, got {answer}")
            });
        let attributes = entity["Attributes"].as_array().cloned().unwrap_or_default();
        for (attribute_type, written) in expected {
            let attribute = attributes
                .iter()
                .find(|attribute| {
                    attribute["Type"].as_str() == Some(attribute_type)
                        && attribute["Text"].as_str() == Some(written)
                })
                .unwrap_or_else(|| {
                    panic!(
                        "case {text:?}: expected a {attribute_type} attribute {written:?}, \
                         got {entity}"
                    )
                });
            assert_eq!(
                attribute["RelationshipType"].as_str(),
                relationship.get(attribute_type).copied(),
                "case {text:?}: wrong relationship for {attribute_type}, got {attribute}"
            );
            for member in ["Score", "RelationshipScore"] {
                let value = attribute[member].as_f64().unwrap_or_default();
                assert!(
                    value > 0.0 && value <= 1.0,
                    "case {text:?}: {member} must be in (0, 1], got {value} in {attribute}"
                );
            }
        }
        assert_offsets_delimit_their_text(text, text, &answer);
    }
}

/// A text that names no medical condition reports no entity — and the response still
/// reports the model version, in the format the model documents.
#[tokio::test]
async fn a_text_with_no_condition_reports_no_entity() {
    let router = router();
    let cases = [
        "The weather is fine today.",
        "Patient is 44 years old and lives alone.",
        "Follow up in two weeks.",
        "a",
        &"a".repeat(10_000),
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        assert_eq!(
            entities(&answer),
            Vec::<Value>::new(),
            "case {:?}: nothing in this text names a condition, got {answer}",
            &text[..text.len().min(40)]
        );
        let version = answer["ModelVersion"].as_str().unwrap_or_default();
        let parts: Vec<&str> = version.split('.').collect();
        assert!(
            parts.len() == 3 && parts.iter().all(|part| {
                !part.is_empty() && part.chars().all(|digit| digit.is_ascii_digit())
            }),
            "the model version must be written n.n.n, got {version:?}"
        );
        assert!(
            answer["PaginationToken"].is_null(),
            "nothing was truncated, so no page token is reported, got {answer}"
        );
    }
}

/// Several mentions in one text are reported in the order they are written, and every
/// `Id` in the response — entities and attributes alike — is unique and increasing, as
/// the modelled member documents.
#[tokio::test]
async fn mentions_are_ordered_and_every_id_is_unique_and_increasing() {
    let router = router();
    let text = "Patient with chronic asthma reports severe chest pain and fever. \
                History of type 2 diabetes mellitus and hypertension.";
    let answer = infer(&router, text).await;
    let found = entities(&answer);
    assert!(
        found.len() >= 5,
        "the text names five conditions, got {} in {answer}",
        found.len()
    );

    let offsets: Vec<u64> = found
        .iter()
        .map(|entity| entity["BeginOffset"].as_u64().unwrap_or_default())
        .collect();
    let mut sorted = offsets.clone();
    sorted.sort_unstable();
    assert_eq!(
        offsets, sorted,
        "entities must be reported in the order they are written, got {offsets:?}"
    );

    // `Id` numbers the spans of the document in the order they are WRITTEN, entities and
    // their attributes sharing the one sequence, so the ids rise with the offsets rather
    // than with the order the entity list nests them in.
    let mut spans: Vec<(i64, i64)> = Vec::new();
    for entity in &found {
        spans.push((
            entity["BeginOffset"].as_i64().unwrap_or_default(),
            entity["Id"].as_i64().unwrap_or_default(),
        ));
        for attribute in entity["Attributes"].as_array().cloned().unwrap_or_default() {
            spans.push((
                attribute["BeginOffset"].as_i64().unwrap_or_default(),
                attribute["Id"].as_i64().unwrap_or_default(),
            ));
        }
    }
    spans.sort_unstable();
    let ids: Vec<i64> = spans.iter().map(|(_, id)| *id).collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        unique.len(),
        ids.len(),
        "every Id in one response is unique, got {ids:?}"
    );
    assert!(
        ids.first().is_some_and(|first| *first >= 1),
        "the first Id of one response is at least 1, got {ids:?}"
    );
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "the Ids of one response increase with the offsets of the spans they number, got \
         {spans:?}"
    );
    assert_offsets_delimit_their_text("several mentions", text, &answer);
}

/// The inference reads nothing and writes nothing: the same text always gets the same
/// answer, whatever was inferred in between.
#[tokio::test]
async fn the_same_text_always_gets_the_same_answer() {
    let router = router();
    let text = "Patient denies chest pain but reports chronic cough for three weeks.";
    let first = infer(&router, text).await;
    let _ = infer(&router, "Known hypertension and type 2 diabetes mellitus.").await;
    let second = infer(&router, text).await;
    assert_eq!(
        first, second,
        "case {text:?}: inference holds no state, so the answer must not change"
    );
}

/// A text outside the modelled length is refused with this service's own client error,
/// and the longest accepted text is still served.
#[tokio::test]
async fn a_text_outside_the_modelled_length_is_refused() {
    let router = router();
    let cases: Vec<(&str, String, u16, &str)> = vec![
        ("empty text", String::new(), 400, "InvalidRequestException"),
        (
            "one character, the shortest accepted text",
            "a".to_string(),
            200,
            "",
        ),
        (
            "10000 characters, the longest accepted text",
            format!("{} diabetes", "a".repeat(10_000 - " diabetes".len())),
            200,
            "",
        ),
        (
            "10001 characters, one past the limit",
            "a".repeat(10_001),
            400,
            "TextSizeLimitExceededException",
        ),
    ];
    for (name, text, expected_status, expected_code) in cases {
        let (status, answer) = call(&router, "InferICD10CM", &json!({"Text": text})).await;
        assert_eq!(
            status, expected_status,
            "case {name:?}: expected {expected_status}, got {status} {answer}"
        );
        if expected_status == 400 {
            assert_eq!(
                answer["__type"].as_str(),
                Some(expected_code),
                "case {name:?}: expected {expected_code}, got {answer}"
            );
        } else {
            assert!(
                answer["Entities"].is_array(),
                "case {name:?}: an accepted text is analysed, got {answer}"
            );
        }
    }
}

// The asynchronous ICD-10-CM inference job family: `StartICD10CMInferenceJob` records and
// runs a job, `DescribeICD10CMInferenceJob` reports the stored record,
// `StopICD10CMInferenceJob` asks a job that has not finished to stop, and
// `ListICD10CMInferenceJobs` pages through the family's jobs.

/// The Region the job calls are scoped to, and the one object storage is addressed to: a
/// call carrying no SigV4 credential scope is scoped to the service's default Region.
const JOB_REGION: &str = "us-east-1";

/// The statuses the model's `JobStatus` enum calls finished, for the poll below.
const TERMINAL_STATUSES: &[&str] = &["COMPLETED", "PARTIAL_SUCCESS", "FAILED", "STOPPED"];

/// How long a poll waits for a job to finish before the test gives up.
///
/// Deliberately generous: the job's own spans are fractions of a second, and this bound is
/// only here so a wedged run fails the test instead of hanging it.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks at a job.
///
/// `std::thread::sleep` rather than `tokio::time::sleep`: the workspace pins tokio without
/// its `time` feature, and each test awaits nothing else while it waits.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The `DataAccessRoleArn` every submission here names. No IAM is mounted beside this
/// service in this suite, so nothing is KNOWN about the role and no submission is refused
/// for it: how a role is resolved has its own suites.
const JOB_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/CMBatchRole";

/// This service mounted beside the object storage its jobs read and write, on ONE shared
/// engine, plus an S3 client over the router's own in-process callback — the very seam a
/// job's run reaches object storage through.
struct JobEmulator {
    router: MultiServiceRouter,
    s3: ::aws_sdk_s3::Client,
}

impl JobEmulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_comprehendmedical_comprehendmedical_20181030::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        let callback = EmbeddedEmulator::from_router(router.clone());
        let s3 = ::service_common::s3_client::s3_client(&callback, JOB_REGION);
        Self { router, s3 }
    }

    /// Create `bucket` through S3's own `CreateBucket`, accepting one this account already
    /// holds so a row may name a bucket an earlier row created.
    async fn create_bucket(&self, case: &str, bucket: &str) {
        if let Err(error) = self.s3.create_bucket().bucket(bucket).send().await {
            let already_held = error
                .as_service_error()
                .is_some_and(|service| service.is_bucket_already_owned_by_you());
            assert!(
                already_held,
                "setup for case {case:?}: S3 must create {bucket}: {error:?}"
            );
        }
    }

    /// Stage one document at `bucket`/`key` through S3's own `PutObject`.
    async fn put_object(&self, case: &str, bucket: &str, key: &str, body: &[u8]) {
        self.s3
            .put_object()
            .bucket(bucket)
            .key(key)
            .body(::aws_sdk_s3::primitives::ByteStream::from(body.to_vec()))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup for case {case:?}: S3 must hold s3://{bucket}/{key}: {error:?}")
            });
    }

    /// The object at `bucket`/`key`, or `None` when the store holds nothing there.
    async fn object(&self, bucket: &str, key: &str) -> Option<Vec<u8>> {
        let answer = self
            .s3
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .ok()?;
        let body = answer.body.collect().await.ok()?;
        Some(body.into_bytes().to_vec())
    }

    /// Every key under `bucket`/`prefix`.
    async fn keys_under(&self, bucket: &str, prefix: &str) -> Vec<String> {
        self.s3
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .send()
            .await
            .map(|page| {
                page.contents()
                    .iter()
                    .filter_map(|object| object.key().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Start an ICD-10-CM inference job with `body`, whatever the service answers.
    async fn start(&self, body: &Value) -> (u16, Value) {
        call(&self.router, "StartICD10CMInferenceJob", body).await
    }

    /// Start an ICD-10-CM inference job with `body` and return the `JobId` it minted.
    async fn start_job(&self, case: &str, body: &Value) -> String {
        let (status, answer) = self.start(body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: starting a job must answer 200, got {status} {answer}"
        );
        answer["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {answer}"))
            .to_string()
    }

    /// Describe an ICD-10-CM inference job, whatever the service answers.
    async fn describe(&self, job_id: &str) -> (u16, Value) {
        call(
            &self.router,
            "DescribeICD10CMInferenceJob",
            &json!({"JobId": job_id}),
        )
        .await
    }

    /// The `ComprehendMedicalAsyncJobProperties` of a job that must be describable.
    async fn properties(&self, case: &str, job_id: &str) -> Value {
        let (status, answer) = self.describe(job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describing {job_id} must answer 200, got {status} {answer}"
        );
        answer["ComprehendMedicalAsyncJobProperties"].clone()
    }

    /// Look at the job until it reports a terminal status, or the deadline passes.
    ///
    /// Waits for the CONDITION rather than for a span: the job finishes when the clock owes
    /// it its terminal status, and the loop simply looks again until it does.
    async fn poll_until_terminal(&self, case: &str, job_id: &str) -> Value {
        let started = Instant::now();
        loop {
            let properties = self.properties(case, job_id).await;
            let status = properties["JobStatus"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if TERMINAL_STATUSES.contains(&status.as_str()) {
                return properties;
            }
            assert!(
                started.elapsed() < TERMINAL_DEADLINE,
                "case {case:?}: the job never reached a terminal status, last seen {status:?} \
                 in {properties}"
            );
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// The entities the SYNCHRONOUS linking reports for `text`, which is the analysis a run
    /// writes for a document holding that text.
    async fn linked_entities(&self, case: &str, text: &str) -> Value {
        let (status, answer) = call(&self.router, "InferICD10CM", &json!({"Text": text})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: InferICD10CM must answer 200, got {status} {answer}"
        );
        answer["Entities"].clone()
    }
}

/// A start body carrying everything the model requires, plus `extra`.
///
/// The required members are the model's own: `InputDataConfig`, `OutputDataConfig`,
/// `DataAccessRoleArn` and `LanguageCode`
/// (`smithy_query(query="operation",operation="StartICD10CMInferenceJob")`).
fn job_body(input: Value, output: Value, extra: Vec<(&str, Value)>) -> Value {
    let mut body = json!({
        "InputDataConfig": input,
        "OutputDataConfig": output,
        "DataAccessRoleArn": JOB_ROLE_ARN,
        "LanguageCode": "en",
    });
    for (member, value) in extra {
        body[member] = value;
    }
    body
}

/// The directory a run writes its output into: the submitted prefix, then a directory
/// named for the account, the analysis and the job id (`OutputDataConfig$S3Key`: the
/// service "creates an output directory using the job ID").
fn job_output_directory(output_key: Option<&str>, job_id: &str) -> String {
    let prefix = match output_key.unwrap_or("").trim_end_matches('/') {
        "" => String::new(),
        trimmed => format!("{trimmed}/"),
    };
    format!(
        "{prefix}{}-ICD10CMInference-{job_id}/",
        ::emulator_server::emulator_account_id()
    )
}

/// A row's case as a `JobName` the model admits: its `JobName` pattern
/// (`^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$`) lists no comma, so a case sentence contributes its
/// words alone.
fn job_name(case: &str) -> String {
    case.chars()
        .filter(|character| character.is_alphanumeric() || *character == ' ')
        .collect()
}

/// One document a row stages, and the condition its analysis must place.
struct JobDocument {
    key: &'static str,
    text: &'static str,
    /// The `Text` of one `DX_NAME` entity the analysis of this document reports, or `None`
    /// for a document naming no condition at all.
    mention: Option<&'static str>,
}

/// One row of the run table.
struct JobRunCase {
    case: &'static str,
    input_bucket: &'static str,
    input_prefix: &'static str,
    output_bucket: &'static str,
    output_key: Option<&'static str>,
    documents: Vec<JobDocument>,
}

/// RULE: a batch inference job's terminal status reports what its run actually did — a run
/// that read every document under the submitted `InputDataConfig`, analysed each one's text
/// and wrote that analysis back under the submitted `OutputDataConfig` prefix reaches
/// `COMPLETED` and reports the path of the file describing those results. The analysis
/// written for a document is the SAME ontology linking the synchronous `InferICD10CM`
/// answers with, so the output of a job is the ICD-10-CM entities of that document's own
/// text — and the stored record a describe reports is exactly what the start call was
/// given.
///
/// The rows span what the rule generalises over: how many documents an input holds and how
/// they are keyed, how deep the input folder is, whether input and output share a bucket,
/// whether an output prefix was given at all, and what the documents say (including a
/// document naming no condition).
#[tokio::test]
async fn a_completed_icd10cm_job_wrote_the_analysis_of_every_input_document() {
    let rows = vec![
        JobRunCase {
            case: "one document under an input prefix",
            input_bucket: "icd10-run-one",
            input_prefix: "input/",
            output_bucket: "icd10-run-one",
            output_key: Some("output/"),
            documents: vec![JobDocument {
                key: "input/doc.txt",
                text: "The patient has type 2 diabetes mellitus and reports fatigue.",
                mention: Some("diabetes mellitus"),
            }],
        },
        JobRunCase {
            case: "several documents one of them under a nested key",
            input_bucket: "icd10-run-many",
            input_prefix: "corpus/",
            output_bucket: "icd10-run-many",
            output_key: Some("results/icd10/"),
            documents: vec![
                JobDocument {
                    key: "corpus/first.txt",
                    text: "History of asthma since childhood.",
                    mention: Some("asthma"),
                },
                JobDocument {
                    key: "corpus/deeper/second.txt",
                    text: "Admitted with pneumonia two days ago.",
                    mention: Some("pneumonia"),
                },
                JobDocument {
                    key: "corpus/third.txt",
                    text: "Blood pressure was stable throughout.",
                    mention: None,
                },
            ],
        },
        JobRunCase {
            case: "input and output in different buckets",
            input_bucket: "icd10-run-in",
            input_prefix: "docs/",
            output_bucket: "icd10-run-out",
            output_key: Some("analysed/"),
            documents: vec![JobDocument {
                key: "docs/note.txt",
                text: "Known hypertension, treated.",
                mention: Some("hypertension"),
            }],
        },
        JobRunCase {
            case: "no output prefix at all",
            input_bucket: "icd10-run-root",
            input_prefix: "in/",
            output_bucket: "icd10-run-root",
            output_key: None,
            documents: vec![JobDocument {
                key: "in/note.txt",
                text: "Patient reports influenza last winter.",
                mention: Some("influenza"),
            }],
        },
    ];

    let emulator = JobEmulator::new();
    for row in &rows {
        let case = row.case;
        emulator.create_bucket(case, row.input_bucket).await;
        emulator.create_bucket(case, row.output_bucket).await;
        for document in &row.documents {
            emulator
                .put_object(case, row.input_bucket, document.key, document.text.as_bytes())
                .await;
        }

        let mut output = json!({"S3Bucket": row.output_bucket});
        if let Some(output_key) = row.output_key {
            output["S3Key"] = json!(output_key);
        }
        let name = job_name(case);
        let input = json!({"S3Bucket": row.input_bucket, "S3Key": row.input_prefix});
        let job_id = emulator
            .start_job(
                case,
                &job_body(
                    input.clone(),
                    output.clone(),
                    vec![("JobName", json!(name))],
                ),
            )
            .await;

        let properties = emulator.poll_until_terminal(case, &job_id).await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: a run that read and wrote its documents must report COMPLETED, got \
             {properties}"
        );
        // The describe reports the stored record: the submission, read back member for
        // member, under the id the start call minted.
        for (member, expected) in [
            ("JobId", json!(job_id)),
            ("JobName", json!(name)),
            ("InputDataConfig", input),
            ("LanguageCode", json!("en")),
            ("DataAccessRoleArn", json!(JOB_ROLE_ARN)),
        ] {
            assert_eq!(
                properties[member], expected,
                "case {case:?}: expected {member} {expected}, got {properties}"
            );
        }
        assert_eq!(
            properties["OutputDataConfig"]["S3Bucket"].as_str(),
            Some(row.output_bucket),
            "case {case:?}: the submitted output bucket is reported back, got {properties}"
        );
        assert!(
            properties["ModelVersion"]
                .as_str()
                .is_some_and(|version| !version.is_empty()),
            "case {case:?}: a job names the model that analysed it, got {properties}"
        );
        assert!(
            properties["EndTime"].as_f64() > properties["SubmitTime"].as_f64(),
            "case {case:?}: a finished job carries an EndTime after its SubmitTime, got \
             {properties}"
        );

        // The analysed output of each document, where the submitted prefix says it is.
        let directory = job_output_directory(row.output_key, &job_id);
        for document in &row.documents {
            let relative = document
                .key
                .strip_prefix(row.input_prefix)
                .filter(|relative| !relative.is_empty())
                .unwrap_or_else(|| document.key.rsplit('/').next().unwrap_or(document.key));
            let output_key = format!("{directory}{relative}.out");
            let written = emulator
                .object(row.output_bucket, &output_key)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the analysis of {} at s3://{}/{output_key}, \
                         found nothing",
                        document.key, row.output_bucket,
                    )
                });
            let analysed: Value = serde_json::from_slice(&written).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the output at s3://{}/{output_key} must be JSON ({error}): \
                     {:?}",
                    row.output_bucket,
                    String::from_utf8_lossy(&written),
                )
            });
            // The analysis written for a document is the SAME pass the synchronous
            // operation answers with, member for member.
            let synchronous = emulator.linked_entities(case, document.text).await;
            assert_eq!(
                analysed["Entities"], synchronous,
                "case {case:?}: the output for {} must carry the entities the synchronous \
                 linking reports, got {analysed}",
                document.key,
            );
            let placed: BTreeSet<String> = analysed["Entities"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter(|entity| entity["Type"].as_str() == Some("DX_NAME"))
                .map(|entity| entity["Text"].as_str().unwrap_or_default().to_string())
                .collect();
            match document.mention {
                Some(mention) => assert!(
                    placed.contains(mention),
                    "case {case:?}: the analysis of {} must place {mention:?}, got {placed:?}",
                    document.key,
                ),
                None => assert!(
                    placed.is_empty(),
                    "case {case:?}: a document naming no condition places none, got {placed:?}"
                ),
            }
            assert_eq!(
                analysed["ModelVersion"].as_str().map(str::is_empty),
                Some(false),
                "case {case:?}: the output for {} names the model that analysed it, got \
                 {analysed}",
                document.key,
            );
        }

        // The file describing the results, which is what `ManifestFilePath` points at.
        let manifest_path = properties["ManifestFilePath"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: a completed job reports a manifest, got {properties}")
            })
            .to_string();
        let expected_path = format!("s3://{}/{directory}Manifest.json", row.output_bucket);
        assert_eq!(
            manifest_path, expected_path,
            "case {case:?}: expected the manifest at {expected_path}, got {manifest_path}"
        );
        let manifest = emulator
            .object(row.output_bucket, &format!("{directory}Manifest.json"))
            .await
            .unwrap_or_else(|| {
                panic!("case {case:?}: the reported manifest {manifest_path} must exist")
            });
        let manifest: Value = serde_json::from_slice(&manifest)
            .unwrap_or_else(|error| panic!("case {case:?}: the manifest must be JSON: {error}"));
        assert_eq!(
            manifest["DocumentCount"].as_u64(),
            Some(row.documents.len() as u64),
            "case {case:?}: the manifest must count the documents analysed, got {manifest}"
        );
        assert_eq!(
            manifest["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: the manifest must name its own job, got {manifest}"
        );

        // Nothing else was written under the job's directory: one output file per
        // document, plus the manifest.
        let written = emulator.keys_under(row.output_bucket, &directory).await;
        assert_eq!(
            written.len(),
            row.documents.len() + 1,
            "case {case:?}: expected one output file per document and one manifest, got \
             {written:?}"
        );
    }
}

/// One row of the input-location table: what the submission names as its input folder, and
/// whether the object storage beside this service holds a document under it.
struct JobInputCase {
    case: &'static str,
    /// The bucket the row submits, which a row may point at one this account does not hold.
    bucket: &'static str,
    /// The `S3Key` the row submits, or `None` for a submission that names no path at all.
    s3_key: Option<&'static str>,
    /// Whether the submission must be accepted.
    accepted: bool,
}

/// RULE: `InputDataConfig$S3Key` is the path to the input data FILES — a folder — so a
/// submission is resolved against that folder before a `JobId` is minted: a location this
/// account's object storage holds no document under is refused with the modelled
/// `ResourceNotFoundException` and nothing is minted for it, while the folder that DOES
/// hold the documents starts a job.
///
/// The rows span what the rule generalises over: a folder holding a document, the same
/// folder written without its trailing delimiter, a parent folder, no path at all, the KEY
/// of an existing document (nothing is under it), a sibling prefix holding nothing, a
/// prefix that is a stem of a key rather than a folder, a folder holding only a directory
/// marker, and a bucket this account does not hold.
#[tokio::test]
async fn the_submitted_input_folder_is_resolved_before_an_icd10cm_job_is_started() {
    let rows = vec![
        JobInputCase {
            case: "the folder holding the document",
            bucket: "icd10-input-held",
            s3_key: Some("visits/2024/"),
            accepted: true,
        },
        JobInputCase {
            case: "the folder written without its trailing delimiter",
            bucket: "icd10-input-held",
            s3_key: Some("visits/2024"),
            accepted: true,
        },
        JobInputCase {
            case: "a parent folder of the document",
            bucket: "icd10-input-held",
            s3_key: Some("visits/"),
            accepted: true,
        },
        JobInputCase {
            case: "no path at all, which is the whole bucket",
            bucket: "icd10-input-held",
            s3_key: None,
            accepted: true,
        },
        JobInputCase {
            case: "the key of the existing document, which holds nothing under it",
            bucket: "icd10-input-held",
            s3_key: Some("visits/2024/visit.txt"),
            accepted: false,
        },
        JobInputCase {
            case: "a sibling folder holding no document",
            bucket: "icd10-input-held",
            s3_key: Some("pending/"),
            accepted: false,
        },
        JobInputCase {
            case: "a stem of the document's key rather than a folder",
            bucket: "icd10-input-held",
            s3_key: Some("visits/20"),
            accepted: false,
        },
        JobInputCase {
            case: "a folder holding only a directory marker",
            bucket: "icd10-input-held",
            s3_key: Some("empty/"),
            accepted: false,
        },
        JobInputCase {
            case: "a bucket this account does not hold",
            bucket: "icd10-input-absent",
            s3_key: Some("visits/"),
            accepted: false,
        },
    ];

    let emulator = JobEmulator::new();
    emulator
        .create_bucket("the input bucket", "icd10-input-held")
        .await;
    emulator
        .create_bucket("the output bucket", "icd10-input-out")
        .await;
    emulator
        .put_object(
            "the staged document",
            "icd10-input-held",
            "visits/2024/visit.txt",
            b"Known hypertension and type 2 diabetes mellitus.",
        )
        .await;
    // A directory marker is not a document: a folder holding only one holds nothing to
    // analyse.
    emulator
        .put_object("the directory marker", "icd10-input-held", "empty/", b"")
        .await;

    for row in &rows {
        let case = row.case;
        let mut input = json!({"S3Bucket": row.bucket});
        if let Some(s3_key) = row.s3_key {
            input["S3Key"] = json!(s3_key);
        }
        let body = job_body(
            input,
            json!({"S3Bucket": "icd10-input-out", "S3Key": "out/"}),
            vec![("JobName", json!(job_name(case)))],
        );
        let (status, answer) = emulator.start(&body).await;
        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a folder holding a document starts a job, got {status} {answer}"
            );
            let job_id = answer["JobId"].as_str().unwrap_or_default().to_string();
            assert!(
                !job_id.is_empty(),
                "case {case:?}: an accepted submission answers with a JobId, got {answer}"
            );
            // An accepted submission really is recorded: the id it answered resolves.
            let properties = emulator.properties(case, &job_id).await;
            assert_eq!(
                properties["JobName"].as_str(),
                Some(job_name(case).as_str()),
                "case {case:?}: the recorded job carries the submitted JobName, got {properties}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case {case:?}: an input folder holding no document is refused, got {status} \
                 {answer}"
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("ResourceNotFoundException"),
                "case {case:?}: expected the modelled not-found error, got {answer}"
            );
            assert_eq!(
                answer["Message"].as_str(),
                Some("The input S3 folder specified does not exist"),
                "case {case:?}: expected the fixed sentence, got {answer}"
            );
            assert!(
                answer["JobId"].is_null(),
                "case {case:?}: a refused submission mints no job id, got {answer}"
            );
        }
    }
}

/// RULE: `ClientRequestToken` is the model's `@idempotencyToken`, so a repeat of ONE
/// submission (the token with the same parameters) names the job it already created, while
/// the same token carrying DIFFERENT parameters is a submission of its own and starts an
/// independent job, leaving the first untouched.
///
/// The rows span the members a reuse of the token can differ in — the job name, the input
/// location, the output location — because the submission, not the token alone, is what
/// identifies a repeat.
#[tokio::test]
async fn repeating_one_icd10cm_submission_names_the_job_it_created() {
    let emulator = JobEmulator::new();
    emulator
        .create_bucket("the input bucket", "icd10-token-in")
        .await;
    emulator
        .create_bucket("the other input bucket", "icd10-token-in-other")
        .await;
    emulator
        .create_bucket("the output bucket", "icd10-token-out")
        .await;
    for bucket in ["icd10-token-in", "icd10-token-in-other"] {
        emulator
            .put_object(
                "the staged document",
                bucket,
                "docs/note.txt",
                b"Reports asthma and seasonal influenza.",
            )
            .await;
    }

    let token = "icd10-token-0001";
    let first = job_body(
        json!({"S3Bucket": "icd10-token-in", "S3Key": "docs/"}),
        json!({"S3Bucket": "icd10-token-out", "S3Key": "out/"}),
        vec![
            ("ClientRequestToken", json!(token)),
            ("JobName", json!("the first submission")),
        ],
    );
    let original = emulator.start_job("the first submission", &first).await;
    let repeated = emulator.start_job("the submission repeated", &first).await;
    assert_eq!(
        repeated, original,
        "case the submission repeated: expected the job {original} it already created, got \
         {repeated}"
    );

    // (case, the member this submission changes, its value)
    let differing: Vec<(&str, &str, Value)> = vec![
        ("a different job name", "JobName", json!("another name")),
        (
            "a different input location",
            "InputDataConfig",
            json!({"S3Bucket": "icd10-token-in-other", "S3Key": "docs/"}),
        ),
        (
            "a different output location",
            "OutputDataConfig",
            json!({"S3Bucket": "icd10-token-out", "S3Key": "elsewhere/"}),
        ),
    ];
    let mut minted = BTreeSet::from([original.clone()]);
    for (case, member, value) in differing {
        let mut body = first.clone();
        body[member] = value;
        let job_id = emulator.start_job(case, &body).await;
        assert!(
            minted.insert(job_id.clone()),
            "case {case:?}: the same token on a different request is its own submission, got \
             the job {job_id} again"
        );
        let properties = emulator.properties(case, &job_id).await;
        assert_eq!(
            properties["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: the new job is recorded under its own id, got {properties}"
        );
    }

    // The first job is exactly what it was: another submission reusing its token changed
    // nothing about it.
    let properties = emulator.properties("the first submission", &original).await;
    assert_eq!(
        properties["JobName"].as_str(),
        Some("the first submission"),
        "case the first submission: a later submission must leave it untouched, got {properties}"
    );
}

/// The whole sentence a stop naming a job that had already finished is refused with: fixed
/// text that echoes nothing of the request, one wording for every job family.
const JOB_ALREADY_TERMINAL: &str = "Job is already in terminal state.";

/// The whole sentence a request naming a job this family holds no record of is refused
/// with.
const JOB_NOT_FOUND: &str = "Could not find specified job.";

/// RULE: a stop of an asynchronous job turns only on whether the job has FINISHED — the
/// operation "stops an InferICD10CM inference job in progress" — so a job in a non-terminal
/// status takes the stop, answers with the id of the job it stopped and is then owed
/// `STOPPED` by the clock, while a job that already reached a terminal status has nothing
/// left to stop and is refused with the modelled client error, its stored record untouched.
/// A `JobId` the family holds no job for — one nothing minted, or one another family
/// minted — is refused as a not-found resource with one fixed sentence that echoes nothing
/// of the request.
///
/// The rows span what the rule generalises over: whether the job has finished, whether the
/// stop is the first or a repeat of one still pending, and the written form of an id no job
/// of this family answers for (both ends of the modelled length, the characters the pattern
/// admits, and an id another family minted).
#[tokio::test]
async fn stopping_an_icd10cm_job_depends_only_on_whether_it_has_finished() {
    let emulator = JobEmulator::new();
    let case = "a stoppable job";
    emulator.create_bucket(case, "icd10-stop").await;
    emulator
        .put_object(
            case,
            "icd10-stop",
            "input/note.txt",
            b"Known type 2 diabetes mellitus and asthma.",
        )
        .await;
    let body = job_body(
        json!({"S3Bucket": "icd10-stop", "S3Key": "input/"}),
        json!({"S3Bucket": "icd10-stop", "S3Key": "output/"}),
        vec![("JobName", json!("the job to stop"))],
    );

    // A stop asked for while the job has not finished is accepted, and the job then ends
    // STOPPED; a stop that arrives after it finished is refused instead. Which of the two a
    // given attempt meets is up to the clock, so BOTH are asserted on their own terms
    // rather than on how fast this machine ran.
    let job_id = emulator.start_job(case, &body).await;
    let (status, answer) = call(
        &emulator.router,
        "StopICD10CMInferenceJob",
        &json!({"JobId": job_id.clone()}),
    )
    .await;
    if status == 200 {
        assert_eq!(
            answer["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: an accepted stop answers with the job it stopped, got {answer}"
        );
        // The same stop again is the same request: it is accepted too, and the job still
        // ends STOPPED rather than being stopped twice.
        let repeat = "the stop repeated while still pending";
        let (repeat_status, repeat_answer) = call(
            &emulator.router,
            "StopICD10CMInferenceJob",
            &json!({"JobId": job_id.clone()}),
        )
        .await;
        assert!(
            repeat_status == 200 || repeat_status == 400,
            "case {repeat:?}: expected the stop to be accepted or refused as finished, got \
             {repeat_status} {repeat_answer}"
        );
        if repeat_status == 400 {
            assert_eq!(
                repeat_answer["Message"].as_str(),
                Some(JOB_ALREADY_TERMINAL),
                "case {repeat:?}: a repeat is only refused once the job finished, got \
                 {repeat_answer}"
            );
        }
        let properties = emulator.poll_until_terminal(case, &job_id).await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some("STOPPED"),
            "case {case:?}: a job whose stop was accepted must end STOPPED, got {properties}"
        );
    } else {
        assert_eq!(
            status, 400,
            "case {case:?}: a refused stop answers 400, got {status} {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(JOB_ALREADY_TERMINAL),
            "case {case:?}: only a finished job is refused, got {answer}"
        );
        let properties = emulator.properties(case, &job_id).await;
        let reported = properties["JobStatus"].as_str().unwrap_or_default();
        assert!(
            TERMINAL_STATUSES.contains(&reported),
            "case {case:?}: a stop is only refused for a job that finished, got {properties}"
        );
    }

    // A job that has reached its terminal status has nothing left to stop.
    let case = "a finished job";
    let finished = emulator.start_job(case, &body).await;
    let properties = emulator.poll_until_terminal(case, &finished).await;
    assert_eq!(
        properties["JobStatus"].as_str(),
        Some("COMPLETED"),
        "case {case:?}: the job must finish before the stop, got {properties}"
    );
    let (status, answer) = call(
        &emulator.router,
        "StopICD10CMInferenceJob",
        &json!({"JobId": finished.clone()}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: stopping a finished job is refused, got {status} {answer}"
    );
    assert_eq!(
        answer["__type"].as_str(),
        Some("InvalidRequestException"),
        "case {case:?}: expected the modelled client error, got {answer}"
    );
    assert_eq!(
        answer["Message"].as_str(),
        Some(JOB_ALREADY_TERMINAL),
        "case {case:?}: expected {JOB_ALREADY_TERMINAL:?}, got {answer}"
    );
    // The refused stop left the job exactly as it was.
    let after = emulator.properties(case, &finished).await;
    assert_eq!(
        after, properties,
        "case {case:?}: a refused stop changes nothing about the job, got {after}"
    );

    // An id this family holds no job for, including one another family minted. The forms
    // span what the member's modelled constraints admit (`JobId`, length 1..32, pattern
    // `^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$`).
    let (status, answer) = call(&emulator.router, "StartPHIDetectionJob", &body).await;
    assert_eq!(
        status, 200,
        "setup: the other family's job must start, got {status} {answer}"
    );
    let other_family = answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a JobId, got {answer}"))
        .to_string();
    let absent: Vec<(&str, String)> = vec![
        ("an id nothing ever minted", "doesnotexist".to_string()),
        ("an id at the modelled length maximum", "j".repeat(32)),
        ("an id at the modelled length minimum", "a".to_string()),
        (
            "an id of the characters the pattern admits",
            "a.b_c:d/e=f+g%h@i 1".to_string(),
        ),
        ("an id another family minted", other_family),
    ];
    for (case, job_id) in &absent {
        let (status, answer) = call(
            &emulator.router,
            "StopICD10CMInferenceJob",
            &json!({"JobId": job_id}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected the modelled not-found error, got {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(JOB_NOT_FOUND),
            "case {case:?}: expected {JOB_NOT_FOUND:?}, got {answer}"
        );
        // The id itself appears nowhere in the refusal. Checked on the ids distinctive
        // enough for the containment to mean something: a one-character id is a letter
        // any sentence may legitimately contain.
        if job_id.chars().count() > 4 {
            assert!(
                !answer["Message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(job_id.as_str()),
                "case {case:?}: the refusal echoes no part of the request, got {answer}"
            );
        }
    }
}

/// RULE: each job family keeps its own jobs, so a `JobId` resolves only within the family
/// whose start operation minted it; an id this family holds no job for — one nothing
/// minted, or one another family minted — is refused with the service's one fixed sentence,
/// which echoes nothing of the request.
#[tokio::test]
async fn an_icd10cm_job_id_resolves_only_in_its_own_family() {
    let emulator = JobEmulator::new();
    emulator
        .create_bucket("the input bucket", "icd10-family-in")
        .await;
    emulator
        .create_bucket("the output bucket", "icd10-family-out")
        .await;
    emulator
        .put_object(
            "the staged document",
            "icd10-family-in",
            "docs/note.txt",
            b"Known type 2 diabetes mellitus.",
        )
        .await;
    let body = job_body(
        json!({"S3Bucket": "icd10-family-in", "S3Key": "docs/"}),
        json!({"S3Bucket": "icd10-family-out", "S3Key": "out/"}),
        vec![("JobName", json!("the icd10 job"))],
    );
    let icd10_job = emulator.start_job("the icd10 job", &body).await;
    let (status, answer) = call(&emulator.router, "StartPHIDetectionJob", &body).await;
    assert_eq!(
        status, 200,
        "setup: starting the PHI job must answer 200, got {status} {answer}"
    );
    let phi_job = answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a JobId, got {answer}"))
        .to_string();

    // (case, the operation the id is sent to, the id, whether it resolves)
    let rows: Vec<(&str, &str, String, bool)> = vec![
        (
            "the ICD-10-CM job in its own family",
            "DescribeICD10CMInferenceJob",
            icd10_job.clone(),
            true,
        ),
        (
            "a PHI job id sent to the ICD-10-CM family",
            "DescribeICD10CMInferenceJob",
            phi_job.clone(),
            false,
        ),
        (
            "an ICD-10-CM job id sent to the PHI family",
            "DescribePHIDetectionJob",
            icd10_job.clone(),
            false,
        ),
        (
            "an id nothing minted",
            "DescribeICD10CMInferenceJob",
            "0".repeat(32),
            false,
        ),
    ];

    for (case, operation, job_id, resolves) in rows {
        let (status, answer) = call(&emulator.router, operation, &json!({"JobId": job_id})).await;
        if resolves {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} {answer}"
            );
            assert_eq!(
                answer["ComprehendMedicalAsyncJobProperties"]["JobId"].as_str(),
                Some(job_id.as_str()),
                "case {case:?}: expected the job {job_id}, got {answer}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} {answer}"
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("ResourceNotFoundException"),
                "case {case:?}: expected the modelled not-found error, got {answer}"
            );
            assert_eq!(
                answer["Message"].as_str(),
                Some("Could not find specified job."),
                "case {case:?}: expected the fixed sentence, got {answer}"
            );
            assert!(
                !answer["Message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(&job_id),
                "case {case:?}: the refusal must not echo the submitted id, got {answer}"
            );
        }
    }
}

/// Wall clock in epoch seconds, which is what a submit-time filter bound is expressed in.
fn now_epoch_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

/// List this family's jobs with `body`, asserting the call succeeded.
async fn list_icd10cm_jobs(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "ListICD10CMInferenceJobs", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status} {answer}"
    );
    answer
}

/// The jobs of a list answer, in the order the answer reported them.
fn listed_jobs(answer: &Value) -> Vec<Value> {
    answer["ComprehendMedicalAsyncJobPropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `JobId` of every job of a list answer, in the order the answer reported them.
fn listed_job_ids(answer: &Value) -> Vec<String> {
    listed_jobs(answer)
        .iter()
        .map(|job| job["JobId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A submission of the shared input folder under `name`, carrying every member a listed
/// record reports back.
fn list_suite_body(input_bucket: &str, output_bucket: &str, name: &str) -> Value {
    job_body(
        json!({"S3Bucket": input_bucket, "S3Key": "docs/"}),
        json!({"S3Bucket": output_bucket, "S3Key": "out/"}),
        vec![
            ("JobName", json!(name)),
            ("KMSKey", json!("alias/comprehendmedical")),
        ],
    )
}

/// Stage one input folder holding one document, plus the output bucket, for a list suite.
async fn stage_list_suite(emulator: &JobEmulator, input_bucket: &str, output_bucket: &str) {
    emulator.create_bucket("the input bucket", input_bucket).await;
    emulator
        .create_bucket("the output bucket", output_bucket)
        .await;
    emulator
        .put_object(
            "the staged document",
            input_bucket,
            "docs/note.txt",
            b"Known type 2 diabetes mellitus and asthma.",
        )
        .await;
}

/// RULE: a list of a job family reports the records that family actually holds — the jobs
/// its own start operation created — oldest first, carrying at most `MaxResults` of them per
/// page, with a `NextToken` that resumes exactly where the page stopped and none on the page
/// that ends the list; a `NextToken` the service did not issue names no page and is refused.
///
/// The rows span what the rule generalises over: a family holding no job at all, every page
/// size from one job to more than exist, and each shape of token a client could send back.
#[tokio::test]
async fn every_started_icd10cm_job_is_listed_and_paged_in_submit_order() {
    let emulator = JobEmulator::new();
    stage_list_suite(&emulator, "icd10-list-in", "icd10-list-out").await;

    // A family that has started nothing lists nothing — and says so with an empty page
    // rather than a cursor into one.
    let empty = list_icd10cm_jobs(&emulator.router, "a family holding no job", &json!({})).await;
    assert!(
        listed_job_ids(&empty).is_empty(),
        "case a family holding no job: expected no job, got {empty}"
    );
    assert!(
        empty["NextToken"].is_null(),
        "case a family holding no job: a page that ends the list carries no NextToken, got \
         {empty}"
    );

    let names = [
        "icd10 list one",
        "icd10 list two",
        "icd10 list three",
        "icd10 list four",
    ];
    let mut created: Vec<String> = Vec::new();
    for name in names {
        created.push(
            emulator
                .start_job(
                    name,
                    &list_suite_body("icd10-list-in", "icd10-list-out", name),
                )
                .await,
        );
    }

    for page_size in [1_usize, 2, 3, 4, 100] {
        let case = format!("page size {page_size}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut body = json!({"MaxResults": page_size});
            if let Some(ref next) = token {
                body["NextToken"] = json!(next);
            }
            let answer = list_icd10cm_jobs(&emulator.router, &case, &body).await;
            let page = listed_job_ids(&answer);
            assert!(
                page.len() <= page_size,
                "case {case:?}: a page must not exceed MaxResults, got {} jobs",
                page.len()
            );
            seen.extend(page);
            token = answer["NextToken"].as_str().map(str::to_string);
            pages += 1;
            assert!(
                pages <= created.len() + 1,
                "case {case:?}: paging did not terminate after {pages} pages"
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, created,
            "case {case:?}: expected every job in submit order, got {seen:?}"
        );
    }

    // What a page carries is the STORED record: every job is terminal first, so the list and
    // the describe of one job are two readings of the same settled record.
    for (index, name) in names.iter().enumerate() {
        emulator.poll_until_terminal(name, &created[index]).await;
    }
    let answer = list_icd10cm_jobs(&emulator.router, "every job of the family", &json!({})).await;
    let page = listed_jobs(&answer);
    assert_eq!(
        page.len(),
        created.len(),
        "case every job of the family: expected {} jobs, got {answer}",
        created.len()
    );
    for (index, name) in names.iter().enumerate() {
        let properties = &page[index];
        for (member, expected) in [
            ("JobId", json!(created[index])),
            ("JobName", json!(name)),
            ("LanguageCode", json!("en")),
            ("DataAccessRoleArn", json!(JOB_ROLE_ARN)),
            ("KMSKey", json!("alias/comprehendmedical")),
            (
                "InputDataConfig",
                json!({"S3Bucket": "icd10-list-in", "S3Key": "docs/"}),
            ),
        ] {
            assert_eq!(
                properties[member], expected,
                "case {name:?}: the list must report what start was given, expected {member} \
                 {expected}, got {properties}"
            );
        }
        assert!(
            properties["SubmitTime"].as_f64().is_some_and(|at| at > 0.0),
            "case {name:?}: a listed job carries the time it was submitted, got {properties}"
        );
        assert!(
            properties["ExpirationTime"].as_f64() > properties["SubmitTime"].as_f64(),
            "case {name:?}: job metadata must expire after it was submitted, got {properties}"
        );
        assert_eq!(
            properties["ModelVersion"].as_str().map(str::is_empty),
            Some(false),
            "case {name:?}: a listed job names the model that analysed it, got {properties}"
        );
        let described = emulator.properties(name, &created[index]).await;
        assert_eq!(
            *properties, described,
            "case {name:?}: the list and the describe must report one record, got {properties} \
             and {described}"
        );
    }
    assert!(
        answer["NextToken"].is_null(),
        "case every job of the family: a page that ends the list carries no NextToken, got \
         {answer}"
    );

    // A cursor is opaque, so only one the service issued names a position: anything else is
    // refused rather than silently restarting at the first page.
    for token in ["not-a-token", "61", "zz", &"ab".repeat(40)] {
        let (status, answer) = call(
            &emulator.router,
            "ListICD10CMInferenceJobs",
            &json!({"NextToken": token}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case token {token:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("InvalidRequestException"),
            "case token {token:?}: expected InvalidRequestException, got {answer}"
        );
    }
}

/// RULE: every member the caller set on a job filter narrows the list to the jobs that
/// match it, and the order is the one the filter's own documentation states — a list bounded
/// only by `SubmitTimeAfter` is returned newest first, every other list oldest first — with
/// paging following whichever order it reports.
///
/// The rows span what the rule generalises over: each filter member on its own, a value that
/// matches no job, each time bound on either side of a point between the two submissions,
/// both bounds together, every member at once and members that cannot both hold.
#[tokio::test]
async fn listing_icd10cm_jobs_honours_every_filter_member_and_its_documented_order() {
    let emulator = JobEmulator::new();
    stage_list_suite(&emulator, "icd10-filter-in", "icd10-filter-out").await;

    let before_any = now_epoch_secs();
    let alpha = emulator
        .start_job(
            "icd10 filter alpha",
            &list_suite_body("icd10-filter-in", "icd10-filter-out", "icd10 filter alpha"),
        )
        .await;
    // Waiting for alpha to finish is a CONDITION, not a span, and it leaves a midpoint that
    // is after alpha was submitted and before beta is — which is what makes a time bound
    // between the two submissions meaningful.
    let alpha_properties = emulator
        .poll_until_terminal("icd10 filter alpha", &alpha)
        .await;
    let midpoint = now_epoch_secs();
    let beta = emulator
        .start_job(
            "icd10 filter beta",
            &list_suite_body("icd10-filter-in", "icd10-filter-out", "icd10 filter beta"),
        )
        .await;
    let beta_properties = emulator
        .poll_until_terminal("icd10 filter beta", &beta)
        .await;
    let later = now_epoch_secs();
    for (name, properties) in [
        ("icd10 filter alpha", &alpha_properties),
        ("icd10 filter beta", &beta_properties),
    ] {
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some("COMPLETED"),
            "setup for case {name:?}: a run that analysed its document reports COMPLETED, got \
             {properties}"
        );
    }

    let cases: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "no filter at all",
            json!({}),
            vec![alpha.clone(), beta.clone()],
        ),
        (
            "JobName names one job",
            json!({"Filter": {"JobName": "icd10 filter beta"}}),
            vec![beta.clone()],
        ),
        (
            "JobName matches no job",
            json!({"Filter": {"JobName": "icd10 filter absent"}}),
            vec![],
        ),
        (
            "JobStatus the jobs reached",
            json!({"Filter": {"JobStatus": "COMPLETED"}}),
            vec![alpha.clone(), beta.clone()],
        ),
        (
            "JobStatus no job reached",
            json!({"Filter": {"JobStatus": "FAILED"}}),
            vec![],
        ),
        (
            "SubmitTimeBefore the midpoint",
            json!({"Filter": {"SubmitTimeBefore": midpoint}}),
            vec![alpha.clone()],
        ),
        (
            "SubmitTimeAfter the midpoint",
            json!({"Filter": {"SubmitTimeAfter": midpoint}}),
            vec![beta.clone()],
        ),
        (
            "SubmitTimeBefore both jobs: oldest first",
            json!({"Filter": {"SubmitTimeBefore": later}}),
            vec![alpha.clone(), beta.clone()],
        ),
        (
            "SubmitTimeAfter both jobs: newest first",
            json!({"Filter": {"SubmitTimeAfter": before_any}}),
            vec![beta.clone(), alpha.clone()],
        ),
        (
            "both time bounds: oldest first",
            json!({"Filter": {"SubmitTimeAfter": before_any, "SubmitTimeBefore": later}}),
            vec![alpha.clone(), beta.clone()],
        ),
        (
            "every member at once",
            json!({"Filter": {
                "JobName": "icd10 filter beta",
                "JobStatus": "COMPLETED",
                "SubmitTimeAfter": midpoint,
                "SubmitTimeBefore": later,
            }}),
            vec![beta.clone()],
        ),
        (
            "members that cannot both hold",
            json!({"Filter": {"JobName": "icd10 filter alpha", "SubmitTimeAfter": midpoint}}),
            vec![],
        ),
    ];

    for (case, body, expected) in cases {
        let answer = list_icd10cm_jobs(&emulator.router, case, &body).await;
        let listed = listed_job_ids(&answer);
        assert_eq!(
            listed, expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }

    // Paging follows the order it reports: a newest-first page resumed by its own NextToken
    // continues at the next OLDER job, and never repeats one.
    let newest_first = list_icd10cm_jobs(
        &emulator.router,
        "the first newest-first page",
        &json!({"MaxResults": 1, "Filter": {"SubmitTimeAfter": before_any}}),
    )
    .await;
    assert_eq!(
        listed_job_ids(&newest_first),
        vec![beta.clone()],
        "case the first newest-first page: expected the newest job, got {newest_first}"
    );
    let token = newest_first["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case the first newest-first page: a page with a job after it carries a \
                 NextToken, got {newest_first}"
            )
        })
        .to_string();
    let resumed = list_icd10cm_jobs(
        &emulator.router,
        "the resumed newest-first page",
        &json!({
            "MaxResults": 1,
            "NextToken": token,
            "Filter": {"SubmitTimeAfter": before_any},
        }),
    )
    .await;
    assert_eq!(
        listed_job_ids(&resumed),
        vec![alpha.clone()],
        "case the resumed newest-first page: expected the older job, got {resumed}"
    );
    assert!(
        resumed["NextToken"].is_null(),
        "case the resumed newest-first page: the last page carries no NextToken, got {resumed}"
    );
}

/// RULE: a list reports only the family whose own start operation created the jobs, so a job
/// of another family is never among them even when both submissions were identical.
#[tokio::test]
async fn an_icd10cm_list_reports_only_its_own_family() {
    let emulator = JobEmulator::new();
    stage_list_suite(&emulator, "icd10-own-in", "icd10-own-out").await;
    let body = list_suite_body("icd10-own-in", "icd10-own-out", "the shared submission");
    let icd10_job = emulator.start_job("the icd10 job", &body).await;
    let (status, answer) = call(&emulator.router, "StartPHIDetectionJob", &body).await;
    assert_eq!(
        status, 200,
        "setup: starting the PHI job must answer 200, got {status} {answer}"
    );
    let phi_job = answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a JobId, got {answer}"))
        .to_string();
    assert_ne!(
        icd10_job, phi_job,
        "setup: two families mint two jobs, got {icd10_job} twice"
    );

    // (case, the list operation, the jobs it must report)
    let rows: Vec<(&str, &str, Vec<String>)> = vec![
        (
            "the ICD-10-CM family",
            "ListICD10CMInferenceJobs",
            vec![icd10_job.clone()],
        ),
        (
            "the PHI family",
            "ListPHIDetectionJobs",
            vec![phi_job.clone()],
        ),
    ];
    for (case, operation, expected) in rows {
        let (status, answer) = call(&emulator.router, operation, &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {answer}"
        );
        let listed = listed_job_ids(&answer);
        assert_eq!(
            listed, expected,
            "case {case:?}: a list reports only its own family, expected {expected:?}, got \
             {listed:?}"
        );
    }
}

/// RULE: a list request outside a modelled bound is refused with this service's own client
/// error before any job is read, and both ends of every bound are served.
///
/// The bounds are the model's own: `MaxResults` has `range 1..500`, `NextToken` `length 1..`
/// and the filter's `JobName` `length 1..256` with `pattern
/// ^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$` (`smithy_query(query="operation",
/// operation="ListICD10CMInferenceJobs")` and `smithy_query(query="shape",
/// shape="ComprehendMedicalAsyncJobFilter")`).
#[tokio::test]
async fn an_icd10cm_list_request_outside_a_modelled_bound_is_refused() {
    let router = router();
    let longest_name = "a".repeat(256);
    let too_long_name = "a".repeat(257);
    // (case, request, the status expected)
    let rows: Vec<(&str, Value, u16)> = vec![
        (
            "MaxResults at the range minimum",
            json!({"MaxResults": 1}),
            200,
        ),
        (
            "MaxResults at the range maximum",
            json!({"MaxResults": 500}),
            200,
        ),
        (
            "MaxResults one below the minimum",
            json!({"MaxResults": 0}),
            400,
        ),
        (
            "MaxResults one above the maximum",
            json!({"MaxResults": 501}),
            400,
        ),
        (
            "a filter JobName at the length minimum",
            json!({"Filter": {"JobName": "a"}}),
            200,
        ),
        (
            "a filter JobName at the length maximum",
            json!({"Filter": {"JobName": longest_name}}),
            200,
        ),
        (
            "a filter JobName one past the length maximum",
            json!({"Filter": {"JobName": too_long_name}}),
            400,
        ),
        (
            "an empty filter JobName, below the length minimum",
            json!({"Filter": {"JobName": ""}}),
            400,
        ),
        (
            "a filter JobName the pattern allows",
            json!({"Filter": {"JobName": "job.name-1_2:3/4=5+6%7@8"}}),
            200,
        ),
        (
            "a filter JobName outside the modelled pattern",
            json!({"Filter": {"JobName": "not#a#valid#name!"}}),
            400,
        ),
        (
            "a filter JobStatus the enum does not carry",
            json!({"Filter": {"JobStatus": "ALMOST_DONE"}}),
            400,
        ),
        (
            "an empty NextToken, below the length minimum",
            json!({"NextToken": ""}),
            400,
        ),
    ];

    for (case, body, expected_status) in rows {
        let (status, answer) = call(&router, "ListICD10CMInferenceJobs", &body).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} {answer}"
        );
        if expected_status == 400 {
            assert_eq!(
                answer["__type"].as_str(),
                Some("InvalidRequestException"),
                "case {case:?}: expected InvalidRequestException, got {answer}"
            );
        } else {
            assert!(
                answer["ComprehendMedicalAsyncJobPropertiesList"].is_array(),
                "case {case:?}: an accepted request lists the family's jobs, got {answer}"
            );
        }
    }
}
