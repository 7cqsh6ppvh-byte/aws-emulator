// SPDX-License-Identifier: CC0-1.0

//! The bundle an export job assembles: the asset definitions it carries, and the two
//! formats it may be written in.
//!
//! What a bundle holds is read out of the very records this store keeps for the ARNs the job
//! was given — a dashboard's version and definition, a data set's tables, a data source's
//! parameters, a theme's configuration, a folder, a refresh schedule — so a downloaded
//! bundle states what a read of each of those resources reports. Every definition is
//! rendered through the MODELLED shape's own schema ([`shape_json`]), so a member a bundle
//! states is named and typed exactly as this service's model declares it and no hand-written
//! renderer can drift from it.
//!
//! The two formats the model declares are written the way they are named:
//!
//! * `QUICKSIGHT_JSON` is the asset bundle itself — an archive holding one JSON definition
//!   per exported asset, under the segment that asset's ARN names its kind by, beside a
//!   manifest stating what the job was asked for and what the archive holds.
//! * `CLOUDFORMATION_JSON` is one CloudFormation template: each asset becomes an
//!   `AWS::QuickSight::<kind>` resource, and the override property configuration the request
//!   carried is what turns a property into a template PARAMETER — the model documents that
//!   configuration as generating "CloudFormation parameters to override the existing resource
//!   property values when the resource is exported to a new CloudFormation template".
//!
//! Both are assembled by the call that records the job, so the bundle is a snapshot of the
//! store as of that instant.
//!
//! ## What it costs
//!
//! The assembly reads the store, so it runs under that store's guard: a bundle assembled
//! across two guards would not be the snapshot it claims to be. What it may read is bounded
//! before it starts — the selection stops at [`MAX_ASSET_BUNDLE_RESOURCES`], and the request's
//! own list at the 100 entries the model admits — so the work one job does is bounded by that
//! count and the assets it reaches, not by the request. Nothing here awaits, so the guard is
//! held for synchronous work only.

use std::io::Write as _;

use ::aws_smithy_schema::codec::{Codec, FinishSerializer};
use ::aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::json::JsonCodec;
use ::serde_json::{json, Map, Value};

use super::*;
use crate::ops::types::{
    AssetBundleCloudFormationOverridePropertyConfiguration, AssetBundleExportJobError, Dashboard,
    DashboardVersionDefinition,
};

/// The schema version an asset bundle's manifest states. The bundle's layout is this
/// emulator's own, so it travels with the version of that layout rather than with a
/// QuickSight release.
const ASSET_BUNDLE_SCHEMA_VERSION: &str = "1.0";

/// The path the manifest of an asset bundle archive sits at.
const ASSET_BUNDLE_MANIFEST_PATH: &str = "manifest.json";

/// The format version every CloudFormation template states.
const CLOUD_FORMATION_TEMPLATE_VERSION: &str = "2010-09-09";

/// The CloudFormation parameter a prefix for every exported resource id is requested
/// through — what `PrefixForAllResources` asks for.
const RESOURCE_ID_PREFIX_PARAMETER: &str = "ResourceIdPrefix";

/// What an export job assembled: the bundle its download hands out, and what it could not
/// export.
#[derive(Debug, Clone)]
pub struct AssembledAssetBundle {
    /// The bundle, empty for a job that collected any error: a failed job has nothing to
    /// download.
    pub bundle: ::bytes::Bytes,
    pub errors: Vec<AssetBundleExportJobError>,
}

/// One asset as a bundle carries it: its address, what it is, the modelled members of the
/// stored record, and the three optional parts a job may have asked to travel with it.
#[derive(Debug, Clone)]
struct AssetBundleEntry {
    arn: String,
    asset: AssetBundleAsset,
    /// The asset's own modelled members, rendered through its shape's schema.
    definition: Map<String, Value>,
    /// The grants on the asset — empty unless the job asked for them.
    permissions: Vec<ResourcePermission>,
    /// The asset's tags — empty unless the job asked for them.
    tags: Vec<Tag>,
    /// The ARNs of the folders the asset is a member of — empty unless the job asked for
    /// them.
    folder_arns: Vec<String>,
}

