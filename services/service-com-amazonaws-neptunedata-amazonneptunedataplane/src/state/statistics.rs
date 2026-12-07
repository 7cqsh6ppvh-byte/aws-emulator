// SPDX-License-Identifier: CC0-1.0

//! The DFE statistics this engine holds for a graph, and what the statistics endpoints
//! answer from them.
//!
//! One [`StatisticsRecord`] is the whole statistics state of one dataset: the generation
//! mode a management call set on it, and the latest generation run — the characteristic
//! sets a run computed from the graph's own data. A dataset the engine keeps no record for
//! has no statistics to report, which is what the modelled
//! [`StatisticsNotAvailableException`] states: a management call is what starts a record
//! (`refresh` adds a run, `enableAutoCompute`/`disableAutoCompute` set the mode), a read
//! answers from it, and a delete removes it. The property-graph endpoints and the RDF
//! (SPARQL) ones keep a record each, because each reports the statistics of its own reading
//! of the data.
//!
//! Whether statistics are generated AT ALL is a property of the CLUSTER rather than of any
//! record: the DFE generates none for a cluster whose writer runs burstable performance
//! hardware, so every statistics route of such a cluster is refused
//! ([`dfe_statistics_disabled`], [`statistics_disabled`]) — a different answer from "a run
//! has yet to produce any", which is what a statistics-capable cluster with no run is told.
//!
//! Whether statistics are IN USE for a dataset is a reading of that same record
//! ([`StatisticsRecord::is_in_use`]): a record with no run behind it and automatic
//! generation turned off has none in use and nothing generating any, which is what the graph
//! summary the statistics compute is refused from (see [`summary_disabled`]).
//!
//! A run's counts are REAL: [`characteristic_sets`] reads the stored graph and counts the
//! distinct predicate signatures in it, so what a statistics read reports follows from what
//! the graph holds, and a run is a snapshot — later writes to the graph do not change the
//! counts an earlier run reported, only what the next run computes. A run counts the GRAPH
//! SUMMARIES the same way, in both data models (see [`super::graph_summary`] and
//! [`super::rdf_summary`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ops::types::{
    BadRequestException, IllegalArgumentException, StatisticsNotAvailableException,
};

use super::{graph_summary::GraphSummaryCounts, rdf_summary::RdfSummaryCounts, PropertyGraph};

/// The `status` a statistics endpoint reports for a request it served. The member is "the
/// HTTP return code of the request. If the request succeeded, the code is 200", which the
/// statistics endpoints state as the HTTP status line of the answer — the same way the
/// other Neptune endpoints in this crate report theirs.
pub const STATISTICS_REQUEST_SERVED: &str = "200 OK";

/// The `statisticsId` reported when no generation run has produced statistics:
/// `Statistics$statisticsId`'s own documentation states it — "A value of -1 indicates that
/// no statistics have been generated".
pub const NO_STATISTICS_ID: &str = "-1";

/// Whether automatic statistics generation is on for a record the engine has just started
/// keeping. The engine generates statistics unless it is told not to, which is what the
/// `disableAutoCompute` mode is for.
pub const AUTO_COMPUTE_DEFAULT: bool = true;

/// What a request for statistics the engine does not have is told. The refusal names no
/// value the caller sent, because the request carries none.
pub const STATISTICS_NOT_AVAILABLE_MESSAGE: &str = "Statistics are not available.";

/// What a GRAPH SUMMARY read is told where DFE statistics are not in use for the data: the
/// summary is computed by a statistics generation run, so it is off while the statistics it
/// is computed by are. The refusal names no value the caller sent, because the request
/// carries none.
pub const SUMMARY_DISABLED_MESSAGE: &str = "Statistics are disabled, thus summary is also disabled.";

/// What every request on a statistics ROUTE is told where DFE statistics are turned off for
/// the cluster this plane answers for: the fixed text, followed by the route the request was
/// made on (see [`statistics_disabled`]).
pub const STATISTICS_DISABLED_MESSAGE_PREFIX: &str = "Statistics is disabled: ";

/// The route the PROPERTY-GRAPH statistics endpoints are reached at — the path
/// `GetPropertygraphStatistics`, `ManagePropertygraphStatistics` and
/// `DeletePropertygraphStatistics` are all bound to.
/// Source: smithy_query(query="digest") — the `http` binding of those three operations.
pub const PROPERTYGRAPH_STATISTICS_ROUTE: &str = "/propertygraph/statistics";

