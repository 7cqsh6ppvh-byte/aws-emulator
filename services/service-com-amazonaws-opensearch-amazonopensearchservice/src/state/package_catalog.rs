// SPDX-License-Identifier: CC0-1.0

//! The plugin packages the SERVICE publishes, which every account sees beside the
//! packages it created itself.
//!
//! `DescribePackages` "describes all packages available to Amazon OpenSearch Service"
//! — not "the packages this account created" — so the packages the service publishes
//! are part of the set every package READ answers from: a client discovers an
//! installable plugin by listing it here, reads its versions with
//! `GetPackageVersionHistory`, and then associates one with a domain.
//!
//! WHICH plugins that is: the ones the service VENDS for a client to install — the
//! separately licensed third-party plugins it manages on their vendor's behalf, whose
//! `PackageOwner` is that vendor and whose `AvailablePackageConfiguration` states the
//! licence the plugin cannot run without. A plugin the ENGINE ships is already on every
//! domain the service runs, so it is nothing a client can associate and the catalog
//! publishes no package of one: what the catalog offers is the software a domain does
//! not already have.
//!
//! A ZIP plugin package carries ONE plugin built against ONE engine release, so the
//! catalog publishes a package per (plugin, release) pair — every release the service
//! offers across the span its VENDOR has shipped builds for
//! ([`PublishedPackage::releases`], between [`PublishedPackage::first_release`] and
//! [`PublishedPackage::last_release`]) — and derives its `PackageID` from both
//! ([`published_package_id`]), since `PackageID` is "the unique identifier of the
//! package" and so is the service's to mint rather than something a row lists. The
//! catalog publishes a plugin's packages NEWEST RELEASE FIRST, so the newest build of a
//! plugin leads the listing a client reads a page of ([`published_catalog`]).
//!
//! A published package is the SERVICE's resource, not the account's, so the rows below
//! are read-only reference data held as a table rather than inserted into the store:
//! every answer about one is [`PublishedPackage::record`] of the same row, which is
//! what makes two reads of a published package agree and makes the catalog identical
//! in every Region and on every call. Nothing here is written, so no read of it can
//! write.
//!
//! What a ROW declares — the vendor that publishes the plugin, the licence file it needs,
//! whether it takes configuration of its own, the span of releases it is built for, its
//! published description, its entry-point class, its build number and its uncompressed
//! size, the publication instants and how many revisions of its content the vendor has
//! shipped — is the VENDOR's published content as this emulator states it: AWS publishes
//! no machine-readable record of its managed package catalog, and the Smithy model
//! constrains only the shape of these answers. What the operations guarantee is the shape
//! and the resolution rules above, so a row may be added or a published value corrected
//! without changing any of them.
//!
//! The 2015-01-01 surface of this service
//! (`service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015`) publishes
//! the SAME catalog: a package is one resource of the service published through two API
//! versions, so that surface reads the rows below rather than stating a catalog of its own
//! (that crate's `state::published_package_catalog`), and reports each row through its own
//! narrower `PackageDetails`, which has no member for an engine version, a plugin's
//! properties or a package configuration. A plugin named below is named here alone.

use super::*;

/// `PackageDetails$PackageOwner` for the separately licensed third-party analyzer the
/// catalog vends: "the owner of the package" is the VENDOR that publishes the plugin,
/// named as the vendor publishes itself — a company, not this account, not a slug and
/// not the engine distribution.
pub const PACKAGE_PUBLISHER_BABEL_STREET: &str = "Babel Street Rosette Ltd";

/// `RequirementLevel`'s `NONE`: the package needs nothing of this kind.
pub const REQUIREMENT_LEVEL_NONE: &str = "NONE";

/// `RequirementLevel`'s `OPTIONAL`: the package accepts one but runs without it.
pub const REQUIREMENT_LEVEL_OPTIONAL: &str = "OPTIONAL";

/// `RequirementLevel`'s `REQUIRED`: the package cannot be used without one.
pub const REQUIREMENT_LEVEL_REQUIRED: &str = "REQUIRED";

