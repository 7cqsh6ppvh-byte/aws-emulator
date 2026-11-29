// SPDX-License-Identifier: CC0-1.0

//! Full-text search over a vector index's searchable metadata keys: what a text search
//! configuration is, when its analyzer serves queries, and the BM25 relevance a query
//! text has against the metadata the index holds.
//!
//! A vector index makes a metadata key full-text searchable by carrying a text search
//! configuration for it (`MetadataConfiguration$textSearchConfigurations`, written by
//! CreateIndex and by UpdateMetadataConfiguration). The configuration names the key, the
//! language its analyzer uses — "if you don't specify a language, Amazon S3 Vectors uses
//! the default standard analyzer" — and the backfill status the service assigns:
//! `BUILDING` while "the analyzer is being backfilled and isn't yet serving queries", and
//! `ACTIVE` once "the analyzer is built and serving queries"
//! (`smithy_query(query="shape", shape="TextSearchConfiguration,AnalyzerStatus")`).
//!
//! The scoring is the real thing rather than a stand-in: the `bm25` crate's analyzer
//! (tokenizing, the published stop-word list and the Snowball stemmer for the configured
//! language) and its BM25 scorer, fitted to the metadata values the index itself holds,
//! so a term's weight falls with how many of this index's vectors carry it. Nothing here
//! reads the request's own text back out: a score is a number computed over stored state.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ::aws_smithy_types::Document;

use crate::ops::types::{Bm25Score, TextSearchConfiguration};

/// `AnalyzerStatus$ACTIVE`: "the analyzer is built and serving queries".
pub const ANALYZER_ACTIVE: &str = "ACTIVE";

/// `AnalyzerStatus$BUILDING`: "the analyzer is being backfilled and isn't yet serving
/// queries".
pub const ANALYZER_BUILDING: &str = "BUILDING";

/// How long an analyzer backfills before it serves queries: the span this emulator gives
/// a transition the clock owes, so a caller that queries straight after accepting an
/// update still sees `BUILDING` and the refusal that goes with it. AWS publishes no
/// backfill time.
pub const ANALYZER_BACKFILL: Duration = Duration::from_secs(3);

/// The greatest number of text search configurations ONE index carries, from the
/// `@length` of `MetadataConfiguration$textSearchConfigurations` (max 10).
pub const MAX_TEXT_SEARCH_CONFIGURATIONS: usize = 10;

/// The greatest length of ONE query text, from the `@length` of `QueryText$text`'s target
/// `QueryTextString` (1..1024) — `smithy_query(query="shape",
/// shape="QueryText,QueryTextString")`. With `QueryTextList` itself bounded at ten
/// entries, this is what bounds the TOKENS one query contributes to the scoring below:
/// the boundary validator refuses a longer text before the handler runs, so the only
/// request-derived factor of that work is capped by the model.
pub const MAX_QUERY_TEXT_BYTES: usize = 1024;

/// A stored full-text search configuration: the searchable key, the analyzer's language
/// and when that analyzer finishes backfilling.
#[derive(Debug, Clone)]
pub struct TextSearchRecord {
    /// The metadata key this configuration makes full-text searchable.
    pub metadata_key: String,
    /// The analyzer's language, as `LanguageCode` spells it, or `None` for the default
    /// standard analyzer.
    pub language: Option<String>,
    /// When the analyzer finishes its backfill and starts serving queries. Stored as an
    /// instant and compared against the clock, so nothing sleeps for it.
    pub active_at: Instant,
}

impl TextSearchRecord {
    /// A configuration accepted now: its analyzer backfills for [`ANALYZER_BACKFILL`]
    /// before it serves queries.
    pub fn accepted(metadata_key: String, language: Option<String>) -> Self {
        Self {
            metadata_key,
            language,
            active_at: Instant::now() + ANALYZER_BACKFILL,
        }
    }

    /// `ACTIVE` once the backfill this configuration owes is due, `BUILDING` until then.
    pub fn status(&self) -> &'static str {
        if Instant::now() >= self.active_at {
            ANALYZER_ACTIVE
        } else {
            ANALYZER_BUILDING
        }
    }

    /// This configuration as the modelled `TextSearchConfiguration` a read reports: the
    /// stored key and language, and the status the clock decides.
    pub fn view(&self) -> TextSearchConfiguration {
        TextSearchConfiguration {
            metadata_key: self.metadata_key.clone(),
            language: self.language.clone(),
            status: Some(self.status().to_string()),
        }
    }
}

