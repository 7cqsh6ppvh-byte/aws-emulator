// SPDX-License-Identifier: CC0-1.0

//! The ENVIRONMENT MANIFEST (`env.yaml`) a version's source bundle carries, and
//! what it says about the environment it describes.
//!
//! "The name of each environment and other required information must be
//! included in the source bundles in an environment manifest named `env.yaml`":
//! a launch whose definition comes from such a manifest reads the manifest's own
//! `EnvironmentName`, `CName`, `SolutionStack`, `EnvironmentTier`,
//! `OptionSettings` and `EnvironmentLinks` out of it, and invents nothing about
//! the environment from the version label, the group or the application name.
//! `CreateEnvironment` is the launch that takes its definition from one, for
//! every member its own request leaves out.
//!
//! The bundle is the one the version already carries
//! ([`super::deployed_application`], read from object storage when the version
//! was created), so the manifest this reads is the file the caller really
//! uploaded. A version whose bundle carries no manifest describes no
//! environment, and a launch that needed it for a member the request left out
//! is refused rather than inventing one.
//!
//! `GroupName` is "the name of the group to which the target environments
//! belong. Specify a group name only if the environment name defined in each
//! target environment's manifest ends with a + (plus) character": such a name is
//! a TEMPLATE for a per-group environment name rather than a name
//! ([`is_group_name_template`]), and the group name the request carries
//! completes it ([`composed_environment_name`]) — the completion every operation
//! that names an environment through a manifest instead of through its own
//! `EnvironmentName` parameter performs.
//!
//! Split out of [`super`], which holds the store the environments live in; the
//! record a launch from a manifest produces is
//! [`super::environment_launch`]'s.

use super::*;

/// The member of the manifest that names the environment it describes.
const MANIFEST_ENVIRONMENT_NAME: &str = "EnvironmentName";

/// The member that names the solution stack to launch it on ("Each source
/// bundle must include an environment manifest that specifies the name of the
/// environment and the name of the solution stack to use").
const MANIFEST_SOLUTION_STACK: &str = "SolutionStack";

/// The member that carries its tier, and the three members of that tier —
/// `EnvironmentTier`'s own modelled members.
const MANIFEST_ENVIRONMENT_TIER: &str = "EnvironmentTier";
const MANIFEST_TIER_NAME: &str = "Name";
const MANIFEST_TIER_TYPE: &str = "Type";
const MANIFEST_TIER_VERSION: &str = "Version";

/// The member that carries its configuration: a mapping of option NAMESPACE to
/// the options set in that namespace, which is how Elastic Beanstalk's
/// environment-manifest reference lays `OptionSettings` out.
const MANIFEST_OPTION_SETTINGS: &str = "OptionSettings";

/// The member that carries the CNAME PREFIX the environment is published under.
///
/// Declared beside `EnvironmentName` in Elastic Beanstalk's environment-manifest
/// (`env.yaml`) reference, whose own example writes it with the group-name
/// placeholder (`CName: front-A08G28LG+`), so a declared prefix is completed by
/// the group exactly as a declared environment name is
/// ([`composed_environment_name`]).
const MANIFEST_CNAME: &str = "CName";

/// The member that carries its links to the other environments of the group
/// ("optionally can specify environment links to create"): a mapping of link
/// name to the manifest name of the environment linked to.
const MANIFEST_ENVIRONMENT_LINKS: &str = "EnvironmentLinks";

/// The character a manifest's environment name ends with when the name is
/// completed by the group name: "specify a group name only if the environment
/// name defined in each target environment's manifest ends with a + (plus)
/// character".
const GROUP_NAME_PLACEHOLDER: char = '+';

/// How many links one manifest may declare.
///
/// A bound on CALLER content — the manifest is a file out of an uploaded source
/// bundle — kept well above the environments one application links together, so
/// a manifest cannot make an environment record grow without end.
const MAX_MANIFEST_ENVIRONMENT_LINKS: usize = 32;

