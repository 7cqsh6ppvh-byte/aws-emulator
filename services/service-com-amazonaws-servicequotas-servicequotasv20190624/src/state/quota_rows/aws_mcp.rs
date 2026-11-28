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
/// calls per second rather than counted. One constructor fills that so two rows of the
/// class cannot drift apart. The window, the usage metric and the sentence this service
/// words a rate quota with are not among the data available here, so these rows publish
/// none of them rather than members of this catalog's own.
fn mcp_tool_request_rate(code: &str, tool_name: &str, per_second: f64) -> QuotaRow {
    quota(format!("Rate of {tool_name} tool requests"), per_second)
        .code(code)
        .unit("Count/Second")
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
        // The per-tool rates. SOURCE: the recorded default-quota listing of this code,
        // which publishes each of these four tool rates at ten calls per second — the
        // rate is the row's own published fact, read from the listing per code rather
        // than carried over from a sibling row.
        mcp_tool_request_rate("L-24E93970", "call_aws", 10.0),
        mcp_tool_request_rate("L-7A518ECF", "retrieve_skill", 10.0),
        mcp_tool_request_rate("L-A2044E93", "search_documentation", 10.0),
        mcp_tool_request_rate("L-D98B3494", "get_regional_availability", 10.0),
        // The SESSION plane of the account, metered by the `AWS/Usage` resource count of
        // the sessions it holds — so the row also carries the window those counts are
        // published over. The sentence this service words the row with is not among the
        // data available here, so it publishes none rather than wording of this
        // catalog's own.
        quota("Concurrent sessions per account", 180.0)
            .code("L-E5DA7401")
            .metric(usage_metric(
                AWS_MCP_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "AccountSessionCount"),
                    ("Type", "Resource"),
                ],
            )),
    ]
}
