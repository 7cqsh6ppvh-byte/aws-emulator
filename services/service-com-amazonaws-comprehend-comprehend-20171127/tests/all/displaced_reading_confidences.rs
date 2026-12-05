// SPDX-License-Identifier: CC0-1.0

//! What the single-document analysers report as a CONFIDENCE, over a table of
//! documents rather than over one recorded request.
//!
//! Both rules below are the same one: a reported confidence is the supported reading's
//! share of everything that token's or that grouping's own evidence leaves open, so it
//! moves with the evidence — and for a token, whose evidence never closes off the
//! reading that the tagger read it wrongly altogether, it stays strictly below the full
//! confidence 1 however settled the token is.
//!
//! 1. `DetectSyntax` reports `PartOfSpeech.Score`, "the confidence that Amazon
//!    Comprehend has that the part of speech was correctly identified". A token one
//!    word class claims, or one its Unicode categories decide, carries ONE reading and
//!    is reported next to 1 at what its own characters leave; a token whose class rests
//!    on the POSITION it stands in is reported below that, by the share the reading that
//!    position displaced still holds — a hair, where the position rules the other
//!    reading out, and visibly more where the word really keeps both readings. So the
//!    confidence tells a caller which identifications rest on their position instead of
//!    coming back as one saturated literal for every token of every document.
//! 2. `DetectTargetedSentiment` reports `GroupScore`, "the confidence that all the
//!    entities mentioned in the group relate to the same entity". A mention alone in
//!    its group makes no such claim and is reported at 1; a group two or more mentions
//!    share rests on the coreference links that put them there, and that claim is only
//!    as good as the weakest of them, so EVERY mention of such a group — the one that
//!    opened it included — is reported with what a link's own evidence leaves.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// An English single-document request carrying `text`.
fn document(text: &str) -> Value {
    json!({ "Text": text, "LanguageCode": "en" })
}

// ---------------------------------------------------------------------------
// 1. DetectSyntax: the share the readings a token's evidence displaced leave it
// ---------------------------------------------------------------------------

/// What a token's evidence left for the reading the response names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Readings {
    /// One reading and no competitor: no word class but the reported one claims the
    /// word, or its Unicode categories decide the class on their own.
    Uncontested,
    /// A second reading the word really carries, which the position it stands in
    /// rules out.
    Displaced,
    /// A second reading the position only PREFERS against, which the word keeps here.
    Open,
}

/// `(case, document, the word to read, what its evidence left)`.
///
/// The rows differ along what the rule generalises over: how the token's class is
/// decided (a closed-class word, a Unicode category, a figure, the run of a name, a
/// relative clause, a copula's predicate, a nominal compound) and therefore which
/// readings its evidence displaced.
const TOKEN_CONFIDENCES: &[(&str, &str, &str, Readings)] = &[
    (
        "a word one word class claims",
        "The flight left.",
        "The",
        Readings::Uncontested,
    ),
    (
        "punctuation its Unicode category decides",
        "The flight left.",
        ".",
        Readings::Uncontested,
    ),
    (
        "a figure its Unicode category decides",
        "The invoice reads 4711 today.",
        "4711",
        Readings::Uncontested,
    ),
    (
        "a word standing inside a name",
        "The parcel went to Main Street yesterday.",
        "Main",
        Readings::Displaced,
    ),
    (
        "a relativizer standing for the noun its clause modifies",
        "The service that uses machine learning is new.",
        "that",
        Readings::Displaced,
    ),
    (
        "a copula standing as its clause's only verb",
        "The staff were rude.",
        "were",
        Readings::Displaced,
    ),
    (
        "the adjective a copula predicates of its subject",
        "The staff were rude.",
        "rude",
        Readings::Displaced,
    ),
    (
        "a gerund naming a thing inside a nominal compound",
        "The language processing service is new.",
        "processing",
        Readings::Open,
    ),
    (
        "a gerund heading a nominal compound",
        "Machine learning finds insights.",
        "learning",
        Readings::Open,
    ),
];

/// How close to 1 a token whose displaced reading the position RULES OUT is reported:
/// the reading keeps a hair of the confidence, so such a token stays far above any
/// threshold a caller gates a decision on while no longer being reported as a
/// certainty.
const SETTLED_FLOOR: f64 = 0.999;

/// Where a token whose second reading is still OPEN is reported: visibly below a
/// settled one — which is the difference a caller filtering on confidence reads — and
/// still a decided reading rather than a coin toss.
const OPEN_READING_CEILING: f64 = 0.99;

