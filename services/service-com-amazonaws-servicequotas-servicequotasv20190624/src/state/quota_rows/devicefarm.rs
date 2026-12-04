// SPDX-License-Identifier: CC0-1.0

//! AWS Device Farm's published default-quota catalog.

use super::*;

/// AWS Device Farm's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `devicefarm` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, the
/// sentence AWS publishes for it where that listing states one, its limit, its unit and
/// its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it, with the members that
/// listing states for it. The other quotas that listing carries — the ones under a code
/// whose published name and limit no source available here states — are left to the
/// default-quota-set gap rather than published under a guessed fact.
pub(in crate::state) fn devicefarm_quotas() -> Vec<QuotaRow> {
    vec![
        // The UPLOAD-size plane: how large one uploaded file may be, measured in gigabytes
        // and published as NOT adjustable, with the sentence that states the measured
        // plane rather than a count.
        quota("Uploaded file size", 4.0)
            .code("L-89F640E1")
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size of a file to be uploaded."),
        // The CONCURRENCY plane of automation tests on the metered device pool, which AWS
        // publishes as adjustable, worded as a count of the devices running at once.
        quota("Concurrency for automation tests on metered devices", 5.0)
            .code("L-681D859E")
            .describe(
                "The maximum number of concurrent metered devices running automation \
                 tests.",
            ),
        // The remote-access planes of the metered device pool, and the per-device run
        // timeout: the concurrency AWS publishes as adjustable, the two durations in
        // minutes as NOT adjustable. None of their own published sentences is among the
        // data available here, so each carries none rather than one worded here — the
        // concurrency sentence of the automation plane above names the automation tests it
        // is published for and states nothing about remote access.
        quota("Test run timeout per device in minutes", 150.0)
            .code("L-4FE0AE8D")
            .fixed(),
        quota("Remote access session length in minutes", 150.0)
            .code("L-BEA71E6C")
            .fixed(),
        quota("Concurrency for remote access on metered devices", 2.0).code("L-F73D98D4"),
    ]
}