/// What one environment manifest describes about the environment it names.
///
/// Every member is OPTIONAL here: a manifest is caller content, and what it
/// leaves out is what the launch reading it fills in from the model's own
/// defaults (the tier) or reports absent (the solution stack). The one member
/// that names the environment at all is its NAME, which is why a manifest that
/// names none names no environment for a request that states none either.
#[derive(Debug, Clone, Default)]
pub struct EnvironmentManifest {
    /// `EnvironmentName`, as written in the manifest — still carrying its
    /// trailing `+` when the group name completes it.
    pub environment_name: Option<String>,
    /// `CName`, as written in the manifest — still carrying its trailing `+`
    /// when the group name completes it, exactly like
    /// [`Self::environment_name`].
    pub cname_prefix: Option<String>,
    pub solution_stack: Option<String>,
    pub tier: Option<EnvironmentTier>,
    pub option_settings: Vec<ConfigurationOptionSetting>,
    /// `EnvironmentLinks`, as `(link name, linked environment's manifest name)`
    /// pairs in the order the manifest lists them.
    pub links: Vec<(String, String)>,
}

/// The manifest a source bundle carries, or `None` when it carries none this
/// emulator can read — no `env.yaml` at the bundle's root, a file that is not
/// text, or text that is not a YAML mapping.
///
/// The file name and the parser are the ones the pre-processing of the same
/// bundle already uses ([`super::version_processing`]), so the manifest a
/// version is validated against and the manifest an environment is launched
/// from are the same file read the same way.
pub fn environment_manifest(bundle: &ApplicationBundle) -> Option<EnvironmentManifest> {
    let source = bundle.files.get(ENVIRONMENT_MANIFEST)?;
    let text = ::std::str::from_utf8(source).ok()?;
    // The same bounded read the pre-processing of this bundle performs, so the
    // nesting of a caller's manifest is counted before any parser walks it.
    let BoundedYaml::Documents(documents) = read_bounded_yaml(text) else {
        return None;
    };
    let manifest = documents.first()?.as_hash()?;
    Some(EnvironmentManifest {
        environment_name: manifest_get(manifest, MANIFEST_ENVIRONMENT_NAME).and_then(scalar_text),
        cname_prefix: manifest_get(manifest, MANIFEST_CNAME).and_then(scalar_text),
        solution_stack: manifest_get(manifest, MANIFEST_SOLUTION_STACK).and_then(scalar_text),
        tier: manifest_tier(manifest),
        option_settings: manifest_option_settings(manifest),
        links: manifest_links(manifest),
    })
}

/// Whether `manifest_name` is a TEMPLATE for a per-group environment name
/// rather than the name of an environment: "specify a group name only if the
/// environment name defined in each target environment's manifest ends with a +
/// (plus) character", so a name ending in that placeholder is one a group would
/// have to complete and names no environment on its own.
pub fn is_group_name_template(manifest_name: &str) -> bool {
    manifest_name.ends_with(GROUP_NAME_PLACEHOLDER)
}

/// The name an environment launched from `manifest_name` carries where the
/// operation launching it completes a group template, for the `group_name` the
/// request named.
///
/// A manifest name ending in the group-name placeholder is completed by the
/// group: the placeholder is dropped and the group name is appended to it, so
/// one application launched into two groups has two environments per manifest.
/// A name that does not end in it is the environment's name as written, and a
/// request that named no group has no group to complete one with.
///
/// `GroupName` is "the name of the group to which the target environment
/// belongs. Specify a group name only if the environment's name is specified in
/// an environment manifest and not with the environment name parameter", so this
/// is the completion every operation that names an environment through a
/// manifest INSTEAD of through its own `EnvironmentName` parameter performs.
pub fn composed_environment_name(manifest_name: &str, group_name: Option<&str>) -> String {
    match manifest_name.strip_suffix(GROUP_NAME_PLACEHOLDER) {
        Some(stem) => match group_name {
            Some(group) => format!("{stem}-{group}"),
            None => stem.to_string(),
        },
        None => manifest_name.to_string(),
    }
}

