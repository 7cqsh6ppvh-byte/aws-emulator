// SPDX-License-Identifier: CC0-1.0

//! What an import job DOES: reads the asset bundle it was given and writes the assets it
//! carries into this store.
//!
//! The file is the archive an export job hands out ([`super::asset_bundle_document`]): one
//! JSON definition per asset, under the segment that asset's ARN names its kind by, beside a
//! manifest. So a bundle is read back the way it was written — each definition through the
//! MODELLED shape's own schema, so a member an import reads is named and typed exactly as
//! this service's model declares it — and the record written for it is the record a create of
//! that asset would have written, which is what makes a later read of the asset report what
//! the bundle stated.
//!
//! Four rules decide what an import makes of a bundle:
//!
//! * **It imports into the account and Region the call addresses.** A bundle's definitions
//!   carry the ARNs of the account it was exported from, so every ARN of that account and
//!   Region — the data source a table reads, the data set a dashboard declares, the theme it
//!   names, the folders it sits in, the principals its grants name — is rewritten to the
//!   importing account's before the definition is read ([`retarget_arns`]). That is what
//!   makes a bundle portable: the same file imports into any account, and what a grant names
//!   there is the identity of that same name in the account the assets now live in.
//! * **The overrides are applied to the configuration before the resource is imported**, as
//!   the members documenting them say: `ResourceIdOverrideConfiguration` prefixes every
//!   asset's own id — and, with it, the ids inside the ARNs by which the bundle's assets
//!   reach each other, or a prefixed bundle would reference assets nobody imported — while
//!   the per-kind lists replace a name, a data source's connection parameters, a schedule's
//!   start, a folder's parent, and the grants and tags an asset is imported with.
//! * **An asset the account already holds is UPDATED rather than refused.** The model
//!   documents the bundle's assets as "used to create or update a new or existing asset", so
//!   an id the account holds keeps its creation time, and a versioned asset — a theme, a
//!   dashboard — takes the imported definition as a NEW version beside the ones it has.
//! * **What the job could not import is an error of the JOB.** A file that is not a bundle,
//!   a definition that cannot be read, an id outside the grammar an asset id takes, a
//!   dependency the account does not hold, an allowance that is used up: each is one
//!   `AssetBundleImportJobError`, and the job settles in a failed status. Whether the assets
//!   it did import stay is what `FailureAction` decides — so every write is recorded as its
//!   own undo ([`AssetBundleImportUndo`]), and a `ROLLBACK` job replays them backwards.
//!
//! ## What it costs
//!
//! The reading of the archive takes no store guard: it is done before the one the writing
//! holds, so a bundle is parsed outside the critical section — and it is CPU and memory work
//! a CALLER sizes, so the handler runs it on the blocking pool rather than on the worker
//! serving the request, where a timeout, a cancellation and a shutdown signal can land while
//! it runs. What it may read is bounded before it starts, in aggregate rather than per entry
//! alone: at most [`MAX_ASSET_BUNDLE_RESOURCES`] entries are read, counted whether or not a
//! definition came out of one, each at most [`MAX_ASSET_BUNDLE_DOCUMENT_BYTES`], and at most
//! [`MAX_ASSET_BUNDLE_DOCUMENT_BYTES_TOTAL`] over the whole file — so neither the entry
//! count, a single inflated entry nor the inflating of a crafted archive as a whole is
//! unbounded.

use std::io::Read as _;

use ::aws_smithy_schema::codec::Codec as _;
use ::aws_smithy_schema_server::json::JsonCodec;
use ::aws_smithy_schema_server::DeserializableStruct;
use ::serde_json::Value;

use super::*;
use crate::ops::types::{
    AssetBundleImportJobError, AssetBundleImportJobOverrideParameters,
    AssetBundleImportJobOverridePermissions, AssetBundleImportJobOverrideTags,
    AssetBundleResourcePermissions, Dashboard, DashboardVersionDefinition,
};

/// How many bytes of ONE definition an import reads. The archive states a size of its own in
/// each entry's header, which an archive a caller wrote may understate, so the read is
/// bounded here instead: an entry past this is an error of the job rather than bytes this
/// process buffers.
pub const MAX_ASSET_BUNDLE_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

/// How many bytes of definitions an import reads out of ONE file, across every entry in it.
///
/// The per-entry bound alone would admit the product of it and the entry count, which is
/// what a crafted archive of highly compressible entries asks for, so the inflating of a
/// whole file is bounded as well: the entries past the budget are an error of the job rather
/// than bytes this process buffers.
pub const MAX_ASSET_BUNDLE_DOCUMENT_BYTES_TOTAL: usize = 64 * 1024 * 1024;

/// The path the manifest of an asset bundle archive sits at, which carries no asset.
const ASSET_BUNDLE_MANIFEST_PATH: &str = "manifest.json";

/// The suffix every definition in an asset bundle archive is written under.
const ASSET_BUNDLE_DOCUMENT_SUFFIX: &str = ".json";

/// The member an exported asset's own address travels in, from which the account and Region
/// its definition's ARNs belong to are read.
const ARN_MEMBER: &str = "Arn";

/// The member the grants on an exported asset travel in.
const PERMISSIONS_MEMBER: &str = "Permissions";

/// The member the tags on an exported asset travel in.
const TAGS_MEMBER: &str = "Tags";

/// The member the folders an exported asset is a member of travel in.
const FOLDER_ARNS_MEMBER: &str = "FolderArns";

/// The member a dashboard's exported definition travels in.
const DASHBOARD_DEFINITION_MEMBER: &str = "Definition";

/// The id list entry that selects every asset of a kind: the override members document it —
/// "You can use `*` to override all datasets in this asset bundle".
const EVERY_ASSET: &str = "*";

/// A kind of asset an import writes: the kinds this store holds, which are the kinds an
/// export of this service bundles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportedKind {
    DataSource,
    DataSet,
    Theme,
    Folder,
    Dashboard,
    RefreshSchedule,
}

impl ImportedKind {
    /// The kind named as the bundle names it, which is how this service's own shapes spell
    /// it ([`AssetBundleAsset::kind`]).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DataSource => "DataSource",
            Self::DataSet => "DataSet",
            Self::Theme => "Theme",
            Self::Folder => "Folder",
            Self::Dashboard => "Dashboard",
            Self::RefreshSchedule => "RefreshSchedule",
        }
    }

    /// The member an asset of this kind carries its own id in.
    pub fn id_member(self) -> &'static str {
        match self {
            Self::DataSource => "DataSourceId",
            Self::DataSet => DATA_SET_ID_MEMBER,
            Self::Theme => "ThemeId",
            Self::Folder => "FolderId",
            Self::Dashboard => "DashboardId",
            Self::RefreshSchedule => "ScheduleId",
        }
    }

    /// The directory an asset bundle archive holds this kind's definitions under: the
    /// segment the asset's own ARN names its kind by, so an archive is laid out the way the
    /// addresses of the assets in it are ([`AssetBundleAsset::bundle_segment`]).
    pub fn segment(self) -> &'static str {
        match self {
            Self::DataSource => "datasource",
            Self::DataSet => "dataset",
            Self::Theme => "theme",
            Self::Folder => "folder",
            Self::Dashboard => "dashboard",
            Self::RefreshSchedule => "refresh-schedule",
        }
    }

    /// Every kind an import writes, in the order one job imports them in.
    pub fn each() -> [Self; 6] {
        [
            Self::DataSource,
            Self::DataSet,
            Self::Theme,
            Self::Folder,
            Self::Dashboard,
            Self::RefreshSchedule,
        ]
    }

    /// Where an asset of this kind stands in the order one job imports in: a resource is
    /// written after the resources its definition reads, so a bundle carrying a dashboard,
    /// its data set and that data set's data source imports all three whatever order the
    /// archive holds them in.
    fn rank(self) -> u8 {
        match self {
            Self::DataSource => 0,
            Self::DataSet => 1,
            Self::Theme => 2,
            Self::Folder => 3,
            Self::Dashboard => 4,
            Self::RefreshSchedule => 5,
        }
    }
}

/// One asset as an import read it out of the bundle, with the ARNs in its definition already
/// addressing the importing account.
///
/// The asset's own id member is left as the bundle stated it: it is what an override entry
/// names the asset by, so the prefix a `ResourceIdOverrideConfiguration` asks for is applied
/// where the record is written rather than here.
#[derive(Debug, Clone)]
pub struct AssetBundleImportEntry {
    /// The path the archive held this definition at — what an error about it names it by
    /// when the definition states no id to name.
    pub path: String,
    /// The asset's own address as the bundle stated it, before the retargeting.
    pub source_arn: Option<String>,
    pub asset: ImportedAssetDefinition,
    /// The grants the bundle carried for this asset, which an `OverridePermissions` entry
    /// replaces.
    pub permissions: Vec<ResourcePermission>,
    /// The tags the bundle carried for this asset, which an `OverrideTags` entry replaces.
    pub tags: Vec<Tag>,
    /// The folders the bundle stated this asset is a member of.
    pub folder_arns: Vec<String>,
    /// The outcome of the connection test an imported data source settles on, filled in by
    /// the handler BEFORE it takes this store's guard: that test resolves the Athena
    /// workgroup the parameters name against Athena's own store, and no caller may hold two
    /// service stores at once (see [`super::connection_test`]).
    pub connection_error: Option<DataSourceErrorInfo>,
}

