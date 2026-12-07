// SPDX-License-Identifier: CC0-1.0

//! Amazon WorkSpaces' published default-quota catalog.

use super::*;

/// Amazon WorkSpaces' published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `workspaces` service code (what
/// `aws service-quotas list-aws-default-service-quotas --service-code workspaces` reports,
/// which is the "Amazon WorkSpaces quotas" page of its administration guide), and the
/// `QuotaCode`s that catalog is keyed on.
///
/// WorkSpaces publishes a quota PER HARDWARE BUNDLE class — the WorkSpaces of each
/// graphics family start at zero for a new account, so running one at all needs an
/// increase — beside the image, directory and access-control planes of the account and
/// the request rate of each of its APIs. A rate row is built by [`request_rate`], so it
/// carries the one-second window AWS publishes it over and the `AWS/Usage` `CallCount` of
/// the API it throttles; a plane row is metered instead by the `AWS/Usage` `ResourceCount`
/// of that plane's own series, which carries the window those counts are published over,
/// and is described by the sentence AWS publishes for a counted plane
/// ([`resource_count_plane`]).
///
/// The recorded listing states the quota published under `L-40A36AF9`
/// (`Graphics.g6.4xlarge WorkSpaces`), under `L-BD784BE1` (`Graphics.g6.16xlarge
/// WorkSpaces`), under `L-63F14199` (`Graphics.g7.2xlarge WorkSpaces`), under
/// `L-F64A92CF` (`Graphics.g7.4xlarge WorkSpaces`), under `L-6E205E73`
/// (`Graphics.g6f.2xlarge WorkSpaces`), under `L-EF6817EC` (`Graphics.gr6.4xlarge
/// WorkSpaces`), under `L-8C70C791` (the General
/// Purpose Value streaming instances of the account's WorkSpaces Pools, 50) and under
/// `L-9A67B5CB` (the account's `Standby WorkSpaces`, 5), under `L-F7854FE2` (the General
/// Purpose PowerPro streaming instances of its WorkSpaces Pools, 10) and under
/// `L-F61D0B79` (the IP access control groups of ONE DIRECTORY, 25), every one of them
/// metered by that
/// plane's resource count and described by that plane's own sentence — except the
/// per-directory plane, which is counted on one directory rather than on the account and
/// is therefore metered by no account-level series and published over no window. The
/// connection-alias
/// association count, the `DescribeAccount` and `CreateTags` rates, the per-directory
/// certificate count, the `StartWorkspaces`, `AssociateIpGroups`, `RebootWorkspaces` and
/// `StopWorkspaces`
/// rates this catalog used to key on those
/// codes are NOT published here: no source available here states AWS's code for them, so
/// they are left to the default-quota-set gap rather than served under another quota's
/// code. A row whose published `Description` no source available here states carries none,
/// rather than a sentence this emulator words itself.
///
/// A ROW'S MEASUREMENT BLOCK FOLLOWS ITS CLASS, which those bindings are the source for: a
/// counted plane OF THE ACCOUNT — its WorkSpaces, the WorkSpaces of one hardware family,
/// its pools, its streaming instances — is metered by that plane's `AWS/Usage`
/// `ResourceCount`, at its `Maximum`, under the `Resource` usage type and over the
/// five-minute window those counts are published over, never as a per-second `CallCount` of
/// an API; the series is the plane's own words joined with its final noun singular, the
/// spelling the recorded bundle and streaming-instance rows carry
/// (`GeneralPurposeValueStreamingInstancesForWorkSpacesPool`,
/// `GraphicsG64xlargeWorkSpace`, `StandbyWorkSpace`).
///
/// THE ADJUSTABILITY OF A CODE is reported by the recorded listing per CODE rather than per
/// plane, so every row below carries the adjustability recorded for ITS code rather than
/// one its plane would imply.
///
/// THE CODE NO SOURCE BINDS. `L-158CE743` is a code this catalog publishes whose own quota
/// no source available here names: the recording fixes its limit (0) and its adjustability
/// and nothing else, so the row keeps that limit and carries the plane the `L-9A67B5CB`
/// binding displaced — the `DeleteIpGroup` rate — for the members no source states, as the
/// module header says such a row does. That is not a claim that AWS publishes that rate
/// under that code.
///
/// WHAT IS STILL UNBOUND. The recorded listing shows that the quota published under each of
/// this catalog's REMAINING codes is not the row served under it here, but states neither
/// the quota nor any of its members, so no pairing for them can be sourced. Each of those
/// codes therefore keeps the row it carries until a source binds it — `L-34D55C89` the
/// `RebuildWorkspaces` rate the `L-F61D0B79` binding displaced — since minting a pairing
/// here would publish one quota's metadata under another quota's code, which is the fault
/// this rule exists to prevent.
pub(in crate::state) fn workspaces_quotas() -> Vec<QuotaRow> {
    let rate = |code: &str, api: &str, per_second: f64| {
        request_rate(code, WORKSPACES_USAGE_SERVICE, api, per_second)
    };
    vec![
        // The WorkSpaces of the account and of each hardware family: counted planes of the
        // account, so each is metered by that plane's own `AWS/Usage` RESOURCE count over
        // the window those counts are published over, the way the recorded bundle rows
        // below are ([`graphics_bundle`]).
        resource_count_plane(
            "L-011B3C20",
            "WorkSpaces",
            1.0,
            WORKSPACES_USAGE_SERVICE,
            "WorkSpace",
            "WorkSpaces",
        ),
        resource_count_plane(
            "L-0798A2C9",
            "Graphics WorkSpaces",
            0.0,
            WORKSPACES_USAGE_SERVICE,
            "GraphicsWorkSpace",
            "Graphics WorkSpaces",
        )
        .fixed(),
        resource_count_plane(
            "L-07C6D3A5",
            "GraphicsPro WorkSpaces",
            0.0,
            WORKSPACES_USAGE_SERVICE,
            "GraphicsProWorkSpace",
            "GraphicsPro WorkSpaces",
        ),
        resource_count_plane(
            "L-0B7D5CA2",
            "Graphics.g4dn WorkSpaces",
            0.0,
            WORKSPACES_USAGE_SERVICE,
            "GraphicsG4dnWorkSpace",
            "Graphics.g4dn WorkSpaces",
        ),
        resource_count_plane(
            "L-0E312A12",
            "GraphicsPro.g4dn WorkSpaces",
            0.0,
            WORKSPACES_USAGE_SERVICE,
            "GraphicsProG4dnWorkSpace",
            "GraphicsPro.g4dn WorkSpaces",
        )
        .fixed(),
        // A code whose own published quota no source available here states. The recorded
        // listing fixes its LIMIT and its adjustability but not WHICH quota it publishes,
        // so the row keeps the sourced limit (0, adjustable) and carries the plane the
        // `L-9A67B5CB` binding displaced for the members no source states: the name, the
        // sentence, the one-second window and the `DeleteIpGroup` call count (see the
        // header). That is not a claim that AWS publishes that rate under this code.
        rate("L-158CE743", "DeleteIpGroup", SOURCED_L158CE743_LIMIT),
        resource_count_plane(
            "L-18CE281C",
            "WorkSpaces Pools",
            0.0,
            WORKSPACES_USAGE_SERVICE,
            "WorkSpacesPool",
            "WorkSpaces pools",
        ),
        quota("WorkSpaces Personal bundles", 25.0)
            .code("L-18F1706C")
            .describe(
                "The maximum number of custom WorkSpaces Personal bundles in this account \
                 in the current Region.",
            ),
        quota("Images", 5.0)
            .code("L-254B485B")
            .describe(
                "The maximum number of WorkSpaces images in this account in the current \
                 Region.",
            ),
        quota("Image copy requests in progress", 5.0)
            .code("L-2F7BEDD3")
            .describe("The maximum number of image copy requests running at once."),
        quota("IP access control groups per Region", 100.0)
            .code("L-337DA39D")
            .describe(
                "The maximum number of IP access control groups in this account in the \
                 current Region.",
            ),
        quota("Rules per IP access control group", 10.0)
            .code("L-34278094")
            .describe("The maximum number of rules in one IP access control group."),
        // The `RebuildWorkspaces` rate, the plane the `L-F61D0B79` binding displaced,
        // published under the code that binding vacated, at this code's own recorded
        // adjustability (see the header).
        rate("L-34D55C89", "RebuildWorkspaces", 5.0),
        quota("Connection aliases per account", 20.0)
            .code("L-3AC69A9E")
            .describe(
                "The maximum number of connection aliases in this account in the current \
                 Region.",
            ),
        graphics_bundle("L-40A36AF9", "Graphics.g6.4xlarge", "GraphicsG64xlargeWorkSpace"),
        quota("Registered directories", 50.0)
            .code("L-465DA8AF")
            .describe(
                "The maximum number of directories registered with WorkSpaces in this \
                 account in the current Region.",
            ),
        quota("Tags per resource", 50.0)
            .code("L-5782CB4D")
            .fixed()
            .describe("The maximum number of tags on one WorkSpaces resource."),
        // The Graphics.g7.2xlarge bundle plane, published like the other bundle rows:
        // the series its count is published under follows the one the recorded
        // `Graphics.g6.4xlarge` and `Graphics.g6.16xlarge` rows carry.
        graphics_bundle("L-63F14199", "Graphics.g7.2xlarge", "GraphicsG72xlargeWorkSpace"),
        // The Graphics.g6f.2xlarge bundle plane, which the recorded listing publishes
        // under this code like the other bundle rows.
        graphics_bundle(
            "L-6E205E73",
            "Graphics.g6f.2xlarge",
            "GraphicsG6f2xlargeWorkSpace",
        ),
        rate("L-70A02F17", "AuthorizeIpRules", 5.0),
        rate("L-843E43DA", "CreateIpGroup", 5.0).fixed(),
        // The streaming-instance plane of the account's WorkSpaces Pools, metered by that
        // plane's own resource count rather than by a call count. The sentence the service
        // describes it with names the instances as ones that CAN BE USED FOR its pools,
        // which is why the counted text is not the quota's own name.
        resource_count_plane(
            "L-8C70C791",
            "General Purpose Value streaming instances for WorkSpaces Pools",
            50.0,
            WORKSPACES_USAGE_SERVICE,
            "GeneralPurposeValueStreamingInstancesForWorkSpacesPool",
            "General Purpose Value streaming instances that can be used for WorkSpaces \
             Pools",
        ),
        rate("L-925915DC", "CreateWorkspaces", 5.0),
        // The STANDBY WorkSpaces of the account, which the recorded listing publishes
        // under this code, metered by that plane's own resource count.
        resource_count_plane(
            "L-9A67B5CB",
            "Standby WorkSpaces",
            5.0,
            WORKSPACES_USAGE_SERVICE,
            "StandbyWorkSpace",
            "Standby WorkSpaces",
        ),
        rate("L-9C1F7EB2", "DeleteTags", 5.0),
        rate("L-BCACAEBC", "DeleteWorkspaceImage", 5.0),
        graphics_bundle(
            "L-BD784BE1",
            "Graphics.g6.16xlarge",
            "GraphicsG616xlargeWorkSpace",
        ),
        rate("L-BE9A8466", "DescribeIpGroups", 10.0),
        rate("L-C266A5F4", "DescribeTags", 10.0),
        rate("L-C76331EA", "DescribeWorkspaceBundles", 10.0),
        rate("L-D34D6523", "DescribeWorkspaceDirectories", 10.0),
        rate("L-D6CFBE96", "DescribeWorkspaces", 10.0),
        rate("L-E2CD2905", "DescribeWorkspacesConnectionStatus", 10.0),
        rate("L-EEB759DE", "ModifyWorkspaceProperties", 5.0).fixed(),
        // The Graphics.gr6.4xlarge bundle plane, which the recorded listing publishes
        // under this code like the other bundle rows.
        graphics_bundle(
            "L-EF6817EC",
            "Graphics.gr6.4xlarge",
            "GraphicsGr64xlargeWorkSpace",
        ),
        // The IP access control groups of ONE DIRECTORY, which the recorded listing
        // publishes under this code at 25: a plane counted on one directory rather than on
        // the account, so it is metered by no account-level `AWS/Usage` series and carries
        // no window.
        quota("IP access control groups per directory", 25.0)
            .code("L-F61D0B79")
            .fixed()
            .describe(
                "The maximum number of IP access control groups associated with one \
                 directory.",
            ),
        graphics_bundle("L-F64A92CF", "Graphics.g7.4xlarge", "GraphicsG74xlargeWorkSpace"),
        // The General Purpose PowerPro streaming instances of the account's WorkSpaces
        // Pools, which the recorded listing publishes under this code at 10: a counted
        // plane of the account, metered by that plane's own resource count over the window
        // those counts are published over rather than as a call rate. The `StopWorkspaces`
        // rate this code had carried is left with no code of its own and is therefore
        // published under no row (see the header).
        resource_count_plane(
            "L-F7854FE2",
            "General Purpose PowerPro streaming instances for WorkSpaces Pools",
            10.0,
            WORKSPACES_USAGE_SERVICE,
            "GeneralPurposePowerProStreamingInstancesForWorkSpacesPool",
            "General Purpose PowerPro streaming instances that can be used for WorkSpaces \
             Pools",
        ),
    ]
}

