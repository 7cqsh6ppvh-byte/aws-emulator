// SPDX-License-Identifier: CC0-1.0

//! AWS CloudTrail's published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name CloudTrail publishes its call counts under.
const CLOUDTRAIL_USAGE_SERVICE: &str = "CloudTrail";

/// The sentence CloudTrail publishes on EVERY row of its per-API throttle class.
///
/// The class describes the throttle itself rather than the operation it throttles, so the
/// text names no API and is one string for the whole class: a row's API is named by its
/// `QuotaName` and by the `Resource` dimension of its usage metric.
///
/// SOURCE: the recorded default-quota listing of `cloudtrail`, which carries this sentence
/// on the throttle rows of that service.
const API_THROTTLE_DESCRIPTION: &str =
    "The maximum number of operation requests you can make per second without being \
     throttled.";

/// The transactions per second CloudTrail accepts for one of its management APIs.
///
/// CloudTrail publishes a throttle per API operation, and every member but the operation's
/// own name and the value is the same across the class: the window is one second, the usage
/// metric is that operation's `AWS/Usage` `CallCount` under the service's own dimension,
/// the rate is NOT adjustable — a per-second API throttle is a property of the service, not
/// a ceiling an account can have raised — and the `Description` is the class's one sentence
/// ([`API_THROTTLE_DESCRIPTION`]). One constructor fills them, so two rows of the class
/// cannot drift apart.
fn api_throttle(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    quota(
        format!("Transactions per second (TPS) for the {api_name} API"),
        per_second,
    )
    .code(code)
    .fixed()
    .period(1, "SECOND")
    .metric(call_count_metric(CLOUDTRAIL_USAGE_SERVICE, api_name))
    .describe(API_THROTTLE_DESCRIPTION)
}

