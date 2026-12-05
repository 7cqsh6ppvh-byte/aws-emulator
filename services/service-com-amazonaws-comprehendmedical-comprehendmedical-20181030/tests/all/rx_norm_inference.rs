// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for RxNorm ontology linking: the synchronous `InferRxNorm`, which
//! places medication mentions in clinical text and links each one to the RxNorm concepts
//! it could refer to, and the ASYNCHRONOUS job family that runs that same linking over a
//! folder of documents (`StartRxNormInferenceJob`, `DescribeRxNormInferenceJob`,
//! `ListRxNormInferenceJobs` and `StopRxNormInferenceJob`, at the end of this file).
//!
//! The rule under test is that the answer is computed from the SUBMITTED TEXT: every
//! reported entity is a stretch of that text, its offsets delimit exactly the characters
//! it reports, the prescription written around it decides its attributes, the context
//! around it decides its traits, and a text that names no medication reports no entity.
//! Each table below therefore spans a class of input — several medications, several
//! written forms of one medication, each attribute type, each context cue, both ends of
//! the accepted length — rather than one document.
//!
//! Every request goes over the wire the service actually speaks (awsJson1_1, `POST /`
//! with `X-Amz-Target: ComprehendMedical_20181030.<Operation>`) through the same
//! `MultiServiceRouter` the emulator's front doors use, so these tests exercise routing,
//! validation, the handler and serialization together.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `X-Amz-Target` prefix from the service's wire protocol.
const TARGET_PREFIX: &str = "ComprehendMedical_20181030";

/// The members of the modelled `RxNormEntityType` enum.
const ENTITY_TYPES: &[&str] = &["BRAND_NAME", "GENERIC_NAME"];

/// The members of the modelled `RxNormAttributeType` enum.
const ATTRIBUTE_TYPES: &[&str] = &[
    "DOSAGE",
    "DURATION",
    "FORM",
    "FREQUENCY",
    "RATE",
    "ROUTE_OR_MODE",
    "STRENGTH",
];

/// The members of the modelled `RxNormTraitName` enum.
const TRAIT_NAMES: &[&str] = &["NEGATION", "PAST_HISTORY"];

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
    let (status, answer) = call(router, "InferRxNorm", &json!({"Text": text})).await;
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

/// The entity of `answer` whose reported text is `mention`.
fn mention_entity(case: &str, answer: &Value, mention: &str) -> Value {
    entities(answer)
        .into_iter()
        .find(|entity| entity["Text"].as_str() == Some(mention))
        .unwrap_or_else(|| panic!("case {case:?}: expected the mention {mention:?}, got {answer}"))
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

/// Every offset pair in `answer` delimits exactly the `Text` it is reported with, every
/// reported value is a member of the enum the model declares for it, and every score is
/// a confidence — on entities and on their attributes alike.
fn assert_answer_is_well_formed(case: &str, text: &str, answer: &Value) {
    for entity in entities(answer) {
        assert_eq!(
            entity["Category"].as_str(),
            Some("MEDICATION"),
            "case {case:?}: a medication is in the MEDICATION category, got {entity}"
        );
        let entity_type = entity["Type"].as_str().unwrap_or_default();
        assert!(
            ENTITY_TYPES.contains(&entity_type),
            "case {case:?}: {entity_type:?} is not a modelled entity type, got {entity}"
        );
        let mut spans = vec![entity.clone()];
        let attributes = entity["Attributes"].as_array().cloned().unwrap_or_default();
        for attribute in &attributes {
            let attribute_type = attribute["Type"].as_str().unwrap_or_default();
            assert!(
                ATTRIBUTE_TYPES.contains(&attribute_type),
                "case {case:?}: {attribute_type:?} is not a modelled attribute type, \
                 got {attribute}"
            );
            let relationship = attribute["RelationshipScore"].as_f64().unwrap_or_default();
            assert!(
                relationship > 0.0 && relationship <= 1.0,
                "case {case:?}: RelationshipScore must be in (0, 1], got {relationship} \
                 in {attribute}"
            );
        }
        spans.extend(attributes);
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
            let score = span["Score"].as_f64().unwrap_or_default();
            assert!(
                score > 0.0 && score <= 1.0,
                "case {case:?}: the confidence must be in (0, 1], got {score} in {span}"
            );
            for name in trait_names(&span) {
                assert!(
                    TRAIT_NAMES.contains(&name.as_str()),
                    "case {case:?}: {name:?} is not a modelled trait name, got {span}"
                );
            }
        }
    }
}

/// A medication mention is reported as the stretch of text that names it, in the
/// `MEDICATION` category, typed by whether that written form is the brand or the generic
/// name, and linked to the RxNorm concepts the mention could refer to — most likely
/// first.
///
/// The rows span several drug classes, several written forms of one medication (generic
/// name, salt form, abbreviation, brand name), a written form of several tokens, and both
/// modelled entity types, so a handler that answered for one document rather than
/// computing from the text fails here.
#[tokio::test]
async fn a_medication_mention_is_linked_to_its_rxnorm_concepts() {
    let router = router();
    // (text, the mention as written, the RxCUI the mention names first, its entity type)
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        (
            "Patient takes metformin for diabetes.",
            "metformin",
            "6809",
            "GENERIC_NAME",
        ),
        (
            "Started on Metformin hydrochloride.",
            "Metformin hydrochloride",
            "6809",
            "GENERIC_NAME",
        ),
        (
            "Continue lisinopril.",
            "lisinopril",
            "29046",
            "GENERIC_NAME",
        ),
        ("Also on HCTZ.", "HCTZ", "5487", "GENERIC_NAME"),
        ("Takes ASA for prophylaxis.", "ASA", "1191", "GENERIC_NAME"),
        (
            "Patient injects insulin glargine at night.",
            "insulin glargine",
            "274783",
            "GENERIC_NAME",
        ),
        (
            "Ceftriaxone given in the ED.",
            "Ceftriaxone",
            "2193",
            "GENERIC_NAME",
        ),
        (
            "Takes Tylenol for the headache.",
            "Tylenol",
            "202433",
            "BRAND_NAME",
        ),
        ("On Lipitor since 2019.", "Lipitor", "153165", "BRAND_NAME"),
        ("Uses a Ventolin inhaler.", "Ventolin", "236719", "BRAND_NAME"),
    ];

    for (text, mention, code, entity_type) in cases {
        let answer = infer(&router, text).await;
        let entity = mention_entity(text, &answer, mention);
        assert_eq!(
            entity["Type"].as_str(),
            Some(entity_type),
            "case {text:?}: wrong entity type, got {entity}"
        );
        let concepts = entity["RxNormConcepts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            concepts.first().and_then(|concept| concept["Code"].as_str()),
            Some(code),
            "case {text:?}: expected the RxCUI {code} first, got {entity}"
        );
        assert_answer_is_well_formed(text, text, &answer);
    }
}

