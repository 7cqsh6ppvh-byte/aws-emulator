// SPDX-License-Identifier: CC0-1.0

//! The Windows updates the published patch catalogue holds under the ids their VENDOR
//! publishes: the Knowledge Base article each update is published as, the Microsoft
//! Security Response Center bulletin it is published through, the product it applies to,
//! the severity that bulletin rates it at and the day it was released.
//!
//! A baseline names a patch one by one by the id its vendor publishes, not by an id this
//! service minted: for Windows, the formats "for lists of approved patches and rejected
//! patches" (`smithy_query(query="doc", shape="CreatePatchBaselineRequest",
//! member="ApprovedPatches")`) are the Knowledge Base article id of an update and the id of
//! the security bulletin it is published through, and `PATCH_ID` searches on the same
//! article id ("Sample values: `KB123456` | `KB4516046`",
//! `smithy_query(query="doc", shape="DescribeAvailablePatchesRequest", member="Filters")`).
//! So the catalogue a baseline is evaluated against has to hold its updates under those
//! published ids: a baseline naming a published update against a catalogue that holds none
//! of them makes nothing effective at all.
//!
//! The records here are that published data — one record per product an update applies to,
//! because one article is published for each of the products it updates and the catalogue
//! holds a record for each of them, carrying that product's own severity rating. Everything
//! else a read reports for one of them is DERIVED from the record the way it is for any
//! other patch of the catalogue ([`super::patch_catalog`]): the article the Knowledge Base
//! id addresses, the vendor publishing it, the product family and patch set that product
//! belongs to ([`super::patch_properties::PUBLISHED_PATCH_METADATA`]) and the catalogue's
//! own id for the record. The monthly stand-in records [`super::patch_catalog`] mints fill
//! the rest of a catalogue no emulator can hold whole; these are the entries a client names.

/// The description the vendor publishes for an update that closes a SECURITY issue, which
/// is the prose its article carries: the one description text the published catalogue holds
/// for such a record, whatever classification the catalogue files it under (RECORDED
/// BEHAVIOUR: the recorded catalogue reports this prose for `KB2032276`, a record it
/// classifies as `Updates`).
pub const SECURITY_ISSUE_DESCRIPTION: &str =
    "A security issue has been identified in a Microsoft software product that could affect \
     your system. You can help protect your system by installing this update from Microsoft. \
     For a complete listing of the issues that are included in this update, see the associated \
     Microsoft Knowledge Base article. After you install this item, you may have to restart \
     your computer.";

/// The description the vendor publishes for an update that FIXES issues rather than closing
/// a security one — the other prose an article of this catalogue carries.
pub const RESOLVE_ISSUES_DESCRIPTION: &str =
    "Install this update to resolve issues in Windows. For a complete listing of the issues \
     that are included in this update, see the associated Microsoft Knowledge Base article for \
     more information. After you install this item, you may have to restart your computer.";

/// The description the vendor publishes for a SERVICE PACK: a service pack is a roll-up of
/// everything published for the product before it, which is what its article says.
pub const SERVICE_PACK_DESCRIPTION: &str =
    "This service pack is an important update that includes previously released security, \
     performance, and stability updates. For a complete listing of the issues that are \
     included in this update, see the associated Microsoft Knowledge Base article. After you \
     install this item, you may have to restart your computer.";

