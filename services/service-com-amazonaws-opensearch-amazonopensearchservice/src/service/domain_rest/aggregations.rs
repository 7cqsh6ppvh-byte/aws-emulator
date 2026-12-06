// SPDX-License-Identifier: CC0-1.0

//! The AGGREGATIONS section of a `_search` body: the summaries a request asks OVER the
//! documents its query selected, rather than the hits themselves.
//!
//! An aggregation reads a field's PER-DOCUMENT VALUES — the same values a sort key orders by
//! and a `term` clause compares against ([`Terms::held`]) — once per document the scan
//! selects, so what it reports is computed from the documents the caller's query really
//! matched and from nothing else. That is also what makes it answer the FIELD-LEVEL SECURITY
//! in force: the scan is handed each document as the caller may SEE it, so a field hidden
//! from that caller holds no value to aggregate and contributes to no bucket and no metric —
//! reading a field by aggregating it is reading it.
//!
//! Reading a field's per-document values is also what an aggregation CANNOT do on a field the
//! index holds none for — an analyzed `text` field with `fielddata` left off, whose values are
//! only the terms of its analysis. Such a field can bucket and measure nothing, so an
//! aggregation naming one is REFUSED ([`Aggregations::without_doc_values`]) exactly as a sort
//! key naming one is: an empty `buckets` array means "the selected documents hold no such
//! value", and answering it for a field that could not be read at all would report nothing
//! where the engine reports a failure. A MULTI-FIELD of that same field — the `keyword`
//! sub-field a mapping adds for exactly this purpose — does hold them, and reads the values of
//! the field above it, which is what makes the usual "full-text search plus exact aggregation
//! on one field" mapping work.
//!
//! The aggregations served are the ones this engine can compute over those values: the
//! `terms` buckets, the single-value metrics `value_count`, `min`, `max`, `sum` and `avg`, and
//! the multi-value `stats`, which reports all five of them over one reading.
//! A request naming any other type is REFUSED, rather than answered with a section it did not
//! ask for or with one silently left out.
//!
//! A BUCKET aggregation may carry an `aggs` section of its own, and those sub-aggregations are
//! computed over the documents that fell in each bucket — a bucket is a subset of the
//! documents the query selected, so the sub-aggregations of one are the same reading of that
//! subset, reported inside the bucket beside its `doc_count`. A METRIC opens no bucket and so
//! has no subset to aggregate over, which is why one carrying sub-aggregations is refused.
//!
//! The members of an aggregation body that name no TYPE are those two spellings of that
//! section and the caller's own `meta` annotation, which the engine stores with the
//! aggregation and answers back verbatim — so the "exactly one type" the engine requires is
//! counted over the members that are left, and a `terms` carrying sub-aggregations names one
//! type rather than two. A bucket aggregation also reports its buckets in the ORDER the
//! request asks for ([`Order`]): the bucket's own count or key, or the single value one of its
//! sub-aggregations computed over the bucket's documents.
//!
//! Every factor of the work one request causes is bounded, and so is their PRODUCT: how many
//! aggregations one request may name ([`MAX_AGGREGATIONS`]), how deep they may nest
//! ([`MAX_AGGREGATION_DEPTH`]), how many buckets ONE REQUEST may open over all of them together
//! ([`MAX_BUCKETS`]), how many per-document VALUES one request may read into them, at every
//! level ([`MAX_VALUES_READ`]), and how many bytes of ANNOTATION one request may carry
//! ([`MAX_META_BYTES`]) — so neither the body a caller wrote, nor the documents the
//! domain holds, nor the way the body nests one inside another can make one request unbounded.

use std::collections::BTreeMap;
use std::sync::Arc;

use ::serde_json::{json, Map, Value};
use aws_smithy_runtime_api::http::Response as RtResponse;

use crate::state::analysis::{IndexAnalysis, NESTED_TYPE};

use super::{error, scalar_text, sub_documents, Terms, PARSING_EXCEPTION};

/// How many aggregations one request may name.
///
/// The emulator's OWN bound, like the one on a query's clauses: every aggregation reads every
/// document the scan selects, so this is what keeps that work the documents selected rather
/// than their product with a count the request chose.
const MAX_AGGREGATIONS: usize = 32;

/// How many buckets ONE REQUEST may open, over every aggregation it names and every level
/// they nest.
///
/// The engine's own `search.max_buckets` is the bound of this kind — the buckets of the whole
/// response, which is why it is counted across the request rather than per aggregation; this
/// is the value this cluster holds it at, because every bucket lives in this process's heap
/// until the response is rendered. Counting them together is also what keeps a nested section
/// bounded: without it, each level would multiply the level above it.
const MAX_BUCKETS: usize = 1_000;

