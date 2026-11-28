// SPDX-License-Identifier: CC0-1.0

//! Two rules of the single-document analysers, each asserted over a table of
//! documents rather than over one recorded request.
//!
//! 1. `DetectSyntax` labels a token from the word it IS and the position it stands in.
//!    A word of English's auxiliary class is `AUX` wherever it accompanies the verb of
//!    its verb GROUP — English chains auxiliaries in front of the one verb they all
//!    accompany, so a modal in front of a further auxiliary is inside that group — and
//!    it is the clause's own verb only where the predicate behind it carries no verb at
//!    all. `O`, the catch-all for a token with no assignable part of speech, is not
//!    where a word that NAMES a thing goes: a mail address and a URL are nominals, and
//!    the token left to `O` is the one no class can be assigned to.
//! 2. `DetectTargetedSentiment` reports each mention's OWN `Score` and
//!    `MentionSentiment`. `Score` is "model confidence that the entity is relevant",
//!    which rests on the evidence that the span names something and on what the
//!    document does with the mention, so it is not the detection confidence
//!    `DetectEntities` reports for the same span; and the sentiment is read over the
//!    words that bear on THAT mention, so two mentions of ONE clause are not reported
//!    with one distribution.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// An English single-document request carrying `text`.
fn document(text: &str) -> Value {
    json!({ "Text": text, "LanguageCode": "en" })
}

/// `(the word, the tag it must come back with)` for every word a row names.
type Tagged = (&'static str, &'static str);

