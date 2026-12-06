// SPDX-License-Identifier: CC0-1.0

//! RELEVANCE: the `_score` each hit of a search carries, and the order those scores put the
//! hits in.
//!
//! A search answers the documents a query selected MOST RELEVANT FIRST, and how relevant one
//! document is to one clause is the engine's default similarity, BM25:
//!
//! ```text
//! score(field:term, document) = (k1 + 1) * idf(term) * tf(term, document)
//!      idf(term) = ln(1 + (N - n + 0.5) / (n + 0.5))
//!       tf(t, d) = freq / (freq + k1 * (1 - b + b * dl / avgdl))
//! ```
//!
//! so a term FEW documents hold (a low `n`, a high idf) outweighs one nearly all of them hold,
//! a document repeating a term scores higher than one carrying it once, and a short field
//! scores higher than a long one carrying the same term — the three factors of the formula.
//! The corpus numbers it reads (`N`, `n`, `avgdl`) are the INDEX's own
//! ([`Statistics::of`]), counted over the documents a search of that index sees, so the score
//! is computed from the state the domain holds and from nothing else.
//!
//! Clauses that state no term of their own score CONSTANTLY: an `exists`, a `range`, an
//! `ids`, a `prefix`, a `match_all`. A `knn` is the one clause whose score is a DISTANCE —
//! the nearest neighbour scores highest ([`VECTOR_SCORE`]) — which is what orders a vector
//! search. A composition sums what its selecting clauses contribute, which is how a document
//! matching two clauses of a `should` outranks one matching a single clause.
//!
//! `explain` reports exactly this arithmetic, factor by factor and term by term
//! ([`Scored::explanation`]), so a caller can see the numbers the order was taken on rather
//! than being told a score.

use std::collections::{BTreeMap, BTreeSet};

use ::serde_json::{json, Value};

use crate::state::index_refresh::Searchable;

use super::{indexed_terms, vector_at, Selector, Terms};

/// BM25's `k1`: how fast a term's contribution saturates as a document repeats it — the
/// engine's own default for the similarity.
const K1: f64 = 1.2;

/// BM25's `b`: how much a field's length counts against it — the same default.
const B: f64 = 0.75;

/// The weight a clause that states no term of its own contributes to a document it selects:
/// such a clause either holds or does not, so every document it selects is equally relevant
/// to it.
const CONSTANT_SCORE: f64 = 1.0;

/// The mapping parameter a field names the similarity its terms are weighed by, and the one
/// value of it that weighs them WITHOUT the corpus: "boolean — a simple boolean similarity,
/// which is used when full-text ranking is not needed and the score should only be based on
/// whether the query terms match or not", so a matching document scores the clause's boost
/// and nothing about the index's documents changes it.
pub(super) const SIMILARITY: &str = "similarity";
const BOOLEAN_SIMILARITY: &str = "boolean";

/// How many fields one request may gather statistics for, which is the breadth of the pass
/// that gathers them: the emulator's own bound, the same kind the clause ceiling is, so the
/// work one request causes is a product of constants rather than of the fields a query names.
const MAX_SCORED_FIELDS: usize = 64;

/// How many distinct terms one request may gather a document frequency for.
///
/// The emulator's OWN bound, for the same reason: every one of them is counted over every
/// document of the index, so this is what keeps that pass the documents times a constant.
const MAX_SCORED_TERMS: usize = 1_024;

/// What ONE index's documents are scored against: the corpus numbers BM25 reads, and whether
/// the request asked for the arithmetic to be reported.
#[derive(Debug, Clone, Default)]
pub(super) struct Scoring {
    statistics: Statistics,
    /// Whether the request asked each hit to carry the arithmetic its score came from, which
    /// is the only thing that makes this build an explanation at all.
    explain: bool,
}

/// The corpus numbers one index's own documents give the formula, per FIELD and per TERM.
#[derive(Debug, Clone, Default)]
pub(super) struct Statistics {
    /// The field -> how many of the index's documents hold a term at it, and how many terms
    /// they hold between them: `N` and what `avgdl` is computed from.
    fields: BTreeMap<String, Corpus>,
    /// The field and term -> how many documents hold that term: `n`.
    frequencies: BTreeMap<(String, String), usize>,
}

/// One field's corpus: the documents holding it, and the terms they hold.
#[derive(Debug, Clone, Copy, Default)]
struct Corpus {
    documents: usize,
    terms: usize,
}

/// What one document scored, and the arithmetic it came from where the request asked for it.
#[derive(Debug, Clone)]
pub(super) struct Scored {
    /// The `_score` the hit carries.
    pub(super) value: f64,
    /// The `_explanation` it carries, for a request that asked `explain`.
    pub(super) explanation: Option<Value>,
}

