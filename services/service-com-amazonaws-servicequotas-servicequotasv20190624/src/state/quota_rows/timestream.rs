// SPDX-License-Identifier: CC0-1.0

//! Amazon Timestream's published default-quota catalog.

use super::*;

/// One Amazon Timestream API REQUEST-RATE quota: the requests per second the service
/// serves for one of its APIs.
///
/// SOURCE: the recorded default-quota listing of `timestream`, which publishes every row
/// of this class under the name `<Api> request rate`, described by the sentence of the
/// class with that API named in it, in `Unit` `None`, NOT adjustable, over the one-second
/// window the rate is published over, and metered by the `AWS/Usage` `CallCount` of the
/// API it throttles ([`call_count_metric`]).
///
/// It is Timestream's OWN wording of the class, not the `Rate of <Api> requests` wording
/// other services publish their rates under ([`request_rate`]), so every row of this
/// service's class is built here and two of them cannot drift apart.
fn timestream_request_rate(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    quota(format!("{api_name} request rate"), per_second)
        .code(code)
        .fixed()
        .period(1, "SECOND")
        .metric(call_count_metric(TIMESTREAM_USAGE_SERVICE, api_name))
        .describe(&format!(
            "Maximum number of {api_name} requests per second."
        ))
}

/// Amazon Timestream's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `timestream` service code (what
/// `aws service-quotas list-aws-default-service-quotas --service-code timestream` reports,
/// which is the "Quotas" page of the Amazon Timestream Developer Guide), and the
/// `QuotaCode`s that catalog is keyed on. The recorded default-quota listing of
/// `timestream` states which API's rate is published under `L-F07A9AB4` (`ListBatchLoadTasks`,
/// 5 per second), under `L-798CB19D` (`CreateScheduledQuery`, 1 per second), under
/// `L-C49D398A` (`CreateBatchLoadTask`), under `L-C0E9F2ED` (`ExecuteScheduledQuery`, 5 per
/// second), under `L-8DFD99E7` (`UpdateAccountSettings`, 1 per second), under `L-AE604CE2`
/// (`ListTables`, 5 per second), under `L-00158752` (`ListScheduledQueries`), under
/// `L-7565C2A8` (`CreateTable`, 1 per second) and under `L-6044E01C`
/// (`DescribeBatchLoadTask`, 5 per second), under `L-8892F7F6` (`CreateDatabase`, 1 per
/// second), under `L-6C25862A` (`DescribeScheduledQuery`, 5 per second) and under
/// `L-F98EACE7` (`DescribeDatabase`, 5 per second) and under `L-0C6E4BCB`
/// (`ListDatabases`, whose published figure no source available here states, so the row
/// carries the figure of this service's LIST-rate class — the 5 per second its recorded
/// `ListTables`, `ListScheduledQueries` and `ListBatchLoadTasks` rows are published at),
/// beside the
/// wording and the adjustability of the whole rate class ([`timestream_request_rate`]). It
/// also states the quota published under `L-1222731D` (the TABLES of an account, 50000,
/// NOT adjustable, metered by the `AWS/Usage` resource count of the service's `Table`
/// series rather than by a call count, with the sentence it words that plane with) and
/// under `L-BFCD0C9E` (the ACTIVE MAGNETIC STORE PARTITIONS of one database, 250, in
/// `Unit` `None`, with the sentence that names how long a partition stays active). It
/// states three further bindings: the `DeleteTable` rate is the quota published under
/// `L-7C9FE50E` (ONE request per second, a row of the rate class), the MEASURES of one
/// table the quota published under `L-05CF2F29` (8192, a counted plane, so it carries no
/// rate window), and the DATABASES of the account the quota published under `L-FD5A0C1A`
/// (metered by the `AWS/Usage` RESOURCE count of the service's `Database` series over the
/// window those counts are published over rather than by a call count over one second).
///
/// A ROW'S MEASUREMENT BLOCK FOLLOWS ITS CLASS, which those bindings are the source for: a
/// RATE row carries the one-second window and the `CallCount` of the API it throttles,
/// summed, under the `API` usage type; a counted RESOURCE plane carries that plane's
/// `ResourceCount`, at its `Maximum`, under the `Resource` usage type and over the
/// five-minute window those counts are published over. So a counted plane is never
/// published as a call rate, nor a rate as a resource count.
///
/// Timestream publishes the planes of its data model — the databases, the tables, the
/// shape of one record and the retention of each store — beside the request rate of each
/// of its control-plane and query APIs. A rate row is built by
/// [`timestream_request_rate`], so it carries the one-second window AWS publishes it over
/// and the `AWS/Usage` `CallCount` of the API it throttles; a row that measures something
/// carries the unit AWS publishes it in rather than being a bare count.
///
/// The `WriteRecords` request rate, the dimension-name length, the records one
/// `WriteRecords` request takes, the query timeout, the magnetic-store retention and the
/// `CancelQuery` request rate are NOT
/// published here: the codes this catalog used to key them on are the ones the recorded
/// listing publishes the batch-load, scheduled-query, account-settings and measure-count
/// quotas under, and
/// no source available here states AWS's code for them, so they are left to the
/// default-quota-set gap rather than served under another quota's code.
///
/// THE CODES NO SOURCE BINDS. `L-16B72159`, `L-89E3B36D`, `L-279D7B08`, `L-6B1915C6` and
/// `L-3F031494`
/// are codes this catalog publishes whose own quota no source available here names, so each
/// carries a plane one of the bindings above displaced — the
/// account's concurrent queries, the `Query` rate, the `DeleteDatabase` rate, the
/// dimensions of one time series and the `UpdateTable` rate — as the
/// module header says such a row does. That is not a claim that AWS publishes those quotas
/// under those codes. The `DescribeTable` rate, the query-string length and the per-database
/// table plane are left with no
/// code of their own and are therefore published under no row.
///
/// THE ADJUSTABILITY OF A CODE is reported by the recorded listing per CODE rather than per
/// plane, so every row below carries the adjustability recorded for ITS code rather than
/// one its plane would imply.
pub(in crate::state) fn timestream_quotas() -> Vec<QuotaRow> {
    let rate = timestream_request_rate;
    vec![
        rate("L-00158752", "ListScheduledQueries", 5.0),
        // The MEASURES of one table, which the recorded listing publishes under this code:
        // a counted plane rather than a rate, so it carries no rate window, with the
        // sentence this service words a counted plane of one table with. The `CancelQuery`
        // rate this code had carried names no code any source available here states, so
        // this catalog publishes no row for it (see the module header).
        quota("Measures per table", 8192.0)
            .code("L-05CF2F29")
            .fixed()
            .describe("The maximum number of measures per table."),
        // The `ListDatabases` rate, which the recorded listing publishes under this code.
        // Its published figure is not among the data available here, so the row carries the
        // figure of this service's LIST-rate class (see the header).
        rate("L-0C6E4BCB", "ListDatabases", 5.0),
        // The TABLES of the account: a counted plane rather than a rate, so the listing
        // publishes it metered by the `AWS/Usage` resource count of the service's table
        // series, over the window those counts are published over, and as NOT adjustable.
        quota("Tables per account", 50_000.0)
            .code("L-1222731D")
            .fixed()
            .metric(usage_metric(
                TIMESTREAM_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "Table"),
                    ("Type", "Resource"),
                ],
            ))
            .describe("The maximum number of tables you can create per AWS account."),
        // A code whose own published quota no source available here states, carrying the
        // plane the `L-00158752` binding displaced (see the header).
        quota("Active queries per account", 1000.0)
            .code("L-16B72159")
            .fixed()
            .describe(
                "The maximum number of queries running at once in this account in the \
                 current Region.",
            ),
        // A code whose own published quota no source available here states, carrying the
        // plane the `L-6044E01C` binding displaced (see the header).
        rate("L-279D7B08", "DeleteDatabase", 1.0),
        // The `UpdateTable` rate, the plane the `L-FD5A0C1A` binding displaced, published
        // under the code that binding vacated (see the header).
        rate("L-3F031494", "UpdateTable", 1.0),
        rate("L-6044E01C", "DescribeBatchLoadTask", 5.0),
        // The DIMENSIONS of one time series, the plane the `L-7C9FE50E` binding displaced,
        // published under the code that binding vacated (see the header).
        quota("Dimensions per series", 128.0)
            .code("L-6B1915C6")
            .fixed()
            .describe("The maximum number of dimensions of one time series."),
        rate("L-6C25862A", "DescribeScheduledQuery", 5.0),
        rate("L-71D80F70", "DescribeEndpoints", 10.0),
        rate("L-7565C2A8", "CreateTable", 1.0),
        // The scheduled-query and batch-load rates the recorded listing names, each under
        // the code THAT listing publishes it under. `CreateBatchLoadTask` is published at
        // the one request per second Timestream publishes its create APIs at, which is the
        // rate the recorded `CreateScheduledQuery` row carries.
        rate("L-798CB19D", "CreateScheduledQuery", 1.0),
        // The `DeleteTable` rate, which the recorded listing publishes under this code at
        // ONE request per second: a row of the rate class, so it carries the one-second
        // window and that API's `AWS/Usage` call count.
        rate("L-7C9FE50E", "DeleteTable", 1.0),
        rate("L-8892F7F6", "CreateDatabase", 1.0),
        // A code whose own published quota no source available here states, carrying the
        // plane the `L-AE604CE2` binding displaced (see the header).
        rate("L-89E3B36D", "Query", 10.0),
        rate("L-8BF444C0", "ListTagsForResource", 10.0),
        rate("L-8DFD99E7", "UpdateAccountSettings", 1.0),
        quota("Measure name length", 256.0)
            .code("L-8FD9593E")
            .unit("Bytes")
            .fixed()
            .describe("The maximum length, in bytes, of one measure name."),
        quota("Measure values per record", 256.0)
            .code("L-9F20DF3A")
            .fixed()
            .describe("The maximum number of measure values of one multi-measure record."),
        quota("Memory store retention", 8766.0)
            .code("L-A83B13DB")
            .unit("Hours")
            .fixed()
            .describe(
                "The maximum time, in hours, that a table retains data in its memory store.",
            ),
        rate("L-AE604CE2", "ListTables", 5.0),
        // The ACTIVE MAGNETIC STORE PARTITIONS of one database, which the recorded listing
        // publishes under this code as a bare count, with the sentence that states how long
        // a partition stays active after an ingestion.
        quota(
            "Maximum count of active magnetic store partitions per database",
            250.0,
        )
        .code("L-BFCD0C9E")
        .fixed()
        .describe(
            "Maximum number of active magnetic store partitions per database. A partition \
             may remain active for up to 6 hours after receiving ingestion.",
        ),
        rate("L-C0E9F2ED", "ExecuteScheduledQuery", 5.0),
        rate("L-C49D398A", "CreateBatchLoadTask", 1.0),
        rate("L-F07A9AB4", "ListBatchLoadTasks", 5.0),
        quota("Scheduled queries per account", 10_000.0)
            .code("L-F1AC16A2")
            .fixed()
            .describe(
                "The maximum number of scheduled queries in this account in the current \
                 Region.",
            ),
        rate("L-F98EACE7", "DescribeDatabase", 5.0),
        quota("Unique measure names per table", 1024.0)
            .code("L-FA296006")
            .fixed()
            .describe("The maximum number of distinct measure names in one table."),
        // The DATABASES of the account, which the recorded listing publishes under this
        // code: a counted plane rather than a rate, so it is built by the catalog's counted
        // -plane class ([`resource_count_plane`]) — metered by the `AWS/Usage` RESOURCE
        // count of the service's database series over the window those counts are published
        // over rather than over a one-second rate window — and published as NOT adjustable.
        resource_count_plane(
            "L-FD5A0C1A",
            "Databases per account",
            500.0,
            TIMESTREAM_USAGE_SERVICE,
            "Database",
            "databases",
        )
        .fixed(),
        quota("Batch load tasks per account", 100.0)
            .code("L-FEB34FC6")
            .fixed()
            .describe(
                "The maximum number of batch load tasks in this account in the current \
                 Region.",
            ),
    ]
}

/// The name `AWS/Usage` publishes Amazon Timestream's API call counts under.
///
/// It is the `Service` dimension value a `GetMetricData` query has to name for one of
/// these counts, so it is held once here rather than spelled at each row.
const TIMESTREAM_USAGE_SERVICE: &str = "Timestream";
