// SPDX-License-Identifier: CC0-1.0

//! What the annotation layer reads a TAG, a TYPE and a grouping confidence from.
//!
//! Four rules, each asserted over a TABLE of documents rather than over one recorded
//! request, and the part-of-speech one through the batch operation as well as the
//! single-document one, since batching changes how many documents a request carries and
//! never how one is analysed:
//!
//! 1. The predicate of a clause carrying no verb is the word standing where the
//!    subject's noun phrase ENDS. A pronoun, a name and a plural noun close that phrase,
//!    so the word behind one of them is the clause's predicate whatever inflection it
//!    carries; where the phrase can still run on, the predicate is the word carrying a
//!    predicate's own inflection; and a clause with nothing in a subject's position at
//!    all is a command, whose predicate is the word opening it. No position falls back
//!    to the common-noun reading while its clause is left with no predicate.
//! 2. A word English's own COMMON-NOUN class holds is read as that noun wherever the
//!    document capitalises it, while a name is read as a name — and the confidence says
//!    which of the two the reading rests on, since a capitalised common noun really can
//!    be a word of a name.
//! 3. `ORGANIZATION` is the `EntityType` of a name standing where English puts a BODY:
//!    the complement of an affiliation phrase, and the complement of a verb whose own
//!    complement is a body (what one joins, founds or acquires). `OTHER` stays the
//!    catch-all for a name no member applies to.
//! 4. A mention's `GroupScore` is the confidence of a grouping claim, so it follows the
//!    mention and the links behind it — a group SEVERAL mentions share rests on the
//!    coreference links that put them there and is reported below a certainty, while a
//!    group of ONE claims only that its single mention relates to the entity that mention
//!    names, which rests on no link at all.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;
// A token's reading is read, and asserted, the ONE way the suite next door reads it:
// `token_tags_entity_types_and_key_phrase_spans.rs` asserts the same rules over its own
// tables, and two readers of `SyntaxTokens` could drift apart.
use crate::token_tags_entity_types_and_key_phrase_spans::{assert_tags, tags_of};

