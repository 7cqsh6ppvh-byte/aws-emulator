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
/// Every row publishes the sentence this service words its quota with: the monthly usage
/// allowance, worded per account and Region; the home directory's size, worded as the
/// directory itself; the retention window, worded as the DAYS the directory's data is
/// kept after a shell last used it; and the concurrency plane, worded as the shells that
/// may run at the same time in this account and Region.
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
        // retention window AWS publishes as not adjustable, worded as the DAYS the
        // directory's data is kept once a shell last accessed it — which is what the
        // unitless figure of this row counts.
        quota("Data retention", 120.0)
            .code("L-AFB6CE78")
            .fixed()
            .describe(
                "The number of days that the data in the home directory will be retained \
                 after a shell was last accessed.",
            ),
        // How many shells one account may have open at once, worded as the shells that may
        // run at the same time in this account and Region — the same account-and-Region
        // plane the usage row above is worded on.
        quota("Concurrent shells", 10.0)
            .code("L-C2A56602")
            .describe(
                "The maximum number of concurrent shells that you can run at the same time \
                 in this account in the current Region.",
            ),
    ]
}