/// The value of `key` in a manifest mapping.
fn manifest_get<'a>(
    manifest: &'a ::yaml_rust2::yaml::Hash,
    key: &str,
) -> Option<&'a ::yaml_rust2::Yaml> {
    manifest.get(&::yaml_rust2::Yaml::String(key.to_string()))
}

/// One manifest scalar as the text the API carries: a quoted string as written,
/// and a number or a boolean as YAML spells it, since every member these fill
/// in is a string on the wire.
fn scalar_text(value: &::yaml_rust2::Yaml) -> Option<String> {
    match value {
        ::yaml_rust2::Yaml::String(text) | ::yaml_rust2::Yaml::Real(text) => Some(text.clone()),
        ::yaml_rust2::Yaml::Integer(number) => Some(number.to_string()),
        ::yaml_rust2::Yaml::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// The tier the manifest declares, by the three members `EnvironmentTier` has.
/// The defaults for the members it leaves out are the model's, applied where
/// every other launch applies them ([`environment_tier_with_defaults`]).
fn manifest_tier(manifest: &::yaml_rust2::yaml::Hash) -> Option<EnvironmentTier> {
    let tier = manifest_get(manifest, MANIFEST_ENVIRONMENT_TIER)?.as_hash()?;
    Some(EnvironmentTier {
        name: manifest_get(tier, MANIFEST_TIER_NAME).and_then(scalar_text),
        r#type: manifest_get(tier, MANIFEST_TIER_TYPE).and_then(scalar_text),
        version: manifest_get(tier, MANIFEST_TIER_VERSION).and_then(scalar_text),
    })
}

/// The option settings the manifest declares: every option of every namespace
/// it lists, as the configuration the environment it describes runs.
///
/// Bounded by [`MAX_CONFIGURATION_OPTION_SETTINGS`], the same bound a request
/// that states its own settings is held to, since this list ends up on an
/// environment record exactly as that one does.
fn manifest_option_settings(
    manifest: &::yaml_rust2::yaml::Hash,
) -> Vec<ConfigurationOptionSetting> {
    let Some(namespaces) = manifest_get(manifest, MANIFEST_OPTION_SETTINGS).and_then(
        ::yaml_rust2::Yaml::as_hash,
    ) else {
        return Vec::new();
    };
    let mut settings = Vec::new();
    for (namespace, options) in namespaces {
        let (Some(namespace), Some(options)) = (scalar_text(namespace), options.as_hash()) else {
            continue;
        };
        for (option_name, value) in options {
            if settings.len() >= MAX_CONFIGURATION_OPTION_SETTINGS {
                return settings;
            }
            let (Some(option_name), Some(value)) = (scalar_text(option_name), scalar_text(value))
            else {
                continue;
            };
            settings.push(ConfigurationOptionSetting {
                resource_name: None,
                namespace: Some(namespace.clone()),
                option_name: Some(option_name),
                value: Some(value),
            });
        }
    }
    settings
}

/// The links the manifest declares, as `(link name, linked environment's
/// manifest name)` pairs — bounded by [`MAX_MANIFEST_ENVIRONMENT_LINKS`].
fn manifest_links(manifest: &::yaml_rust2::yaml::Hash) -> Vec<(String, String)> {
    let Some(links) =
        manifest_get(manifest, MANIFEST_ENVIRONMENT_LINKS).and_then(::yaml_rust2::Yaml::as_hash)
    else {
        return Vec::new();
    };
    links
        .iter()
        .filter_map(|(link_name, target)| Some((scalar_text(link_name)?, scalar_text(target)?)))
        .take(MAX_MANIFEST_ENVIRONMENT_LINKS)
        .collect()
}
