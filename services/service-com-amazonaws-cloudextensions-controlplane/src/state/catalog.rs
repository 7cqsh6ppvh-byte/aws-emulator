// SPDX-License-Identifier: CC0-1.0

//! The extension catalog: the released extensions this service publishes, and the rules
//! that read a version out of one.
//!
//! An extension is "a released, immutable extension package … a versioned unit of
//! compute" (the `Extension` resource), and the resource binds only `GetExtension`,
//! `ListExtensions` and `ListExtensionVersions` — a `read` and two `list`s. There is no
//! operation that publishes one, so the catalog is service DATA: seeded once with the
//! store ([`seeded_catalog`]) and only ever read.
//!
//! Everything a profile entry reports about its extension is read from here through these
//! accessors, so an entry and a catalog listing can never disagree about a display name,
//! a released version or a declared capability.

use std::collections::BTreeMap;

use crate::ops::types::*;

use super::ComAmazonawsCloudextensionsControlplaneState;

/// A released extension: its identity, and every version of it this service publishes.
#[derive(Debug, Clone)]
pub struct Extension {
    /// The `ExtensionId`, "its namespace and name joined by a colon".
    pub id: String,
    /// The `DisplayName` every reader reports for this extension.
    pub display_name: String,
    /// The long description `GetExtension` reports (`Description_2048`).
    pub description: Option<String>,
    /// Every released version, in ascending semantic-version order.
    pub versions: Vec<ExtensionVersion>,
}

/// One released version of an extension.
#[derive(Debug, Clone)]
pub struct ExtensionVersion {
    /// The `SemanticVersion` of this release.
    pub version: String,
    /// "A short summary of what the extension does, suitable for a catalog listing."
    pub overview: Option<String>,
    /// "A link to external documentation for this extension."
    pub documentation_link: Option<String>,
    /// "Author-provided notes describing what changed in this release."
    pub release_notes: Option<String>,
    /// "The timestamp when this version was released", as epoch milliseconds.
    pub released_at_millis: i64,
    /// The configuration schema this release declares: the settings a deployer may set
    /// and the capabilities it asks the host for.
    pub configuration: Option<ExtensionConfiguration>,
}

impl Extension {
    /// The latest released version: "The extension's latest released version, whether or
    /// not the entry's version policy selects it."
    ///
    /// The releases are held in ascending order, so this is the last of them. An
    /// extension with no release at all has none, which is why this answers an `Option`
    /// rather than asserting one.
    pub fn latest(&self) -> Option<&ExtensionVersion> {
        self.versions
            .iter()
            .max_by_key(|release| semantic_version(&release.version))
    }

    /// The release carrying exactly `version`, or `None` when this extension never
    /// published it.
    pub fn version(&self, version: &str) -> Option<&ExtensionVersion> {
        self.versions
            .iter()
            .find(|release| release.version == version)
    }

    /// The highest release the selector `selector` admits, or `None` when no release
    /// matches it.
    ///
    /// A `SemanticVersionSelector` is a version PREFIX, with the segments it leaves out
    /// — or spells `x`, `X` or `*` — matching any value: `2` and `2.x` and `2.x.x` all
    /// admit every 2.y.z, `1.4` and `1.4.x` admit every 1.4.z, and `1.4.2` admits exactly
    /// one release. "If the strategy is AUTOMATIC, this allows limiting updates to patches
    /// within a minor version."
    pub fn highest_matching(&self, selector: &str) -> Option<&ExtensionVersion> {
        let prefix = selector_prefix(selector)?;
        self.versions
            .iter()
            .filter(|release| {
                semantic_version(&release.version)
                    .is_some_and(|version| prefix.admits(&version))
            })
            .max_by_key(|release| semantic_version(&release.version))
    }
}

impl ExtensionVersion {
    /// The settings this release declares, in declaration order.
    pub fn settings(&self) -> &[Setting] {
        self.configuration
            .as_ref()
            .and_then(|configuration| configuration.settings.as_deref())
            .unwrap_or_default()
    }

