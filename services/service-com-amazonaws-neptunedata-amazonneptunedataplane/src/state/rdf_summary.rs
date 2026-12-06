// SPDX-License-Identifier: CC0-1.0

//! The RDF graph summary a statistics generation run computes from the stored graph.
//!
//! "The RDF graph summary API returns a read-only list of classes and predicate keys, along
//! with counts of quads, subjects, and predicates" (`RDFGraphSummary`'s own documentation),
//! and every number in it is counted HERE, from [`PropertyGraph`] — the one copy of the
//! graph this engine holds — so what the RDF summary endpoint reports follows from what the
//! graph held when the run counted it. Like the property-graph summary beside it (see
//! [`super::graph_summary`]), a run is a SNAPSHOT: a write after it does not change the
//! summary that run produced, only what the next run computes.
//!
//! ## Reading the stored graph as RDF statements
//!
//! A bulk load of RDF writes its statements into this same store, and the reading it loads
//! them under (`::service_common::graph_bulk_load::take_statement`) is what says which
//! statements a stored element stands for:
//!
//! * a LITERAL object is a property of its subject, keyed by the statement's predicate — so
//!   one property set on one element is one statement whose predicate is the property key;
//! * `rdf:type` gives the subject a LABEL — so one label on one element is one statement
//!   whose predicate is [`RDF_TYPE_PREDICATE`] and whose object is the CLASS the label
//!   names;
//! * any other resource object JOINS two nodes — so one relationship is one statement whose
//!   predicate is the relationship's type.
//!
//! Counted that way: `numQuads` is how many statements the graph holds, `predicates` is each
//! distinct predicate with how many statements carry it, `numDistinctSubjects` is how many
//! elements are the subject of at least one statement, `classes` is the distinct classes the
//! `rdf:type` statements name, and a `subjectStructure` is one distinct SET of predicates
//! with the number of subjects that have it ("Number of occurrences of this specific
//! structure").
//!
//! Every list is in sorted order and every structure is keyed by a sorted set, so two reads
//! of one run report the same summary in the same order.

use std::collections::{BTreeMap, BTreeSet};

use super::PropertyGraph;

/// The predicate of the statement that gives a subject a class: `rdf:type`, written as the
/// IRI the RDF vocabulary defines it as, which is the IRI a load's `rdf:type` statements
/// carry (`::oxrdf::vocab::rdf::TYPE`).
pub const RDF_TYPE_PREDICATE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// One subject structure: how many subjects have it, and the predicates it is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectStructureCounts {
    /// "Number of occurrences of this specific structure."
    pub count: i64,
    /// "A list of predicates present in this specific structure", sorted.
    pub predicates: Vec<String>,
}

/// The whole RDF graph summary one generation run counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RdfSummaryCounts {
    /// How many distinct subjects the graph's statements have.
    pub num_distinct_subjects: i64,
    /// How many statements the graph holds.
    pub num_quads: i64,
    /// The distinct classes, sorted.
    pub classes: Vec<String>,
    /// Each distinct predicate with how many statements carry it, by predicate.
    pub predicates: Vec<(String, i64)>,
    /// One entry per distinct subject structure.
    pub subject_structures: Vec<SubjectStructureCounts>,
}

impl RdfSummaryCounts {
    /// How many distinct predicates the graph's statements use.
    #[must_use]
    pub fn num_distinct_predicates(&self) -> i64 {
        counted(self.predicates.len())
    }

    /// How many distinct classes the graph's statements name.
    #[must_use]
    pub fn num_classes(&self) -> i64 {
        counted(self.classes.len())
    }
}

/// Count the RDF summary of `graph`, the way a statistics generation run does.
///
/// ONE pass over the relationships and one over the nodes, each bounded by what the store
/// holds rather than by any request: the relationships are read first because the statements
/// they stand for belong to the subject they LEAVE, so they have to be collected by start
/// node before each subject's structure is formed.
#[must_use]
pub fn rdf_summary(graph: &PropertyGraph) -> RdfSummaryCounts {
    // The predicates of each subject, which is both what its structure is and what decides
    // whether it is the subject of any statement at all.
    let mut by_subject: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut predicates: BTreeMap<String, i64> = BTreeMap::new();
    let mut classes: BTreeSet<String> = BTreeSet::new();
    let mut quads: i64 = 0;

    for id in graph.relationship_ids() {
        let Some(relationship) = graph.relationship(&id) else {
            continue;
        };
        bump(&mut predicates, &relationship.rel_type);
        quads = quads.saturating_add(1);
        by_subject
            .entry(relationship.from_node.clone())
            .or_default()
            .insert(relationship.rel_type.clone());
    }

    for id in graph.node_ids() {
        let Some(node) = graph.node(&id) else {
            continue;
        };
        let carried = by_subject.entry(id.clone()).or_default();
        for key in node.properties.keys() {
            bump(&mut predicates, key);
            quads = quads.saturating_add(1);
            carried.insert(key.clone());
        }
        for label in &node.labels {
            classes.insert(label.clone());
            bump(&mut predicates, RDF_TYPE_PREDICATE);
            quads = quads.saturating_add(1);
            carried.insert(RDF_TYPE_PREDICATE.to_string());
        }
    }

    // A subject is one element that is the subject of at least one statement: an element
    // carrying no property, no class and no outgoing statement is named by the statements of
    // others, which makes it an object and not a subject.
    let mut structures: BTreeMap<Vec<String>, i64> = BTreeMap::new();
    let mut subjects: i64 = 0;
    for carried in by_subject.into_values() {
        if carried.is_empty() {
            continue;
        }
        subjects = subjects.saturating_add(1);
        *structures
            .entry(carried.into_iter().collect())
            .or_default() += 1;
    }

    RdfSummaryCounts {
        num_distinct_subjects: subjects,
        num_quads: quads,
        classes: classes.into_iter().collect(),
        predicates: predicates.into_iter().collect(),
        subject_structures: structures
            .into_iter()
            .map(|(predicates, count)| SubjectStructureCounts { count, predicates })
            .collect(),
    }
}

/// Count one more statement carrying `predicate`.
fn bump(counts: &mut BTreeMap<String, i64>, predicate: &str) {
    let seen = counts.entry(predicate.to_string()).or_default();
    *seen = seen.saturating_add(1);
}

/// A count as the modelled `Long` members report it. The graph's own ceilings keep every
/// count this engine can produce far inside the range, so the saturation below is
/// unreachable and is here so a count can never wrap.
fn counted(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