/// Every API CloudTrail publishes a per-second throttle for, with the code AWS publishes
/// that throttle under and the transactions per second it allows.
///
/// SOURCE: AWS's published Service Quotas data for the `cloudtrail` service code, whose
/// rows are dominated by this class — one per management API — and the recorded
/// default-quota listing of that code for which `QuotaCode` names which API's throttle and
/// for the rate each allows. `LookupEvents`, the trail-logging APIs, the event-selector
/// write and the event-data-store ingestion start are the ones AWS publishes a lower rate
/// for.
///
/// The recorded listing names the code of the `AddTags` throttle (`L-0DE8FCE1`, at ONE
/// transaction per second), of the `GetEventDataStore` one (`L-33C67BE1`), of the
/// `PutEventSelectors` one (`L-2A4525B6`, at one transaction per second) and of the
/// `StartEventDataStoreIngestion` one (`L-EA524270`, likewise), so those rows are published
/// under those codes; the throttles and the plane those bindings displaced are published
/// under the codes they vacated and are marked where they are built.
///
/// It also states the API two further codes throttle and the rate each is published at: the
/// `CreateTrail` throttle is published under `L-C9DC023A` at ONE transaction per second and
/// the `CreateEventDataStore` one under `L-46286FE1`, likewise. The `GetResourcePolicy`
/// throttle the first displaced is published under the code it vacated; the event-selector
/// plane the second displaced is published under the code it vacated
/// ([`cloudtrail_quotas`]).
const API_THROTTLES: &[(&str, &str, f64)] = &[
    // UNSOURCED BINDING: no source names the API `L-08F66A51` throttles — the `AddTags`
    // throttle it had carried is published under `L-0DE8FCE1` — so it carries the throttle
    // that binding displaced rather than resolving to nothing.
    ("L-08F66A51", "CancelQuery", 10.0),
    ("L-0DE8FCE1", "AddTags", 1.0),
    ("L-102075A9", "GetImport", 10.0),
    ("L-1433C85D", "CreateChannel", 10.0),
    ("L-203ED99D", "CreateDashboard", 10.0),
    // UNSOURCED BINDING: no source names the API `L-235E2A41` throttles — the
    // `CreateEventDataStore` throttle it had carried is published under `L-46286FE1` — so
    // the code carries the EVENT-SELECTOR plane that binding displaced rather than resolving
    // to nothing; it is built beside the catalog's other planes below.
    // The per-MINUTE throttle of the `GenerateQuery` API, which the recorded listing
    // publishes under `L-CA6CC904` over a one-MINUTE window, is built beside the catalog's
    // planes below rather than in this per-second class.
    ("L-2A4525B6", "PutEventSelectors", 1.0),
    ("L-2AAD1FD3", "DeleteChannel", 10.0),
    ("L-3044E773", "DeleteDashboard", 10.0),
    ("L-33958DE7", "DeleteEventDataStore", 10.0),
    ("L-33C67BE1", "GetEventDataStore", 10.0),
    ("L-3AD9B964", "DeleteResourcePolicy", 10.0),
    ("L-400AA82D", "DeleteTrail", 10.0),
    ("L-422D51DD", "DeregisterOrganizationDelegatedAdmin", 10.0),
    ("L-42572559", "DescribeQuery", 10.0),
    // The event-data-store CREATION throttle, which the recorded listing publishes under
    // this code at ONE transaction per second.
    ("L-46286FE1", "CreateEventDataStore", 1.0),
    ("L-4964C79E", "DescribeTrails", 10.0),
    ("L-531B4597", "DisableFederation", 10.0),
    ("L-54F77C56", "EnableFederation", 10.0),
    ("L-58D9CABD", "GenerateQuery", 10.0),
    ("L-5E4FC5D2", "GetChannel", 10.0),
    ("L-631CF1F1", "GetDashboard", 10.0),
    ("L-66AE0662", "GetEventConfiguration", 10.0),
    ("L-694E6530", "GetEventSelectors", 10.0),
    ("L-71DEA5C6", "GetInsightSelectors", 10.0),
    ("L-72996F38", "GetQueryResults", 10.0),
    ("L-773FB33E", "StartLogging", 1.0),
    ("L-7A3F9D4B", "GetTrail", 10.0),
    ("L-8191F390", "GetTrailStatus", 10.0),
    ("L-81CCF560", "ListChannels", 10.0),
    ("L-82338BB4", "ListDashboards", 10.0),
    ("L-84EB1525", "ListEventDataStores", 10.0),
    ("L-865ADF4E", "ListImports", 10.0),
    ("L-866533BF", "ListInsightsMetricData", 10.0),
    ("L-8719FDD4", "ListPublicKeys", 10.0),
    ("L-88C956C4", "ListQueries", 10.0),
    ("L-8F9F4270", "ListTags", 10.0),
    ("L-9260AF5B", "ListTrails", 10.0),
    ("L-9552D44E", "StopLogging", 1.0),
    ("L-961309DE", "PutAuditEvents", 10.0),
    ("L-98AA9EBA", "PutEventConfiguration", 10.0),
    // UNSOURCED BINDING: no source names the API `L-9B1A1B4A` throttles — the
    // `PutEventSelectors` throttle it had carried is published under `L-2A4525B6`, and the
    // `CreateTrail` throttle that displaced onto it is published under `L-C9DC023A` — so it
    // carries the throttle that second binding displaced rather than resolving to nothing.
    ("L-9B1A1B4A", "GetResourcePolicy", 10.0),
    ("L-9F37432B", "PutInsightSelectors", 10.0),
    ("L-A4CD5068", "ListImportFailures", 10.0),
    ("L-A60E6D1D", "PutResourcePolicy", 10.0),
    ("L-AD66B35A", "RegisterOrganizationDelegatedAdmin", 10.0),
    ("L-AFFDFD7B", "RemoveTags", 10.0),
    ("L-B4D176B9", "RestoreEventDataStore", 10.0),
    ("L-B643CFE7", "SearchSampleQueries", 10.0),
    ("L-BEA14027", "StartDashboardRefresh", 10.0),
    // UNSOURCED BINDING: as above for `L-BEC68768`, whose `StartEventDataStoreIngestion`
    // throttle is published under `L-EA524270`: it carries the throttle the plane that
    // sourced binding displaced had in turn displaced.
    ("L-BEC68768", "LookupEvents", 2.0),
    ("L-C46BC83A", "StartImport", 10.0),
    // The trail-CREATION throttle, which the recorded listing publishes under this code at
    // ONE transaction per second.
    ("L-C9DC023A", "CreateTrail", 1.0),
    ("L-D0872747", "StartQuery", 10.0),
    ("L-D08C1460", "StopEventDataStoreIngestion", 10.0),
    ("L-E2417ECC", "StopImport", 10.0),
    // The event-data-store ingestion START throttle, which the recorded listing publishes
    // under this code at ONE transaction per second.
    ("L-EA524270", "StartEventDataStoreIngestion", 1.0),
    ("L-EBC99F5D", "UpdateChannel", 10.0),
    ("L-EF071748", "UpdateDashboard", 10.0),
    ("L-F5FAD268", "UpdateEventDataStore", 10.0),
    ("L-FAC66D2D", "UpdateTrail", 10.0),
];