    /// The capabilities this release declares at its top level, in declaration order.
    pub fn capabilities(&self) -> &[Capability] {
        self.configuration
            .as_ref()
            .and_then(|configuration| configuration.capabilities.as_deref())
            .unwrap_or_default()
    }

    /// The interfaces this release declares, in declaration order: "The interfaces this
    /// extension serves to clients."
    pub fn interfaces(&self) -> &[Interface] {
        self.configuration
            .as_ref()
            .and_then(|configuration| configuration.interfaces.as_deref())
            .unwrap_or_default()
    }

    /// The approved specification of the capability at `path`, or `None` when this release
    /// declares no capability there.
    ///
    /// A `CapabilityPath` is dotted, so a path's last segment names a capability and the
    /// segments before it name the group settings it is declared inside (`GroupSetting`
    /// carries its own `capabilities`).
    pub fn capability_at(&self, path: &str) -> Option<&CapabilityDefinition> {
        let mut segments = path.split('.').peekable();
        let mut settings: &[Setting] = self.settings();
        let mut capabilities: &[Capability] = self.capabilities();
        while let Some(segment) = segments.next() {
            if segments.peek().is_none() {
                return capabilities
                    .iter()
                    .find(|capability| capability.id == segment)
                    .map(|capability| &capability.definition);
            }
            let group = settings
                .iter()
                .find(|setting| setting.id == segment)
                .and_then(|setting| match &setting.definition {
                    SettingDefinition::Group(group) => Some(group),
                    _ => None,
                })?;
            settings = &group.settings;
            capabilities = group.capabilities.as_deref().unwrap_or_default();
        }
        None
    }

    /// This release as the `ExtensionSummary` the list operations report.
    pub fn summary(&self, extension: &Extension) -> ExtensionSummary {
        ExtensionSummary {
            id: extension.id.clone(),
            display_name: extension.display_name.clone(),
            arn: super::extension_arn(&extension.id),
            version: self.version.clone(),
            overview: self.overview.clone(),
            documentation_link: self.documentation_link.clone(),
            release_notes: self.release_notes.clone(),
            released_at: super::timestamp(self.released_at_millis),
        }
    }
}

impl ComAmazonawsCloudextensionsControlplaneState {
    /// The catalog entry for `id`, or `None` when this service publishes no such
    /// extension.
    pub fn extension(&self, id: &str) -> Option<&Extension> {
        self.extensions.get(id)
    }

    /// The catalog in `ExtensionId` order, starting at `start` (inclusive) when a page
    /// resumes there — the order every `ListExtensions` page walks.
    pub fn extensions_from<'store>(
        &'store self,
        start: Option<&str>,
    ) -> impl Iterator<Item = &'store Extension> + 'store {
        let start = start.unwrap_or_default().to_string();
        self.extensions
            .range(start..)
            .map(|(_, extension)| extension)
    }

    /// How many extensions the catalog publishes: the bound a page of a catalog listing is
    /// allocated against, so no allocation is sized by the request.
    pub fn extension_count(&self) -> usize {
        self.extensions.len()
    }
}

/// `version` as the comparable semantic version it spells, read by the crate this
/// workspace already orders versions with.
///
/// Ordering through it is what makes `0.10.0` a LATER release than `0.9.0`, which a text
/// comparison gets backwards. Text the crate cannot read answers `None`, which sorts below
/// every readable version, so a comparison is total over arbitrary text and nothing here
/// panics on a value from the catalog or from a request.
fn semantic_version(version: &str) -> Option<::semver::Version> {
    ::semver::Version::parse(version).ok()
}

/// A `SemanticVersionSelector` as the version prefix it is: the segments it pins, with
/// the rest left open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionPrefix {
    major: u64,
    minor: Option<u64>,
    patch: Option<u64>,
}

impl VersionPrefix {
    /// Whether `version` carries every segment this prefix pins.
    fn admits(&self, version: &::semver::Version) -> bool {
        version.major == self.major
            && self.minor.is_none_or(|minor| version.minor == minor)
            && self.patch.is_none_or(|patch| version.patch == patch)
    }

