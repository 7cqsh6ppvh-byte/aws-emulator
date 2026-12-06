// SPDX-License-Identifier: CC0-1.0

//! Amazon Redshift's published default-quota catalog.

use super::*;

/// The sentence this service publishes for a plane of the ACCOUNT: what the plane counts,
/// for the account in the Region the catalog is read in.
///
/// SOURCE: the recorded default-quota listing of `redshift`, which states exactly this
/// sentence around each plane's own counted phrase for the subnet-group plane (`The maximum
/// number of subnet groups for this account in the current AWS Region.`), the security-group
/// plane and the parameter-group plane. One builder fills the form so two planes of the
/// account cannot drift apart.
fn account_region_sentence(counted: &str) -> String {
    format!("The maximum number of {counted} for this account in the current AWS Region.")
}

/// Amazon Redshift's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `redshift` service code (the
/// "Quotas and limits in Amazon Redshift" page of the Amazon Redshift Management
/// Guide), and the recorded default-quota listing of that code for which `QuotaCode`
/// names which quota. Redshift publishes planes of the CLUSTER and of the database
/// inside it beside the account's own, which is why the rows are named for the thing
/// the quota counts rather than for a resource type. The rest of the service's
/// published catalog names no quota this catalog can cite under the remaining codes
/// that listing reports, so those rows are left to the default-quota-set gap rather
/// than published under a guessed binding (see [`super::descriptive_quota_code`]).
///
/// That listing does state ten further quotas of this service: the RA3 node plane of a
/// cluster (`L-93AC8AE6`, published as adjustable, with the sentence it states for it), the
/// query SLOTS the account's user-defined manual WLM queues share (`L-24D7B305`, with the
/// sentence it states for it), the SUBNET-GROUP plane of the account (`L-BE12F428`, at the
/// limit and with the sentence it states for it), its RESERVED NODES (`L-58C8C0E8`), its
/// EVENT SUBSCRIPTIONS (`L-2B30DCFE`), its SECURITY GROUPS (`L-890444C0`, published as
/// adjustable), its PARAMETER GROUPS (`L-A3830BB3`), the SUBNETS one subnet group may hold
/// (`L-6C6B6042`), the CONNECTIONS a cluster of RA3 nodes may carry (`L-7CB1CC00`, published
/// as NOT adjustable) and the snapshot-sharing plane of one KMS key (`L-7097B286`, published
/// as NOT adjustable and with the sentence it states for it), so those are published here
/// under those codes. The sentence of a plane of the ACCOUNT is published through
/// [`account_region_sentence`], the form that listing states for those planes; a sentence it
/// does not state at all is worded around the plane's own counted phrase and marked where the
/// row is built.
pub(in crate::state) fn redshift_quotas() -> Vec<QuotaRow> {
    vec![
        // The STORED-PROCEDURE plane of a database, which the recorded listing publishes
        // under this code as NOT adjustable at its published default, with the sentence it
        // states for it: the plane is worded as the procedures themselves, without naming
        // the database they belong to.
        quota("Stored procedures in a database", 10_000.0)
            .code("L-21B48DE6")
            .fixed()
            .describe("The maximum number of stored procedures."),
        // The query SLOTS the account's user-defined manual WLM queues share — the queries
        // they may run together — published under the code, at the limit and with the
        // sentence the recorded listing states for it, and as not adjustable: the slot count
        // is a property of workload management rather than an account allowance.
        quota(
            "Concurrency level (query slots) for all user-defined manual WLM queues",
            50.0,
        )
        .code("L-24D7B305")
        .fixed()
        .describe(
            "The maximum query slots for all user-defined queues defined by manual workload \
             management.",
        ),
        // The EVENT-SUBSCRIPTION plane of the account, published under the code and at the
        // limit the recorded listing states for it, in the voice this service words a plane
        // of the account's Region with.
        quota("Event subscriptions", 20.0)
            .code("L-2B30DCFE")
            .describe(&account_region_sentence("event subscriptions")),
        // The RESERVED-NODE plane of the account, published under the code and at the limit
        // the recorded listing states for it: the nodes the account holds reservations for
        // in one Region.
        quota("Reserved nodes", 200.0)
            .code("L-58C8C0E8")
            .describe(&account_region_sentence("reserved nodes")),
        // The SUBNET plane of ONE subnet group, published under the code, at the limit and
        // with the sentence the recorded listing states for it.
        quota("Subnets in a subnet group", 20.0)
            .code("L-6C6B6042")
            .describe("The maximum number of subnets for a subnet group."),
        // The snapshot-sharing plane of ONE KMS key, the companion of the per-snapshot
        // plane below: published under the code, at the limit and with the sentence the
        // recorded listing states for it, and as not adjustable.
        quota(
            "AWS accounts that you can authorize to restore a snapshot per AWS KMS key",
            100.0,
        )
        .code("L-7097B286")
        .fixed()
        .describe(
            "The maximum number of AWS accounts that you can authorize to restore a \
             snapshot, per KMS key.",
        ),
        // The CONNECTIONS a cluster of RA3 nodes may carry, published under the code, at the
        // limit and with the adjustability the recorded listing states for it: a hard limit
        // of the node type rather than an account allowance. The sentence AWS publishes for
        // the plane is not among the data available here, so the row words it around the
        // plane's own counted phrase, as this service's cluster planes above are worded, and
        // it is replaced the moment the published one can be sourced.
        quota("Maximum number of connections for RA3 nodes", 2000.0)
            .code("L-7CB1CC00")
            .fixed()
            .describe("The maximum number of connections for RA3 nodes."),
        // The SECURITY-GROUP plane of the account, published under the code, at the limit,
        // with the adjustability and with the sentence the recorded listing states for it —
        // the form it states for this service's planes of the account.
        quota("Security groups", 20.0)
            .code("L-890444C0")
            .describe(&account_region_sentence("security groups")),
        // The schema plane of a database, which AWS publishes as not adjustable.
        quota("Schemas in each database per cluster", 9900.0)
            .code("L-4E1FE923")
            .fixed()
            .describe(
                "The maximum number of schemas that you can create in each database, per \
                 cluster.",
            ),
        // The NODE plane of one cluster node type, which the recorded listing publishes
        // under this code as adjustable and at the node count a cluster of that type may
        // reach — the same count the node plane below publishes for a cluster whatever
        // its type, which that listing publishes as NOT adjustable. Its sentence is not
        // among the data available here, so it is written in the voice that node plane's
        // own sentence uses rather than cited.
        quota("DC2 nodes in a cluster", 128.0)
            .code("L-84537943")
            .describe(
                "The maximum number of DC2 nodes that you can allocate to a cluster.",
            ),
        // The column plane of an external table, whose published sentence states BOTH
        // readings of the limit: the one that holds with pseudocolumns enabled, and
        // the one that holds without them.
        quota(
            "Column limit for external tables with pseudocolumns when using AWS Glue Data \
             Catalog",
            1597.0,
        )
        .code("L-8AFA7F04")
        .describe(
            "The maximum number of columns for external tables when using an AWS Glue Data \
             Catalog, 1,597 when pseudocolumns are enabled and 1,600 when pseudocolumns \
             aren't enabled.",
        ),
        // The snapshot-sharing plane of ONE snapshot, which AWS publishes as fixed.
        // Its published sentence and adjustability are the recorded listing's; the
        // value is the allowance the service's published limits state for the plane.
        quota(
            "AWS accounts that you can authorize to restore a snapshot per snapshot",
            20.0,
        )
        .code("L-909949E5")
        .fixed()
        .describe(
            "The maximum number of AWS accounts that you can authorize to restore a \
             snapshot, per snapshot.",
        ),
        // The RA3 node plane of a cluster, published under the code the recorded listing
        // states for it, as adjustable and with that listing's sentence: the RA3 nodes a
        // single cluster may be allocated, which is the same count the DC2 plane above
        // publishes for its own node type.
        quota("RA3 nodes in a cluster", 128.0)
            .code("L-93AC8AE6")
            .describe("The maximum number of RA3 nodes that you can allocate to a cluster."),
        // The PARAMETER-GROUP plane of the account, published under the code, at the limit,
        // with the adjustability — a hard limit — and with the sentence the recorded listing
        // states for it, which is the form it states for this service's planes of the account.
        quota("Parameter groups", 20.0)
            .code("L-A3830BB3")
            .fixed()
            .describe(&account_region_sentence("parameter groups")),
        // The two TABLE planes of a cluster node type, and the node plane of a
        // cluster: AWS publishes all three as NOT adjustable, so no increase can be
        // asked for them.
        quota("Tables for 4xlarge cluster node type", 200_000.0)
            .code("L-99F53FC8")
            .fixed()
            .describe("The maximum number of tables for the 4xlarge cluster node type."),
        quota("Nodes in a cluster", 128.0)
            .code("L-BB966966")
            .fixed()
            .describe(
                "The maximum number of nodes that you can allocate to a cluster, based on \
                 the cluster's node type.",
            ),
        // The SUBNET-GROUP plane of the account, published under the code, at the limit and
        // with the sentence the recorded listing states for it.
        quota("Subnet groups", 50.0)
            .code("L-BE12F428")
            .describe(&account_region_sentence("subnet groups")),
        // The DATABASE plane of a cluster, which the recorded listing publishes under
        // this code as NOT adjustable: how many databases a cluster may hold is a
        // property of the cluster rather than an account allowance. Its sentence is not
        // among the data available here, so it is written in the voice this service words
        // a per-cluster plane with (the schema plane above) rather than cited.
        quota("User-defined databases in a cluster", 60.0)
            .code("L-CA4E81F8")
            .fixed()
            .describe(
                "The maximum number of user-defined databases that you can create per \
                 cluster.",
            ),
        // A plane MEASURED in kilobytes rather than counted: the recorded listing
        // publishes this code's limit in `Kilobytes` at the size the service's published
        // limits state for a string value read out of an ION or JSON file through an AWS
        // Glue Data Catalog, and publishes the plane as the ALLOWED size per such file,
        // which is the name and the sentence carried here.
        quota(
            "Allowed string value size per ION or JSON file when using AWS Glue Data Catalog",
            16.0,
        )
        .code("L-D236BDB3")
        .unit("Kilobytes")
        .describe(
            "The maximum allowed size of a string value in an ION or JSON file when using \
             an AWS Glue Data Catalog.",
        ),
        quota("Tables for 16xlarge cluster node type", 200_000.0)
            .code("L-FA4166C9")
            .fixed()
            .describe("The maximum number of tables for the 16xlarge cluster node type."),
    ]
}