/// The definition of one asset a bundle carries, read through the modelled shape for it.
#[derive(Debug, Clone)]
pub enum ImportedAssetDefinition {
    DataSource(Box<DataSource>),
    DataSet(Box<DataSet>),
    Theme(Box<Theme>),
    Folder(Box<Folder>),
    /// A dashboard and the version definition the bundle carried beside it — what the
    /// dashboard IS, so an import that dropped it would describe the dashboard rather than
    /// import it.
    Dashboard(Box<Dashboard>, Option<Box<DashboardVersionDefinition>>),
    /// A refresh schedule and the id of the data set it refreshes, which the bundle states
    /// beside it because nothing in the modelled shape names that data set.
    RefreshSchedule(Box<RefreshSchedule>, String),
}

impl ImportedAssetDefinition {
    /// The kind of asset this is.
    pub fn kind(&self) -> ImportedKind {
        match self {
            Self::DataSource(_) => ImportedKind::DataSource,
            Self::DataSet(_) => ImportedKind::DataSet,
            Self::Theme(_) => ImportedKind::Theme,
            Self::Folder(_) => ImportedKind::Folder,
            Self::Dashboard(_, _) => ImportedKind::Dashboard,
            Self::RefreshSchedule(_, _) => ImportedKind::RefreshSchedule,
        }
    }

    /// The id the definition states for the asset, as the bundle carried it — which is also
    /// what an override entry names the asset by, before any prefix this job adds.
    pub fn stated_id(&self) -> Option<&str> {
        match self {
            Self::DataSource(definition) => definition.data_source_id.as_deref(),
            Self::DataSet(definition) => definition.data_set_id.as_deref(),
            Self::Theme(definition) => definition.theme_id.as_deref(),
            Self::Folder(definition) => definition.folder_id.as_deref(),
            Self::Dashboard(definition, _) => definition.dashboard_id.as_deref(),
            Self::RefreshSchedule(definition, _) => Some(definition.schedule_id.as_str()),
        }
    }

    /// The display name the definition states, for the kinds that carry one. A refresh
    /// schedule has none.
    fn stated_name(&self) -> Option<&str> {
        match self {
            Self::DataSource(definition) => definition.name.as_deref(),
            Self::DataSet(definition) => definition.name.as_deref(),
            Self::Theme(definition) => definition.name.as_deref(),
            Self::Folder(definition) => definition.name.as_deref(),
            Self::Dashboard(definition, _) => definition.name.as_deref(),
            Self::RefreshSchedule(_, _) => None,
        }
    }

    /// How deep in a folder hierarchy this asset sits — the ancestors a folder's own
    /// definition states, and none for every other kind. A folder is imported after the
    /// folders above it, so a bundle carrying a nest of them imports the chain in order.
    fn depth(&self) -> usize {
        match self {
            Self::Folder(definition) => definition
                .folder_path
                .as_ref()
                .map(Vec::len)
                .unwrap_or_default(),
            _ => 0,
        }
    }
}

/// What the reading of one bundle produced: the assets it carries, and what could not be
/// read out of it.
#[derive(Debug, Clone, Default)]
pub struct ParsedAssetBundle {
    pub entries: Vec<AssetBundleImportEntry>,
    pub errors: Vec<AssetBundleImportJobError>,
}

/// Read the asset bundle `bundle` for an import into `(region, aws_account_id)`, with
/// `id_prefix` prepended to the ids the bundle's assets reach each other by.
///
/// Takes NO store guard: the archive is read, each definition is deserialized through its
/// own modelled schema, and every ARN of the bundle's own account and Region is rewritten to
/// the importing account's — all of it before the writing takes the guard. It is caller-sized
/// work that does not await, so a handler runs it on the blocking pool; what it may read is
/// bounded in aggregate (see this module's own documentation).
pub fn read_asset_bundle(
    bundle: &[u8],
    region: &str,
    aws_account_id: &str,
    id_prefix: &str,
) -> ParsedAssetBundle {
    let mut parsed = ParsedAssetBundle::default();
    let Ok(mut archive) = ::zip::ZipArchive::new(::std::io::Cursor::new(bundle)) else {
        parsed.errors.push(unreadable_bundle_error());
        return parsed;
    };

    // What the file ASKS for is what these count, so an entry nothing could be read out of
    // is charged for the work it cost all the same.
    let mut attempted = 0usize;
    let mut inflated = 0usize;
    for index in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(index) else {
            parsed.errors.push(unreadable_bundle_error());
            return parsed;
        };
        // An archive whose entry names cannot be read is not a bundle this import can read
        // at all, so it is reported as the one file-level error rather than per entry.
        let Ok(path) = entry.name().map(::std::borrow::Cow::into_owned) else {
            parsed.errors.push(unreadable_bundle_error());
            return parsed;
        };
        if path == ASSET_BUNDLE_MANIFEST_PATH || !path.ends_with(ASSET_BUNDLE_DOCUMENT_SUFFIX) {
            continue;
        }
        attempted += 1;
        if attempted > MAX_ASSET_BUNDLE_RESOURCES {
            parsed.errors.push(import_error(
                None,
                ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
                format!(
                    "An Asset Bundle import job imports at most \
                     {MAX_ASSET_BUNDLE_RESOURCES} resources"
                ),
            ));
            break;
        }
        let remaining = MAX_ASSET_BUNDLE_DOCUMENT_BYTES_TOTAL.saturating_sub(inflated);
        if remaining == 0 {
            parsed.errors.push(inflate_budget_error());
            break;
        }
        // Bounded at the read rather than at the entry's declared size, so a definition
        // that inflates past the bound is an error of the job and not bytes this process
        // buffers — by the per-entry bound, and by what the whole file has left of the
        // budget.
        let budget = MAX_ASSET_BUNDLE_DOCUMENT_BYTES.min(remaining);
        let mut document = Vec::new();
        let read = entry
            .by_ref()
            .take(budget as u64 + 1)
            .read_to_end(&mut document);
        inflated = inflated.saturating_add(document.len());
        if read.is_err() {
            parsed.errors.push(unreadable_document_error(&path, None));
            continue;
        }
        if document.len() > budget {
            // Either this one definition is larger than one may be, or the file as a whole
            // has asked for more inflating than one import does — and that one is the end of
            // the read rather than one entry's error.
            if budget < MAX_ASSET_BUNDLE_DOCUMENT_BYTES {
                parsed.errors.push(inflate_budget_error());
                break;
            }
            parsed.errors.push(oversized_document_error(&path));
            continue;
        }
        let read = entry_of(
            &path,
            &document,
            &EntryTarget {
                region,
                aws_account_id,
                id_prefix,
            },
        );
        match read {
            Ok(entry) => parsed.entries.push(entry),
            Err(error) => parsed.errors.push(error),
        }
    }

    // Every asset is written after the assets its definition reads, whatever order the
    // archive holds them in.
    parsed
        .entries
        .sort_by_key(|entry| (entry.asset.kind().rank(), entry.asset.depth()));
    parsed
}

/// The error a file asking for more inflating than one import does carries: what failed is
/// the file rather than any one asset in it, so it names none.
fn inflate_budget_error() -> AssetBundleImportJobError {
    import_error(
        None,
        ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
        format!(
            "An Asset Bundle import job reads at most \
             {MAX_ASSET_BUNDLE_DOCUMENT_BYTES_TOTAL} bytes of asset definitions"
        ),
    )
}

/// The error one definition larger than a definition may be carries.
fn oversized_document_error(path: &str) -> AssetBundleImportJobError {
    import_error(
        None,
        ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
        format!(
            "The asset bundle entry {path} is larger than the \
             {MAX_ASSET_BUNDLE_DOCUMENT_BYTES} bytes one asset definition may carry"
        ),
    )
}

/// Where one bundle's definitions are being retargeted to: the account and Region the import
/// runs in, and the prefix the import gives every asset id.
struct EntryTarget<'a> {
    region: &'a str,
    aws_account_id: &'a str,
    id_prefix: &'a str,
}