/// Every token of a `DetectSyntax` answer as `(Text, Tag)`, with each token's Text
/// checked against the characters its own offsets delimit.
fn tagged_tokens(case: &str, text: &str, output: &Value) -> Vec<(String, String)> {
    let characters: Vec<char> = text.chars().collect();
    let tokens = output["SyntaxTokens"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected SyntaxTokens, got {output}"));
    let mut read = Vec::new();
    for token in tokens {
        let begin = token["BeginOffset"].as_u64().unwrap_or_default() as usize;
        let end = token["EndOffset"].as_u64().unwrap_or_default() as usize;
        let slice: String = characters[begin.min(characters.len())..end.min(characters.len())]
            .iter()
            .collect();
        assert_eq!(
            token["Text"].as_str(),
            Some(slice.as_str()),
            "case {case:?}: a token's Text is the characters its offsets delimit, got \
             {token}"
        );
        read.push((
            token["Text"].as_str().unwrap_or_default().to_string(),
            token["PartOfSpeech"]["Tag"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        ));
    }
    read
}

/// The tag `word` came back with, asserting it is ONE token of the answer.
fn tag_of(case: &str, word: &str, read: &[(String, String)]) -> String {
    let found: Vec<&(String, String)> = read.iter().filter(|(text, _)| text == word).collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected {word:?} as exactly one token, got {read:?}"
    );
    found[0].1.clone()
}

/// A verb GROUP is a run: every auxiliary in it accompanies the one verb they all
/// accompany, and only an auxiliary with no verb group behind it is its clause's own
/// verb.
///
/// The rows differ along the length of the group (one auxiliary, two, three), along
/// what stands INSIDE it (a negator, an adverb), and along the two positions where an
/// auxiliary form is not in a group at all: a copula whose predicate carries no verb,
/// and a lexical use of `have`.
const VERB_GROUPS: &[(&str, &str, &[Tagged])] = &[
    (
        "one auxiliary and the verb it accompanies",
        "It is raining today.",
        &[("is", "AUX"), ("raining", "VERB")],
    ),
    (
        "a modal in front of a passive group",
        "The report can be reviewed today.",
        &[("can", "AUX"), ("be", "AUX"), ("reviewed", "VERB")],
    ),
    (
        "a perfect passive group",
        "The flight has been delayed again.",
        &[("has", "AUX"), ("been", "AUX"), ("delayed", "VERB")],
    ),
    (
        "three auxiliaries in one group",
        "The audit will have been completed.",
        &[
            ("will", "AUX"),
            ("have", "AUX"),
            ("been", "AUX"),
            ("completed", "VERB"),
        ],
    ),
    (
        "a negator inside the group",
        "The order could not be cancelled.",
        &[
            ("could", "AUX"),
            ("not", "PART"),
            ("be", "AUX"),
            ("cancelled", "VERB"),
        ],
    ),
    (
        "an adverb inside the group",
        "The parcel has really been delayed.",
        &[("has", "AUX"), ("been", "AUX"), ("delayed", "VERB")],
    ),
    (
        "a copula whose predicate carries no verb",
        "The staff were rude.",
        &[("were", "VERB")],
    ),
    (
        "a copula with a predicate nominal",
        "Amazon Comprehend is a natural language processing service.",
        &[("is", "VERB")],
    ),
    (
        "a lexical use of have",
        "I have a car.",
        &[("have", "VERB")],
    ),
];

#[tokio::test]
async fn an_auxiliary_is_aux_wherever_it_accompanies_the_verb_of_its_group() {
    let comprehend = Comprehend::new();

    for (case, text, expected) in VERB_GROUPS {
        let output = comprehend.ok("DetectSyntax", &document(text)).await;
        let read = tagged_tokens(case, text, &output);
        for (word, tag) in *expected {
            let reported = tag_of(case, word, &read);
            assert_eq!(
                reported, *tag,
                "case {case:?}: expected {word:?} tagged {tag:?}, got {reported:?} in \
                 {read:?}"
            );
        }
    }
}

/// `(case, document, the word written unbroken, the tag it must come back with)`.
///
/// The rows differ along the FORM the document writes unbroken — a mail address, a
/// URL with a scheme, a host name with a path, an identifier a connector runs through
/// — and along where it stands in its sentence. Every form that NAMES a thing is a
/// nominal; the last row is the token that genuinely has no part of speech, which is
/// what `O` is for, so the table spans both answers.
const UNBROKEN_WORDS: &[(&str, &str, &str, &str)] = &[
    (
        "a mail address in running text",
        "Write to jane.roe@example.com before noon.",
        "jane.roe@example.com",
        "NOUN",
    ),
    (
        "a mail address opening its sentence",
        "jane.roe@example.com answered within the hour.",
        "jane.roe@example.com",
        "NOUN",
    ),
    (
        "a URL with a scheme and a path",
        "The dashboard lives at https://example.com/docs/profile for now.",
        "https://example.com/docs/profile",
        "NOUN",
    ),
    (
        "a host name with a path",
        "See www.example.co.uk/help before calling.",
        "www.example.co.uk/help",
        "NOUN",
    ),
    (
        "an identifier a connector runs through",
        "The column user_id holds it.",
        "user_id",
        "O",
    ),
];

#[tokio::test]
async fn a_word_the_document_writes_unbroken_is_tagged_as_what_it_is() {
    let comprehend = Comprehend::new();

    for (case, text, word, tag) in UNBROKEN_WORDS {
        let output = comprehend.ok("DetectSyntax", &document(text)).await;
        let read = tagged_tokens(case, text, &output);
        let reported = tag_of(case, word, &read);
        assert_eq!(
            reported, *tag,
            "case {case:?}: expected {word:?} tagged {tag:?}, got {reported:?} in {read:?}"
        );
        // Nothing else in the row is read as having no part of speech: `O` is the
        // catch-all for a token no class can be assigned to, not for a word that names
        // something.
        let unassigned: Vec<&(String, String)> = read
            .iter()
            .filter(|(text, reported)| reported == "O" && text != word)
            .collect();
        assert!(
            unassigned.is_empty(),
            "case {case:?}: expected no other token tagged O, got {unassigned:?}"
        );
    }
}

/// Every mention of a `DetectTargetedSentiment` answer, as the members this suite
/// reads: `(Text, Type, Score, GroupScore, SentimentScore)`, with each mention's Text
/// checked against the characters its own offsets delimit.
fn mentions(case: &str, text: &str, output: &Value) -> Vec<(String, String, f64, f64, Value)> {
    let characters: Vec<char> = text.chars().collect();
    let mut read = Vec::new();
    for entity in output["Entities"].as_array().cloned().unwrap_or_default() {
        for mention in entity["Mentions"].as_array().cloned().unwrap_or_default() {
            let begin = mention["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = mention["EndOffset"].as_u64().unwrap_or_default() as usize;
            let slice: String = characters[begin.min(characters.len())..end.min(characters.len())]
                .iter()
                .collect();
            assert_eq!(
                mention["Text"].as_str(),
                Some(slice.as_str()),
                "case {case:?}: a mention's Text is the characters its offsets delimit, \
                 got {mention}"
            );
            read.push((
                mention["Text"].as_str().unwrap_or_default().to_string(),
                mention["Type"].as_str().unwrap_or_default().to_string(),
                mention["Score"].as_f64().unwrap_or(f64::NAN),
                mention["GroupScore"].as_f64().unwrap_or(f64::NAN),
                mention["MentionSentiment"]["SentimentScore"].clone(),
            ));
        }
    }
    read
}

/// The four members of a `SentimentScore`, in the order the modelled structure lists
/// them.
fn distribution(case: &str, mention: &str, score: &Value) -> [f64; 4] {
    let member = |name: &str| {
        score[name].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: expected SentimentScore.{name} for {mention:?}, got {score}")
        })
    };
    [
        member("Positive"),
        member("Negative"),
        member("Neutral"),
        member("Mixed"),
    ]
}