impl ComAmazonawsQuicksightQuicksight20180401State {
    /// The bundle one export job hands out, and the errors it collected.
    ///
    /// A job that could not resolve an ARN it was given carries no bundle at all: the model
    /// makes `FAILED` a terminal status with `Errors` beside it and no `DownloadUrl`, so a
    /// partial bundle is not an outcome this reports.
    pub fn assemble_asset_bundle(&self, plan: &AssetBundleExportPlan<'_>) -> AssembledAssetBundle {
        let (selected, mut errors) = self.asset_bundle_selection(plan);
        if !errors.is_empty() {
            return AssembledAssetBundle {
                bundle: ::bytes::Bytes::new(),
                errors,
            };
        }

        let entries: Vec<AssetBundleEntry> = selected
            .iter()
            .filter_map(|(arn, asset)| self.asset_bundle_entry(plan, arn, asset))
            .collect();
        if entries.len() != selected.len() {
            // Unreachable while the selection and the rendering read the same store under
            // the same guard; a bundle short of an asset the job selected is reported as a
            // failure rather than handed out as a complete one.
            errors.push(unwritable_bundle_error());
            return AssembledAssetBundle {
                bundle: ::bytes::Bytes::new(),
                errors,
            };
        }

        let written = if plan.export_format == ASSET_BUNDLE_EXPORT_FORMAT_CLOUDFORMATION_JSON {
            render(&cloud_formation_template(plan, &entries)).map(::bytes::Bytes::from)
        } else {
            asset_bundle_archive(plan, &entries)
        };
        match written {
            Some(bundle) => AssembledAssetBundle { bundle, errors },
            None => {
                // Reached only if a definition cannot be written at all, which no stored
                // record produces; the job reports it rather than announcing a bundle it
                // does not hold.
                errors.push(unwritable_bundle_error());
                AssembledAssetBundle {
                    bundle: ::bytes::Bytes::new(),
                    errors,
                }
            }
        }
    }

    /// One exported asset, read off the record this store holds for it, or `None` when it
    /// holds none — which the selection has already ruled out.
    fn asset_bundle_entry(
        &self,
        plan: &AssetBundleExportPlan<'_>,
        arn: &str,
        asset: &AssetBundleAsset,
    ) -> Option<AssetBundleEntry> {
        let definition = self.asset_bundle_definition(plan, asset)?;
        Some(AssetBundleEntry {
            arn: arn.to_string(),
            asset: asset.clone(),
            definition,
            permissions: if plan.include_permissions {
                self.asset_bundle_permissions(plan.aws_account_id, asset)
            } else {
                Vec::new()
            },
            tags: if plan.include_tags {
                self.asset_bundle_tags(plan.aws_account_id, asset)
            } else {
                Vec::new()
            },
            folder_arns: if plan.include_folder_memberships {
                self.asset_bundle_folder_memberships(plan.aws_account_id, arn)
            } else {
                Vec::new()
            },
        })
    }

