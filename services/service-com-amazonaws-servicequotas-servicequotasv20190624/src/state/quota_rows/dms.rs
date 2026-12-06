// SPDX-License-Identifier: CC0-1.0

//! AWS Database Migration Service's published default-quota catalog.

use super::*;

/// AWS Database Migration Service's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `dms` service code (the "Quotas
/// for AWS Database Migration Service" page of its User Guide), and the recorded
/// default-quota listing of that code for which `QuotaCode` names which quota, for the
/// value and adjustability each publishes, for the unit of a quota measured rather than
/// counted and for the `Description` the service publishes
/// under a code the listing states one for. The remaining codes that listing reports name
/// quotas whose published name or value no source available here states, and a code
/// identifies ONE quota, so those rows are left to the default-quota-set gap rather than
/// published under a guessed binding (see [`crate::state::descriptive_quota_code`]).
pub(in crate::state) fn dms_quotas() -> Vec<QuotaRow> {
    vec![
        // The data migrations of the account, published with the terse sentence this
        // service words that plane's text in.
        quota("Number of Data Migrations", 1000.0)
            .code("L-1AB41EE0")
            .describe("Maximum number of data migrations"),
        // The endpoint plane of one replication instance. The `Description` is this
        // catalog's own wording, in the form AWS's published quota descriptions take: the
        // service publishes one for this quota and its text is not among the data
        // available here.
        quota("Endpoints per instance", 100.0)
            .code("L-2146F1FD")
            .describe("The maximum number of endpoints allowed per replication instance."),
        // The CORE CAPACITY planes of the service, under the codes the recorded listing
        // binds them to and with the name, value, unit and adjustability it reports for
        // each: how many subnets one replication subnet group may hold (here), how many
        // migration tasks the account may hold (`L-7FD3593B`), how much replication storage
        // it may hold in total (`L-BBDCBDC8`, a size, so that row carries the unit AWS
        // measures it in rather than counting resources) and how many replication instances
        // it may hold (`L-C2341CDC`, whose sentence that listing states). The sentence AWS
        // publishes for the subnet and storage planes is not among the data available here,
        // so neither row carries one.
        quota("Subnets per subnet group", 60.0).code("L-4182EDE9"),
        // Three more planes of the account the recorded listing states the published name
        // and limit of: the replication SUBNET GROUPS beside the subnets of one of them
        // above, the instance profiles and the data providers of the migration planes. The
        // subnet-group plane is worded in the class the four sourced account planes of this
        // service are published in and the data-provider plane in the terse voice this
        // service words its `Number of …` planes in (`L-1AB41EE0` and `L-DE63148C` carry
        // the cited form of it), neither being a published sentence this catalog can cite;
        // the instance-profile plane publishes none at all.
        quota("Subnet groups", 60.0)
            .code("L-27B24FAD")
            .describe(
                "The maximum number of subnet groups allowed in this account in the current \
                 Region.",
            ),
        quota("Number of Instance Profiles", 60.0).code("L-D12045C2"),
        quota("Number of Data Providers", 1000.0)
            .code("L-9A47CA81")
            .describe("Maximum number of data providers"),
        // The data migrations of ONE migration project, which AWS publishes as a hard
        // limit of the project, and the migration projects of the account below. Each
        // carries the terse sentence the recorded listing reports under its own code, the
        // voice this service words its migration-project planes in.
        quota("Number of Data Migrations per Migration Project", 10.0)
            .code("L-62EFB27A")
            .fixed()
            .describe("Maximum number of data migrations allowed per migration project"),
        // The MIGRATION-TASK plane of the account, worded in the class the four sourced
        // account planes of this service are published in — the maximum of the plane allowed
        // in this account in the current Region. The published sentence for this code is not
        // among the data available here, so the class's wording stands in for it and is
        // replaced the moment that sentence can be sourced.
        quota("Task count", 600.0)
            .code("L-7FD3593B")
            .describe("The maximum number of tasks allowed in this account in the current Region."),
        quota("Total storage", 30_000.0)
            .code("L-BBDCBDC8")
            .unit("Gigabytes"),
        // The REPLICATION-INSTANCE plane of the account, with the sentence the recorded
        // listing states under this code — the voice this service words the counted planes
        // of an account in.
        quota("Replication instances", 60.0)
            .code("L-C2341CDC")
            .describe(
                "The maximum number of replication instances allowed in this account in the \
                 current Region.",
            ),
        quota("Event subscriptions", 60.0)
            .code("L-D97343A2")
            .describe("The maximum number of AWS DMS events that you can subscribe to."),
        quota("Number of Migration Projects", 50.0)
            .code("L-DE63148C")
            .describe("Maximum number of migration projects"),
        quota("Endpoint count", 1000.0)
            .code("L-E17328E9")
            .describe(
                "The maximum number of endpoints allowed in this account in the current Region.",
            ),
        quota("Serverless replications", 100.0)
            .code("L-E569F59D")
            .describe(
                "The maximum number of serverless replications allowed in this account in the \
                 current Region.",
            ),
        quota("Number of running Data Migrations", 500.0)
            .code("L-FBEA20FB")
            .describe("Maximum number of running data migrations simultaneously."),
        // The certificates of the account in the Region.
        quota("Certificate count", 100.0)
            .code("L-FE918D88")
            .describe(
                "The maximum number of certificates allowed in this account in the current \
                 Region.",
            ),
    ]
}
