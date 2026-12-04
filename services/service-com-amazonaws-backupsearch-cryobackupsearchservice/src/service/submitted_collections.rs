// SPDX-License-Identifier: CC0-1.0

//! What THIS service states about its own constraint clauses, and the operations it serves
//! through the layer that states them.
//!
//! # The rule
//!
//! A value outside a constraint the model declares is refused before any handler runs,
//! over one clause per violation naming the rejected VALUE, the member path it sat at and
//! the requirement it failed. The value is the only place the request's own input is
//! reported back, so a client comparing it against what it sent has to see its own input.
//!
//! A `@length` on a list is checked ON THE MEMBER, before the walk descends into the
//! elements, so the only rendering the framework has for the rejected value is a SUMMARY of
//! its size — `<n> items` — which is not a value any caller sent. AWS states the list
//! itself there, as its bracketed elements: `Value '[<element>, <element>, …]' at
//! '<member path>' failed to satisfy constraint: Member must have length less than or equal
//! to <max>`, with a list of strings rendered as those strings and a list of structures as
//! `<ShapeName>(<member>=<value>, …)`.
//!
//! # Why a per-operation layer
//!
//! [`Service::override_refusal`](smithy_server_runtime::Service::override_refusal) is
//! handed the violations alone and never the request they were found in, so the submitted
//! list cannot be recovered there. The wrapper is where it can: a per-operation layer,
//! which has the request and can re-read it.
//!
//! Nothing is re-implemented and no check is repeated in other words: the rule, the
//! wrapper, the collecting walk (which runs the protocol's own deserializer and the
//! framework's own `constraints::validate` and owns every bound on what one clause may
//! quote), each clause's own sentence and the envelope over them are the tree's shared ones
//! (`service_common::submitted_collections`). This file supplies only the fact that is this
//! service's own — the error code its constraint refusals carry — and which of its
//! operations are served through the pass. A refusal with no such clause is left to the
//! framework's own channel untouched, so a request this layer changes nothing about is
//! answered exactly as before.
//!
//! # Which operations are served through it
//!
//! `StartSearchJob` is the only operation of this model whose input declares a bounded
//! collection member, so it is the only one whose refusals can carry such a clause: its
//! `SearchScope` declares `BackupResourceTypes` (`@length 1..1`), `BackupResourceArns` and
//! `SourceResourceArns` (`@length 0..50`), and its `ItemFilters` declare `S3ItemFilters`
//! and `EBSItemFilters` (`@length 0..10`) whose filter objects declare the condition lists
//! (`@length 1..10`)
//! (`smithy_query(query="shape", shape="SearchScope,ItemFilters,S3ItemFilter,EBSItemFilter")`).
//! Every other input of this service carries only scalars, an unbounded `TagMap` or an
//! unbounded `TagKeys` list (`smithy_query(query="shape",
//! shape="TagResourceRequest,UntagResourceRequest,StartSearchResultExportJobInput")`), so
//! each resolves through the generated routing table and reads its body once.

use std::sync::Arc;

use service_common::submitted_collections::{StatedClause, StatedClauseTable};
use smithy_server_runtime::OperationRoutingTable;

/// The error code a constraint refusal of this service carries, which is the one the
/// framework's own renderer picks for it on this service's restJson1 protocol: the restated
/// message travels with the code it would have travelled with, because a client branches on
/// the code.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The operations served so that a constraint clause about a list member states the list
/// the request carried, each built from the SAME shared engine, so a wrapped operation
/// reads and writes the one store.
///
/// Keyed by the routing key the protocol resolves — the operation's own modelled name — so
/// a wrapped operation cannot land under a key the protocol never resolves.
pub(super) fn quoting_submitted_collections<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = StatedClauseTable::new(StatedClause::under(VALIDATION_EXCEPTION));
    table.quoting(crate::ops::start_search_job::StartSearchJob::new(Arc::clone(
        engine,
    )));
    table.finish()
}