/// The name `AWS/Usage` publishes Amazon WorkSpaces' API call counts under.
///
/// It is the `Service` dimension value a `GetMetricData` query has to name for one of
/// these counts, so it is held once here rather than spelled at each row.
const WORKSPACES_USAGE_SERVICE: &str = "WorkSpaces";

/// The `Value` the recorded listing publishes under `L-158CE743`.
///
/// SOURCE: the recorded default-quota listing of `workspaces`, which reports that code's
/// limit as 0 while naming no quota for it. It is the one member of that row a source
/// states, so it is kept whatever plane the row carries for the members no source states
/// (see [`workspaces_quotas`]).
const SOURCED_L158CE743_LIMIT: f64 = 0.0;

/// One Amazon WorkSpaces GRAPHICS BUNDLE quota: how many WorkSpaces of that hardware
/// bundle the account may run in the Region.
///
/// SOURCE: the recorded default-quota listing of `workspaces`, which publishes such a row
/// under the name `<Bundle> WorkSpaces`, at the zero a new account starts at, described as
/// a count of those WorkSpaces and metered like every other plane of the account
/// ([`resource_count_plane`]). Those are the quota's published members, so one constructor
/// fills them and two rows of the class cannot drift apart.
fn graphics_bundle(code: &str, bundle: &str, usage_resource: &str) -> QuotaRow {
    let counted = format!("{bundle} WorkSpaces");
    resource_count_plane(
        code,
        &counted,
        0.0,
        WORKSPACES_USAGE_SERVICE,
        usage_resource,
        &counted,
    )
}
