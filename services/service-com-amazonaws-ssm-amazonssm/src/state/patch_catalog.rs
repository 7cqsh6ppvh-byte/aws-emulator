// SPDX-License-Identifier: CC0-1.0

//! The individual patches Patch Manager PUBLISHES for an operating system, and which of
//! them one patch baseline makes EFFECTIVE.
//!
//! [`super::patch_properties`] holds the patch metadata Patch Manager publishes as
//! PROPERTY LISTS — the products, product families, classifications and severities an
//! operating system's available patches carry. The patches THEMSELVES are the same
//! catalogue seen one patch at a time: a vendor publishes its updates on a monthly
//! release cycle, so the catalogue of an operating system is one patch per published
//! product per monthly release ([`published_patches`]), carrying the property values that
//! product's group publishes. It exists in every account and Region without anybody
//! creating it, the way the predefined baselines
//! ([`super::patch_baselines::PREDEFINED_BASELINES`]) and the published documents do, and
//! no call of this service's model adds a patch to it.
//!
//! What a client NAMES a patch by is the id its vendor publishes it under — a Knowledge
//! Base article, or the security bulletin the update went out in — so the catalogue holds
//! the updates published under those ids ([`super::published_windows_updates`]) beside the
//! monthly stand-ins: a baseline naming a published update is evaluated against the record
//! the vendor published for it rather than against nothing.
//!
//! What makes a published patch EFFECTIVE is a patch baseline: "the current effective
//! patches (the patch and the approval state) for the specified patch baseline"
//! (`DescribeEffectivePatchesForPatchBaseline`). The approval state is computed from what
//! the baseline's own write persisted ([`effective_patches`]) rather than stored beside
//! the patch, so a baseline that is created, and later a baseline that is updated, needs
//! no second copy of the catalogue: the patch's own release date and the rule that selects
//! it are what decide whether it "is currently approved, due to be approved by a rule,
//! explicitly approved, or explicitly rejected and the date the patch was or will be
//! approved" (`EffectivePatch`).

use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::maintenance_windows::calendar_instant;
use super::patch_baselines::{PatchBaselineRecord, DEFAULT_APPROVED_PATCHES_COMPLIANCE_LEVEL};
use super::patch_properties::{
    PublishedPatchGroup, PATCH_SET_OPERATING_SYSTEM, PROPERTY_CLASSIFICATION,
    PROPERTY_MSRC_SEVERITY, PROPERTY_PRIORITY, PROPERTY_PRODUCT, PROPERTY_PRODUCT_FAMILY,
    PROPERTY_SEVERITY, PUBLISHED_PATCH_METADATA,
};
use super::published_windows_updates::{PublishedWindowsUpdate, PUBLISHED_WINDOWS_UPDATES};
use crate::ops::types::{EffectivePatch, Patch, PatchFilterGroup, PatchStatus};

/// The patch is approved in the baseline: a rule selected it and the date that rule
/// approves it on has passed. One of the modelled `PatchDeploymentStatus` values
/// (`crate::ops::types::PATCH_DEPLOYMENT_STATUS_VALUES`).
pub const DEPLOYMENT_STATUS_APPROVED: &str = "APPROVED";

/// The patch is "due to be approved by a rule" (`EffectivePatch`): a rule selected it and
/// the date that rule approves it on has not arrived. Another modelled value.
pub const DEPLOYMENT_STATUS_PENDING_APPROVAL: &str = "PENDING_APPROVAL";

/// The baseline names the patch in its "list of explicitly approved patches"
/// (`CreatePatchBaseline$ApprovedPatches`). Another modelled value.
pub const DEPLOYMENT_STATUS_EXPLICIT_APPROVED: &str = "EXPLICIT_APPROVED";

/// The baseline names the patch in its "list of explicitly rejected patches"
/// (`CreatePatchBaseline$RejectedPatches`). The last modelled value.
pub const DEPLOYMENT_STATUS_EXPLICIT_REJECTED: &str = "EXPLICIT_REJECTED";

/// The filter key whose values are the patch sets a patch belongs to: "the available
/// filter keys for `WINDOWS` are `PATCH_SET`, `PRODUCT`, `PRODUCT_FAMILY`,
/// `CLASSIFICATION`, and `MSRC_SEVERITY`" (`PatchFilter`). One of the modelled
/// `PatchFilterKey` values (`crate::ops::types::PATCH_FILTER_KEY_VALUES`).
pub const FILTER_KEY_PATCH_SET: &str = "PATCH_SET";

/// The filter key whose values name individual patches: "`PATCH_ID` Sample values:
/// `KB123456` | `KB4516046`" (`DescribeAvailablePatches$Filters`), so for a Windows patch
/// the value is its Microsoft Knowledge Base id. Another modelled `PatchFilterKey` value.
pub const FILTER_KEY_PATCH_ID: &str = "PATCH_ID";

/// The filter key whose values name the package a Linux patch updates: "`NAME` Sample
/// values: `kernel-headers` | `samba-python` | `php`"
/// (`smithy_query(query="doc", shape="DescribeAvailablePatchesRequest", member="Filters")`).
pub const FILTER_KEY_NAME: &str = "NAME";

/// The filter key whose values are the epoch of that package: "`EPOCH` Sample values: `0` |
/// `1`" (same doc).
pub const FILTER_KEY_EPOCH: &str = "EPOCH";

/// The filter key whose values are its version: "`VERSION` Sample values: `78.6.1` |
/// `4.10.16`" (same doc).
pub const FILTER_KEY_VERSION: &str = "VERSION";

/// The filter key whose values are its release: "`RELEASE` Sample values: `9.56.amzn1` |
/// `1.amzn2`" (same doc).
pub const FILTER_KEY_RELEASE: &str = "RELEASE";

/// The filter key whose values are the architecture it is built for: "`ARCH` Sample values:
/// `i686` | `x86_64`" (same doc).
pub const FILTER_KEY_ARCH: &str = "ARCH";

/// The filter key whose values are the repository it is published in: "`REPOSITORY` Sample
/// values: `Core` | `Updates`" (same doc).
pub const FILTER_KEY_REPOSITORY: &str = "REPOSITORY";

/// The filter key whose values name the advisory a Linux patch is published through:
/// "`ADVISORY_ID` Sample values: `ALAS-2018-1058` | `ALAS2-2021-1594`" (same doc).
pub const FILTER_KEY_ADVISORY_ID: &str = "ADVISORY_ID";

/// The filter key whose values name a vulnerability that advisory addresses: "`CVE_ID`
/// Sample values: `CVE-2018-3615` | `CVE-2020-1472`" (same doc).
pub const FILTER_KEY_CVE_ID: &str = "CVE_ID";

/// The filter key whose values name a bug it closes: "`BUGZILLA_ID` Sample values:
/// `1463241`" (same doc).
pub const FILTER_KEY_BUGZILLA_ID: &str = "BUGZILLA_ID";

/// The epoch the packages this catalogue publishes carry: "the epoch of the patch"
/// (`Patch$Epoch`) is modelled with a default of `0`, and the catalogue publishes no
/// package whose vendor has had to raise it, so every published package carries that
/// default — which is what an `EPOCH` filter searches against.
pub const PUBLISHED_PACKAGE_EPOCH: &str = "0";