/// A mention's `MentionSentiment` is read over the words that bear on THAT mention, so
/// two mentions standing in ONE clause carry their own distributions rather than one
/// shared reading of the clause.
///
/// The rows differ along what separates the two mentions inside the clause: the
/// modifiers each of them carries, a conjunction, and a prepositional phrase — none of
/// them a clause break, which `targeted_sentiment.rs` covers, because a clause break
/// would split the clause and let a shared reading pass.
#[tokio::test]
async fn two_mentions_of_one_clause_carry_their_own_distributions() {
    let comprehend = Comprehend::new();

    for (case, text, first, second) in [
        (
            "each mention with its own modifier",
            "Acme shipped a wonderful laptop and a terrible charger.",
            "laptop",
            "charger",
        ),
        (
            "a name, a thing and a place in one clause",
            "Globex shipped the parcel to Lisbon.",
            "parcel",
            "Lisbon",
        ),
        (
            "plain fact about two places",
            "Maria works at Example Corp in Seattle.",
            "Example Corp",
            "Seattle",
        ),
    ] {
        let output = comprehend
            .ok("DetectTargetedSentiment", &document(text))
            .await;
        let read = mentions(case, text, &output);
        let find = |wanted: &str| {
            read.iter()
                .find(|(mention, ..)| mention == wanted)
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: no mention {wanted:?} in {read:?}"))
        };
        let (_, _, _, _, first_score) = find(first);
        let (_, _, _, _, second_score) = find(second);
        let one = distribution(case, first, &first_score);
        let other = distribution(case, second, &second_score);

        for (mention, members) in [(first, one), (second, other)] {
            let total: f64 = members.iter().sum();
            assert!(
                (total - 1.0).abs() < 1e-4,
                "case {case:?}: {mention:?} carries one normalised distribution, got \
                 {members:?} summing to {total}"
            );
            assert!(
                members.iter().all(|member| *member >= 0.0 && *member <= 1.0),
                "case {case:?}: every confidence of {mention:?} is in [0, 1], got \
                 {members:?}"
            );
        }
        assert!(
            one != other,
            "case {case:?}: {first:?} and {second:?} stand in one clause and are \
             described by different words of it, so they do not share one distribution, \
             got {one:?} for both"
        );
    }

    // What only a per-mention reading can answer: ONE clause, no clause break, and the
    // two mentions carry modifiers of opposite polarity. A reading of the whole clause
    // reports both the same way.
    let text = "Acme shipped a wonderful laptop and a terrible charger.";
    let output = comprehend
        .ok("DetectTargetedSentiment", &document(text))
        .await;
    let read = mentions("opposite modifiers in one clause", text, &output);
    for (mention, positive) in [("laptop", true), ("charger", false)] {
        let (_, _, _, _, score) = read
            .iter()
            .find(|(text, ..)| text == mention)
            .cloned()
            .unwrap_or_else(|| panic!("no mention {mention:?} in {read:?}"));
        let [reported_positive, reported_negative, ..] =
            distribution("opposite modifiers in one clause", mention, &score);
        assert_eq!(
            reported_positive > reported_negative,
            positive,
            "case \"opposite modifiers in one clause\": {mention:?} is described by its \
             own modifier, so expected Positive > Negative to be {positive}, got \
             {reported_positive} against {reported_negative}"
        );
    }
}