/// The `ValidationException` message for an UpdateMetadataConfiguration that names
/// neither `add` nor `delete`, or both: the operation "adds or deletes text search
/// configurations on a vector index. Specify either add or delete, but not both." ONE
/// fixed sentence naming the rule, carrying no value from the request; the status (400)
/// and the error code (`ValidationException`) are the requirements either way.
pub const EXACTLY_ONE_UPDATE: &str =
    "Specify either add or delete, but not both, to update the metadata configuration";

/// The `ValidationException` message for a text search update of an index that is not in
/// `ENHANCED` mode: the operation documents that "the vector index must be in ENHANCED
/// mode". See [`EXACTLY_ONE_UPDATE`] for what is and is not a requirement in the text.
pub const ENHANCED_MODE_REQUIRED: &str =
    "The vector index must be in ENHANCED mode to have text search configurations";

/// The `ValidationException` message for an update that would leave the index carrying
/// more text search configurations than [`MAX_TEXT_SEARCH_CONFIGURATIONS`] — the bound
/// the model declares on the list — stated in the phrasing this service states a bound
/// in, with the bound itself and nothing from the request.
pub fn too_many_configurations() -> String {
    format!(
        "A vector index must have at most {MAX_TEXT_SEARCH_CONFIGURATIONS} text search \
         configurations"
    )
}

/// The `ValidationException` message for a query text naming a metadata key the index
/// does not make full-text searchable: the key is named, because it is the one thing the
/// caller has to change, and the rule is stated. See [`EXACTLY_ONE_UPDATE`].
pub fn key_not_searchable(metadata_key: &str) -> String {
    format!(
        "The metadata key {metadata_key} has no text search configuration on this vector \
         index"
    )
}

/// The `ValidationException` message for a query text naming a searchable key whose
/// analyzer is still backfilling: `BUILDING` means it "isn't yet serving queries", so the
/// query is refused rather than answered from half an index. See
/// [`EXACTLY_ONE_UPDATE`].
pub fn analyzer_building(metadata_key: &str) -> String {
    format!(
        "The text search configuration for metadata key {metadata_key} is {ANALYZER_BUILDING} \
         and isn't yet serving queries"
    )
}

/// The `ValidationException` message for a query that names neither a `queryVector` nor
/// `queryTexts`: this operation "returns matching vector keys from a vector index ranked
/// by vector similarity, full-text relevance, or both", so one of the two has to be
/// there, and the service states the one it was built around.
///
/// AWS's own sentence for a query with no subject, word for word: it names the
/// `queryVector` the query has to provide and nothing else, interpolating no value from
/// the request and naming no member path (which is why the body carries no `fieldList`).
/// See [`EXACTLY_ONE_UPDATE`] for what is and is not a requirement in the text.
pub const QUERY_SUBJECT_REQUIRED: &str = "Query must provide a queryVector";

/// The `fieldList` path a refusal about a query text names: the input member as the model
/// spells it, which is how this service names a member a handler's own rule is about.
pub const QUERY_TEXTS_PATH: &str = "queryTexts";

/// The configuration for `metadata_key`, or `None` when the index does not make that key
/// full-text searchable.
pub fn configuration<'records>(
    records: &'records [TextSearchRecord],
    metadata_key: &str,
) -> Option<&'records TextSearchRecord> {
    records
        .iter()
        .find(|record| record.metadata_key == metadata_key)
}

/// Make `metadata_key` searchable with `language`, replacing whatever configuration the
/// index carried for that key.
///
/// One configuration per key: the key is what a query names and what a delete names, so
/// a second configuration for it would be unreachable. Replacing one restarts the
/// backfill, because the analyzer the new language selects has not read the index's
/// metadata yet.
pub fn upsert(records: &mut Vec<TextSearchRecord>, metadata_key: String, language: Option<String>) {
    records.retain(|record| record.metadata_key != metadata_key);
    records.push(TextSearchRecord::accepted(metadata_key, language));
}

/// Stop making `metadata_key` searchable. A key the index does not make searchable is
/// already in that state, so there is nothing to report back.
pub fn remove(records: &mut Vec<TextSearchRecord>, metadata_key: &str) {
    records.retain(|record| record.metadata_key != metadata_key);
}