/// The classification a patch published through a SECURITY advisory carries, one of the
/// update kinds an RPM-based distribution publishes
/// ([`super::patch_properties::PUBLISHED_PATCH_METADATA`]). It is what gives a patch an
/// advisory id and the vulnerability and bug ids that advisory addresses: the other update
/// kinds are not published through a security advisory at all.
pub const SECURITY_CLASSIFICATION: &str = "Security";

/// The filter value that "matches all values" of its key (`PatchFilter`: "The filter
/// values can be exact values for the patch property given as a key, or a wildcard (*),
/// which matches all values").
pub const FILTER_VALUE_WILDCARD: &str = "*";

/// The one operating system whose patch baselines an effective-patch read reports:
/// "Applies to patch baselines for Windows only"
/// (`DescribeEffectivePatchesForPatchBaseline`).
pub const EFFECTIVE_PATCH_OPERATING_SYSTEM: &str = PATCH_SET_OPERATING_SYSTEM;

/// What an effective-patch read of a baseline of another operating system reports: the
/// clause the modelled refusal words this case with — "the operation isn't supported for
/// the operating system" (`UnsupportedOperatingSystem`) — naming the operating system the
/// baseline applies to.
pub fn unsupported_operating_system(operating_system: &str) -> String {
    format!("The operation isn't supported for the operating system {operating_system}.")
}

/// The lower bound the modelled page size of an effective-patch read carries
/// (`DescribeEffectivePatchesForPatchBaselineRequest$MaxResults`, range 1..100).
pub const MIN_EFFECTIVE_PATCH_PAGE_SIZE: i32 = 1;

/// The upper bound of the same member, and the page a request naming no `MaxResults` is
/// served up to: "the maximum number of patches to return (per page)" bounds a page the
/// caller asked to be bounded, so a caller asking for no bound is served the whole page
/// the operation allows.
pub const MAX_EFFECTIVE_PATCH_PAGE_SIZE: i32 = 100;

/// The page size an effective-patch read serves, or the refusal message for a `MaxResults`
/// outside the modelled range — which the boundary walk already refuses, so this is a
/// backstop rather than the first line of defence (see [`super::page_size`]).
pub fn effective_patch_page_size(max_results: Option<i32>) -> Result<usize, String> {
    super::page_size(
        max_results,
        MIN_EFFECTIVE_PATCH_PAGE_SIZE,
        MAX_EFFECTIVE_PATCH_PAGE_SIZE,
    )
}

/// How many monthly releases of an operating system's patches the published catalogue
/// holds, counting back from the most recent one.
///
/// This is the EMULATOR's own catalogue depth rather than a figure Patch Manager
/// publishes: a vendor's catalogue grows for as long as it keeps publishing, and a read of
/// it has to answer in one page sequence, so the catalogue here is the most recent year of
/// releases. A rule's approval window is bounded by the same calendar
/// (`PatchRule$ApproveAfterDays`, range 0..360), so a year of releases is enough for every
/// window a rule can state to land inside the catalogue.
pub const MONTHLY_RELEASES: usize = 12;

/// The day of the month a monthly release lands on, counted in whole weeks from the first
/// of the month: a vendor that publishes monthly publishes on the SECOND occurrence of one
/// weekday, so the release of a month is the second [`RELEASE_WEEKDAY`] in it.
const RELEASE_WEEK: u32 = 2;

/// The weekday a monthly release lands on, as the one release instant the model's own
/// example names does (`PatchRule$ApproveAfterDays`: "If a patch is released at
/// `2025-11-09T18:00:00Z`"), which is a Tuesday.
const RELEASE_WEEKDAY: ::chrono::Weekday = ::chrono::Weekday::Tue;

/// The hour of the day, in the vendor's OWN time zone, a release is published at: the
/// catalogue publishes a release at ten in the morning where the vendor publishes it from,
/// which is what the model's own example instant reads as
/// (`PatchRule$ApproveAfterDays`: "If a patch is released at `2025-11-09T18:00:00Z`", ten in
/// the morning Pacific standard time) — and what the release instants of the records this
/// crate holds the published catalogue's own data for read as, on either side of the
/// daylight-saving boundary ([`published_release_instant`]).
const RELEASE_HOUR_LOCAL: u32 = 10;

/// The time zone the vendor publishes its releases from, named so the ZONE DATABASE carries
/// its offset and its daylight-saving boundaries — the way every other zone of this crate is
/// read ([`super::change_calendar`]'s civil-time reader and
/// [`super::maintenance_windows`]'s schedule zone).
const RELEASE_ZONE: ::chrono_tz::Tz = ::chrono_tz::America::Los_Angeles;

/// The instant the catalogue publishes a release of the day `year`-`month`-`day` at:
/// [`RELEASE_HOUR_LOCAL`] in [`RELEASE_ZONE`], read in UTC the way every release date of this
/// catalogue is ("Patch Manager evaluates patch release dates using Coordinated Universal
/// Time (UTC)", `PatchRule$ApproveAfterDays`), or `None` for a day that names no instant in
/// that zone.
///
/// A release published while that zone observes daylight saving is an hour earlier in UTC
/// than one published outside it, which is why the instant is worked out from the day in the
/// zone rather than carried as a fixed hour of UTC.
pub fn published_release_instant(year: i32, month: u32, day: u32) -> Option<SystemTime> {
    let local = ::chrono::NaiveDate::from_ymd_opt(year, month, day)?
        .and_hms_opt(RELEASE_HOUR_LOCAL, 0, 0)?;
    // A civil time the zone's offset change leaves AMBIGUOUS resolves to the earlier of its
    // two instants, and one the zone skips names none — the reading `chrono` gives a local
    // time, so no offset is invented for either case.
    let published = ::chrono::TimeZone::from_local_datetime(&RELEASE_ZONE, &local).earliest()?;
    Some(SystemTime::from(
        published.with_timezone(&::chrono::Utc),
    ))
}

/// How long a day is, which is the unit `ApproveAfterDays` counts in: "the number of days
/// after the release date of each patch matched by the rule that the patch is marked as
/// approved in the patch baseline".
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The first patch id the catalogue mints, which is what makes every minted Knowledge Base
/// id a seven-digit one, as the published sample values are
/// (`DescribeAvailablePatches$Filters`: "`PATCH_ID` Sample values: `KB123456` |
/// `KB4516046`").
const KB_NUMBER_BASE: u64 = 5_000_000;

/// The vendor of the patches published for the one operating system whose patches carry
/// Knowledge Base ids and Microsoft Security Response Center severities
/// (`Patch$KbNumber`, `Patch$MsrcSeverity`: "Applies to Windows patches only").
const WINDOWS_VENDOR: &str = "Microsoft";

/// The language of a patch that is not language-specific: "The language of the patch if
/// it's language-specific" (`Patch$Language`) — a cumulative operating-system update is
/// published once for every language.
const LANGUAGE_NEUTRAL: &str = "All";