/// Every candidate an entity reports is an RxNorm concept identifier with the name RxNorm
/// gives that concept, the list is ordered by descending likelihood, and it is bounded.
#[tokio::test]
async fn concept_candidates_are_well_formed_ranked_and_bounded() {
    let router = router();
    let cases = [
        "Meds: metformin, lisinopril, atorvastatin.",
        "Takes Coumadin and Lasix.",
        "Ozempic weekly and Januvia daily.",
        "Albuterol and prednisone for the exacerbation.",
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        assert!(
            !found.is_empty(),
            "case {text:?}: the text names medications, got {answer}"
        );
        for entity in found {
            let concepts = entity["RxNormConcepts"]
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
                    !code.is_empty() && code.chars().all(|digit| digit.is_ascii_digit()),
                    "case {text:?}: {code:?} is not written as an RxNorm concept identifier"
                );
                assert!(
                    concept["Description"]
                        .as_str()
                        .is_some_and(|description| !description.is_empty()),
                    "case {text:?}: every candidate carries its RxNorm name, got {concept}"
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

/// One attribute row: the modelled attribute type and the part of the prescription as it
/// is written.
type ExpectedAttribute = (&'static str, &'static str);

/// One case of the attribute table: the text, the mention, and the attributes the
/// mention must carry.
type AttributeCase = (&'static str, &'static str, Vec<ExpectedAttribute>);

/// The prescription written around a medication is reported as the attributes of it, each
/// typed by what that part of the prescription says: how much is in a dose, how much is
/// taken at once, in what form, by what route, how often, how fast and for how long.
///
/// The rows span every member of the modelled attribute-type enum and both the written-out
/// and the abbreviated way a prescription states each one.
#[tokio::test]
async fn the_prescription_around_a_medication_is_reported_as_its_attributes() {
    let router = router();
    // (text, the mention, the attribute type -> that part of the sig as written)
    let cases: Vec<AttributeCase> = vec![
        (
            "Metformin 500 mg twice daily.",
            "Metformin",
            vec![("DOSAGE", "500 mg"), ("FREQUENCY", "twice daily")],
        ),
        (
            "Metformin 500mg BID.",
            "Metformin",
            vec![("DOSAGE", "500mg"), ("FREQUENCY", "BID")],
        ),
        (
            "Take 1 tablet of Tylenol 500 mg by mouth every 8 hours for 10 days.",
            "Tylenol",
            vec![
                ("DOSAGE", "1 tablet"),
                ("STRENGTH", "500 mg"),
                ("ROUTE_OR_MODE", "by mouth"),
                ("FREQUENCY", "every 8 hours"),
                ("DURATION", "for 10 days"),
            ],
        ),
        (
            "Insulin glargine 20 units subcutaneously at bedtime.",
            "Insulin glargine",
            vec![
                ("DOSAGE", "20 units"),
                ("ROUTE_OR_MODE", "subcutaneously"),
                ("FREQUENCY", "at bedtime"),
            ],
        ),
        (
            "Albuterol inhaler 2 puffs q6h prn.",
            "Albuterol",
            vec![
                ("FORM", "inhaler"),
                ("DOSAGE", "2 puffs"),
                ("FREQUENCY", "q6h"),
                ("FREQUENCY", "prn"),
            ],
        ),
        (
            "Heparin drip at 1000 units/hr IV.",
            "Heparin",
            vec![("RATE", "1000 units/hr"), ("ROUTE_OR_MODE", "IV")],
        ),
        (
            "Vancomycin 15 mg/kg IV every 12 hours for 14 days.",
            "Vancomycin",
            vec![
                ("STRENGTH", "15 mg/kg"),
                ("ROUTE_OR_MODE", "IV"),
                ("FREQUENCY", "every 12 hours"),
                ("DURATION", "for 14 days"),
            ],
        ),
        (
            "Prednisone 20 mg po daily x 5 days.",
            "Prednisone",
            vec![
                ("DOSAGE", "20 mg"),
                ("ROUTE_OR_MODE", "po"),
                ("FREQUENCY", "daily"),
                ("DURATION", "x 5 days"),
            ],
        ),
        (
            "Fluticasone nasal spray, two sprays every morning.",
            "Fluticasone",
            vec![
                ("ROUTE_OR_MODE", "nasal"),
                ("FORM", "spray"),
                ("DOSAGE", "two sprays"),
                ("FREQUENCY", "every morning"),
            ],
        ),
    ];

    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let entity = mention_entity(text, &answer, mention);
        let attributes = entity["Attributes"].as_array().cloned().unwrap_or_default();
        for (attribute_type, written) in expected {
            assert!(
                attributes.iter().any(|attribute| {
                    attribute["Type"].as_str() == Some(attribute_type)
                        && attribute["Text"].as_str() == Some(written)
                }),
                "case {text:?}: expected a {attribute_type} attribute {written:?}, got {entity}"
            );
        }
        assert_answer_is_well_formed(text, text, &answer);
    }
}

/// A prescription belongs to the medication it is written for: the parts of one text that
/// names two medications are reported on the name each part follows, and a part written in
/// a clause that names no medication is reported on none.
#[tokio::test]
async fn each_part_of_a_prescription_is_reported_on_the_medication_it_follows() {
    let router = router();
    let text = "Metformin 500 mg BID and lisinopril 10 mg daily. Follow up in two weeks.";
    let answer = infer(&router, text).await;

    // (the mention, the attributes that belong to it)
    let expected: Vec<(&str, Vec<ExpectedAttribute>)> = vec![
        (
            "Metformin",
            vec![("DOSAGE", "500 mg"), ("FREQUENCY", "BID")],
        ),
        (
            "lisinopril",
            vec![("DOSAGE", "10 mg"), ("FREQUENCY", "daily")],
        ),
    ];
    for (mention, attributes) in expected {
        let entity = mention_entity(text, &answer, mention);
        let reported: Vec<(String, String)> = entity["Attributes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|attribute| {
                (
                    attribute["Type"].as_str().unwrap_or_default().to_string(),
                    attribute["Text"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let wanted: Vec<(String, String)> = attributes
            .into_iter()
            .map(|(attribute_type, written)| (attribute_type.to_string(), written.to_string()))
            .collect();
        assert_eq!(
            reported, wanted,
            "case {mention:?}: expected exactly its own part of the prescription, got {entity}"
        );
    }
    assert_answer_is_well_formed("two prescriptions", text, &answer);
}

/// The words around a mention license its contextual traits, and only the traits this
/// ontology models are reported: the shared pass also recognises a family reference and a
/// hedge, which the modelled `RxNormTraitName` enum does not hold.
#[tokio::test]
async fn context_cues_license_the_traits_this_ontology_models() {
    let router = router();
    // (text, the mention, the traits the context licenses)
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        (
            "Patient denies taking aspirin.",
            "aspirin",
            vec!["NEGATION"],
        ),
        ("No warfarin given.", "warfarin", vec!["NEGATION"]),
        (
            "Negative for metformin use.",
            "metformin",
            vec!["NEGATION"],
        ),
        (
            "History of warfarin therapy.",
            "warfarin",
            vec!["PAST_HISTORY"],
        ),
        // A history cue reaches the mention it introduces, so one with other content
        // written between it and the mention does not scope it.
        ("History of amiodarone and warfarin.", "warfarin", vec![]),
        (
            "Previously on lisinopril.",
            "lisinopril",
            vec!["PAST_HISTORY"],
        ),
        (
            "Prior metoprolol therapy.",
            "metoprolol",
            vec!["PAST_HISTORY"],
        ),
        // The family cue and the hedge of the shared pass are not members of this
        // ontology's trait enum, so neither is reported; the history cue in the same
        // clause still is.
        (
            "Family history of metformin use.",
            "metformin",
            vec!["PAST_HISTORY"],
        ),
        ("Possible ibuprofen overuse.", "ibuprofen", vec![]),
        ("Patient takes metformin daily.", "metformin", vec![]),
        // A cue in one clause does not reach the next.
        ("No warfarin. Takes aspirin.", "aspirin", vec![]),
    ];
    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let entity = mention_entity(text, &answer, mention);
        assert_eq!(
            trait_names(&entity),
            expected
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<String>>(),
            "case {text:?}: wrong traits, got {entity}"
        );
        assert_answer_is_well_formed(text, text, &answer);
    }
}

/// Offsets are CHARACTER offsets into the submitted text, not byte offsets: a text
/// carrying multi-byte characters before the mention still reports offsets that delimit
/// it.
#[tokio::test]
async fn offsets_are_character_offsets_into_the_submitted_text() {
    let router = router();
    let cases = [
        "Takes metformin 500 mg daily.",
        "Patiënt — naïve to treatment — takes metformin 500 mg daily.",
        "\u{1f489} insulin glargine 20 units nightly",
        "Meds:\n  metformin 500 mg BID\n  lisinopril 10 mg daily",
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        assert!(
            !entities(&answer).is_empty(),
            "case {text:?}: the text names a medication, got {answer}"
        );
        assert_answer_is_well_formed(text, text, &answer);
    }
}

/// A text that names no medication reports no entity — and the response still reports the
/// model version, in the format the model documents.
#[tokio::test]
async fn a_text_with_no_medication_reports_no_entity() {
    let router = router();
    let cases = [
        "The weather is fine today.",
        "Patient is 44 years old and lives alone.",
        // Nothing here names a medication, so the dosing words belong to nothing and are
        // reported on nothing.
        "Take 2 tablets by mouth twice daily for 10 days.",
        "a",
        &"a".repeat(10_000),
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        assert_eq!(
            entities(&answer),
            Vec::<Value>::new(),
            "case {:?}: nothing in this text names a medication, got {answer}",
            &text[..text.len().min(40)]
        );
        let version = answer["ModelVersion"].as_str().unwrap_or_default();
        let parts: Vec<&str> = version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts.iter().all(|part| {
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
    let text = "Discharge meds: metformin 1000 mg BID, lisinopril 20 mg daily, \
                atorvastatin 40 mg at bedtime. Ventolin inhaler 2 puffs q6h prn.";
    let answer = infer(&router, text).await;
    let found = entities(&answer);
    assert!(
        found.len() >= 4,
        "the text names four medications, got {} in {answer}",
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

    let mut ids = Vec::new();
    for entity in &found {
        ids.push(entity["Id"].as_i64().unwrap_or_default());
        for attribute in entity["Attributes"].as_array().cloned().unwrap_or_default() {
            ids.push(attribute["Id"].as_i64().unwrap_or_default());
        }
    }
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        unique.len(),
        ids.len(),
        "every Id in one response is unique, got {ids:?}"
    );
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "the Ids of one response increase monotonically, got {ids:?}"
    );
    assert_answer_is_well_formed("a discharge list", text, &answer);
}

/// The inference reads nothing and writes nothing: the same text always gets the same
/// answer, whatever was inferred in between.
#[tokio::test]
async fn the_same_text_always_gets_the_same_answer() {
    let router = router();
    let text = "Metformin 500 mg po BID for 30 days.";
    let first = infer(&router, text).await;
    let _ = infer(&router, "Lantus 20 units subcutaneously at bedtime.").await;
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
            format!("{} metformin", "a".repeat(10_000 - " metformin".len())),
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
        let (status, answer) = call(&router, "InferRxNorm", &json!({"Text": text})).await;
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

// --- The asynchronous RxNorm inference job -----------------------------------------
//
// RULE: `StartRxNormInferenceJob` records one job of the RxNorm family and RUNS it —
// every document under the submitted `InputDataConfig` folder is linked against RxNorm by
// the SAME pass the synchronous operation answers with, and that analysis is written back
// under the submitted `OutputDataConfig` prefix — while `DescribeRxNormInferenceJob`
// reports that stored job: exactly what the start call was given, plus the status the
// clock has moved it to. A `JobId` resolves within the RxNorm family alone.

/// The Region every asynchronous request signs for, and the one object storage is
/// addressed to.
const BATCH_REGION: &str = "us-east-1";

/// The statuses the model's `JobStatus` enum calls finished, for the polls below.
const TERMINAL_STATUSES: &[&str] = &["COMPLETED", "PARTIAL_SUCCESS", "FAILED", "STOPPED"];

/// How long a poll waits for a job to finish before the test gives up.
///
/// Deliberately generous: the job's own spans are fractions of a second, and this bound is
/// only here so a wedged run fails the test instead of hanging it.
const TERMINAL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a poll waits between two looks at a job.
///
/// `std::thread::sleep` rather than `tokio::time::sleep`: the workspace pins tokio without
/// its `time` feature, and each test awaits nothing else while it waits.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(20);

/// This service mounted beside the object storage its jobs read and write, on ONE shared
/// engine, plus an S3 client over the router's own in-process callback — the very seam a
/// job's run reaches object storage through.
struct Batch {
    router: MultiServiceRouter,
    s3: ::aws_sdk_s3::Client,
}

impl Batch {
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
        let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
        let s3 = ::service_common::s3_client::s3_client(&callback, BATCH_REGION);
        Self { router, s3 }
    }

    /// Call `operation` with `body`, signed for [`BATCH_REGION`] so the handler addresses
    /// object storage in the same Region this suite staged its documents in.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{BATCH_REGION}/\
                     comprehendmedical/aws4_request, SignedHeaders=host;x-amz-date, \
                     Signature=deadbeef"
                ),
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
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

    /// Start an RxNorm job with `body` and return the `JobId` it minted.
    async fn start_job(&self, case: &str, body: &Value) -> String {
        let (status, answer) = self.call("StartRxNormInferenceJob", body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: starting an RxNorm job must answer 200, got {status} {answer}"
        );
        answer["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {answer}"))
            .to_string()
    }

    /// Describe an RxNorm job and return its `ComprehendMedicalAsyncJobProperties`.
    async fn describe_job(&self, case: &str, job_id: &str) -> Value {
        let (status, answer) = self
            .call("DescribeRxNormInferenceJob", &json!({"JobId": job_id}))
            .await;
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
        let started = std::time::Instant::now();
        loop {
            let properties = self.describe_job(case, job_id).await;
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
}

/// A start body carrying everything the model requires, plus `extra`.
///
/// The required members are the model's own: `InputDataConfig`, `OutputDataConfig`,
/// `DataAccessRoleArn` and `LanguageCode`
/// (`smithy_query(query="operation",operation="StartRxNormInferenceJob")`).
fn start_body(input: Value, output: Value, extra: Vec<(&str, Value)>) -> Value {
    let mut body = json!({
        "InputDataConfig": input,
        "OutputDataConfig": output,
        "DataAccessRoleArn": "arn:aws:iam::123456789012:role/CMBatchRole",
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
        "{prefix}{}-RxNormInference-{job_id}/",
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

/// One document a row stages.
struct Document {
    key: &'static str,
    text: &'static str,
}

/// One row of the run table.
struct RunCase {
    case: &'static str,
    input_bucket: &'static str,
    input_prefix: &'static str,
    output_bucket: &'static str,
    output_key: Option<&'static str>,
    documents: Vec<Document>,
}

/// A finished RxNorm job reports `COMPLETED`, its describe reports back exactly what the
/// submission asked for, and its run has written, under the submitted output prefix, one
/// `.out` file per input document carrying the RxNorm entities of THAT document's text —
/// the same entities the synchronous operation reports — beside the file describing the
/// results that `ManifestFilePath` points at.
///
/// The rows span what the rule generalises over: how many documents an input holds and how
/// they are keyed, whether a document names a medication at all, whether input and output
/// share a bucket, and whether an output prefix was given.
#[tokio::test]
async fn an_rx_norm_job_links_every_input_document_and_its_describe_reports_the_run() {
    let rows = vec![
        RunCase {
            case: "one document under an input prefix",
            input_bucket: "rxnorm-run-one",
            input_prefix: "input/",
            output_bucket: "rxnorm-run-one",
            output_key: Some("output/"),
            documents: vec![Document {
                key: "input/doc.txt",
                text: "Metformin 500 mg po BID for 30 days.",
            }],
        },
        RunCase {
            case: "several documents, one of them under a nested key",
            input_bucket: "rxnorm-run-many",
            input_prefix: "corpus/",
            output_bucket: "rxnorm-run-many",
            output_key: Some("results/rxnorm/"),
            documents: vec![
                Document {
                    key: "corpus/first.txt",
                    text: "Lantus 20 units subcutaneously at bedtime.",
                },
                Document {
                    key: "corpus/deeper/second.txt",
                    text: "Ventolin inhaler 2 puffs q6h prn.",
                },
                Document {
                    key: "corpus/third.txt",
                    text: "Blood pressure was stable throughout.",
                },
            ],
        },
        RunCase {
            case: "input and output in different buckets and no output prefix",
            input_bucket: "rxnorm-run-in",
            input_prefix: "docs/",
            output_bucket: "rxnorm-run-out",
            output_key: None,
            documents: vec![Document {
                key: "docs/note.txt",
                text: "Atorvastatin 40 mg tablet at bedtime.",
            }],
        },
    ];

    let emulator = Batch::new();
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
                &start_body(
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
            "case {case:?}: a run that read and wrote its documents must report COMPLETED, \
             got {properties}"
        );
        // The describe reports the stored submission, member for member.
        assert_eq!(
            properties["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: the describe must report the job it was asked about, got \
             {properties}"
        );
        assert_eq!(
            properties["JobName"].as_str(),
            Some(name.as_str()),
            "case {case:?}: the describe must report the submitted JobName, got {properties}"
        );
        assert_eq!(
            properties["InputDataConfig"], input,
            "case {case:?}: the describe must report the submitted input location, got \
             {properties}"
        );
        assert_eq!(
            properties["OutputDataConfig"], output,
            "case {case:?}: the describe must report the submitted output location, got \
             {properties}"
        );
        assert_eq!(
            properties["LanguageCode"].as_str(),
            Some("en"),
            "case {case:?}: the describe must report the submitted language, got {properties}"
        );
        assert_eq!(
            properties["DataAccessRoleArn"].as_str(),
            Some("arn:aws:iam::123456789012:role/CMBatchRole"),
            "case {case:?}: the describe must report the submitted role, got {properties}"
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
        assert!(
            properties["ExpirationTime"].as_f64() > properties["SubmitTime"].as_f64(),
            "case {case:?}: a job's metadata expires after it was submitted, got {properties}"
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
            // The analysis written for a document is the SAME linking pass the synchronous
            // operation answers with, member for member.
            let synchronous = infer(&emulator.router, document.text).await;
            assert_eq!(
                analysed["Entities"], synchronous["Entities"],
                "case {case:?}: the output for {} must carry the entities the synchronous \
                 linking reports, got {analysed}",
                document.key,
            );
            assert_eq!(
                analysed["ModelVersion"], synchronous["ModelVersion"],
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
struct InputLocationCase {
    case: &'static str,
    /// The bucket the row submits, which a row may point at one this account does not
    /// hold.
    bucket: &'static str,
    /// The `S3Key` the row submits, or `None` for a submission that names no path at all.
    s3_key: Option<&'static str>,
    /// Whether the submission must be accepted.
    accepted: bool,
}

/// RULE: `InputDataConfig$S3Key` is the path to the input data FILES — a folder — so a
/// submission is resolved against that folder before a `JobId` is minted: a location this
/// account's object storage holds no document under is refused with the modelled
/// `ResourceNotFoundException` and starts no job, while the folder that DOES hold the
/// documents starts one.
///
/// The rows span what the rule generalises over: the folder holding a document, that folder
/// written without its delimiter, a parent folder, no path at all, the KEY of an existing
/// document (nothing is under it), a sibling prefix holding nothing, a stem of a key rather
/// than a folder, and a bucket this account does not hold.
#[tokio::test]
async fn the_submitted_input_folder_is_resolved_before_an_rx_norm_job_is_started() {
    let rows = vec![
        InputLocationCase {
            case: "the folder holding the document",
            bucket: "rxnorm-input-held",
            s3_key: Some("visits/2024/"),
            accepted: true,
        },
        InputLocationCase {
            case: "the folder written without its trailing delimiter",
            bucket: "rxnorm-input-held",
            s3_key: Some("visits/2024"),
            accepted: true,
        },
        InputLocationCase {
            case: "a parent folder of the document",
            bucket: "rxnorm-input-held",
            s3_key: Some("visits/"),
            accepted: true,
        },
        InputLocationCase {
            case: "no path at all, which is the whole bucket",
            bucket: "rxnorm-input-held",
            s3_key: None,
            accepted: true,
        },
        InputLocationCase {
            case: "the key of the existing document, which holds nothing under it",
            bucket: "rxnorm-input-held",
            s3_key: Some("visits/2024/visit.txt"),
            accepted: false,
        },
        InputLocationCase {
            case: "a sibling folder holding no document",
            bucket: "rxnorm-input-held",
            s3_key: Some("pending/"),
            accepted: false,
        },
        InputLocationCase {
            case: "a stem of the document's key rather than a folder",
            bucket: "rxnorm-input-held",
            s3_key: Some("visits/20"),
            accepted: false,
        },
        InputLocationCase {
            case: "a bucket this account does not hold",
            bucket: "rxnorm-input-absent",
            s3_key: Some("visits/"),
            accepted: false,
        },
    ];

    let emulator = Batch::new();
    emulator
        .create_bucket("the input bucket", "rxnorm-input-held")
        .await;
    emulator
        .create_bucket("the output bucket", "rxnorm-input-out")
        .await;
    emulator
        .put_object(
            "the staged document",
            "rxnorm-input-held",
            "visits/2024/visit.txt",
            b"Metformin 500 mg po BID.",
        )
        .await;

    for row in &rows {
        let case = row.case;
        let mut input = json!({"S3Bucket": row.bucket});
        if let Some(s3_key) = row.s3_key {
            input["S3Key"] = json!(s3_key);
        }
        let body = start_body(
            input,
            json!({"S3Bucket": "rxnorm-input-out", "S3Key": "out/"}),
            vec![("JobName", json!(job_name(case)))],
        );
        let (status, answer) = emulator.call("StartRxNormInferenceJob", &body).await;
        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a folder holding a document starts a job, got {status} {answer}"
            );
            let job_id = answer["JobId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {answer}"));
            // The job the submission started is the one the describe reports.
            let properties = emulator.describe_job(case, job_id).await;
            assert_eq!(
                properties["JobId"].as_str(),
                Some(job_id),
                "case {case:?}: the started job must be readable back, got {properties}"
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
/// independent job.
///
/// The rows span the members a reuse of the token may change.
#[tokio::test]
async fn a_repeat_of_one_rx_norm_submission_names_the_job_it_already_created() {
    let emulator = Batch::new();
    emulator
        .create_bucket("the input bucket", "rxnorm-token-in")
        .await;
    emulator
        .create_bucket("the second input bucket", "rxnorm-token-second")
        .await;
    emulator
        .create_bucket("the output bucket", "rxnorm-token-out")
        .await;
    for bucket in ["rxnorm-token-in", "rxnorm-token-second"] {
        emulator
            .put_object(
                "the staged document",
                bucket,
                "in/note.txt",
                b"Lantus 20 units subcutaneously at bedtime.",
            )
            .await;
    }

    let token = "rxnorm-token-0001";
    let input = json!({"S3Bucket": "rxnorm-token-in", "S3Key": "in/"});
    let output = json!({"S3Bucket": "rxnorm-token-out", "S3Key": "out/"});
    let first = start_body(
        input.clone(),
        output.clone(),
        vec![("ClientRequestToken", json!(token)), ("JobName", json!("first"))],
    );
    let job_id = emulator.start_job("the first submission", &first).await;
    let repeated = emulator.start_job("the same submission again", &first).await;
    assert_eq!(
        repeated, job_id,
        "a repeat of one submission names the job it already created, got {repeated} \
         after {job_id}"
    );

    // Each row reuses the token with ONE member changed, which makes it a submission of
    // its own.
    let rows: Vec<(&str, Value)> = vec![
        (
            "another JobName",
            start_body(
                input.clone(),
                output.clone(),
                vec![
                    ("ClientRequestToken", json!(token)),
                    ("JobName", json!("second")),
                ],
            ),
        ),
        (
            "another input location",
            start_body(
                json!({"S3Bucket": "rxnorm-token-second", "S3Key": "in/"}),
                output.clone(),
                vec![
                    ("ClientRequestToken", json!(token)),
                    ("JobName", json!("first")),
                ],
            ),
        ),
        (
            "another output prefix",
            start_body(
                input.clone(),
                json!({"S3Bucket": "rxnorm-token-out", "S3Key": "elsewhere/"}),
                vec![
                    ("ClientRequestToken", json!(token)),
                    ("JobName", json!("first")),
                ],
            ),
        ),
        (
            "another KMS key",
            start_body(
                input.clone(),
                output.clone(),
                vec![
                    ("ClientRequestToken", json!(token)),
                    ("JobName", json!("first")),
                    (
                        "KMSKey",
                        json!("arn:aws:kms:us-east-1:123456789012:key/11111111-2222-3333-4444-555555555555"),
                    ),
                ],
            ),
        ),
    ];
    for (case, body) in &rows {
        let other = emulator.start_job(case, body).await;
        assert_ne!(
            other, job_id,
            "case {case:?}: the token with a different request is a submission of its own, \
             got {other}"
        );
        // And the first job is left exactly as it was: it still answers to its own id.
        let properties = emulator.describe_job(case, &job_id).await;
        assert_eq!(
            properties["JobName"].as_str(),
            Some("first"),
            "case {case:?}: the first job must be untouched, got {properties}"
        );
    }
}

/// RULE: a `JobId` resolves within the family whose start operation minted it, so an id
/// this family holds no job for — never minted, minted by another family, or aged out with
/// its metadata — is refused with the service's own fixed sentence, which echoes nothing of
/// the request.
#[tokio::test]
async fn an_rx_norm_describe_resolves_only_ids_of_its_own_family() {
    let emulator = Batch::new();
    emulator
        .create_bucket("the input bucket", "rxnorm-family-in")
        .await;
    emulator
        .create_bucket("the output bucket", "rxnorm-family-out")
        .await;
    emulator
        .put_object(
            "the staged document",
            "rxnorm-family-in",
            "in/note.txt",
            b"Patient Jane Doe takes metformin 500 mg po BID.",
        )
        .await;
    let body = start_body(
        json!({"S3Bucket": "rxnorm-family-in", "S3Key": "in/"}),
        json!({"S3Bucket": "rxnorm-family-out", "S3Key": "out/"}),
        vec![("JobName", json!("of another family"))],
    );
    let (status, answer) = emulator.call("StartPHIDetectionJob", &body).await;
    assert_eq!(
        status, 200,
        "setup: starting a PHI job must answer 200, got {status} {answer}"
    );
    let other_family_id = answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a JobId, got {answer}"))
        .to_string();

    let rows: Vec<(&str, String)> = vec![
        (
            "an id minted by another job family",
            other_family_id.clone(),
        ),
        (
            "an id of the minted shape this account never minted",
            "0".repeat(32),
        ),
        ("an id nothing resembles", "no-such-job".to_string()),
    ];
    for (case, job_id) in &rows {
        let (status, answer) = emulator
            .call("DescribeRxNormInferenceJob", &json!({"JobId": job_id}))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: an id this family holds no job for is refused, got {status} {answer}"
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
    }
}

// ---------------------------------------------------------------------------
// `ListRxNormInferenceJobs`: the jobs the RxNorm family's own store holds, narrowed by
// every member the caller set on the filter, in the order the filter documents, cut at
// `MaxResults` and resumable with the `NextToken` the previous page returned.

/// The members of the modelled `JobStatus` enum
/// (`smithy_query(query="shape",shape="JobStatus")`), which is what a filter's
/// `JobStatus` and a listed job's `JobStatus` are drawn from.
const JOB_STATUSES: &[&str] = &[
    "SUBMITTED",
    "IN_PROGRESS",
    "COMPLETED",
    "PARTIAL_SUCCESS",
    "FAILED",
    "STOP_REQUESTED",
    "STOPPED",
];

/// List RxNorm jobs with `body`, asserting the call succeeded.
async fn list_rx_norm_jobs(emulator: &Batch, case: &str, body: &Value) -> Value {
    let (status, answer) = emulator.call("ListRxNormInferenceJobs", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing RxNorm jobs must answer 200, got {status} {answer}"
    );
    answer
}

/// The jobs of a list answer, in the order the answer reported them.
fn listed_jobs(answer: &Value) -> Vec<Value> {
    answer["ComprehendMedicalAsyncJobPropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("a list answer must carry a job list, got {answer}"))
}

/// The `JobId` of every job of a list answer, in the order the answer reported them.
fn listed_job_ids(answer: &Value) -> Vec<String> {
    listed_jobs(answer)
        .iter()
        .map(|job| job["JobId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Walk every page of a list of `page_size` jobs, returning the ids in the order they
/// were reported and asserting no page exceeds the page size.
async fn paged_job_ids(emulator: &Batch, case: &str, page_size: usize, filter: &Value) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut body = json!({"MaxResults": page_size});
        if filter.is_object() {
            body["Filter"] = filter.clone();
        }
        if let Some(ref next) = token {
            body["NextToken"] = json!(next);
        }
        let answer = list_rx_norm_jobs(emulator, case, &body).await;
        let page = listed_job_ids(&answer);
        assert!(
            page.len() <= page_size,
            "case {case:?}: a page must carry at most MaxResults jobs, got {}",
            page.len()
        );
        seen.extend(page);
        token = answer["NextToken"].as_str().map(str::to_string);
        pages += 1;
        assert!(
            pages <= seen.len() + 2,
            "case {case:?}: paging did not terminate after {pages} pages, having seen {seen:?}"
        );
        if token.is_none() {
            break;
        }
    }
    seen
}

/// Stage one document in object storage under `slug`-in/`in/` and start one RxNorm job per
/// entry of `names` against it, returning the `JobId`s in the order they were started.
async fn start_listable_rx_norm_jobs(emulator: &Batch, slug: &str, names: &[&str]) -> Vec<String> {
    let input_bucket = format!("{slug}-in");
    let output_bucket = format!("{slug}-out");
    emulator.create_bucket("the input bucket", &input_bucket).await;
    emulator
        .create_bucket("the output bucket", &output_bucket)
        .await;
    emulator
        .put_object(
            "the staged document",
            &input_bucket,
            "in/note.txt",
            b"Patient takes metformin 500 mg po BID.",
        )
        .await;
    let mut started = Vec::new();
    for name in names {
        let body = start_body(
            json!({"S3Bucket": input_bucket, "S3Key": "in/"}),
            json!({"S3Bucket": output_bucket, "S3Key": "out/"}),
            vec![("JobName", json!(name))],
        );
        started.push(emulator.start_job(name, &body).await);
    }
    started
}

/// RULE: a list of a job family answers with the jobs that family's start operation
/// actually recorded, reporting each one exactly as its own describe does, in ascending
/// submit order, cut at `MaxResults` and continued by the `NextToken` the previous page
/// returned — a token this service did not issue names no page at all.
///
/// The rows span what the rule generalises over: every page size from one job to more than
/// the family holds, and tokens of every shape the service never minted.
#[tokio::test]
async fn listing_rx_norm_jobs_reports_what_start_recorded_and_pages_for_any_page_size() {
    let emulator = Batch::new();
    let names = [
        "rxnorm listed first",
        "rxnorm listed second",
        "rxnorm listed third",
        "rxnorm listed fourth",
    ];
    let created = start_listable_rx_norm_jobs(&emulator, "rxnorm-paged", &names).await;

    for page_size in [1_usize, 2, 3, 4, 100, 500] {
        let case = format!("page size {page_size}");
        let seen = paged_job_ids(&emulator, &case, page_size, &Value::Null).await;
        assert_eq!(
            seen, created,
            "case {case:?}: expected every started job in submit order, got {seen:?}"
        );
    }

    // One page holding every job: what it reports of each job is what the start call was
    // given, and what that job's own describe reports.
    let answer = list_rx_norm_jobs(&emulator, "every job of the family", &json!({})).await;
    assert!(
        answer["NextToken"].is_null(),
        "case {:?}: a page that ends the list carries no NextToken, got {answer}",
        "every job of the family"
    );
    let jobs = listed_jobs(&answer);
    assert_eq!(
        jobs.len(),
        created.len(),
        "case {:?}: expected {} jobs, got {answer}",
        "every job of the family",
        created.len()
    );
    for (index, job) in jobs.iter().enumerate() {
        let case = names[index];
        for (member, expected) in [
            ("JobId", json!(created[index].clone())),
            ("JobName", json!(case)),
            ("LanguageCode", json!("en")),
            (
                "DataAccessRoleArn",
                json!("arn:aws:iam::123456789012:role/CMBatchRole"),
            ),
            (
                "InputDataConfig",
                json!({"S3Bucket": "rxnorm-paged-in", "S3Key": "in/"}),
            ),
            (
                "OutputDataConfig",
                json!({"S3Bucket": "rxnorm-paged-out", "S3Key": "out/"}),
            ),
        ] {
            assert_eq!(
                job[member], expected,
                "case {case:?}: the list must report member {member:?} as start was given it, \
                 got {job}"
            );
        }
        let status = job["JobStatus"].as_str().unwrap_or_default();
        assert!(
            JOB_STATUSES.contains(&status),
            "case {case:?}: a listed job reports a modelled JobStatus, got {status:?}"
        );
        assert!(
            job["SubmitTime"].as_f64().is_some_and(|at| at > 0.0),
            "case {case:?}: a listed job carries the time it was submitted, got {job}"
        );
        assert!(
            job["ExpirationTime"].as_f64() > job["SubmitTime"].as_f64(),
            "case {case:?}: job metadata expires after it was submitted, got {job}"
        );
        assert_eq!(
            job["ModelVersion"].as_str().map(str::is_empty),
            Some(false),
            "case {case:?}: a listed job reports the model version, got {job}"
        );
        let described = emulator.describe_job(case, &created[index]).await;
        for member in [
            "JobId",
            "JobName",
            "LanguageCode",
            "DataAccessRoleArn",
            "InputDataConfig",
            "OutputDataConfig",
            "SubmitTime",
            "ExpirationTime",
            "ModelVersion",
        ] {
            assert_eq!(
                job[member], described[member],
                "case {case:?}: the list and the describe must report one job, member \
                 {member:?}: {job} vs {described}"
            );
        }
    }

    // A `NextToken` this service never issued names no page: it is refused rather than
    // silently restarting the list.
    for token in ["not-a-token", "61", "zz", &"ab".repeat(40)] {
        let (status, answer) = emulator
            .call("ListRxNormInferenceJobs", &json!({"NextToken": token}))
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

/// RULE: every member the caller sets on the filter narrows the list to the jobs that
/// match it, and the order is the one the filter's own documentation states — a list
/// bounded only by `SubmitTimeAfter` is newest first, every other list oldest first.
///
/// The rows span what the rule generalises over: each filter member alone, a member that
/// matches nothing, several members at once, members that cannot both hold, and time bounds
/// that span every job and none of them. The time bounds are taken from the submit times
/// the store itself reports, so no row depends on how fast the host runs.
#[tokio::test]
async fn listing_rx_norm_jobs_honours_every_filter_member_and_its_documented_order() {
    let emulator = Batch::new();
    let names = [
        "rxnorm filtered alpha",
        "rxnorm filtered beta",
        "rxnorm filtered gamma",
    ];
    let created = start_listable_rx_norm_jobs(&emulator, "rxnorm-filtered", &names).await;

    // Each job reaches a terminal status on the clock, so a status filter is stable from
    // here on; the status itself is read back rather than assumed.
    let mut statuses = Vec::new();
    for (name, job_id) in names.iter().zip(&created) {
        let properties = emulator.poll_until_terminal(name, job_id).await;
        statuses.push(
            properties["JobStatus"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
    }

    // The submit times the store reports are what a time bound is compared against.
    let all = list_rx_norm_jobs(&emulator, "every job of the family", &json!({})).await;
    let submitted: Vec<f64> = listed_jobs(&all)
        .iter()
        .map(|job| {
            job["SubmitTime"]
                .as_f64()
                .unwrap_or_else(|| panic!("a listed job carries its submit time, got {job}"))
        })
        .collect();
    let earliest = *submitted
        .first()
        .expect("the family holds the jobs this test started");
    let latest = *submitted
        .last()
        .expect("the family holds the jobs this test started");
    let newest_first: Vec<String> = created.iter().rev().cloned().collect();
    let with_first_status: Vec<String> = created
        .iter()
        .zip(&statuses)
        .filter(|(_, status)| status.as_str() == statuses[0].as_str())
        .map(|(job_id, _)| job_id.clone())
        .collect();

    let cases: Vec<(String, Value, Vec<String>)> = vec![
        ("no filter at all".to_string(), json!({}), created.clone()),
        (
            "JobName names one job".to_string(),
            json!({"Filter": {"JobName": names[1]}}),
            vec![created[1].clone()],
        ),
        (
            "JobName matches no job".to_string(),
            json!({"Filter": {"JobName": "rxnorm filtered absent"}}),
            vec![],
        ),
        (
            format!("JobStatus {:?}, which a job reached", statuses[0]),
            json!({"Filter": {"JobStatus": statuses[0]}}),
            with_first_status.clone(),
        ),
        (
            "JobStatus no job reached".to_string(),
            json!({"Filter": {"JobStatus": "STOP_REQUESTED"}}),
            vec![],
        ),
        (
            "SubmitTimeBefore every job: oldest first".to_string(),
            json!({"Filter": {"SubmitTimeBefore": latest + 1.0}}),
            created.clone(),
        ),
        (
            "SubmitTimeAfter every job: newest first".to_string(),
            json!({"Filter": {"SubmitTimeAfter": earliest - 1.0}}),
            newest_first.clone(),
        ),
        (
            "SubmitTimeBefore the first job was submitted".to_string(),
            json!({"Filter": {"SubmitTimeBefore": earliest - 1.0}}),
            vec![],
        ),
        (
            "SubmitTimeAfter the last job was submitted".to_string(),
            json!({"Filter": {"SubmitTimeAfter": latest + 1.0}}),
            vec![],
        ),
        (
            "both time bounds spanning every job: oldest first".to_string(),
            json!({"Filter": {
                "SubmitTimeAfter": earliest - 1.0,
                "SubmitTimeBefore": latest + 1.0,
            }}),
            created.clone(),
        ),
        (
            "every filter member at once".to_string(),
            json!({"Filter": {
                "JobName": names[2],
                "JobStatus": statuses[2],
                "SubmitTimeAfter": earliest - 1.0,
                "SubmitTimeBefore": latest + 1.0,
            }}),
            vec![created[2].clone()],
        ),
        (
            "members that cannot both hold".to_string(),
            json!({"Filter": {"JobName": names[0], "SubmitTimeAfter": latest + 1.0}}),
            vec![],
        ),
    ];

    for (case, body, expected) in cases {
        let answer = list_rx_norm_jobs(&emulator, &case, &body).await;
        let listed = listed_job_ids(&answer);
        assert_eq!(
            listed, expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
        // Paging reports the same jobs in the same order, one at a time.
        let filter = body["Filter"].clone();
        let paged = paged_job_ids(&emulator, &format!("{case}, one job per page"), 1, &filter).await;
        assert_eq!(
            paged, expected,
            "case {case:?}: paging one job at a time must report the same order, got {paged:?}"
        );
    }

    // A bound BETWEEN the submitted jobs splits them along the order each direction
    // reports: the ascending list keeps the jobs up to the bound, the descending one the
    // jobs from it, and between them they cover every job (both bounds are inclusive, so a
    // job submitted exactly at the bound is reported by either).
    let midpoint = (earliest + latest) / 2.0;
    let before = listed_job_ids(
        &list_rx_norm_jobs(
            &emulator,
            "SubmitTimeBefore a bound between the jobs",
            &json!({"Filter": {"SubmitTimeBefore": midpoint}}),
        )
        .await,
    );
    let after = listed_job_ids(
        &list_rx_norm_jobs(
            &emulator,
            "SubmitTimeAfter a bound between the jobs",
            &json!({"Filter": {"SubmitTimeAfter": midpoint}}),
        )
        .await,
    );
    assert_eq!(
        before,
        created[..before.len()].to_vec(),
        "case {:?}: an ascending list keeps the oldest jobs, got {before:?}",
        "SubmitTimeBefore a bound between the jobs"
    );
    assert_eq!(
        after,
        newest_first[..after.len()].to_vec(),
        "case {:?}: a descending list keeps the newest jobs, got {after:?}",
        "SubmitTimeAfter a bound between the jobs"
    );
    let mut covered: Vec<String> = before.iter().chain(after.iter()).cloned().collect();
    covered.sort();
    covered.dedup();
    let mut every = created.clone();
    every.sort();
    assert_eq!(
        covered, every,
        "case {:?}: the two bounds must cover every job, got {covered:?}",
        "a bound between the jobs"
    );
}

/// RULE: each job family lists the jobs its OWN start operation recorded, so a job of
/// another family is never reported by this family's list, however alike the two
/// submissions are.
#[tokio::test]
async fn an_rx_norm_list_reports_only_its_own_family() {
    let emulator = Batch::new();
    emulator
        .create_bucket("the input bucket", "rxnorm-families-in")
        .await;
    emulator
        .create_bucket("the output bucket", "rxnorm-families-out")
        .await;
    emulator
        .put_object(
            "the staged document",
            "rxnorm-families-in",
            "in/note.txt",
            b"Patient takes metformin 500 mg po BID.",
        )
        .await;
    let body = start_body(
        json!({"S3Bucket": "rxnorm-families-in", "S3Key": "in/"}),
        json!({"S3Bucket": "rxnorm-families-out", "S3Key": "out/"}),
        vec![
            ("JobName", json!("shared by every family")),
            ("ClientRequestToken", json!("one-token-every-family-sees")),
        ],
    );
    let rx_norm = emulator.start_job("the RxNorm submission", &body).await;

    // (the other family's start, the list that reports it)
    let others = [
        ("StartPHIDetectionJob", "ListPHIDetectionJobs"),
        (
            "StartEntitiesDetectionV2Job",
            "ListEntitiesDetectionV2Jobs",
        ),
        ("StartSNOMEDCTInferenceJob", "ListSNOMEDCTInferenceJobs"),
    ];
    for (start, list) in others {
        let (status, answer) = emulator.call(start, &body).await;
        assert_eq!(
            status, 200,
            "case {start:?}: the same submission starts a job of its own family, got \
             {status} {answer}"
        );
        let other_id = answer["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {start:?}: expected a JobId, got {answer}"))
            .to_string();
        assert_ne!(
            other_id, rx_norm,
            "case {start:?}: one token per family, so each family mints its own job"
        );

        let (status, answer) = emulator.call(list, &json!({})).await;
        assert_eq!(
            status, 200,
            "case {list:?}: expected 200, got {status} {answer}"
        );
        let listed: Vec<String> = answer["ComprehendMedicalAsyncJobPropertiesList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|job| job["JobId"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            listed,
            vec![other_id.clone()],
            "case {list:?}: a list reports only its own family's jobs, got {listed:?}"
        );
    }

    let answer = list_rx_norm_jobs(&emulator, "the RxNorm family", &json!({})).await;
    assert_eq!(
        listed_job_ids(&answer),
        vec![rx_norm.clone()],
        "case {:?}: the RxNorm list reports its own job alone, got {answer}",
        "the RxNorm family"
    );
}

/// RULE: a list request outside a modelled bound is refused with this service's own client
/// error, and both ends of each bound are served.
///
/// The bounds are the model's own: `MaxResults` has `range 1..500`, the filter's `JobName`
/// `length 1..256` with `pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$` and its `JobStatus` is
/// the `JobStatus` enum (`smithy_query(query="operation",operation="ListRxNormInferenceJobs")`
/// and `smithy_query(query="shape",shape="ComprehendMedicalAsyncJobFilter")`).
#[tokio::test]
async fn a_list_of_rx_norm_jobs_outside_a_modelled_bound_is_refused() {
    let emulator = Batch::new();
    let longest_name = "a".repeat(256);
    let too_long_name = "a".repeat(257);
    // (case, the request, the status expected)
    let cases: Vec<(&str, Value, u16)> = vec![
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
            "a filter JobStatus the enum carries",
            json!({"Filter": {"JobStatus": "COMPLETED"}}),
            200,
        ),
        (
            "a filter JobStatus the enum does not carry",
            json!({"Filter": {"JobStatus": "ALMOST_DONE"}}),
            400,
        ),
    ];

    for (case, body, expected_status) in cases {
        let (status, answer) = emulator.call("ListRxNormInferenceJobs", &body).await;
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

// ---------------------------------------------------------------------------
// `StopRxNormInferenceJob`: the stop of a job of THIS family, which depends only on
// whether the job it names has finished — a job still running is asked to stop and ends
// `STOPPED`, a job that already reached a terminal status has nothing left to stop, and an
// id this family holds no job for resolves to nothing at all.

/// The whole sentence a stop naming a job that has already finished is refused with: fixed
/// text that echoes nothing of the request.
const JOB_ALREADY_TERMINAL: &str = "Job is already in terminal state.";

/// The whole sentence a request naming a job this family holds no record of is refused
/// with, as the describe tests above assert for the same lookup.
const JOB_NOT_FOUND: &str = "Could not find specified job.";

/// Stage one document under `s3://{bucket}/in/` so a submission has an input folder to
/// resolve, and answer with a start body naming it.
async fn stop_case_body(emulator: &Batch, case: &str, bucket: &str) -> Value {
    emulator.create_bucket(case, bucket).await;
    emulator
        .put_object(
            case,
            bucket,
            "in/note.txt",
            b"Patient takes metformin 500 mg po BID and aspirin 81 mg daily.",
        )
        .await;
    start_body(
        json!({"S3Bucket": bucket, "S3Key": "in/"}),
        json!({"S3Bucket": bucket, "S3Key": "out/"}),
        vec![("JobName", json!(job_name(case)))],
    )
}

/// Ask `job_id` to stop and answer with the status and body.
async fn stop_job(emulator: &Batch, job_id: &str) -> (u16, Value) {
    emulator
        .call("StopRxNormInferenceJob", &json!({"JobId": job_id}))
        .await
}

/// Start a job with `body` and ask it to stop, answering with the id of a job whose stop
/// was ACCEPTED.
///
/// A start is answered before the job's own spans elapse, so the stop normally arrives
/// while the job is still running; on a host slow enough that the job finished first the
/// stop is refused, and this looks again with a fresh job rather than asserting on how fast
/// the host ran. The deadline is only here so a wedged run fails instead of hanging.
async fn job_whose_stop_was_accepted(emulator: &Batch, case: &str, body: &Value) -> String {
    let started = std::time::Instant::now();
    loop {
        let job_id = emulator.start_job(case, body).await;
        let (status, answer) = stop_job(emulator, &job_id).await;
        if status == 200 {
            assert_eq!(
                answer["JobId"].as_str(),
                Some(job_id.as_str()),
                "case {case:?}: an accepted stop answers with the job it stopped, got {answer}"
            );
            return job_id;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a stop is either accepted or refused as a client error, got {status} \
             {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(JOB_ALREADY_TERMINAL),
            "case {case:?}: only a finished job is refused, got {answer}"
        );
        assert!(
            started.elapsed() < TERMINAL_DEADLINE,
            "case {case:?}: no job of this family could be stopped before it finished"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// RULE: a stop of a job that has not finished is accepted and WRITTEN — the job leaves the
/// run it was in and the clock owes it `STOPPED`, never the status it would have reached on
/// its own — and a stop repeated while that first one is still pending is the same request
/// again, so it is accepted and changes nothing.
#[tokio::test]
async fn a_stop_of_an_unfinished_rx_norm_job_ends_it_stopped() {
    let emulator = Batch::new();
    let case = "a job asked to stop while it runs";
    let body = stop_case_body(&emulator, case, "rxnorm-stop-running").await;

    let job_id = job_whose_stop_was_accepted(&emulator, case, &body).await;

    // The stop is already recorded when it is answered: the job reports a status its own
    // stop produced, not one of the statuses a job left alone reaches.
    let pending = emulator.describe_job(case, &job_id).await;
    let reported = pending["JobStatus"].as_str().unwrap_or_default();
    assert!(
        reported == "STOP_REQUESTED" || reported == "STOPPED",
        "case {case:?}: an accepted stop takes effect at once, got {pending}"
    );

    // Asking the same job to stop again is the same request, so it is accepted while the
    // first stop is still pending and refused once the job has reached `STOPPED`.
    let (status, answer) = stop_job(&emulator, &job_id).await;
    if status == 200 {
        assert_eq!(
            answer["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: a repeated stop answers with the same job, got {answer}"
        );
    } else {
        assert_eq!(
            status, 400,
            "case {case:?}: a repeated stop is accepted or refused as a client error, got \
             {status} {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(JOB_ALREADY_TERMINAL),
            "case {case:?}: a repeat is only refused once the job finished, got {answer}"
        );
    }

    let settled = emulator.poll_until_terminal(case, &job_id).await;
    assert_eq!(
        settled["JobStatus"].as_str(),
        Some("STOPPED"),
        "case {case:?}: a job whose stop was accepted must end STOPPED, got {settled}"
    );
    // What the stop recorded is what every later reader of this family sees, the listing
    // included — the stop wrote to the one store the family reports from.
    let listed = list_rx_norm_jobs(&emulator, case, &json!({})).await;
    let stopped = listed_jobs(&listed)
        .into_iter()
        .find(|job| job["JobId"].as_str() == Some(job_id.as_str()))
        .unwrap_or_else(|| panic!("case {case:?}: expected {job_id} in the listing, got {listed}"));
    assert_eq!(
        stopped["JobStatus"].as_str(),
        Some("STOPPED"),
        "case {case:?}: the listing reports the stop too, got {stopped}"
    );
}

/// RULE: only a job that has not finished has a stop to request, so a stop naming a job in
/// ANY terminal status is refused with this service's modelled client error and leaves the
/// job exactly as it was.
///
/// The rows span how the job reached its terminal status — it ran to the end on its own, or
/// an earlier stop of this same operation ended it — which is what the rule generalises
/// over.
#[tokio::test]
async fn a_stop_of_a_finished_rx_norm_job_is_refused_and_changes_nothing() {
    let emulator = Batch::new();

    let completed_case = "a job that ran to the end";
    let completed_body = stop_case_body(&emulator, completed_case, "rxnorm-stop-completed").await;
    let completed = emulator.start_job(completed_case, &completed_body).await;

    let stopped_case = "a job an earlier stop ended";
    let stopped_body = stop_case_body(&emulator, stopped_case, "rxnorm-stop-stopped").await;
    let stopped = job_whose_stop_was_accepted(&emulator, stopped_case, &stopped_body).await;

    // (case, the job, the terminal status it must have reached)
    let rows: Vec<(&str, String, &str)> = vec![
        (completed_case, completed, "COMPLETED"),
        (stopped_case, stopped, "STOPPED"),
    ];
    for (case, job_id, expected_status) in rows {
        let before = emulator.poll_until_terminal(case, &job_id).await;
        assert_eq!(
            before["JobStatus"].as_str(),
            Some(expected_status),
            "case {case:?}: expected the job to reach {expected_status}, got {before}"
        );

        let (status, answer) = stop_job(&emulator, &job_id).await;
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

        let after = emulator.describe_job(case, &job_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused stop changes nothing about the job, got {after}"
        );
    }
}

/// RULE: a `JobId` resolves within the family whose start operation minted it, so a stop
/// naming an id this family holds no job for — never minted, or minted by another family —
/// is refused as a not-found resource with the service's own fixed sentence, which echoes
/// nothing of the request.
///
/// The rows span what the member's modelled constraints admit (`JobId`, length 1..32,
/// pattern `^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$`,
/// `smithy_query(query="operation",operation="StopRxNormInferenceJob")`), both ends of that
/// length included.
#[tokio::test]
async fn a_stop_naming_no_rx_norm_job_is_refused_as_not_found() {
    let emulator = Batch::new();
    let case = "a job of another family";
    let body = stop_case_body(&emulator, case, "rxnorm-stop-absent").await;
    let (status, answer) = emulator.call("StartSNOMEDCTInferenceJob", &body).await;
    assert_eq!(
        status, 200,
        "setup: the other family's job must start, got {status} {answer}"
    );
    let other_family = answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a JobId, got {answer}"))
        .to_string();

    let rows: Vec<(&str, String)> = vec![
        ("an id nothing ever minted", "no-such-job".to_string()),
        ("an id at the modelled length minimum", "j".to_string()),
        ("an id at the modelled length maximum", "0".repeat(32)),
        (
            "an id of the characters the pattern admits",
            "a.b_c:d/e=f+g%h@i 1".to_string(),
        ),
        ("an id another family minted", other_family),
    ];
    for (case, job_id) in &rows {
        let (status, answer) = stop_job(&emulator, job_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: an id this family holds no job for is refused, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected the modelled not-found error, got {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some(JOB_NOT_FOUND),
            "case {case:?}: expected {JOB_NOT_FOUND:?} and nothing of the request, got {answer}"
        );
    }
}