/// The searchable text one vector carries under `metadata_key`.
///
/// A metadata document is JSON, so the value under a searchable key is text only when it
/// IS a string; a vector whose metadata has no such value carries nothing to match and
/// scores zero rather than being an error — an index's vectors are not required to all
/// carry the same keys.
pub fn searchable_text(metadata: &Document, metadata_key: &str) -> String {
    match metadata {
        Document::Object(members) => match members.get(metadata_key) {
            Some(Document::String(text)) => text.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The BM25 relevance of each document to `query`, in the order the documents were given.
///
/// The BM25 relevance of each document to `queries`, in the order the documents were
/// given: each document's score is the sum over the query texts, which is what a search
/// on one metadata key with several texts matches on.
///
/// `documents` are the searchable values of ONE metadata key across the index's vectors,
/// which is the corpus the inverse document frequency is fitted to: the same query text
/// scores differently against the same value in a different index, exactly as BM25
/// defines it. The analyzer is the one `language` selects, or the crate's default when
/// the language is absent or has no analyzer of its own.
///
/// The corpus is analyzed ONCE per call whatever `queries` holds — the analyzer is fitted
/// and every document embedded before the first query text is scored — so a query naming
/// one key several times costs one analysis of that key's corpus, not one per text.
///
/// The work one call does is bounded on every factor, and by the model or the store
/// rather than by the request's own size: the corpus is the index's own candidate pool,
/// at most [`super::MAX_VECTORS_PER_INDEX`] + [`super::MAX_TOMBSTONES_PER_INDEX`]
/// documents, each a value out of one vector's metadata and so bounded by
/// [`super::metadata_budget::MAX_TOTAL_METADATA_BYTES`]; `queries` holds at most the ten
/// texts `QueryTextList` admits (`@length` 1..10), each of at most
/// [`MAX_QUERY_TEXT_BYTES`] characters, both refused by the boundary validator before the
/// handler runs; and a query calls this once per metadata key it names, of which an index
/// makes at most [`MAX_TEXT_SEARCH_CONFIGURATIONS`] searchable — a query text naming an
/// unconfigured key is refused before any corpus is built. Nothing here recurses and
/// nothing is indexed by a value from the request.
pub fn relevance(language: Option<&str>, documents: &[String], queries: &[&str]) -> Vec<f32> {
    if documents.is_empty() || queries.is_empty() {
        return vec![0.0; documents.len()];
    }
    let embedder: ::bm25::Embedder = match analyzer_language(language) {
        Some(language) => {
            let corpus: Vec<&str> = documents.iter().map(String::as_str).collect();
            ::bm25::EmbedderBuilder::with_fit_to_corpus(language, &corpus).build()
        }
        None => ::bm25::EmbedderBuilder::with_avgdl(average_length(documents)).build(),
    };
    let mut scorer = ::bm25::Scorer::<usize>::new();
    for (id, document) in documents.iter().enumerate() {
        scorer.upsert(&id, embedder.embed(document));
    }
    let embedded: Vec<::bm25::Embedding> = queries.iter().map(|query| embedder.embed(query)).collect();
    (0..documents.len())
        .map(|id| {
            embedded
                .iter()
                .map(|query| scorer.score(&id, query).unwrap_or(0.0))
                .sum()
        })
        .collect()
}

/// The average token count of a corpus, which BM25 normalizes a document's length
/// against. Measured over the corpus itself, the way the fitted analyzer measures it.
fn average_length(documents: &[String]) -> f32 {
    let tokens: usize = documents
        .iter()
        .map(|document| document.split_whitespace().count().max(1))
        .sum();
    let count = u32::try_from(documents.len()).unwrap_or(u32::MAX).max(1);
    tokens as f32 / count as f32
}

/// The analyzer the model's `LanguageCode` selects, or `None` where the analyzer crate
/// ships no stop-word list and stemmer for that language — in which case the default
/// standard analyzer is what tokenizes, as it does for a configuration that names no
/// language at all.
fn analyzer_language(language: Option<&str>) -> Option<::bm25::Language> {
    match language? {
        "de" => Some(::bm25::Language::German),
        "en" => Some(::bm25::Language::English),
        "es" => Some(::bm25::Language::Spanish),
        "fr" => Some(::bm25::Language::French),
        "it" => Some(::bm25::Language::Italian),
        "nl" => Some(::bm25::Language::Dutch),
        "pt" => Some(::bm25::Language::Portuguese),
        // `ja`, `ko` and `zh` are `LanguageCode` values the model accepts and the
        // analyzer crate has no language of its own for.
        _ => None,
    }
}

/// How a hybrid query's two rankings are combined: reciprocal rank fusion, whose
/// constant softens the top ranks' dominance. AWS publishes no fusion formula, so this
/// is the standard one rather than a recovered one; what matters for a caller is that a
/// vector ranked well by EITHER side is reported.
const FUSION_RANK_CONSTANT: f32 = 60.0;

/// One candidate's scores: its BM25 relevance per searchable key queried, and the
/// vector distance when the query named a vector.
#[derive(Debug, Clone, Default)]
pub struct CandidateScores {
    /// BM25 relevance by searchable metadata key, in the key's own order so the reported
    /// list is stable.
    pub bm25: BTreeMap<String, f32>,
    /// The distance to the query vector, when the query named one.
    pub vector_distance: Option<f32>,
    /// The score the candidates are ranked by, greatest first.
    pub fused: f32,
}

impl CandidateScores {
    /// This candidate's scores as the modelled `QueryScores` the output carries.
    ///
    /// `bm25Scores` and `fused` are reported only for a query that named texts: a query
    /// ranked by vector similarity alone has no relevance and nothing to fuse, so its
    /// scores are the distance it was ranked by.
    pub fn view(&self) -> crate::ops::types::QueryScores {
        crate::ops::types::QueryScores {
            fused: (!self.bm25.is_empty()).then_some(self.fused),
            bm25_scores: (!self.bm25.is_empty()).then(|| {
                self.bm25
                    .iter()
                    .map(|(metadata_key, score)| Bm25Score {
                        metadata_key: metadata_key.clone(),
                        score: *score,
                    })
                    .collect()
            }),
            vector_distance: self.vector_distance,
        }
    }
}

/// The score every candidate is ranked by, from the rankings the query asked for.
///
/// `distances` is the vector distance per candidate when the query named a vector, and
/// `relevances` is one BM25 score list per searchable key queried. A query that named
/// only texts is ranked by relevance alone — the sum over its keys, which is what a
/// multi-key text search matches on. A query that named both is ranked by reciprocal
/// rank fusion over the vector ranking and each key's relevance ranking, so neither
/// side's scale decides the order.
pub fn fuse(
    distances: Option<&[f32]>,
    relevances: &BTreeMap<String, Vec<f32>>,
    candidates: usize,
) -> Vec<CandidateScores> {
    let mut scored: Vec<CandidateScores> = (0..candidates)
        .map(|candidate| CandidateScores {
            bm25: relevances
                .iter()
                .map(|(key, scores)| {
                    (
                        key.clone(),
                        scores.get(candidate).copied().unwrap_or_default(),
                    )
                })
                .collect(),
            vector_distance: distances.and_then(|distances| distances.get(candidate).copied()),
            fused: 0.0,
        })
        .collect();

    match distances {
        // Relevance alone: the sum over the keys queried.
        None => {
            for candidate in &mut scored {
                candidate.fused = candidate.bm25.values().sum();
            }
        }
        // A vector alone: the distance is the ranking, and there is nothing to fuse it
        // with.
        Some(_) if relevances.is_empty() => {}
        // Both rankings: reciprocal rank fusion over each of them.
        Some(distances) => {
            for (candidate, reciprocal) in reciprocal_ranks(distances, Order::Ascending)
                .into_iter()
                .enumerate()
            {
                if let Some(scores) = scored.get_mut(candidate) {
                    scores.fused += reciprocal;
                }
            }
            for scores in relevances.values() {
                for (candidate, reciprocal) in reciprocal_ranks(scores, Order::Descending)
                    .into_iter()
                    .enumerate()
                {
                    if let Some(candidate) = scored.get_mut(candidate) {
                        candidate.fused += reciprocal;
                    }
                }
            }
        }
    }
    scored
}

/// Which end of a score list ranks first.
#[derive(Debug, Clone, Copy)]
enum Order {
    /// Smaller first — a distance.
    Ascending,
    /// Greater first — a relevance.
    Descending,
}

/// `1 / (k + rank)` per candidate, with rank counted from one in `order`.
fn reciprocal_ranks(scores: &[f32], order: Order) -> Vec<f32> {
    let mut positions: Vec<usize> = (0..scores.len()).collect();
    positions.sort_by(|left, right| {
        let (left_score, right_score) = (scores[*left], scores[*right]);
        match order {
            Order::Ascending => left_score.total_cmp(&right_score),
            Order::Descending => right_score.total_cmp(&left_score),
        }
        .then_with(|| left.cmp(right))
    });
    let mut reciprocals = vec![0.0; scores.len()];
    for (rank, candidate) in positions.into_iter().enumerate() {
        reciprocals[candidate] = 1.0 / (FUSION_RANK_CONSTANT + rank as f32 + 1.0);
    }
    reciprocals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document carrying a query's term scores above one that does not, and a term
    /// every document carries weighs less than a rare one — the inverse document
    /// frequency BM25 is fitted to the corpus for.
    #[test]
    fn relevance_ranks_a_matching_document_over_one_that_does_not() {
        let documents = vec![
            "a quiet novel about sailing".to_string(),
            "a novel about dragons".to_string(),
            "a cookbook".to_string(),
        ];
        let scores = relevance(Some("en"), &documents, &["sailing"]);
        assert!(
            scores[0] > scores[1] && scores[1] >= 0.0 && scores[2] >= 0.0,
            "case \"rare term\": expected the document carrying it to score highest, got {scores:?}"
        );
        let common = relevance(Some("en"), &documents, &["novel"]);
        assert!(
            common[0] > 0.0 && common[2] == 0.0,
            "case \"shared term\": expected the documents carrying it to score and the one \
             without it to score zero, got {common:?}"
        );
        assert!(
            common[0] < scores[0],
            "case \"term in two documents of three\": expected a lower score than a term in \
             one of three, got {common:?} against {scores:?}"
        );
    }

    /// The analyzer folds a term's inflected forms together when the configuration names
    /// a language with a stemmer, so a query for the stem matches the inflected text.
    #[test]
    fn the_configured_language_stems_a_query_term() {
        let documents = vec!["sailing boats".to_string(), "a cookbook".to_string()];
        let stemmed = relevance(Some("en"), &documents, &["sail"]);
        assert!(
            stemmed[0] > 0.0,
            "case \"en\": expected the stemmer to fold `sailing` and `sail` together, got \
             {stemmed:?}"
        );
    }

    /// Several query texts on ONE key are summed per document, over one analysis of that
    /// key's corpus: a document carrying both terms outscores one carrying either, and a
    /// query naming no text at all scores nothing.
    #[test]
    fn several_query_texts_on_one_key_are_summed_per_document() {
        let documents = vec![
            "sailing dragons".to_string(),
            "sailing boats".to_string(),
            "a cookbook".to_string(),
        ];
        let both = relevance(Some("en"), &documents, &["sailing", "dragons"]);
        let one = relevance(Some("en"), &documents, &["sailing"]);
        assert!(
            both[0] > both[1] && both[0] > one[0] && both[2] == 0.0,
            "case \"two texts\": expected the document carrying both to outscore the rest, \
             got {both:?} against {one:?}"
        );
        assert_eq!(
            relevance(Some("en"), &documents, &[]),
            vec![0.0; documents.len()],
            "case \"no text\": expected one zero per document"
        );
    }

    /// A configuration's status is the one the clock decides: `BUILDING` until the
    /// backfill is due, `ACTIVE` from then on.
    #[test]
    fn a_configurations_status_is_decided_by_the_clock() {
        let building = TextSearchRecord::accepted("title".to_string(), Some("en".to_string()));
        assert_eq!(
            building.status(),
            ANALYZER_BUILDING,
            "case \"accepted now\": expected the backfill status"
        );
        let active = TextSearchRecord {
            metadata_key: "title".to_string(),
            language: None,
            active_at: Instant::now() - Duration::from_millis(1),
        };
        assert_eq!(
            active.status(),
            ANALYZER_ACTIVE,
            "case \"backfill due\": expected the serving status"
        );
    }

    /// Fusing relevance alone ranks by the sum over the keys queried; fusing both
    /// rankings reports a candidate ranked first by either side above one ranked second
    /// by both.
    #[test]
    fn fusion_ranks_a_candidate_ranked_first_by_either_side() {
        let relevances: BTreeMap<String, Vec<f32>> =
            BTreeMap::from([("title".to_string(), vec![0.0, 4.0, 1.0])]);
        let text_only = fuse(None, &relevances, 3);
        assert!(
            text_only[1].fused > text_only[2].fused && text_only[0].fused == 0.0,
            "case \"texts only\": expected the relevance order, got {:?}",
            text_only.iter().map(|scores| scores.fused).collect::<Vec<_>>()
        );

        // Candidate 0 is nearest by distance and last by relevance; candidate 1 is the
        // other way round; candidate 2 is second on both.
        let hybrid = fuse(Some(&[0.1, 0.9, 0.5]), &relevances, 3);
        assert!(
            hybrid[0].fused > hybrid[2].fused && hybrid[1].fused > hybrid[2].fused,
            "case \"both\": expected a first place on either side to outrank two seconds, got {:?}",
            hybrid.iter().map(|scores| scores.fused).collect::<Vec<_>>()
        );
        assert_eq!(
            hybrid[0].vector_distance,
            Some(0.1),
            "case \"both\": expected the candidate's own distance to be carried"
        );
    }
}
