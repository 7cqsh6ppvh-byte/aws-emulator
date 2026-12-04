// SPDX-License-Identifier: CC0-1.0

//! AWS MCP's published default-quota catalog.

use super::*;

/// The name `AWS/Usage` publishes this service's usage under, which is the `Service`
/// dimension of its metered row.
///
/// SOURCE: the recorded default-quota listing of `aws-mcp`, whose session row carries
/// this dimension value. It is the display name a client puts in a `GetMetricData` query,
/// so it is held once here rather than derived from the `ServiceName` (see
/// [`aws_usage_metric`]).
const AWS_MCP_USAGE_SERVICE: &str = "AWS MCP";

/// One per-TOOL request-rate quota of this service: the requests per second it serves
/// calls of one of its tools at.
///
/// Every member of such a row but the tool's own name and the value is the same across
/// the class: AWS publishes the quota as `Rate of <tool> tool requests`, measured in
/// calls per second rather than counted, and words it with the one sentence this service
/// publishes for the class, which names the tool and states the account-and-Region plane
/// its calls are counted on. One constructor fills that so two rows of the class cannot
/// drift apart. The window and the usage metric are not among the data available here, so
/// these rows publish neither rather than members of this catalog's own.
fn mcp_tool_request_rate(code: &str, tool_name: &str, per_second: f64) -> QuotaRow {
    quota(format!("Rate of {tool_name} tool requests"), per_second)
        .code(code)
        .unit("Count/Second")
        .describe(&format!(
            "The maximum number of requests per second that you can make to the \
             {tool_name} tool of the AWS MCP server in this account in the current \
             region."
        ))
}

/// AWS MCP's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `aws-mcp` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The quotas
/// that listing carries under a code whose named TOOL no source available here states are
/// left to the default-quota-set gap rather than published under a guessed name, the way
/// [`super::access_analyzer_quotas`] leaves the rest of that service's catalog.
pub(in crate::state) fn aws_mcp_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONNECTION plane of the account, published as NOT adjustable and metered by
        // the `AWS/Usage` resource count of the connections it holds — so, like the
        // session planes below, the row carries the window those counts are published
        // over — and worded with the sentence the recorded listing states for it, which
        // counts the connections held at once on the account's Region plane.
        quota("Concurrent connections per account", 27.0)
            .code("L-24603EA8")
            .fixed()
            .metric(usage_metric(
                AWS_MCP_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "ConcurrentConnection"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of concurrent connections per AWS account in the \
                 current region.",
            ),
        // The per-tool rates. SOURCE: the recorded default-quota listing of this code,
        // which publishes each of these four tool rates at ten calls per second — the
        // rate is the row's own published fact, read from the listing per code rather
        // than carried over from a sibling row.
        mcp_tool_request_rate("L-24E93970", "call_aws", 10.0),
        // The presigned-URL tool's rate. SOURCE: the recorded listing of this code, which
        // states the tool it throttles and words it with the class's sentence; its own
        // published rate is not among the data available here, so the row carries the rate
        // this service publishes the CLASS at — every sourced tool rate of this server is
        // ten calls per second — rather than a number chosen here, and it is replaced the
        // moment its own figure is sourced.
        mcp_tool_request_rate("L-2765EEEC", "get_presigned_url", 10.0),
        // The remaining per-tool rates. SOURCE: the recorded listing of these codes, which
        // states the tool each throttles and publishes every one of them at ten calls per
        // second — each row's own published figure, read per code.
        mcp_tool_request_rate("L-63C418A4", "get_tasks", 10.0),
        mcp_tool_request_rate("L-6A20922D", "list_regions", 10.0),
        // The SESSION plane of ONE USER, beside the account-wide session plane below:
        // metered by the `AWS/Usage` resource count of the sessions a user holds, so the
        // row carries the window those counts are published over, and worded with the
        // sentence the recorded listing states for it.
        quota("Concurrent sessions per user", 90.0)
            .code("L-74043736")
            .metric(usage_metric(
                AWS_MCP_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "UserSessionCount"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of concurrent active sessions per user in this AWS \
                 account in the current region.",
            ),
        mcp_tool_request_rate("L-75B52672", "run_script", 10.0),
        mcp_tool_request_rate("L-7A518ECF", "retrieve_skill", 10.0),
        mcp_tool_request_rate("L-A2044E93", "search_documentation", 10.0),
        mcp_tool_request_rate("L-C8B14E7E", "read_documentation", 10.0),
        mcp_tool_request_rate("L-D98B3494", "get_regional_availability", 10.0),
        // The SESSION plane of the account, metered by the `AWS/Usage` resource count of
        // the sessions it holds — so the row also carries the window those counts are
        // published over — and worded with the sentence the recorded listing states for
        // it, which counts the sessions that are ACTIVE at once on the account's Region
        // plane.
        quota("Concurrent sessions per account", 180.0)
            .code("L-E5DA7401")
            .metric(usage_metric(
                AWS_MCP_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "AccountSessionCount"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of concurrent active sessions per AWS account in the \
                 current region.",
            ),
        // The SERVER's whole request rate, published in calls per second and as NOT
        // adjustable, and metered by the `AWS/Usage` call count of the requests the server
        // serves. SOURCE: the recorded listing of this code, which states its name, its
        // ten calls per second, its unit, its adjustability, its metric and its sentence,
        // and carries NO window for it — so the row publishes the metric alone
        // ([`QuotaRow::metric_without_period`]) rather than the window a resource count
        // would be read over.
        quota("Rate of requests", 10.0)
            .code("L-EC41BA48")
            .unit("Count/Second")
            .fixed()
            .metric_without_period(call_count_metric(AWS_MCP_USAGE_SERVICE, "Request"))
            .describe(
                "The maximum number of requests per second that you can make to the AWS \
                 MCP server in this account in the current region.",
            ),
    ]
}
