// SPDX-License-Identifier: CC0-1.0

//! What a read REPORTS about a profile entry, computed from the catalog and the owning
//! profile rather than copied into the entry when it was created.
//!
//! Five members of a `ProfileEntrySummary` are not the entry's own data: its extension's
//! display name, the extension's `latestVersion`, the `resolvedVersion` its version policy
//! selects, the `inherited` defaults of its profile, and the `effectiveSettings` that
//! result from its settings and the extension's declared defaults. Each is derived HERE,
//! once, so `CreateProfileEntry` and `GetProfileEntry` cannot answer differently and
//! nothing an entry reports can drift from the catalog it references.

use std::collections::HashMap;

use crate::ops::types::*;

use super::{
    semantic_error, Extension, ExtensionVersion, Profile, ProfileEntry, PROBLEM_UNKNOWN_SETTING,
};

/// Everything a read reports about one profile: its stored members, plus the `entryCount`
/// derived from the entries it holds.
///
/// One struct for every profile-shaped output the service has (`CreateProfile`,
/// `GetProfile`, and the `ProfileSummary` of a listing), each of which copies the members
/// its own output shape declares out of it.
#[derive(Debug, Clone)]
pub struct ProfileView {
    /// The profile's service-generated id.
    pub id: String,
    /// The profile's name.
    pub name: String,
    /// The profile's ARN.
    pub arn: String,
    /// "The number of entries in this profile."
    pub entry_count: i32,
    /// When the profile was created.
    pub created_at: ::aws_smithy_types::DateTime,
    /// When the profile was last updated.
    pub updated_at: ::aws_smithy_types::DateTime,
    /// The profile's description.
    pub description: Option<String>,
    /// "Default values used by the extensions in this profile."
    pub extension_defaults: Option<ExtensionDefaults>,
}