/// What a patch of an operating system that publishes no classification at all is called in
/// its title and description: the kind of thing every entry of a published catalogue is,
/// where that catalogue names no kind for it.
const UNCLASSIFIED_UPDATE: &str = "Update";

/// Where the article of a patch its vendor identifies by a Knowledge Base id is published:
/// "the URL where more information can be obtained about the patch" (`Patch$ContentUrl`) is
/// that article, addressed by the digits of the id ([`PublishedPatch::kb_number`]).
const KB_ARTICLE_URL: &str = "https://support.microsoft.com/en-us/kb/";

/// How far one monthly release moves a patch on through the CLASSIFICATIONS its group
/// publishes.
///
/// Each published property advances on its OWN stride, so no two properties are locked to
/// each other and every pair of values the catalogue publishes for two properties is
/// carried by some patch in it — which is what makes a read filtered on such a pair report
/// the patches carrying it rather than nothing.
///
/// What the two strides below give is that the severity a patch carries does not follow
/// from its classification ACROSS the group: the strides differ, so for a published
/// classification the severity moves on with the product, and a group covers every pair
/// once it publishes at least as many products as severities and the catalogue holds enough
/// monthly releases ([`MONTHLY_RELEASES`]) to reach every classification. Shortening a
/// group's product list below that brings back the pairs no patch carries.
const CLASSIFICATION_STRIDE: u64 = 1;

/// How far the same release moves a patch on through the SEVERITIES its group publishes,
/// which is the other stride of that rule.
const SEVERITY_STRIDE: u64 = 3;

/// One patch the published catalogue holds.
///
/// Every member is derived from the published metadata of the product it applies to and
/// from the release it belongs to, so the catalogue is the same for every caller and a
/// later read reports the patch a earlier read reported.
#[derive(Debug, Clone)]
pub struct PublishedPatch {
    /// "The ID of the patch" (`Patch$Id`), which "isn't the same as the Microsoft
    /// Knowledge Base ID": the catalogue's own identifier for this patch, derived from
    /// the patch's identity so it is stable and unique.
    pub id: String,
    /// "The Microsoft Knowledge Base ID of the patch. Applies to Windows patches only"
    /// (`Patch$KbNumber`), so `None` for every other operating system.
    pub kb_number: Option<String>,
    /// "The title of the patch" (`Patch$Title`).
    pub title: String,
    /// "The description of the patch" (`Patch$Description`): what kind of update it is, the
    /// product it applies to, the release it belongs to and the package it moves on, all
    /// stated from this patch's own published metadata — and nothing for a patch the
    /// catalogue publishes under its vendor's own article
    /// ([`super::published_windows_updates`]), which the vendor publishes a title for and no
    /// description beside it.
    pub description: Option<String>,
    /// "The URL where more information can be obtained about the patch"
    /// (`Patch$ContentUrl`): the vendor's own article for this patch, where the vendor
    /// publishes its patches as articles ([`KB_ARTICLE_URL`]), and nothing where the
    /// catalogue publishes the advisory ids of a patch instead
    /// ([`PublishedPatch::advisory_ids`]).
    pub content_url: Option<String>,
    /// "The ID of the Microsoft Security Response Center (MSRC) bulletin the patch is
    /// related to. For example, `MS14-045`" (`Patch$MsrcNumber`): the bulletin a patch is
    /// published through, EMPTY for a Windows record related to none
    /// ([`windows_msrc_number`]), and `None` for a patch of an operating system whose
    /// vendor publishes no bulletins at all, since the member "applies to Windows patches
    /// only".
    pub msrc_number: Option<String>,
    /// "The date the patch was released" (`Patch$ReleaseDate`): the instant of the
    /// monthly release this patch belongs to.
    pub release_date: SystemTime,
    /// "The name of the vendor providing the patch" (`Patch$Vendor`), where the published
    /// metadata names one.
    pub vendor: Option<String>,
    /// "The product family the patch is applicable for" (`Patch$ProductFamily`), where
    /// the operating system publishes product families.
    pub product_family: Option<String>,
    /// "The specific product the patch is applicable for" (`Patch$Product`).
    pub product: String,
    /// "The classification of the patch" (`Patch$Classification`), where the operating
    /// system publishes classifications.
    pub classification: Option<String>,
    /// "The severity of the patch, such as `Critical`, `Important`, or `Moderate`.
    /// Applies to Windows patches only" (`Patch$MsrcSeverity`).
    pub msrc_severity: Option<String>,
    /// "The severity level of the patch" (`Patch$Severity`), where the operating system
    /// publishes severity levels.
    pub severity: Option<String>,
    /// The package priority this patch carries, where the operating system publishes
    /// priorities instead of classifications — the property a `PRIORITY` patch filter
    /// selects on ([`super::patch_properties::PROPERTY_PRIORITY`]), which is what the
    /// Debian-based distributions publish. Not a member of the modelled `Patch`, so it is
    /// held for selection rather than reported.
    pub priority: Option<String>,
    /// "The language of the patch if it's language-specific" (`Patch$Language`).
    pub language: Option<String>,
    /// The patch set this patch belongs to, which is what a `PATCH_SET` filter selects
    /// on ([`super::patch_properties::PATCH_SET_OS`] or `PATCH_SET_APPLICATION`).
    pub patch_set: &'static str,
    /// "The name of the patch. Applies to Linux-based managed nodes only" (`Patch$Name`):
    /// the package this patch updates, where the operating system's published metadata
    /// holds packages at all, and `None` for a patch that is no package (a Windows update,
    /// a macOS software update).
    pub name: Option<String>,
    /// "The version number of the patch" (`Patch$Version`), for a patch that is a package.
    pub version: Option<String>,
    /// "The particular release of a patch" (`Patch$Release`), for the same.
    pub release: Option<String>,
    /// "The architecture of the patch" (`Patch$Arch`), for the same.
    pub arch: Option<String>,
    /// "The source patch repository for the operating system and version"
    /// (`Patch$Repository`), for the same.
    pub repository: Option<String>,
    /// "The Advisory ID of the patch" (`Patch$AdvisoryIds`): the advisory this patch is
    /// published through, which the distribution publishes for its security fixes
    /// ([`SECURITY_CLASSIFICATION`]), so empty for every other patch.
    pub advisory_ids: Vec<String>,
    /// "The Common Vulnerabilities and Exposures (CVE) ID of the patch" (`Patch$CVEIds`):
    /// the vulnerabilities that advisory addresses.
    pub cve_ids: Vec<String>,
    /// "The Bugzilla ID of the patch" (`Patch$BugzillaIds`): the bugs it closes.
    pub bugzilla_ids: Vec<String>,
}