/// One entry of the archive as the asset it carries, or the error of reading it.
///
/// How deep the document may nest is bounded by the JSON reader itself — it refuses a
/// document nested past its own recursion limit — so the walks over it below descend no
/// further than that however the archive was crafted.
fn entry_of(
    path: &str,
    document: &[u8],
    target: &EntryTarget<'_>,
) -> Result<AssetBundleImportEntry, AssetBundleImportJobError> {
    let Ok(mut document) = ::serde_json::from_slice::<Value>(document) else {
        return Err(unreadable_document_error(path, None));
    };
    // A bundle names a definition's members as an asset bundle file writes them, which is
    // the modelled member name with a lower-case first letter; the modelled spelling is left
    // as it is, so one reading takes either.
    modelled_member_names(&mut document);
    let source_arn = document
        .get(ARN_MEMBER)
        .and_then(Value::as_str)
        .map(str::to_string);

    // The definitions in a bundle address the account it was exported from, and nothing in
    // the file has to say which that was: every ARN of this service in it names an asset of
    // the bundle, so each one is retargeted at the account and Region the import runs in.
    retarget_arns(&mut document, target.region, target.aws_account_id);
    if !target.id_prefix.is_empty() {
        prefix_asset_ids(
            &mut document,
            target.region,
            target.aws_account_id,
            target.id_prefix,
        );
    }

    let kind = kind_of(path, &document)?;
    let definition = definition_of(kind, &document);
    let asset = read_definition(kind, &definition, path)?;
    Ok(AssetBundleImportEntry {
        path: path.to_string(),
        source_arn,
        asset,
        permissions: list_of::<ResourcePermission>(document.get(PERMISSIONS_MEMBER)),
        tags: list_of::<Tag>(document.get(TAGS_MEMBER)),
        folder_arns: document
            .get(FOLDER_ARNS_MEMBER)
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        connection_error: None,
    })
}

/// The member naming the kind of asset a definition is of, which an asset bundle file states
/// beside the definition's own members.
const RESOURCE_TYPE_MEMBER: &str = "ResourceType";

/// The kind of asset the entry at `path` carries.
///
/// An archive lays its definitions out by kind — one directory per kind, named by the segment
/// that kind's ARN names it by — so the directory a definition sits in is what says what it
/// is. A document that states its kind itself says so either as the member wrapping the
/// definition or in `resourceType`, and both are read as a last resort, so an archive laid
/// out some other way still imports.
fn kind_of(path: &str, document: &Value) -> Result<ImportedKind, AssetBundleImportJobError> {
    let directory = path
        .rsplit_once('/')
        .map(|(directories, _file)| directories)
        .and_then(|directories| directories.rsplit('/').next())
        .unwrap_or_default();
    let stated = document
        .get(RESOURCE_TYPE_MEMBER)
        .and_then(Value::as_str)
        .unwrap_or_default();
    ImportedKind::each()
        .into_iter()
        .find(|kind| {
            directory.eq_ignore_ascii_case(kind.segment())
                || document
                    .get(kind.as_str())
                    .is_some_and(|definition| definition.is_object())
                || stated.eq_ignore_ascii_case(kind.as_str())
                || stated.eq_ignore_ascii_case(kind.segment())
        })
        .ok_or_else(|| {
            import_error(
                None,
                ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
                format!(
                    "The asset bundle entry {path} carries no asset definition an import can \
                     create"
                ),
            )
        })
}

/// The definition of one asset, as the shape that asset's own read reports.
///
/// A document that WRAPS the definition in a member naming the kind carries it as that shape
/// already. A document that states the members flat — the form an asset bundle file writes,
/// where what a CREATE of the asset takes is stated directly — is restructured into that
/// shape, which is the one difference between the two: the members a create states at the top
/// level belong to the asset's VERSION, or to its path, where a read reports them.
fn definition_of(kind: ImportedKind, document: &Value) -> Value {
    if let Some(wrapped) = document.get(kind.as_str()).filter(|it| it.is_object()) {
        return wrapped.clone();
    }
    let mut definition = document.clone();
    let Some(members) = definition.as_object_mut() else {
        return definition;
    };
    match kind {
        ImportedKind::Theme => {
            // A theme's configuration and the base theme it extends belong to the version a
            // read reports, and a create states them flat.
            let mut version = ::serde_json::Map::new();
            for member in ["BaseThemeId", "Configuration", "VersionDescription"] {
                if let Some(value) = members.remove(member) {
                    let member = if member == "VersionDescription" {
                        "Description"
                    } else {
                        member
                    };
                    version.insert(member.to_string(), value);
                }
            }
            members.insert(THEME_VERSION_MEMBER.to_string(), Value::Object(version));
        }
        ImportedKind::Dashboard => {
            // The same for a dashboard's theme and the description of the version being
            // imported; its definition stays where a create states it.
            let mut version = ::serde_json::Map::new();
            for member in ["ThemeArn", "VersionDescription"] {
                if let Some(value) = members.remove(member) {
                    let member = if member == "VersionDescription" {
                        "Description"
                    } else {
                        member
                    };
                    version.insert(member.to_string(), value);
                }
            }
            members.insert(DASHBOARD_VERSION_MEMBER.to_string(), Value::Object(version));
        }
        ImportedKind::Folder => {
            // A folder's place in the hierarchy is the parent a create names; a read reports
            // the whole chain, of which that parent is the last.
            if let Some(parent) = members.remove(PARENT_FOLDER_ARN_MEMBER) {
                members.insert(FOLDER_PATH_MEMBER.to_string(), Value::Array(vec![parent]));
            }
        }
        // A data source, a data set and a refresh schedule are stated by the same members
        // whichever of the two a document is.
        ImportedKind::DataSource | ImportedKind::DataSet | ImportedKind::RefreshSchedule => {}
    }
    definition
}

/// The member a theme's version travels in.
const THEME_VERSION_MEMBER: &str = "Version";

/// The member a dashboard's version travels in.
const DASHBOARD_VERSION_MEMBER: &str = "Version";

/// The member a create names the folder a folder is placed under in.
const PARENT_FOLDER_ARN_MEMBER: &str = "ParentFolderArn";

/// The member a folder read reports its ancestors in.
const FOLDER_PATH_MEMBER: &str = "FolderPath";

/// One definition as the modelled shape the bundle wrote it from.
fn read_definition(
    kind: ImportedKind,
    definition: &Value,
    path: &str,
) -> Result<ImportedAssetDefinition, AssetBundleImportJobError> {
    let unreadable = || unreadable_document_error(path, Some(kind));
    match kind {
        ImportedKind::DataSource => shape_of::<DataSource>(definition)
            .map(|shape| ImportedAssetDefinition::DataSource(Box::new(shape)))
            .ok_or_else(unreadable),
        ImportedKind::DataSet => shape_of::<DataSet>(definition)
            .map(|shape| ImportedAssetDefinition::DataSet(Box::new(shape)))
            .ok_or_else(unreadable),
        ImportedKind::Theme => shape_of::<Theme>(definition)
            .map(|shape| ImportedAssetDefinition::Theme(Box::new(shape)))
            .ok_or_else(unreadable),
        ImportedKind::Folder => shape_of::<Folder>(definition)
            .map(|shape| ImportedAssetDefinition::Folder(Box::new(shape)))
            .ok_or_else(unreadable),
        ImportedKind::Dashboard => {
            let dashboard = shape_of::<Dashboard>(definition).ok_or_else(unreadable)?;
            // The version definition travels beside the dashboard's own members, under the
            // member `DescribeDashboardDefinition` reports it in.
            let version_definition = match definition.get(DASHBOARD_DEFINITION_MEMBER) {
                Some(stated) => Some(Box::new(
                    shape_of::<DashboardVersionDefinition>(stated).ok_or_else(unreadable)?,
                )),
                None => None,
            };
            Ok(ImportedAssetDefinition::Dashboard(
                Box::new(dashboard),
                version_definition,
            ))
        }
        ImportedKind::RefreshSchedule => {
            let schedule = shape_of::<RefreshSchedule>(definition).ok_or_else(unreadable)?;
            // A refresh schedule is a child of the data set it refreshes, and nothing in the
            // modelled shape names that data set, so the bundle states it beside the
            // schedule's own members.
            let data_set_id = definition
                .get(DATA_SET_ID_MEMBER)
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    missing_member_error(path, ImportedKind::RefreshSchedule, DATA_SET_ID_MEMBER)
                })?
                .to_string();
            Ok(ImportedAssetDefinition::RefreshSchedule(
                Box::new(schedule),
                data_set_id,
            ))
        }
    }
}

/// One modelled shape read out of the JSON a bundle carries it as.
///
/// The shape's OWN schema reads it, through the same codec the bundle was written with, so
/// every member an import takes is named and typed exactly as this service's model declares
/// it and no hand-written reader can drift from it.
fn shape_of<S: DeserializableStruct>(value: &Value) -> Option<S> {
    let document = ::serde_json::to_vec(value).ok()?;
    let mut deserializer = JsonCodec::rest_json().create_deserializer(&document);
    S::deserialize(&mut deserializer).ok()
}

/// A list of modelled shapes read out of the JSON array a bundle carries it as, empty for an
/// absent member and for any entry that cannot be read.
fn list_of<S: DeserializableStruct>(value: Option<&Value>) -> Vec<S> {
    value
        .and_then(Value::as_array)
        .map(|entries| entries.iter().filter_map(shape_of::<S>).collect())
        .unwrap_or_default()
}