#[tokio::test]
async fn a_tokens_confidence_is_the_share_the_readings_it_displaced_leave_it() {
    let comprehend = Comprehend::new();
    let mut by_readings: Vec<(&str, Readings, f64)> = Vec::new();

    for (case, text, word, readings) in TOKEN_CONFIDENCES {
        let output = comprehend.ok("DetectSyntax", &document(text)).await;
        let tokens = output["SyntaxTokens"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected SyntaxTokens, got {output}"));
        let token = tokens
            .iter()
            .find(|token| token["Text"].as_str() == Some(*word))
            .unwrap_or_else(|| panic!("case {case:?}: no token {word:?} in {tokens:?}"));
        let score = token["PartOfSpeech"]["Score"].as_f64().unwrap_or(f64::NAN);
        assert!(
            score > 0.0 && score < 1.0,
            "case {case:?}: a confidence is reported inside (0, 1), got {score} in {token}"
        );
        match readings {
            // One reading, nothing to take a share of the confidence but the reading
            // nothing closes off: reported next to 1 at what the token's own characters
            // leave, and never at the certainty itself.
            Readings::Uncontested => assert!(
                score < 1.0 && score > SETTLED_FLOOR,
                "case {case:?}: nothing competes for {word:?}, so expected a confidence \
                 inside ({SETTLED_FLOOR}, 1), got {score} in {token}"
            ),
            // The word carries the displaced reading wherever else it stands, so it
            // keeps a hair of the confidence: the identification rests on the position,
            // and a caller reading the confidence can tell that it does.
            Readings::Displaced => assert!(
                score < 1.0 && score > SETTLED_FLOOR,
                "case {case:?}: the position settles {word:?} against a reading the word \
                 keeps, so expected a confidence inside ({SETTLED_FLOOR}, 1), got \
                 {score} in {token}"
            ),
            // Both readings stay open, so the one not reported keeps a visible share.
            Readings::Open => assert!(
                score > 0.9 && score < OPEN_READING_CEILING,
                "case {case:?}: {word:?} keeps a live second reading, so expected a \
                 confidence below {OPEN_READING_CEILING} and still a confident reading, \
                 got {score} in {token}"
            ),
        }
        by_readings.push((case, *readings, score));
    }

    let of = |wanted: Readings| -> Vec<(&str, f64)> {
        by_readings
            .iter()
            .filter(|(_, readings, _)| *readings == wanted)
            .map(|(case, _, score)| (*case, *score))
            .collect()
    };

    // The three kinds are ordered, which is what a caller filtering on confidence
    // reads: nothing competing above a displaced reading above one still open.
    for (settled_case, settled) in of(Readings::Displaced) {
        for (open_case, open) in of(Readings::Open) {
            assert!(
                settled > open,
                "case {settled_case:?} vs {open_case:?}: expected a settled reading \
                 above one the word keeps, got {settled} against {open}"
            );
        }
    }

    // No saturation: the tokens whose class their position settled do NOT come back as
    // one shared literal, because what each keeps is the weight of the reading THAT
    // token displaced over the weight of the reading reported for it.
    let settled = of(Readings::Displaced);
    let distinct = crate::batch_inference_calibration::distinct(settled.iter().map(|(_, s)| *s));
    assert!(
        distinct > 1,
        "expected the settled tokens to be reported from their own displaced readings, \
         got {distinct} distinct value(s) across {settled:?}"
    );
}

// ---------------------------------------------------------------------------
// 2. DetectTargetedSentiment: the confidence of the claim a group's links hold
// ---------------------------------------------------------------------------

/// One reported mention, as the members this suite reads of it.
#[derive(Debug, Clone)]
struct Mention {
    text: String,
    group: usize,
    /// Where in its group's `Mentions` list the mention stands. The list is in
    /// document order, so position 0 is the mention that opened the group.
    position: usize,
    group_score: f64,
}

/// Every mention of a `DetectTargetedSentiment` answer, with the group it belongs to.
async fn mentions(comprehend: &Comprehend, case: &str, text: &str) -> Vec<Mention> {
    let output = comprehend
        .ok("DetectTargetedSentiment", &document(text))
        .await;
    let characters: Vec<char> = text.chars().collect();
    let mut read = Vec::new();
    for (group, entity) in output["Entities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected Entities, got {output}"))
        .iter()
        .enumerate()
    {
        for (position, mention) in entity["Mentions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let begin = mention["BeginOffset"].as_u64().unwrap_or_default() as usize;
            let end = mention["EndOffset"].as_u64().unwrap_or_default() as usize;
            let slice: String = characters[begin.min(characters.len())..end.min(characters.len())]
                .iter()
                .collect();
            // Every mention is anchored to the span it describes: its Text is the
            // document's own characters between its own offsets.
            assert_eq!(
                mention["Text"].as_str(),
                Some(slice.as_str()),
                "case {case:?}: a mention's Text is the characters its offsets delimit, \
                 got {mention}"
            );
            let group_score = mention["GroupScore"].as_f64().unwrap_or(f64::NAN);
            assert!(
                group_score > 0.0 && group_score <= 1.0,
                "case {case:?}: expected a GroupScore in (0, 1], got {group_score} in \
                 {mention}"
            );
            read.push(Mention {
                text: mention["Text"].as_str().unwrap_or_default().to_string(),
                group,
                position,
                group_score,
            });
        }
    }
    read
}