impl PublishedPatch {
    /// This patch as the modelled shape a read reports: "metadata for a patch, including
    /// information such as the KB ID, severity, classification" (`EffectivePatch$Patch`).
    pub fn to_patch(&self) -> Patch {
        Patch {
            id: Some(self.id.clone()),
            kb_number: self.kb_number.clone(),
            title: Some(self.title.clone()),
            description: self.description.clone(),
            content_url: self.content_url.clone(),
            msrc_number: self.msrc_number.clone(),
            release_date: Some(crate::state::wire_instant(self.release_date)),
            vendor: self.vendor.clone(),
            product_family: self.product_family.clone(),
            product: Some(self.product.clone()),
            classification: self.classification.clone(),
            msrc_severity: self.msrc_severity.clone(),
            severity: self.severity.clone(),
            language: self.language.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            release: self.release.clone(),
            arch: self.arch.clone(),
            repository: self.repository.clone(),
            advisory_ids: (!self.advisory_ids.is_empty()).then(|| self.advisory_ids.clone()),
            cve_ids: (!self.cve_ids.is_empty()).then(|| self.cve_ids.clone()),
            bugzilla_ids: (!self.bugzilla_ids.is_empty()).then(|| self.bugzilla_ids.clone()),
            ..Patch::default()
        }
    }

    /// The value this patch carries for the patch property a filter key names, or `None`
    /// when the patch carries no value for it — which is every property the operating
    /// system this patch is published for does not publish, and every key that selects on
    /// a property of another operating system's packages.
    fn property(&self, key: &str) -> Option<&str> {
        match key {
            FILTER_KEY_PATCH_SET => Some(self.patch_set),
            // A Windows patch is named by its Knowledge Base id; a patch published
            // without one is named by the catalogue's own id for it.
            FILTER_KEY_PATCH_ID => Some(self.kb_number.as_deref().unwrap_or(&self.id)),
            PROPERTY_PRODUCT => Some(&self.product),
            PROPERTY_PRODUCT_FAMILY => self.product_family.as_deref(),
            PROPERTY_CLASSIFICATION => self.classification.as_deref(),
            PROPERTY_MSRC_SEVERITY => self.msrc_severity.as_deref(),
            PROPERTY_SEVERITY => self.severity.as_deref(),
            PROPERTY_PRIORITY => self.priority.as_deref(),
            FILTER_KEY_NAME => self.name.as_deref(),
            // A package carries the epoch the catalogue publishes for its packages; a
            // patch that is no package carries none.
            FILTER_KEY_EPOCH => self.name.as_deref().map(|_| PUBLISHED_PACKAGE_EPOCH),
            FILTER_KEY_VERSION => self.version.as_deref(),
            FILTER_KEY_RELEASE => self.release.as_deref(),
            FILTER_KEY_ARCH => self.arch.as_deref(),
            FILTER_KEY_REPOSITORY => self.repository.as_deref(),
            _ => None,
        }
    }

    /// Every value this patch carries for the property `key` names: more than one for the
    /// properties the model gives a LIST (`Patch$AdvisoryIds`, `Patch$CVEIds`,
    /// `Patch$BugzillaIds`) and at most one for every other ([`Self::property`]).
    fn properties(&self, key: &str) -> Vec<&str> {
        let listed: &[String] = match key {
            FILTER_KEY_ADVISORY_ID => &self.advisory_ids,
            FILTER_KEY_CVE_ID => &self.cve_ids,
            FILTER_KEY_BUGZILLA_ID => &self.bugzilla_ids,
            _ => return self.property(key).into_iter().collect(),
        };
        listed.iter().map(String::as_str).collect()
    }

    /// Whether `value`, from a baseline's explicitly approved or explicitly rejected
    /// list, names THIS patch.
    ///
    /// "A list of explicitly approved patches for the baseline" holds the ids the patch's
    /// own VENDOR publishes it under, in the accepted formats "for lists of approved patches
    /// and rejected patches" (`CreatePatchBaseline$ApprovedPatches`): for a Windows patch,
    /// the Knowledge Base article it is published as and the security bulletin it is
    /// published through — and a bulletin names every record published under it, because one
    /// bulletin goes out for each of the products it covers. The catalogue's own id for the
    /// patch names it too, so a client that read an id from a catalogue read can name that
    /// patch back by it.
    fn is_named_by(&self, value: &str) -> bool {
        let value = value.trim();
        // A name that is empty names no patch, so the empty bulletin id a record related to
        // no bulletin carries ([`windows_msrc_number`]) is named by nothing.
        if value.is_empty() {
            return false;
        }
        self.id.eq_ignore_ascii_case(value)
            || self
                .kb_number
                .as_deref()
                .is_some_and(|kb| kb.eq_ignore_ascii_case(value))
            || self
                .msrc_number
                .as_deref()
                .is_some_and(|bulletin| bulletin.eq_ignore_ascii_case(value))
    }

    /// Whether this patch meets EVERY filter of `group`: "A patch filter consists of a
    /// key and a set of values… if the filter key is `PRODUCT` and the filter values are
    /// `["Office 2013", "Office 2016"]`, then the filter accepts all patches where
    /// product name is either "Office 2013" or "Office 2016"" (`PatchFilter`) — so a
    /// group selects a patch when each of its filters accepts it, and a filter accepts a
    /// patch when any of its values is the patch's value for that key, or is the wildcard
    /// that "matches all values".
    pub fn matches(&self, group: &PatchFilterGroup) -> bool {
        group
            .patch_filters
            .iter()
            .all(|filter| self.matches_filter(&filter.key, &filter.values))
    }

    /// Whether this patch meets ONE filter: the key it searches on and the values it
    /// accepts for it.
    ///
    /// "A patch filter consists of a key and a set of values" (`PatchFilter`), so a patch
    /// meets a filter when any of its values is the value this patch carries for that key,
    /// or is the wildcard that "matches all values" — and a key this patch carries no
    /// value for selects it not at all. The one place a filter is matched against a patch,
    /// whether it comes from a baseline's filter group or from the `Filters` of a
    /// catalogue read ([`super::available_patches`]).
    pub fn matches_filter(&self, key: &str, values: &[String]) -> bool {
        let held = self.properties(key);
        if held.is_empty() {
            return false;
        }
        values.iter().any(|value| {
            value == FILTER_VALUE_WILDCARD || held.iter().any(|carried| value == carried)
        })
    }
}

/// One patch the catalogue publishes together with the approval state one baseline gives
/// it — "metadata about a patch along with the approval state of the patch in a particular
/// patch baseline" (`EffectivePatch`).
#[derive(Debug, Clone)]
pub struct EffectivePatchRecord {
    /// The published patch this state is about.
    pub patch: PublishedPatch,
    /// "The approval status of a patch" (`PatchStatus$DeploymentStatus`): one of the
    /// `DEPLOYMENT_STATUS_*` values above.
    pub deployment_status: &'static str,
    /// "The compliance severity level for a patch" (`PatchStatus$ComplianceLevel`): the
    /// level the baseline assigns the patches it approves, and nothing for a patch it
    /// approves not at all.
    pub compliance_level: Option<String>,
    /// "The date the patch was approved (or will be approved if the status is
    /// `PENDING_APPROVAL`)" (`PatchStatus$ApprovalDate`), and nothing for a patch no
    /// approval date can be worked out for.
    pub approval_date: Option<SystemTime>,
}