/// The route the RDF (SPARQL) statistics endpoints are reached at — the path
/// `GetSparqlStatistics`, `ManageSparqlStatistics` and `DeleteSparqlStatistics` are all bound
/// to.
/// Source: smithy_query(query="digest") — the `http` binding of those three operations.
pub const SPARQL_STATISTICS_ROUTE: &str = "/sparql/statistics";

/// The `disableAutoCompute` mode, by its wire spelling: automatic generation off.
pub const MODE_DISABLE_AUTO_COMPUTE: &str = "disableAutoCompute";

/// The `enableAutoCompute` mode: automatic generation on.
pub const MODE_ENABLE_AUTO_COMPUTE: &str = "enableAutoCompute";

/// The `refresh` mode, which "manually triggers DFE statistics generation".
pub const MODE_REFRESH: &str = "refresh";

/// The `StatisticsNotAvailableException` payload for a read of statistics this engine does
/// not hold; the error CLASS a client branches on is written from the shape's own name (see
/// `crate::ops::types::error_message_wire`).
pub fn statistics_not_available() -> StatisticsNotAvailableException {
    StatisticsNotAvailableException {
        detailed_message: STATISTICS_NOT_AVAILABLE_MESSAGE.to_string(),
        request_id: super::new_request_id(),
    }
}

/// The statistics generation mode a management call asks for, as the model's
/// `StatisticsAutoGenerationMode` declares them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatisticsMode {
    /// Turn automatic statistics generation off.
    DisableAutoCompute,
    /// Turn automatic statistics generation on.
    EnableAutoCompute,
    /// Generate statistics now.
    Refresh,
}

impl StatisticsMode {
    /// The mode `value` spells, or `None` for a value the member does not accept.
    ///
    /// The boundary validator refuses a value outside the modelled enum before a handler
    /// runs, so `None` is reachable only if that set ever widens; a caller gets it back as
    /// a refusal naming the modes rather than a guess at which one was meant.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            MODE_DISABLE_AUTO_COMPUTE => Some(Self::DisableAutoCompute),
            MODE_ENABLE_AUTO_COMPUTE => Some(Self::EnableAutoCompute),
            MODE_REFRESH => Some(Self::Refresh),
            _ => None,
        }
    }
}

/// The characteristic-set counts one generation run produced, which is what
/// `StatisticsSummary` reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatisticsSignatures {
    /// "The total number of signatures across all characteristic sets" — one signature per
    /// distinct set of predicates the graph's nodes carry.
    pub signature_count: i32,
    /// "The total number of characteristic-set instances" — the nodes those sets were
    /// formed from.
    pub instance_count: i32,
    /// "The total number of unique predicates" in the graph.
    pub predicate_count: i32,
}

/// One statistics generation run this engine performed.
#[derive(Debug, Clone)]
pub struct StatisticsGeneration {
    /// The id the run is reported by — `Statistics$statisticsId` and the id a `refresh`
    /// hands back.
    pub statistics_id: String,
    /// When the run computed its counts, which is what `Statistics$date` reports ("The UTC
    /// time at which DFE statistics have most recently been generated") and what the graph
    /// summary reports as `lastStatisticsComputationTime`.
    pub generated_at: SystemTime,
    /// What the run counted in the graph.
    pub signatures: StatisticsSignatures,
    /// The graph summary the run counted, which is what `GetPropertygraphSummary` reports:
    /// the labels, the property keys and the structures of the graph as the run found it
    /// (see [`super::graph_summary`]).
    pub summary: GraphSummaryCounts,
    /// The SAME graph read as RDF statements, which is what `GetRDFGraphSummary` reports:
    /// the classes, the predicates and the subject structures of the graph as the run found
    /// it (see [`super::rdf_summary`]). One run counts both, because one run is one snapshot
    /// of the one stored graph and each summary endpoint reports it for its own data model.
    pub rdf_summary: RdfSummaryCounts,
}

/// The statistics state of one dataset: the mode it is generated in, and the latest run.
#[derive(Debug, Clone)]
pub struct StatisticsRecord {
    /// Whether automatic statistics generation is enabled, which is what
    /// `Statistics$autoCompute` reports and what the two autocompute modes set.
    pub auto_compute: bool,
    /// The latest generation run, or `None` while no run has produced statistics.
    pub latest: Option<StatisticsGeneration>,
}

impl Default for StatisticsRecord {
    fn default() -> Self {
        Self {
            auto_compute: AUTO_COMPUTE_DEFAULT,
            latest: None,
        }
    }
}

