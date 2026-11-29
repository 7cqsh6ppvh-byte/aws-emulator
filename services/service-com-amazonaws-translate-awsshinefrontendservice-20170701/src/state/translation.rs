// SPDX-License-Identifier: CC0-1.0

//! The translation stage every translate surface of this service answers from:
//! the one place the text a served translation carries is decided.
//!
//! NO TRANSLATION MODEL RUNS IN THIS EMULATOR, and nothing here pretends
//! otherwise. The translated text is the notice in
//! [`EMULATED_TRANSLATION_FLOOR`], which says in so many words that nothing was
//! translated, extended with the facts of the request that was served and with
//! the only translation this emulator can really do: the terms of the custom
//! terminology the caller imported and this request named. It is never text
//! synthesised to look like a translation — not the request's own words answered
//! back, not output derived from a digest or a built-in word list — so a client
//! reading a translation can always tell that no translation happened.
//!
//! `TranslateText`, `TranslateDocument` and the batch data plane all answer from
//! [`emulated_translation`], so one text is answered the same way whether it
//! arrives as text, inside a document, or as a document of a batch job.
//! Everything AROUND the text is real and computed from the request that was
//! served: which terminology resolved, which of its terms occur in the text, the
//! markup the text is carried in, the resolved source language, the settings the
//! request asked for and the sizes.

use std::cell::Cell;
use std::collections::BTreeMap;

use super::{MAX_APPLIED_TERMS, MAX_TERM_TEXT_CHARS};
use crate::ops::types::TranslationSettings;

/// The sentence a translation always says, so no answer of this service can be
/// read as the output of a translation model.
///
/// A ceiling on the answer is a ceiling, not a target, so a translation is
/// composed to FIT it: this sentence is the part that is always said, and
/// [`emulated_translation`] appends the further clauses that still fit.
pub const EMULATED_TRANSLATION_FLOOR: &str = "No translation model runs in this emulator.";

/// How many bytes one scan may COMPARE against the stored terms, per REQUEST.
///
/// At each word start the scan attempts the stored terms that can begin there,
/// and one attempt costs at most that term's own length — so the work is the
/// product of the text's length, how many terms begin with the byte at a
/// position, and how long those terms are. Bounding each factor on its own
/// leaves that product free: a terminology whose terms all share a long prefix
/// with the request's text would make one request compare for far longer than
/// the answer it produces. This bounds the product. The allowance is held by the
/// [`Transform`], which one request builds once, so a document made of many text
/// nodes compares no more than the same text in a single node — the scan of a
/// segment that meets the bound stops where it stops and reports it, and the
/// calling operation refuses. The bound is this emulator's own, and it is far
/// above what a terminology of the documented size costs over text of the
/// documented size.
pub const MAX_MATCH_COMPARISON_BYTES: usize = 64 * 1024 * 1024;

/// The terms of one request's custom terminology, indexed by the byte a match
/// can begin at, with the comparison allowance that request has left.
///
/// Built once per request and applied to every text segment of it, so the work
/// one request can ask for is bounded whatever it splits its text across.
pub struct Transform<'t> {
    by_first_byte: BTreeMap<u8, Vec<(&'t str, &'t str)>>,
    /// What is left of [`MAX_MATCH_COMPARISON_BYTES`] for this request.
    comparable: Cell<usize>,
}

impl<'t> Transform<'t> {
    /// The transform for one request: the `(source text, target text)` pairs the
    /// terminology it named provides for its language pair, longest source
    /// first, so a phrase wins over a word inside it.
    pub fn new(terminology: &'t [(String, String)]) -> Self {
        // Which terms can begin at a given byte, each list in the order the
        // caller sorted the terms in (longest source first), so the first
        // candidate that matches here is the same one the whole table would
        // have yielded. A term with no source text indexes under no byte, which
        // is the term that could never match.
        let mut by_first_byte: BTreeMap<u8, Vec<(&'t str, &'t str)>> = BTreeMap::new();
        for (source, target) in terminology {
            if let Some(first) = source.as_bytes().first() {
                by_first_byte
                    .entry(*first)
                    .or_default()
                    .push((source.as_str(), target.as_str()));
            }
        }
        Self {
            by_first_byte,
            comparable: Cell::new(MAX_MATCH_COMPARISON_BYTES),
        }
    }

    /// Whether this request named a terminology that provides any term at all
    /// for its pair.
    pub fn is_empty(&self) -> bool {
        self.by_first_byte.is_empty()
    }