impl EffectivePatchRecord {
    /// This record as the modelled shape a read reports.
    pub fn to_effective_patch(&self) -> EffectivePatch {
        EffectivePatch {
            patch: Some(self.patch.to_patch()),
            patch_status: Some(PatchStatus {
                deployment_status: Some(self.deployment_status.to_string()),
                compliance_level: self.compliance_level.clone(),
                approval_date: self.approval_date.map(crate::state::wire_instant),
            }),
        }
    }
}

/// The patches Patch Manager publishes for `operating_system`, newest release first.
///
/// The Windows catalogue holds the updates the vendor published under its own article ids
/// ([`super::published_windows_updates`]) — the entries a client names in a baseline and looks up
/// by Knowledge Base id — beside the stand-in patches of each published product per monthly
/// release: the products, product families, classifications and severities of those are the
/// ones that operating system's own published metadata holds
/// ([`PUBLISHED_PATCH_METADATA`]), and their release instants are the last
/// [`MONTHLY_RELEASES`] monthly releases on or before `at` — so a catalogue read invents no
/// product and no property value, and a patch released after the instant a read is made at
/// is not in it.
///
/// One release of one product publishes SEVERAL patches, one per update the catalogue
/// publishes for it ([`published_patches_per_release`]): a vendor's monthly release is an
/// update of each kind it publishes, one per package where it publishes packages, so a read
/// of one product's catalogue reports a vendor's year of updates rather than a single patch
/// per month.
pub fn published_patches(operating_system: &str, at: SystemTime) -> Vec<PublishedPatch> {
    let releases = monthly_releases(at, MONTHLY_RELEASES);
    let mut patches = Vec::new();
    // The ordinal of the product within this operating system's catalogue, which is what
    // makes the minted ids unique and gives each product its own position in the rotation
    // through the property values its group publishes.
    let mut ordinal: u64 = 0;
    for group in PUBLISHED_PATCH_METADATA
        .iter()
        .filter(|group| group.operating_system == operating_system)
    {
        let per_release = published_patches_per_release(group);
        for product in group.products {
            for release in &releases {
                for slot in 0..per_release {
                    patches.push(published_patch(group, product, release, ordinal, slot));
                }
            }
            ordinal += 1;
        }
    }
    // The updates published under the vendor's own article ids, for the one operating
    // system whose vendor identifies a patch that way ([`PublishedPatch::kb_number`]: "the
    // Microsoft Knowledge Base ID of the patch. Applies to Windows patches only").
    if operating_system == PATCH_SET_OPERATING_SYSTEM {
        patches.extend(published_windows_update_patches(at));
    }
    // A total order, taken from the patches themselves rather than from the request:
    // newest release first, then by product and by the patch's own id, so two reads report
    // the same sequence and a page resumes at the patch the last one stopped at.
    patches.sort_by(|left, right| {
        right
            .release_date
            .cmp(&left.release_date)
            .then_with(|| left.product.cmp(&right.product))
            .then_with(|| left.id.cmp(&right.id))
    });
    patches
}

/// The instants the monthly releases a catalogue read at `at` reports patches of were
/// published at, NEWEST FIRST ([`published_patches`]).
///
/// The releases are the catalogue's own rather than one operating system's: a read publishes
/// one patch per product per release, so every operating system's catalogue is published in
/// the same releases. What reads them is the package database of a managed node
/// ([`super::node_packages`]): which release the builds on a machine came out of is what
/// decides, patch by patch, whether that machine already holds one.
pub fn published_releases(at: SystemTime) -> Vec<SystemTime> {
    monthly_releases(at, MONTHLY_RELEASES)
        .iter()
        .map(|release| release.at)
        .collect()
}

/// The updates the vendor of the Windows catalogue published under its own article ids,
/// as the patches a read reports — the ones released on or before `at`, the way every other
/// patch of a catalogue read is.
fn published_windows_update_patches(at: SystemTime) -> Vec<PublishedPatch> {
    PUBLISHED_WINDOWS_UPDATES
        .iter()
        .filter_map(published_windows_update)
        .filter(|patch| patch.release_date <= at)
        .collect()
}

/// One published Windows update as a patch of the catalogue, or `None` for a record whose
/// product the published metadata of this operating system does not carry — which is what
/// decides the patch set and the product family the update belongs to, so a record it holds
/// no product for is no entry of this catalogue.
fn published_windows_update(update: &PublishedWindowsUpdate) -> Option<PublishedPatch> {
    let group = PUBLISHED_PATCH_METADATA.iter().find(|group| {
        group.operating_system == PATCH_SET_OPERATING_SYSTEM
            && group.products.contains(&update.product)
    })?;
    let (year, month, day) = update.released;
    // The instant the catalogue publishes the release of that day at
    // ([`published_release_instant`]), read in UTC the way every release date of this
    // catalogue is: "Patch Manager evaluates patch release dates using Coordinated Universal
    // Time (UTC)" (`PatchRule$ApproveAfterDays`).
    let released = published_release_instant(year, month, day)?;
    Some(PublishedPatch {
        // The catalogue's own id for the record where this crate holds the published one,
        // and the derived id for a record it does not ([`published_update_id`]).
        id: update
            .id
            .map_or_else(
                || published_update_id(update.product, update.kb_number),
                str::to_string,
            ),
        kb_number: Some(update.kb_number.to_string()),
        title: update.title.to_string(),
        // The prose the vendor publishes for the article, which every record of the
        // published catalogue carries.
        description: Some(update.description.to_string()),
        content_url: Some(kb_article_url(update.kb_number)),
        msrc_number: Some(windows_msrc_number(update.msrc_number)),
        release_date: released,
        vendor: Some(WINDOWS_VENDOR.to_string()),
        product_family: (!group.product_family.is_empty())
            .then(|| group.product_family.to_string()),
        product: update.product.to_string(),
        classification: Some(update.classification.to_string()),
        msrc_severity: Some(update.msrc_severity.to_string()),
        // "The severity level of the patch" (`Patch$Severity`) and the package properties
        // "Applies to Linux-based managed nodes only" names are published for the patches
        // of another operating system, not for a Windows update.
        severity: None,
        priority: None,
        language: Some(LANGUAGE_NEUTRAL.to_string()),
        patch_set: group.patch_set,
        name: None,
        version: None,
        release: None,
        arch: None,
        repository: None,
        advisory_ids: Vec::new(),
        cve_ids: Vec::new(),
        bugzilla_ids: Vec::new(),
    })
}

/// Where the article a Knowledge Base id names is published: "the URL where more
/// information can be obtained about the patch" (`Patch$ContentUrl`), addressed by the
/// digits of that id ([`KB_ARTICLE_URL`]).
fn kb_article_url(kb_number: &str) -> String {
    format!(
        "{KB_ARTICLE_URL}{}",
        kb_number.strip_prefix("KB").unwrap_or(kb_number)
    )
}

