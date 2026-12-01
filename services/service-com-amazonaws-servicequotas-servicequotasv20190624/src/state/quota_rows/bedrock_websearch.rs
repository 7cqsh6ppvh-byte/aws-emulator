// SPDX-License-Identifier: CC0-1.0

//! Amazon Bedrock Web Search's published default-quota catalog.

use super::*;

/// One TOOL-QUERY rate of this service: how many queries of one of its tools may be made
/// per second.
///
/// Every member of such a row but the tool's own name is the same across the class — the
/// quota is named `Rate of <tool> queries`, measured in queries per second rather than
/// counted, published as adjustable, and worded as the queries of that tool one account
/// may make per second in a Region — so one constructor fills it and two rows of the
/// class cannot drift apart.
///
/// The window and the usage series AWS meters a query rate of this service over are not
/// among the data available here, so no row of the class publishes a `Period` or a
/// `UsageMetric`.
fn tool_query_rate(code: &str, tool: &str, queries_per_second: f64) -> QuotaRow {
    quota(format!("Rate of {tool} queries"), queries_per_second)
        .code(code)
        .unit("Count/Second")
        .describe(&format!(
            "The maximum number of {tool} queries per second in this account in the current \
             region."
        ))
}

/// Amazon Bedrock Web Search's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `bedrock-websearch` service code,
/// which states which quota each `QuotaCode` names and the facts published under it.
///
/// Both rows that listing carries are published, each under the `L-` code AWS mints for
/// it, in code order: the SEARCH tool's query rate and the FETCH tool's own
/// (`L-C4E07D49`), which is a quota of its own tool rather than a second reading of the
/// search rate.
pub(in crate::state) fn bedrock_websearch_quotas() -> Vec<QuotaRow> {
    vec![
        // The QUERY rate of the web search tool, beside the web fetch tool's own: both
        // measured in queries per second and published as adjustable.
        tool_query_rate("L-39158EC4", "Bedrock Web Search Tool", 10.0),
        tool_query_rate("L-C4E07D49", "Bedrock Web Fetch Tool", 10.0),
    ]
}
