// SPDX-License-Identifier: CC0-1.0

//! Amazon CodeGuru Profiler's published default-quota catalog.

use super::*;

/// Amazon CodeGuru Profiler's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `codeguru-profiler` service code,
/// which states the `QuotaCode` the quota is published under, the name AWS words it with,
/// its limit, its unit, that it is adjustable and that it is counted per Region rather
/// than account-wide.
///
/// The row is published under the `L-` code AWS mints for it, and carries no
/// `Description`: the sentence AWS publishes for this quota is stated by no source
/// available here, and a row whose own published sentence is not citable carries none
/// rather than one worded here (the call [`super::maximum_number_phrase`] documents for
/// the whole catalog). It is filled in the moment that sentence can be sourced.
pub(in crate::state) fn codeguru_profiler_quotas() -> Vec<QuotaRow> {
    // The profiling-group plane of an account in one Region. The published name carries
    // its own closing full stop, which is reproduced as the listing states it: the name is
    // what a client matching on `QuotaName` finds the quota by.
    vec![quota("Number of profiling groups per account and region.", 500.0).code("L-DA8D4E8D")]
}