/// What a Windows record of the catalogue reports for "the ID of the Microsoft Security
/// Response Center (MSRC) bulletin the patch is related to. For example, `MS14-045`"
/// (`Patch$MsrcNumber`): the bulletin the update was published through, and the EMPTY value
/// for a record related to no bulletin — the member is reported either way, because what the
/// catalogue publishes for a Windows record is a bulletin id that may be empty rather than
/// no bulletin member at all (RECORDED BEHAVIOUR: corpus `simparity-wire-aws-v1`, fixtures
/// `ssm-catalog-describe-available-patches` and
/// `ssm-describe-effective-patches-for-new-baseline`, whose records carry `MsrcNumber ""`
/// wherever no bulletin rates the update).
fn windows_msrc_number(bulletin: Option<&str>) -> String {
    bulletin.unwrap_or_default().to_string()
}

/// Which of the patches published for `baseline`'s operating system that baseline makes
/// effective, and the approval state it gives each of them.
///
/// A READ of the baseline: what the write of the baseline persisted — its explicitly
/// approved and rejected patches, its global filters, its approval rules and the
/// compliance level it assigns — is what decides each patch's state, together with the
/// patch's own release date, so nothing is stored beside the catalogue and a later read
/// reports what the last write of the baseline implies.
///
/// A patch the baseline says nothing about is not effective in it at all and is left out:
/// "a set of global filters used to include patches in the baseline"
/// (`CreatePatchBaseline$GlobalFilters`) and "a set of rules used to include patches in the
/// baseline" (`CreatePatchBaseline$ApprovalRules`) are what put a patch in a baseline,
/// beside the two lists that name patches one by one.
pub fn effective_patches(
    baseline: &PatchBaselineRecord,
    at: SystemTime,
) -> Vec<EffectivePatchRecord> {
    published_patches(&baseline.operating_system, at)
        .into_iter()
        .filter_map(|patch| effective_patch(baseline, patch, at))
        .collect()
}

/// The approval state `baseline` gives one published patch, or `None` when that baseline
/// does not make the patch effective at all.
fn effective_patch(
    baseline: &PatchBaselineRecord,
    patch: PublishedPatch,
    at: SystemTime,
) -> Option<EffectivePatchRecord> {
    // A patch the baseline names one by one carries the state the baseline NAMED,
    // whatever its filters and rules select: an explicit rejection is the strongest
    // statement a baseline makes about a patch — the patch is to be left alone even where
    // a rule would approve it — so it is read before the explicit approval and before the
    // rules. A rejected patch is never approved, so it carries neither an approval date
    // nor the compliance level the baseline assigns the patches it approves; what
    // `RejectedPatchesAction` says is to be done with it where another package depends on
    // it is about installing the patch, not about its approval state.
    if baseline
        .rejected_patches
        .iter()
        .any(|named| patch.is_named_by(named))
    {
        return Some(EffectivePatchRecord {
            patch,
            deployment_status: DEPLOYMENT_STATUS_EXPLICIT_REJECTED,
            compliance_level: None,
            approval_date: None,
        });
    }
    if baseline
        .approved_patches
        .iter()
        .any(|named| patch.is_named_by(named))
    {
        return Some(EffectivePatchRecord {
            patch,
            deployment_status: DEPLOYMENT_STATUS_EXPLICIT_APPROVED,
            // "Defines the compliance level for approved patches"
            // (`CreatePatchBaseline$ApprovedPatchesComplianceLevel`) — the level the
            // baseline assigns the patches it approves by naming them.
            compliance_level: Some(baseline.approved_patches_compliance_level.clone()),
            // "The date the patch was approved (or will be approved if the status is
            // `PENDING_APPROVAL`)" (`PatchStatus$ApprovalDate`) is the date a RULE of the
            // baseline approves the patch on: a patch the baseline approves by naming it
            // was approved by no rule, so no approval date is reported for it (RECORDED
            // BEHAVIOUR: corpus `simparity-wire-aws-v1`, fixtures
            // `ssm-create-patch-baseline-and-inspect-patches` and
            // `ssm-patch-baseline-create-describe-effective-delete`, whose explicitly
            // approved entries carry a compliance level and no approval date).
            approval_date: None,
        });
    }

    // The global filters narrow which patches the baseline's rules are applied to at all,
    // so a patch outside them is in the baseline only if one of the two lists named it.
    if let Some(global) = baseline.global_filters.as_ref() {
        if !global.patch_filters.is_empty() && !patch.matches(global) {
            return None;
        }
    }

    // "The patch filter group that defines the criteria for the rule" (`PatchRule`): the
    // FIRST rule whose criteria the patch meets is the rule that approves it, so a
    // baseline whose rules overlap approves a patch once, under the rule it stated first.
    let rule = baseline
        .approval_rules
        .as_ref()?
        .patch_rules
        .iter()
        .find(|rule| patch.matches(&rule.patch_filter_group))?;
    let compliance_level = Some(
        rule.compliance_level
            .clone()
            .unwrap_or_else(|| DEFAULT_APPROVED_PATCHES_COMPLIANCE_LEVEL.to_string()),
    );

    // "The number of days after the release date of each patch matched by the rule that
    // the patch is marked as approved in the patch baseline. For example, a value of 7
    // means that patches are approved seven days after they are released"
    // (`PatchRule$ApproveAfterDays`) — so the date the patch is approved on is its own
    // release date moved on by that many days, and the patch is approved once that date
    // has passed and due to be approved on it until then.
    if let Some(days) = rule.approve_after_days {
        // The window is bounded by the modelled range of the member (0..360), and the
        // arithmetic is still checked: a release instant moved on by a window is an
        // instant the clock type may not hold, and a date nothing can work out is
        // reported as no date rather than ending the request.
        let approval_date = u32::try_from(days)
            .ok()
            .and_then(|days| DAY.checked_mul(days))
            .and_then(|window| patch.release_date.checked_add(window));
        let deployment_status = match approval_date {
            Some(approval_date) if approval_date <= at => DEPLOYMENT_STATUS_APPROVED,
            _ => DEPLOYMENT_STATUS_PENDING_APPROVAL,
        };
        return Some(EffectivePatchRecord {
            patch,
            deployment_status,
            compliance_level,
            approval_date,
        });
    }

    // "The cutoff date for auto approval of released patches. Any patches released on or
    // before this date are installed automatically" (`PatchRule$ApproveUntilDate`): a
    // patch of the rule's criteria released by the cutoff was approved on its release,
    // and one released after it is selected by the rule but approved by nothing, so no
    // date can be worked out for it.
    let approved_by_cutoff = rule
        .approve_until_date
        .as_deref()
        .and_then(approval_cutoff)
        .is_some_and(|cutoff| patch.release_date <= cutoff);
    if approved_by_cutoff {
        let approval_date = patch.release_date;
        return Some(EffectivePatchRecord {
            patch,
            deployment_status: DEPLOYMENT_STATUS_APPROVED,
            compliance_level,
            approval_date: Some(approval_date),
        });
    }
    Some(EffectivePatchRecord {
        patch,
        deployment_status: DEPLOYMENT_STATUS_PENDING_APPROVAL,
        compliance_level,
        approval_date: None,
    })
}

