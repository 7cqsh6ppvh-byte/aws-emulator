// SPDX-License-Identifier: CC0-1.0

//! Data lineage NODES: the graph a PROCESSED lineage event contributes to, the historical
//! versions each node keeps, and the one lookup every node operation resolves an
//! identifier with.
//!
//! A posted OpenLineage run event is a report about one RUN: the job the run belongs to,
//! the run itself, and the datasets that run read and wrote
//! ([`super::RunEventSummary`]). PROCESSING that event is what turns the report into the
//! graph the lineage operations serve — one node per thing the event names, carrying the
//! neighbours the event states: the datasets a run READ are upstream of it, and the ones it
//! WROTE are downstream of it.
//!
//! A node is VERSIONED by the instant of the event that touched it: a later event naming
//! the same thing adds another version rather than replacing the node, and that sequence of
//! versions is the node's history ("Lists the history of the specified data lineage node",
//! smithy_query query="doc" shape="ListLineageNodeHistoryOutput"). Every version of one
//! node shares that node's `LineageNodeId` and differs by its `eventTimestamp` — exactly
//! the pair a `LineageNodeReference` names one version with (smithy_query
//! shape="LineageNodeReference").
//!
//! The nodes are materialised by the CLOCK, at the instant the posting event's processing
//! reaches its terminal status ([`super::settle_lineage_events`]), never by a read: a read
//! of the graph reports the nodes processing has already built, and builds none of its own.

use super::{date_time, Domain, LineageEvent, LineageName, RunEventSummary};
use std::collections::BTreeMap;

/// The type names of the nodes a processed OpenLineage run event contributes to.
///
/// A hand-written catalog: the lineage node TYPES are service-defined and the Smithy model
/// carries only the node shapes, so the names are written here, in the `amazon.datazone.`
/// namespace this service owns its own types in ([`super::SERVICE_FORM_TYPE_NAMESPACE`],
/// the prefix `FormTypeName`'s own pattern admits, smithy_query shape="FormTypeName").
/// There is one name per thing an OpenLineage run event reports: the datasets the run read
/// and wrote, the job, and the run itself.
pub const LINEAGE_NODE_TYPE_DATASET: &str = "amazon.datazone.DatasetNodeType";
/// The type of the node the `job` an OpenLineage run event names contributes.
pub const LINEAGE_NODE_TYPE_JOB: &str = "amazon.datazone.JobNodeType";
/// The type of the node the `run` an OpenLineage run event reports contributes.
pub const LINEAGE_NODE_TYPE_JOB_RUN: &str = "amazon.datazone.JobRunNodeType";

/// The `EdgeDirection` members (model enum `com.amazonaws.datazone#EdgeDirection`:
/// DOWNSTREAM | UPSTREAM) — which side of a node's edges a call asks about.
pub const EDGE_DIRECTION_UPSTREAM: &str = "UPSTREAM";
/// The other member of that same enum.
pub const EDGE_DIRECTION_DOWNSTREAM: &str = "DOWNSTREAM";

/// The `typeRevision` a lineage node reports for its type: the node types above are the
/// ones the service defines and it defines them once, so every node carries the first
/// revision of its type ([`super::FIRST_REVISION`]).
pub const LINEAGE_NODE_TYPE_REVISION: &str = super::FIRST_REVISION;

/// The separator between the parts of a node's `sourceIdentifier`.
///
/// An OpenLineage name is a namespace plus a name unique in it, and a run is one execution
/// of a job, so the identifier of each is its parts joined in that order — the same way
/// the namespaces OpenLineage itself uses (`s3://bucket`, `postgres://host:port`) separate
/// their parts.
const SOURCE_IDENTIFIER_SEPARATOR: char = '/';

/// The most datasets of ONE side of a run event that its graph records.
///
/// The model bounds what a node reports its neighbours as at 100 per side
/// (`LineageNodeReferenceList`, length max 100 — smithy_query query="operation"
/// operation="GetLineageNode"), so a run event that lists more datasets on one side than a
/// node can report neighbours for has its graph recorded for the first 100 of them.
pub const MAX_LINEAGE_NEIGHBORS: usize = 100;