    /// Whether this prefix pins all three segments, so it names ONE release: what
    /// `versionPolicy.versionSelector` has to be under the `MANUAL` update strategy
    /// ("When MANUAL, the value must correspond to a specific Extension version").
    pub fn is_exact(&self) -> bool {
        self.minor.is_some() && self.patch.is_some()
    }
}

/// The prefix `selector` names, or `None` for text that is not a selector at all.
///
/// Read here rather than through the version crate's own requirement type, because a
/// SELECTOR is not a requirement: a requirement of `1.2` admits every later minor
/// (caret semantics), while this selector pins the minor it names and admits only the
/// patches inside it. The modelled pattern already refuses anything that is not a
/// selector before a handler runs, so the `None` is the total reading this function owes
/// its callers rather than a case a request can reach.
pub fn selector_prefix(selector: &str) -> Option<VersionPrefix> {
    let mut segments = selector.split('.');
    let major = segments.next()?.parse::<u64>().ok()?;
    let minor = selector_segment(segments.next())?;
    let patch = selector_segment(segments.next())?;
    if segments.next().is_some() {
        return None;
    }
    Some(VersionPrefix {
        major,
        minor,
        patch,
    })
}

/// One segment of a selector: `Some(None)` for a segment the selector leaves out or
/// spells as a wildcard (`x`, `X`, `*`), `Some(Some(n))` for one it pins, and `None` for
/// text that is neither.
fn selector_segment(segment: Option<&str>) -> Option<Option<u64>> {
    match segment {
        None | Some("x" | "X" | "*") => Some(None),
        Some(number) => number.parse::<u64>().ok().map(Some),
    }
}

/// `2026-01-15T00:00:00Z`, as epoch milliseconds. See [`seeded_catalog`].
const RELEASED_2026_01_15: i64 = 1_768_435_200_000;
/// `2026-03-02T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_03_02: i64 = 1_772_409_600_000;
/// `2026-05-20T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_05_20: i64 = 1_779_235_200_000;
/// `2026-07-08T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_07_08: i64 = 1_783_468_800_000;
/// `2026-09-01T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_09_01: i64 = 1_788_220_800_000;
/// `2026-10-14T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_10_14: i64 = 1_791_936_000_000;
/// `2026-11-02T00:00:00Z`, as epoch milliseconds.
const RELEASED_2026_11_02: i64 = 1_793_577_600_000;