/// How deep one aggregations section may nest.
///
/// The emulator's OWN bound, beside the two above: a sub-aggregation is read into every bucket
/// its parent opens, so the depth is what the section's shape multiplies, and a body past this
/// is refused while it is being read rather than walked.
const MAX_AGGREGATION_DEPTH: usize = 8;

/// How many bytes of `meta` ANNOTATION one request may carry, over every aggregation it names
/// and every level they nest.
///
/// The emulator's OWN bound, and the one that bounds the PRODUCT of the annotation and the
/// buckets: an annotation is caller-supplied content answered back verbatim, and a
/// sub-aggregation's annotation is answered back inside EVERY bucket its parent reports — so
/// without a budget over the whole request, one annotation the size of a request body would be
/// echoed once per bucket a request may open ([`MAX_BUCKETS`]) and a small request would answer
/// with a very large body. Charged across the request as the section is read ([`one`]) and
/// checked BEFORE the annotation is retained, so nothing past it is held and what one request's
/// annotations can add to its answer is the product of two constants. Held once per aggregation
/// and shared by every bucket's copy of it ([`Requested::meta`]), so the buckets a request
/// opens multiply no annotation in this process's heap either. Sized well above any annotation
/// a client labels a chart or a report with, and far below what the echoing could otherwise
/// reach.
const MAX_META_BYTES: usize = 4 * 1024;

/// How many per-document VALUES one request may read into its aggregations, over every
/// aggregation and every level they nest.
///
/// The emulator's OWN bound, and the one that bounds the PRODUCT the three above leave open: a
/// bucket's sub-aggregations read each document of that bucket again, so without a budget over
/// the whole reading a body nesting one aggregation inside another would multiply the values
/// each level walks by the values of the level above it — a number the caller's body and the
/// documents the domain holds choose together. Charged per value read at EVERY level and
/// checked before those values are walked ([`Requested::consider`]), so nothing past it is read
/// whatever shape the section has; a request that reaches it is refused rather than answered
/// from a reading that stopped halfway.
///
/// Sized well above what a plain section reads — a scan of every document one domain may hold
/// ([`super::MAX_DOCUMENTS_VISITED`]) with a handful of values at each — and far below what the
/// nesting could otherwise reach, because each value read costs this process a value clone and
/// a rendering of its text.
const MAX_VALUES_READ: usize = 10_000_000;

/// How many buckets a `terms` aggregation REPORTS when the request names no `size`, which is
/// that aggregation's own documented default.
const DEFAULT_TERMS_SIZE: usize = 10;

/// The two members a search names its aggregations under, which are the two spellings the
/// engine takes.
const AGGS: [&str; 2] = ["aggs", "aggregations"];

/// The member an aggregation carries the CALLER's own annotation under, which the engine
/// stores with the aggregation and answers back verbatim beside what it computed.
const META: &str = "meta";

/// The member every aggregation below names the field it reads under.
const FIELD: &str = "field";

/// The member a `terms` aggregation names how many buckets it wants under.
const SIZE: &str = "size";

/// The member a `terms` aggregation names the order it reports its buckets in under.
const ORDER: &str = "order";

/// The two order paths that name the bucket itself rather than one of its
/// sub-aggregations: how many documents fell in it, and the value it buckets.
const ORDER_COUNT: &str = "_count";
const ORDER_KEY: &str = "_key";

/// The two directions an order may be taken in, as a request spells them.
const ASCENDING: &str = "asc";
const DESCENDING: &str = "desc";

/// What one aggregation computes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// `terms`: "a multi-bucket aggregation where each bucket is a unique value for the
    /// field it is run on", reporting the `size` most frequent of them in the order the
    /// request asked for.
    Terms { size: usize, order: Order },
    /// `value_count`: how many values the selected documents hold for the field.
    Count,
    /// The single-value metrics over those values.
    Min,
    Max,
    Sum,
    Avg,
    /// `stats`: "a multi-value metric aggregation" reporting the count, the minimum, the
    /// maximum, the average and the sum of the field's values in ONE section — the same
    /// reading the single-value metrics take, reported together.
    Stats,
    /// `nested`: "a special single bucket aggregation that enables aggregating nested
    /// documents" — the sub-documents of the `nested` field at this path
    /// ([`sub_documents`]), which its own section is computed over and whose number is its
    /// `doc_count`.
    Nested { path: String },
}

/// WHICH reading a `terms` aggregation orders its buckets by, and in which direction.
///
/// "The order of the buckets can be customized by setting the `order` parameter": the
/// default is the documented one — the most frequent bucket first — and a request may order
/// by the bucket's own key instead, or by the single value one of that aggregation's own
/// sub-aggregations computed over the bucket's documents.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Order {
    /// `_count`: how many documents fell in the bucket.
    Count(Direction),
    /// `_key`: the value the bucket buckets.
    Key(Direction),
    /// The name of one of this aggregation's own sub-aggregations, ordered by the single
    /// value it computes over each bucket.
    Metric { name: String, direction: Direction },
}

