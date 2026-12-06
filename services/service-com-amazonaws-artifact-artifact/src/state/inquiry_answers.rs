// SPDX-License-Identifier: CC0-1.0

//! The ANSWER one compliance-inquiry query carries: the `response` this service produced
//! for it and the `citations` that support that response.
//!
//! A compliance inquiry asks a question about compliance, and an answer to one has to be
//! quoted from material a reader can go and check. So the answer to a query is RETRIEVED
//! from the published compliance material this service holds
//! ([`super::compliance_sources`]): the published documents whose text carries the query's
//! terms are the sources, the passages of those documents the terms were found in are what
//! each source contributes, and the response is those passages, each under the source it was
//! read out of. Every citation therefore names one published document by the locator it is
//! published at and quotes a passage that document really publishes, so following the link
//! leads to the material the passage was quoted from.
//!
//! The retrieval itself is the workspace's ONE free-text search over stored documents
//! ([`::service_common::document_text_search`]), the same one the other services that
//! answer a caller's query out of their own records use: a document matches when its text
//! carries a term of the query, and it scores the share of the query's distinct terms it
//! carries. Nothing here ranks in its own way.
//!
//! A query the corpus has nothing bearing on gets NO answer — the `response` and `citations`
//! members stay absent rather than carrying a passage no term was found in.

use super::*;

use ::service_common::document_text_search::{
    match_document, query_terms, DocumentFields, SearchableText, WindowBounds,
};

use crate::ops::types::Citation;

/// The most PASSAGES one answer cites.
///
/// A bound on the answer, so one answer carries a readable handful of passages rather than a
/// quotation of every published passage that happens to share a word with the query. The
/// passages kept are those of the best-scoring sources, so raising it only appends weaker
/// matches.
///
/// AWS publishes no quota for it, so the depth is the one its own answers are observed to
/// carry: a recorded answer of this API cites four passages, which is also what it takes for
/// an answer to reach a SECOND published document once the best-matching one has contributed
/// three passages of its own.
pub const ANSWER_CITATION_CAPACITY: usize = 4;

/// The most distinct terms one query is retrieved on.
///
/// A bound this emulator owns: the scan costs the PRODUCT of the query's terms and the
/// corpus's own text, so it is the terms that have to be bounded — the text member carrying
/// a query is `@length(max: 2048)` and an inquiry submits up to
/// [`QUERIES_PER_INQUIRY_CEILING`] of them, so one request's work is bounded by this number
/// times those two. A query naming more terms than this is answered on the ones it names
/// first; no compliance question written by hand comes close.
pub const ANSWER_QUERY_TERMS: usize = 64;

/// The window bounds the shared matcher is handed.
///
/// A citation quotes the whole published passage its terms were found in — a passage is one
/// statement the source makes, and a window cut into the middle of one would quote the
/// source as saying something it does not — so no window of a passage is reported and what
/// these bound is only the span collection the matcher does while it scores.
const MATCH_BOUNDS: WindowBounds = WindowBounds {
    max_chars: QUERY_TEXT_LIMIT,
    lead_chars: 0,
    max_spans: 1,
};

