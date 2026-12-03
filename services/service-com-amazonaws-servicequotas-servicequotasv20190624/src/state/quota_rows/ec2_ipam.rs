// SPDX-License-Identifier: CC0-1.0

//! Amazon VPC IP Address Manager's published default-quota catalog, under the `ec2-ipam`
//! service code.

use super::*;

/// Amazon VPC IP Address Manager's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `ec2-ipam` service code, which states
/// the `QuotaCode` each quota is published under, the name AWS words it with, its limit and
/// its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it. The other quotas that
/// listing carries — the ones under a code whose published name and limit no source
/// available here states — are left to the default-quota-set gap rather than published
/// under a guessed fact.
pub(in crate::state) fn ec2_ipam_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONTIGUOUS-BLOCK plane of the IPv4 address space, the row this service's
        // listing publishes first, under the name AWS words it with — reproduced with its
        // own abbreviation, since the name is what a client matching on `QuotaName` finds
        // the quota by.
        quota("Max IPv4 Contig Blocks", 2.0).code("L-E9C7F47C"),
        // The pool-DEPTH plane: how deep one IPAM pool may be nested, published as
        // adjustable.
        quota("IPAM pool depth", 10.0).code("L-047C0565"),
    ]
}