/// AWS CloudTrail's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `cloudtrail` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code cloudtrail` reports, which
/// is the "Quotas in AWS CloudTrail" page of the AWS CloudTrail User Guide), and the
/// recorded default-quota listing of that code for which `QuotaCode` names which quota, for
/// the per-API wording of the throttle class and for each row's unit and adjustability.
///
/// The catalog is mostly the per-API throttle class [`API_THROTTLES`] holds; the rows below
/// are the planes and the measured limits CloudTrail publishes beside it. Rows are published
/// in `QuotaCode` order, which is the order the recorded listing of this service carries.
///
/// CloudTrail publishes its WHOLE default set as NOT adjustable — the recorded listing
/// reports it so for the account's trail, event-data-store, channel and dashboard planes
/// and for its measured limits as much as for its per-API throttles — so every row here is
/// fixed.
pub(in crate::state) fn cloudtrail_quotas() -> Vec<QuotaRow> {
    let mut rows = vec![
        quota("Event data stores per Region", 10.0)
            .code("L-08352D4A")
            .fixed()
            .describe(
                "The maximum number of event data stores in this account in the current \
                 Region.",
            ),
        quota("Channels per Region", 5.0)
            .code("L-1568E18E")
            .fixed()
            .describe(
                "The maximum number of channels in this account in the current Region.",
            ),
        quota("Dashboards per Region", 10.0)
            .code("L-262F8D6F")
            .fixed()
            .describe(
                "The maximum number of dashboards in this account in the current Region.",
            ),
        // SOURCE: the recorded default-quota listing of `cloudtrail`, which states this
        // limit over one MONTH rather than over a single query.
        quota("Summarized query results size", 3.0)
            .code("L-3BB16389")
            .unit("Megabytes")
            .fixed()
            .describe(
                "The maximum size (in MB) of query results that can be summarized in a \
                 month",
            ),
        // UNSOURCED BINDING: no source names the quota CloudTrail publishes under
        // `L-235E2A41` — the `CreateEventDataStore` throttle it had carried is published
        // under `L-46286FE1` — so the code carries the plane that binding displaced, the
        // event selectors of one trail, rather than resolving to nothing.
        quota("Event selectors per trail", 5.0)
            .code("L-235E2A41")
            .fixed()
            .describe("The maximum number of event selectors on one trail."),
        quota("Data resources per trail", 250.0)
            .code("L-62E172F7")
            .fixed()
            .describe("The maximum number of data resources on one trail's event selectors."),
        // UNSOURCED BINDING: no source names the quota CloudTrail publishes under
        // `L-6826A2E9` — the `GetEventDataStore` throttle it had carried is published under
        // `L-33C67BE1` — so the code carries the plane that binding displaced rather than
        // resolving to nothing.
        quota("Concurrent queries", 10.0)
            .code("L-6826A2E9")
            .fixed()
            .describe(
                "The maximum number of queries running at once in this account in the \
                 current Region.",
            ),
        quota("Advanced event selectors per trail", 500.0)
            .code("L-7AC9FF3E")
            .fixed()
            .describe("The maximum number of advanced event selectors on one trail."),
        quota("Imports in progress", 5.0)
            .code("L-888731F1")
            .fixed()
            .describe(
                "The maximum number of imports in progress at once in this account in the \
                 current Region.",
            ),
        // UNSOURCED BINDING: no source names the quota CloudTrail publishes under
        // `L-9387CED7` — the `LookupEvents` throttle it had carried is published under the
        // code the `StartEventDataStoreIngestion` binding vacated — so the code carries the
        // trail plane that sourced binding displaced rather than resolving to nothing.
        quota("Trails per Region", 5.0)
            .code("L-9387CED7")
            .fixed()
            .describe("The maximum number of trails in this account in the current Region."),
        // The file CloudTrail delivers to Amazon S3, whose published sentence states how
        // the events are packed into it and what is sent when a trail has delivery
        // notifications enabled; its size is measured in MEGABYTES.
        quota("CloudTrail file size sent to Amazon S3", 50.0)
            .code("L-A0136C1A")
            .unit("Megabytes")
            .fixed()
            .describe(
                "For both management and data events, CloudTrail sends events to S3 in \
                 maximum 50 MB (compressed) ZIP files. If enabled on the trail, log \
                 delivery notifications are sent by Amazon SNS after CloudTrail sends ZIP \
                 files to S3.",
            ),
        // The per-MINUTE throttle of the `GenerateQuery` API, which the recorded listing
        // publishes under THIS code over a one-MINUTE window — the one row of this service
        // published as transactions per minute rather than per second, which is why it is
        // built here rather than in [`API_THROTTLES`]. Its own published rate is not among
        // the data available here, so the row carries the figure this service publishes its
        // throttle CLASS at (ten transactions a window) and is replaced the moment its own
        // is sourced. The query-results retention period this code had carried names no code
        // any source available here states, so it is published under no row.
        quota(
            "Transactions per minute (TPM) for the GenerateQuery API",
            10.0,
        )
        .code("L-CA6CC904")
        .fixed()
        .period(1, "MINUTE")
        .metric(call_count_metric(CLOUDTRAIL_USAGE_SERVICE, "GenerateQuery"))
        .describe(API_THROTTLE_DESCRIPTION),
    ];
    for (code, api_name, per_second) in API_THROTTLES {
        rows.push(api_throttle(code, api_name, *per_second));
    }
    rows.sort_by(|left, right| left.code.cmp(&right.code));
    rows
}