/// Which way round an order is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Ascending,
    Descending,
}

impl Direction {
    /// `ordering`, as this direction reports it: an ascending order is the comparison
    /// itself and a descending one is its reverse.
    fn applied(self, ordering: ::std::cmp::Ordering) -> ::std::cmp::Ordering {
        match self {
            Self::Ascending => ordering,
            Self::Descending => ordering.reverse(),
        }
    }
}

/// The order a `terms` aggregation reports its buckets in when the request names none:
/// "by default, the returned buckets are sorted by their `doc_count` descending".
const DEFAULT_ORDER: Order = Order::Count(Direction::Descending);

/// The names those kinds are asked for under.
const TERMS: &str = "terms";
const VALUE_COUNT: &str = "value_count";
const MIN: &str = "min";
const MAX: &str = "max";
const SUM: &str = "sum";
const AVG: &str = "avg";
const STATS: &str = "stats";
const NESTED: &str = "nested";

/// The member a `nested` aggregation names the object field whose sub-documents it
/// summarises under — the path, rather than the [`FIELD`] every other aggregation reads.
const NESTED_PATH: &str = "path";

/// What one aggregation has observed of the documents the scan has reached so far.
#[derive(Debug, Clone, Default)]
struct Observed {
    /// The buckets a `terms` aggregation has opened, keyed by the TEXT of the value they
    /// bucket — the form every value of a field is compared by.
    buckets: BTreeMap<String, Bucket>,
    /// How many values the field held over the documents selected.
    values: usize,
    /// The arithmetic the metrics report, over the values that ARE numbers: a value a field
    /// holds no number for is read by no metric.
    numbers: usize,
    sum: f64,
    least: Option<f64>,
    greatest: Option<f64>,
}

/// One bucket a `terms` aggregation has opened: the value it buckets as it was read, how many
/// documents fell in it, and what this bucket's own sub-aggregations have observed of THOSE
/// documents.
#[derive(Debug, Clone)]
struct Bucket {
    key: Value,
    count: usize,
    /// The sub-aggregations over the documents of this bucket — a fresh copy of the ones the
    /// request named, since each bucket aggregates its own subset.
    subs: Vec<Requested>,
}

/// One aggregation a request asked for: the name it is reported under, the field it reads,
/// what it computes from it, and the aggregations it asks OVER each bucket it opens.
#[derive(Debug, Clone)]
struct Requested {
    name: String,
    field: String,
    kind: Kind,
    /// The caller's own `meta` annotation, answered back beside what this aggregation
    /// computed; `None` for an aggregation that carries none.
    ///
    /// Shared rather than owned, because a bucket aggregation's sub-aggregations are COPIED
    /// into every bucket it opens ([`Bucket::subs`]): one annotation lives in this process
    /// once however many buckets carry a copy of the aggregation that named it.
    meta: Option<Arc<Value>>,
    /// The section this aggregation carries of its own, computed per bucket. Empty for an
    /// aggregation that carries none, and never non-empty for a metric, which opens no
    /// bucket to compute them over.
    subs: Vec<Requested>,
    observed: Observed,
}

/// The aggregations a search asked for — empty for a request that named none.
#[derive(Debug, Clone, Default)]
pub(super) struct Aggregations {
    requested: Vec<Requested>,
    /// How many buckets this request has opened so far, over every aggregation and every
    /// level: what [`MAX_BUCKETS`] bounds.
    opened: usize,
    /// How many per-document values this request has read so far, over every aggregation and
    /// every level: what [`MAX_VALUES_READ`] bounds.
    read: usize,
}

impl Aggregations {
    /// The aggregations `body` names, or the engine's refusal of a section it does not read.
    pub(super) fn of(body: &Value) -> Result<Self, Box<RtResponse>> {
        let Some(named) = AGGS.iter().find_map(|member| body.get(*member)) else {
            return Ok(Self::default());
        };
        let mut counted = 0_usize;
        let mut annotated = 0_usize;
        Ok(Self {
            requested: section(named, 0, &mut counted, &mut annotated)?,
            opened: 0,
            read: 0,
        })
    }

    /// Whether this names no aggregation at all.
    pub(super) fn is_empty(&self) -> bool {
        self.requested.is_empty()
    }