impl Scoring {
    /// The scoring one index's documents are read under, for the query `select` — or `None`
    /// where the query needs no corpus at all: a query whose clauses all score CONSTANTLY (a
    /// `match_all`, a `range`, an `exists`, a `prefix`) weighs every document it selects
    /// alike, so there is nothing to count and nothing to rank.
    ///
    /// The statistics pass visits the documents a SEARCH of the index sees — the view its
    /// last refresh published — because those are the documents the query is answered from,
    /// and reads each scored field's terms through that index's own chains, which is the same
    /// reading the match itself takes.
    pub(super) fn of<'d>(
        select: &Selector,
        terms: &Terms<'_>,
        documents: impl Iterator<Item = Searchable<'d>>,
        explain: bool,
    ) -> Option<Self> {
        let mut asked: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        asked_terms(select, terms, &mut asked);
        // A request that asked for the ARITHMETIC is answered with it whatever its clauses
        // weigh, so the reading is performed for one of those too.
        if asked.is_empty() && select.knn_neighbours().is_none() && !explain {
            return None;
        }
        Some(Self {
            statistics: Statistics::of(terms, documents, &asked),
            explain,
        })
    }

    /// What the document `source` scores against `select`, which the caller has already found
    /// the query SELECTS: the weights of the clauses that select it, summed.
    ///
    /// `ordinal` is the position the scan reached the document at, which the explanation names
    /// the document by the way the engine's own does.
    pub(super) fn scored(
        &self,
        select: &Selector,
        id: &str,
        source: &Value,
        terms: &Terms<'_>,
        ordinal: usize,
    ) -> Scored {
        let mut details: Vec<Value> = Vec::new();
        let value = self.weight(select, id, source, terms, ordinal, &mut details);
        let explanation = self.explain.then(|| match details.len() {
            // One contribution IS the explanation; several are summed, which is how the
            // engine reports a composition.
            1 => details.first().cloned().unwrap_or(Value::Null),
            _ => json!({
                "value": value,
                "description": "sum of:",
                "details": details,
            }),
        });
        Scored { value, explanation }
    }

    /// What one clause of the query contributes to the document's score, with the arithmetic
    /// of each contribution appended to `details` for a request that asked for it.
    fn weight(
        &self,
        select: &Selector,
        id: &str,
        source: &Value,
        terms: &Terms<'_>,
        ordinal: usize,
        details: &mut Vec<Value>,
    ) -> f64 {
        match select {
            // A clause that states no term of its own holds or does not: every document it
            // selects is equally relevant to it. A `nested` is weighed that way too: what it
            // states is that ONE sub-document of a field satisfies the clause under it, and
            // the terms of that sub-document are not the document's own.
            Selector::All
            | Selector::Exists { .. }
            | Selector::Range { .. }
            | Selector::Ids(_)
            | Selector::Prefix { .. }
            | Selector::Nested { .. }
            | Selector::AnyField { .. } => {
                if !select.matches(id, source, terms) {
                    return 0.0;
                }
                self.constant(select, details);
                CONSTANT_SCORE
            }
            Selector::Equals { field, values } => {
                self.terms_weight(field, values, source, terms, ordinal, details)
            }
            Selector::Analyzed { field, text, .. } => {
                if !select.matches(id, source, terms) {
                    return 0.0;
                }
                let wanted: Vec<String> = match terms.query(field, text) {
                    Some(analyzed) => analyzed.to_vec(),
                    None => vec![text.clone()],
                };
                self.terms_weight(field, &wanted, source, terms, ordinal, details)
            }
            // The nearer the vector the document holds, the higher it scores: that is what
            // orders a vector search, and what `k` then keeps the nearest of.
            Selector::Knn { field, vector, .. } => {
                let Some(held) = vector_at(terms, source, field) else {
                    return 0.0;
                };
                if held.len() != vector.len() {
                    return 0.0;
                }
                let score = vector_score(&held, vector);
                if self.explain {
                    details.push(json!({
                        "value": score,
                        "description": format!(
                            "{field}:knn, computed as 1 / (1 + l2squared(query, document))"
                        ),
                    }));
                }
                score
            }
            // A composition contributes what its SELECTING clauses contribute: every clause
            // of an `all`, since the document satisfies all of them, and each clause of an
            // `any` that selects it — so a document matching two of them outranks one
            // matching one.
            Selector::All_(clauses) | Selector::Any(clauses) => clauses
                .iter()
                .map(|clause| self.weight(clause, id, source, terms, ordinal, details))
                .sum(),
            // A document is selected by NOT carrying what these ask, so they measure nothing
            // about it.
            Selector::None_(_) => 0.0,
        }
    }

    /// What the terms `wanted` of `field` contribute to the document's score: BM25's weight
    /// for each of them the document carries.
    fn terms_weight(
        &self,
        field: &str,
        wanted: &[String],
        source: &Value,
        terms: &Terms<'_>,
        ordinal: usize,
        details: &mut Vec<Value>,
    ) -> f64 {
        let held = indexed_terms(terms, source, field);
        if held.is_empty() {
            return 0.0;
        }
        let whole = terms.holds_whole_values(field);
        // WHICH similarity weighs this field's terms is the field's own mapping's business,
        // read once per clause rather than per term.
        let boolean = terms.similarity(field) == Some(BOOLEAN_SIMILARITY);
        let mut score = 0.0;
        for term in wanted {
            let frequency = held.iter().filter(|held| *held == term).count();
            if frequency == 0 {
                continue;
            }
            let weight = self.term_weight(field, term, frequency, held.len(), whole, boolean);
            score += weight.value;
            if self.explain {
                details.push(weight.explained(field, term, ordinal, frequency));
            }
        }
        score
    }

    /// BM25's weight for one term of one field in one document: the three factors the formula
    /// multiplies, each read off the index's own corpus.
    ///
    /// A field the index holds its values WHOLE for (a keyword, a number, a date) indexes no
    /// length — "norms" are off for such a field — so its length factor is the corpus average
    /// and what remains is the term's own idf, which is what makes two documents carrying one
    /// exact term equally relevant to it.
    ///
    /// A field whose mapping asks for the BOOLEAN similarity is weighed without the corpus at
    /// all: every document carrying the term scores the clause's boost, which is what that
    /// similarity is for.
    fn term_weight(
        &self,
        field: &str,
        term: &str,
        frequency: usize,
        length: usize,
        whole: bool,
        boolean: bool,
    ) -> Weight {
        if boolean {
            return Weight {
                value: CONSTANT_SCORE,
                boolean: true,
                ..Weight::default()
            };
        }
        let corpus = self.statistics.fields.get(field).copied().unwrap_or_default();
        #[allow(clippy::cast_precision_loss)]
        let total = corpus.documents as f64;
        #[allow(clippy::cast_precision_loss)]
        let holding = self
            .statistics
            .frequencies
            .get(&(field.to_string(), term.to_string()))
            .copied()
            .unwrap_or(0) as f64;
        let idf = (1.0 + (total - holding + 0.5) / (holding + 0.5)).ln();
        #[allow(clippy::cast_precision_loss)]
        let average = if corpus.documents == 0 {
            0.0
        } else {
            corpus.terms as f64 / total
        };
        #[allow(clippy::cast_precision_loss)]
        let field_length = if whole { average } else { length as f64 };
        #[allow(clippy::cast_precision_loss)]
        let frequency = frequency as f64;
        let normalised = if average > 0.0 {
            frequency / (frequency + K1 * (1.0 - B + B * field_length / average))
        } else {
            frequency / (frequency + K1)
        };
        Weight {
            value: (K1 + 1.0) * idf * normalised,
            idf,
            normalised,
            documents: total,
            holding,
            length: field_length,
            average,
            boolean: false,
        }
    }

    /// The arithmetic of a clause that scores every document it selects alike, for a request
    /// that asked for it.
    fn constant(&self, select: &Selector, details: &mut Vec<Value>) {
        if !self.explain {
            return;
        }
        details.push(json!({
            "value": CONSTANT_SCORE,
            "description": format!("{} matched, product of:", clause_name(select)),
            "details": [
                { "value": CONSTANT_SCORE, "description": "boost" },
                { "value": CONSTANT_SCORE, "description": "queryNorm" },
            ],
        }));
    }
}