impl StatisticsRecord {
    /// Whether generated statistics are in use, which is what `Statistics$active` reports:
    /// a record with no run behind it has none for the DFE to use.
    ///
    /// It is the RUN that decides this rather than [`Self::auto_compute`]: the two members
    /// are reported side by side, so tying this one to the mode would report the mode
    /// twice and leave "are there statistics in use" unanswerable. It is also what the
    /// delete reports about what it left behind.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.latest.is_some()
    }

    /// Whether DFE statistics are IN USE for this data, which is what a graph summary is
    /// computed by: a run has produced statistics, or automatic generation is on and a run
    /// will produce them. Neither holds where generation has been turned off and no run has
    /// produced any, so the summary is disabled along with the statistics then (see
    /// [`summary_disabled`]).
    #[must_use]
    pub fn is_in_use(&self) -> bool {
        self.is_active() || self.auto_compute
    }

    /// The id of the current generation run, or [`NO_STATISTICS_ID`] when no run has
    /// produced statistics.
    #[must_use]
    pub fn statistics_id(&self) -> String {
        self.latest
            .as_ref()
            .map_or_else(|| NO_STATISTICS_ID.to_string(), |run| run.statistics_id.clone())
    }

    /// Record a generation run that counted `signatures`, `summary` and `rdf_summary` at
    /// `now`, and report its id.
    pub fn record_generation(
        &mut self,
        signatures: StatisticsSignatures,
        summary: GraphSummaryCounts,
        rdf_summary: RdfSummaryCounts,
        now: SystemTime,
    ) -> String {
        let statistics_id = new_statistics_id(now);
        self.latest = Some(StatisticsGeneration {
            statistics_id: statistics_id.clone(),
            generated_at: now,
            signatures,
            summary,
            rdf_summary,
        });
        statistics_id
    }
}

/// The id of the latest generation run this process minted an id for, which is what keeps
/// the ids below apart.
static LATEST_STATISTICS_ID: AtomicU64 = AtomicU64::new(0);

/// A fresh id naming ONE statistics generation run: the run's own instant in epoch
/// milliseconds, which is the form a Neptune statistics id carries.
///
/// Never an id an earlier run already took — two runs within one millisecond are still two
/// runs, and a run that follows a delete is not the run the delete removed — so the id is
/// taken past the latest one whenever the clock does not already put it there. The id names
/// a run for correlation, is derived from nothing the caller sent, and is not a credential.
pub fn new_statistics_id(now: SystemTime) -> String {
    let millis = now.duration_since(UNIX_EPOCH).map_or(0, |since_epoch| {
        u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX)
    });
    let mut latest = LATEST_STATISTICS_ID.load(Ordering::Relaxed);
    loop {
        let minted = millis.max(latest.saturating_add(1));
        match LATEST_STATISTICS_ID.compare_exchange_weak(
            latest,
            minted,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return minted.to_string(),
            Err(current) => latest = current,
        }
    }
}

/// Count the characteristic sets in `graph`, the way a generation run does.
///
/// A node's PREDICATES are the property keys set on it together with the types of the
/// relationships leaving it — the two things the model's `NodeStructure` describes a node's
/// structure by (`nodeProperties` and `distinctOutgoingEdgeLabels`). A characteristic set is
/// one distinct such set of predicates, every node carrying predicates is one instance of
/// the set it matches, and a predicate is unique by name across the whole graph. A node
/// carrying no predicates belongs to no characteristic set, so it is not an instance of one.
#[must_use]
pub fn characteristic_sets(graph: &PropertyGraph) -> StatisticsSignatures {
    // Every relationship type leaving a node is one of that node's predicates, so the types
    // are collected by the node they leave before the sets are formed.
    let mut outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for id in graph.relationship_ids() {
        if let Some(relationship) = graph.relationship(&id) {
            outgoing
                .entry(relationship.from_node.clone())
                .or_default()
                .insert(relationship.rel_type.clone());
        }
    }

    let mut sets: BTreeSet<BTreeSet<String>> = BTreeSet::new();
    let mut predicates: BTreeSet<String> = BTreeSet::new();
    let mut instances: usize = 0;
    for id in graph.node_ids() {
        let Some(node) = graph.node(&id) else {
            continue;
        };
        let mut set: BTreeSet<String> = node.properties.keys().cloned().collect();
        if let Some(types) = outgoing.get(&id) {
            set.extend(types.iter().cloned());
        }
        if set.is_empty() {
            continue;
        }
        predicates.extend(set.iter().cloned());
        instances = instances.saturating_add(1);
        sets.insert(set);
    }

    StatisticsSignatures {
        signature_count: counted(sets.len()),
        instance_count: counted(instances),
        predicate_count: counted(predicates.len()),
    }
}