/// `(case, document, the (token, tag) pairs the reading must contain)`.
type TagRow = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Rule 1. The rows differ along what closes the subject's noun phrase (a pronoun, a
/// plural noun, a name, a singular noun a compound runs on from), along the inflection
/// the predicate carries (none at all, `-s`, `-ed`, `-ing`), and along the clause that
/// has no subject position filled at all (a command, written bare and written politely).
/// The last rows are what must be left alone: a run the document does not punctuate as a
/// sentence, and a clause that already carries a verb.
///
/// The tags are the Universal Dependencies v2 classes the modelled `PartOfSpeechTagType`
/// values name (<https://universaldependencies.org/u/pos/>).
const PREDICATE_ROWS: &[TagRow] = &[
    (
        // The subject is a pronoun, which takes no modifier: the word behind it stands
        // in the predicate, and the plural noun behind THAT is the object.
        "a pronoun subject and an uninflected predicate",
        "They answer questions promptly.",
        &[
            ("They", "PRON"),
            ("answer", "VERB"),
            ("questions", "NOUN"),
        ],
    ),
    (
        "a plural subject and an uninflected predicate",
        "Analysts track the market closely.",
        &[("Analysts", "NOUN"), ("track", "VERB"), ("market", "NOUN")],
    ),
    (
        "a plural subject and a plural noun behind the predicate",
        "Teachers grade papers weekly.",
        &[("Teachers", "NOUN"), ("grade", "VERB"), ("papers", "NOUN")],
    ),
    (
        "a name subject and an uninflected predicate",
        "Comprehend detects entities in text.",
        &[
            ("Comprehend", "PROPN"),
            ("detects", "VERB"),
            ("entities", "NOUN"),
        ],
    ),
    (
        // A singular noun can still head a compound, so the phrase runs on and the
        // predicate is the word carrying a predicate's inflection.
        "a singular subject a compound runs on from",
        "Customer feedback matters.",
        &[
            ("Customer", "NOUN"),
            ("feedback", "NOUN"),
            ("matters", "VERB"),
        ],
    ),
    (
        "a singular subject and the third-person inflection",
        "The system monitors the queue.",
        &[("system", "NOUN"), ("monitors", "VERB"), ("queue", "NOUN")],
    ),
    (
        "a past inflection",
        "Prices climbed sharply last month.",
        &[("Prices", "NOUN"), ("climbed", "VERB"), ("sharply", "ADV")],
    ),
    (
        "a progressive inflection",
        "Customers complaining loudly.",
        &[("Customers", "NOUN"), ("complaining", "VERB")],
    ),
    (
        // Nothing stands in a subject's position in front of the material, which is
        // what an English imperative is.
        "a command",
        "Contact John Smith at the Seattle office.",
        &[("Contact", "VERB"), ("John", "PROPN"), ("office", "NOUN")],
    ),
    (
        "a command written politely",
        "Please process the refund today.",
        &[("Please", "INTJ"), ("process", "VERB"), ("refund", "NOUN")],
    ),
    (
        // A label the document does not punctuate as a sentence predicates nothing.
        "a heading the document does not punctuate",
        "Patient records",
        &[("Patient", "NOUN"), ("records", "NOUN")],
    ),
    (
        // The document punctuates it, but the material behind the noun is a
        // prepositional modifier of that noun rather than an object of it, so the run
        // is a nominal label and predicates nothing either.
        "a punctuated nominal label a preposition continues",
        "Prices in Paris.",
        &[("Prices", "NOUN"), ("in", "ADP"), ("Paris", "PROPN")],
    ),
    (
        // The same shape with no determiner and no preposition: two nominals the
        // document merely punctuates are a label, not a command.
        "a punctuated nominal label of two words",
        "Invoice summary.",
        &[("Invoice", "NOUN"), ("summary", "NOUN")],
    ),
    (
        // The clause carries a verb group, so no further word is read as a predicate
        // the analysis missed.
        "a clause that already carries a verb",
        "The flight was delayed and the staff were rude.",
        &[("was", "AUX"), ("delayed", "VERB"), ("rude", "ADJ")],
    ),
    (
        // A demonstrative standing where a noun phrase stands, with the clause's
        // predicate behind it, is a pronoun and leaves that predicate a verb.
        "a demonstrative standing as a subject",
        "This includes the delivery fee.",
        &[("This", "PRON"), ("includes", "VERB"), ("fee", "NOUN")],
    ),
    (
        // The same word determining a noun phrase of its own is a determiner, and the
        // word behind it is the noun that phrase is headed by.
        "the same demonstrative determining a phrase",
        "The team is reviewing that report.",
        &[("that", "DET"), ("report", "NOUN"), ("reviewing", "VERB")],
    ),
];

/// Rule 2. The rows differ along the case the document writes the word in and along what
/// else speaks for the word: a common noun capitalised inside a sentence, the same word
/// in lower case, a name no lexicon carries standing as a bare subject, a name a lexicon
/// carries, and a capitalised common noun opening a sentence.
const CASE_ROWS: &[TagRow] = &[
    (
        "common nouns capitalised inside a sentence",
        "The summary lists Revenue and Margin.",
        &[("Revenue", "NOUN"), ("Margin", "NOUN")],
    ),
    (
        "the same words in lower case",
        "The summary lists revenue and margin.",
        &[("revenue", "NOUN"), ("margin", "NOUN")],
    ),
    (
        "a name no lexicon carries, standing as a bare subject",
        "Globex announced results.",
        &[("Globex", "PROPN"), ("announced", "VERB")],
    ),
    (
        "a name a lexicon carries, inside a sentence",
        "The invoice from Globex arrived in Paris.",
        &[("Paris", "PROPN")],
    ),
    (
        // A bare PLURAL common noun is what English does put in subject position with
        // no determiner, so the capital on it says nothing.
        "a capitalised common noun opening a sentence",
        "Insights matter.",
        &[("Insights", "NOUN"), ("matter", "VERB")],
    ),
];

