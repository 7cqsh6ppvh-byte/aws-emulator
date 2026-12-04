// SPDX-License-Identifier: CC0-1.0

//! Amazon VPC IP Address Manager's published default-quota catalog, under the `ec2-ipam`
//! service code.

use super::*;

/// Amazon VPC IP Address Manager's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `ec2-ipam` service code, which states
/// the `QuotaCode` each quota is published under, the name AWS words it with, the sentence
/// AWS publishes for it where that listing states one, its limit and its adjustability.
///
/// Every row is published under the `L-` code AWS mints for it, with the members that
/// listing states for it. The other quotas that listing carries — the ones under a code
/// whose published name and limit no source available here states — are left to the
/// default-quota-set gap rather than published under a guessed fact.
pub(in crate::state) fn ec2_ipam_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONTIGUOUS-BLOCK plane of the IPv4 address space, the row this service's
        // listing publishes first, under the name AWS words it with — reproduced with its
        // own abbreviation, since the name is what a client matching on `QuotaName` finds
        // the quota by — and with the sentence that names the Region the blocks are
        // allocated in.
        quota("Max IPv4 Contig Blocks", 2.0)
            .code("L-E9C7F47C")
            .describe(
                "The maximum number of IPv4 contiguous blocks that you can allocate in \
                 this region.",
            ),
        // The pool-DEPTH plane: how deep one IPAM pool may be nested, published as
        // adjustable, with the sentence that states the depth rather than a count of
        // resources.
        quota("IPAM pool depth", 10.0)
            .code("L-047C0565")
            .describe("The maximum depth of pools in IPAM."),
        // The CIDR plane of ONE pool and the pool plane of ONE scope, both published as
        // adjustable: the two planes a client nesting pools and allocating CIDRs reads.
        quota("CIDRs per IPAM pool", 50.0).code("L-0BC051D6"),
        quota("Pools per IPAM scope", 50.0).code("L-7319AFC3"),
        // The contiguous-BLOCK SIZE planes of the two address families: the prefix length
        // one allocation may be, published as NOT adjustable. These are sizes rather than
        // counts, so neither carries the counted sentence of the IPv4 block row above, and
        // neither row's own published sentence is among the data available here.
        quota("Max IPv4 Contig Block Size", 28.0)
            .code("L-9661390E")
            .fixed(),
        quota("Max IPv6 Contig Block Size", 52.0)
            .code("L-67900804")
            .fixed(),
    ]
}