/// How long after a plugin's first publication the catalog publishes it for the NEXT
/// engine release it supports: a plugin is rebuilt for each release it is published
/// for, so the package of a later release was published later, and no two packages of
/// one plugin carry the same instants.
const RELEASE_PUBLICATION_SPACING: Duration = Duration::from_secs(120 * 24 * 60 * 60);

/// How long after one numbered version of a package's content the catalog publishes the
/// next, so the entries of one history carry ascending, distinct instants.
const REVISION_PUBLICATION_SPACING: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The patch number of the engine release a plugin's version is stated against.
///
/// An engine plugin declares the engine version it is built for in full — `X.Y.Z` — and
/// the service publishes its releases as `X.Y`, which is that line's first patch. So the
/// release a package names is stated as `X.Y.0` inside a plugin's own version, with the
/// vendor's build number for that release after it ([`PublishedPackage::build`]).
const RELEASE_PATCH: &str = "0";

/// Installing or removing a plugin replaces the nodes of the domain it runs on, so a
/// configuration update a plugin package is a prerequisite for needs a blue/green
/// deployment (`PackageConfiguration$RequiresRestartForConfigurationUpdate`).
const PLUGIN_REQUIRES_RESTART: bool = true;

/// One plugin of the published catalog: what it is, from which engine release the
/// service publishes it, and when each of its content versions was published.
#[derive(Debug, Clone, Copy)]
pub struct PublishedPackage {
    /// `PackageDetails$PackageName` — the plugin's name in the vendor's distribution,
    /// which is what a ZIP plugin package installs. It satisfies that member's own
    /// constraints (`@length(3, 256)`, `@pattern("^[a-z][a-z0-9\\-]+$")`).
    pub name: &'static str,
    /// `PackageDetails$PackageDescription` and `PluginProperties$Description` — what
    /// the plugin does.
    pub description: &'static str,
    /// `PluginProperties$ClassName` — "the name of the class to load", the plugin's
    /// entry point in the engine.
    pub class_name: &'static str,
    /// `PluginProperties$UncompressedSizeInBytes` — how large the plugin's content is
    /// once unpacked.
    pub uncompressed_size_in_bytes: i64,
    /// `PackageDetails$PackageOwner` — the vendor that publishes the plugin.
    pub publisher: &'static str,
    /// `PackageConfiguration$LicenseFilepath` — the relative path of the license a
    /// separately licensed plugin needs, and `None` for one that needs no license of
    /// its own. Whether a license is REQUIRED is read off this, so the two cannot
    /// disagree.
    pub license_filepath: Option<&'static str>,
    /// `PackageConfiguration$ConfigurationRequirement` — whether the plugin needs
    /// configuration of its own, as a `RequirementLevel`.
    pub configuration_requirement: &'static str,
    /// The EARLIEST engine release the vendor built this plugin for, from which the
    /// service publishes a package of it for every release it offers up to
    /// [`Self::last_release`] ([`PublishedPackage::releases`]). It is a release
    /// [`SUPPORTED_ENGINE_VERSIONS`] publishes, which
    /// [`catalog_publishes_published_releases`] holds.
    pub first_release: &'static str,
    /// The LATEST engine release the vendor has built this plugin for, which is the
    /// newest release the catalog publishes a package of it for.
    ///
    /// A ZIP plugin is built against ONE engine release, so a package of it exists only
    /// for a release its vendor has shipped a build for: the span a plugin is published
    /// across is the vendor's, not the service's, and a release the service offers after
    /// the vendor's latest build is published no package of that plugin at all — which is
    /// what makes the newest `EngineVersion` the catalog reports for a plugin the plugin's
    /// OWN latest release rather than the service's. Like [`Self::first_release`] it is a
    /// release [`SUPPORTED_ENGINE_VERSIONS`] publishes and it is not earlier than the
    /// first, which [`catalog_publishes_published_releases`] holds.
    pub last_release: &'static str,
    /// The vendor's BUILD number of this plugin for one engine release, which its
    /// `PluginProperties$Version` states after the release it is built for.
    pub build: u32,
    /// The instant, in seconds since the epoch, the FIRST numbered version of this
    /// plugin's content was published for the FIRST release it is published for. Every
    /// other instant of this plugin's packages is that one plus a whole number of
    /// [`RELEASE_PUBLICATION_SPACING`] and [`REVISION_PUBLICATION_SPACING`] steps, so
    /// the stamps a read reports are stable across reads and across processes rather
    /// than taken from the clock of the read.
    pub first_published_at: u64,
    /// How many numbered versions of its content the catalog offers for this plugin:
    /// its version history is that many entries long, and the newest of them is the
    /// version an association would put on a domain.
    pub revisions: u32,
}

