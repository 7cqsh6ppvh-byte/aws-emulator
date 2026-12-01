// SPDX-License-Identifier: CC0-1.0

//! Amazon Cognito Sync's published default-quota catalog.

use super::*;

/// Amazon Cognito Sync's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `cognito-sync` service code, which
/// states which quota each `QuotaCode` names, the facts published under it and the
/// sentence it is published with.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. A row
/// measured rather than counted states its measure in its `Unit`, and its sentence states
/// it in words.
pub(in crate::state) fn cognito_sync_quotas() -> Vec<QuotaRow> {
    vec![
        // How long a bulk publish must wait before the next one may be started, which
        // AWS publishes as not adjustable. Its sentence states the measure in words, the
        // way the measured rows below do.
        quota("Bulk publish wait time", 24.0)
            .code("L-239B0C0A")
            .fixed()
            .describe(
                "The maximum wait time for a bulk publish after a successful request in \
                 hours.",
            ),
        // The dataset plane of one identity.
        quota("Datasets per identity", 20.0)
            .code("L-2625A4A0")
            .describe("The maximum number of datasets per identity."),
        // A dataset's NAME is bounded as a size, in bytes, and AWS publishes that bound
        // as not adjustable; the dataset's own size is bounded in megabytes and is
        // adjustable.
        quota("Dataset name size", 128.0)
            .code("L-4CD747A5")
            .unit("Bytes")
            .fixed()
            .describe("The maximum size of a dataset name in bytes."),
        quota("Records per dataset", 1024.0)
            .code("L-97A9518B")
            .describe("The maximum number of records per dataset."),
        quota("Dataset size", 1.0)
            .code("L-C5EE478A")
            .unit("Megabytes")
            .describe("The maximum size of a dataset in megabytes."),
    ]
}