#[tokio::test]
async fn a_clause_with_no_verb_reads_its_predicate_from_the_word_standing_in_it() {
    let comprehend = Comprehend::new();

    for (case, text, expected) in PREDICATE_ROWS {
        let output = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_tags(case, &tags_of(case, &output), expected);
    }

    // Every clause of the table whose reading names a predicate comes back WITH one: no
    // word of it is left reading as a noun while its clause has none. The label rows are
    // the rows that predicate nothing, and they name no predicate either.
    for (case, text, expected) in PREDICATE_ROWS {
        if !expected
            .iter()
            .any(|(_, tag)| *tag == "VERB" || *tag == "AUX")
        {
            continue;
        }
        let output = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        let read = tags_of(case, &output);
        assert!(
            read.iter()
                .any(|(_, tag)| tag == "VERB" || tag == "AUX"),
            "case {case:?}: this clause has a predicate, got {read:?}"
        );
    }

    // And the label rows predicate NOTHING: a run the document does not punctuate as a
    // sentence, and a nominal phrase whose material is no object of its head, are read
    // as the nominals they are rather than given an invented verb.
    for (case, text) in [
        ("a heading the document does not punctuate", "Patient records"),
        ("a punctuated nominal label a preposition continues", "Prices in Paris."),
        ("a punctuated nominal label of two words", "Invoice summary."),
    ] {
        let output = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        let read = tags_of(case, &output);
        assert!(
            !read.iter().any(|(_, tag)| tag == "VERB" || tag == "AUX"),
            "case {case:?}: a label predicates nothing, so no word of it is read as a \
             verb, got {read:?}"
        );
    }
}