    /// The modelled members of the asset `asset` names, rendered through its own shape's
    /// schema — the definition a read of that asset reports.
    ///
    /// A dashboard carries the `Definition` of the version being exported beside those
    /// members: that definition is what the dashboard IS, so a bundle without it would
    /// describe the dashboard rather than export it.
    fn asset_bundle_definition(
        &self,
        plan: &AssetBundleExportPlan<'_>,
        asset: &AssetBundleAsset,
    ) -> Option<Map<String, Value>> {
        let account = plan.aws_account_id;
        match asset {
            AssetBundleAsset::Dashboard(id) => {
                let record = self.dashboard(account, id)?;
                let version = record.published_version()?;
                let mut definition = members_of(shape_json(
                    &Dashboard::SCHEMA,
                    &record.to_dashboard(version, plan.now),
                ))?;
                if let Some(version_definition) = &version.definition {
                    definition.insert(
                        DASHBOARD_DEFINITION_MEMBER.to_string(),
                        shape_json(&DashboardVersionDefinition::SCHEMA, version_definition),
                    );
                }
                Some(definition)
            }
            AssetBundleAsset::DataSet(id) => {
                let record = self.data_sets.get(&(account.to_string(), id.clone()))?;
                members_of(shape_json(&DataSet::SCHEMA, &record.to_data_set()))
            }
            AssetBundleAsset::DataSource(id) => {
                let record = self.data_sources.get(&(account.to_string(), id.clone()))?;
                members_of(shape_json(
                    &ReportedDataSource::SCHEMA,
                    &record.to_data_source(plan.now),
                ))
            }
            AssetBundleAsset::Folder(id) => {
                let record = self.folder(account, id)?;
                members_of(shape_json(&Folder::SCHEMA, &record.to_folder()))
            }
            AssetBundleAsset::RefreshSchedule {
                data_set_id,
                schedule_id,
            } => {
                let record = self.refresh_schedule(account, data_set_id, schedule_id)?;
                let mut definition =
                    members_of(shape_json(&RefreshSchedule::SCHEMA, &record.to_refresh_schedule()))?;
                // A refresh schedule is a child of the data set it refreshes, and nothing
                // in the modelled shape names that data set, so the bundle states it: an
                // import of the schedule has to know what it refreshes.
                definition.insert(DATA_SET_ID_MEMBER.to_string(), json!(data_set_id));
                Some(definition)
            }
            AssetBundleAsset::Theme(id) => {
                let record = self.themes.get(&(account.to_string(), id.clone()))?;
                let version = record.latest_version()?;
                members_of(shape_json(
                    &Theme::SCHEMA,
                    &record.to_theme(version, plan.now),
                ))
            }
            // The selection reaches neither kind, because this store holds neither.
            AssetBundleAsset::Analysis(_) | AssetBundleAsset::VpcConnection(_) => None,
        }
    }

    /// The grants on the asset `asset` names: the permission list the stored record holds.
    ///
    /// A refresh schedule has none — nothing grants on one, and the model declares no
    /// permission read for it — and neither do the kinds this store does not hold.
    fn asset_bundle_permissions(
        &self,
        aws_account_id: &str,
        asset: &AssetBundleAsset,
    ) -> Vec<ResourcePermission> {
        match asset {
            AssetBundleAsset::Dashboard(id) => self
                .dashboard(aws_account_id, id)
                .map(|record| record.permissions.clone()),
            AssetBundleAsset::DataSet(id) => self
                .data_sets
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.permissions.clone()),
            AssetBundleAsset::DataSource(id) => self
                .data_sources
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.permissions.clone()),
            AssetBundleAsset::Folder(id) => self
                .folder(aws_account_id, id)
                .map(|record| record.permissions.clone()),
            AssetBundleAsset::Theme(id) => self
                .themes
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.permissions.clone()),
            AssetBundleAsset::Analysis(_)
            | AssetBundleAsset::RefreshSchedule { .. }
            | AssetBundleAsset::VpcConnection(_) => None,
        }
        .unwrap_or_default()
    }

    /// The tags on the asset `asset` names, read the same way its grants are.
    fn asset_bundle_tags(&self, aws_account_id: &str, asset: &AssetBundleAsset) -> Vec<Tag> {
        match asset {
            AssetBundleAsset::Dashboard(id) => self
                .dashboard(aws_account_id, id)
                .map(|record| record.tags.clone()),
            AssetBundleAsset::DataSet(id) => self
                .data_sets
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.tags.clone()),
            AssetBundleAsset::DataSource(id) => self
                .data_sources
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.tags.clone()),
            AssetBundleAsset::Folder(id) => self
                .folder(aws_account_id, id)
                .map(|record| record.tags.clone()),
            AssetBundleAsset::Theme(id) => self
                .themes
                .get(&(aws_account_id.to_string(), id.clone()))
                .map(|record| record.tags.clone()),
            AssetBundleAsset::Analysis(_)
            | AssetBundleAsset::RefreshSchedule { .. }
            | AssetBundleAsset::VpcConnection(_) => None,
        }
        .unwrap_or_default()
    }
}

/// The member a dashboard's exported definition travels in, as `DescribeDashboardDefinition`
/// names it.
const DASHBOARD_DEFINITION_MEMBER: &str = "Definition";

