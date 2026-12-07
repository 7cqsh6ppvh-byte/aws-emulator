// SPDX-License-Identifier: CC0-1.0

//! AWS Control Tower's published default-quota catalog.

use super::*;

/// AWS Control Tower's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `controltower` service code, which
/// states which quota each `QuotaCode` names, the facts published under it and the
/// sentence published for it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order.
pub(in crate::state) fn controltower_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENCY planes of this service's two provisioning operations: how many
        // account operations may run at once, which AWS publishes as adjustable, and how
        // many organizational-unit operations may, which it publishes as not adjustable
        // and bounded to one at a time. The two planes are named almost alike and
        // measured alike, so each carries the sentence published under its OWN code — the
        // account one closing with the figure it is published at, the way that listing
        // words it.
        quota("Concurrent account operations quota", 5.0)
            .code("L-04D09B14")
            .describe(
                "The maximum number of concurrent account operations that can be performed at \
                 the same time. Maximum: 10",
            ),
        quota("Concurrent organization units (OUs) operations quota", 1.0)
            .code("L-6579BCE4")
            .fixed()
            .describe(
                "The maximum number of concurrent OU-related operations that can be performed \
                 at the same time.",
            ),
        // The account plane of ONE organizational unit, published as not adjustable. Its
        // published sentence states the CONSEQUENCE of exceeding it — the registration of
        // the organizational unit can no longer be performed — and points at the
        // documentation that states the per-OU account figures, so the row carries it
        // whole.
        quota("Number of accounts in a single OU quota", 1000.0)
            .code("L-E9464183")
            .fixed()
            .describe(
                "The maximum number of AWS Control Tower managed accounts that can be present \
                 in one OU. If you add accounts beyond this limit, the OU registration process \
                 in AWS Control Tower cannot be performed. To learn more about the number of \
                 accounts per OU, review Regions and Stackset Limitations in the AWS Control \
                 Tower documentation.",
            ),
    ]
}
