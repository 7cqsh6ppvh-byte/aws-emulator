// SPDX-License-Identifier: CC0-1.0

//! AWS App Studio's published default-quota catalog.

use super::*;

/// AWS App Studio's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `appstudio` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Both rows are published under the `L-` code AWS mints for them, in code order.
pub(in crate::state) fn appstudio_quotas() -> Vec<QuotaRow> {
    vec![
        // How many of the account's applications may be PUBLISHED, beside how many it
        // may hold at all — AWS publishes both as not adjustable, each with the sentence
        // the recorded listing states for it, which counts the plane per INSTANCE rather
        // than per account.
        quota("Published applications", 6.0)
            .code("L-45B0D852")
            .fixed()
            .describe(
                "The maximum number of applications published to the Testing or \
                 Production environment per instance in the current Region. For example, \
                 a single application published to both Testing and Production counts as \
                 two published applications.",
            ),
        quota("Applications", 20.0)
            .code("L-B07DC829")
            .fixed()
            .describe(
                "The maximum number of applications (published or otherwise) per instance \
                 in the current Region.",
            ),
    ]
}
