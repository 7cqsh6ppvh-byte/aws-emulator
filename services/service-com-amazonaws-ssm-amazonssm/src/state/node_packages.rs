// SPDX-License-Identifier: CC0-1.0

//! The PACKAGE DATABASE of a managed node: which of the published updates the machine that
//! node runs on already holds, which is what a patching operation inventories before it
//! reports anything.
//!
//! # Why a node holds something before anything patches it
//!
//! A machine comes up from an IMAGE, and an image is built out of its vendor's repositories as
//! they stood when it was built: every update published by then is in the package database
//! that image ships, and every one published since is not. So what a node holds is a fact of
//! the machine — of the image it was launched from — rather than of the patching operations
//! that have been run on it, and a patching operation that reads nothing but the report the
//! previous one left reports a live machine as holding NOTHING, which no machine that came up
//! from an image does.
//!
//! What this module answers is that one question, for one node: which release of its vendor's
//! catalogue the packages on it are the builds of ([`NodePackageDatabase::published_through`]),
//! and when they were installed on it. A patching operation then decides each patch's state
//! from it ([`super::patch_runs::perform`]): a patch the database already holds is installed
//! on the node, and only one it does not hold can be missing.
//!
//! # What is read, and from where
//!
//! * the IMAGE is Amazon EC2's own record of the machine (`Image$CreationDate`), read through
//!   that service's store with no guard of this one held — the same fact this service reads a
//!   node's distribution ([`super::patch_runs::node_operating_system`]) and the agent build its
//!   guest holds ([`super::agent_releases::last_published_at`]) off;
//! * the RELEASES are the ones Patch Manager's published catalogue holds
//!   ([`super::patch_catalog::published_releases`]), so a node's database is read against the
//!   same catalogue the patches it is compared with come out of.
//!
//! Nothing is stored here and nothing is invented: a node whose machine this emulator holds no
//! image of has no package database to read, which is reported as a node holding none of the
//! published updates rather than as a node holding all of them.
//!
//! # The horizon
//!
//! The catalogue publishes the most recent [`super::patch_catalog::MONTHLY_RELEASES`] releases,
//! so the OLDEST of them is the oldest build it can name. A machine whose image was built
//! before that release shipped builds older still, which no catalogue read reaches: such a node
//! is read as holding that oldest release — the oldest this endpoint can name — rather than as
//! holding nothing at all. That bound is the EMULATOR's own, the way the catalogue's depth is.

use std::time::SystemTime;

use ::service_com_amazonaws_ec2_amazonec2::state as ec2;

use super::patch_catalog::{published_releases, PublishedPatch};

/// What ONE managed node's package database holds, as a patching operation inventories it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodePackageDatabase {
    /// The release of the published catalogue the packages on the node are the builds of: the
    /// newest one published by the time the machine's image was built, and the oldest the
    /// catalogue holds for an image built before all of them (the horizon in the module docs).
    pub published_through: SystemTime,
    /// When those builds were installed on the machine — "the date/time the patch was installed
    /// on the managed node" (`PatchComplianceData$InstalledTime`) for a patch its image
    /// shipped, which is the instant that image was built. Never before the release the builds
    /// come out of: a build is not on a machine before it was published.
    pub installed_at: SystemTime,
}

impl NodePackageDatabase {
    /// Whether this database already holds `patch`: a patch published no later than the release
    /// the node's packages are the builds of is among them, and one published since it is not.
    #[must_use]
    pub fn holds(&self, patch: &PublishedPatch) -> bool {
        patch.release_date <= self.published_through
    }
}

/// The package database of the node `instance_id`, inventoried at `now`, or `None` when this
/// emulator holds no machine to read one off — an instance it holds no image of, and a node
/// that is no instance of this account at all (a node that registered through an activation,
/// whose machine is nobody's record here).
///
/// Takes the Amazon EC2 store's guard, so it is asked with NO guard of this service's own held,
/// exactly as the operating system a node is patched against is.
#[must_use]
pub fn inventoried<Eng: Send + Sync + 'static>(
    engine: &Eng,
    instance_id: &str,
    now: SystemTime,
) -> Option<NodePackageDatabase> {
    let built_at = image_built_at(engine, instance_id)?;
    // Newest release first ([`published_releases`]), so the first one the image was built at or
    // after is the release its packages are the builds of, and the last is the catalogue's
    // oldest — the horizon an older image is read against.
    let releases = published_releases(now);
    let published_through = releases
        .iter()
        .copied()
        .find(|release| *release <= built_at)
        .or_else(|| releases.last().copied())?;
    Some(NodePackageDatabase {
        published_through,
        installed_at: built_at.max(published_through),
    })
}

/// When the image the instance `instance_id` was launched from was BUILT: "the date and time
/// the image was created" (`Image$CreationDate`), which is when the package database it ships
/// was taken out of its vendor's repositories.
///
/// `None` for an instance this engine holds none of, one launched from no image, and one whose
/// image this emulator no longer holds — the image record is the only place that instant lives,
/// and an image can be deregistered after an instance was launched from it.
fn image_built_at<Eng: Send + Sync + 'static>(
    engine: &Eng,
    instance_id: &str,
) -> Option<SystemTime> {
    let ec2 = ec2::service_state(engine)?;
    let store = ec2.lock();
    let image_id = store.instances.get(instance_id)?.image_id.clone()?;
    let creation_date = store.images.get(&image_id)?.creation_date.clone();
    drop(store);
    // Read through the ONE conversion Amazon EC2 reads its stored instants with, so this
    // service cannot disagree with that one about when an image was created.
    ec2::parse_iso8601_timestamp(creation_date.as_deref())
        .and_then(|at| SystemTime::try_from(at).ok())
}