/// The extensions this service publishes.
///
/// Service data, not a response: `ListExtensions` pages over these records,
/// `CreateProfileEntry` resolves an `extensionIdentifier` against them, and every derived
/// member a profile entry reports — its extension's display name, its latest version, the
/// version its policy selects, its settings' defaults, the specification of a capability
/// it approves — is read back out of them.
///
/// Each value sits inside the constraints its member models: an `ExtensionId` of
/// `namespace:name`, a `DisplayName` without leading or trailing whitespace, a
/// `SemanticVersion` of three numbers, a `ConfigurationId` of a lowercase letter then
/// 2..31 alphanumerics, and an `AccessModeType`/`CreateModeType` value from the enum the
/// model declares.
pub(super) fn seeded_catalog() -> BTreeMap<String, Extension> {
    [
        Extension {
            id: "aws:secretsmanager".to_string(),
            display_name: "AWS Secrets Manager".to_string(),
            description: Some(
                "Resolves secrets from AWS Secrets Manager and serves their current \
                 values to the extensions running in a profile."
                    .to_string(),
            ),
            versions: vec![
                ExtensionVersion {
                    version: "1.0.0".to_string(),
                    overview: Some("Reads secret values from AWS Secrets Manager.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/secretsmanager".to_string(),
                    ),
                    release_notes: Some("First released version of the extension.".to_string()),
                    released_at_millis: RELEASED_2026_01_15,
                    configuration: Some(secretsmanager_configuration()),
                },
                ExtensionVersion {
                    version: "1.2.0".to_string(),
                    overview: Some("Reads secret values from AWS Secrets Manager.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/secretsmanager".to_string(),
                    ),
                    release_notes: Some(
                        "Adds the cacheTtlSeconds setting and caches resolved values.".to_string(),
                    ),
                    released_at_millis: RELEASED_2026_03_02,
                    configuration: Some(secretsmanager_configuration()),
                },
                ExtensionVersion {
                    version: "1.10.1".to_string(),
                    overview: Some("Reads secret values from AWS Secrets Manager.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/secretsmanager".to_string(),
                    ),
                    release_notes: Some(
                        "Refreshes a cached value when the secret is rotated.".to_string(),
                    ),
                    released_at_millis: RELEASED_2026_07_08,
                    configuration: Some(secretsmanager_configuration()),
                },
                ExtensionVersion {
                    version: "2.0.0".to_string(),
                    overview: Some("Reads secret values from AWS Secrets Manager.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/secretsmanager".to_string(),
                    ),
                    release_notes: Some(
                        "Serves secrets over the http interface instead of the filesystem."
                            .to_string(),
                    ),
                    released_at_millis: RELEASED_2026_11_02,
                    configuration: Some(secretsmanager_configuration()),
                },
            ],
        },
        Extension {
            id: "aws:parameterstore".to_string(),
            display_name: "AWS Systems Manager Parameter Store".to_string(),
            description: Some(
                "Resolves parameters from AWS Systems Manager Parameter Store for the \
                 extensions running in a profile."
                    .to_string(),
            ),
            versions: vec![
                ExtensionVersion {
                    version: "1.0.0".to_string(),
                    overview: Some("Reads parameters from Parameter Store.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/parameterstore".to_string(),
                    ),
                    release_notes: Some("First released version of the extension.".to_string()),
                    released_at_millis: RELEASED_2026_05_20,
                    configuration: Some(parameterstore_configuration()),
                },
                ExtensionVersion {
                    version: "2.1.0".to_string(),
                    overview: Some("Reads parameters from Parameter Store.".to_string()),
                    documentation_link: Some(
                        "https://docs.aws.amazon.com/cloudextensions/parameterstore".to_string(),
                    ),
                    release_notes: Some(
                        "Adds the advanced setting group and decrypts SecureString values."
                            .to_string(),
                    ),
                    released_at_millis: RELEASED_2026_10_14,
                    configuration: Some(parameterstore_configuration()),
                },
            ],
        },
        Extension {
            id: "community:localcache".to_string(),
            display_name: "Local Cache".to_string(),
            description: Some(
                "Caches the values other extensions resolve on the host's filesystem."
                    .to_string(),
            ),
            versions: vec![ExtensionVersion {
                version: "0.9.0".to_string(),
                overview: Some("Caches resolved values on the host.".to_string()),
                documentation_link: None,
                release_notes: Some("First preview release of the extension.".to_string()),
                released_at_millis: RELEASED_2026_09_01,
                configuration: Some(localcache_configuration()),
            }],
        },
    ]
    .into_iter()
    .map(|extension| (extension.id.clone(), extension))
    .collect()
}

/// The configuration schema every released `aws:secretsmanager` version declares.
fn secretsmanager_configuration() -> ExtensionConfiguration {
    ExtensionConfiguration {
        settings: Some(vec![
            Setting {
                id: "secretId".to_string(),
                display_name: "Secret".to_string(),
                description: "The ARN or name of the secret this extension resolves."
                    .to_string(),
                required: Some(false),
                active_when: None,
                definition: SettingDefinition::String(StringSetting {
                    default: None,
                    format: Some("arn".to_string()),
                    pattern: None,
                    r#enum: None,
                    min_length: Some(1),
                    max_length: Some(2048),
                }),
            },
            Setting {
                id: "cacheTtlSeconds".to_string(),
                display_name: "Cache TTL".to_string(),
                description: "How long a resolved secret value is cached, in seconds."
                    .to_string(),
                required: Some(false),
                active_when: None,
                definition: SettingDefinition::Integer(IntegerSetting {
                    default: Some(300),
                    min: Some(0),
                    max: Some(3600),
                }),
            },
            Setting {
                id: "refreshOnStart".to_string(),
                display_name: "Refresh on start".to_string(),
                description: "Whether cached values are discarded when the extension starts."
                    .to_string(),
                required: Some(false),
                active_when: None,
                definition: SettingDefinition::Boolean(BooleanSetting {
                    default: Some(true),
                }),
            },
        ]),
        capabilities: Some(vec![Capability {
            id: "awsAccess".to_string(),
            purpose: "Reads the secret values this extension serves.".to_string(),
            required: Some(true),
            definition: CapabilityDefinition::Aws(AwsServiceCapability {
                services: [(
                    "secretsmanager".to_string(),
                    vec![
                        "GetSecretValue".to_string(),
                        "DescribeSecret".to_string(),
                    ],
                )]
                .into_iter()
                .collect(),
            }),
        }]),
        interfaces: Some(vec![Interface {
            id: "httpApi".to_string(),
        }]),
    }
}

