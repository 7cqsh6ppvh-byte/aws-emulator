// SPDX-License-Identifier: CC0-1.0

//! Amazon QuickSight's published default-quota catalog.

use super::*;

/// Amazon QuickSight's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `quicksight` service code, and the
/// recorded default-quota listing of that code for which `QuotaCode` names which quota,
/// for the value, unit and adjustability each publishes and for the `Description` the
/// service publishes under a code the listing states one for: the service publishes the
/// planes of a space and of the account beside the retention, size and nesting limits of
/// its agent features, which is why the rows are named for what the quota bounds rather
/// than for a resource type, and the concurrent tool executions, installed connectors and
/// per-user artifact storage of those same features. The remaining codes that listing
/// reports name quotas whose published name or value no source available here states, and
/// a code identifies ONE
/// quota, so those rows are left to the default-quota-set gap rather than published under
/// a guessed binding (see [`crate::state::descriptive_quota_code`]).
///
/// That listing states two further quotas of this service — the DATA CAPACITY one index
/// may hold (`L-2EDD261C`, measured in megabytes and published as a hard limit) and the
/// CREDENTIALS of Amazon Quick Automate (`L-29203CBA`, published as adjustable) — and the
/// SENTENCE this service publishes under three codes whose quota was already published here
/// (`L-1389E97F`, `L-E653EE50` and `L-CD711E4F`), the last two of which it publishes as NOT
/// adjustable, so each of those rows carries what that listing states for its own code. It
/// names one more plane, the days a pinned or in-folder conversation's history is retained
/// for (`L-197D9B71`), without its limit: the figure of this service's other
/// retention-in-days rows is NOT that plane's — the recorded listing of this code reports a
/// different one — so publishing a row for it would serve a limit AWS contradicts, and it is
/// published under no row until its own figure can be sourced.
pub(in crate::state) fn quicksight_quotas() -> Vec<QuotaRow> {
    vec![
        // The CONCURRENT TOOL EXECUTIONS of the account's agents, beside the connectors it
        // may have installed (`L-E653EE50`) and the artifact storage one user may hold
        // (`L-CD711E4F`, measured in megabytes rather than counted) — each under the code
        // the recorded listing binds the plane to and with the name, value, unit, sentence
        // and adjustability it reports for it, which is a HARD limit for all three: the
        // executions run within one conversation, the connectors and the artifacts belong
        // to one user, and none of the three is an allowance an account may ask to raise.
        quota("Maximum concurrent tool executions", 20.0)
            .code("L-1389E97F")
            .fixed()
            .describe(
                "The maximum number of tool executions that can run concurrently within a \
                 conversation.",
            ),
        // A depth AWS publishes as a hard limit of the automation.
        quota("Amazon Quick Automate Maximum Nesting Depth", 6.0)
            .code("L-12A1F6CA")
            .fixed()
            .describe("Maximum nesting depth allowed in an automation in Amazon Quick Automate"),
        // A size rather than a count, so the row carries the unit AWS measures it in,
        // and the sentence AWS publishes for it names that unit.
        quota(
            "Maximum total size of attached reference documents per chat agent",
            50.0,
        )
        .code("L-26532294")
        .unit("Megabytes")
        .fixed()
        .describe(
            "The maximum size in megabytes (MBs) of all reference documents attached to a chat \
             agent.",
        ),
        // The resource plane of a space, which AWS publishes as fixed.
        quota("Maximum number of resources per space", 100.0)
            .code("L-39A09B2E")
            .fixed()
            .describe("The maximum number of resources that can be linked to a space."),
        // The hours an approved session stays approved for, which AWS publishes as a hard
        // limit, and the automations of an account, which it publishes as adjustable. Each
        // carries the sentence the recorded listing reports under its own code — the
        // automation plane's in the voice this service words its Quick Automate planes in,
        // without a closing period.
        quota("Session approval expiry in hours", 12.0)
            .code("L-3B893AF4")
            .fixed()
            .describe(
                "The number of hours before a session approval expires and must be renewed.",
            ),
        quota("Amazon Quick Automate Maximum Automations", 1000.0)
            .code("L-5FE00BED")
            .describe(
                "Maximum number of Automations allowed across all Automation Groups in Amazon \
                 Quick Automate",
            ),
        quota("Scheduled task history retention in days", 365.0)
            .code("L-7DB5CFE0")
            .fixed()
            .describe("The number of days scheduled task run history is retained."),
        // A size measured in gigabytes rather than a count, which AWS publishes as a hard
        // limit of the agent, with the sentence the recorded listing reports under the code.
        quota("Maximum custom agent files size", 1.0)
            .code("L-8926DD84")
            .unit("Gigabytes")
            .fixed()
            .describe(
                "The maximum total size in gigabytes (GBs) of files associated with a custom \
                 agent.",
            ),
        quota("Custom agent artifact retention in days", 365.0)
            .code("L-90F283DF")
            .fixed()
            .describe("The number of days custom agent artifacts are retained before deletion."),
        // The DATA CAPACITY one index may hold, published under the code the recorded
        // listing states for the plane, in the megabytes it measures it in, at its published
        // default and as a hard limit.
        quota("Maximum total data capacity of an index", 60_000.0)
            .code("L-2EDD261C")
            .unit("Megabytes")
            .fixed(),
        // The CREDENTIALS of Amazon Quick Automate, published under the code the recorded
        // listing states for the plane, at its published default and as adjustable. The
        // sentence this service publishes for it is not among the data available here, so the
        // row carries none.
        quota("Amazon Quick Automate Maximum Credentials", 200.0).code("L-29203CBA"),
        quota("Maximum total artifact storage per user", 51_200.0)
            .code("L-CD711E4F")
            .unit("Megabytes")
            .fixed()
            .describe(
                "The maximum total size in megabytes (MBs) of all artifacts stored in a \
                 user's personal space.",
            ),
        quota("Maximum number of approval policies per account", 500.0)
            .code("L-D75C2D48")
            .describe(
                "The maximum number of approval policies that can be created in a single account \
                 across all asset types.",
            ),
        quota("Maximum installed connectors", 100.0)
            .code("L-E653EE50")
            .fixed()
            .describe(
                "The maximum number of connectors (A2A and MCP) a user can have installed.",
            ),
    ]
}
