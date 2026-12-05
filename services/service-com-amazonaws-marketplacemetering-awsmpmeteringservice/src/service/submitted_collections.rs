// SPDX-License-Identifier: CC0-1.0

//! The facts THIS service states about its own boundary constraint clauses.
//!
//! A clause about a COLLECTION member quotes the collection the request carried — a list as
//! its elements in brackets, a structure as `Shape(member=value, …)` — where the framework's
//! own validating walk has only a summary of the collection's size (`<n> items`), which is
//! text no caller sent. That restoring rule, the per-operation wrapper it needs (the refusal
//! seam is handed the violations alone and never the request), every bound on what one clause
//! may quote and every sentence in the clause live in `service-common`
//! ([`::service_common::submitted_collections`]), so two services cannot disagree about how
//! one collection is quoted.
//!
//! What is this service's own is stated here, and it is three things: the error code its
//! constraint refusals carry, the form a STRUCTURE is printed in inside the value a clause
//! quotes, and the rendering an INSTANT takes there. Its recordings show the form the
//! server-side validation layer prints — every member that layer's own request type carries,
//! with one the request left unset as `null`, which for a `UsageRecord` is the members the
//! model declares plus the record's billable resource no caller can set
//! ([`PRINTED_USAGE_RECORD`]) — and a `UsageRecord` carries the instant it reports usage at,
//! so a clause quoting a batch of them quotes that instant too, as a printed DATE rather than
//! in the modelled wire form ([`::service_common::validation::printed_instant`], the tree's
//! one home for that form).

use ::service_common::submitted_collections::StatedClause;
use ::service_common::validation::{printed_instant, PrintedMembers, PrintedStructures};

/// The error code a constraint refusal of this service carries — the code the framework's own
/// refusal channel picks for the class on this `awsJson1_1` service, restated because a chosen
/// message has to travel with the code a client branches on.
pub const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The members this service's validation layer prints a `UsageRecord` with, in the order it
/// prints them.
///
/// The first eight are the members the model declares, in declaration order
/// (`smithy_query(query="shape", shape="UsageRecord")`: `Timestamp`, `CustomerIdentifier`,
/// `Dimension`, `Quantity`, `QuantityAsDecimal`, `UsageAllocations`, `CustomerAWSAccountId`,
/// `LicenseArn`), each spelled as a clause spells a member. The last is the one the printed
/// object carries beyond them: the record's billable resource, a member of that layer's own
/// request type which no caller can set, so it always prints unset.
const PRINTED_USAGE_RECORD: PrintedMembers = &[(
    "UsageRecord",
    &[
        "timestamp",
        "customerIdentifier",
        "dimension",
        "quantity",
        "quantityAsDecimal",
        "usageAllocations",
        "customerAWSAccountId",
        "licenseArn",
        "resource",
    ],
)];

/// What this service states about its own constraint clauses.
#[must_use]
pub fn stated_clause() -> StatedClause {
    StatedClause::under(VALIDATION_EXCEPTION)
        .printing_structures(PrintedStructures::MembersPrinted(PRINTED_USAGE_RECORD))
        .printing_instants(printed_instant)
}