/// The most lineage nodes this emulator keeps in one domain.
///
/// A CHOSEN ceiling, not a published quota: one posted event may name as many datasets as
/// its payload holds, so the per-domain node map has to be bounded or a post loop grows the
/// emulator's heap without limit. Past it, an event still adds versions to the nodes the
/// domain already holds and contributes no new ones.
pub const MAX_LINEAGE_NODES_PER_DOMAIN: usize = 2_000;

/// The most historical versions this emulator keeps of ONE lineage node.
///
/// A CHOSEN ceiling, with the same reason as the node count: a producer may post events
/// about one job for as long as it runs. The NEWEST versions are the ones kept — a history
/// reader asks what has happened to a node lately — so the oldest is dropped when a new
/// version takes this node past the ceiling.
pub const MAX_LINEAGE_NODE_VERSIONS: usize = 100;

/// One stored lineage node: what it is, the identifier the events name it by, and every
/// version of it this domain holds.
#[derive(Debug, Clone)]
pub struct LineageNode {
    /// The node's `LineageNodeId`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`] — the fixed-width
    /// alphanumeric body the model's `^[a-zA-Z0-9_-]{1,36}$` pattern admits (smithy_query
    /// shape="LineageNodeId"). Shared by every version of this node: a version is named by
    /// the id and the event instant together.
    pub id: String,
    pub domain_id: String,
    /// One of the [`LINEAGE_NODE_TYPE_DATASET`] … constants.
    pub type_name: String,
    /// The identifier the posted events name this node by: "the alternate ID of the data
    /// lineage node" (smithy_query query="doc" shape="LineageNodeItem"
    /// member="sourceIdentifier"), built by [`dataset_source_identifier`] and
    /// [`job_run_source_identifier`] from what the event stated.
    pub source_identifier: String,
    /// The name the event gave the thing this node stands for.
    pub name: Option<String>,
    /// When the FIRST event naming this node was processed, which is when the node came
    /// into being; every version of it reports this as its `createdAt`.
    pub created_at_ms: i64,
    pub created_by: String,
    /// The node's versions, keyed by the epoch-millisecond instant of the event each one
    /// came from and by that event's own identifier: a node gains ONE version per event
    /// that names it, and the event is part of the key so two events stating the SAME
    /// instant still make two versions. A `BTreeMap` keeps them in instant order, so a
    /// history reads in one stable order and a pagination token can resume from a key.
    pub versions: BTreeMap<(i64, String), LineageNodeVersion>,
}

impl LineageNode {
    /// Whether `identifier` addresses this node.
    ///
    /// "Both, a lineage node identifier generated by Amazon DataZone and a
    /// sourceIdentifier of the lineage node are supported" (smithy_query query="doc"
    /// shape="GetLineageNodeInput" member="identifier"), so a call reaches a node either by
    /// the id the service minted for it or by the identifier the events name it by. The one
    /// rule every node operation resolves an identifier with.
    ///
    /// A RUN is named by one more identifier, and by the same rule: OpenLineage requires a
    /// `runId` to be unique across runs, so that id names the run on its own as much as it
    /// does inside the job-qualified identifier the node reports, and both address the one
    /// run. Nothing else is named by a part of its identifier — a dataset's name is unique
    /// only inside the namespace the event stated it in, so the name alone names no node.
    #[must_use]
    pub fn addressed_by(&self, identifier: &str) -> bool {
        self.id == identifier
            || self.source_identifier == identifier
            || (self.type_name == LINEAGE_NODE_TYPE_JOB_RUN
                && self.name.as_deref() == Some(identifier))
    }

    /// This node at `version`, as the modelled `LineageNodeSummary` a history reports one
    /// version with.
    ///
    /// Every member is read off the stored node and the stored version, so two operations
    /// cannot describe one version differently.
    #[must_use]
    pub fn version_summary(
        &self,
        version: &LineageNodeVersion,
    ) -> crate::ops::types::LineageNodeSummary {
        crate::ops::types::LineageNodeSummary {
            domain_id: self.domain_id.clone(),
            id: self.id.clone(),
            type_name: self.type_name.clone(),
            type_revision: Some(LINEAGE_NODE_TYPE_REVISION.to_string()),
            name: self.name.clone(),
            // An OpenLineage run event states no description for the things it names, so
            // there is none to report until something else describes the node.
            description: None,
            source_identifier: Some(self.source_identifier.clone()),
            event_timestamp: Some(date_time(version.event_timestamp_ms)),
            created_at: Some(date_time(self.created_at_ms)),
            created_by: Some(self.created_by.clone()),
            updated_at: Some(date_time(version.recorded_at_ms)),
            updated_by: Some(version.recorded_by.clone()),
        }
    }