/// The plugins this service vends, in name order.
///
/// Each row is a plugin a client cannot get any other way: licensed third-party
/// software the service publishes as a package so a domain can take it. The members
/// every row projects are `PackageDetails`'s and `PluginProperties`'s own:
///
/// ```text
/// smithy_query(query="shape",shape="PackageDetails,PluginProperties",model_path="services/service-com-amazonaws-opensearch-amazonopensearchservice/smithy-model/com-amazonaws-opensearch-amazonopensearchservice.json")
/// ```
pub const PUBLISHED_PACKAGES: &[PublishedPackage] = &[PublishedPackage {
    name: "babel-street-match",
    description: "Babel Street Match is an AI-powered name screening solution for high-stakes \
                  name matching. It finds, scores and ranks matches for the names of people, \
                  organizations and places, together with the addresses and dates recorded \
                  beside them, in over 24 languages and their writing systems, so a search \
                  returns the records an analyst would recognise as the same entity even where a \
                  name was transliterated differently, abbreviated, reordered, misspelled or \
                  written in another script, and where a date or an address was recorded in \
                  another format. It is licensed separately from the service and is installed on \
                  a domain as a plugin package.",
    class_name: "com.basistech.rni.os.plugin.RNIPlugin",
    uncompressed_size_in_bytes: 268_435_456,
    publisher: PACKAGE_PUBLISHER_BABEL_STREET,
    license_filepath: Some("bt_root/rlp/rlp/licenses/rlp-license.xml"),
    configuration_requirement: REQUIREMENT_LEVEL_OPTIONAL,
    first_release: "OpenSearch_2.11",
    last_release: "OpenSearch_2.17",
    build: 1,
    first_published_at: 1_700_000_000,
    revisions: 2,
}];

/// The id the package of one plugin and one engine release is addressed by.
///
/// `PackageID` is `^([FG][0-9]+)$|^(pkg-[a-f0-9]+)$`, so what matters is that the id is
/// opaque, stable and that no two packages share one: it is the leading 40 hex digits
/// of a SHA-256 over the plugin's name and the release it is built for, behind the
/// prefix naming the resource it identifies. Deriving it from what the package IS —
/// rather than from a counter or a fresh UUID — is what makes a published package
/// resolvable by the same id in every Region and in every run, and the digest's length
/// keeps these ids apart from the ones [`new_package_id`] mints for a caller's own
/// packages.
pub fn published_package_id(name: &str, engine_version: &str) -> String {
    use ::sha2::Digest;
    let digest = ::sha2::Sha256::digest(format!("{name}/{engine_version}").as_bytes());
    let hex = ::hex::encode(digest);
    format!("pkg-{token}", token = &hex[..40])
}

impl PublishedPackage {
    /// Whether the vendor has built this plugin for `engine_version`: a release the
    /// service offers that is neither earlier than [`Self::first_release`] nor later than
    /// [`Self::last_release`], compared by [`upgrade_rank`] rather than by name so a
    /// release is in the span for being LATER and not for how it is spelled.
    fn built_for(&self, engine_version: &str) -> bool {
        let rank = upgrade_rank(engine_version);
        rank >= upgrade_rank(self.first_release) && rank <= upgrade_rank(self.last_release)
    }