    /// The first field these aggregations name that the index whose mappings are `analysis`
    /// holds no PER-DOCUMENT values for, where they name one: the condition an aggregation
    /// cannot be computed under, since every one of them reads those values.
    ///
    /// The same question a sort key is asked ([`super::search::Sorting::without_doc_values`]),
    /// because it is the same reading: a field's per-document values are what orders a hit and
    /// what buckets or measures one.
    pub(super) fn without_doc_values(&self, analysis: &IndexAnalysis) -> Option<&str> {
        self.requested
            .iter()
            .find_map(|requested| requested.without_doc_values(analysis))
    }

    /// Read one SELECTED document into every aggregation.
    ///
    /// `source` is the document as the caller may see it, which is what makes a field hidden
    /// from that caller hold no value here.
    pub(super) fn consider(
        &mut self,
        terms: &Terms<'_>,
        source: &Value,
    ) -> Result<(), Box<RtResponse>> {
        let mut opened = self.opened;
        let mut read = self.read;
        for requested in &mut self.requested {
            requested.consider(terms, source, None, &mut opened, &mut read)?;
        }
        self.opened = opened;
        self.read = read;
        Ok(())
    }

    /// The path of the first `nested` aggregation these name that the index whose mappings are
    /// `analysis` maps as no `nested` field, or `None` where every one of them names such a
    /// field.
    ///
    /// Such an aggregation summarises the SUB-DOCUMENTS of one `nested` field, so a path the
    /// index keeps no sub-documents for is one it cannot be computed over at all: it is
    /// refused rather than reported with a `doc_count` of zero, which would say the
    /// sub-documents are empty. Asked per index, for the reason [`Self::without_doc_values`]
    /// is.
    pub(super) fn unmapped_nested_path(&self, analysis: &IndexAnalysis) -> Option<String> {
        self.requested
            .iter()
            .find_map(|requested| requested.unmapped_nested_path(analysis))
    }

    /// What the aggregations report over the documents the scan selected.
    pub(super) fn reported(&self) -> Value {
        let mut reported = Map::new();
        for requested in &self.requested {
            reported.insert(requested.name.clone(), requested.reported());
        }
        Value::Object(reported)
    }
}

impl Requested {
    /// The first field this aggregation or one of its sub-aggregations names that the index
    /// whose mappings are `analysis` holds no per-document values for.
    fn without_doc_values(&self, analysis: &IndexAnalysis) -> Option<&str> {
        if analysis.needs_fielddata(&self.field) {
            return Some(self.field.as_str());
        }
        self.subs
            .iter()
            .find_map(|sub| sub.without_doc_values(analysis))
    }

    /// The path of the first `nested` aggregation this one or one of its sub-aggregations
    /// names that `analysis` maps as no `nested` field.
    fn unmapped_nested_path(&self, analysis: &IndexAnalysis) -> Option<String> {
        if let Kind::Nested { path } = &self.kind {
            if analysis.mapped_type(path) != Some(NESTED_TYPE) {
                return Some(path.clone());
            }
        }
        self.subs
            .iter()
            .find_map(|sub| sub.unmapped_nested_path(analysis))
    }