/// One Windows update the catalogue holds under its published ids.
#[derive(Debug, Clone, Copy)]
pub struct PublishedWindowsUpdate {
    /// "The ID of the patch… This ID isn't the same as the Microsoft Knowledge Base ID"
    /// (`Patch$Id`): the id the published catalogue holds THIS record under — one record per
    /// product and architecture an article was published for — for the records this crate
    /// holds that id for, and `None` for a record whose catalogue id it does not, which is
    /// derived from the record's identity instead
    /// ([`super::patch_catalog::published_windows_update`]).
    ///
    /// The id is a fact of the catalogue rather than a value this service mints: it is the
    /// same in every account and Region, and a client that read it from one catalogue read
    /// names that record back by it.
    pub id: Option<&'static str>,
    /// "The Microsoft Knowledge Base ID of the patch" (`Patch$KbNumber`): the article the
    /// vendor publishes this update as, which is one of the two ids a baseline may name it
    /// by.
    pub kb_number: &'static str,
    /// "The ID of the Microsoft Security Response Center (MSRC) bulletin the patch is
    /// related to. For example, `MS14-045`" (`Patch$MsrcNumber`), and `None` for an update
    /// published through no bulletin. The other id a baseline may name the update by.
    pub msrc_number: Option<&'static str>,
    /// "The severity of the patch, such as `Critical`, `Important`, or `Moderate`"
    /// (`Patch$MsrcSeverity`): the rating the bulletin gives this update FOR THIS PRODUCT,
    /// and the value the catalogue publishes for an update no bulletin rates
    /// (`MSRC_SEVERITY` sample value `Unspecified`).
    pub msrc_severity: &'static str,
    /// "The classification of the patch" (`Patch$Classification`), one of the values the
    /// Windows catalogue publishes
    /// ([`super::patch_properties::PUBLISHED_PATCH_METADATA`]).
    pub classification: &'static str,
    /// "The specific product the patch is applicable for" (`Patch$Product`), spelled as the
    /// catalogue publishes it (`WindowsServer2016`).
    pub product: &'static str,
    /// "The title of the patch" (`Patch$Title`), as the vendor publishes the article's
    /// title.
    pub title: &'static str,
    /// "The description of the patch" (`Patch$Description`): the prose the vendor publishes
    /// for the article, which every record of the published catalogue carries.
    pub description: &'static str,
    /// "The date the patch was released" (`Patch$ReleaseDate`) as the vendor published it,
    /// as a calendar year, month and day. The instant of that day is the one the catalogue
    /// publishes its releases at ([`super::patch_catalog::published_release_instant`]).
    pub released: (i32, u32, u32),
}