/// The members of a camelCase document as the model spells them: an asset bundle file names
/// a member the way the model names it with a lower-case first letter, so one reading takes
/// either spelling.
///
/// A key that is not a plain lower-camel identifier is left exactly as it is, and so are the
/// keys of the maps a definition carries ([`CALLER_KEYED_MAP_MEMBERS`]): those keys are the
/// caller's own names for its tables, folders and parameters rather than modelled members, so
/// renaming them would rename the asset's own data.
pub fn modelled_member_names(value: &mut Value) {
    match value {
        Value::Object(members) => {
            // Taken rather than copied: the members move into the renamed map, so renaming a
            // document costs no copy of the subtrees under it however deep they nest.
            let taken = ::std::mem::take(members);
            let mut renamed = ::serde_json::Map::with_capacity(taken.len());
            for (key, mut value) in taken {
                if CALLER_KEYED_MAP_MEMBERS
                    .iter()
                    .any(|member| key.eq_ignore_ascii_case(member))
                {
                    if let Value::Object(entries) = &mut value {
                        for entry in entries.values_mut() {
                            modelled_member_names(entry);
                        }
                    }
                } else {
                    modelled_member_names(&mut value);
                }
                renamed.insert(modelled_member_name(&key), value);
            }
            *members = renamed;
        }
        Value::Array(entries) => {
            for entry in entries {
                modelled_member_names(entry);
            }
        }
        _ => {}
    }
}

/// One member name as the model spells it: the first letter upper-cased, for a key that is a
/// plain identifier starting with a lower-case letter. Every other key — one already spelled
/// as the model spells it, and one carrying anything a member name cannot — is its own name.
fn modelled_member_name(key: &str) -> String {
    let plain = key
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && key.chars().all(|character| character.is_ascii_alphanumeric());
    if !plain {
        return key.to_string();
    }
    let mut renamed = String::with_capacity(key.len());
    for (position, character) in key.chars().enumerate() {
        if position == 0 {
            renamed.extend(character.to_uppercase());
        } else {
            renamed.push(character);
        }
    }
    renamed
}

/// The members of this service's shapes whose value is a MAP the caller keyed: the names
/// under them are the caller's own, so a reading of a bundle neither renames nor interprets
/// them.
///
/// Catalog source: the `map` members of the shapes an imported asset's definition reaches —
/// `smithy_query(query="shape", shape="DataSet,PhysicalTableMap,LogicalTableMap,FieldFolderMap")`
/// and the parameter maps of the column and table shapes a definition carries.
const CALLER_KEYED_MAP_MEMBERS: [&str; 10] = [
    "PhysicalTableMap",
    "LogicalTableMap",
    "FieldFolders",
    "AggregationFunctionParameters",
    "TypeParameters",
    "DefaultCategoryEffects",
    "SourceTableMap",
    "TransformStepMap",
    "DestinationTableMap",
    "TableMap",
];

/// The partition, the service and the fields an ARN of this service carries before its
/// resource: `arn:<partition>:quicksight:<region>:<account>:<resource>`.
const ARN_FIELDS_BEFORE_RESOURCE: usize = 5;

/// Rewrite every ARN of this service under `value` so that it addresses `(region,
/// aws_account_id)`.
///
/// What this does is retarget the bundle at the importing account: every ARN of this service
/// in a bundle names something of the account the bundle was exported from — an asset of it,
/// or an identity a grant on one of those assets names — and in the account the import runs
/// in, that same resource is the one of the same kind and name there. Nothing in the file has
/// to state which account it came from, and a string that is no ARN of this service is left
/// exactly as it is.
pub fn retarget_arns(value: &mut Value, region: &str, aws_account_id: &str) {
    match value {
        Value::String(text) => {
            if let Some(resource) = quicksight_arn_resource(text) {
                *text = quicksight_arn(region, aws_account_id, resource);
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                retarget_arns(entry, region, aws_account_id);
            }
        }
        Value::Object(members) => {
            for member in members.values_mut() {
                retarget_arns(member, region, aws_account_id);
            }
        }
        _ => {}
    }
}

/// The resource part of `value` when it is an ARN of this service, whatever partition,
/// Region or account it names.
fn quicksight_arn_resource(value: &str) -> Option<&str> {
    let mut fields = value.splitn(ARN_FIELDS_BEFORE_RESOURCE + 1, ':');
    if fields.next()? != "arn" {
        return None;
    }
    let _partition = fields.next()?;
    if fields.next()? != QUICKSIGHT_ARN_SERVICE {
        return None;
    }
    let _region = fields.next()?;
    let _account = fields.next()?;
    fields.next()
}

/// The service an ARN of this service names, as [`quicksight_arn`] writes it.
const QUICKSIGHT_ARN_SERVICE: &str = "quicksight";

/// Rewrite every ARN under `value` that addresses an asset of `(region, aws_account_id)` so
/// that it addresses that asset under `id_prefix`.
///
/// The other half of `PrefixForAllResources`: the prefix goes on each asset's own id, and an
/// ARN by which one imported asset reaches another names an id that is being prefixed too —
/// so a prefixed import whose references were left alone would point at assets nobody
/// imported. Only an ARN naming a KIND of asset a bundle carries is rewritten, so a grant's
/// principal and every other address of the same account are left exactly as they are.
pub fn prefix_asset_ids(value: &mut Value, region: &str, aws_account_id: &str, id_prefix: &str) {
    match value {
        Value::String(text) => {
            if let Some(asset) = asset_bundle_asset(region, aws_account_id, text) {
                *text = prefixed_asset_arn(region, aws_account_id, &asset, id_prefix);
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                prefix_asset_ids(entry, region, aws_account_id, id_prefix);
            }
        }
        Value::Object(members) => {
            for member in members.values_mut() {
                prefix_asset_ids(member, region, aws_account_id, id_prefix);
            }
        }
        _ => {}
    }
}

/// The ARN `asset` has once every id in it carries `id_prefix`.
fn prefixed_asset_arn(
    region: &str,
    aws_account_id: &str,
    asset: &AssetBundleAsset,
    id_prefix: &str,
) -> String {
    match asset {
        // A refresh schedule is addressed through the data set it refreshes, so both ids are
        // prefixed: the data set is imported under its prefixed id too.
        AssetBundleAsset::RefreshSchedule {
            data_set_id,
            schedule_id,
        } => refresh_schedule_arn(
            region,
            aws_account_id,
            &format!("{id_prefix}{data_set_id}"),
            &format!("{id_prefix}{schedule_id}"),
        ),
        other => quicksight_arn(
            region,
            aws_account_id,
            &format!(
                "{}/{id_prefix}{}",
                other.bundle_segment(),
                other.resource_id()
            ),
        ),
    }
}

/// One error of an import job: the resource it is about, the kind of error, and the
/// description.
pub fn import_error(
    arn: Option<String>,
    r#type: &str,
    message: String,
) -> AssetBundleImportJobError {
    AssetBundleImportJobError {
        arn,
        r#type: Some(r#type.to_string()),
        message: Some(message),
    }
}

/// The error a file that is not an asset bundle carries. The file is the one the request
/// named, so the sentence states the format the member documents for it ("The file must be in
/// `QUICKSIGHT_JSON` format") and names no resource: what failed is the file rather than any
/// asset in it.
fn unreadable_bundle_error() -> AssetBundleImportJobError {
    import_error(
        None,
        ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
        "The asset bundle could not be read as a QUICKSIGHT_JSON file".to_string(),
    )
}

/// The error an entry nothing could be read out of carries: the entry by the path the
/// archive held it at, and the kind of asset it claimed to be once that much is known.
fn unreadable_document_error(path: &str, kind: Option<ImportedKind>) -> AssetBundleImportJobError {
    let what = match kind {
        Some(kind) => format!("{} definition", kind.as_str()),
        None => "asset definition".to_string(),
    };
    import_error(
        None,
        ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
        format!("The asset bundle entry {path} could not be read as an {what}"),
    )
}

/// The error a definition that states none of a member it needs carries.
fn missing_member_error(path: &str, kind: ImportedKind, member: &str) -> AssetBundleImportJobError {
    import_error(
        None,
        ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
        format!(
            "The {} definition in the asset bundle entry {path} states no {member}",
            kind.as_str()
        ),
    )
}

/// What one import job was asked to do: the account it imports into and the overrides the
/// request carried, which are what the writing reads the definitions through.
///
/// Borrowed rather than owned: it is read once, by the call that records the job, and the
/// record keeps the same values afterwards.
#[derive(Debug, Clone, Copy)]
pub struct AssetBundleImportPlan<'a> {
    pub region: &'a str,
    pub aws_account_id: &'a str,
    /// The `AssetBundleImportFailureAction` in force, which decides whether a failed job's
    /// asset changes are undone.
    pub failure_action: &'a str,
    pub override_parameters: Option<&'a AssetBundleImportJobOverrideParameters>,
    pub override_permissions: Option<&'a AssetBundleImportJobOverridePermissions>,
    pub override_tags: Option<&'a AssetBundleImportJobOverrideTags>,
    /// The instant the job was recorded at, which is the instant the imported assets are
    /// created at.
    pub now: SystemTime,
    /// When the clock owes the imported assets their own terminal status: the instant the
    /// job that imported them finishes, because that is when the work they are part of is
    /// over.
    pub settles_at: SystemTime,
}