/// `text` as a `LongStringAttribute` member of this service can carry it, or `None` when
/// nothing reportable remains of it.
///
/// Every such member — `QuerySummary$query`, `QuerySummary$response`,
/// `Citation$sourceContent` — is `@length(min: 1, max: 2048)` with `@pattern ^[^<>]*$`, so
/// the characters that pattern excludes are dropped and the text is clipped to the modelled
/// maximum. ONE rule for the shape, so no member of it is ever reported outside what the
/// model declares.
pub fn reportable_long_text(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .filter(|character| *character != '<' && *character != '>')
        .take(QUERY_TEXT_LIMIT)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// One source an answer cites: the passage, the document it was read out of, and where that
/// document is published.
///
/// All three members of the modelled `Citation` are STORED here, the link included, and all
/// three are read off ONE published source ([`super::ComplianceSource`]) when the answer is
/// produced: a citation's `sourceLink` locates the source its `sourceLabel` names and its
/// `sourceContent` quotes, which is a property of that source and of no read of it — so
/// every reader and every projection of the citation reports the same triple.
///
/// A cited source is IDENTIFIED BY THE LOCATOR IT IS PUBLISHED AT: a document AWS publishes
/// about its compliance posture is named by the URL it is published under, so that locator is
/// what both the citation's label and its link carry, and a reader can tell two citations of
/// two sources apart by either member.
#[derive(Debug, Clone)]
pub struct QueryCitation {
    /// The TITLE the quoted document is published under.
    ///
    /// Not a member of the modelled `Citation`: it is what the RESPONSE states this
    /// passage under ([`compose_response`]) — "each under the source it was read out of" is
    /// prose a reader reads, so it names the document as its publisher titles it, while the
    /// citation beside it identifies the same document by the locator it is published at.
    pub source_title: String,
    /// "Label identifying the compliance source" — the locator the cited document is
    /// published at, which is how a published document is identified
    /// ([`super::ComplianceSource::link`]). The same value [`Self::source_link`] carries,
    /// because the two members name one source and this is the handle it is published under.
    pub source_label: String,
    /// "Content text from the compliance source" — the passage of that document the query's
    /// terms were found in, as the document publishes it.
    pub source_content: String,
    /// "Link to the compliance source" — the locator the document the passage was read out
    /// of is published at ([`super::ComplianceSource::link`]).
    pub source_link: String,
}

impl QueryCitation {
    /// This source as the modelled `Citation` a reader of the query reports.
    pub fn to_citation(&self) -> Citation {
        Citation {
            source_label: Some(self.source_label.clone()),
            source_content: Some(self.source_content.clone()),
            source_link: Some(self.source_link.clone()),
        }
    }

    /// This source as the EXPORTED document reports it — the same triple the modelled
    /// `Citation` carries ([`Self::to_citation`]), rendered in the document's own JSON.
    ///
    /// Built from that one projection rather than beside it, so the label, the quoted
    /// passage and the link that locates them are emitted in ONE place: the query listing
    /// and the exported document cannot disagree about a citation, and a link can never be
    /// paired with another source's passage.
    pub fn to_document_entry(&self) -> ::serde_json::Value {
        let citation = self.to_citation();
        ::serde_json::json!({
            "sourceLabel": citation.source_label,
            "sourceContent": citation.source_content,
            "sourceLink": citation.source_link,
        })
    }
}

/// What the service produced for one query: the response, and the sources it was drawn
/// from.
///
/// INVARIANT: `citations` is never empty — the response IS the cited passages, so an answer
/// with nothing to cite is no answer at all and is never built
/// ([`answer_from_sources`] answers `None` for it).
#[derive(Debug, Clone)]
pub struct QueryAnswer {
    /// "Generated response to the query" — the cited passages, each under the source it was
    /// read out of.
    pub response: String,
    /// "Supporting citations for the response", best-matching source first.
    pub citations: Vec<QueryCitation>,
}

impl QueryAnswer {
    /// The modelled `citations` list a reader of the query reports — the stored sources,
    /// each through the one citation projection ([`QueryCitation::to_citation`]).
    pub fn reported_citations(&self) -> Vec<Citation> {
        self.citations
            .iter()
            .map(|citation| citation.to_citation())
            .collect()
    }
}

/// The published compliance material as the retrieval reads it: one searchable record per
/// published source, carrying its passages.
///
/// Built from the corpus once per submission so the scan runs WITHOUT holding the state lock
/// — the corpus is service-owned and never written, so a copy of it cannot go stale, and one
/// caller's retrieval cannot hold up another's call while it runs.
#[derive(Debug, Clone)]
pub struct AnswerCorpus {
    sources: Vec<CorpusSource>,
}

/// One searchable published source: how it is titled and classified, where it is published,
/// the passages it publishes, and its whole published text — which is what decides whether
/// the DOCUMENT bears on a query at all.
#[derive(Debug, Clone)]
struct CorpusSource {
    /// The title the document is published under, searched beside its subject and its
    /// passages so a query naming the document finds it.
    title: String,
    /// Where the document is published, which a citation of it carries as its link.
    link: String,
    /// What the document is about, as its publisher presents it.
    subject: String,
    /// The passages it publishes, in the document's own order.
    passages: Vec<String>,
    /// Those passages as one text, so a source is scored on everything it publishes rather
    /// than on whichever passage is read first.
    text: String,
}

impl AnswerCorpus {
    /// The published compliance material this service answers out of
    /// ([`super::published_compliance_sources`]).
    ///
    /// A source publishing no passage has nothing to quote, so it contributes no record and
    /// is never cited.
    pub fn published() -> Self {
        Self {
            sources: super::published_compliance_sources()
                .into_iter()
                .filter(|source| !source.passages.is_empty())
                .map(|source| CorpusSource {
                    text: source.passages.join(" "),
                    title: source.title,
                    link: source.link,
                    subject: source.subject,
                    passages: source.passages,
                })
                .collect(),
        }
    }
}

impl CorpusSource {
    /// The passages of this source a citation of it quotes, in the order the document states
    /// them.
    ///
    /// The passages the query's terms were FOUND IN, because those are the statements that
    /// bear on it. A source whose match is in its title or its subject rather than in any
    /// one passage contributes its opening passage — the beginning of a document is what
    /// there is to show when the matched text is not in a passage, which is the rule the
    /// shared matcher states for its own excerpts.
    fn cited_passages(&self, terms: &[String]) -> Vec<QueryCitation> {
        let matched: Vec<&String> = self
            .passages
            .iter()
            .filter(|passage| SearchableText::new(passage).carried(terms) > 0)
            .collect();
        let quoted: Vec<&String> = if matched.is_empty() {
            self.passages.iter().take(1).collect()
        } else {
            matched
        };
        quoted
            .into_iter()
            .filter_map(|passage| {
                // A passage carrying nothing the member can report is not cited: there is no
                // text to quote, and none is invented for it.
                reportable_long_text(passage).map(|source_content| QueryCitation {
                    source_title: self.title.clone(),
                    // A published document is identified by the locator it is published at,
                    // so that locator is the handle this citation NAMES its source with as
                    // well as the one it links to.
                    source_label: self.link.clone(),
                    source_content,
                    // The locator of the source the passage was READ OUT OF, taken off that
                    // same record here, where the triple is assembled: a citation's three
                    // members all describe one source, so none of them is left to be
                    // manufactured by whoever later reports it.
                    source_link: self.link.clone(),
                })
            })
            .collect()
    }
}

/// The answer this service produces for `query` out of the published `corpus`, or `None`
/// when it holds nothing bearing on the query.
///
/// The one place a compliance answer of this service is produced, so a query's response and
/// its citations can never disagree: the citations ARE what the response is made of.
///
/// The sources that matched are ranked by the share of the query's distinct terms the whole
/// published document carries, with the corpus's own order breaking a tie so two equally
/// good sources are cited in one stable order rather than in whichever order they were
/// scanned. Each source then contributes the passages the terms were found in, in the order
/// it states them, until the answer has cited [`ANSWER_CITATION_CAPACITY`] passages — so an
/// answer may quote one source several times, which is what a question answered by one
/// published document looks like.
///
/// DETERMINISTIC in the corpus and the query text: the corpus is service-owned and never
/// written, so the answer to one query is the same whenever it is produced, which is what
/// lets it be produced once, when the query is submitted, and reported when the clock has
/// made that query's processing due ([`super::InquiryQuery::reported_answer`]).
pub fn answer_from_sources(query: &str, corpus: &AnswerCorpus) -> Option<QueryAnswer> {
    // Bounded BEFORE any work proportional to it runs: each term is read against every
    // searched character of every published source, so the scan costs their product.
    let mut terms = query_terms(query);
    terms.truncate(ANSWER_QUERY_TERMS);
    let mut ranked: Vec<(f64, usize, Vec<QueryCitation>)> = Vec::new();
    for (position, source) in corpus.sources.iter().enumerate() {
        let Some(hit) = match_document(
            DocumentFields {
                name: &source.subject,
                title: &source.title,
                body: Some(&source.text),
            },
            &terms,
            MATCH_BOUNDS,
        ) else {
            continue;
        };
        ranked.push((hit.score, position, source.cited_passages(&terms)));
    }
    ranked.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
    });
    let mut citations: Vec<QueryCitation> = ranked
        .into_iter()
        .flat_map(|(_, _, cited)| cited)
        .take(ANSWER_CITATION_CAPACITY)
        .collect();
    // Composed first: a source whose passage does not fit the response is dropped from the
    // citation list too, so the two always agree ([`compose_response`]).
    let response = compose_response(&mut citations)?;
    Some(QueryAnswer {
        response,
        citations,
    })
}

/// The response the cited `citations` make up: each passage under the source it was read
/// out of — the title that document is published under
/// ([`QueryCitation::source_title`]) — best-matching source first, inside the bounds of the
/// member that reports it ([`reportable_long_text`]).
///
/// Composed one source at a time, and a source whose passage does not FIT in what remains
/// is dropped from the answer altogether — so the response and the citation list cannot
/// disagree about what was quoted, whatever the window and the capacity above are set to.
///
/// `None` when no source fits at all, which is what makes an answer with nothing to cite no
/// answer: the response is the quoted sources, so there is no text for it without them.
fn compose_response(citations: &mut Vec<QueryCitation>) -> Option<String> {
    let mut composed = String::new();
    citations.retain(|citation| {
        let separator = if composed.is_empty() { "" } else { " " };
        let quoted = format!(
            "{separator}{title}: {content}",
            title = citation.source_title,
            content = citation.source_content
        );
        // The ceiling is on CHARACTERS, as the member's `@length` is.
        if composed.chars().count() + quoted.chars().count() > QUERY_TEXT_LIMIT {
            return false;
        }
        composed.push_str(&quoted);
        true
    });
    reportable_long_text(&composed)
}