    /// Read one document's values for this aggregation's field into it.
    ///
    /// `opened` carries how many buckets the whole request has opened and `read` how many
    /// values it has read, over every aggregation and every level — the two budgets this
    /// reading is bounded by ([`MAX_BUCKETS`], [`MAX_VALUES_READ`]).
    ///
    /// A document falls in a bucket ONCE however many of its values map to that bucket's key:
    /// a `doc_count` counts documents, and a bucket's own sub-aggregations read the document
    /// once, the way they would read it if the bucket's documents were the whole selection.
    /// That is also what keeps this reading bounded by the budgets above rather than by the
    /// product of the per-level value counts: the values are read once per level, and what
    /// recurses is the DISTINCT buckets the document opened.
    fn consider(
        &mut self,
        terms: &Terms<'_>,
        source: &Value,
        within: Option<&str>,
        opened: &mut usize,
        read: &mut usize,
    ) -> Result<(), Box<RtResponse>> {
        // A `nested` aggregation reads no value of its own: it opens its ONE bucket over the
        // sub-documents of the field it names and its section is computed over each of them,
        // which is what makes the values of one sub-object a reading of their own.
        if let Kind::Nested { path } = &self.kind {
            let held = sub_documents(source, path);
            *read = read.saturating_add(held.len().max(1));
            if *read > MAX_VALUES_READ {
                return Err(too_many_values());
            }
            for sub_document in held {
                self.observed.values = self.observed.values.saturating_add(1);
                for sub in &mut self.subs {
                    sub.consider(terms, &sub_document, Some(path), opened, read)?;
                }
            }
            return Ok(());
        }
        // A field under a `nested` object belongs to sub-documents of its own, so an
        // aggregation of the document itself reads no value of it — only one inside the
        // `nested` aggregation naming that path does, exactly as a clause of the query does
        // ([`super::selection`]).
        if terms.nested_path(&self.field).as_deref() != within {
            return Ok(());
        }
        let held_values = terms.held(source, &self.field);
        // Charged BEFORE the values are walked, and at every level, so no reading past the
        // budget is performed whatever the section's shape: a level that recurses charges the
        // values of each level below it too.
        *read = read.saturating_add(held_values.len().max(1));
        if *read > MAX_VALUES_READ {
            return Err(too_many_values());
        }
        // The buckets THIS document opens, keyed by the TEXT every value of a field is
        // compared by, holding the value as it was read — so a value the document repeats
        // opens one bucket and is counted once.
        let mut keyed: BTreeMap<String, Value> = BTreeMap::new();
        for held in held_values {
            if held.is_null() {
                continue;
            }
            self.observed.values = self.observed.values.saturating_add(1);
            if let Some(number) = held.as_f64() {
                self.observed.numbers = self.observed.numbers.saturating_add(1);
                self.observed.sum += number;
                self.observed.least = Some(
                    self.observed
                        .least
                        .map_or(number, |least| if number < least { number } else { least }),
                );
                self.observed.greatest = Some(
                    self.observed
                        .greatest
                        .map_or(number, |most| if number > most { number } else { most }),
                );
            }
            if !matches!(self.kind, Kind::Terms { .. }) {
                continue;
            }
            keyed.entry(scalar_text(&held)).or_insert(held);
        }
        for (key, value) in keyed {
            if !self.observed.buckets.contains_key(&key) {
                if *opened >= MAX_BUCKETS {
                    return Err(too_many_buckets(*opened));
                }
                *opened = opened.saturating_add(1);
            }
            let subs = self.subs.clone();
            let bucket = self.observed.buckets.entry(key).or_insert_with(|| Bucket {
                key: value,
                count: 0,
                subs,
            });
            bucket.count = bucket.count.saturating_add(1);
            // The document fell in this bucket, so this bucket's own sub-aggregations read it
            // — a bucket is a subset of the selected documents, and its sub-aggregations are
            // that subset's summaries.
            for sub in &mut bucket.subs {
                sub.consider(terms, source, within, opened, read)?;
            }
        }
        Ok(())
    }

    /// What this one aggregation reports, with the caller's own `meta` beside it where the
    /// request carried one.
    fn reported(&self) -> Value {
        let mut reported = self.computed();
        if let (Some(meta), Some(members)) = (self.meta.as_ref(), reported.as_object_mut()) {
            members.insert(META.to_string(), Value::clone(meta));
        }
        reported
    }

    /// What this one aggregation COMPUTED.
    ///
    /// A `terms` aggregation reports its buckets in the order the request asked for —
    /// most frequent first where it asked for none — and a tie between two buckets is
    /// broken by the value itself, so one set of documents reports the same buckets in the
    /// same order on every read. The documents whose value
    /// fell outside the reported buckets are counted in `sum_other_doc_count`, which is what
    /// tells a caller there were more. Each bucket carries its own sub-aggregations' reports
    /// beside its `doc_count`, computed over the documents that fell in it.
    fn computed(&self) -> Value {
        match &self.kind {
            Kind::Terms { size, order } => {
                let mut ranked: Vec<(&String, &Bucket)> = self.observed.buckets.iter().collect();
                ranked.sort_by(|(left_key, left), (right_key, right)| {
                    ordered(order, left, right).then_with(|| left_key.cmp(right_key))
                });
                let other: usize = ranked
                    .iter()
                    .skip(*size)
                    .map(|(_, bucket)| bucket.count)
                    .sum();
                let buckets: Vec<Value> = ranked
                    .iter()
                    .take(*size)
                    .map(|(_, bucket)| {
                        let mut reported = Map::new();
                        reported.insert("key".to_string(), bucket.key.clone());
                        reported.insert("doc_count".to_string(), json!(bucket.count));
                        for sub in &bucket.subs {
                            reported.insert(sub.name.clone(), sub.reported());
                        }
                        Value::Object(reported)
                    })
                    .collect();
                json!({
                    // Every document the scan selected was read, so no bucket's count is an
                    // estimate and none was dropped from a shard's own report.
                    "doc_count_error_upper_bound": 0,
                    "sum_other_doc_count": other,
                    "buckets": buckets,
                })
            }
            Kind::Count => json!({ "value": self.observed.values }),
            Kind::Min => json!({ "value": number(self.observed.least) }),
            Kind::Max => json!({ "value": number(self.observed.greatest) }),
            // "sum: a sum of the values": over no value at all it is zero, while an average,
            // a minimum and a maximum of no value is no value.
            Kind::Sum => json!({ "value": number(Some(self.observed.sum)) }),
            Kind::Avg => json!({ "value": number(self.observed.average()) }),
            // Every metric above, over the one reading of the field's values: a client that
            // asks for all of them asks for this rather than for five aggregations.
            Kind::Stats => json!({
                "count": self.observed.numbers,
                "min": number(self.observed.least),
                "max": number(self.observed.greatest),
                "avg": number(self.observed.average()),
                "sum": number(Some(self.observed.sum)),
            }),
            // ONE bucket, holding the sub-documents of the field it names: its `doc_count`
            // counts THOSE documents rather than the ones the query selected, and its own
            // section is what each of them was read into.
            Kind::Nested { .. } => {
                let mut reported = Map::new();
                reported.insert("doc_count".to_string(), json!(self.observed.values));
                for sub in &self.subs {
                    reported.insert(sub.name.clone(), sub.reported());
                }
                Value::Object(reported)
            }
        }
    }