/// The last instant a patch may have been released at to be approved by a rule whose
/// cutoff is `date`: "Enter dates in the format `YYYY-MM-DD`… If you enter the date
/// `2025-11-16`, patches released between `2025-11-16T00:00:00Z` and
/// `2025-11-16T23:59:59Z` will be included in the approval"
/// (`PatchRule$ApproveUntilDate`), so the cutoff is the END of the day it names, read in
/// UTC the way every patch release date is.
fn approval_cutoff(date: &str) -> Option<SystemTime> {
    let day = ::chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    let end = day.and_hms_opt(23, 59, 59)?.and_utc();
    Some(SystemTime::from(end))
}

/// One monthly release of a published catalogue.
#[derive(Debug, Clone, Copy)]
struct MonthlyRelease {
    /// The instant the release was published at.
    at: SystemTime,
    /// The month the release belongs to, counted in whole months from the start of the
    /// calendar: what makes a minted patch id unique across releases and what rotates the
    /// property values a release's patches carry.
    month_ordinal: u64,
    /// The calendar year of the release, which its patches' titles carry.
    year: i32,
    /// The calendar month of the release, which its patches' titles carry.
    month: u32,
}

/// The last `count` monthly releases published on or before `at`, newest first.
fn monthly_releases(at: SystemTime, count: usize) -> Vec<MonthlyRelease> {
    let Some(now) = calendar_instant(at) else {
        return Vec::new();
    };
    let months_from_zero = i64::from(::chrono::Datelike::year(&now)) * 12
        + i64::from(::chrono::Datelike::month0(&now));
    let mut releases = Vec::new();
    // The release of the current month may not have been published yet, so one month more
    // than the catalogue holds is walked back over and only the published ones are kept.
    for back in 0..=count {
        let Some(release) = monthly_release(months_from_zero - back as i64) else {
            continue;
        };
        if release.at <= at {
            releases.push(release);
        }
        if releases.len() == count {
            break;
        }
    }
    releases
}

/// The release of the month `months_from_zero` whole months after the start of the
/// calendar, or `None` for a month no calendar date exists for.
fn monthly_release(months_from_zero: i64) -> Option<MonthlyRelease> {
    let year = i32::try_from(months_from_zero.div_euclid(12)).ok()?;
    let month = u32::try_from(months_from_zero.rem_euclid(12)).ok()? + 1;
    let first = ::chrono::NaiveDate::from_ymd_opt(year, month, 1)?;
    // The weekday the first of the month falls on decides how far into the month the
    // first release weekday is, and the release is the one a whole week after it.
    let weekday = ::chrono::Datelike::weekday(&first);
    let to_first = (RELEASE_WEEKDAY.num_days_from_monday() + 7 - weekday.num_days_from_monday()) % 7;
    let day = 1 + to_first + 7 * (RELEASE_WEEK - 1);
    let at = published_release_instant(year, month, day)?;
    Some(MonthlyRelease {
        at,
        month_ordinal: u64::try_from(months_from_zero).ok()?,
        year,
        month,
    })
}

/// How many patches the catalogue publishes for ONE product in one monthly release.
///
/// A vendor's monthly release is not one patch: it is an update of each KIND that vendor
/// publishes — a classification for the operating systems that publish classifications, a
/// package priority for the Debian-based ones that publish priorities instead — and, where
/// the distribution publishes its patches as PACKAGES, one such update per package
/// ([`PublishedPatchGroup`]). So the updates of one release of one product are the cross
/// product of the value lists that group publishes for those properties, each update being
/// one `slot` of the release ([`published_patch`]), and a property the group publishes
/// nothing for contributes the one update it would otherwise multiply.
///
/// The catalogue's length per product follows from that metadata and the release window
/// ([`MONTHLY_RELEASES`]): a product of a group publishing ten classifications holds ten
/// updates per release, one publishing five classifications of seven packages holds
/// thirty-five.
fn published_patches_per_release(group: &PublishedPatchGroup) -> u64 {
    let published = |values: &[&str]| values.len().max(1) as u64;
    published(group.classifications) * published(group.priorities) * published(group.packages)
}

/// The value at `position` of a published property's values, cycling through them, or
/// `None` when the operating system publishes no value for that property at all.
fn rotated(values: &'static [&'static str], position: u64) -> Option<&'static str> {
    if values.is_empty() {
        return None;
    }
    let index = usize::try_from(position % values.len() as u64).ok()?;
    values.get(index).copied()
}

/// One published patch: one of the updates of one product in one monthly release.
///
/// Every property it carries is the value `group`'s published metadata holds for it at this
/// patch's position in that group's rotation, so the catalogue invents no property value
/// and a later read reports the patch an earlier read reported. `slot` is which of that
/// release's updates of the product this patch is ([`published_patches_per_release`]), and
/// it moves the patch on through the rotation the way a further release would — so the
/// updates of one release differ from each other the way two releases' do.
fn published_patch(
    group: &PublishedPatchGroup,
    product: &'static str,
    release: &MonthlyRelease,
    ordinal: u64,
    slot: u64,
) -> PublishedPatch {
    let operating_system = group.operating_system;
    // This patch's position in the rotation through the values its group publishes: the
    // product's own ordinal moved on by the release and by which update of it this is, so
    // each product has its own sequence, each release moves every product on, and the updates
    // within a release walk the published kinds and packages. A property with its own stride
    // ([`SEVERITY_STRIDE`]) is rotated from its own position, so it does not follow from the
    // classification.
    let position = ordinal + CLASSIFICATION_STRIDE * release.month_ordinal + slot;
    let severity_position = ordinal + SEVERITY_STRIDE * release.month_ordinal;
    let classification = rotated(group.classifications, position);
    let windows = operating_system == PATCH_SET_OPERATING_SYSTEM;
    // "The Microsoft Knowledge Base ID of the patch. Applies to Windows patches only":
    // one id per update of a product in a release. The digits are the release, the product
    // and the update within it, each at its own place value, so two patches of this
    // catalogue carry one id only where a place value wraps: the release window holds
    // [`MONTHLY_RELEASES`] CONSECUTIVE months (so the first place is injective over it), a
    // group publishes fewer than a hundred products, and the operating system whose patches
    // carry these ids publishes fewer than a hundred updates per release
    // ([`published_patches_per_release`] over the Windows groups, which publish no packages).
    let kb_number = windows.then(|| {
        format!(
            "KB{}",
            KB_NUMBER_BASE
                + (release.month_ordinal % 100) * 10_000
                + (ordinal % 100) * 100
                + slot % 100
        )
    });
    let id = patch_id(operating_system, product, release.month_ordinal, slot);
    let mut title = format!(
        "{}-{:02} {} for {}",
        release.year,
        release.month,
        classification.unwrap_or(UNCLASSIFIED_UPDATE),
        product
    );
    if let Some(kb) = kb_number.as_deref() {
        let _ = write!(title, " ({kb})");
    }
    // The package this patch updates, where the operating system publishes its patches as
    // packages: its name, version, release, architecture and repository are the package
    // properties "Applies to Linux-based managed nodes only" names.
    let package = rotated(group.packages, position);
    let package_version = package.map(|_| package_version(position));
    let vendor = windows.then(|| WINDOWS_VENDOR.to_string());
    // A patch published through a security advisory carries that advisory and what it
    // addresses; another update kind is not published through one.
    let advisory = (classification == Some(SECURITY_CLASSIFICATION)
        && !group.advisory_prefix.is_empty())
        .then(|| advisory_id(group.advisory_prefix, release, position));
    // "The URL where more information can be obtained about the patch": the article the
    // vendor publishes this patch as, which is the one the Knowledge Base id names.
    let content_url = kb_number.as_deref().map(kb_article_url);
    PublishedPatch {
        id,
        kb_number,
        title,
        description: Some(published_description(
            classification,
            product,
            vendor.as_deref(),
            release,
            package.zip(package_version.as_deref()),
        )),
        content_url,
        // No stand-in record of this catalogue is published through a numbered bulletin, so
        // a Windows record of one reports the empty bulletin id a record related to none
        // carries ([`windows_msrc_number`]).
        msrc_number: windows.then(|| windows_msrc_number(None)),
        release_date: release.at,
        vendor,
        product_family: (!group.product_family.is_empty())
            .then(|| group.product_family.to_string()),
        product: product.to_string(),
        classification: classification.map(str::to_string),
        msrc_severity: rotated(group.msrc_severities, severity_position).map(str::to_string),
        severity: rotated(group.severities, severity_position).map(str::to_string),
        priority: rotated(group.priorities, position).map(str::to_string),
        language: windows.then(|| LANGUAGE_NEUTRAL.to_string()),
        patch_set: group.patch_set,
        name: package.map(str::to_string),
        version: package_version,
        release: package
            .filter(|_| !group.release_tag.is_empty())
            .map(|_| package_release(group.release_tag, release)),
        arch: rotated(group.architectures, position).map(str::to_string),
        repository: rotated(group.repositories, position).map(str::to_string),
        cve_ids: advisory
            .iter()
            .map(|_| vulnerability_id(release, position))
            .collect(),
        bugzilla_ids: advisory.iter().map(|_| bug_id(position)).collect(),
        advisory_ids: advisory.into_iter().collect(),
    }
}

