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

/// One Windows update the catalogue holds under its published ids.
#[derive(Debug, Clone, Copy)]
pub struct PublishedWindowsUpdate {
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
    /// "The date the patch was released" (`Patch$ReleaseDate`) as the vendor published it,
    /// as a calendar year, month and day.
    pub released: (i32, u32, u32),
}

/// The published Windows updates this catalogue holds.
///
/// Every field is the vendor's own published data for that update — the article id, its
/// title, the bulletin it went out in and the rating that bulletin gives it for the product
/// — so a client that names one of these updates in a baseline, looks up its article or
/// joins a patch id reported here against a compliance report is working with the update
/// the vendor published rather than with a stand-in.
pub const PUBLISHED_WINDOWS_UPDATES: &[PublishedWindowsUpdate] = &[
    // The update the bulletin on the canonical display driver went out in, published for
    // the two products it applies to and rated for each of them.
    PublishedWindowsUpdate {
        kb_number: "KB2032276",
        msrc_number: Some("MS10-043"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Update for Windows 7 for x64-based Systems (KB2032276)",
        released: (2010, 7, 13),
    },
    PublishedWindowsUpdate {
        kb_number: "KB2032276",
        msrc_number: Some("MS10-043"),
        msrc_severity: "Important",
        classification: "SecurityUpdates",
        product: "WindowsServer2008R2",
        title: "Security Update for Windows Server 2008 R2 x64 Edition (KB2032276)",
        released: (2010, 7, 13),
    },
    // Two service packs, which the catalogue publishes through no bulletin at all.
    PublishedWindowsUpdate {
        kb_number: "KB972455",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "WindowsServer2008R2",
        title: "Windows Server Update Services 3.0 SP2 (KB972455)",
        released: (2009, 8, 25),
    },
    PublishedWindowsUpdate {
        kb_number: "KB976932",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "ServicePacks",
        product: "Windows7",
        title: "Windows 7 Service Pack 1 (KB976932)",
        released: (2011, 2, 22),
    },
    // The bulletin on the Server Message Block server, whose updates went out for every
    // product the vendor still supported that month — one record per product, all naming
    // the one bulletin.
    PublishedWindowsUpdate {
        kb_number: "KB4012212",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Only Quality Update for Windows 7 for x64-based Systems (KB4012212)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4012215",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Monthly Quality Update for Windows 7 for x64-based Systems (KB4012215)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4012213",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows8.1",
        title: "Security Only Quality Update for Windows 8.1 for x64-based Systems (KB4012213)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4012216",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2012R2",
        title: "Security Monthly Quality Update for Windows Server 2012 R2 for x64-based \
                Systems (KB4012216)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4012217",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2012",
        title: "Security Monthly Quality Update for Windows Server 2012 (KB4012217)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4012606",
        msrc_number: Some("MS17-010"),
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "Windows10",
        title: "2017-03 Cumulative Update for Windows 10 for x64-based Systems (KB4012606)",
        released: (2017, 3, 14),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4013429",
        msrc_number: None,
        msrc_severity: "Critical",
        classification: "SecurityUpdates",
        product: "WindowsServer2016",
        title: "2017-03 Cumulative Update for Windows Server 2016 for x64-based Systems \
                (KB4013429)",
        released: (2017, 3, 14),
    },
    // Updates the vendor published outside a bulletin: a runtime update, the code-signing
    // update and an end-of-support notification.
    PublishedWindowsUpdate {
        kb_number: "KB2999226",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "Windows8.1",
        title: "Update for Universal C Runtime in Windows (KB2999226)",
        released: (2015, 9, 8),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4474419",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "SecurityUpdates",
        product: "Windows7",
        title: "Security Update for Windows 7 for x64-based Systems (KB4474419)",
        released: (2019, 3, 12),
    },
    PublishedWindowsUpdate {
        kb_number: "KB4493132",
        msrc_number: None,
        msrc_severity: "Unspecified",
        classification: "Updates",
        product: "Windows7",
        title: "Update for Windows 7 for x64-based Systems (KB4493132)",
        released: (2019, 4, 9),
    },
];