/// The published Windows updates this catalogue holds.
///
/// Every field is the vendor's own published data for that update — the article id, its
/// title and description, the bulletin it went out in, the rating that bulletin gives it for
/// the product, and the catalogue's own id for the record where this crate holds it — so a
/// client that names one of these updates in a baseline, looks up its article or joins a
/// patch id reported here against a compliance report is working with the update the vendor
/// published rather than with a stand-in.
///
/// One article is published once per product AND architecture it applies to, so the
/// catalogue holds one record for each of them, each under its own catalogue id.
pub const PUBLISHED_WINDOWS_UPDATES: &[PublishedWindowsUpdate] = &[
    // The update on the canonical display driver, published for the two products it applies
    // to. The catalogue files it under `Updates` and rates it `Unspecified` — a record it
    // publishes through no bulletin — and holds the Windows 7 record under the id below
    // (RECORDED BEHAVIOUR: corpus `simparity-wire-aws-v1`, fixtures
    // `ssm-create-patch-baseline-and-inspect-patches` and
    // `ssm-patch-baseline-create-describe-effective-delete`).
    PublishedWindowsUpdate {
        id: Some("4a56e378-4c48-4284-abb0-a36028f5dbde"),
        kb_number: "KB2032276",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "Windows7",
        title: "Security Update for Windows 7 for x64-based Systems (KB2032276)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2010, 7, 13),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB2032276",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "WindowsServer2008R2",
        title: "Security Update for Windows Server 2008 R2 x64 Edition (KB2032276)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2010, 7, 13),
    },
    // The Windows Server Update Services service pack, published for the two products it
    // applies to; the Windows 7 record carries the catalogue id the recorded read of a new
    // baseline reports for it (fixture `ssm-describe-effective-patches-for-new-baseline`).
    PublishedWindowsUpdate {
        id: Some("11689671-f219-4480-bcd5-d2d4dbd5a6b6"),
        kb_number: "KB972455",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "Windows7",
        title: "Windows Server Update Services 3.0 SP2 (KB972455)",
        description: SERVICE_PACK_DESCRIPTION,
        released: (2009, 8, 25),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB972455",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "WindowsServer2008R2",
        title: "Windows Server Update Services 3.0 SP2 (KB972455)",
        description: SERVICE_PACK_DESCRIPTION,
        released: (2009, 8, 25),
    },
    // The Windows 7 and Windows Server 2008 R2 service pack: one record per product and
    // architecture it was published for, each under its own catalogue id, released on the
    // day the catalogue publishes for it (fixture
    // `ssm-create-patch-baseline-and-inspect-patches`).
    PublishedWindowsUpdate {
        id: Some("69e38aa3-5145-449f-ac7e-f01c3209d9cf"),
        kb_number: "KB976932",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "Windows7",
        title: "Windows 7 Service Pack 1 (KB976932)",
        description: SERVICE_PACK_DESCRIPTION,
        released: (2011, 5, 31),
    },
    PublishedWindowsUpdate {
        id: Some("b78b8e95-9e46-4f7a-9d1d-f64477bb7326"),
        kb_number: "KB976932",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "Windows7",
        title: "Windows 7 Service Pack 1 for x64-based Systems (KB976932)",
        description: SERVICE_PACK_DESCRIPTION,
        released: (2011, 5, 31),
    },
    PublishedWindowsUpdate {
        id: Some("977e0595-42da-4b87-8444-f692ae55155d"),
        kb_number: "KB976932",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "WindowsServer2008R2",
        title: "Windows Server 2008 R2 Service Pack 1 for x64-based Systems (KB976932)",
        description: SERVICE_PACK_DESCRIPTION,
        released: (2011, 5, 31),
    },
    // The cumulative updates of the newest server releases the catalogue publishes, each
    // under the catalogue id a recorded catalogue read reports for it (fixture
    // `ssm-catalog-describe-available-patches`, its unfiltered read and its
    // `WindowsServer2022` one).
    PublishedWindowsUpdate {
        id: Some("88879e50-8a32-4cef-ad64-bfe72d4b2d8f"),
        kb_number: "KB5044030",
        msrc_number: None,
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2025",
        title: "2024-10 Cumulative Update for .NET Framework 3.5 and 4.8.1 for Microsoft \
                server operating system version 24H2 for x64 (KB5044030)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2024, 11, 1),
    },
    PublishedWindowsUpdate {
        id: Some("2beefd72-9bae-4e75-8e85-70de0fd7bf12"),
        kb_number: "KB5006364",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "WindowsServer2022",
        title: "2021-11 Cumulative Update for .NET Framework 3.5 and 4.8 for Microsoft \
                server operating system version 21H2 for x64 (KB5006364)",
        description: RESOLVE_ISSUES_DESCRIPTION,
        released: (2021, 11, 9),
    },
    // The bulletin on the Server Message Block server, whose updates went out for every
    // product the vendor still supported that month — one record per product, all naming
    // the one bulletin.
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012212",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Only Quality Update for Windows 7 for x64-based Systems (KB4012212)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012215",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Monthly Quality Update for Windows 7 for x64-based Systems (KB4012215)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012213",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows8.1",
        title: "Security Only Quality Update for Windows 8.1 for x64-based Systems (KB4012213)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012216",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2012R2",
        title: "Security Monthly Quality Update for Windows Server 2012 R2 for x64-based \
                Systems (KB4012216)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012217",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2012",
        title: "Security Monthly Quality Update for Windows Server 2012 (KB4012217)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4012606",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows10",
        title: "2017-03 Cumulative Update for Windows 10 for x64-based Systems (KB4012606)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4013429",
        msrc_number: None,
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2016",
        title: "2017-03 Cumulative Update for Windows Server 2016 for x64-based Systems \
                (KB4013429)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2017, 3, 14),
    },
    // Updates the vendor published outside a bulletin: a runtime update, the code-signing
    // update and an end-of-support notification.
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB2999226",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "Windows8.1",
        title: "Update for Universal C Runtime in Windows (KB2999226)",
        description: RESOLVE_ISSUES_DESCRIPTION,
        released: (2015, 9, 8),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4474419",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Update for Windows 7 for x64-based Systems (KB4474419)",
        description: SECURITY_ISSUE_DESCRIPTION,
        released: (2019, 3, 12),
    },
    PublishedWindowsUpdate {
        id: None,
        kb_number: "KB4493132",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "Windows7",
        title: "Update for Windows 7 for x64-based Systems (KB4493132)",
        description: RESOLVE_ISSUES_DESCRIPTION,
        released: (2019, 4, 9),
    },
];