    /// The ONE number this aggregation computed, for an aggregation that computes one — the
    /// reading a `terms` parent may order its buckets by. `None` for an aggregation that
    /// computes no single value, and for a single-value metric that read no value at all.
    fn single_value(&self) -> Option<f64> {
        match self.kind {
            #[allow(clippy::cast_precision_loss)]
            Kind::Count => Some(self.observed.values as f64),
            Kind::Min => self.observed.least,
            Kind::Max => self.observed.greatest,
            Kind::Sum => Some(self.observed.sum),
            Kind::Avg => self.observed.average(),
            Kind::Terms { .. } | Kind::Stats | Kind::Nested { .. } => None,
        }
    }

    /// Whether this aggregation computes ONE number — which is what makes it a reading a
    /// `terms` parent may order its buckets by ([`Requested::single_value`]).
    fn single_value_kind(&self) -> bool {
        matches!(
            self.kind,
            Kind::Count | Kind::Min | Kind::Max | Kind::Sum | Kind::Avg
        )
    }
}

/// Where `left` sits relative to `right` under `order` — the ordering a `terms`
/// aggregation ranks its buckets by, before the tie-break on the bucket's own key.
///
/// A bucket whose ordering sub-aggregation computed no value at all sorts BELOW every bucket
/// that computed one, so a reading that is missing never displaces one that is there.
fn ordered(order: &Order, left: &Bucket, right: &Bucket) -> ::std::cmp::Ordering {
    match order {
        Order::Count(direction) => direction.applied(left.count.cmp(&right.count)),
        // The key itself, compared by the TEXT every value of a field is compared by, which
        // is what the buckets are keyed on.
        Order::Key(direction) => {
            direction.applied(scalar_text(&left.key).cmp(&scalar_text(&right.key)))
        }
        Order::Metric { name, direction } => {
            let read = |bucket: &Bucket| {
                bucket
                    .subs
                    .iter()
                    .find(|sub| &sub.name == name)
                    .and_then(Requested::single_value)
            };
            let (left, right) = (read(left), read(right));
            direction.applied(match (left, right) {
                (Some(left), Some(right)) => {
                    left.partial_cmp(&right).unwrap_or(::std::cmp::Ordering::Equal)
                }
                (Some(_), None) => ::std::cmp::Ordering::Greater,
                (None, Some(_)) => ::std::cmp::Ordering::Less,
                (None, None) => ::std::cmp::Ordering::Equal,
            })
        }
    }
}

impl Observed {
    /// The AVERAGE of the values that are numbers, or no value at all where there were none:
    /// "a single-value metrics aggregation that computes the average", which over no value is
    /// no average rather than zero.
    fn average(&self) -> Option<f64> {
        #[allow(clippy::cast_precision_loss)]
        (self.numbers > 0).then(|| self.sum / self.numbers as f64)
    }
}

/// The aggregations ONE `aggs` section names — the request's own, or the one a bucket
/// aggregation carries for the documents of each bucket it opens.
///
/// `counted` carries how many aggregations the whole section has named so far and `annotated`
/// how many bytes of annotation it has carried, so both bounds are on the request rather than
/// on one level of it, and `depth` is how deep this level sits.
fn section(
    named: &Value,
    depth: usize,
    counted: &mut usize,
    annotated: &mut usize,
) -> Result<Vec<Requested>, Box<RtResponse>> {
    let Some(named) = named.as_object() else {
        return Err(unreadable("[aggs] must be an object naming each aggregation"));
    };
    if depth > MAX_AGGREGATION_DEPTH {
        return Err(unreadable(&format!(
            "an aggregation may nest at most {MAX_AGGREGATION_DEPTH} levels of \
             sub-aggregations"
        )));
    }
    let mut requested = Vec::new();
    for (name, definition) in named {
        *counted = counted.saturating_add(1);
        if *counted > MAX_AGGREGATIONS {
            return Err(unreadable(&format!(
                "a request may name at most {MAX_AGGREGATIONS} aggregations, and this one \
                 names {counted}"
            )));
        }
        requested.push(one(name, definition, depth, counted, annotated)?);
    }
    Ok(requested)
}

