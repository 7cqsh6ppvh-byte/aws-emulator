// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for SNOMED CT inference: the synchronous `InferSNOMEDCT` ontology
//! linking that places clinical concepts in medical text and links each one to the SNOMED
//! CT concepts it could refer to, and the asynchronous job family
//! (`StartSNOMEDCTInferenceJob` / `DescribeSNOMEDCTInferenceJob` /
//! `StopSNOMEDCTInferenceJob` / `ListSNOMEDCTInferenceJobs`) that applies the SAME pass to
//! every document of a submitted input folder.
//!
//! The rule under test for the synchronous operation is that the answer is computed from
//! the SUBMITTED TEXT: every
//! reported entity is a stretch of that text, its offsets delimit exactly the characters
//! it reports, its category and type say what kind of concept it is, the context around
//! it decides its traits, the words beside it become its attributes, the response counts
//! the characters it was given, and a text that names no clinical concept reports no
//! entity. Each table below therefore spans a class of input — every entity category,
//! every entity type, each context cue, each attribute type, both ends of the accepted
//! length — rather than one document.
//!
//! The rule under test for the job family is that a started job's terminal status reports
//! what its RUN did: the documents under the submitted `InputDataConfig` are read, analysed
//! by that same pass and written back under the submitted `OutputDataConfig`, and the
//! stored record a describe, a stop and a listing report is exactly what the start call was
//! given.
//!
//! Every request goes over the wire the service actually speaks (awsJson1_1, `POST /`
//! with `X-Amz-Target: ComprehendMedical_20181030.<Operation>`) through the same
//! `MultiServiceRouter` the emulator's front doors use, so these tests exercise routing,
//! validation, the handler and serialization together.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The `X-Amz-Target` prefix from the service's wire protocol.
const TARGET_PREFIX: &str = "ComprehendMedical_20181030";

/// The most characters this operation analyses: the limit it publishes, which is NARROWER
/// than the 10000 maximum of the `OntologyLinkingBoundedLengthString` its `Text` member
/// targets (`smithy_query(query="operation",operation="InferSNOMEDCT")`) — the recorded
/// wire analyses a note of this length and refuses one character more.
const TEXT_LIMIT: usize = 5_000;

/// The whole message a text past [`TEXT_LIMIT`] is refused with: the envelope this service
/// states every refused value in, naming the member and the limit of the operation asked
/// and echoing nothing of the submitted text.
fn over_the_limit_message() -> String {
    format!(
        "1 validation error detected: Value at 'text' failed to satisfy constraint: Member must \
         have length less than or equal to {TEXT_LIMIT}"
    )
}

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
    let (status, answer) = call(router, "InferSNOMEDCT", &json!({"Text": text})).await;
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