impl AssetBundleImportPlan<'_> {
    /// The prefix every imported asset's id carries: the one
    /// `ResourceIdOverrideConfiguration` asks for, and none when the request asked for none.
    pub fn id_prefix(&self) -> &str {
        self.override_parameters
            .and_then(|parameters| parameters.resource_id_override_configuration.as_ref())
            .and_then(|configuration| configuration.prefix_for_all_resources.as_deref())
            .unwrap_or_default()
    }

    /// The name the override parameters give the asset `(kind, id)`, where `id` is the id
    /// the BUNDLE stated: an override entry names the asset as the bundle carries it, before
    /// any prefix this job adds.
    fn override_name(&self, kind: ImportedKind, id: &str) -> Option<&str> {
        let parameters = self.override_parameters?;
        match kind {
            ImportedKind::DataSource => parameters.data_sources.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.data_source_id == id)
                    .and_then(|entry| entry.name.as_deref())
            }),
            ImportedKind::DataSet => parameters.data_sets.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.data_set_id == id)
                    .and_then(|entry| entry.name.as_deref())
            }),
            ImportedKind::Theme => parameters.themes.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.theme_id == id)
                    .and_then(|entry| entry.name.as_deref())
            }),
            ImportedKind::Folder => parameters.folders.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.folder_id == id)
                    .and_then(|entry| entry.name.as_deref())
            }),
            ImportedKind::Dashboard => parameters.dashboards.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.dashboard_id == id)
                    .and_then(|entry| entry.name.as_deref())
            }),
            // Nothing names a refresh schedule: the modelled shape carries no name.
            ImportedKind::RefreshSchedule => None,
        }
    }

    /// The grants the override permissions give the asset `(kind, id)`, or `None` when they
    /// name none — in which case the asset is imported with the grants the bundle carried.
    ///
    /// A list naming [`EVERY_ASSET`] selects every asset of its kind, which is what the
    /// member documents.
    fn override_permissions_for(
        &self,
        kind: ImportedKind,
        id: &str,
    ) -> Option<Vec<ResourcePermission>> {
        let overrides = self.override_permissions?;
        let selected = |ids: &[String]| ids.iter().any(|entry| entry == id || entry == EVERY_ASSET);
        let permissions = match kind {
            ImportedKind::DataSource => overrides.data_sources.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.data_source_ids))
                    .map(|entry| entry.permissions.clone())
            }),
            ImportedKind::DataSet => overrides.data_sets.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.data_set_ids))
                    .map(|entry| entry.permissions.clone())
            }),
            ImportedKind::Theme => overrides.themes.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.theme_ids))
                    .map(|entry| entry.permissions.clone())
            }),
            ImportedKind::Folder => overrides.folders.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.folder_ids))
                    .and_then(|entry| entry.permissions.clone())
            }),
            ImportedKind::Dashboard => overrides.dashboards.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.dashboard_ids))
                    .and_then(|entry| entry.permissions.clone())
            }),
            // Nothing grants on a refresh schedule: the model declares no permission read
            // for one.
            ImportedKind::RefreshSchedule => None,
        }?;
        Some(resource_permissions(&permissions))
    }

    /// The link-sharing grants the override permissions give the dashboard `id`, read the
    /// same way its own grants are.
    fn override_link_sharing_for(&self, id: &str) -> Option<Vec<ResourcePermission>> {
        let permissions = self
            .override_permissions?
            .dashboards
            .as_ref()?
            .iter()
            .find(|entry| {
                entry
                    .dashboard_ids
                    .iter()
                    .any(|entry| entry == id || entry == EVERY_ASSET)
            })?
            .link_sharing_configuration
            .as_ref()?
            .permissions
            .clone()?;
        Some(resource_permissions(&permissions))
    }

    /// The tags the override tags give the asset `(kind, id)`, or `None` when they name none
    /// — in which case the asset is imported with the tags the bundle carried.
    fn override_tags_for(&self, kind: ImportedKind, id: &str) -> Option<Vec<Tag>> {
        let overrides = self.override_tags?;
        let selected = |ids: &[String]| ids.iter().any(|entry| entry == id || entry == EVERY_ASSET);
        match kind {
            ImportedKind::DataSource => overrides.data_sources.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.data_source_ids))
                    .map(|entry| entry.tags.clone())
            }),
            ImportedKind::DataSet => overrides.data_sets.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.data_set_ids))
                    .map(|entry| entry.tags.clone())
            }),
            ImportedKind::Theme => overrides.themes.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.theme_ids))
                    .map(|entry| entry.tags.clone())
            }),
            ImportedKind::Folder => overrides.folders.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.folder_ids))
                    .map(|entry| entry.tags.clone())
            }),
            ImportedKind::Dashboard => overrides.dashboards.as_ref().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| selected(&entry.dashboard_ids))
                    .map(|entry| entry.tags.clone())
            }),
            // Nothing tags a refresh schedule.
            ImportedKind::RefreshSchedule => None,
        }
    }

    /// The connection parameters an imported data source is created with: the ones an
    /// override entry names for it, or the ones the bundle carried.
    ///
    /// Public because the connection test such a data source settles on is run BEFORE the
    /// store guard (see [`super::connection_test`]), by the handler, and it has to be run on
    /// the parameters in force — so the handler and the write read them through this one
    /// rule rather than each applying the override itself.
    pub fn data_source_parameters(
        &self,
        stated_id: &str,
        definition: &DataSource,
    ) -> Option<DataSourceParameters> {
        self.data_source_override(stated_id)
            .and_then(|overrides| overrides.data_source_parameters.clone())
            .or_else(|| definition.data_source_parameters.clone())
    }

    /// The override parameters for the data source `id`, which carry its connection
    /// configuration beside its name.
    fn data_source_override(
        &self,
        id: &str,
    ) -> Option<&crate::ops::types::AssetBundleImportJobDataSourceOverrideParameters> {
        self.override_parameters?
            .data_sources
            .as_ref()?
            .iter()
            .find(|entry| entry.data_source_id == id)
    }

    /// The override parameters for the folder `id`, which carry the parent it is imported
    /// under beside its name.
    fn folder_override(
        &self,
        id: &str,
    ) -> Option<&crate::ops::types::AssetBundleImportJobFolderOverrideParameters> {
        self.override_parameters?
            .folders
            .as_ref()?
            .iter()
            .find(|entry| entry.folder_id == id)
    }

    /// The override parameters for the refresh schedule `(data_set_id, schedule_id)`, both
    /// as the bundle stated them: the model keys such an entry on the pair.
    fn refresh_schedule_override(
        &self,
        data_set_id: &str,
        schedule_id: &str,
    ) -> Option<&crate::ops::types::AssetBundleImportJobRefreshScheduleOverrideParameters> {
        self.override_parameters?
            .refresh_schedules
            .as_ref()?
            .iter()
            .find(|entry| entry.data_set_id == data_set_id && entry.schedule_id == schedule_id)
    }
}

/// The grants one `AssetBundleResourcePermissions` describes: the model carries the
/// principals and the actions apart, and a stored grant is one principal with the actions it
/// holds — so every selected principal is granted the same actions.
fn resource_permissions(permissions: &AssetBundleResourcePermissions) -> Vec<ResourcePermission> {
    permissions
        .principals
        .iter()
        .map(|principal| ResourcePermission {
            principal: principal.clone(),
            actions: permissions.actions.clone(),
        })
        .collect()
}

/// One asset change an import made, and what stood there before it: a job the request asked
/// to roll back replays these backwards, so the account is left exactly as the import found
/// it.
#[derive(Debug, Clone)]
pub enum AssetBundleImportUndo {
    DataSource(String, Option<Box<DataSourceRecord>>),
    DataSet(String, Option<Box<DataSetRecord>>),
    Theme(String, Option<Box<ThemeRecord>>),
    Folder(String, Option<Box<FolderRecord>>),
    Dashboard(String, Option<Box<DashboardRecord>>),
    RefreshSchedule(String, String, Option<Box<RefreshScheduleRecord>>),
}

/// What applying one bundle did: what it could not import, whether it undid the changes it
/// made, and the terminal status that leaves the job in.
#[derive(Debug, Clone)]
pub struct AppliedAssetBundleImport {
    pub errors: Vec<AssetBundleImportJobError>,
    pub rollback_errors: Vec<AssetBundleImportJobError>,
    pub settled_status: String,
}