/// A count as a modelled `Integer` reports it. The graph's own ceilings keep every count
/// this engine can produce far inside the range, so the saturation below is unreachable and
/// is here so a count can never wrap.
fn counted(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The characteristic sets of the graph READ AS RDF STATEMENTS, which is what the RDF
/// statistics endpoints report: one characteristic set is one distinct SET of predicates a
/// subject carries, every subject is an instance of the set it matches, and a predicate is
/// unique by name across the graph.
///
/// Counted from the RDF summary the same run took (see [`super::rdf_summary`]), because the
/// summary's subject structures ARE the characteristic sets of that reading: it holds one
/// entry per distinct structure, the number of subjects, and every distinct predicate.
#[must_use]
pub fn rdf_characteristic_sets(summary: &RdfSummaryCounts) -> StatisticsSignatures {
    StatisticsSignatures {
        signature_count: counted(summary.subject_structures.len()),
        instance_count: i32::try_from(summary.num_distinct_subjects).unwrap_or(i32::MAX),
        predicate_count: counted(summary.predicates.len()),
    }
}

/// The `BadRequestException` payload for a generation run this engine did not finish, so
/// there is no run to report. `BadRequestException` — "Raised when a request is submitted
/// that cannot be processed" — is the modelled error that states what happened without
/// blaming a member of the request. `reason` is the engine's own account of the
/// interruption, escaped so it cannot forge a line in anything that renders the message.
pub fn statistics_generation_interrupted(reason: &str) -> BadRequestException {
    BadRequestException {
        detailed_message: format!(
            "Statistics generation did not finish: {}",
            super::echoed(reason)
        ),
        request_id: super::new_request_id(),
    }
}

/// The `BadRequestException` payload for a graph summary read where the engine holds no DFE
/// statistics state for the data, so nothing generates the summary the endpoint reports.
///
/// `BadRequestException` — "Raised when a request is submitted that cannot be processed" —
/// is the modelled error that states what happened without blaming a member of the request,
/// and it is the class a client branches on to stop asking for a summary this cluster does
/// not compute, as distinct from [`statistics_not_available`], which says a run has yet to
/// produce the counts.
pub fn summary_disabled() -> BadRequestException {
    BadRequestException {
        detailed_message: SUMMARY_DISABLED_MESSAGE.to_string(),
        request_id: super::new_request_id(),
    }
}

/// The `BadRequestException` payload for a request on the statistics route `route` where DFE
/// statistics are turned off for the cluster this plane answers for.
///
/// `BadRequestException` — "Raised when a request is submitted that cannot be processed" — is
/// the class a client branches on to STOP asking: this cluster serves no statistics at all,
/// as distinct from [`statistics_not_available`], which says a run has yet to produce them
/// and a refresh is worth trying. The route is named so a client reading one message knows
/// which family of endpoints is off; it is a constant of the operation's own `http` binding
/// ([`PROPERTYGRAPH_STATISTICS_ROUTE`], [`SPARQL_STATISTICS_ROUTE`]), not a value the caller
/// sent.
pub fn statistics_disabled(route: &str) -> BadRequestException {
    BadRequestException {
        detailed_message: format!("{STATISTICS_DISABLED_MESSAGE_PREFIX}{route}"),
        request_id: super::new_request_id(),
    }
}

/// Whether DFE statistics are turned off for the cluster this plane answers for.
///
/// The DFE's statistics generation is a property of the HARDWARE the cluster's writer runs
/// on: a writer on a burstable performance DB instance class (the `db.t*` families) runs its
/// vCPUs at a baseline rate and spends credits above it, and statistics generation is off for
/// such a cluster — so every statistics endpoint refuses rather than reporting statistics
/// nothing generates, however many management calls are made.
///
/// The class comes from the cluster the control plane PROVISIONED
/// ([`super::provisioned_cluster`],
/// [`::service_common::graph_db_clusters::GraphClusterConfiguration::writer_is_burstable`]):
/// this plane configures no hardware, so with no cluster provisioned at all — and for a
/// cluster whose writer class the control plane has not recorded — nothing says the engine is
/// on burstable hardware and the statistics endpoints answer as usual.
pub fn dfe_statistics_disabled<Eng: Send + Sync + 'static>(engine: &Eng) -> bool {
    super::provisioned_cluster(engine)
        .is_some_and(|cluster| cluster.writer_is_burstable())
}

/// The `IllegalArgumentException` payload for a statistics generation mode this service
/// does not support, naming the value that was wrong and the modes the member accepts.
pub fn unsupported_statistics_mode(mode: &str) -> IllegalArgumentException {
    super::unsupported_member_value(
        "mode",
        mode,
        crate::ops::types::STATISTICS_AUTO_GENERATION_MODE_VALUES,
    )
}