/// The member the grants on an exported asset travel in, as every create and permission
/// read of this service names it.
const PERMISSIONS_MEMBER: &str = "Permissions";

/// The member the tags on an exported asset travel in, named the same way.
const TAGS_MEMBER: &str = "Tags";

/// The member the folders an exported asset is a member of travel in, as the creates that
/// place an asset in a folder name it.
const FOLDER_ARNS_MEMBER: &str = "FolderArns";

/// The member an exported asset's own address travels in.
const ARN_MEMBER: &str = "Arn";

/// The `Type` of an export job error about a bundle that could not be written at all.
const ASSET_BUNDLE_EXPORT_ERROR_UNWRITABLE: &str = "InternalFailure";

/// The error a job reports when its bundle could not be assembled: one entry naming no
/// resource, because what failed is the bundle rather than any asset in it.
fn unwritable_bundle_error() -> AssetBundleExportJobError {
    AssetBundleExportJobError {
        arn: None,
        r#type: Some(ASSET_BUNDLE_EXPORT_ERROR_UNWRITABLE.to_string()),
        message: Some("The asset bundle could not be written".to_string()),
    }
}

/// One asset's definition file: its address, its definition under the member naming its
/// kind, and whichever of the optional parts the job asked to travel with it.
fn asset_bundle_document(entry: &AssetBundleEntry) -> Value {
    let mut document = Map::new();
    document.insert(ARN_MEMBER.to_string(), json!(entry.arn));
    document.insert(
        entry.asset.kind().to_string(),
        Value::Object(entry.definition.clone()),
    );
    insert_optional_parts(&mut document, entry);
    Value::Object(document)
}

/// Write the three optional parts of an exported asset into `into`, each only when the job
/// asked for it and the asset has any: an asset that holds none states none, the way an
/// absent member is absent on the wire.
fn insert_optional_parts(into: &mut Map<String, Value>, entry: &AssetBundleEntry) {
    if !entry.permissions.is_empty() {
        into.insert(
            PERMISSIONS_MEMBER.to_string(),
            list_json(&ResourcePermission::SCHEMA, &entry.permissions),
        );
    }
    if !entry.tags.is_empty() {
        into.insert(TAGS_MEMBER.to_string(), list_json(&Tag::SCHEMA, &entry.tags));
    }
    if !entry.folder_arns.is_empty() {
        into.insert(FOLDER_ARNS_MEMBER.to_string(), json!(entry.folder_arns));
    }
}

/// The manifest of an asset bundle archive: what the job was asked for, and what the
/// archive holds — one entry per exported asset, with its address and the path its
/// definition sits at.
fn asset_bundle_manifest(plan: &AssetBundleExportPlan<'_>, entries: &[AssetBundleEntry]) -> Value {
    json!({
        "SchemaVersion": ASSET_BUNDLE_SCHEMA_VERSION,
        "AwsAccountId": plan.aws_account_id,
        "ExportFormat": plan.export_format,
        "ResourceArns": plan.resource_arns,
        "IncludeAllDependencies": plan.include_all_dependencies,
        "IncludePermissions": plan.include_permissions,
        "IncludeTags": plan.include_tags,
        "IncludeFolderMemberships": plan.include_folder_memberships,
        "IncludeFolderMembers": plan.include_folder_members,
        "Resources": entries
            .iter()
            .map(|entry| json!({
                "Arn": entry.arn,
                "Type": entry.asset.kind(),
                "Path": asset_bundle_entry_path(entry),
            }))
            .collect::<Vec<Value>>(),
    })
}

/// The path one asset's definition sits at inside the archive: the segment its kind is
/// named by, and the id it is held under.
///
/// Both parts are fixed grammars rather than free text: the segment is one of this module's
/// own constants, and the id reached an export only through
/// [`is_asset_resource_id`], which admits no separator and no dot — so an archive entry is
/// always one name under one directory, whatever ARN the request carried.
fn asset_bundle_entry_path(entry: &AssetBundleEntry) -> String {
    format!(
        "{}/{}.json",
        entry.asset.bundle_segment(),
        entry.asset.resource_id()
    )
}