    /// The engine releases the service publishes this plugin for, OLDEST FIRST.
    ///
    /// A ZIP plugin is built against ONE release, so one plugin is as many packages as
    /// there are releases its VENDOR has built it for: every release the service offers
    /// ([`SUPPORTED_ENGINE_VERSIONS`], which is written in upgrade order) across the span
    /// the vendor has shipped builds for ([`Self::built_for`]). Derived rather than listed
    /// per row, so the catalog cannot publish a package for a release the service does not
    /// offer, and cannot publish one for a release the vendor has no build for either.
    pub fn releases(&self) -> Vec<&'static str> {
        SUPPORTED_ENGINE_VERSIONS
            .iter()
            .copied()
            .filter(|release| self.built_for(release))
            .collect()
    }

    /// The index of `engine_version` among the releases this plugin is published for, and
    /// `None` for a release it is published for none of — [`Self::releases`]'s own order,
    /// walked rather than collected, since resolving one release needs no list of them.
    fn release_index(&self, engine_version: &str) -> Option<u32> {
        let index = SUPPORTED_ENGINE_VERSIONS
            .iter()
            .filter(|release| self.built_for(release))
            .position(|release| *release == engine_version)?;
        u32::try_from(index).ok()
    }

    /// Which numbered version of this plugin's content, for `release_index`, was
    /// published when: version `revision` counting from [`FIRST_PACKAGE_VERSION`].
    fn published_at(&self, release_index: u32, revision: u32) -> SystemTime {
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(self.first_published_at);
        first
            + RELEASE_PUBLICATION_SPACING * release_index
            + REVISION_PUBLICATION_SPACING * revision.saturating_sub(FIRST_PACKAGE_VERSION)
    }
    /// The configuration this plugin's packages are published with.
    ///
    /// A plugin that carries a license file of its own cannot be used without it, so
    /// the license is `REQUIRED` exactly where there is a license path to report; one
    /// without needs none.
    fn configuration(&self) -> PackageConfiguration {
        PackageConfiguration {
            license_requirement: match self.license_filepath {
                Some(_) => REQUIREMENT_LEVEL_REQUIRED.to_string(),
                None => REQUIREMENT_LEVEL_NONE.to_string(),
            },
            license_filepath: self.license_filepath.map(str::to_string),
            configuration_requirement: self.configuration_requirement.to_string(),
            requires_restart_for_configuration_update: Some(PLUGIN_REQUIRES_RESTART),
        }
    }

    /// `Version` is the PLUGIN's version, which for a plugin built against one engine
    /// release states that release and the vendor's build of it: the engine release as
    /// the engine itself versions it — the bare release ([`bare_engine_release`]) at its
    /// first patch ([`RELEASE_PATCH`]) — followed by [`Self::build`]. The member carries a
    /// version value rather than a sentence, so it names no engine — unlike the rendering
    /// a sentence states a version in ([`super::legacy_engine_version`]).
    fn plugin_version(&self, engine_version: &str) -> String {
        format!(
            "{release}.{RELEASE_PATCH}.{build}",
            release = bare_engine_release(engine_version),
            build = self.build,
        )
    }

    /// The plugin's own properties, as the `PluginProperties` every read of one of its
    /// packages reports.
    fn plugin_properties(&self, engine_version: &str) -> PluginProperties {
        PluginProperties {
            name: Some(self.name.to_string()),
            description: Some(self.description.to_string()),
            version: Some(self.plugin_version(engine_version)),
            class_name: Some(self.class_name.to_string()),
            uncompressed_size_in_bytes: Some(self.uncompressed_size_in_bytes),
        }
    }

    /// This plugin's package for `engine_version` as the [`Package`] every package
    /// operation answers from, or `None` for a release the catalog does not publish it
    /// for.
    ///
    /// The content of a published package is held by the service, not in a caller's
    /// bucket, so it names no Amazon S3 source and carries no imported content; it is
    /// published already in place, so no status move is owed it and the status every
    /// read reports is [`PACKAGE_STATUS_AVAILABLE`].
    pub fn record(&self, engine_version: &str) -> Option<Package> {
        let release_index = self.release_index(engine_version)?;
        let configuration = self.configuration();
        let plugin_properties = self.plugin_properties(engine_version);
        let versions: Vec<PackageVersionRecord> = (FIRST_PACKAGE_VERSION
            ..FIRST_PACKAGE_VERSION.saturating_add(self.revisions))
            .map(|revision| PackageVersionRecord {
                version: revision,
                // "A message associated with the package version when it was
                // uploaded": nothing uploads a package the service publishes, so
                // there is no message to report for one.
                commit_message: None,
                created_at: self.published_at(release_index, revision),
                configuration: Some(configuration.clone()),
                plugin_properties: Some(plugin_properties.clone()),
                // A ZIP plugin package carries a plugin archive, not the dictionary
                // text an index's analysis chain reads, so there is no content to
                // mount for one.
                content: None,
            })
            .collect();
        let created_at = self.published_at(release_index, FIRST_PACKAGE_VERSION);
        let updated_at = versions
            .last()
            .map_or(created_at, |latest| latest.created_at);
        Some(Package {
            package_id: published_package_id(self.name, engine_version),
            package_name: self.name.to_string(),
            package_type: PACKAGE_TYPE_ZIP_PLUGIN.to_string(),
            description: Some(self.description.to_string()),
            source: PackageSource::default(),
            status: PACKAGE_STATUS_AVAILABLE.to_string(),
            owed: None,
            removal_due: None,
            version: versions.last().map_or(FIRST_PACKAGE_VERSION, |latest| latest.version),
            versions,
            engine_version: Some(engine_version.to_string()),
            configuration: Some(configuration),
            plugin_properties: Some(plugin_properties),
            // "Package Vending Options" and "Encryption options for a package" are a
            // package OWNER's settings, which the service publishes none of for its
            // own packages.
            vending_options: None,
            encryption_options: None,
            // "A list of users who are allowed to view and associate the package. This
            // field is only visible to the owner of a package": the account owns no
            // published package, so there is no scope of one to report.
            allow_listed_users: Vec::new(),
            owner: self.publisher.to_string(),
            created_at,
            updated_at,
        })
    }
}