/// The weight one term contributed, with every factor it was computed from — which is what an
/// `explain` reports and what the score is the sum of.
#[derive(Debug, Clone, Copy, Default)]
struct Weight {
    value: f64,
    idf: f64,
    normalised: f64,
    documents: f64,
    holding: f64,
    length: f64,
    average: f64,
    /// Whether the field's own mapping asked for the BOOLEAN similarity, which weighs a
    /// matching document by the clause's boost and reads no corpus number at all.
    boolean: bool,
}

impl Weight {
    /// This weight as an `explain` reports it: the formula's own factors, each naming what it
    /// was computed from, in the order the formula multiplies them.
    fn explained(self, field: &str, term: &str, ordinal: usize, frequency: usize) -> Value {
        let described =
            format!("weight({field}:{term} in {ordinal}) [PerFieldSimilarity], result of:");
        if self.boolean {
            return json!({
                "value": self.value,
                "description": described,
                "details": [{ "value": self.value, "description": "boost" }],
            });
        }
        json!({
            "value": self.value,
            "description": described,
            "details": [{
                "value": self.value,
                "description": format!(
                    "score(freq={frequency}.0), computed as boost * idf * tf from:"
                ),
                "details": [
                    { "value": K1 + 1.0, "description": "boost" },
                    {
                        "value": self.idf,
                        "description":
                            "idf, computed as log(1 + (N - n + 0.5) / (n + 0.5)) from:",
                        "details": [
                            {
                                "value": self.holding,
                                "description": "n, number of documents containing term",
                            },
                            {
                                "value": self.documents,
                                "description": "N, total number of documents with field",
                            },
                        ],
                    },
                    {
                        "value": self.normalised,
                        "description":
                            "tf, computed as freq / (freq + k1 * (1 - b + b * dl / avgdl)) \
                             from:",
                        "details": [
                            { "value": frequency, "description": "freq, occurrences of term within document" },
                            { "value": K1, "description": "k1, term saturation parameter" },
                            { "value": B, "description": "b, length normalization parameter" },
                            { "value": self.length, "description": "dl, length of field" },
                            { "value": self.average, "description": "avgdl, average length of field" },
                        ],
                    },
                ],
            }],
        })
    }
}