/// `Score` is "model confidence that the entity is relevant", which is a different
/// question from whether the span names an entity at all — the one
/// `DetectEntities$Score` answers — so it is read from the evidence for both: a mention
/// standing as an argument of its clause's predicate is what that clause is about,
/// while one inside a prepositional phrase is named in passing, and a document that
/// comes back to a thing is a document about it.
///
/// The rows differ along what the document does with ONE name whose recognition is the
/// same in each: it stands as the clause's subject, it stands inside a prepositional
/// phrase, and it is mentioned twice.
#[tokio::test]
async fn mention_relevance_follows_what_the_document_does_with_the_mention() {
    let comprehend = Comprehend::new();

    let relevance = |output: &Value, text: &str, case: &'static str| -> f64 {
        let read = mentions(case, text, output);
        read.iter()
            .find(|(mention, ..)| mention == "Example Corp")
            .map(|(_, _, score, ..)| *score)
            .unwrap_or_else(|| panic!("case {case:?}: no mention of the name in {read:?}"))
    };

    let mut scores: Vec<(&str, f64)> = Vec::new();
    for (case, text) in [
        ("as the subject of its clause", "Example Corp shipped the parcel."),
        (
            "inside a prepositional phrase",
            "Maria shipped the parcel at Example Corp.",
        ),
        (
            "mentioned twice",
            "Example Corp shipped the parcel. Example Corp apologised.",
        ),
    ] {
        let output = comprehend
            .ok("DetectTargetedSentiment", &document(text))
            .await;
        let score = relevance(&output, text, case);
        assert!(
            score > 0.0 && score < 1.0,
            "case {case:?}: a relevance confidence is strictly inside (0, 1), got {score}"
        );
        scores.push((case, score));
    }

    let score_of = |wanted: &str| -> f64 {
        scores
            .iter()
            .find(|(case, _)| *case == wanted)
            .map(|(_, score)| *score)
            .unwrap_or_else(|| panic!("no case {wanted:?} in {scores:?}"))
    };
    let subject = score_of("as the subject of its clause");
    let in_passing = score_of("inside a prepositional phrase");
    let twice = score_of("mentioned twice");
    assert!(
        subject > in_passing,
        "a mention its clause is about is more relevant than one the clause names in \
         passing, got {subject} against {in_passing}"
    );
    assert!(
        twice > subject,
        "a document that comes back to a thing is more about it, got {twice} against \
         {subject}"
    );

    // Relevance rests on the evidence that the span names something and cannot exceed
    // it: the further question — whether the document is about what it names — is never
    // settled, so every mention keeps room for the reading that it is not a target.
    let text = "Example Corp shipped the parcel.";
    let recognised = comprehend.ok("DetectEntities", &document(text)).await;
    let detection = recognised["Entities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .find(|entity| entity["Text"].as_str() == Some("Example Corp"))
        .and_then(|entity| entity["Score"].as_f64())
        .unwrap_or_else(|| panic!("no recognised entity in {recognised}"));
    assert!(
        subject < detection,
        "expected the relevance of the mention to stay below the confidence the \
         recogniser read the same span with ({detection}), got {subject}"
    );
}