/// The asset bundle archive: the manifest, then one definition file per exported asset.
fn asset_bundle_archive(
    plan: &AssetBundleExportPlan<'_>,
    entries: &[AssetBundleEntry],
) -> Option<::bytes::Bytes> {
    let mut files: Vec<(String, Vec<u8>)> = vec![(
        ASSET_BUNDLE_MANIFEST_PATH.to_string(),
        render(&asset_bundle_manifest(plan, entries))?,
    )];
    for entry in entries {
        files.push((
            asset_bundle_entry_path(entry),
            render(&asset_bundle_document(entry))?,
        ));
    }
    write_asset_bundle_archive(&files)
}

/// The archive form an asset bundle has: one file per entry, at the path that entry is held
/// at.
///
/// Every entry's timestamp is fixed rather than read off the clock, so one job's bundle is
/// the same bytes however often it is downloaded.
///
/// Public because the archive form is ONE concern of this service: an export writes a bundle
/// through this, and an import reads one back
/// ([`super::asset_bundle_import_apply::read_asset_bundle`]).
pub fn write_asset_bundle_archive(files: &[(String, Vec<u8>)]) -> Option<::bytes::Bytes> {
    let mut archive = ::zip::ZipWriter::new(::std::io::Cursor::new(Vec::new()));
    let options =
        ::zip::write::SimpleFileOptions::default().last_modified_time(::zip::DateTime::default());
    for (path, document) in files {
        archive.start_file(path, options).ok()?;
        archive.write_all(document).ok()?;
    }
    archive
        .finish()
        .ok()
        .map(|written| ::bytes::Bytes::from(written.into_inner()))
}

/// The CloudFormation template one export job is written as: one
/// `AWS::QuickSight::<kind>` resource per exported asset, and one parameter per property
/// the request asked to be parameterized.
///
/// A parameter's current value becomes its `Default`, so a template applied unchanged
/// recreates what was exported, and the property it stands for becomes a reference to it —
/// which is what "generate CloudFormation parameters to override the existing resource
/// property values" means. `PrefixForAllResources` is the same rule applied to every
/// asset's own id at once.
fn cloud_formation_template(
    plan: &AssetBundleExportPlan<'_>,
    entries: &[AssetBundleEntry],
) -> Value {
    let overridden = overridden_properties(plan.overrides);
    let prefix_all = plan
        .overrides
        .and_then(|config| config.resource_id_override_configuration.as_ref())
        .is_some_and(|configuration| configuration.prefix_for_all_resources);

    let mut parameters = Map::new();
    if prefix_all {
        parameters.insert(
            RESOURCE_ID_PREFIX_PARAMETER.to_string(),
            json!({ "Type": "String", "Default": "" }),
        );
    }

    let mut resources = Map::new();
    for entry in entries {
        let logical_id = logical_resource_id(entry, &resources);
        let mut properties = entry.definition.clone();
        // Every QuickSight resource is created inside one account, and the modelled shapes
        // a definition is read from carry no member for it, so the template states it.
        properties.insert(
            AWS_ACCOUNT_ID_MEMBER.to_string(),
            json!(plan.aws_account_id),
        );
        insert_optional_parts(&mut properties, entry);

        if prefix_all {
            let member = entry.asset.id_member();
            if let Some(Value::String(resource_id)) = properties.get(member) {
                let referenced = format!("${{{RESOURCE_ID_PREFIX_PARAMETER}}}{resource_id}");
                properties.insert(member.to_string(), json!({ "Fn::Sub": referenced }));
            }
        }

        for property in overridden.get(&entry.arn).into_iter().flatten() {
            let parameter = format!("{logical_id}{property}");
            parameters.insert(
                parameter.clone(),
                parameter_declaration(properties.get(property.as_str())),
            );
            properties.insert(property.clone(), json!({ "Ref": parameter }));
        }

        resources.insert(
            logical_id,
            json!({
                "Type": format!("AWS::QuickSight::{}", entry.asset.kind()),
                "Properties": Value::Object(properties),
            }),
        );
    }

    json!({
        "AWSTemplateFormatVersion": CLOUD_FORMATION_TEMPLATE_VERSION,
        "Parameters": Value::Object(parameters),
        "Resources": Value::Object(resources),
    })
}