impl Statistics {
    /// The corpus numbers the documents `documents` give the terms `asked` asks about.
    ///
    /// ONE pass over those documents, reading each asked-about field's terms through the
    /// index's own chains: what it counts is how many documents hold the field at all (`N`),
    /// how many terms they hold between them (`avgdl`) and how many hold each asked-about
    /// term (`n`).
    fn of<'d>(
        terms: &Terms<'_>,
        documents: impl Iterator<Item = Searchable<'d>>,
        asked: &BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        let mut statistics = Self::default();
        if asked.is_empty() {
            return statistics;
        }
        for document in documents {
            for (field, wanted) in asked {
                let held = indexed_terms(terms, document.source, field);
                if held.is_empty() {
                    continue;
                }
                let corpus = statistics.fields.entry(field.clone()).or_default();
                corpus.documents = corpus.documents.saturating_add(1);
                corpus.terms = corpus.terms.saturating_add(held.len());
                for term in wanted {
                    if held.iter().any(|held| held == term) {
                        *statistics
                            .frequencies
                            .entry((field.clone(), term.clone()))
                            .or_default() += 1;
                    }
                }
            }
        }
        statistics
    }
}

/// The terms the query `select` asks of each field, which are the ones a document frequency
/// is counted for.
///
/// A clause asking an ANALYZED question contributes the terms its text produces through the
/// field's own search chain — the terms the match itself compares — and one asking for a
/// value whole contributes that value. A clause stating no term contributes none, because its
/// weight reads no corpus number.
fn asked_terms(
    select: &Selector,
    terms: &Terms<'_>,
    into: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if into.len() > MAX_SCORED_FIELDS {
        return;
    }
    match select {
        Selector::Equals { field, values } => {
            let asked = into.entry(field.clone()).or_default();
            for value in values.iter().take(MAX_SCORED_TERMS) {
                asked.insert(value.clone());
            }
        }
        Selector::Analyzed { field, text, .. } => {
            let analyzed: Vec<String> = match terms.query(field, text) {
                Some(analyzed) => analyzed.to_vec(),
                None => vec![text.clone()],
            };
            let asked = into.entry(field.clone()).or_default();
            for term in analyzed.into_iter().take(MAX_SCORED_TERMS) {
                asked.insert(term);
            }
        }
        Selector::All_(clauses) | Selector::None_(clauses) | Selector::Any(clauses) => {
            for clause in clauses {
                asked_terms(clause, terms, into);
            }
        }
        _ => {}
    }
}

/// How a document's vector `held` scores against the vector `wanted` a `knn` carries: the
/// engine's own score for the default `l2` space, where the score falls as the squared
/// euclidean distance between the two grows, so the NEAREST neighbour scores highest and no
/// score is negative.
fn vector_score(held: &[f64], wanted: &[f64]) -> f64 {
    let distance: f64 = held
        .iter()
        .zip(wanted)
        .map(|(held, wanted)| (held - wanted) * (held - wanted))
        .sum();
    VECTOR_SCORE / (VECTOR_SCORE + distance)
}

/// The score a document whose vector IS the one asked for carries, which is also the
/// numerator of every other document's: `1 / (1 + distance)` is the `l2` space's own score.
const VECTOR_SCORE: f64 = 1.0;

/// The name an `explain` gives a clause that scores constantly, which is the clause the query
/// wrote.
fn clause_name(select: &Selector) -> String {
    match select {
        Selector::All => "*:*".to_string(),
        Selector::Exists { field } => format!("FieldExistsQuery [field={field}]"),
        Selector::Range { field, .. } => format!("{field}:range"),
        Selector::Prefix { field, text, .. } => format!("{field}:{text}*"),
        Selector::Ids(ids) => format!("_id:{}", ids.join(" ")),
        // Every other clause states a term and is explained by its own arithmetic
        // ([`Weight::explained`]) rather than here.
        _ => "ConstantScore".to_string(),
    }
}