/// The published catalog as package records, derived ONCE and held for the life of the
/// process.
///
/// The rows are immutable reference data, so the records they project are the same on
/// every call: deriving them once is what keeps a package read — which resolves an id
/// against the whole catalog — from re-deriving every id's digest per request, exactly
/// as the published instance-type order is derived once for the offering catalog.
///
/// In the order the CATALOG publishes its packages: the plugins by name, and each
/// plugin's packages NEWEST RELEASE FIRST. A client reads a catalog of software from the
/// top for the build to install, so the newest build of a plugin leads its packages and
/// is what a first page — or a `MaxResults` smaller than the catalog — reports; that is
/// also the package whose `EngineVersion` is the plugin's own latest release. The order
/// is a property of what the rows ARE rather than of how they were written or of what
/// their ids happen to hash to, so it is stable across reads and across processes, which
/// is what lets a pagination token name a place in it.
fn published_catalog() -> &'static [Package] {
    static CATALOG: ::std::sync::OnceLock<Vec<Package>> = ::std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut plugins: Vec<&PublishedPackage> = PUBLISHED_PACKAGES.iter().collect();
        plugins.sort_by_key(|plugin| plugin.name);
        plugins
            .into_iter()
            .flat_map(|published| {
                published
                    .releases()
                    .into_iter()
                    .rev()
                    .filter_map(|engine_version| published.record(engine_version))
                    .collect::<Vec<Package>>()
            })
            .collect()
    })
}

/// The whole published catalog as package records, in the order the catalog publishes
/// them.
pub fn published_packages() -> Vec<Package> {
    published_catalog().to_vec()
}

/// The published package carrying `package_id`, if the catalog publishes one.
pub fn published_package(package_id: &str) -> Option<Package> {
    published_catalog()
        .iter()
        .find(|published| published.package_id == package_id)
        .cloned()
}

/// Whether every release the catalog publishes a plugin for is a release the service
/// offers at all ([`offers_engine_version`]): a package built against a release nothing
/// runs could be associated with no domain, and a plugin whose span of releases the
/// service offers neither end of would be published for nothing at all. Held by this
/// service's package-catalog suite.
pub fn catalog_publishes_published_releases() -> bool {
    PUBLISHED_PACKAGES.iter().all(|published| {
        let releases = published.releases();
        offers_engine_version(published.first_release)
            && offers_engine_version(published.last_release)
            && upgrade_rank(published.first_release) <= upgrade_rank(published.last_release)
            && !releases.is_empty()
            && releases
                .iter()
                .all(|engine_version| offers_engine_version(engine_version))
    })
}
