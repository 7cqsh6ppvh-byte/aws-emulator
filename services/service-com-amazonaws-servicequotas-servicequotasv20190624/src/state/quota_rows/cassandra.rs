// SPDX-License-Identifier: CC0-1.0

//! Amazon Keyspaces (for Apache Cassandra)'s published default-quota catalog.

use super::*;

/// The page Amazon Keyspaces publishes its quotas on, which the service's own quota
/// descriptions point a reader at.
///
/// Keyspaces describes a limit and then REFERS to its quotas page for the detail, so the
/// rows whose text the recorded listing shows carrying that reference are built through
/// [`with_quotas_reference`] rather than each repeating the sentence and the URL.
const KEYSPACES_QUOTAS_PAGE: &str = "https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html";

/// One Amazon Keyspaces description with the service's quotas-page reference on the end.
fn with_quotas_reference(limit: &str) -> String {
    format!("{limit} For more information, see {KEYSPACES_QUOTAS_PAGE}")
}

/// One Amazon Keyspaces description that points at the quotas page for the DETAIL of the
/// limit rather than for more information about it.
///
/// SOURCE: the recorded default-quota listing of `cassandra`, which refers the reader to the
/// same page in two voices; which voice a row carries is a published fact of that row, so
/// each is a constructor of its own rather than one being reworded into the other.
fn with_quotas_detail_reference(limit: &str) -> String {
    format!("{limit} For details see {KEYSPACES_QUOTAS_PAGE}")
}

/// One Amazon Keyspaces THROUGHPUT quota: the throughput one plane may have allocated to
/// it.
///
/// Keyspaces states a throughput limit PER SECOND and in both of the units a table is
/// measured in — the capacity units of a provisioned table and the request units of an
/// on-demand one (`RCUs`/`RRUs` for reads, `WCUs`/`WRUs` for writes) — names the plane the
/// throughput can be ALLOCATED to, and then refers the reader to its quotas page, so one
/// constructor fills the whole class and two throughput rows cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of `cassandra`, which publishes the
/// table-level read row (`L-17766544`) with exactly this sentence for the plane `a table in
/// the region`.
///
/// `allocated_to` is the plane the throughput is allocated to, as the quota's own text names
/// it.
fn throughput(
    code: &str,
    quota_name: &str,
    value: f64,
    read: bool,
    allocated_to: &str,
) -> QuotaRow {
    let (direction, capacity_units, request_units) = if read {
        ("read", "RCUs", "RRUs")
    } else {
        ("write", "WCUs", "WRUs")
    };
    quota(quota_name, value)
        .code(code)
        .describe(&with_quotas_reference(&format!(
            "The maximum {direction} throughput ({capacity_units} & {request_units} per \
             second) that can be allocated to {allocated_to}."
        )))
}