    /// Record `version` on this node, and re-apply [`MAX_LINEAGE_NODE_VERSIONS`].
    ///
    /// The graph a version reports is what was known about this node AT that instant, so it
    /// carries the neighbours the versions before it already stated: the datasets
    /// OpenLineage reports for one run accumulate across the events of that run, so an
    /// event reporting a later state of a run does not un-read what the run had read.
    fn record_version(&mut self, mut version: LineageNodeVersion) {
        let key = (
            version.event_timestamp_ms,
            version.source_event_id.clone(),
        );
        if let Some((_, earlier)) = self.versions.range(..key.clone()).next_back() {
            merge_neighbors(&mut version.upstream_node_ids, &earlier.upstream_node_ids);
            merge_neighbors(&mut version.downstream_node_ids, &earlier.downstream_node_ids);
        }
        self.versions.insert(key, version);
        while self.versions.len() > MAX_LINEAGE_NODE_VERSIONS {
            let Some(oldest) = self.versions.keys().next().cloned() else {
                break;
            };
            self.versions.remove(&oldest);
        }
    }
}

/// Add every neighbour of `earlier` that `into` does not already name, up to the bound a
/// node reports its neighbours by ([`MAX_LINEAGE_NEIGHBORS`]).
fn merge_neighbors(into: &mut Vec<String>, earlier: &[String]) {
    for id in earlier {
        if into.len() >= MAX_LINEAGE_NEIGHBORS {
            return;
        }
        if !into.contains(id) {
            into.push(id.clone());
        }
    }
}

/// The key one version is ordered and paged by: the instant of the event that made it and
/// that event's own identifier, which is the key its node holds it under.
///
/// The separator is a NUL, which no identifier this service mints admits, so the key cannot
/// be ambiguous between its two parts.
#[must_use]
pub fn lineage_version_page_key(version: &LineageNodeVersion) -> String {
    format!(
        "{}\u{0}{}",
        version.event_timestamp_ms, version.source_event_id
    )
}

/// The (instant, event) pair a page key names, or `None` when it is not one of these keys.
#[must_use]
pub fn lineage_version_resume_key(key: &str) -> Option<(i64, String)> {
    let (instant, event) = key.split_once('\u{0}')?;
    Some((instant.parse().ok()?, event.to_string()))
}

/// One historical version of a lineage node: the instant of the event that made it, the
/// neighbours that event stated, and what the event said about the run.
#[derive(Debug, Clone)]
pub struct LineageNodeVersion {
    /// The `eventTimestamp` this version stands at: the instant the posted event stated,
    /// which is what orders a node's history.
    pub event_timestamp_ms: i64,
    /// When this version was RECORDED — the instant the posting event's processing
    /// completed, which is what the version reports as its `updatedAt`.
    pub recorded_at_ms: i64,
    pub recorded_by: String,
    /// The nodes this one is downstream OF at this version: for a dataset the run wrote,
    /// the run that wrote it and the job that run belongs to; for the run and the job, the
    /// datasets the run read.
    pub upstream_node_ids: Vec<String>,
    /// The nodes this one is upstream OF at this version: the mirror of
    /// [`Self::upstream_node_ids`], so every edge the event states appears on both of its
    /// ends.
    pub downstream_node_ids: Vec<String>,
    /// The `OpenLineageRunState` the event stated, when it stated one (smithy_query
    /// shape="OpenLineageRunState"): the state the run had reached at this instant, which
    /// is what makes one version of a job run node differ from the next.
    pub run_state: Option<String>,
    /// The `LineageEventIdentifier` of the event this version came from, so the version a
    /// given event contributed is still identifiable once it is stored.
    pub source_event_id: String,
}

impl LineageNodeVersion {
    /// Whether this version has a neighbour in `direction`, an `EdgeDirection` member
    /// (smithy_query shape="EdgeDirection").
    ///
    /// What the direction filter of a history selects on: "if direction is UPSTREAM, the
    /// ListLineageNodeHistory API responds with historical versions with upstream
    /// neighbors only" (smithy_query query="doc" shape="ListLineageNodeHistoryInput"
    /// member="direction").
    #[must_use]
    pub fn has_neighbor(&self, direction: &str) -> bool {
        match direction {
            EDGE_DIRECTION_UPSTREAM => !self.upstream_node_ids.is_empty(),
            EDGE_DIRECTION_DOWNSTREAM => !self.downstream_node_ids.is_empty(),
            // A direction outside the modelled member set selects nothing; the handlers
            // refuse one before they reach a version.
            _ => false,
        }
    }
}