/// The configuration schema every released `aws:parameterstore` version declares. Its
/// `advanced` group is what makes a DOTTED capability path (`advanced.kmsDecrypt`)
/// approvable.
fn parameterstore_configuration() -> ExtensionConfiguration {
    ExtensionConfiguration {
        settings: Some(vec![
            Setting {
                id: "parameterPath".to_string(),
                display_name: "Parameter path".to_string(),
                description: "The Parameter Store path this extension resolves under."
                    .to_string(),
                required: Some(false),
                active_when: None,
                definition: SettingDefinition::String(StringSetting {
                    default: Some("/".to_string()),
                    format: Some("filepath".to_string()),
                    pattern: None,
                    r#enum: None,
                    min_length: Some(1),
                    max_length: Some(1024),
                }),
            },
            Setting {
                id: "advanced".to_string(),
                display_name: "Advanced".to_string(),
                description: "Settings that change how parameter values are read."
                    .to_string(),
                required: Some(false),
                active_when: None,
                definition: SettingDefinition::Group(GroupSetting {
                    settings: vec![Setting {
                        id: "decryptValues".to_string(),
                        display_name: "Decrypt values".to_string(),
                        description: "Whether SecureString parameters are decrypted."
                            .to_string(),
                        required: Some(false),
                        active_when: None,
                        definition: SettingDefinition::Boolean(BooleanSetting {
                            default: Some(false),
                        }),
                    }],
                    capabilities: Some(vec![Capability {
                        id: "kmsDecrypt".to_string(),
                        purpose: "Decrypts the SecureString parameters this extension reads."
                            .to_string(),
                        required: Some(false),
                        definition: CapabilityDefinition::Aws(AwsServiceCapability {
                            services: [("kms".to_string(), vec!["Decrypt".to_string()])]
                                .into_iter()
                                .collect(),
                        }),
                    }]),
                }),
            },
        ]),
        capabilities: Some(vec![Capability {
            id: "awsAccess".to_string(),
            purpose: "Reads the parameters this extension serves.".to_string(),
            required: Some(true),
            definition: CapabilityDefinition::Aws(AwsServiceCapability {
                services: [(
                    "ssm".to_string(),
                    vec![
                        "GetParameter".to_string(),
                        "GetParametersByPath".to_string(),
                    ],
                )]
                .into_iter()
                .collect(),
            }),
        }]),
        interfaces: None,
    }
}

/// The configuration schema the released `community:localcache` version declares.
fn localcache_configuration() -> ExtensionConfiguration {
    ExtensionConfiguration {
        settings: Some(vec![Setting {
            id: "cacheDirectory".to_string(),
            display_name: "Cache directory".to_string(),
            description: "The directory cached values are written under.".to_string(),
            required: Some(false),
            active_when: None,
            definition: SettingDefinition::String(StringSetting {
                default: Some("/var/cache/cloudextensions".to_string()),
                format: Some("filepath".to_string()),
                pattern: None,
                r#enum: None,
                min_length: Some(1),
                max_length: Some(255),
            }),
        }]),
        capabilities: Some(vec![Capability {
            id: "cacheFiles".to_string(),
            purpose: "Writes the cached values this extension serves.".to_string(),
            required: Some(true),
            definition: CapabilityDefinition::Filesystem(FileSystemCapability {
                directory: Some("/var/cache/cloudextensions".to_string()),
                paths: None,
                access_mode: "READ_WRITE".to_string(),
                create_mode: Some("PRIVATE".to_string()),
            }),
        }]),
        interfaces: None,
    }
}
