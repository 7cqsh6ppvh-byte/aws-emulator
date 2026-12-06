// SPDX-License-Identifier: CC0-1.0

//! Amazon DocumentDB Elastic Clusters' published default-quota catalog.

use super::*;

/// Amazon DocumentDB Elastic Clusters' published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `docdb-elastic` service code, which
/// states the `QuotaCode` each quota is published under, the name AWS words it with, its
/// limit and its adjustability, in the order that listing publishes them.
///
/// Every row is published under the `L-` code AWS mints for it. The sentence AWS publishes
/// for each of these quotas is not among the data available here, so a row carries none
/// rather than one worded here (see the module header).
pub(in crate::state) fn docdb_elastic_quotas() -> Vec<QuotaRow> {
    vec![
        // The SNAPSHOT plane of the account: the snapshots a caller may take by hand, as
        // against the automatic ones the service keeps.
        quota("Manual cluster snapshots", 20.0).code("L-00CE4D32"),
        // The two account planes of the elastic-cluster fleet: how many clusters an
        // account may hold, and the vCPUs they may add up to.
        quota("Elastic clusters", 20.0).code("L-B3699347"),
        quota("Elastic clusters vCPU limit", 1024.0).code("L-BA054AA8"),
        // The planes this service publishes as ones that cannot be raised: the shards of
        // ONE cluster, and the tags of one resource.
        quota("Shards per elastic cluster", 32.0)
            .code("L-5CF76496")
            .fixed(),
        quota("Tags per resource", 50.0).code("L-A5B61A35").fixed(),
    ]
}