/// The `sourceIdentifier` of the node an OpenLineage dataset or job name contributes: the
/// namespace it is unique in and the name, joined — and the name alone for an event that
/// states no namespace, because then the name is all the event gave the thing.
#[must_use]
pub fn dataset_source_identifier(name: &LineageName) -> String {
    match name.namespace.as_deref() {
        Some(namespace) => format!("{namespace}{SOURCE_IDENTIFIER_SEPARATOR}{}", name.name),
        None => name.name.clone(),
    }
}

/// The `sourceIdentifier` of the node a `run` contributes: the job's identifier and the
/// `runId`, joined the same way — a run is one execution OF a job, so its identifier
/// extends the job's rather than standing alone, and two jobs that happen to report the
/// same `runId` still name two runs.
#[must_use]
pub fn job_run_source_identifier(job: &LineageName, run_id: &str) -> String {
    format!(
        "{}{SOURCE_IDENTIFIER_SEPARATOR}{run_id}",
        dataset_source_identifier(job)
    )
}

/// One node of the graph an event contributes: what it is, and what it is called.
#[derive(Debug, Clone)]
pub struct PlannedLineageNode {
    pub type_name: &'static str,
    pub source_identifier: String,
    pub name: String,
}

impl PlannedLineageNode {
    /// What makes two planned nodes the SAME node: its type and the identifier the events
    /// name it by.
    fn same_as(&self, other: &Self) -> bool {
        self.type_name == other.type_name && self.source_identifier == other.source_identifier
    }
}

/// The nodes and the edges ONE processed run event contributes.
///
/// The event reports that a run of a job read some datasets and wrote others, so the graph
/// it states is `inputs -> run -> outputs` together with `inputs -> job -> outputs`: the
/// run did the reading and the writing, and the job it belongs to is what reads and writes
/// them. Every edge is recorded on both of its ends, so a traversal from either side of it
/// finds the other.
#[derive(Debug, Clone)]
pub struct LineageNodePlan {
    pub inputs: Vec<PlannedLineageNode>,
    pub outputs: Vec<PlannedLineageNode>,
    pub job: PlannedLineageNode,
    pub job_run: PlannedLineageNode,
}

impl LineageNodePlan {
    /// Every DISTINCT node of the plan, in the order the event named them: the datasets the
    /// run read, the ones it wrote, the job, then the run. A dataset an event lists on both
    /// sides is one node, and appears once here.
    #[must_use]
    pub fn distinct(&self) -> Vec<&PlannedLineageNode> {
        let mut distinct: Vec<&PlannedLineageNode> = Vec::new();
        for planned in self
            .inputs
            .iter()
            .chain(self.outputs.iter())
            .chain([&self.job, &self.job_run])
        {
            if !distinct.iter().any(|kept| kept.same_as(planned)) {
                distinct.push(planned);
            }
        }
        distinct
    }
}

/// The graph the run event `summary` reports, as the nodes and edges to record for it.
#[must_use]
pub fn lineage_node_plan(summary: &RunEventSummary) -> LineageNodePlan {
    LineageNodePlan {
        inputs: summary
            .inputs
            .iter()
            .take(MAX_LINEAGE_NEIGHBORS)
            .map(dataset_node)
            .collect(),
        outputs: summary
            .outputs
            .iter()
            .take(MAX_LINEAGE_NEIGHBORS)
            .map(dataset_node)
            .collect(),
        job: PlannedLineageNode {
            type_name: LINEAGE_NODE_TYPE_JOB,
            source_identifier: dataset_source_identifier(&summary.job),
            name: summary.job.name.clone(),
        },
        job_run: PlannedLineageNode {
            type_name: LINEAGE_NODE_TYPE_JOB_RUN,
            source_identifier: job_run_source_identifier(&summary.job, &summary.run_id),
            // A run is named by the `runId` the event reports it under: that is the only
            // name an OpenLineage run carries.
            name: summary.run_id.clone(),
        },
    }
}

