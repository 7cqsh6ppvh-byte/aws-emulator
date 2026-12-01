// SPDX-License-Identifier: CC0-1.0

//! AWS CloudShell's published default-quota catalog.

use super::*;

/// AWS CloudShell's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `cloudshell` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order, and the
/// unit of a row the listing states none for stays the unitless `None` every row starts
/// from.
///
/// The two rows whose sentence that data states publish it: the monthly usage allowance,
/// worded per account and Region, and the home directory's size, worded as the directory
/// itself. The retention window and the concurrency plane are the rows whose sentences it
/// does not state, so they publish none rather than wording of this catalog's own, which
/// a client would read as AWS's.
pub(in crate::state) fn cloudshell_quotas() -> Vec<QuotaRow> {
    vec![
        // The HOME DIRECTORY of a shell user: a size quota, measured in gigabytes rather
        // than counted, which AWS publishes as not adjustable. Its sentence names the
        // directory itself rather than the account and Region the usage row names.
        quota("Home directory size", 1.0)
            .code("L-91D31FC1")
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size of your shell's home directory."),
        // How much of the service an account may use in a billing month, which AWS
        // publishes as adjustable, worded as the hours the service may be used for in this
        // account and Region.
        quota("Monthly usage", 200.0)
            .code("L-937D704D")
            .describe(
                "The maximum number of hours that you can use AWS CloudShell per month in \
                 this account in the current Region.",
            ),
        // How long the service keeps a shell's home directory after its last use: a
        // retention window AWS publishes as not adjustable. Its sentence is not among the
        // data available here, so the row publishes none.
        quota("Data retention", 120.0).code("L-AFB6CE78").fixed(),
        // How many shells one account may have open at once. Its sentence is not among
        // that data either, so this row publishes none as well.
        quota("Concurrent shells", 10.0).code("L-C2A56602"),
    ]
}