    /// The terms that occur in `text` as whole words, in the order they first
    /// occur, and whether the request's comparison allowance ran out before the
    /// scan reached the end of the text.
    ///
    /// A term matches only at a word boundary, so a terminology for `hello` does
    /// not match the middle of `othello`, and a multi-word phrase matches as a
    /// phrase. The scan is a single left-to-right pass: a term can only match
    /// where its first byte does, so a position attempts the terms indexed under
    /// the byte it is at rather than the whole table, and the bytes those
    /// attempts compare are charged against [`MAX_MATCH_COMPARISON_BYTES`] for
    /// the whole request.
    ///
    /// At most [`MAX_APPLIED_TERMS`] terms are reported: "A maximum of 250 terms
    /// will be returned, and the specific terms applied will be the first 250
    /// terms in the source text".
    pub fn applied_terms(&self, text: &str) -> (Vec<(&'t str, &'t str)>, bool) {
        let mut applied: Vec<(&'t str, &'t str)> = Vec::new();
        let mut remaining = text;
        let mut previous: Option<char> = None;

        while !remaining.is_empty() {
            let at_word_start = previous.is_none_or(|character| !character.is_alphanumeric());
            let candidates = remaining
                .as_bytes()
                .first()
                .filter(|_| at_word_start)
                .and_then(|first| self.by_first_byte.get(first));
            let mut matched = None;
            for (source, target) in candidates.into_iter().flatten().copied() {
                // One attempt costs at most the term's own length, and it is
                // charged BEFORE the attempt is made, so the comparison work of
                // one request is bounded whatever the stored terms look like.
                let cost = source.len().min(remaining.len());
                if self.comparable.get() < cost {
                    return (applied, true);
                }
                self.comparable.set(self.comparable.get() - cost);
                let Some(tail) = remaining.strip_prefix(source) else {
                    continue;
                };
                let ends_word = tail
                    .chars()
                    .next()
                    .is_none_or(|character| !character.is_alphanumeric());
                if ends_word {
                    matched = Some((source, target));
                    break;
                }
            }

            match matched {
                Some((source, target)) => {
                    if !applied.iter().any(|(seen, _)| *seen == source)
                        && applied.len() < MAX_APPLIED_TERMS
                    {
                        applied.push((source, target));
                    }
                    previous = source.chars().next_back();
                    remaining = remaining.get(source.len()..).unwrap_or_default();
                }
                None => {
                    let Some(character) = remaining.chars().next() else {
                        break;
                    };
                    previous = Some(character);
                    remaining = remaining.get(character.len_utf8()..).unwrap_or_default();
                }
            }
        }

        (applied, false)
    }
}

/// One answered translation: the text served, and whether it did not fit what
/// the answer can carry.
#[derive(Debug, Clone)]
pub struct EmulatedTranslation {
    /// The translated text. Never the request's own text echoed back as if
    /// translated.
    pub text: String,
    /// `true` when a clause of the notice did not fit `budget`: the calling
    /// operation answers its own modelled size refusal rather than a translation
    /// that says less than it should.
    pub overflowed: bool,
}

/// `Brevity`'s one value (`smithy_query shape=Brevity`).
pub const BREVITY_ON: &str = "ON";

/// The text one translation answers with: the notice that no model translated
/// anything, then the facts of the request that was served, then the terms of
/// the custom terminology that really do translate part of this text.
///
/// `source` is the text that was to be translated — its SIZE is a fact of the
/// request and is stated, its words are not answered back. `terminology` is the
/// name of the resource this request named, and `applied` its terms that occur
/// in `source` ([`Transform::applied_terms`]); those terms are the one real
/// translation this emulator holds, so they are stated as the translations they
/// are and reported in `AppliedTerminologies` by the calling operation.
///
/// `Brevity` "reduces the length of the translation output", so a request that
/// asks for it is answered with the floor alone; the other settings are facts of
/// the request and are stated, which is what makes `AppliedSettings` report
/// settings the answer really differs by.
///
/// `budget` is how many characters the answer may still carry: a clause that
/// does not fit is left out and reported through
/// [`EmulatedTranslation::overflowed`], which the calling operation refuses, so
/// no answer is ever quietly shortened.
pub fn emulated_translation(
    source_language_code: &str,
    target_language_code: &str,
    settings: Option<&TranslationSettings>,
    source: &str,
    terminology: Option<&str>,
    applied: &[(&str, &str)],
    budget: usize,
) -> EmulatedTranslation {
    let mut text = String::new();
    let mut overflowed = false;
    // The characters already said, carried rather than recounted: a long answer
    // is composed of many clauses, and re-counting the whole of it per clause
    // would cost the square of its length.
    let mut said = 0usize;
    let mut push = |clause: &str| {
        if overflowed {
            return;
        }
        let clause_characters = clause.chars().count();
        if said + clause_characters > budget {
            overflowed = true;
            return;
        }
        text.push_str(clause);
        said += clause_characters;
    };

    push(EMULATED_TRANSLATION_FLOOR);
    if settings
        .and_then(|settings| settings.brevity.as_deref())
        .is_some_and(|brevity| brevity == BREVITY_ON)
    {
        // The shortest answer there is, which is what a request asking for a
        // shorter translation output gets.
        return EmulatedTranslation { text, overflowed };
    }

    push(&format!(
        " The {} character(s) of {source_language_code} text this request carried were not \
         translated into {target_language_code}.",
        source.chars().count()
    ));
    for (setting, value) in [
        ("formality", settings.and_then(|s| s.formality.as_deref())),
        ("profanity", settings.and_then(|s| s.profanity.as_deref())),
    ] {
        if let Some(value) = value {
            push(&format!(" The request asked for {setting} {value}."));
        }
    }
    if let Some(name) = terminology.filter(|_| !applied.is_empty()) {
        push(&format!(
            " The custom terminology {name} translates {} term(s) of this text:",
            applied.len()
        ));
        for (from, into) in applied {
            // A term's text is bounded by the length a term may carry, so one
            // clause is bounded too; the budget above bounds how many of them
            // the answer carries.
            debug_assert!(from.chars().count() <= MAX_TERM_TEXT_CHARS);
            push(&format!(" {from} -> {into};"));
        }
    }

    EmulatedTranslation { text, overflowed }
}