/// The node one dataset an event listed contributes.
fn dataset_node(name: &LineageName) -> PlannedLineageNode {
    PlannedLineageNode {
        type_name: LINEAGE_NODE_TYPE_DATASET,
        source_identifier: dataset_source_identifier(name),
        name: name.name.clone(),
    }
}

/// What the clock needs from a processed lineage event to build its nodes: the event's own
/// identity, the instant it stated, the instant its processing finished, who posted it, and
/// what the service read out of it.
///
/// Taken off the stored event rather than cloning it, so building a graph never copies the
/// posted payload.
#[derive(Debug, Clone)]
pub struct ProcessedLineageEvent {
    pub id: String,
    pub event_timestamp_ms: i64,
    /// When the event's processing finished: the instant the clock owed that step
    /// ([`LineageEvent::processing_completed_at_ms`]), which is what the nodes it builds
    /// report as their own instants, so they do not vary with when a caller polls.
    pub completed_at_ms: i64,
    pub created_by: String,
    pub summary: RunEventSummary,
}

impl ProcessedLineageEvent {
    /// The processed event `event` is, as the clock needs it.
    #[must_use]
    pub fn of(event: &LineageEvent) -> Self {
        Self {
            id: event.id.clone(),
            event_timestamp_ms: event.event_time_ms,
            // An event this is built for has reached its terminal status, so it carries the
            // instant that happened at; the post's own instant is what is left if it
            // somehow does not.
            completed_at_ms: event
                .processing_completed_at_ms
                .unwrap_or(event.created_at_ms),
            created_by: event.created_by.clone(),
            summary: event.summary.clone(),
        }
    }
}

/// The oldest event of `domain` whose processing is finished and whose nodes are not
/// recorded yet, when the domain holds one.
///
/// Oldest FIRST (by the instant the events stated), so a domain several spans behind builds
/// its graph in the order the events happened and the newest event's version of a node is
/// the last one recorded.
#[must_use]
pub fn next_unrecorded_lineage_event(domain: &Domain) -> Option<ProcessedLineageEvent> {
    domain
        .lineage_events
        .values()
        .filter(|event| {
            event.processing_status == super::LINEAGE_EVENT_PROCESSING_STATUS_SUCCESS
                && !event.nodes_recorded
        })
        .min_by_key(|event| (event.event_time_ms, event.id.as_str()))
        .map(ProcessedLineageEvent::of)
}

/// How many nodes of `event`'s graph `domain` does not hold yet: how many ids the clock has
/// to mint before [`record_lineage_nodes`] can record it.
#[must_use]
pub fn missing_lineage_node_count(domain: &Domain, event: &ProcessedLineageEvent) -> usize {
    lineage_node_plan(&event.summary)
        .distinct()
        .iter()
        .filter(|planned| stored_node_id(domain, planned).is_none())
        .count()
}

/// The id of the stored node `planned` names, when `domain` already holds it.
///
/// A linear scan, deliberately: the node map is bounded by
/// [`MAX_LINEAGE_NODES_PER_DOMAIN`], and one identity rule shared with
/// [`record_lineage_nodes`] is worth more than a second index to keep in step.
fn stored_node_id(domain: &Domain, planned: &PlannedLineageNode) -> Option<String> {
    domain
        .lineage_nodes
        .values()
        .find(|node| {
            node.type_name == planned.type_name
                && node.source_identifier == planned.source_identifier
        })
        .map(|node| node.id.clone())
}