/// One aggregation of the section: the single type it names, the field that type reads, and
/// the sub-aggregations it asks over each bucket it opens.
fn one(
    name: &str,
    definition: &Value,
    depth: usize,
    counted: &mut usize,
    annotated: &mut usize,
) -> Result<Requested, Box<RtResponse>> {
    let Some(members) = definition.as_object() else {
        return Err(unreadable(&format!(
            "[{name}] must be an object naming the aggregation it asks for"
        )));
    };
    // One member names the TYPE, and the RESERVED members name the section computed per
    // bucket and the caller's own annotation — in any order, so each is told apart by name
    // rather than by position. Only the members that are not reserved name a type, which is
    // what makes a body carrying one type and a sub-aggregation section one that names
    // exactly one type.
    let mut typed: Option<(&String, &Value)> = None;
    let mut nested: Option<&Value> = None;
    let mut meta: Option<Arc<Value>> = None;
    for (member, value) in members {
        if AGGS.contains(&member.as_str()) {
            nested = Some(value);
            continue;
        }
        if member == META {
            // Charged and checked BEFORE the annotation is retained, over the whole request,
            // so nothing past the budget is held whatever the section's shape
            // ([`MAX_META_BYTES`]).
            let bytes = ::serde_json::to_vec(value).map_or(usize::MAX, |rendered| rendered.len());
            *annotated = annotated.saturating_add(bytes);
            if *annotated > MAX_META_BYTES {
                return Err(unreadable(&format!(
                    "a request may carry at most {MAX_META_BYTES} bytes of [{META}]"
                )));
            }
            meta = Some(Arc::new(value.clone()));
            continue;
        }
        if typed.replace((member, value)).is_some() {
            return Err(unreadable(&format!(
                "[{name}] aggregation must name exactly one type"
            )));
        }
    }
    let Some((named, options)) = typed else {
        return Err(unreadable(&format!(
            "[{name}] aggregation must name exactly one type"
        )));
    };
    let empty = Map::new();
    let options = options.as_object().unwrap_or(&empty);
    // Which types open a BUCKET, the subset of the documents a section under them is computed
    // over: a `terms` opens one per distinct value, and a `nested` opens the one its field's
    // sub-documents fall in.
    let bucketing = matches!(named.as_str(), TERMS | NESTED);
    // The sub-aggregations come first, because the ORDER a bucket aggregation may be read in
    // can name one of them: an order path is checked against the section this aggregation
    // really carries.
    let subs = match nested {
        // A metric opens no bucket, so there is no subset of the documents for a section
        // under it to be computed over: it is refused rather than answered with the
        // section left out.
        Some(_) if !bucketing => return Err(no_sub_aggregations(name, named)),
        Some(nested) => section(nested, depth.saturating_add(1), counted, annotated)?,
        None => Vec::new(),
    };
    let kind = match named.as_str() {
        TERMS => Kind::Terms {
            size: options
                .get(SIZE)
                .and_then(Value::as_u64)
                .and_then(|size| usize::try_from(size).ok())
                .unwrap_or(DEFAULT_TERMS_SIZE)
                .min(MAX_BUCKETS),
            order: requested_order(options.get(ORDER), &subs)?,
        },
        VALUE_COUNT => Kind::Count,
        MIN => Kind::Min,
        MAX => Kind::Max,
        SUM => Kind::Sum,
        AVG => Kind::Avg,
        STATS => Kind::Stats,
        NESTED => {
            let Some(path) = options
                .get(NESTED_PATH)
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
            else {
                return Err(unreadable(&format!(
                    "[{named}] aggregation [{name}] must name the [{NESTED_PATH}] it reads"
                )));
            };
            Kind::Nested {
                path: path.to_string(),
            }
        }
        other => return Err(unreadable(&format!("Unknown aggregation type [{other}]"))),
    };
    let field = match &kind {
        // A `nested` aggregation reads no field of its own: what it names is the PATH whose
        // sub-documents its section is computed over.
        Kind::Nested { path } => path.clone(),
        _ => {
            let Some(field) = options
                .get(FIELD)
                .and_then(Value::as_str)
                .filter(|field| !field.is_empty())
            else {
                return Err(unreadable(&format!(
                    "[{named}] aggregation [{name}] must name the [field] it reads"
                )));
            };
            field.to_string()
        }
    };
    Ok(Requested {
        name: name.to_string(),
        field,
        kind,
        meta,
        subs,
        observed: Observed::default(),
    })
}