/// The entity of `answer` written exactly as `mention`.
fn entity_of<'a>(case: &str, answer: &'a Value, found: &'a [Value], mention: &str) -> &'a Value {
    found
        .iter()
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

/// Every offset pair in `answer` delimits exactly the `Text` it is reported with, on
/// entities and on their attributes alike.
fn assert_offsets_delimit_their_text(case: &str, text: &str, answer: &Value) {
    for entity in entities(answer) {
        let mut spans = vec![entity.clone()];
        spans.extend(entity["Attributes"].as_array().cloned().unwrap_or_default());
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

/// Whether `code` is written the way a SNOMED CT concept identifier is. Source: the
/// SNOMED CT identifier specification — a concept id is a string of 6 to 18 digits, and
/// it never starts with a zero.
fn is_snomedct_concept_id(code: &str) -> bool {
    (6..=18).contains(&code.chars().count())
        && code.chars().all(|digit| digit.is_ascii_digit())
        && !code.starts_with('0')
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

/// One row of the catalog table: the text, the mention as written, the modelled category
/// and type the mention is reported with (the type is absent for a body structure), the
/// concept id a reader of the ontology reaches first, and the trait a bare mention
/// licenses.
type CatalogRow = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    Option<&'static str>,
);

/// A mention of a clinical concept is reported as the stretch of text that names it, in
/// the modelled category and type of that kind of concept, and linked to the SNOMED CT
/// concepts the mention could refer to — most likely first.
///
/// The rows span every member of the modelled category enum (`MEDICAL_CONDITION`,
/// `ANATOMY`, `TEST_TREATMENT_PROCEDURE`), every member of the type enum (`DX_NAME`,
/// `TEST_NAME`, `PROCEDURE_NAME`, `TREATMENT_NAME`), every base trait a condition can
/// license, and several written forms of one concept (full name, synonym,
/// abbreviation) — so a handler that answered for one document rather than computing
/// from the text fails here.
#[tokio::test]
async fn a_mention_is_linked_to_its_snomedct_concepts() {
    let router = router();
    let cases: Vec<CatalogRow> = vec![
        (
            "Patient has type 2 diabetes mellitus.",
            "diabetes mellitus",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "44054006",
            Some("DIAGNOSIS"),
        ),
        (
            "The patient was diagnosed with diabetes.",
            "diabetes",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "73211009",
            Some("DIAGNOSIS"),
        ),
        (
            "Known T1DM.",
            "T1DM",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "46635009",
            Some("DIAGNOSIS"),
        ),
        (
            "Admitted with congestive heart failure.",
            "congestive heart failure",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "42343007",
            Some("DIAGNOSIS"),
        ),
        (
            "Patient reports fever.",
            "fever",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "386661006",
            Some("SYMPTOM"),
        ),
        (
            "Pitting edema on examination.",
            "edema",
            "MEDICAL_CONDITION",
            Some("DX_NAME"),
            "267038008",
            Some("SIGN"),
        ),
        (
            "The abdomen was soft and nontender.",
            "abdomen",
            "ANATOMY",
            None,
            "113345001",
            None,
        ),
        (
            "Examination of the knee was unremarkable.",
            "knee",
            "ANATOMY",
            None,
            "72696002",
            None,
        ),
        (
            "We will obtain a complete blood count.",
            "complete blood count",
            "TEST_TREATMENT_PROCEDURE",
            Some("TEST_NAME"),
            "26604007",
            None,
        ),
        (
            "An EKG was obtained.",
            "EKG",
            "TEST_TREATMENT_PROCEDURE",
            Some("TEST_NAME"),
            "29303009",
            None,
        ),
        (
            "Patient underwent a colonoscopy.",
            "colonoscopy",
            "TEST_TREATMENT_PROCEDURE",
            Some("PROCEDURE_NAME"),
            "73761001",
            None,
        ),
        (
            "Status post coronary artery bypass graft.",
            "coronary artery bypass graft",
            "TEST_TREATMENT_PROCEDURE",
            Some("PROCEDURE_NAME"),
            "232717009",
            None,
        ),
        (
            "Continue oxygen therapy.",
            "oxygen therapy",
            "TEST_TREATMENT_PROCEDURE",
            Some("TREATMENT_NAME"),
            "57485005",
            None,
        ),
        (
            "Started on physical therapy.",
            "physical therapy",
            "TEST_TREATMENT_PROCEDURE",
            Some("TREATMENT_NAME"),
            "91251008",
            None,
        ),
    ];

    for (text, mention, category, entity_type, code, base_trait) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = entity_of(text, &answer, &found, mention);
        assert_eq!(
            entity["Category"].as_str(),
            Some(category),
            "case {text:?}: wrong category, got {entity}"
        );
        assert_eq!(
            entity["Type"].as_str(),
            entity_type,
            "case {text:?}: wrong type, got {entity}"
        );
        let score = entity["Score"].as_f64().unwrap_or_default();
        assert!(
            score > 0.0 && score <= 1.0,
            "case {text:?}: the confidence must be in (0, 1], got {score}"
        );
        let concepts = entity["SNOMEDCTConcepts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            concepts.first().and_then(|concept| concept["Code"].as_str()),
            Some(code),
            "case {text:?}: expected the concept {code} first, got {entity}"
        );
        match base_trait {
            Some(name) => assert!(
                trait_names(entity).contains(&name.to_string()),
                "case {text:?}: expected the trait {name}, got {:?}",
                trait_names(entity)
            ),
            None => assert!(
                !trait_names(entity).contains(&"DIAGNOSIS".to_string()),
                "case {text:?}: this mention asserts nothing about the patient on its \
                 own, got {:?}",
                trait_names(entity)
            ),
        }
        assert_offsets_delimit_their_text(text, text, &answer);
    }
}

/// Every candidate an entity reports is a well-formed SNOMED CT concept id with its
/// description, the list is ordered by descending likelihood, and it is bounded.
#[tokio::test]
async fn concept_candidates_are_well_formed_ranked_and_bounded() {
    let router = router();
    let cases = [
        "Patient has diabetes, hypertension and asthma.",
        "Reports chest pain and shortness of breath.",
        "Assessment: congestive heart failure with chronic kidney disease.",
        "Plan: a chest X-ray and physical therapy.",
        "A biopsy of the skin was performed.",
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        assert!(
            !found.is_empty(),
            "case {text:?}: the text names clinical concepts, got {answer}"
        );
        for entity in found {
            let concepts = entity["SNOMEDCTConcepts"]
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
                    is_snomedct_concept_id(code),
                    "case {text:?}: {code:?} is not written as a SNOMED CT concept id"
                );
                assert!(
                    concept["Description"]
                        .as_str()
                        .is_some_and(|description| !description.is_empty()),
                    "case {text:?}: every candidate carries its description, got {concept}"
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

/// The response reports the number of CHARACTERS of the submitted text, the revision of
/// the ontology it linked against, and the version of the model it ran — whatever the
/// text contains.
///
/// A character of this service's accounting is a UTF-16 code unit — the unit the offsets
/// of every reported span are in — so a character outside the Basic Multilingual Plane
/// counts as two. The rows differ in length, in alphabet, in whether they carry such a
/// character and in whether anything was found at all, and they include both ends of the
/// accepted length, so a count taken from anything other than the submitted text (its
/// bytes, its code points, its tokens, a recorded number) fails here.
#[tokio::test]
async fn the_response_counts_the_characters_of_the_submitted_text() {
    let router = router();
    let cases: Vec<String> = vec![
        "a".to_string(),
        "Patient has diabetes.".to_string(),
        "Patiënt — naïve to treatment — reports fever.".to_string(),
        "\u{1f321} 39°C: fever and chills.".to_string(),
        "\u{1f3e5}\u{1f4c5} Patient has a high fever today.".to_string(),
        "Follow up in two weeks with a repeat A1c.".to_string(),
        format!("{} diabetes", "a".repeat(TEXT_LIMIT - " diabetes".len())),
    ];
    for text in cases {
        let answer = infer(&router, &text).await;
        let case = &text[..text.len().min(40)];
        let expected =
            i64::try_from(text.encode_utf16().count()).expect("a character count fits an i64");
        assert_eq!(
            answer["Characters"]["OriginalTextCharacters"].as_i64(),
            Some(expected),
            "case {case:?}: expected {expected} characters, got {answer}"
        );
        for member in ["Edition", "Language", "VersionDate"] {
            assert!(
                answer["SNOMEDCTDetails"][member]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "case {case:?}: the SNOMED CT revision reports its {member}, got {answer}"
            );
        }
        let version = answer["ModelVersion"].as_str().unwrap_or_default();
        let parts: Vec<&str> = version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts
                    .iter()
                    .all(|part| !part.is_empty()
                        && part.chars().all(|digit| digit.is_ascii_digit())),
            "case {case:?}: the model version must be written n.n.n, got {version:?}"
        );
        assert!(
            answer["PaginationToken"].is_null(),
            "case {case:?}: nothing was truncated, so no page token is reported, got {answer}"
        );
    }
}

/// The words around a mention license its contextual traits, and a cue never reaches
/// past the clause it is written in.
///
/// The rows cover every trait the modelled `SNOMEDCTTraitName` enum holds beside the
/// three a bare mention licenses: negation, a family reference, a hypothetical, a hedge,
/// the patient's history and the future.
#[tokio::test]
async fn context_cues_license_the_traits_they_scope() {
    let router = router();
    // (text, the mention, the trait the context licenses)
    let cases: Vec<(&str, &str, &str)> = vec![
        ("Patient denies chest pain.", "chest pain", "NEGATION"),
        ("No fever.", "fever", "NEGATION"),
        ("Negative for pneumonia.", "pneumonia", "NEGATION"),
        (
            "Family history of diabetes.",
            "diabetes",
            "PERTAINS_TO_FAMILY",
        ),
        ("Mother had a stroke.", "stroke", "PERTAINS_TO_FAMILY"),
        ("At risk of diabetes.", "diabetes", "HYPOTHETICAL"),
        ("Possible pneumonia.", "pneumonia", "LOW_CONFIDENCE"),
        ("Suspected influenza.", "influenza", "LOW_CONFIDENCE"),
        (
            "History of myocardial infarction.",
            "myocardial infarction",
            "PAST_HISTORY",
        ),
        ("Prior appendectomy.", "appendectomy", "PAST_HISTORY"),
        ("Will start dialysis.", "dialysis", "FUTURE"),
        ("Scheduled for a colonoscopy.", "colonoscopy", "FUTURE"),
    ];
    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = entity_of(text, &answer, &found, mention);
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
        let entity = entity_of(text, &answer, &found, mention);
        assert_eq!(
            trait_names(entity),
            vec!["DIAGNOSIS".to_string()],
            "case {text:?}: nothing in this clause hedges the mention, got {entity}"
        );
    }
}

/// One attribute row: the modelled attribute type, the stretch of text that carries it,
/// and the category that attribute is reported in.
type ExpectedAttribute = (&'static str, &'static str, &'static str);

/// One case of the attribute table: the text, the mention, and the attributes the
/// mention must carry.
type AttributeCase = (&'static str, &'static str, Vec<ExpectedAttribute>);

/// A word standing beside a mention is reported as an attribute of it: a modifier with
/// the attribute type its vocabulary carries, a body structure as the site of the
/// mention, and the number and unit after a test name as the value it measured.
///
/// The rows cover every member of the modelled `SNOMEDCTAttributeType` enum.
#[tokio::test]
async fn a_word_beside_a_mention_is_reported_as_its_attribute() {
    let router = router();
    let cases: Vec<AttributeCase> = vec![
        (
            "Severe left chest pain.",
            "chest pain",
            vec![
                ("QUALITY", "Severe", "MEDICAL_CONDITION"),
                ("DIRECTION", "left", "ANATOMY"),
            ],
        ),
        (
            "Chronic cough with wheezing.",
            "cough",
            vec![("ACUITY", "Chronic", "MEDICAL_CONDITION")],
        ),
        (
            "Left lower lung pneumonia.",
            "pneumonia",
            vec![
                ("DIRECTION", "Left", "ANATOMY"),
                ("DIRECTION", "lower", "ANATOMY"),
                ("SYSTEM_ORGAN_SITE", "lung", "ANATOMY"),
            ],
        ),
        (
            "A1c 7.2 percent today.",
            "A1c",
            vec![
                ("TEST_VALUE", "7.2", "TEST_TREATMENT_PROCEDURE"),
                ("TEST_UNIT", "percent", "TEST_TREATMENT_PROCEDURE"),
            ],
        ),
        (
            "Blood pressure 140/90 mmHg on arrival.",
            "Blood pressure",
            vec![
                ("TEST_VALUE", "140/90", "TEST_TREATMENT_PROCEDURE"),
                ("TEST_UNIT", "mmHg", "TEST_TREATMENT_PROCEDURE"),
            ],
        ),
        (
            "Heart rate 110 bpm.",
            "Heart rate",
            vec![
                ("TEST_VALUE", "110", "TEST_TREATMENT_PROCEDURE"),
                ("TEST_UNIT", "bpm", "TEST_TREATMENT_PROCEDURE"),
            ],
        ),
    ];

    for (text, mention, expected) in cases {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = entity_of(text, &answer, &found, mention);
        let attributes = entity["Attributes"].as_array().cloned().unwrap_or_default();
        for (attribute_type, written, category) in expected {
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
                attribute["Category"].as_str(),
                Some(category),
                "case {text:?}: wrong category for {attribute_type}, got {attribute}"
            );
            // Every member of the attribute-type enum is also a member of the
            // relationship-type enum, so an attribute relates to its entity as its own
            // type names.
            assert_eq!(
                attribute["RelationshipType"].as_str(),
                Some(attribute_type),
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

/// A body structure the text names as the site of a mention is reported as that
/// mention's attribute, linked to the SNOMED CT concept of the structure; one that
/// belongs to no mention is an entity of its own.
#[tokio::test]
async fn a_body_structure_is_the_site_of_the_mention_it_stands_beside() {
    let router = router();
    // (text, the mention the site belongs to, the site as written, its concept id)
    let attached: Vec<(&str, &str, &str, &str)> = vec![
        ("Left lung pneumonia.", "pneumonia", "lung", "39607008"),
        ("Rash on the skin of the arm.", "Rash", "skin", "39937001"),
        ("Biopsy of the liver.", "Biopsy", "liver", "10200004"),
    ];
    for (text, mention, site, code) in attached {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = entity_of(text, &answer, &found, mention);
        let attributes = entity["Attributes"].as_array().cloned().unwrap_or_default();
        let attribute = attributes
            .iter()
            .find(|attribute| {
                attribute["Type"].as_str() == Some("SYSTEM_ORGAN_SITE")
                    && attribute["Text"].as_str() == Some(site)
            })
            .unwrap_or_else(|| {
                panic!("case {text:?}: expected the site {site:?}, got {entity}")
            });
        assert_eq!(
            attribute["SNOMEDCTConcepts"][0]["Code"].as_str(),
            Some(code),
            "case {text:?}: the site is linked to its own concept, got {attribute}"
        );
    }

    // A structure no clinical mention stands beside is an entity in the ANATOMY
    // category, with no type: the modelled type enum names no anatomical type.
    for (text, mention) in [
        ("The abdomen is soft.", "abdomen"),
        ("Inspection of the throat.", "throat"),
    ] {
        let answer = infer(&router, text).await;
        let found = entities(&answer);
        let entity = entity_of(text, &answer, &found, mention);
        assert_eq!(
            entity["Category"].as_str(),
            Some("ANATOMY"),
            "case {text:?}: a lone body structure is an ANATOMY entity, got {entity}"
        );
        assert!(
            entity["Type"].is_null(),
            "case {text:?}: the type enum names no anatomical type, got {entity}"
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
            "case {text:?}: the text names a clinical concept, got {answer}"
        );
        assert_offsets_delimit_their_text(text, text, &answer);
    }
}

/// A text that names no clinical concept reports no entity.
#[tokio::test]
async fn a_text_with_no_clinical_concept_reports_no_entity() {
    let router = router();
    let cases = [
        "The weather is fine today.",
        "Patient is 44 years old and lives alone.",
        "a",
        &"a".repeat(TEXT_LIMIT),
    ];
    for text in cases {
        let answer = infer(&router, text).await;
        assert_eq!(
            entities(&answer),
            Vec::<Value>::new(),
            "case {:?}: nothing in this text names a clinical concept, got {answer}",
            &text[..text.len().min(40)]
        );
    }
}

/// Several mentions in one text are reported in the order they are written, and every
/// `Id` in the response — entities and attributes alike — is unique and increasing, as
/// the modelled member documents.
#[tokio::test]
async fn mentions_are_ordered_and_every_id_is_unique_and_increasing() {
    let router = router();
    let text = "Patient with chronic asthma reports severe chest pain. \
                History of type 2 diabetes mellitus treated with dialysis, \
                and an EKG was obtained.";
    let answer = infer(&router, text).await;
    let found = entities(&answer);
    assert!(
        found.len() >= 5,
        "the text names five clinical concepts, got {} in {answer}",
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
    let text = "Patient denies chest pain but reports chronic cough; A1c 7.2 percent.";
    let first = infer(&router, text).await;
    let _ = infer(&router, "Known hypertension on lisinopril.").await;
    let second = infer(&router, text).await;
    assert_eq!(
        first, second,
        "case {text:?}: inference holds no state, so the answer must not change"
    );
}

/// A text outside the length THIS operation accepts is refused with the modelled error
/// for its class, and the longest accepted text is still served.
///
/// The limit is the operation's own ([`TEXT_LIMIT`]), narrower than the maximum the
/// `Text` member's shared shape carries, so the rows walk both ends of it and one past
/// each: a bound taken from the modelled maximum accepts text this operation refuses.
#[tokio::test]
async fn a_text_outside_the_accepted_length_is_refused() {
    let router = router();
    // (case, the text, the status expected, the code expected, the whole message)
    let cases: Vec<(&str, String, u16, &str, String)> = vec![
        (
            "empty text, one under the length minimum",
            String::new(),
            400,
            "InvalidRequestException",
            "1 validation error detected: Value at 'text' failed to satisfy constraint: Member \
             must have length greater than or equal to 1"
                .to_string(),
        ),
        (
            "one character, the shortest accepted text",
            "a".to_string(),
            200,
            "",
            String::new(),
        ),
        (
            "the longest accepted text",
            format!("{} diabetes", "a".repeat(TEXT_LIMIT - " diabetes".len())),
            200,
            "",
            String::new(),
        ),
        (
            "one character past the limit",
            "a".repeat(TEXT_LIMIT + 1),
            400,
            "TextSizeLimitExceededException",
            over_the_limit_message(),
        ),
        (
            "an astral character at the limit, which counts as ONE code point however many \
             bytes or UTF-16 code units encode it",
            format!("{}\u{1f321}", "a".repeat(TEXT_LIMIT - 1)),
            200,
            "",
            String::new(),
        ),
        (
            "one astral character past the limit",
            format!("{}\u{1f321}", "a".repeat(TEXT_LIMIT)),
            400,
            "TextSizeLimitExceededException",
            over_the_limit_message(),
        ),
        (
            "the maximum the member's shared shape carries, far past this limit",
            "a".repeat(10_000),
            400,
            "TextSizeLimitExceededException",
            over_the_limit_message(),
        ),
        (
            "one past that shared maximum, refused at the request boundary",
            "a".repeat(10_001),
            400,
            "TextSizeLimitExceededException",
            over_the_limit_message(),
        ),
    ];
    for (name, text, expected_status, expected_code, expected_message) in cases {
        let (status, answer) = call(&router, "InferSNOMEDCT", &json!({"Text": text})).await;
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
            assert_eq!(
                answer["Message"].as_str(),
                Some(expected_message.as_str()),
                "case {name:?}: expected {expected_message:?}, got {answer}"
            );
        } else {
            assert!(
                answer["Entities"].is_array(),
                "case {name:?}: an accepted text is analysed, got {answer}"
            );
        }
    }
}

// The asynchronous SNOMED CT inference job family: `StartSNOMEDCTInferenceJob` records and
// runs a job, `DescribeSNOMEDCTInferenceJob` reports the stored record,
// `StopSNOMEDCTInferenceJob` asks a job that has not finished to stop, and
// `ListSNOMEDCTInferenceJobs` pages this family's jobs.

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

/// How the directory a run writes into names this analysis: each ontology-linking family is
/// named after the ontology the job links to, as the model names the operation that runs it
/// (`InferSNOMEDCT`).
const JOB_ANALYSIS_TYPE: &str = "SNOMEDCTInference";

/// What a request naming a job this family holds none for is refused with: fixed text, with
/// no variable part at all.
const JOB_NOT_FOUND: &str = "Could not find specified job.";

/// What a stop naming a job that had already finished is refused with.
const JOB_ALREADY_TERMINAL: &str = "Job is already in terminal state.";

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

    /// Start a SNOMED CT inference job with `body`, whatever the service answers.
    async fn start(&self, body: &Value) -> (u16, Value) {
        call(&self.router, "StartSNOMEDCTInferenceJob", body).await
    }

    /// Start a SNOMED CT inference job with `body` and return the `JobId` it minted.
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

    /// Start a job of ANOTHER family of this same service, whose `JobId` must resolve in
    /// none of this family's operations.
    async fn start_other_family(&self, body: &Value) -> (u16, Value) {
        call(&self.router, "StartPHIDetectionJob", body).await
    }

    /// Describe a job and return its `ComprehendMedicalAsyncJobProperties`.
    async fn describe_job(&self, case: &str, job_id: &str) -> Value {
        let (status, answer) = call(
            &self.router,
            "DescribeSNOMEDCTInferenceJob",
            &json!({"JobId": job_id}),
        )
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
        let started = Instant::now();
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

    /// The entities the SYNCHRONOUS ontology linking reports for `text`, which is the
    /// analysis a run writes for a document holding that text.
    async fn linked_entities(&self, case: &str, text: &str) -> Value {
        let (status, answer) =
            call(&self.router, "InferSNOMEDCT", &json!({"Text": text})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: InferSNOMEDCT must answer 200, got {status} {answer}"
        );
        answer["Entities"].clone()
    }
}

/// A start body carrying everything the model requires, plus `extra`.
///
/// The required members are the model's own: `InputDataConfig`, `OutputDataConfig`,
/// `DataAccessRoleArn` and `LanguageCode`
/// (`smithy_query(query="operation",operation="StartSNOMEDCTInferenceJob")`).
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
        "{prefix}{}-{JOB_ANALYSIS_TYPE}-{job_id}/",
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

/// The `Text` of every entity an `Entities` array reports.
fn placed_texts(entities: &Value) -> BTreeSet<String> {
    entities
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entity| entity["Text"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// One document a row stages, and the concept its analysis must place.
struct JobDocument {
    key: &'static str,
    text: &'static str,
    /// The `Text` of one entity the analysis of this document reports, or `None` for a
    /// document naming no clinical concept at all.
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
/// written for a document is the SAME ontology linking the synchronous `InferSNOMEDCT`
/// answers with, so the output of a job is the SNOMED CT entities of that document's own
/// text — and the stored record a describe reports is exactly what the start call was
/// given.
///
/// The rows span what the rule generalises over: how many documents an input holds and how
/// they are keyed, how deep the input folder is, whether input and output share a bucket,
/// whether an output prefix was given at all, and what the documents say (including a
/// document naming no clinical concept).
#[tokio::test]
async fn a_completed_snomedct_job_wrote_the_analysis_of_every_input_document() {
    let rows = vec![
        JobRunCase {
            case: "one document under an input prefix",
            input_bucket: "snomedct-run-one",
            input_prefix: "input/",
            output_bucket: "snomedct-run-one",
            output_key: Some("output/"),
            documents: vec![JobDocument {
                key: "input/doc.txt",
                text: "The patient has known hypertension and reports fatigue.",
                mention: Some("hypertension"),
            }],
        },
        JobRunCase {
            case: "several documents one of them under a nested key",
            input_bucket: "snomedct-run-many",
            input_prefix: "corpus/",
            output_bucket: "snomedct-run-many",
            output_key: Some("results/snomedct/"),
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
                    text: "The visit notes were filed.",
                    mention: None,
                },
            ],
        },
        JobRunCase {
            case: "input and output in different buckets",
            input_bucket: "snomedct-run-in",
            input_prefix: "docs/",
            output_bucket: "snomedct-run-out",
            output_key: Some("analysed/"),
            documents: vec![JobDocument {
                key: "docs/note.txt",
                text: "Reports chest pain on exertion.",
                mention: Some("chest pain"),
            }],
        },
        JobRunCase {
            case: "no output prefix at all",
            input_bucket: "snomedct-run-root",
            input_prefix: "in/",
            output_bucket: "snomedct-run-root",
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
                &job_body(input.clone(), output.clone(), vec![("JobName", json!(name))]),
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
            ("OutputDataConfig", output),
            ("LanguageCode", json!("en")),
            ("DataAccessRoleArn", json!(JOB_ROLE_ARN)),
        ] {
            assert_eq!(
                properties[member], expected,
                "case {case:?}: expected {member} {expected}, got {properties}"
            );
        }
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
            let placed = placed_texts(&analysed["Entities"]);
            match document.mention {
                Some(mention) => assert!(
                    placed.contains(mention),
                    "case {case:?}: the analysis of {} must place {mention:?}, got {placed:?}",
                    document.key,
                ),
                None => assert!(
                    placed.is_empty(),
                    "case {case:?}: a document naming no clinical concept places none, got \
                     {placed:?}"
                ),
            }
            assert!(
                analysed["SNOMEDCTDetails"]["VersionDate"]
                    .as_str()
                    .is_some_and(|date| !date.is_empty()),
                "case {case:?}: the output for {} names the ontology revision it linked \
                 against, got {analysed}",
                document.key,
            );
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
        assert_eq!(
            manifest["AnalysisType"].as_str(),
            Some(JOB_ANALYSIS_TYPE),
            "case {case:?}: the manifest must name the analysis that ran, got {manifest}"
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
/// of an existing document (nothing is under it), a sibling prefix holding nothing, a prefix
/// that is a stem of a key rather than a folder, and a bucket this account does not hold.
#[tokio::test]
async fn the_submitted_input_folder_is_resolved_before_a_snomedct_job_is_started() {
    let rows = vec![
        JobInputCase {
            case: "the folder holding the document",
            bucket: "snomedct-input-held",
            s3_key: Some("visits/2024/"),
            accepted: true,
        },
        JobInputCase {
            case: "the folder written without its trailing delimiter",
            bucket: "snomedct-input-held",
            s3_key: Some("visits/2024"),
            accepted: true,
        },
        JobInputCase {
            case: "a parent folder of the document",
            bucket: "snomedct-input-held",
            s3_key: Some("visits/"),
            accepted: true,
        },
        JobInputCase {
            case: "no path at all, which is the whole bucket",
            bucket: "snomedct-input-held",
            s3_key: None,
            accepted: true,
        },
        JobInputCase {
            case: "the key of the existing document, which holds nothing under it",
            bucket: "snomedct-input-held",
            s3_key: Some("visits/2024/visit.txt"),
            accepted: false,
        },
        JobInputCase {
            case: "a sibling folder holding no document",
            bucket: "snomedct-input-held",
            s3_key: Some("pending/"),
            accepted: false,
        },
        JobInputCase {
            case: "a stem of the document's key rather than a folder",
            bucket: "snomedct-input-held",
            s3_key: Some("visits/2024/vis"),
            accepted: false,
        },
        JobInputCase {
            case: "a bucket this account does not hold",
            bucket: "snomedct-input-absent",
            s3_key: Some("visits/"),
            accepted: false,
        },
    ];

    let emulator = JobEmulator::new();
    emulator.create_bucket("the staged input", "snomedct-input-held").await;
    emulator.create_bucket("the output", "snomedct-input-out").await;
    emulator
        .put_object(
            "the staged input",
            "snomedct-input-held",
            "visits/2024/visit.txt",
            b"Known hypertension, treated.",
        )
        .await;

    for row in &rows {
        let case = row.case;
        let mut input = json!({"S3Bucket": row.bucket});
        if let Some(s3_key) = row.s3_key {
            input["S3Key"] = json!(s3_key);
        }
        let (status, answer) = emulator
            .start(&job_body(
                input,
                json!({"S3Bucket": "snomedct-input-out", "S3Key": "out/"}),
                vec![("JobName", json!(job_name(case)))],
            ))
            .await;

        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a location holding a document starts a job, got {status} \
                 {answer}"
            );
            let job_id = answer["JobId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {answer}"))
                .to_string();
            let properties = emulator.poll_until_terminal(case, &job_id).await;
            assert_eq!(
                properties["JobStatus"].as_str(),
                Some("COMPLETED"),
                "case {case:?}: the job reads the documents under the folder, got {properties}"
            );
            continue;
        }

        assert_eq!(
            status, 404,
            "case {case:?}: a location holding no document is refused, got {status} {answer}"
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected the modelled not-found error, got {answer}"
        );
        assert_eq!(
            answer["Message"].as_str(),
            Some("The input S3 folder specified does not exist"),
            "case {case:?}: expected the service's fixed sentence, got {answer}"
        );
        assert!(
            answer["JobId"].is_null(),
            "case {case:?}: a refused submission mints no JobId, got {answer}"
        );
    }

    // Nothing a refused submission named was recorded: the listing holds exactly the jobs
    // the accepted rows created.
    let accepted = rows.iter().filter(|row| row.accepted).count();
    let (status, listing) = call(
        &emulator.router,
        "ListSNOMEDCTInferenceJobs",
        &json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the listing must be answered, got {status} {listing}"
    );
    assert_eq!(
        listing["ComprehendMedicalAsyncJobPropertiesList"]
            .as_array()
            .map(Vec::len),
        Some(accepted),
        "expected only the {accepted} accepted submissions to be recorded, got {listing}"
    );
}

/// One row of the idempotency table: what a later call changes about the first submission's
/// body, and whether that makes it the same submission.
struct TokenCase {
    case: &'static str,
    /// The members the row sets on the first submission's body; a `null` value removes the
    /// member instead.
    changes: Vec<(&'static str, Value)>,
    same_submission: bool,
}

/// RULE: `ClientRequestToken` is the model's `@idempotencyToken`, so it identifies ONE
/// submission: the same token with the same parameters names the job that submission already
/// created, while the same token carrying DIFFERENT parameters is a submission of its own,
/// which starts its own job and leaves the first untouched.
///
/// The rows span which parameter a reused token changes, and a submission carrying no token
/// at all.
#[tokio::test]
async fn repeating_one_snomedct_submission_names_the_job_it_created() {
    let emulator = JobEmulator::new();
    emulator.create_bucket("the staged input", "snomedct-token").await;
    emulator
        .put_object(
            "the staged input",
            "snomedct-token",
            "input/note.txt",
            b"Reports chest pain and nausea.",
        )
        .await;
    emulator
        .put_object(
            "the staged input",
            "snomedct-token",
            "other/note.txt",
            b"Reports a headache.",
        )
        .await;

    let token = "snomedct-token-0001";
    let first = job_body(
        json!({"S3Bucket": "snomedct-token", "S3Key": "input/"}),
        json!({"S3Bucket": "snomedct-token", "S3Key": "out/"}),
        vec![
            ("ClientRequestToken", json!(token)),
            ("JobName", json!("first submission")),
        ],
    );
    let first_id = emulator.start_job("the first submission", &first).await;

    // What the next call changes about the first submission, and whether it is still the
    // SAME submission.
    let rows: Vec<TokenCase> = vec![
        TokenCase {
            case: "the same token and the same parameters",
            changes: Vec::new(),
            same_submission: true,
        },
        TokenCase {
            case: "that repeat once more",
            changes: Vec::new(),
            same_submission: true,
        },
        TokenCase {
            case: "the same token with another JobName",
            changes: vec![("JobName", json!("second submission"))],
            same_submission: false,
        },
        TokenCase {
            case: "the same token with another input folder",
            changes: vec![(
                "InputDataConfig",
                json!({"S3Bucket": "snomedct-token", "S3Key": "other/"}),
            )],
            same_submission: false,
        },
        TokenCase {
            case: "the same token with another output prefix",
            changes: vec![(
                "OutputDataConfig",
                json!({"S3Bucket": "snomedct-token", "S3Key": "elsewhere/"}),
            )],
            same_submission: false,
        },
        TokenCase {
            case: "no token at all",
            changes: vec![("ClientRequestToken", Value::Null)],
            same_submission: false,
        },
    ];

    for row in rows {
        let case = row.case;
        let mut body = first.clone();
        for (member, value) in row.changes {
            if value.is_null() {
                body.as_object_mut()
                    .expect("the start body is an object")
                    .remove(member);
            } else {
                body[member] = value;
            }
        }
        let job_id = emulator.start_job(case, &body).await;
        if row.same_submission {
            assert_eq!(
                job_id, first_id,
                "case {case:?}: a repeat of one submission names the job it created, expected \
                 {first_id}, got {job_id}"
            );
        } else {
            assert_ne!(
                job_id, first_id,
                "case {case:?}: a submission of its own gets its own job, got {job_id}"
            );
        }
    }

    // The first job is exactly as it was: no later submission that reused its token changed
    // the parameters it reports.
    let properties = emulator
        .poll_until_terminal("the first submission", &first_id)
        .await;
    assert_eq!(
        properties["JobName"].as_str(),
        Some("first submission"),
        "the first job keeps the parameters its own submission carried, got {properties}"
    );
    assert_eq!(
        properties["InputDataConfig"]["S3Key"].as_str(),
        Some("input/"),
        "the first job keeps its own input folder, got {properties}"
    );
}

/// RULE: a stop turns only on whether the job has finished — "stops an InferSNOMEDCT
/// inference job in progress" — so a job still running takes the stop and the clock then
/// owes it `STOPPED`, while a job that already reached a terminal status has nothing left to
/// stop and is refused with the modelled client error. A `JobId` this family holds no job
/// for, including one another family minted, is refused as a not-found resource with one
/// fixed sentence that echoes nothing of the request.
#[tokio::test]
async fn stopping_a_snomedct_job_depends_only_on_whether_it_has_finished() {
    let emulator = JobEmulator::new();
    let case = "a stoppable job";
    emulator.create_bucket(case, "snomedct-stop").await;
    emulator
        .put_object(
            case,
            "snomedct-stop",
            "input/doc.txt",
            b"Reports chest pain and was given oxygen therapy.",
        )
        .await;
    let body = job_body(
        json!({"S3Bucket": "snomedct-stop", "S3Key": "input/"}),
        json!({"S3Bucket": "snomedct-stop", "S3Key": "output/"}),
        vec![("JobName", json!("to stop"))],
    );

    // A stop asked for while the job has not finished is accepted, and the job then ends
    // STOPPED; a stop that arrives after it finished is refused instead. Which of the two a
    // given attempt meets is up to the clock, so BOTH are asserted on their own terms
    // rather than on how fast this machine ran.
    let job_id = emulator.start_job(case, &body).await;
    let (status, answer) = call(
        &emulator.router,
        "StopSNOMEDCTInferenceJob",
        &json!({"JobId": job_id.clone()}),
    )
    .await;
    if status == 200 {
        assert_eq!(
            answer["JobId"].as_str(),
            Some(job_id.as_str()),
            "case {case:?}: an accepted stop answers with the job it stopped, got {answer}"
        );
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
        let properties = emulator.describe_job(case, &job_id).await;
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
        "StopSNOMEDCTInferenceJob",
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
    let after = emulator.describe_job(case, &finished).await;
    assert_eq!(
        after, properties,
        "case {case:?}: a refused stop changes nothing about the job, got {after}"
    );

    // An id this family holds no job for, including one another family minted. The forms
    // span what the member's modelled constraints admit (`JobId`, length 1..32, pattern
    // `^([\p{L}\p{Z}\p{N}_.:/=+\-%@]*)$`).
    let (status, answer) = emulator
        .start_other_family(&job_body(
            json!({"S3Bucket": "snomedct-stop", "S3Key": "input/"}),
            json!({"S3Bucket": "snomedct-stop", "S3Key": "output/"}),
            vec![("JobName", json!("another family"))],
        ))
        .await;
    assert_eq!(
        status, 200,
        "setup: the other family's job must start, got {status} {answer}"
    );
    let other_family = answer["JobId"].as_str().unwrap_or_default().to_string();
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
    for operation in ["DescribeSNOMEDCTInferenceJob", "StopSNOMEDCTInferenceJob"] {
        for (case, job_id) in &absent {
            let (status, answer) =
                call(&emulator.router, operation, &json!({"JobId": job_id})).await;
            assert_eq!(
                status, 400,
                "case {operation:?} / {case:?}: expected 400, got {status} {answer}"
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("ResourceNotFoundException"),
                "case {operation:?} / {case:?}: expected the modelled not-found error, got \
                 {answer}"
            );
            assert_eq!(
                answer["Message"].as_str(),
                Some(JOB_NOT_FOUND),
                "case {operation:?} / {case:?}: expected {JOB_NOT_FOUND:?}, got {answer}"
            );
            assert!(
                !answer["Message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(job_id.as_str()),
                "case {operation:?} / {case:?}: the refusal echoes no part of the request, got \
                 {answer}"
            );
        }
    }
}

/// RULE: the listing reports the jobs THIS family's submissions created — never another
/// family's — narrowed by every member the caller set on the filter, truncated at
/// `MaxResults` and resumed by the opaque `NextToken` the previous page returned.
#[tokio::test]
async fn the_snomedct_listing_reports_only_this_familys_jobs() {
    let emulator = JobEmulator::new();
    let case = "the staged input";
    emulator.create_bucket(case, "snomedct-list").await;
    emulator
        .put_object(
            case,
            "snomedct-list",
            "input/doc.txt",
            b"Known hypertension, treated.",
        )
        .await;
    let input = json!({"S3Bucket": "snomedct-list", "S3Key": "input/"});
    let output = json!({"S3Bucket": "snomedct-list", "S3Key": "output/"});

    let mut created = Vec::new();
    for name in ["first listed job", "second listed job"] {
        created.push(
            emulator
                .start_job(
                    name,
                    &job_body(input.clone(), output.clone(), vec![("JobName", json!(name))]),
                )
                .await,
        );
    }
    // A job of ANOTHER family of this same service, which this listing never reports.
    let (status, answer) = emulator
        .start_other_family(&job_body(
            input.clone(),
            output.clone(),
            vec![("JobName", json!("another family"))],
        ))
        .await;
    assert_eq!(
        status, 200,
        "setup: the other family's job must start, got {status} {answer}"
    );
    let other_family = answer["JobId"].as_str().unwrap_or_default().to_string();

    // (case, the request, the ids the page must report)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        ("no filter at all", json!({}), created.clone()),
        (
            "a filter naming one of them",
            json!({"Filter": {"JobName": "second listed job"}}),
            vec![created[1].clone()],
        ),
        (
            "a filter naming a job of another family",
            json!({"Filter": {"JobName": "another family"}}),
            Vec::new(),
        ),
        (
            "a filter naming a status no job of this family is in",
            json!({"Filter": {"JobStatus": "STOP_REQUESTED"}}),
            Vec::new(),
        ),
    ];
    for (case, request, expected) in rows {
        let (status, answer) =
            call(&emulator.router, "ListSNOMEDCTInferenceJobs", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the listing must be answered, got {status} {answer}"
        );
        let reported: Vec<String> = answer["ComprehendMedicalAsyncJobPropertiesList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|job| job["JobId"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?} in {answer}"
        );
        assert!(
            !reported.contains(&other_family),
            "case {case:?}: another family's job is never listed here, got {answer}"
        );
    }

    // One job per page, resumed by the token the previous page returned.
    let case = "one job per page";
    let (status, first) = call(
        &emulator.router,
        "ListSNOMEDCTInferenceJobs",
        &json!({"MaxResults": 1}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first page must be answered, got {status} {first}"
    );
    assert_eq!(
        first["ComprehendMedicalAsyncJobPropertiesList"][0]["JobId"].as_str(),
        Some(created[0].as_str()),
        "case {case:?}: the first page holds the oldest job, got {first}"
    );
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a truncated page carries a NextToken, got {first}")
        })
        .to_string();
    let (status, second) = call(
        &emulator.router,
        "ListSNOMEDCTInferenceJobs",
        &json!({"MaxResults": 1, "NextToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the second page must be answered, got {status} {second}"
    );
    assert_eq!(
        second["ComprehendMedicalAsyncJobPropertiesList"][0]["JobId"].as_str(),
        Some(created[1].as_str()),
        "case {case:?}: the second page resumes after the first, got {second}"
    );
    assert!(
        second["NextToken"].is_null(),
        "case {case:?}: the last page carries no NextToken, got {second}"
    );
}