/// Put `prior` back at `key`, or take away what stands there when the import had created it.
fn restore<R>(
    records: &mut HashMap<(String, String), R>,
    key: (String, String),
    prior: Option<Box<R>>,
) {
    match prior {
        Some(record) => {
            records.insert(key, *record);
        }
        None => {
            records.remove(&key);
        }
    }
}

impl ComAmazonawsQuicksightQuicksight20180401State {
    /// Import `parsed` into the account `plan` names, and report what that settled the job
    /// on.
    ///
    /// Every entry is attempted, so a bundle with two unimportable assets reports both; the
    /// ones that imported stay or are undone according to the job's `FailureAction`.
    pub fn apply_asset_bundle_import(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        parsed: ParsedAssetBundle,
    ) -> AppliedAssetBundleImport {
        let mut errors = parsed.errors;
        let mut applied: Vec<AssetBundleImportUndo> = Vec::new();
        for entry in &parsed.entries {
            match self.import_asset(plan, entry) {
                Ok(undo) => applied.push(undo),
                Err(error) => errors.push(error),
            }
        }

        let mut settled_status = ASSET_BUNDLE_IMPORT_JOB_STATUS_SUCCESSFUL;
        if !errors.is_empty() {
            settled_status = ASSET_BUNDLE_IMPORT_JOB_STATUS_FAILED;
            if plan.failure_action == ASSET_BUNDLE_IMPORT_FAILURE_ACTION_ROLLBACK {
                // Backwards, so a key this job wrote twice is left holding what stood there
                // before the first of those writes.
                for undo in applied.into_iter().rev() {
                    self.undo_asset_bundle_import(plan.aws_account_id, undo);
                }
                settled_status = ASSET_BUNDLE_IMPORT_JOB_STATUS_FAILED_ROLLBACK_COMPLETED;
            }
        }

        AppliedAssetBundleImport {
            errors,
            // Undoing an asset change is removing or restoring a record of this store, which
            // cannot fail, so a rollback leaves nothing to report.
            rollback_errors: Vec::new(),
            settled_status: settled_status.to_string(),
        }
    }

    /// Put back what one write of an import replaced: the record that stood there before it,
    /// or nothing at all where the import created the asset.
    fn undo_asset_bundle_import(&mut self, aws_account_id: &str, undo: AssetBundleImportUndo) {
        let account = aws_account_id.to_string();
        match undo {
            AssetBundleImportUndo::DataSource(id, prior) => {
                restore(&mut self.data_sources, (account, id), prior);
            }
            AssetBundleImportUndo::DataSet(id, prior) => {
                restore(&mut self.data_sets, (account, id), prior);
            }
            AssetBundleImportUndo::Theme(id, prior) => {
                restore(&mut self.themes, (account, id), prior);
            }
            AssetBundleImportUndo::Folder(id, prior) => {
                restore(&mut self.folders, (account, id), prior);
            }
            AssetBundleImportUndo::Dashboard(id, prior) => {
                restore(&mut self.dashboards, (account, id), prior);
            }
            AssetBundleImportUndo::RefreshSchedule(data_set_id, schedule_id, prior) => {
                let key = (account, data_set_id, schedule_id);
                match prior {
                    Some(record) => {
                        self.refresh_schedules.insert(key, *record);
                    }
                    None => {
                        self.refresh_schedules.remove(&key);
                    }
                }
            }
        }
    }

    /// Write one asset of a bundle into this account, and report the undo of that write.
    fn import_asset(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        entry: &AssetBundleImportEntry,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = entry.asset.kind();
        let stated_id = entry
            .asset
            .stated_id()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| missing_member_error(&entry.path, kind, kind.id_member()))?
            .to_string();
        let id = format!("{}{stated_id}", plan.id_prefix());
        if !is_asset_resource_id(&id) || id.len() > MAX_ASSET_RESOURCE_ID_LENGTH {
            return Err(import_error(
                None,
                ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
                invalid_identifier_message(kind.id_member(), &id),
            ));
        }
        let name = plan
            .override_name(kind, &stated_id)
            .or_else(|| entry.asset.stated_name())
            .map(str::to_string);
        let permissions = plan
            .override_permissions_for(kind, &stated_id)
            .unwrap_or_else(|| entry.permissions.clone());
        let tags = plan
            .override_tags_for(kind, &stated_id)
            .unwrap_or_else(|| entry.tags.clone());
        let imported = ImportedAsset {
            stated_id: &stated_id,
            id: &id,
            name,
            permissions,
            tags,
        };