/// The order a `terms` aggregation reports its buckets in, as `declared` asks for it —
/// [`DEFAULT_ORDER`] where it asks for none.
///
/// "The order parameter can be used to specify ... `_count`, `_key`, or a sub-aggregation":
/// an order is an object naming ONE path and the direction it is read in, and a request may
/// name several, the first of which decides and the rest of which break its ties — this
/// engine breaks every tie on the bucket's own key, so the first is what is read.
///
/// `subs` are the sub-aggregations this aggregation carries, which is what an order path that
/// names one is checked against: a path naming nothing the aggregation computes a single value
/// for is refused, rather than answered with the default order silently.
fn requested_order(declared: Option<&Value>, subs: &[Requested]) -> Result<Order, Box<RtResponse>> {
    let Some(declared) = declared else {
        return Ok(DEFAULT_ORDER);
    };
    // A list of orders is read as its FIRST entry; the rest are the tie-breaks this engine
    // takes on the key itself.
    let first = match declared {
        Value::Array(declared) => match declared.first() {
            Some(first) => first,
            None => return Ok(DEFAULT_ORDER),
        },
        other => other,
    };
    let Some((path, direction)) = first.as_object().and_then(|named| named.iter().next()) else {
        return Err(unreadable(&format!(
            "[{ORDER}] must be an object naming the path the buckets are ordered by"
        )));
    };
    let direction = match direction.as_str() {
        Some(ASCENDING) => Direction::Ascending,
        Some(DESCENDING) => Direction::Descending,
        // The engine reads the direction with its own sort-order reader, which takes those
        // two words and refuses every other value with the text it was given.
        _ => {
            return Err(unreadable(&format!(
                "Unknown SortOrder [{}]",
                scalar_text(direction)
            )))
        }
    };
    match path.as_str() {
        ORDER_COUNT => Ok(Order::Count(direction)),
        ORDER_KEY => Ok(Order::Key(direction)),
        // Any other path names one of this aggregation's own sub-aggregations, and ordering
        // by one reads the SINGLE value it computed over each bucket — so a path naming a
        // sub-aggregation that computes no single value, or none at all, is refused.
        named
            if subs
                .iter()
                .any(|sub| sub.name == named && sub.single_value_kind()) =>
        {
            Ok(Order::Metric {
                name: named.to_string(),
                direction,
            })
        }
        named => Err(Box::new(error(
            400,
            AGGREGATION_EXECUTION_EXCEPTION,
            &format!("Invalid aggregation order path [{named}]. Unknown aggregation [{named}]"),
        ))),
    }
}

/// The engine's error type for an aggregation it could not carry out as the request asked.
const AGGREGATION_EXECUTION_EXCEPTION: &str = "aggregation_execution_exception";

/// A metric's value as the engine answers it: the number it computed, and `null` for a metric
/// that read no value to compute one from.
fn number(value: Option<f64>) -> Value {
    value
        .and_then(::serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

/// The engine's refusal of an aggregations section it cannot read.
fn unreadable(reason: &str) -> Box<RtResponse> {
    Box::new(error(400, PARSING_EXCEPTION, reason))
}

/// The engine's refusal of a request whose buckets would pass the cluster's own ceiling,
/// which names that ceiling and the setting that carries it.
fn too_many_buckets(opened: usize) -> Box<RtResponse> {
    Box::new(error(
        400,
        TOO_MANY_BUCKETS_EXCEPTION,
        &format!(
            "Trying to create too many buckets. Must be less than or equal to: \
             [{MAX_BUCKETS}] but was [{}]. This limit can be set by changing the \
             [search.max_buckets] cluster level setting.",
            opened.saturating_add(1)
        ),
    ))
}

/// The engine's error type for a request past that ceiling.
const TOO_MANY_BUCKETS_EXCEPTION: &str = "too_many_buckets_exception";

/// The engine's refusal of sub-aggregations under an aggregation that opens no bucket, which
/// names the aggregation and the type that cannot carry them.
fn no_sub_aggregations(name: &str, kind: &str) -> Box<RtResponse> {
    Box::new(error(
        400,
        AGGREGATION_INITIALIZATION_EXCEPTION,
        &format!("Aggregator [{name}] of type [{kind}] cannot accept sub-aggregations"),
    ))
}

/// The engine's error type for an aggregations section it cannot build the aggregators of.
const AGGREGATION_INITIALIZATION_EXCEPTION: &str = "aggregation_initialization_exception";

/// The refusal of a request whose aggregations would read more per-document values than one
/// request may read — the emulator's own bound, stated as the argument failure it is.
fn too_many_values() -> Box<RtResponse> {
    Box::new(error(
        400,
        crate::state::ingest::ILLEGAL_ARGUMENT_EXCEPTION,
        &format!(
            "a request may read at most {MAX_VALUES_READ} values into its aggregations"
        ),
    ))
}