/// The member every QuickSight resource names its owning account in.
const AWS_ACCOUNT_ID_MEMBER: &str = "AwsAccountId";

/// One parameter's declaration: a string parameter, defaulting to the value the exported
/// resource holds for the property it stands for.
///
/// CloudFormation parameters carry string values, so a property that is not a string is
/// defaulted to how it reads — and a property the exported resource does not hold gets no
/// default at all rather than an invented one.
fn parameter_declaration(current: Option<&Value>) -> Value {
    let default = match current {
        Some(Value::String(value)) => Some(value.clone()),
        Some(Value::Bool(value)) => Some(value.to_string()),
        Some(Value::Number(value)) => Some(value.to_string()),
        _ => None,
    };
    match default {
        Some(default) => json!({ "Type": "String", "Default": default }),
        None => json!({ "Type": "String" }),
    }
}

/// The logical id one exported asset is written under: its kind and its own id, with
/// everything CloudFormation does not admit in a logical id dropped (they are
/// alphanumeric).
///
/// Two assets can sanitize to the same name — two ids differing only in a separator — and a
/// template may hold one resource per logical id, so a name already taken is suffixed with
/// the first ordinal that is free: a resource is never written over another.
fn logical_resource_id(entry: &AssetBundleEntry, taken: &Map<String, Value>) -> String {
    let sanitized: String = entry
        .asset
        .resource_id()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let candidate = format!("{}{sanitized}", entry.asset.kind());
    if !taken.contains_key(&candidate) {
        return candidate;
    }
    (1..)
        .map(|ordinal| format!("{candidate}{ordinal}"))
        .find(|next| !taken.contains_key(next))
        .unwrap_or(candidate)
}

/// The properties the request asked to be parameterized, by the ARN of the resource they
/// belong to.
///
/// The model declares one override list per kind of asset, each entry naming the resource by
/// its ARN and the properties to generate variables for, so the lists are read into one map
/// keyed by that ARN: which kind of asset an override was declared under adds nothing the
/// ARN does not already say.
fn overridden_properties(
    config: Option<&AssetBundleCloudFormationOverridePropertyConfiguration>,
) -> HashMap<String, Vec<String>> {
    let mut overridden: HashMap<String, Vec<String>> = HashMap::new();
    let Some(config) = config else {
        return overridden;
    };
    macro_rules! collect {
        ($($list:expr),+ $(,)?) => {
            $(for entry in $list.iter().flatten() {
                overridden
                    .entry(entry.arn.clone())
                    .or_default()
                    .extend(entry.properties.iter().cloned());
            })+
        };
    }
    collect!(
        config.analyses,
        config.dashboards,
        config.data_sets,
        config.data_sources,
        config.folders,
        config.refresh_schedules,
        config.themes,
        config.topics_v2,
        config.vpc_connections,
    );
    overridden
}

/// One modelled shape as the JSON a bundle carries it as.
///
/// The shape's OWN schema renders it, so every member a definition states is named and
/// typed exactly as this service's model declares it, and a shape nobody wrote a renderer
/// for cannot drift from the model.
fn shape_json(schema: &Schema, value: &dyn SerializableStruct) -> Value {
    let mut serializer = JsonCodec::rest_json().create_serializer();
    if serializer.write_struct(schema, value).is_err() {
        return Value::Null;
    }
    ::serde_json::from_slice(&serializer.finish()).unwrap_or(Value::Null)
}

/// A list of modelled shapes as the JSON array a bundle carries it as.
fn list_json<S: SerializableStruct>(schema: &Schema, values: &[S]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|value| shape_json(schema, value))
            .collect(),
    )
}

/// The members of a rendered shape, or `None` when it rendered as anything but a structure —
/// which a modelled structure never does.
fn members_of(rendered: Value) -> Option<Map<String, Value>> {
    match rendered {
        Value::Object(members) => Some(members),
        _ => None,
    }
}

/// One document as the bytes a bundle carries, or `None` when it cannot be written.
fn render(document: &Value) -> Option<Vec<u8>> {
    ::serde_json::to_vec(document).ok()
}