/// The description of one published patch: "the description of the patch"
/// (`Patch$Description`) — what kind of update it is, who publishes it, the product it
/// applies to, the release it belongs to and, where the patch is a package update, the
/// package version it moves that package to.
///
/// Stated from the patch's own published metadata, so the catalogue describes no patch by
/// anything it does not itself publish.
fn published_description(
    classification: Option<&str>,
    product: &str,
    vendor: Option<&str>,
    release: &MonthlyRelease,
    package: Option<(&str, &str)>,
) -> String {
    let kind = classification.unwrap_or(UNCLASSIFIED_UPDATE);
    let mut description = match vendor {
        Some(vendor) => format!("{kind} published by {vendor} for {product}"),
        None => format!("{kind} published for {product}"),
    };
    let _ = write!(
        description,
        " in the {}-{:02} release.",
        release.year, release.month
    );
    if let Some((package, version)) = package {
        let _ = write!(
            description,
            " Updates the {package} package to version {version}."
        );
    }
    description
}

/// The version of a published package: "the version number of the patch. For example, in
/// `example-pkg-1.710.10-2.7.abcd.x86_64`, the version number is indicated by `-1`"
/// (`Patch$Version`) — three dot-separated numbers, as the filter's own sample values are
/// (`VERSION` Sample values: `78.6.1` | `4.10.16`), derived from the patch's position in
/// the catalogue so it is stable across reads.
fn package_version(position: u64) -> String {
    format!("{}.{}.{}", position % 7 + 1, position % 13, position % 97)
}

/// The release of a published package: "in `pkg-example-EE-20180914-2.2.amzn1.noarch`, the
/// release is `2.amzn1`" (`Patch$Release`) — a release number and the distribution's own
/// tag ([`PublishedPatchGroup::release_tag`]), as the filter's sample values are (`RELEASE`
/// Sample values: `9.56.amzn1` | `1.amzn2`).
fn package_release(release_tag: &str, release: &MonthlyRelease) -> String {
    format!("{}.{release_tag}", release.month)
}

/// The advisory a security patch is published through: the distribution's own advisory
/// prefix, the year of the release and a sequence number, as the filter's sample values are
/// (`ADVISORY_ID` Sample values: `ALAS-2018-1058` | `ALAS2-2021-1594`).
///
/// Minted from the patch's own position in the catalogue, the way the Knowledge Base id of
/// a Windows patch is, so it is stable across reads and unique within a year's advisories.
fn advisory_id(prefix: &str, release: &MonthlyRelease, position: u64) -> String {
    format!("{prefix}-{}-{:04}", release.year, 1_000 + position % 9_000)
}

/// A vulnerability that advisory addresses, in the form the filter's sample values carry
/// (`CVE_ID` Sample values: `CVE-2018-3615` | `CVE-2020-1472`), minted from the same
/// position.
fn vulnerability_id(release: &MonthlyRelease, position: u64) -> String {
    format!("CVE-{}-{:04}", release.year, 1_000 + position * 7 % 9_000)
}

/// A bug it closes, in the form the filter's sample value carries (`BUGZILLA_ID` Sample
/// values: `1463241`), minted from the same position.
fn bug_id(position: u64) -> String {
    format!("{}", 1_400_000 + position * 13 % 100_000)
}

/// The catalogue's own id for one update of `product` in one release: "The ID of the
/// patch… This ID isn't the same as the Microsoft Knowledge Base ID" (`Patch$Id`), so it
/// is derived from the patch's identity rather than from the id the vendor publishes —
/// which makes it stable across reads and unique within the catalogue, and keeps it inside
/// the modelled `PatchId` length (1..100).
fn patch_id(operating_system: &str, product: &str, month_ordinal: u64, slot: u64) -> String {
    let mut digest = Sha256::new();
    digest.update(operating_system.as_bytes());
    digest.update([0]);
    digest.update(product.as_bytes());
    digest.update([0]);
    digest.update(month_ordinal.to_be_bytes());
    digest.update([0]);
    digest.update(slot.to_be_bytes());
    rendered_patch_id(digest)
}

/// The catalogue's own id for an update published under its vendor's article id, derived
/// from that identity — the product it applies to and the article it is published as — by
/// the same rule, because "this ID isn't the same as the Microsoft Knowledge Base ID"
/// (`Patch$Id`) and one article published for several products is one record per product.
fn published_update_id(product: &str, kb_number: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(PATCH_SET_OPERATING_SYSTEM.as_bytes());
    digest.update([0]);
    digest.update(product.as_bytes());
    digest.update([0]);
    digest.update(kb_number.as_bytes());
    rendered_patch_id(digest)
}

/// A patch id as the catalogue renders one: the digest of the patch's identity, in the
/// grouping the ids of a published catalogue carry.
fn rendered_patch_id(digest: Sha256) -> String {
    let rendered = ::hex::encode(digest.finalize());
    format!(
        "{}-{}-{}-{}-{}",
        &rendered[0..8],
        &rendered[8..12],
        &rendered[12..16],
        &rendered[16..20],
        &rendered[20..32]
    )
}