/// Amazon Keyspaces (for Apache Cassandra)'s published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `cassandra` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code cassandra` reports, which
/// is the "Quotas for Amazon Keyspaces" page of the Amazon Keyspaces Developer Guide), and
/// the recorded default-quota listing of that code for which `QuotaCode` names which
/// quota, for the `Max …` wording the service publishes its rows under and for each row's
/// unit and adjustability. Every row carries the `L-` code AWS publishes the quota under,
/// so a client that read a code out of AWS's catalog resolves the same quota here.
///
/// Keyspaces publishes most of its limits as RAISABLE — the recorded listing reports the
/// sizes, depths and counts of the data model as adjustable, not only the throughput and
/// resource planes — so a row is fixed here only where that listing shows the service
/// publishes it as one that cannot be raised.
///
/// That listing also states the quota published under four codes this catalog had bound to
/// other planes: the PARTITION-KEY size (`L-324B5396`, in bytes), the data one add-Region
/// operation may restore (`L-7F2EAE05`, in terabytes), the concurrent imports from Amazon S3
/// (`L-FDBA801F`, with the sentence it states for the plane) and the published NAME of the
/// UDT-name length (`L-964C49BD`). Each of those rows is published under its own code with
/// the members that listing states for it, and the published members it does not state are
/// the code's own: a code's sourced `Unit` and adjustability hold whichever plane the row
/// carries, which is why the partition-key size is published as NOT adjustable under
/// `L-324B5396` where this catalog had published it as raisable.
///
/// The code the partition-key size vacated (`L-4C49F3DB`) carries the plane that binding
/// displaced — the tables of a Region — at its OWN code's published adjustability; the
/// nested-UDT depth and the partition-key column count the other two bindings displaced name
/// no code any source available here states, so they are published under no row rather than
/// under another quota's code.
pub(in crate::state) fn cassandra_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Max clustering key size", 850.0)
            .code("L-0659E12E")
            .unit("Bytes")
            .fixed()
            .describe(&with_quotas_reference(
                "The maximum combined size of all clustering columns. Up to 4 bytes of \
                 additional storage are added to the raw size of each clustering column for \
                 metadata.",
            )),
        // UNSOURCED MEMBER: the plane phrase of this ACCOUNT-level row is stated by no
        // source — only the table-level row's whole sentence (`L-17766544`) is — so it
        // carries the class's sentence with the plane its own name states.
        throughput(
            "L-089904FB",
            "Account-level read throughput quota",
            80_000.0,
            true,
            "all tables in this account in the region",
        ),
        throughput(
            "L-17766544",
            "Table-level read throughput quota",
            40_000.0,
            true,
            "a table in the region",
        ),
        // UNSOURCED MEMBER: as above for the account's write throughput.
        throughput(
            "L-29E90199",
            "Account-level write throughput quota",
            80_000.0,
            false,
            "all tables in this account in the region",
        )
        .fixed(),
        // UNSOURCED MEMBER: as above for the table-level write throughput, whose plane the
        // sourced read row states for READS only.
        throughput(
            "L-2C5B14BD",
            "Table-level write throughput quota",
            40_000.0,
            false,
            "a table in the region",
        ),
        quota("Max number of keyspaces per AWS Region", 256.0)
            .code("L-2FC1B9A1")
            .describe(
                "The maximum number of keyspaces that can be created per region in this \
                 account.",
            ),
        // The PARTITION-KEY size, which the recorded listing publishes under THIS code, in
        // bytes and as NOT adjustable — the adjustability is this code's own published
        // member, which the row it carries does not change.
        quota("Max partition key size", 2048.0)
            .code("L-324B5396")
            .unit("Bytes")
            .fixed()
            .describe("The maximum combined size of all partition key columns in a row."),
        // UNSOURCED BINDING: no source names the quota Keyspaces publishes under
        // `L-3D8ED127`, so the code carries the plane the sourced `L-66D0104D` binding
        // displaced — the resource TAG plane — rather than resolving to nothing. The
        // concurrent-restore plane that binding displaced in turn is left with no code of
        // its own and is published under no row.
        //
        // The recorded listing publishes this code as one that CAN be raised, which is the
        // one published member of the row a source does state.
        quota("Max number of tags per resource", 50.0)
            .code("L-3D8ED127")
            .describe("The maximum number of tags that a keyspace or table can have."),
        // UNSOURCED BINDING: no source names the quota Keyspaces publishes under
        // `L-4C49F3DB` — the partition-key size it had carried is published under
        // `L-324B5396` — so the code carries the plane that binding displaced, the tables of
        // a Region, at the adjustability its OWN code is published with rather than
        // resolving to nothing. It is replaced the moment this code's own quota is sourced.
        quota("Max number of tables per AWS Region", 256.0)
            .code("L-4C49F3DB")
            .describe(
                "The maximum number of tables that can be created per region in this \
                 account.",
            ),
        quota("Max static data per logical partition", 1.0)
            .code("L-50DCCF0B")
            .unit("Megabytes")
            .describe("The maximum size of all static data in a logical partition."),
        quota("Max number of columns per table", 225.0)
            .code("L-5823D982")
            .fixed()
            .describe("The maximum number of columns that a table can have."),
        // The change-data-capture plane's write ceiling. Keyspaces publishes it OUTSIDE the
        // throughput voice of the table and account planes: its sentence states the capacity
        // of a CDC-enabled table and the one capacity mode the default applies in, and
        // refers the reader to no page.
        quota(
            "Max write capacity for a table using change-data-capture (CDC)",
            40_000.0,
        )
        .code("L-6632AD49")
        .describe(
            "The maximum write capacity for Amazon Keyspaces tables with CDC enabled. This \
             default quota only applies to tables in provisioned read/write capacity mode.",
        ),
        // The row-size ceiling, which the recorded listing publishes as one that CANNOT be
        // raised, unlike the sizes and depths of the data model around it.
        quota("Max row size", 1.0)
            .code("L-66AD5703")
            .unit("Megabytes")
            .fixed()
            .describe(&with_quotas_detail_reference(
                "The maximum size of a row, excluding static column data.",
            )),
        // The IMPORT plane: the Amazon S3 objects one import operation may read, which
        // Keyspaces publishes under this code.
        quota("Max S3 objects per import from Amazon S3", 50_000.0)
            .code("L-66D0104D")
            .fixed()
            .describe("The maximum number of Amazon S3 objects per import operation."),
        quota("Max TTL", 630_720_000.0)
            .code("L-677FFD22")
            .unit("Seconds")
            .describe("The maximum Time to Live that can be set on a row or a column."),
        quota("Max number of UDTs per AWS Region", 256.0)
            .code("L-7A88D508")
            .describe(
                "The maximum number of UDTs that can be created per region across all \
                 keyspaces.",
            ),
        // The data ONE add-Region operation may restore, which the recorded listing publishes
        // under THIS code and measures in TERABYTES. Its published sentence is not among the
        // data available here, so the row states the limit its name names in the service's
        // plain voice and is replaced the moment that sentence is sourced. The nested-UDT
        // depth this code had carried names no code any source available here states, so it
        // is published under no row (see the module header).
        quota("Max amount of data restored using add Region operations", 10.0)
            .code("L-7F2EAE05")
            .unit("Terabytes")
            .describe(
                "The maximum amount of data that can be restored using add Region \
                 operations.",
            ),
        // The UDT NAME length, which Keyspaces publishes under this code and counts in
        // CHARACTERS, so the row states no unit of its own. The recorded listing states the
        // name it is published under.
        quota("Max UDT name length", 48.0)
            .code("L-964C49BD")
            .describe("The maximum number of characters in the UDT name."),
        quota("Max number of UDTs per table", 50.0)
            .code("L-96FEFC6D")
            .describe("The maximum number of UDTs that a table can reference."),
        // UNSOURCED BINDING: no source names the quota Keyspaces publishes under
        // `L-BF48748A` — the UDT-name length it had carried is published under
        // `L-964C49BD` — so the code carries the UDT plane that binding displaced rather
        // than resolving to nothing.
        quota("Max number of fields per UDT", 100.0)
            .code("L-BF48748A")
            .describe("The maximum number of fields supported for a UDT."),
        quota("Max number of multi-Region replicas per table", 6.0)
            .code("L-C63C913D")
            .describe("The maximum number of Regions that a table can be replicated to."),
        quota("Max size of a single column value", 1.0)
            .code("L-D5E49767")
            .unit("Megabytes")
            .fixed()
            .describe("The maximum size of the value of a single column."),
        quota("Max number of CQL statements per batch", 30.0)
            .code("L-E08A04C1")
            .fixed()
            .describe("The maximum number of statements supported in a single batch."),
        quota("Max number of partition keys per IN clause", 100.0)
            .code("L-E7DB0CFF")
            .describe("The maximum number of partition keys supported in an IN clause."),
        quota("Max number of simultaneous CQL connections", 3000.0)
            .code("L-F41E662B")
            .describe(
                "The maximum number of simultaneous CQL client connections in this account \
                 in the current Region.",
            ),
        quota("Max amount of direct child UDTs per UDT", 10.0)
            .code("L-F90953AC")
            .describe("The maximum number of child UDTs supported for a UDT."),
        // The concurrent IMPORT plane, which the recorded listing publishes under THIS code
        // with the sentence it states for the plane. The partition-key column count this
        // code had carried names no code any source available here states, so it is
        // published under no row (see the module header).
        quota("Max concurrent imports from Amazon S3", 10.0)
            .code("L-FDBA801F")
            .describe(
                "The maximum number of concurrent import operations per account per region.",
            ),
    ]
}