impl ProfileView {
    /// This view as the `ProfileSummary` a listing reports: the members that shape
    /// declares, and no others.
    pub fn summary(&self) -> ProfileSummary {
        ProfileSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            arn: self.arn.clone(),
            entry_count: self.entry_count,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// What a read reports about `profile`.
pub fn profile_view(profile: &Profile) -> ProfileView {
    ProfileView {
        id: profile.id.clone(),
        name: profile.name.clone(),
        arn: profile.arn.clone(),
        entry_count: profile.entry_count(),
        created_at: super::timestamp(profile.created_at_millis),
        updated_at: super::timestamp(profile.updated_at_millis),
        description: profile.description.clone(),
        extension_defaults: profile.extension_defaults.clone(),
    }
}

/// Everything a read reports about one profile entry: the entry's stored members, and the
/// members derived from its extension and its profile.
///
/// One struct for every entry-shaped output the service has (`CreateProfileEntry`,
/// `GetProfileEntry`, and the `ProfileEntrySummary` of a listing), each of which copies
/// the members its own output shape declares out of it.
#[derive(Debug, Clone)]
pub struct ProfileEntryView {
    /// The entry's service-generated id.
    pub id: String,
    /// The entry's name, unique within its profile.
    pub name: String,
    /// The entry's ARN.
    pub arn: String,
    /// The id of the profile this entry belongs to.
    pub profile_id: String,
    /// The name of the profile this entry belongs to.
    pub profile_name: String,
    /// The `ExtensionId` this entry references.
    pub extension_id: String,
    /// "The display name of the extension this entry references", from the catalog.
    pub extension_display_name: String,
    /// The entry's stored version policy.
    pub version_policy: Option<VersionPolicy>,
    /// "The extension version the entry's version policy selects, which the Cloud
    /// Extensions Runtime runs."
    pub resolved_version: Option<String>,
    /// "The extension's latest released version, whether or not the entry's version policy
    /// selects it."
    pub latest_version: Option<String>,
    /// When the entry was created.
    pub created_at: ::aws_smithy_types::DateTime,
    /// When the entry was last updated.
    pub updated_at: ::aws_smithy_types::DateTime,
    /// "The IAM role an extension assumes when calling AWS services": the entry's own
    /// role, or the profile's default where the entry sets none.
    pub execution_role: Option<String>,
    /// The entry's description.
    pub description: Option<String>,
    /// "The setting values to use for this extension, including any applied default
    /// values."
    pub effective_settings: Option<::aws_smithy_types::Document>,
    /// "A map of capability paths to their approved specifications", read from the
    /// resolved version's declared configuration.
    pub approved_capabilities: Option<HashMap<String, CapabilityDefinition>>,
    /// "The profile's extension defaults."
    pub inherited: Option<ExtensionDefaults>,
    /// The entry's per-interface options.
    pub interfaces: Option<HashMap<String, InterfaceOptions>>,
}

impl ProfileEntryView {
    /// This view as the `ProfileEntrySummary` a listing reports: the members that shape
    /// declares, and no others.
    pub fn summary(&self) -> ProfileEntrySummary {
        ProfileEntrySummary {
            id: self.id.clone(),
            name: self.name.clone(),
            arn: self.arn.clone(),
            profile_id: self.profile_id.clone(),
            profile_name: self.profile_name.clone(),
            extension_id: self.extension_id.clone(),
            extension_display_name: self.extension_display_name.clone(),
            version_policy: self.version_policy.clone(),
            resolved_version: self.resolved_version.clone(),
            latest_version: self.latest_version.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// What a read reports about `entry`, with `extension` the catalog entry it references and
/// `profile` the profile that owns it.
///
/// `extension` is an `Option` because this is a READ: it reports what the store holds, and
/// an entry whose extension the catalog no longer publishes still has to be reportable —
/// the members derived from the catalog are then absent rather than invented. (Nothing can
/// create such an entry: `CreateProfileEntry` resolves the extension first.)
pub fn entry_view(
    profile: &Profile,
    entry: &ProfileEntry,
    extension: Option<&Extension>,
) -> ProfileEntryView {
    let latest = extension.and_then(Extension::latest);
    let resolved = extension.and_then(|extension| resolved_version(extension, entry));
    let inherited = profile.extension_defaults.clone();
    ProfileEntryView {
        id: entry.id.clone(),
        name: entry.name.clone(),
        arn: entry.arn.clone(),
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        extension_id: entry.extension_id.clone(),
        extension_display_name: extension
            .map(|extension| extension.display_name.clone())
            .unwrap_or_default(),
        version_policy: entry.version_policy.clone(),
        resolved_version: resolved.map(|release| release.version.clone()),
        latest_version: latest.map(|release| release.version.clone()),
        created_at: super::timestamp(entry.created_at_millis),
        updated_at: super::timestamp(entry.updated_at_millis),
        // An option set on the entry overrides the profile's default for it, which is what
        // "These can be overridden at the profile entry level" (`extensionDefaults`) says:
        // the role in force is the entry's own, or the profile's where the entry sets none.
        execution_role: entry.execution_role.clone().or_else(|| {
            inherited
                .as_ref()
                .and_then(|defaults| defaults.execution_role.clone())
                .filter(|role| !role.is_empty())
        }),
        description: entry.description.clone(),
        effective_settings: resolved
            .map_or_else(|| entry.settings.clone(), |release| {
                effective_settings(release, entry.settings.as_ref())
            }),
        approved_capabilities: resolved.map(|release| {
            entry
                .approved
                .iter()
                .filter_map(|path| {
                    release
                        .capability_at(path)
                        .map(|definition| (path.clone(), definition.clone()))
                })
                .collect()
        }),
        inherited,
        interfaces: match entry.interfaces.is_empty() {
            true => None,
            false => Some(
                entry
                    .interfaces
                    .iter()
                    .map(|(id, options)| (id.clone(), options.clone()))
                    .collect(),
            ),
        },
    }
}

/// The release `entry`'s version policy selects out of `extension`, or `None` when the
/// policy selects no released version.
///
/// * no policy, or a policy with no selector and no pinned release: the latest release,
///   which is what an entry that constrains nothing tracks.
/// * a pinned release (recorded when the entry was created under the `MANUAL` strategy
///   with no selector): exactly that release, so the entry does not adopt a later one.
/// * a selector: the highest release the selector admits — "If the strategy is AUTOMATIC,
///   this allows limiting updates to patches within a minor version. When MANUAL, the
///   value must correspond to a specific Extension version", and an exact selector admits
///   exactly one release either way.
pub fn resolved_version<'catalog>(
    extension: &'catalog Extension,
    entry: &ProfileEntry,
) -> Option<&'catalog ExtensionVersion> {
    let selector = entry
        .version_policy
        .as_ref()
        .and_then(|policy| policy.version_selector.as_deref());
    match (selector, entry.pinned_version.as_deref()) {
        (Some(selector), _) => extension.highest_matching(selector),
        (None, Some(pinned)) => extension.version(pinned),
        (None, None) => extension.latest(),
    }
}

/// "The setting values to use for this extension, including any applied default values":
/// the values `submitted` gives, over the defaults `release` declares for the settings it
/// does not.
///
/// `None` when the release declares no default and nothing was submitted — there is then
/// no value in force to report, rather than an empty object.
pub fn effective_settings(
    release: &ExtensionVersion,
    submitted: Option<&::aws_smithy_types::Document>,
) -> Option<::aws_smithy_types::Document> {
    let defaults = declared_defaults(release.settings(), 1);
    let merged = match submitted {
        Some(submitted) => merge_documents(
            &::aws_smithy_types::Document::Object(defaults),
            submitted,
            1,
        ),
        None if defaults.is_empty() => return None,
        None => ::aws_smithy_types::Document::Object(defaults),
    };
    match &merged {
        ::aws_smithy_types::Document::Object(members) if members.is_empty() => None,
        _ => Some(merged),
    }
}

/// How deeply a `Settings` document, and a declared setting group, may nest.
///
/// The model bounds the document's SHAPE nowhere — `Settings` is free-form JSON — so this
/// is the server's own ceiling, and it is what makes every walk over such a document
/// finite: a document past it is refused at the ingress
/// ([`settings_nested_too_deeply`]) and the two walks below stop descending at it, so
/// neither the depth of a request's document nor the nesting of a published extension's
/// settings can run the stack out. (The request boundary refuses a body nesting past its
/// own limit before a handler runs at all; this ceiling is far tighter, and the walks
/// honour it whatever they are handed.) Sixteen levels is far past any configuration a
/// declared setting schema expresses: the seeded catalog's deepest group is two.
pub const MAX_SETTINGS_DEPTH: usize = 16;

/// The modelled refusal for a submitted `settings` document nesting deeper than
/// [`MAX_SETTINGS_DEPTH`], or `None` for one inside it.
///
/// The depth is measured ITERATIVELY, over an explicit worklist, so the check itself
/// cannot be the recursion it exists to bound. Nothing of the document reaches the
/// refusal: `Settings` is `@sensitive`, so the refusal names the member and the ceiling
/// and no value.
pub fn settings_nested_too_deeply(
    submitted: Option<&::aws_smithy_types::Document>,
) -> Option<ValidationException> {
    let document = submitted?;
    let mut pending: Vec<(&::aws_smithy_types::Document, usize)> = vec![(document, 1)];
    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_SETTINGS_DEPTH {
            return Some(super::field_constraint(
                SETTINGS_FIELD,
                None,
                &settings_depth_constraint(),
            ));
        }
        match node {
            ::aws_smithy_types::Document::Object(members) => {
                pending.extend(members.values().map(|member| (member, depth + 1)));
            }
            ::aws_smithy_types::Document::Array(items) => {
                pending.extend(items.iter().map(|item| (item, depth + 1)));
            }
            _ => {}
        }
    }
    None
}

/// Why a `settings` document nesting past [`MAX_SETTINGS_DEPTH`] is refused, stating the
/// ceiling it exceeded.
pub fn settings_depth_constraint() -> String {
    format!("must not nest more than {MAX_SETTINGS_DEPTH} levels deep")
}

/// The default value of each setting in `settings` that declares one, keyed by setting id.
///
/// A group setting has no value of its own: its default is the object of its own settings'
/// defaults, so a group contributes a member exactly when something inside it does.
///
/// `depth` is the level these settings sit at, and the descent stops at
/// [`MAX_SETTINGS_DEPTH`], so a declared schema can never run the stack out however deeply
/// its groups nest.
fn declared_defaults(
    settings: &[Setting],
    depth: usize,
) -> HashMap<String, ::aws_smithy_types::Document> {
    let mut defaults = HashMap::new();
    if depth > MAX_SETTINGS_DEPTH {
        return defaults;
    }
    for setting in settings {
        let value = match &setting.definition {
            SettingDefinition::String(string) => string
                .default
                .as_ref()
                .map(|default| ::aws_smithy_types::Document::String(default.clone())),
            SettingDefinition::Integer(integer) => integer
                .default
                .map(|default| ::aws_smithy_types::Document::Number(number(default))),
            SettingDefinition::Float(float) => float.default.map(|default| {
                ::aws_smithy_types::Document::Number(::aws_smithy_types::Number::Float(default))
            }),
            SettingDefinition::Boolean(boolean) => boolean
                .default
                .map(::aws_smithy_types::Document::Bool),
            SettingDefinition::Array(_) => None,
            SettingDefinition::Group(group) => {
                let nested = declared_defaults(&group.settings, depth + 1);
                match nested.is_empty() {
                    true => None,
                    false => Some(::aws_smithy_types::Document::Object(nested)),
                }
            }
        };
        if let Some(value) = value {
            defaults.insert(setting.id.clone(), value);
        }
    }
    defaults
}

/// A declared integer default as the document number it is on the wire: unsigned where it
/// fits, so a positive default is not carried in the signed variant.
fn number(value: i64) -> ::aws_smithy_types::Number {
    u64::try_from(value).map_or(
        ::aws_smithy_types::Number::NegInt(value),
        ::aws_smithy_types::Number::PosInt,
    )
}

/// `over` applied to `under`: two objects merge member by member, and anything else
/// replaces what it is applied to.
///
/// Member by member rather than wholesale, so a submitted value for one setting of a
/// group leaves the group's other defaults in force.
///
/// `depth` is the level the two documents sit at, and the descent stops at
/// [`MAX_SETTINGS_DEPTH`] — where the submitted value simply replaces what it is applied
/// to — so a document nesting past the ceiling cannot run the stack out even if one is
/// somehow held. A document a create accepted is inside the ceiling already
/// ([`settings_nested_too_deeply`]); this is what makes the walk finite regardless.
fn merge_documents(
    under: &::aws_smithy_types::Document,
    over: &::aws_smithy_types::Document,
    depth: usize,
) -> ::aws_smithy_types::Document {
    match (under, over) {
        (
            ::aws_smithy_types::Document::Object(under),
            ::aws_smithy_types::Document::Object(over),
        ) if depth <= MAX_SETTINGS_DEPTH => {
            let mut merged = under.clone();
            for (name, value) in over {
                let member = match merged.get(name) {
                    Some(held) => merge_documents(held, value, depth + 1),
                    None => value.clone(),
                };
                merged.insert(name.clone(), member);
            }
            ::aws_smithy_types::Document::Object(merged)
        }
        _ => over.clone(),
    }
}

/// The modelled refusal for a `settings` member naming a setting `release` does not
/// declare, or `None` when every member it carries is a declared setting.
///
/// Only the TOP-LEVEL members are checked here: a declared group setting's value is an
/// object of its own settings, which the merge above walks, and `Settings` is free-form
/// JSON "keyed by the extension's setting ids" at the level a definition exists for.
///
/// The setting's VALUE never reaches the refusal: `Settings` is `@sensitive`. Its id is a
/// member name the extension published, so the refusal names that.
pub fn unknown_setting(
    release: &ExtensionVersion,
    submitted: Option<&::aws_smithy_types::Document>,
) -> Option<ValidationException> {
    let ::aws_smithy_types::Document::Object(members) = submitted? else {
        return None;
    };
    // Sorted, so a request naming several undeclared settings is refused with the same one
    // named every time.
    let mut undeclared: Vec<&str> = members
        .keys()
        .map(String::as_str)
        .filter(|name| {
            !release
                .settings()
                .iter()
                .any(|setting| setting.id == *name)
        })
        .collect();
    undeclared.sort_unstable();
    undeclared.first().map(|name| {
        semantic_error(
            PROBLEM_UNKNOWN_SETTING,
            &format!("{SETTINGS_FIELD}.{name}"),
            None,
        )
    })
}

/// The dotted path of the `settings` member, as a refusal names it.
pub const SETTINGS_FIELD: &str = "settings";