        match &entry.asset {
            ImportedAssetDefinition::DataSource(definition) => {
                self.import_data_source(plan, entry, &imported, definition)
            }
            ImportedAssetDefinition::DataSet(definition) => {
                self.import_data_set(plan, entry, &imported, definition)
            }
            ImportedAssetDefinition::Theme(definition) => {
                self.import_theme(plan, entry, &imported, definition)
            }
            ImportedAssetDefinition::Folder(definition) => {
                self.import_folder(plan, &imported, definition)
            }
            ImportedAssetDefinition::Dashboard(definition, version_definition) => self
                .import_dashboard(
                    plan,
                    entry,
                    &imported,
                    definition,
                    version_definition.as_deref(),
                ),
            ImportedAssetDefinition::RefreshSchedule(definition, data_set_id) => {
                self.import_refresh_schedule(plan, &imported, definition, data_set_id)
            }
        }
    }

    /// Import one data source: the connection the bundle described, with whatever the
    /// override parameters replace in it, under the status a create or an update of it
    /// leaves.
    fn import_data_source(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        entry: &AssetBundleImportEntry,
        imported: &ImportedAsset<'_>,
        definition: &DataSource,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = ImportedKind::DataSource;
        let arn = data_source_arn(plan.region, plan.aws_account_id, imported.id);
        let name = imported.required_name(&entry.path, kind, &arn)?;
        let source_type = definition
            .r#type
            .clone()
            .ok_or_else(|| missing_member_error(&entry.path, kind, "Type"))?;
        let key = (plan.aws_account_id.to_string(), imported.id.to_string());
        let prior = self.data_sources.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.data_source_count(plan.aws_account_id),
                self.data_sources.len(),
                MAX_DATA_SOURCES_PER_ACCOUNT,
                MAX_DATA_SOURCES,
            )
        {
            return Err(account_full_error(&arn, kind, MAX_DATA_SOURCES_PER_ACCOUNT));
        }

        let overrides = plan.data_source_override(imported.stated_id);
        let parameters = plan.data_source_parameters(imported.stated_id, definition);
        // The connection test the write settles on was run before this store's guard was
        // taken; an override that replaced the parameters is applied to what it reports the
        // same way, because the handler runs the test on the parameters in force.
        let error_info = entry.connection_error.clone();
        let created_time = prior
            .as_ref()
            .map(|record| record.created_time)
            .unwrap_or_else(|| now_timestamp(plan.now));
        let (status, settled_status) = match (prior.is_some(), error_info.is_some()) {
            (false, false) => (
                RESOURCE_STATUS_CREATION_IN_PROGRESS,
                RESOURCE_STATUS_CREATION_SUCCESSFUL,
            ),
            (false, true) => (
                RESOURCE_STATUS_CREATION_IN_PROGRESS,
                RESOURCE_STATUS_CREATION_FAILED,
            ),
            (true, false) => (
                RESOURCE_STATUS_UPDATE_IN_PROGRESS,
                RESOURCE_STATUS_UPDATE_SUCCESSFUL,
            ),
            (true, true) => (
                RESOURCE_STATUS_UPDATE_IN_PROGRESS,
                RESOURCE_STATUS_UPDATE_FAILED,
            ),
        };

        self.data_sources.insert(
            key,
            DataSourceRecord {
                arn,
                data_source_id: imported.id.to_string(),
                name,
                r#type: source_type,
                status: status.to_string(),
                settled_status: settled_status.to_string(),
                status_settles_at: plan.settles_at,
                created_time,
                last_updated_time: now_timestamp(plan.now),
                data_source_parameters: parameters,
                vpc_connection_properties: overrides
                    .and_then(|overrides| overrides.vpc_connection_properties.clone())
                    .or_else(|| definition.vpc_connection_properties.clone()),
                ssl_properties: overrides
                    .and_then(|overrides| overrides.ssl_properties.clone())
                    .or_else(|| definition.ssl_properties.clone())
                    .unwrap_or_default(),
                permissions: imported.permissions.clone(),
                tags: imported.tags.clone(),
                error_info,
            },
        );
        Ok(AssetBundleImportUndo::DataSource(
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Import one data set: the tables the bundle described, which have to read data sources
    /// this account holds — the ones the same bundle imported among them, since a data
    /// source is imported before any data set.
    fn import_data_set(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        entry: &AssetBundleImportEntry,
        imported: &ImportedAsset<'_>,
        definition: &DataSet,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = ImportedKind::DataSet;
        let arn = data_set_arn(plan.region, plan.aws_account_id, imported.id);
        let name = imported.required_name(&entry.path, kind, &arn)?;
        let import_mode = definition
            .import_mode
            .clone()
            .ok_or_else(|| missing_member_error(&entry.path, kind, "ImportMode"))?;
        let physical_table_map = definition
            .physical_table_map
            .clone()
            .filter(|tables| !tables.is_empty())
            .ok_or_else(|| missing_member_error(&entry.path, kind, "PhysicalTableMap"))?;

        let mut table_keys: Vec<&String> = physical_table_map.keys().collect();
        table_keys.sort();
        for table_key in table_keys {
            let Some(table) = physical_table_map.get(table_key) else {
                continue;
            };
            let data_source_arn = physical_table_data_source_arn(table);
            let Some(data_source) = self.data_source_by_arn(plan.aws_account_id, data_source_arn)
            else {
                return Err(import_error(
                    Some(arn.clone()),
                    ASSET_BUNDLE_IMPORT_ERROR_RESOURCE_NOT_FOUND,
                    format!(
                        "PhysicalTableMap entry {table_key} names data source \
                         {data_source_arn}, which does not exist."
                    ),
                ));
            };
            if data_source.connection_failed_at(plan.now) {
                return Err(import_error(
                    Some(arn.clone()),
                    ASSET_BUNDLE_IMPORT_ERROR_INVALID_PARAMETER_VALUE,
                    data_source_status_message(
                        data_source_arn,
                        data_source.status_at(plan.now),
                    ),
                ));
            }
        }

        let key = (plan.aws_account_id.to_string(), imported.id.to_string());
        let prior = self.data_sets.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.data_set_count(plan.aws_account_id),
                self.data_sets.len(),
                MAX_DATA_SETS_PER_ACCOUNT,
                MAX_DATA_SETS,
            )
        {
            return Err(account_full_error(&arn, kind, MAX_DATA_SETS_PER_ACCOUNT));
        }

        let created_time = prior
            .as_ref()
            .map(|record| record.created_time)
            .unwrap_or_else(|| now_timestamp(plan.now));
        let output_columns = derive_output_columns(&physical_table_map);
        self.data_sets.insert(
            key,
            DataSetRecord {
                arn,
                data_set_id: imported.id.to_string(),
                name,
                created_time,
                last_updated_time: now_timestamp(plan.now),
                import_mode,
                physical_table_map,
                logical_table_map: definition.logical_table_map.clone(),
                output_columns,
                column_groups: definition.column_groups.clone(),
                field_folders: definition.field_folders.clone(),
                row_level_permission_data_set: definition.row_level_permission_data_set.clone(),
                row_level_permission_tag_configuration: definition
                    .row_level_permission_tag_configuration
                    .clone(),
                column_level_permission_rules: definition.column_level_permission_rules.clone(),
                data_set_usage_configuration: definition.data_set_usage_configuration.clone(),
                dataset_parameters: definition.dataset_parameters.clone(),
                performance_configuration: definition.performance_configuration.clone(),
                use_as: definition.use_as.clone(),
                data_prep_configuration: definition.data_prep_configuration.clone(),
                semantic_model_configuration: definition.semantic_model_configuration.clone(),
                unmaterialized_calculated_columns: definition
                    .unmaterialized_calculated_columns
                    .clone(),
                permissions: imported.permissions.clone(),
                tags: imported.tags.clone(),
                // An imported data set holds no SPICE rows: nothing has been ingested into
                // it, whatever the account it was exported from had loaded.
                consumed_spice_capacity_in_bytes: 0,
            },
        );
        Ok(AssetBundleImportUndo::DataSet(
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Import one theme: the configuration the bundle carried, as the theme's initial
    /// version where the account holds no such theme and as a version beside the ones it has
    /// where it does.
    fn import_theme(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        entry: &AssetBundleImportEntry,
        imported: &ImportedAsset<'_>,
        definition: &Theme,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = ImportedKind::Theme;
        let arn = theme_arn(plan.region, plan.aws_account_id, imported.id);
        let name = imported.required_name(&entry.path, kind, &arn)?;
        let version = definition
            .version
            .as_ref()
            .ok_or_else(|| missing_member_error(&entry.path, kind, "Version"))?;
        let base_theme_id = version
            .base_theme_id
            .clone()
            .ok_or_else(|| missing_member_error(&entry.path, kind, "BaseThemeId"))?;
        let configuration = version
            .configuration
            .clone()
            .ok_or_else(|| missing_member_error(&entry.path, kind, "Configuration"))?;

        let key = (plan.aws_account_id.to_string(), imported.id.to_string());
        let prior = self.themes.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.theme_count(plan.aws_account_id),
                self.themes.len(),
                MAX_THEMES_PER_ACCOUNT,
                MAX_THEMES,
            )
        {
            return Err(account_full_error(&arn, kind, MAX_THEMES_PER_ACCOUNT));
        }

        // A theme IS its version history, so an import of one the account already holds
        // appends the imported configuration as the next version rather than rewriting the
        // one it has.
        let version_number = prior
            .as_ref()
            .and_then(|record| record.latest_version())
            .map(|version| version.version_number + 1)
            .unwrap_or(THEME_INITIAL_VERSION_NUMBER);
        let imported_version = ThemeVersionRecord {
            version_number,
            arn: theme_version_arn(
                plan.region,
                plan.aws_account_id,
                imported.id,
                version_number,
            ),
            description: version.description.clone(),
            base_theme_id,
            created_time: now_timestamp(plan.now),
            configuration,
            creation_settles_at: plan.settles_at,
        };
        let mut versions = prior
            .as_ref()
            .map(|record| record.versions.clone())
            .unwrap_or_default();
        // A history is a collection the request grows, so what it may hold is bounded as
        // every other such collection of this store is.
        if versions.len() >= MAX_IMPORTED_ASSET_VERSIONS {
            return Err(version_history_full_error(&arn, kind));
        }
        versions.push(imported_version);

        self.themes.insert(
            key,
            ThemeRecord {
                arn,
                theme_id: imported.id.to_string(),
                name,
                created_time: prior
                    .as_ref()
                    .map(|record| record.created_time)
                    .unwrap_or_else(|| now_timestamp(plan.now)),
                last_updated_time: now_timestamp(plan.now),
                versions,
                // The aliases a caller minted on the theme it already had are names for its
                // versions, so an import leaves them where they point.
                aliases: prior
                    .as_ref()
                    .map(|record| record.aliases.clone())
                    .unwrap_or_default(),
                permissions: imported.permissions.clone(),
                tags: imported.tags.clone(),
            },
        );
        Ok(AssetBundleImportUndo::Theme(
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Import one folder: under the parent the override names, or the one the bundle's own
    /// folder path ends in.
    ///
    /// A folder's name is optional, so unlike every other kind this one has no member the
    /// entry has to state — which is why it is the one import that needs nothing of the entry
    /// beside the definition.
    fn import_folder(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        imported: &ImportedAsset<'_>,
        definition: &Folder,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = ImportedKind::Folder;
        let arn = folder_arn(plan.region, plan.aws_account_id, imported.id);
        let key = (plan.aws_account_id.to_string(), imported.id.to_string());
        let prior = self.folders.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.folder_count(plan.aws_account_id),
                self.folders.len(),
                MAX_FOLDERS_PER_ACCOUNT,
                MAX_FOLDERS,
            )
        {
            return Err(account_full_error(&arn, kind, MAX_FOLDERS_PER_ACCOUNT));
        }

        // The ancestors of an imported folder are the parent's own ancestors followed by the
        // parent itself, exactly as a create derives them. The parent is the one the
        // override names, or the last of the folder path the bundle stated; a folder that
        // states neither is root-level.
        let override_parent = plan
            .folder_override(imported.stated_id)
            .and_then(|overrides| overrides.parent_folder_arn.as_deref());
        let stated_parent = definition
            .folder_path
            .as_ref()
            .and_then(|path| path.last())
            .map(String::as_str);
        let parent_arn = override_parent
            .or(stated_parent)
            .map(str::trim)
            .filter(|parent| !parent.is_empty());
        let ancestor_arns = match parent_arn {
            None => Vec::new(),
            Some(parent_arn) => {
                let Some(parent) = self.folder_by_arn(plan.aws_account_id, parent_arn) else {
                    return Err(import_error(
                        Some(arn.clone()),
                        ASSET_BUNDLE_IMPORT_ERROR_RESOURCE_NOT_FOUND,
                        format!("The parent folder {parent_arn} was not found."),
                    ));
                };
                let mut ancestor_arns = parent.ancestor_arns.clone();
                ancestor_arns.push(parent.arn.clone());
                if ancestor_arns.len() > MAX_FOLDER_ANCESTORS {
                    return Err(import_error(
                        Some(arn.clone()),
                        ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
                        format!("A folder can have at most {MAX_FOLDER_ANCESTORS} ancestor folders."),
                    ));
                }
                ancestor_arns
            }
        };

        self.folders.insert(
            key,
            FolderRecord {
                arn,
                folder_id: imported.id.to_string(),
                // `Name` is optional on a folder, so one the bundle carried none for keeps
                // having none.
                name: imported.name.clone(),
                folder_type: definition
                    .folder_type
                    .clone()
                    .unwrap_or_else(|| FOLDER_TYPE_SHARED.to_string()),
                sharing_model: definition
                    .sharing_model
                    .clone()
                    .unwrap_or_else(|| SHARING_MODEL_ACCOUNT.to_string()),
                ancestor_arns,
                created_time: prior
                    .as_ref()
                    .map(|record| record.created_time)
                    .unwrap_or_else(|| now_timestamp(plan.now)),
                last_updated_time: now_timestamp(plan.now),
                permissions: imported.permissions.clone(),
                tags: imported.tags.clone(),
            },
        );
        Ok(AssetBundleImportUndo::Folder(
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Import one dashboard: the definition the bundle carried, published as the dashboard's
    /// version — its initial one where the account holds no such dashboard, the next one
    /// where it does.
    fn import_dashboard(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        entry: &AssetBundleImportEntry,
        imported: &ImportedAsset<'_>,
        definition: &Dashboard,
        version_definition: Option<&DashboardVersionDefinition>,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let kind = ImportedKind::Dashboard;
        let arn = dashboard_arn(plan.region, plan.aws_account_id, imported.id);
        let name = imported.required_name(&entry.path, kind, &arn)?;
        let key = (plan.aws_account_id.to_string(), imported.id.to_string());
        let prior = self.dashboards.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.dashboard_count(plan.aws_account_id),
                self.dashboards.len(),
                MAX_DASHBOARDS_PER_ACCOUNT,
                MAX_DASHBOARDS,
            )
        {
            return Err(account_full_error(&arn, kind, MAX_DASHBOARDS_PER_ACCOUNT));
        }

        let stated_version = definition.version.as_ref();
        let version_number = prior
            .as_ref()
            .and_then(|record| record.latest_version())
            .map(|version| version.version_number + 1)
            .unwrap_or(DASHBOARD_INITIAL_VERSION_NUMBER);
        let imported_version = DashboardVersionRecord {
            version_number,
            arn: dashboard_version_arn(
                plan.region,
                plan.aws_account_id,
                imported.id,
                version_number,
            ),
            created_time: now_timestamp(plan.now),
            description: stated_version.and_then(|version| version.description.clone()),
            theme_arn: stated_version.and_then(|version| version.theme_arn.clone()),
            definition: version_definition.cloned(),
            // A bundle carries the dashboard's own definition rather than the template it
            // may once have been copied from, and nothing in it states the publishing
            // options or the parameter overrides a write of this service takes.
            source_entity: None,
            publish_options: None,
            parameters: None,
            creation_settles_at: plan.settles_at,
        };
        let mut versions = prior
            .as_ref()
            .map(|record| record.versions.clone())
            .unwrap_or_default();
        // Bounded for the same reason a theme's history is.
        if versions.len() >= MAX_IMPORTED_ASSET_VERSIONS {
            return Err(version_history_full_error(&arn, kind));
        }
        versions.push(imported_version);

        self.dashboards.insert(
            key,
            DashboardRecord {
                arn,
                dashboard_id: imported.id.to_string(),
                name,
                created_time: prior
                    .as_ref()
                    .map(|record| record.created_time)
                    .unwrap_or_else(|| now_timestamp(plan.now)),
                last_updated_time: now_timestamp(plan.now),
                // The import publishes the version it writes, as a create does, so the
                // dashboard has a published version from this instant on.
                last_published_time: now_timestamp(plan.now),
                published_version_number: version_number,
                versions,
                permissions: imported.permissions.clone(),
                link_sharing_permissions: plan
                    .override_link_sharing_for(imported.stated_id)
                    .or_else(|| {
                        prior
                            .as_ref()
                            .map(|record| record.link_sharing_permissions.clone())
                    })
                    .unwrap_or_default(),
                link_entities: definition.link_entities.clone().unwrap_or_default(),
                tags: imported.tags.clone(),
                folder_arns: entry.folder_arns.clone(),
            },
        );
        Ok(AssetBundleImportUndo::Dashboard(
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Import one refresh schedule, onto the data set it refreshes: that data set has to be
    /// one this account holds — the one the same bundle imported among them, since a data set
    /// is imported before any schedule.
    fn import_refresh_schedule(
        &mut self,
        plan: &AssetBundleImportPlan<'_>,
        imported: &ImportedAsset<'_>,
        definition: &RefreshSchedule,
        stated_data_set_id: &str,
    ) -> Result<AssetBundleImportUndo, AssetBundleImportJobError> {
        let data_set_id = format!("{}{stated_data_set_id}", plan.id_prefix());
        let arn = refresh_schedule_arn(
            plan.region,
            plan.aws_account_id,
            &data_set_id,
            imported.id,
        );
        if !self
            .data_sets
            .contains_key(&(plan.aws_account_id.to_string(), data_set_id.clone()))
        {
            return Err(import_error(
                Some(arn),
                ASSET_BUNDLE_IMPORT_ERROR_RESOURCE_NOT_FOUND,
                data_set_not_found_message(plan.region, plan.aws_account_id, &data_set_id),
            ));
        }

        let key = (
            plan.aws_account_id.to_string(),
            data_set_id.clone(),
            imported.id.to_string(),
        );
        let prior = self.refresh_schedules.get(&key).cloned();
        if prior.is_none()
            && !self.room_for(
                self.refresh_schedules_in(plan.aws_account_id, &data_set_id).len(),
                self.refresh_schedules.len(),
                MAX_REFRESH_SCHEDULES_PER_DATA_SET,
                MAX_REFRESH_SCHEDULES,
            )
        {
            return Err(import_error(
                Some(arn),
                ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
                refresh_schedule_limit_message(
                    plan.region,
                    plan.aws_account_id,
                    &data_set_id,
                    MAX_REFRESH_SCHEDULES_PER_DATA_SET,
                ),
            ));
        }

        self.refresh_schedules.insert(
            key,
            RefreshScheduleRecord {
                arn,
                schedule_id: imported.id.to_string(),
                schedule_frequency: definition.schedule_frequency.clone(),
                start_after_date_time: plan
                    .refresh_schedule_override(stated_data_set_id, imported.stated_id)
                    .and_then(|overrides| overrides.start_after_date_time)
                    .or(definition.start_after_date_time),
                refresh_type: definition.refresh_type.clone(),
            },
        );
        Ok(AssetBundleImportUndo::RefreshSchedule(
            data_set_id,
            imported.id.to_string(),
            prior.map(Box::new),
        ))
    }

    /// Whether this store has room for one more asset of a kind: inside the account's own
    /// allowance and inside the process bound on that kind of record.
    fn room_for(
        &self,
        in_account: usize,
        in_store: usize,
        per_account: usize,
        in_process: usize,
    ) -> bool {
        in_account < per_account && in_store < in_process
    }
}

/// What every imported asset carries whichever kind it is: the id the bundle stated, the id
/// it is written under, and the name, grants and tags in force for it.
struct ImportedAsset<'a> {
    /// The id the BUNDLE stated, which an override entry names the asset by.
    stated_id: &'a str,
    /// The id the asset is written under: the stated one, under this job's prefix.
    id: &'a str,
    name: Option<String>,
    permissions: Vec<ResourcePermission>,
    tags: Vec<Tag>,
}

impl ImportedAsset<'_> {
    /// The name of an asset whose record requires one, or the error of a definition that
    /// states none.
    fn required_name(
        &self,
        path: &str,
        kind: ImportedKind,
        arn: &str,
    ) -> Result<String, AssetBundleImportJobError> {
        self.name.clone().ok_or_else(|| {
            let mut error = missing_member_error(path, kind, "Name");
            error.arn = Some(arn.to_string());
            error
        })
    }
}

/// The error an import reports for an account that already holds every asset of a kind it
/// may: the resource the import would have written, and the allowance that is used up —
/// worded as the create of that kind of asset words it.
fn account_full_error(arn: &str, kind: ImportedKind, max: usize) -> AssetBundleImportJobError {
    import_error(
        Some(arn.to_string()),
        ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
        format!(
            "The account already holds the maximum of {max} {} resources.",
            kind.as_str()
        ),
    )
}

/// The error an import reports for an asset whose version history already holds every
/// version it may: the asset the import would have appended to, and the allowance that is
/// used up.
fn version_history_full_error(arn: &str, kind: ImportedKind) -> AssetBundleImportJobError {
    import_error(
        Some(arn.to_string()),
        ASSET_BUNDLE_IMPORT_ERROR_LIMIT_EXCEEDED,
        format!(
            "The {} {arn} already holds the maximum of {MAX_IMPORTED_ASSET_VERSIONS} versions.",
            kind.as_str()
        ),
    )
}