/// Record the nodes and edges `event` contributes to `domain`, using `minted` as the ids of
/// the nodes the domain does not hold yet ([`missing_lineage_node_count`] of them).
///
/// The one place a lineage node or one of its versions is created, so no later path can
/// shape the graph differently. A node the domain already holds KEEPS its id and gains a
/// version at this event's instant: that sequence of versions is the node's history. Every
/// instant the graph reports is the one the event's processing finished at
/// ([`ProcessedLineageEvent::completed_at_ms`]), so it does not depend on when a caller
/// settled the clock.
pub fn record_lineage_nodes(
    domain: &mut Domain,
    event: &ProcessedLineageEvent,
    mut minted: Vec<String>,
) {
    let plan = lineage_node_plan(&event.summary);
    let completed_at = event.completed_at_ms;

    // Every node of the plan resolved to its id: the one the domain already holds for it,
    // or a minted one for a node this event is the first to name. Past the ceiling on what
    // a domain keeps, a new node is not created at all and the event records no version for
    // it — the nodes the domain does hold still get theirs.
    let mut resolved: Vec<(&PlannedLineageNode, String)> = Vec::new();
    for planned in plan.distinct() {
        let id = match stored_node_id(domain, planned) {
            Some(id) => id,
            None => {
                if domain.lineage_nodes.len() >= MAX_LINEAGE_NODES_PER_DOMAIN {
                    continue;
                }
                let Some(id) = minted.pop() else {
                    continue;
                };
                domain.lineage_nodes.insert(
                    id.clone(),
                    LineageNode {
                        id: id.clone(),
                        domain_id: domain.id.clone(),
                        type_name: planned.type_name.to_string(),
                        source_identifier: planned.source_identifier.clone(),
                        name: Some(planned.name.clone()),
                        created_at_ms: completed_at,
                        created_by: event.created_by.clone(),
                        versions: BTreeMap::new(),
                    },
                );
                id
            }
        };
        resolved.push((planned, id));
    }

    // The ends of the edges the event states: the datasets the run read, the ones it wrote,
    // and the pair (the run, and the job it belongs to) that did the reading and writing.
    let input_ids = resolved_ids(&resolved, &plan.inputs);
    let output_ids = resolved_ids(&resolved, &plan.outputs);
    let run_ids = resolved_ids(
        &resolved,
        &[plan.job.clone(), plan.job_run.clone()],
    );

    for (planned, id) in &resolved {
        let is_input = plan.inputs.iter().any(|input| input.same_as(planned));
        let is_output = plan.outputs.iter().any(|output| output.same_as(planned));
        let is_run = plan.job.same_as(planned) || plan.job_run.same_as(planned);

        // A dataset the run WROTE is downstream of the run that wrote it; one the run READ
        // is upstream of it; and the run and its job sit between the two sides. A dataset
        // an event lists on both sides has neighbours on both.
        let mut upstream: Vec<String> = Vec::new();
        let mut downstream: Vec<String> = Vec::new();
        if is_output {
            upstream.extend(run_ids.iter().cloned());
        }
        if is_input {
            downstream.extend(run_ids.iter().cloned());
        }
        if is_run {
            upstream.extend(input_ids.iter().cloned());
            downstream.extend(output_ids.iter().cloned());
        }
        upstream.retain(|neighbor| neighbor != id);
        downstream.retain(|neighbor| neighbor != id);
        // What a node reports its neighbours as is bounded per side, so the edges one event
        // states are kept up to that bound ([`MAX_LINEAGE_NEIGHBORS`]).
        upstream.truncate(MAX_LINEAGE_NEIGHBORS);
        downstream.truncate(MAX_LINEAGE_NEIGHBORS);

        let Some(node) = domain.lineage_nodes.get_mut(id) else {
            continue;
        };
        node.record_version(LineageNodeVersion {
            event_timestamp_ms: event.event_timestamp_ms,
            recorded_at_ms: completed_at,
            recorded_by: event.created_by.clone(),
            upstream_node_ids: upstream,
            downstream_node_ids: downstream,
            run_state: event.summary.event_type.clone(),
            source_event_id: event.id.clone(),
        });
    }
}

/// The ids `resolved` holds for `wanted`, once each and in the order they were named.
fn resolved_ids(
    resolved: &[(&PlannedLineageNode, String)],
    wanted: &[PlannedLineageNode],
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for planned in wanted {
        let Some((_, id)) = resolved.iter().find(|(kept, _)| kept.same_as(planned)) else {
            continue;
        };
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

/// The node of `domain` that `identifier` addresses, when the domain holds one.
///
/// The one lookup every lineage node operation resolves its `identifier` with
/// ([`LineageNode::addressed_by`]), so none of them can reach a node the others cannot.
/// A request carries no node TYPE, so an identifier two nodes of different types happen to
/// share resolves to the one the domain holds first, which is stable across reads: the map
/// is keyed by the minted id, so it is the node that was named first.
#[must_use]
pub fn lineage_node<'a>(domain: &'a Domain, identifier: &str) -> Option<&'a LineageNode> {
    domain
        .lineage_nodes
        .values()
        .find(|node| node.addressed_by(identifier))
}