/// `(case, document, the mention to read, how many mentions its group holds)`.
///
/// The rows differ along what the rule generalises over: whether the group holds one
/// mention or several, and what links the others to it (the same form again, a name
/// sharing one word with a longer one, a pronoun one sentence on, a pronoun three
/// sentences on, and a group resting on two links of different strength).
const GROUP_CLAIMS: &[(&str, &str, &str, usize)] = &[
    ("one mention", "Amazon refunded the fee.", "Amazon", 1),
    (
        "the same name written twice",
        "Amazon refunded the fee. Amazon apologised.",
        "Amazon",
        2,
    ),
    (
        "a surname joining a full name",
        "Alice Lennox filed it. Lennox signed it.",
        "Alice Lennox",
        2,
    ),
    (
        "a pronoun one sentence on",
        "Maria wrote the note. She shipped the parcel.",
        "Maria",
        2,
    ),
    (
        "a pronoun three sentences on",
        "Maria wrote the note. The build ran. The parcel arrived. She signed it.",
        "Maria",
        2,
    ),
    (
        "two links of different strength",
        "Alice Lennox filed it. Alice Lennox apologised. Lennox signed it.",
        "Alice Lennox",
        3,
    ),
];

#[tokio::test]
async fn a_mentions_group_confidence_is_the_claim_its_links_hold() {
    let comprehend = Comprehend::new();
    let mut opened: Vec<(&str, usize, f64)> = Vec::new();

    for (case, text, wanted, size) in GROUP_CLAIMS {
        let read = mentions(&comprehend, case, text).await;
        let mention = read
            .iter()
            .find(|mention| mention.text == *wanted && mention.position == 0)
            .unwrap_or_else(|| panic!("case {case:?}: no mention {wanted:?} in {read:?}"));
        let group: Vec<&Mention> = read
            .iter()
            .filter(|other| other.group == mention.group)
            .collect();
        assert_eq!(
            group.len(),
            *size,
            "case {case:?}: expected {size} mention(s) of {wanted:?}'s entity, got \
             {group:?}"
        );

        if *size == 1 {
            // A group of one claims that nothing else in the document mentions its
            // entity, which is a reading of the document and not an analytic truth —
            // the grouping's own rules are what found no link — so it is reported
            // below a certainty like every other confidence of this service.
            assert!(
                mention.group_score > 0.0 && mention.group_score < 1.0,
                "case {case:?}: a group of one claims that the document mentions its \
                 entity nowhere else, so expected a GroupScore inside (0, 1), got {}",
                mention.group_score
            );
            opened.push((case, *size, mention.group_score));
            continue;
        }

        // A group several mentions share rests on the links that put them there: the
        // mention that OPENED it is reported with that claim, which is only as good as
        // the weakest of those links.
        let weakest = group
            .iter()
            .filter(|other| other.position > 0)
            .map(|other| other.group_score)
            .fold(f64::INFINITY, f64::min);
        assert!(
            mention.group_score < 1.0,
            "case {case:?}: the group of {wanted:?} claims that {size} mentions name one \
             entity, so expected its opening mention below a certainty, got {} in \
             {group:?}",
            mention.group_score
        );
        assert!(
            (mention.group_score - weakest).abs() < 1e-9,
            "case {case:?}: expected the opening mention to carry the weakest link of \
             its group ({weakest}), got {} in {group:?}",
            mention.group_score
        );
        opened.push((case, *size, mention.group_score));
    }

    let score_of = |wanted: &str| -> f64 {
        opened
            .iter()
            .find(|(case, _, _)| *case == wanted)
            .map(|(_, _, score)| *score)
            .unwrap_or_else(|| panic!("no case {wanted:?} in {opened:?}"))
    };

    // The claim follows the links' OWN evidence, so the groups are ordered by what
    // holds them together rather than reported as one shared literal.
    for (stronger, weaker, why) in [
        (
            "the same name written twice",
            "a surname joining a full name",
            "an identical form agrees character for character, while a shared surname \
             leaves the given name unaccounted for",
        ),
        (
            "a pronoun one sentence on",
            "a pronoun three sentences on",
            "each further sentence between a pronoun and its antecedent leaves room for \
             another referent",
        ),
        (
            "the same name written twice",
            "two links of different strength",
            "a group holding a weaker link is a weaker claim, whichever of its mentions \
             is read",
        ),
    ] {
        assert!(
            score_of(stronger) > score_of(weaker),
            "case {stronger:?} vs {weaker:?}: {why}, so expected a higher GroupScore, \
             got {} against {}",
            score_of(stronger),
            score_of(weaker)
        );
    }
}
