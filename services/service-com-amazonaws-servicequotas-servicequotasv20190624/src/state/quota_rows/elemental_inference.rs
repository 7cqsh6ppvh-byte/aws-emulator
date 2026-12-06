// SPDX-License-Identifier: CC0-1.0

//! AWS Elemental Inference's published default-quota catalog.

use super::*;

/// The `Unit` this service publishes a COUNTED plane in: a count, which this service words
/// as `Count` rather than with the `None` most services publish a count under.
///
/// SOURCE: the recorded default-quota listing of this service code, which publishes both
/// its burst request-rate rows and its dictionary count in that unit. It is the unit of the
/// CLASS — this service's counted and rate planes alike — so one constant fills it and two
/// rows of the class cannot drift apart.
const ELEMENTAL_INFERENCE_COUNT_UNIT: &str = "Count";

/// One BURST request-rate plane of this service: how many calls of ONE operation may arrive
/// at once, as against the rate a caller may keep up.
///
/// Every member of such a row but the operation's own name and the limit is the same across
/// the class — named `Request rate for <Api>, in a burst`, published in this service's
/// count unit and as a quota that cannot be raised, where the DICTIONARY count of the same
/// service is published as adjustable — so one constructor fills it and two rows of the
/// class cannot drift apart. The sentence AWS publishes for the class is not among the data
/// available here, so a row of it carries none rather than one worded here.
fn burst_request_rate(code: &str, api_name: &str, burst: f64) -> QuotaRow {
    quota(format!("Request rate for {api_name}, in a burst"), burst)
        .code(code)
        .unit(ELEMENTAL_INFERENCE_COUNT_UNIT)
        .fixed()
}

/// AWS Elemental Inference's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `elemental-inference` service code,
/// which states the `QuotaCode` each of these quotas is published under, the name AWS words
/// it with, its limit, its unit and its adjustability, in the order that listing publishes
/// them: the account's dictionary count is published as adjustable and the burst request
/// rates as quotas that cannot be raised.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the rest of that
/// service's catalog: a code identifies ONE quota, so a row whose own published facts this
/// catalog cannot cite is not published at all.
pub(in crate::state) fn elemental_inference_quotas() -> Vec<QuotaRow> {
    vec![
        // The burst rate of the feed operations, and of the media the caller puts on a
        // feed: one row per operation this service throttles.
        burst_request_rate("L-108A9B78", "CreateFeed", 30.0),
        // The DICTIONARY plane of the account: a count published in the same unit as the
        // rate planes above, and as adjustable.
        quota("Total dictionaries per account", 10.0)
            .code("L-6FCCF60B")
            .unit(ELEMENTAL_INFERENCE_COUNT_UNIT),
        burst_request_rate("L-311DEE9A", "PutMedia", 5.0),
        burst_request_rate("L-F477E895", "DeleteFeed", 30.0),
    ]
}