#[tokio::test]
async fn a_capitalised_common_noun_is_the_noun_it_is_and_a_name_is_a_name() {
    let comprehend = Comprehend::new();

    for (case, text, expected) in CASE_ROWS {
        let output = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_tags(case, &tags_of(case, &output), expected);
    }

    // The confidence says which reading the tag rests on: a common noun the document
    // capitalises inside a sentence really can be a word of a name, so it is reported
    // visibly below the same word in lower case, which nothing competes for. Both stay
    // strictly inside (0, 1).
    let scored = |output: &Value, word: &str| -> f64 {
        output["SyntaxTokens"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .find(|token| token["Text"].as_str() == Some(word))
            .map(|token| token["PartOfSpeech"]["Score"].as_f64().unwrap_or(f64::NAN))
            .unwrap_or_else(|| panic!("expected a token {word:?} in {output}"))
    };
    let capitalised = comprehend
        .ok(
            "DetectSyntax",
            &json!({ "Text": "The summary lists Revenue and Margin.", "LanguageCode": "en" }),
        )
        .await;
    let lowercase = comprehend
        .ok(
            "DetectSyntax",
            &json!({ "Text": "The summary lists revenue and margin.", "LanguageCode": "en" }),
        )
        .await;
    for word in ["Revenue", "Margin"] {
        let read = scored(&capitalised, word);
        let plain = scored(&lowercase, &word.to_lowercase());
        assert!(
            read > 0.0 && read < plain && plain < 1.0,
            "case \"a capitalised common noun\": expected the capitalised reading of \
             {word:?} below the lower-case one and both inside (0, 1), got {read} \
             against {plain}"
        );
    }
}

#[tokio::test]
async fn a_batched_document_is_tagged_exactly_as_the_single_document_operation_tags_it() {
    let comprehend = Comprehend::new();

    let rows: Vec<&TagRow> = PREDICATE_ROWS.iter().chain(CASE_ROWS).collect();
    let texts: Vec<&str> = rows.iter().map(|(_, text, _)| *text).collect();
    let batched = comprehend
        .ok(
            "BatchDetectSyntax",
            &json!({ "TextList": texts, "LanguageCode": "en" }),
        )
        .await;
    let results = batched["ResultList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        results.len(),
        texts.len(),
        "case \"every row in one batch\": expected one result per document, got {batched}"
    );

    for ((case, text, expected), result) in rows.iter().zip(&results) {
        let read = tags_of(case, result);
        assert_tags(&format!("{case} / batched"), &read, expected);

        let single = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_eq!(
            read,
            tags_of(case, &single),
            "case {case:?}: a batched document must be tagged as the single-document \
             operation tags it, got {read:?}"
        );
    }

    // One POSITION of a batch carries the tag of each document's own word rather than
    // one tag repeated down the batch.
    let second: Vec<(&str, String, String)> = rows
        .iter()
        .zip(&results)
        .filter_map(|((case, _, _), result)| {
            tags_of(case, result)
                .get(1)
                .cloned()
                .map(|(word, tag)| (*case, word, tag))
        })
        .collect();
    let distinct: std::collections::BTreeSet<&str> =
        second.iter().map(|(_, _, tag)| tag.as_str()).collect();
    assert!(
        distinct.len() >= 3,
        "the tag at position 1 follows each document's own word, so one batch of \
         different second words reads several classes there, got {second:?}"
    );
}

/// `(case, document, the (entity text, EntityType) pairs the answer must contain)`.
type EntityRow = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Rule 3. The rows differ along what puts the name where a BODY stands: the verb of
/// joining, of founding and of acquiring, each in the inflections running text uses, and
/// the affiliation phrase a word of work opens. The last rows are what must stay the
/// catch-all: a name standing where a PLACE stands, a name no cue places, and the human
/// complement of a verb whose complement IS a person.
const ENTITY_ROWS: &[EntityRow] = &[
    (
        "the body one joins",
        "Grace Hopper joined Zorblax in Boston.",
        &[
            ("Grace Hopper", "PERSON"),
            ("Zorblax", "ORGANIZATION"),
            ("Boston", "LOCATION"),
        ],
    ),
    (
        "the body one rejoins",
        "Maria rejoined Umbrella last week.",
        &[("Maria", "PERSON"), ("Umbrella", "ORGANIZATION")],
    ),
    (
        "the body one acquires",
        "The holding company acquired Initech.",
        &[("Initech", "ORGANIZATION")],
    ),
    (
        "the body one founded",
        "She founded Zorblax Widgets.",
        &[("Zorblax Widgets", "ORGANIZATION")],
    ),
    (
        "the body a verb of working names",
        "He works at Initech in Seattle.",
        &[("Initech", "ORGANIZATION"), ("Seattle", "LOCATION")],
    ),
    (
        // `in` marks WHERE, not the body, so nothing here says the name is a company.
        "a name standing where a place stands",
        "The parcel arrived in Zorblax yesterday.",
        &[("Zorblax", "OTHER"), ("yesterday", "DATE")],
    ),
    (
        "a name no cue places",
        "We met Zorblax yesterday.",
        &[("Zorblax", "OTHER")],
    ),
    (
        // One hires a PERSON, so that position is no evidence of a body.
        "the human complement of a verb of hiring",
        "The committee hired Jane Doe.",
        &[("Jane Doe", "PERSON")],
    ),
];

#[tokio::test]
async fn organization_is_the_reading_of_a_body_and_other_the_catch_all() {
    let comprehend = Comprehend::new();

    for (case, text, expected) in ENTITY_ROWS {
        let output = comprehend
            .ok(
                "DetectEntities",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        let read: Vec<(String, String)> = output["Entities"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected an Entities array, got {output}"))
            .iter()
            .map(|entity| {
                (
                    entity["Text"].as_str().unwrap_or_default().to_string(),
                    entity["Type"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();

        for (mention, entity_type) in *expected {
            let typed: Vec<&str> = read
                .iter()
                .filter(|(text, _)| text == mention)
                .map(|(_, reading)| reading.as_str())
                .collect();
            assert!(
                !typed.is_empty(),
                "case {case:?}: expected an entity {mention:?} among {read:?}"
            );
            for reading in typed {
                assert_eq!(
                    reading, *entity_type,
                    "case {case:?}: expected {mention:?} to be typed {entity_type:?}, got \
                     {reading:?} in {read:?}"
                );
            }
        }
    }
}

/// Rule 4. The rows differ along how many mentions a group holds and along what links
/// them: a group of one, the same name written twice, and a pronoun referring back to a
/// name one sentence on.
const GROUP_ROWS: &[(&str, &str, &str, usize)] = &[
    ("a group of one", "Initech refunded the fee.", "Initech", 1),
    (
        "the same name written twice",
        "Initech refunded the fee. Initech apologised.",
        "Initech",
        2,
    ),
    (
        "a pronoun referring back one sentence on",
        "Maria wrote the note. She signed the parcel.",
        "Maria",
        2,
    ),
];

#[tokio::test]
async fn a_mention_group_confidence_follows_the_claim_it_makes() {
    let comprehend = Comprehend::new();
    let mut reported: Vec<(&str, f64)> = Vec::new();

    for (case, text, wanted, size) in GROUP_ROWS {
        let output = comprehend
            .ok(
                "DetectTargetedSentiment",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        let entities = output["Entities"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected Entities, got {output}"));

        let group = entities
            .iter()
            .map(|entity| entity["Mentions"].as_array().cloned().unwrap_or_default())
            .find(|mentions| {
                mentions
                    .first()
                    .and_then(|mention| mention["Text"].as_str())
                    == Some(*wanted)
            })
            .unwrap_or_else(|| panic!("case {case:?}: no group opened by {wanted:?} in {output}"));
        assert_eq!(
            group.len(),
            *size,
            "case {case:?}: expected {size} mention(s) of {wanted:?}'s entity, got {group:?}"
        );

        for (position, mention) in group.iter().enumerate() {
            let group_score = mention["GroupScore"].as_f64().unwrap_or(f64::NAN);
            // A group several mentions share rests on the links that put them there, so
            // every mention of it is reported as a confidence; a group of one rests on
            // no link and reports the certainty that its mention relates to its own
            // entity.
            if *size == 1 {
                assert_eq!(
                    group_score, 1.0,
                    "case {case:?}: a group of one rests on no link at all, so expected a \
                     GroupScore of 1, got {group_score} in {mention}"
                );
            } else {
                assert!(
                    group_score > 0.0 && group_score < 1.0,
                    "case {case:?}: expected mention {position}'s GroupScore inside \
                     (0, 1), got {group_score} in {mention}"
                );
            }
            // Text and offsets delimit the same characters of the submitted document.
            let begin = mention["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = mention["EndOffset"].as_u64().unwrap_or_default() as usize;
            let sliced: String = text.chars().skip(begin).take(end - begin).collect();
            assert_eq!(
                mention["Text"].as_str().unwrap_or_default(),
                sliced,
                "case {case:?}: mention {position}'s Text is the document between its \
                 own offsets {begin}..{end}, got {mention}"
            );
        }
        reported.push((case, group[0]["GroupScore"].as_f64().unwrap_or(f64::NAN)));
    }

    let score_of = |wanted: &str| -> f64 {
        reported
            .iter()
            .find(|(case, _)| *case == wanted)
            .map(|(_, score)| *score)
            .unwrap_or_else(|| panic!("no case {wanted:?} in {reported:?}"))
    };
    // The claim follows the links behind it rather than being one shared literal: a
    // group of one rests on no link at all, while a group of several rests on the
    // weakest link holding it together.
    assert!(
        score_of("a group of one") > score_of("the same name written twice"),
        "a group several mentions share claims more than a group of one, so expected a \
         lower GroupScore, got {} against {}",
        score_of("the same name written twice"),
        score_of("a group of one")
    );
    assert!(
        score_of("the same name written twice") != score_of("a pronoun referring back one sentence on"),
        "two groups held together by different links are not reported alike, got {} \
         twice",
        score_of("the same name written twice")
    );
}
