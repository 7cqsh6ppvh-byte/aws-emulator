// SPDX-License-Identifier: CC0-1.0

//! AWS Device Farm's published default-quota catalog.

use super::*;

/// AWS Device Farm's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `devicefarm` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit, its unit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact.
pub(in crate::state) fn devicefarm_quotas() -> Vec<QuotaRow> {
    vec![
        // The UPLOAD-size plane: how large one uploaded file may be, measured in gigabytes
        // and published as NOT adjustable.
        quota("Uploaded file size", 4.0)
            .code("L-89F640E1")
            .unit("Gigabytes")
            .fixed(),
        // The CONCURRENCY plane of automation tests on the metered device pool, which AWS
        // publishes as adjustable.
        quota("Concurrency for automation tests on metered devices", 5.0).code("L-681D859E"),
    ]
}
