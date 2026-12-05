// SPDX-License-Identifier: CC0-1.0

//! What the analysers read a word, a name and a phrase FROM.
//!
//! Four rules, each asserted over a TABLE of documents rather than over one recorded
//! request, and each through the batch operation as well as the single-document one
//! where both exist, since batching changes how many documents one request carries and
//! never how one is analysed:
//!
//! 1. A token's `PartOfSpeech.Tag` is the class of THAT word in THAT clause. A clause
//!    the document punctuates as a sentence has a predicate, so where no word of it
//!    reads as a verb or an auxiliary, the word standing where the subject's noun
//!    phrase ends and carrying the inflection a predicate carries is that predicate —
//!    a verb the tagger's lexicon does not hold is still read as a verb, and a word
//!    English's own word classes claim keeps that class.
//! 2. A capitalised word one of the recogniser's NAME lexicons carries is read as a
//!    name wherever it stands, including at the start of a sentence, where the capital
//!    is the orthography's and says nothing on its own; a capitalised common noun
//!    opening a sentence is NOT thereby a name.
//! 3. `ORGANIZATION` is the `EntityType` member for a company or institution mention
//!    and `OTHER` is the catch-all for a name no member applies to, so a name standing
//!    as the complement of an affiliation phrase — the body a word of work or of office
//!    names — is an `ORGANIZATION`, and so is a name the document types as one
//!    somewhere else.
//! 4. A key phrase is a noun phrase the document spells out: its `Text` is the source
//!    characters between its own `BeginOffset` and `EndOffset`, and it ends where the
//!    phrase ends in the text — at a word of the document — never at a fixed character
//!    boundary.
//! 5. `SentimentScore.Mixed` is the confidence that a positive AND a negative sentiment
//!    stand in the text at once, which one word of the other polarity the lexicon missed
//!    is enough to leave open, so a text carrying at most one polarity keeps the room
//!    its own material leaves that reading — below either signed room, never a flat 0.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// `(case, document, the (token, tag) pairs the reading must contain)`.
type TagRow = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Rule 1. The rows differ along the inflection the predicate carries (`-s`, `-ed`,
/// `-ing`), along the subject the clause opens with (a determiner phrase, a bare
/// plural, a name, a two-word nominal), and along what must leave the reading alone: a
/// clause that already carries a verb, a run the document does not punctuate as a
/// sentence, and a subject phrase a preposition follows.
///
/// The tags are the Universal Dependencies v2 classes the modelled
/// `PartOfSpeechTagType` values name (<https://universaldependencies.org/u/pos/>).
const PREDICATE_ROWS: &[TagRow] = &[
    (
        "-s on a verb the lexicon does not hold, after a determiner phrase",
        "The system monitors the queue.",
        &[
            ("The", "DET"),
            ("system", "NOUN"),
            ("monitors", "VERB"),
            ("queue", "NOUN"),
        ],
    ),
    (
        "-ed on a verb the lexicon does not hold, after a bare plural",
        "Prices climbed sharply last month.",
        &[("Prices", "NOUN"), ("climbed", "VERB"), ("sharply", "ADV")],
    ),
    (
        "-s after a name standing as the subject",
        "Comprehend detects entities in text.",
        &[("detects", "VERB"), ("entities", "NOUN"), ("text", "NOUN")],
    ),
    (
        "-s past a two-word subject nominal",
        "Customer feedback matters.",
        &[
            ("Customer", "NOUN"),
            ("feedback", "NOUN"),
            ("matters", "VERB"),
        ],
    ),
    (
        "-ing on a verb the lexicon does not hold",
        "Customers complaining loudly.",
        &[("Customers", "NOUN"), ("complaining", "VERB")],
    ),
    (
        "a participle the lexicon does not hold, after a name",
        "Globex announced results.",
        &[("announced", "VERB"), ("results", "NOUN")],
    ),
    (
        // The clause carries a verb group, so nothing in it is read as a predicate the
        // analysis missed: the participle is the passive verb and the word in the
        // second clause's predicate is its adjective.
        "a clause that already carries a verb keeps its reading",
        "The flight was delayed and the staff were rude.",
        &[
            ("was", "AUX"),
            ("delayed", "VERB"),
            ("staff", "NOUN"),
            ("were", "VERB"),
            ("rude", "ADJ"),
        ],
    ),
    (
        // A preposition ends the subject's noun phrase, so no word behind it is read as
        // the clause's predicate however it is inflected. The clause carries no verb
        // and nothing in a subject's position in front of its material, which is what
        // an English imperative is, so the word opening it is the command's predicate.
        "a command whose complement a preposition continues",
        "Contact John Smith at 123 Main Street for more details.",
        &[("Contact", "VERB"), ("details", "NOUN"), ("Street", "PROPN")],
    ),
    (
        // Not punctuated as a sentence, so it is a fragment and predicates nothing.
        "a heading the document does not punctuate as a sentence",
        "Patient records",
        &[("Patient", "NOUN"), ("records", "NOUN")],
    ),
];

/// Rule 2. The rows name their source: the recogniser's own company, city, country and
/// given-name lexicons, which `crate::ops::detect_entities::names_an_entity` answers
/// from. None of the entries is one the issue this suite was written for cited.
const NAME_ROWS: &[TagRow] = &[
    (
        "a city opening a sentence",
        "Paris is lovely.",
        &[("Paris", "PROPN")],
    ),
    (
        "a country opening a sentence",
        "Canada exports lumber.",
        &[("Canada", "PROPN"), ("exports", "VERB")],
    ),
    (
        "a company opening a sentence",
        "Microsoft announced a new product.",
        &[("Microsoft", "PROPN"), ("announced", "VERB")],
    ),
    (
        "a given name opening a sentence",
        "Maria reviews every request.",
        &[("Maria", "PROPN"), ("reviews", "VERB")],
    ),
    (
        "a name standing inside a sentence",
        "He visited Paris twice.",
        &[("Paris", "PROPN"), ("visited", "VERB")],
    ),
    (
        // The capital is the orthography's and no name lexicon carries the word, so it
        // is the common noun it is — a bare PLURAL, which English does put in subject
        // position with no determiner, while the word behind it is the predicate the
        // clause has to have.
        "a capitalised common noun opening a sentence",
        "Insights matter.",
        &[("Insights", "NOUN"), ("matter", "VERB")],
    ),
    (
        // A name list carries `mark`, and English's verb class claims the word: the
        // class the lexicon holds outweighs the name lists.
        "a word a word class claims that a name list also carries",
        "Mark the box as done.",
        &[("Mark", "VERB"), ("box", "NOUN")],
    ),
];

/// The `(Text, Tag)` of every token of `output`, in document order.
///
/// `pub(crate)` so the suite that asserts the same rules over its own tables
/// (`annotation_reads_the_submitted_text.rs`) reads a token's reading the one way.
pub(crate) fn tags_of(case: &str, output: &Value) -> Vec<(String, String)> {
    output["SyntaxTokens"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a SyntaxTokens array, got {output}"))
        .iter()
        .map(|token| {
            (
                token["Text"].as_str().unwrap_or_default().to_string(),
                token["PartOfSpeech"]["Tag"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// Every expected `(token, tag)` pair must be the reading of every token the document
/// writes that way.
pub(crate) fn assert_tags(case: &str, read: &[(String, String)], expected: &[(&str, &str)]) {
    for (word, tag) in expected {
        let readings: Vec<&str> = read
            .iter()
            .filter(|(text, _)| text == word)
            .map(|(_, reading)| reading.as_str())
            .collect();
        assert!(
            !readings.is_empty(),
            "case {case:?}: expected a token {word:?} among {read:?}"
        );
        for reading in readings {
            assert_eq!(
                reading, *tag,
                "case {case:?}: expected {word:?} to read {tag:?}, got {reading:?} in {read:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_tag_is_the_class_of_that_word_in_that_clause() {
    let comprehend = Comprehend::new();

    for (case, text, expected) in PREDICATE_ROWS.iter().chain(NAME_ROWS) {
        let output = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_tags(case, &tags_of(case, &output), expected);
    }
}

#[tokio::test]
async fn a_batched_document_is_tagged_exactly_as_the_single_document_operation_tags_it() {
    let comprehend = Comprehend::new();

    let texts: Vec<&str> = PREDICATE_ROWS
        .iter()
        .chain(NAME_ROWS)
        .map(|(_, text, _)| *text)
        .collect();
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

    for ((case, text, expected), result) in PREDICATE_ROWS.iter().chain(NAME_ROWS).zip(&results) {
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
}

/// The tag of a token is read from the WORD, so one POSITION of a batch's documents
/// carries as many different tags as the documents write different words there — and
/// one word carries different tags in the different positions it stands in.
#[tokio::test]
async fn one_position_of_a_batch_carries_the_tag_of_each_document_s_own_word() {
    let comprehend = Comprehend::new();

    // Nine documents whose SECOND token is a different word class each: a verb the
    // lexicon holds, a verb it does not, an auxiliary, a noun, an adjective, an adverb,
    // a numeral, a name and a figure.
    let documents: &[(&str, &str)] = &[
        ("a lexicon verb", "Dogs bark loudly."),
        ("a verb the lexicon does not hold", "Prices climbed sharply."),
        ("an auxiliary heading a verb group", "She is reviewing the report."),
        ("a noun", "The dog barks."),
        ("an adjective", "Many old houses burned."),
        ("an adverb", "She quickly read the report."),
        ("a numeral", "Order 42 arrived."),
        ("a name", "Visit Paris twice."),
        ("a figure", "Invoice 19.99 arrived."),
    ];

    let texts: Vec<&str> = documents.iter().map(|(_, text)| *text).collect();
    let output = comprehend
        .ok(
            "BatchDetectSyntax",
            &json!({ "TextList": texts, "LanguageCode": "en" }),
        )
        .await;
    let results = output["ResultList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        results.len(),
        documents.len(),
        "expected one result per document, got {output}"
    );

    let mut second: Vec<(&str, String, String)> = Vec::new();
    for ((case, _), result) in documents.iter().zip(&results) {
        let read = tags_of(case, result);
        let (word, tag) = read
            .get(1)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a second token in {read:?}"));
        second.push((case, word, tag));
    }

    // The tag at position 1 is not one tag repeated down the batch: it is the class of
    // each document's own second word, so the readings at that one index differ.
    let distinct: std::collections::BTreeSet<&str> =
        second.iter().map(|(_, _, tag)| tag.as_str()).collect();
    assert!(
        distinct.len() >= 5,
        "the tag at position 1 follows each document's own word, so one batch of \
         different second words reads several classes there, got {second:?}"
    );
    for (case, word, tag) in &second {
        assert!(
            !tag.is_empty(),
            "case {case:?}: expected a tag for {word:?}, got none"
        );
    }

    // And ONE word reads differently in the different positions it stands in: the verb
    // of a clause where the clause needs one, the head of a noun phrase where a
    // determiner opens one.
    for (case, text, word, expected) in [
        ("a verb in predicate position", "I watch the play.", "watch", "VERB"),
        ("the same word after an article", "The watch arrived.", "watch", "NOUN"),
    ] {
        let single = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_tags(case, &tags_of(case, &single), &[(word, expected)]);
    }
}

/// `(case, document, the (entity text, EntityType) pairs the answer must contain)`.
type EntityRow = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Rule 3. The rows differ along the affiliation phrase the name stands in — a verb of
/// working, a role noun, a post — and along what must be left as the catch-all: a name
/// standing where a PLACE stands, and a name no cue places at all. The last row is the
/// document-level reading: the same name, typed in one sentence and not in the other.
const ENTITY_ROWS: &[EntityRow] = &[
    (
        "the body a verb of working names",
        "He works at Initech in Seattle.",
        &[("Initech", "ORGANIZATION"), ("Seattle", "LOCATION")],
    ),
    (
        "the body a role noun names",
        "Maria works as an engineer at Globex.",
        &[("Maria", "PERSON"), ("Globex", "ORGANIZATION")],
    ),
    (
        "the body a spokesperson speaks for",
        "A spokesperson for Zorblax declined to comment.",
        &[("Zorblax", "ORGANIZATION")],
    ),
    (
        "the body a post belongs to",
        "She is the director of Umbrella.",
        &[("Umbrella", "ORGANIZATION")],
    ),
    (
        // `in` marks WHERE, not the body: nothing here says the name is a company, so
        // the catch-all is the reading.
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
        "a name the document types in another sentence",
        "The invoice from Globex arrived. Maria works at Globex.",
        &[("Globex", "ORGANIZATION")],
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

/// The documented ceiling on one document of a batch, from
/// `BatchDetectKeyPhrasesRequest$TextList` ("The maximum size of each document is 5
/// KB"), counted in UTF-8 bytes.
const MAX_DOCUMENT_BYTES: usize = 5_000;

#[tokio::test]
async fn a_key_phrase_ends_where_the_phrase_ends_in_the_document() {
    let comprehend = Comprehend::new();

    // The rows differ along document size, along the phrase count the document offers,
    // and along the FORM of its tail: a repeated run of one word spaced out to the
    // documented ceiling, the same run written unbroken, and ordinary punctuated prose.
    // The two runs are what a fixed character cap would clip, so they are what says the
    // reported offsets come from the text.
    let spaced = "spam ".repeat(MAX_DOCUMENT_BYTES / 5);
    let unbroken = "spam".repeat(MAX_DOCUMENT_BYTES / 4);
    let prose = "The dog barks. The cat sleeps in the kitchen.";
    let cases: Vec<(&str, &str, Option<usize>, bool)> = vec![
        (
            "a repeated run at the documented ceiling",
            spaced.as_str(),
            Some(1),
            true,
        ),
        (
            "the same run written unbroken",
            unbroken.as_str(),
            Some(1),
            true,
        ),
        ("ordinary punctuated prose", prose, Some(3), false),
        ("one noun phrase", "The dog barks.", Some(1), false),
        (
            "a document with no noun phrase at all",
            "Wait... really?!",
            Some(0),
            false,
        ),
    ];

    for (case, text, phrases_expected, tail_is_one_run) in cases {
        assert!(
            text.len() <= MAX_DOCUMENT_BYTES,
            "case {case:?}: the document must fit the documented ceiling, got {} bytes",
            text.len()
        );
        let output = comprehend
            .ok(
                "BatchDetectKeyPhrases",
                &json!({ "TextList": [text], "LanguageCode": "en" }),
            )
            .await;
        let phrases = output["ResultList"][0]["KeyPhrases"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a KeyPhrases array, got {output}"));
        if let Some(expected) = phrases_expected {
            assert_eq!(
                phrases.len(),
                expected,
                "case {case:?}: expected {expected} phrases, got {phrases:?}"
            );
        }

        let characters: Vec<char> = text.chars().collect();
        // Where the document's LAST word ends: what the last phrase of a document whose
        // tail is one run must end at, since the phrase ends where the run does.
        let last_word_end = characters
            .iter()
            .rposition(|character| !character.is_whitespace())
            .map_or(0, |index| index + 1);
        let mut previous_end = 0usize;
        for phrase in &phrases {
            let begin = phrase["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = phrase["EndOffset"].as_u64().unwrap_or_default() as usize;
            let reported = phrase["Text"].as_str().unwrap_or_default();
            assert!(
                begin < end && end <= characters.len(),
                "case {case:?}: expected 0 <= BeginOffset < EndOffset <= {}, got \
                 {begin}..{end} in {phrase}",
                characters.len()
            );
            assert!(
                begin >= previous_end,
                "case {case:?}: phrases are in document order and do not overlap, got \
                 {begin} after {previous_end} in {phrase}"
            );
            previous_end = end;

            let sliced: String = characters[begin..end].iter().collect();
            assert_eq!(
                sliced, reported,
                "case {case:?}: the phrase's Text is the document between its own \
                 offsets, got {sliced:?} for {reported:?}"
            );
            // Both ends are a word of the document: a phrase begins and ends on its own
            // characters, so neither offset falls inside whitespace or past the run.
            assert!(
                !characters[begin].is_whitespace() && !characters[end - 1].is_whitespace(),
                "case {case:?}: a phrase begins and ends on a word of the document, got \
                 {begin}..{end} in {text:?}"
            );
        }

        // The last phrase of a document whose tail is one unbroken nominal run ends
        // where that run ends — at the document's own last word — and not at a round
        // character boundary a buffer would impose.
        if tail_is_one_run {
            let last = phrases
                .last()
                .unwrap_or_else(|| panic!("case {case:?}: expected a phrase, got {output}"));
            assert_eq!(
                last["EndOffset"].as_u64().unwrap_or_default() as usize,
                last_word_end,
                "case {case:?}: the phrase covering the document's tail must end at \
                 its last word ({last_word_end}), got {last}"
            );
        }
    }
}

/// The four members of a `SentimentScore`, as the modelled structure lists them.
const SENTIMENT_MEMBERS: &[&str] = &["Positive", "Negative", "Neutral", "Mixed"];

/// Rule 5. The rows differ along the polarity the document carries: none at all, one of
/// the two, and both at once — which is what decides how much room MIXED keeps.
const SENTIMENT_ROWS: &[(&str, &str, bool)] = &[
    ("plain fact", "The meeting starts at three.", false),
    ("one polarity", "The battery life is excellent.", false),
    ("the other polarity", "The seat was uncomfortable.", false),
    (
        "both polarities in one document",
        "The food was delicious but the service was terrible.",
        true,
    ),
];

#[tokio::test]
async fn mixed_is_reported_only_where_both_polarities_stand_in_the_text() {
    let comprehend = Comprehend::new();

    for (case, text, carries_both) in SENTIMENT_ROWS {
        // The same document through the single-document operation and the batch one,
        // which score it through the one scorer.
        let single = comprehend
            .ok(
                "DetectSentiment",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        let batched = comprehend
            .ok(
                "BatchDetectSentiment",
                &json!({ "TextList": [text], "LanguageCode": "en" }),
            )
            .await;
        for (where_from, scores) in [
            ("DetectSentiment", &single["SentimentScore"]),
            (
                "BatchDetectSentiment",
                &batched["ResultList"][0]["SentimentScore"],
            ),
        ] {
            let member = |name: &str| -> f64 {
                scores[name].as_f64().unwrap_or_else(|| {
                    panic!("case {case:?} ({where_from}): expected {name}, got {scores}")
                })
            };
            let total: f64 = SENTIMENT_MEMBERS.iter().copied().map(member).sum();
            assert!(
                (total - 1.0).abs() < 1e-5,
                "case {case:?} ({where_from}): the four confidences are one \
                 distribution, got {total} from {scores}"
            );
            let mixed = member("Mixed");
            if *carries_both {
                assert!(
                    mixed > 0.0,
                    "case {case:?} ({where_from}): both polarities stand in the text, so \
                     MIXED is supported, got {mixed} in {scores}"
                );
            } else {
                let signed = member("Positive").min(member("Negative"));
                assert!(
                    mixed > 0.0 && mixed < signed,
                    "case {case:?} ({where_from}): the text carries at most one polarity, \
                     so MIXED keeps the room the text leaves it, below the narrower \
                     signed room {signed}, got {mixed} in {scores}"
                );
            }
            for name in ["Positive", "Negative", "Neutral"] {
                assert!(
                    member(name) > 0.0,
                    "case {case:?} ({where_from}): {name} is a reading a word the lexicon \
                     missed could open, so it stays above 0, got {} in {scores}",
                    member(name)
                );
            }
        }
    }

    // And a targeted-sentiment mention reads the same way: the clause bearing on the
    // mention is scored by the same scorer, so a mention standing in a clause of plain
    // fact keeps the same room for MIXED — above zero and below either signed room.
    let output = comprehend
        .ok(
            "DetectTargetedSentiment",
            &json!({ "Text": "Maria works at Globex in Seattle.", "LanguageCode": "en" }),
        )
        .await;
    let mentions: Vec<Value> = output["Entities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .flat_map(|entity| entity["Mentions"].as_array().cloned().unwrap_or_default())
        .collect();
    assert!(
        !mentions.is_empty(),
        "case \"a factual document\": expected mentions, got {output}"
    );
    for mention in &mentions {
        let scores = &mention["MentionSentiment"]["SentimentScore"];
        let mixed = scores["Mixed"].as_f64().unwrap_or(f64::NAN);
        let signed = scores["Positive"]
            .as_f64()
            .unwrap_or(f64::NAN)
            .min(scores["Negative"].as_f64().unwrap_or(f64::NAN));
        assert!(
            mixed > 0.0 && mixed < signed,
            "case \"a factual document\": the clause carries at most one polarity, so \
             MIXED keeps the room the clause leaves it, below the narrower signed room \
             {signed}, got {mention}"
        );
    }
}
