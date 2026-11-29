// SPDX-License-Identifier: CC0-1.0

//! What one `ModifyIpamResourceDiscovery` request changes about a stored IPAM resource
//! discovery: the one reading of an organizational-unit exclusion list a request names, the
//! ONE definition of what applying a modification leaves behind, the one writer that applies
//! it, and the clock-owed move that writer records.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there — the arrangement [`crate::state::IpamScopeModification`] has for a scope.

use super::*;
use crate::ops::types::IpamOrganizationalUnitExclusion;

/// How many organizational unit exclusions one stored resource discovery may hold.
///
/// "There is a limit on the number of exclusions you can create"
/// (`AddIpamOrganizationalUnitExclusion`), and the model publishes that limit on the lists
/// themselves: `AddIpamOrganizationalUnitExclusionSet` and
/// `RemoveIpamOrganizationalUnitExclusionSet` each carry `length 0..10`, which the boundary
/// validator applies to ONE request. The same number bounds what the record ends up holding,
/// so a sequence of requests cannot leave a discovery excluding more organizational units than
/// one request may name.
pub const MAX_IPAM_ORGANIZATIONAL_UNIT_EXCLUSIONS: usize = 10;

/// The Organizations entity paths one organizational-unit exclusion list of a request carries,
/// validated and as a SET.
///
/// The ONE reader every operation of this crate resolving an `AddIpamOrganizationalUnitExclusionSet`
/// or a `RemoveIpamOrganizationalUnitExclusionSet` goes through, the way
/// [`ipam_operating_region_names`] is for an operating-Region list: the two lists of one request
/// cannot be read on different terms, and the refusal a bad path earns is worded once.
///
/// "An Amazon Web Services Organizations entity path"
/// (`AddIpamOrganizationalUnitExclusion$OrganizationsEntityPath` /
/// `RemoveIpamOrganizationalUnitExclusion$OrganizationsEntityPath`) is the only member either
/// shape has, so an entry without one names no exclusion at all and is refused with
/// `MissingParameter`. A path that IS given is held to the FORM the member documents — "Build
/// the path for the OU(s) using Amazon Web Services Organizations IDs separated by a `/`",
/// beginning with the organization ID (`o-…`) — rather than to the Organizations tree, which
/// this emulator does not hold. The exclusions are a SET
/// (`IpamResourceDiscovery$OrganizationalUnitExclusions`), so a path named twice in one list
/// says nothing the first mention does not and is kept once, in the order the request named
/// them.
pub fn ipam_organizational_unit_exclusion_paths<'a, E>(
    requested: impl IntoIterator<Item = Option<&'a str>>,
) -> Result<Vec<String>, Scaffolded<E>> {
    let mut paths: Vec<String> = Vec::new();
    for path in requested {
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            return Err(missing_parameter(
                "An organizational unit exclusion must have an organizations entity path",
            ));
        };
        let organization_id = path.split('/').next().unwrap_or_default();
        if !organization_id
            .strip_prefix("o-")
            .is_some_and(|rest| !rest.is_empty())
        {
            return Err(invalid_parameter_value(format!(
                "Value ({path}) for parameter organizationsEntityPath is invalid. An entity \
                 path is built from Amazon Web Services Organizations IDs separated by '/', \
                 beginning with the organization ID."
            )));
        }
        if !paths.iter().any(|held| held == path) {
            paths.push(path.to_string());
        }
    }
    Ok(paths)
}

/// Whether the exclusion `wider` already excludes everything `narrower` does.
///
/// "Include all child OUs by ending the path with `/*`"
/// (`AddIpamOrganizationalUnitExclusion$OrganizationsEntityPath`): a path ending in `*`
/// excludes the organizational unit its prefix names and every unit below it, so it covers
/// any path that starts with that prefix. A path without the wildcard covers only itself.
fn exclusion_covers(wider: &str, narrower: &str) -> bool {
    match wider.strip_suffix('*') {
        Some(prefix) => narrower.starts_with(prefix),
        None => wider == narrower,
    }
}

/// Whether two organizational-unit exclusions exclude the same organizational unit.
///
/// "The resulting set of exclusions must not result in 'overlap', meaning two or more OU
/// exclusions must not exclude the same OU"
/// (`ModifyIpamResourceDiscoveryRequest$AddOrganizationalUnitExclusions`): either path may be
/// the wider of the two, so the covering question ([`exclusion_covers`]) is asked both ways
/// round. The ONE definition of that overlap, so what a request is refused for is exactly what
/// the store refuses to hold.
pub fn ipam_organizational_unit_exclusions_overlap(one: &str, other: &str) -> bool {
    exclusion_covers(one, other) || exclusion_covers(other, one)
}

/// The first overlapping PAIR in `paths`, or `None` when no two of them exclude the same
/// organizational unit.
///
/// Asked of the set a modification would LEAVE BEHIND rather than of the request's own list, so
/// an exclusion that overlaps one the discovery already holds is refused exactly as two
/// overlapping exclusions in one request are.
pub fn overlapping_ipam_organizational_unit_exclusions(paths: &[String]) -> Option<(&str, &str)> {
    paths.iter().enumerate().find_map(|(index, one)| {
        paths[index + 1..]
            .iter()
            .find(|other| ipam_organizational_unit_exclusions_overlap(one, other))
            .map(|other| (one.as_str(), other.as_str()))
    })
}

/// What one `ModifyIpamResourceDiscovery` asks to be changed about a stored IPAM resource
/// discovery.
///
/// A member left `None` here is one the REQUEST did not carry, which leaves the stored value
/// exactly as it was rather than returning it to the default a create would have given it —
/// the same contract [`IpamModification`] has for an IPAM. The operating Regions and the
/// organizational-unit exclusions are each two SETS rather than one value, because the request
/// names the ones to add and the ones to remove instead of the list it wants to end up with.
#[derive(Debug, Clone, Default)]
pub struct IpamResourceDiscoveryModification {
    /// "A resource discovery ID"
    /// (`ModifyIpamResourceDiscoveryRequest$IpamResourceDiscoveryId`).
    pub ipam_resource_discovery_id: String,
    /// "A resource discovery description" (`ModifyIpamResourceDiscoveryRequest$Description`),
    /// or `None` when the request named none.
    pub description: Option<String>,
    /// The Region names of `ModifyIpamResourceDiscoveryRequest$AddOperatingRegions`, already
    /// validated and deduplicated by [`ipam_operating_region_names`].
    pub add_operating_regions: Vec<String>,
    /// The Region names of `ModifyIpamResourceDiscoveryRequest$RemoveOperatingRegions`,
    /// likewise.
    pub remove_operating_regions: Vec<String>,
    /// The entity paths of
    /// `ModifyIpamResourceDiscoveryRequest$AddOrganizationalUnitExclusions`, already validated
    /// and deduplicated by [`ipam_organizational_unit_exclusion_paths`].
    pub add_organizational_unit_exclusions: Vec<String>,
    /// The entity paths of
    /// `ModifyIpamResourceDiscoveryRequest$RemoveOrganizationalUnitExclusions`, likewise.
    pub remove_organizational_unit_exclusions: Vec<String>,
}

impl IpamResourceDiscoveryModification {
    /// The resource discovery this modification leaves behind, from the one it is applied to.
    ///
    /// The ONE definition of what a modification DOES to a discovery, so the figure a handler
    /// charges to the store's byte budget is exactly the one the write stores. Every member the
    /// request did not carry is copied across unchanged, and every member the discovery's
    /// creation derived — its id, its ARN, its owner, the Region it lives in, its tags and
    /// whether it is an IPAM's default discovery — is carried over untouched, since none of
    /// them follows from this request. The state is left as it stands here;
    /// [`ComAmazonawsEc2Amazonec2State::modify_ipam_resource_discovery`] is what moves it, so
    /// no path can store a state the clock knows nothing about.
    pub fn applied_to(&self, discovery: &IpamResourceDiscovery) -> IpamResourceDiscovery {
        let mut applied = discovery.clone();
        if self.description.is_some() {
            applied.description = self.description.clone();
        }
        applied.operating_regions = Some(
            self.operating_regions_after(discovery)
                .into_iter()
                .map(|region_name| IpamOperatingRegion {
                    region_name: Some(region_name),
                })
                .collect(),
        );
        applied.organizational_unit_exclusions = Some(
            self.organizational_unit_exclusions_after(discovery)
                .into_iter()
                .map(|path| IpamOrganizationalUnitExclusion {
                    organizations_entity_path: Some(path),
                })
                .collect(),
        );
        applied
    }

    /// The Region names the discovery operates in once this modification is applied: the ones
    /// it holds now, less the ones to remove, plus the ones to add.
    ///
    /// "IPAM only discovers and monitors resources in the Amazon Web Services Regions you
    /// select as operating Regions" (`IpamResourceDiscovery$OperatingRegions`) — a SET, so a
    /// Region already held is added no second time and one the discovery does not hold is
    /// removed without effect, and the Region names it already reports keep the order they
    /// were stored in so an addition is reported after them. The reading
    /// [`IpamModification::operating_regions_after`] has of an IPAM's list, on the component
    /// that does the discovering.
    pub fn operating_regions_after(&self, discovery: &IpamResourceDiscovery) -> Vec<String> {
        let mut regions: Vec<String> = discovery
            .operating_regions
            .iter()
            .flatten()
            .filter_map(|operating| operating.region_name.clone())
            .filter(|held| !self.remove_operating_regions.contains(held))
            .collect();
        for added in &self.add_operating_regions {
            if !regions.iter().any(|held| held == added) {
                regions.push(added.clone());
            }
        }
        regions
    }

    /// The organizational units the discovery excludes once this modification is applied: the
    /// ones it excludes now, less the ones to remove, plus the ones to add.
    ///
    /// The exclusions are a SET on the same terms the operating Regions are
    /// ([`Self::operating_regions_after`]): a path already excluded is added no second time, a
    /// path the discovery does not exclude is removed without effect, and the paths already
    /// stored keep their order so an addition is reported after them.
    pub fn organizational_unit_exclusions_after(
        &self,
        discovery: &IpamResourceDiscovery,
    ) -> Vec<String> {
        let mut paths: Vec<String> = discovery
            .organizational_unit_exclusions
            .iter()
            .flatten()
            .filter_map(|exclusion| exclusion.organizations_entity_path.clone())
            .filter(|held| !self.remove_organizational_unit_exclusions.contains(held))
            .collect();
        for added in &self.add_organizational_unit_exclusions {
            if !paths.iter().any(|held| held == added) {
                paths.push(added.clone());
            }
        }
        paths
    }
}

/// The caller-chosen bytes of a stored IPAM resource discovery that a
/// `ModifyIpamResourceDiscovery` can change: its description, the names of the Regions it
/// operates in and the entity paths it excludes — exactly the share
/// [`ipam_resource_discovery_payload_bytes`] charges a create for the first two, the third
/// being a list only a modification ever fills.
///
/// The ONE definition of that charge, on the terms [`ipam_modifiable_bytes`] states for an
/// IPAM, so what [`ComAmazonawsEc2Amazonec2State::modify_ipam_resource_discovery`] gives back
/// for the record it replaces is the same number a later modification of the replacement gives
/// back for it. The discovery's tags, its client token and the fixed per-record overhead are
/// deliberately NOT counted: no modification changes them, so counting them would charge and
/// refund the same figure twice.
pub fn ipam_resource_discovery_modifiable_bytes(discovery: &IpamResourceDiscovery) -> usize {
    let regions: usize = discovery
        .operating_regions
        .iter()
        .flatten()
        .filter_map(|operating| operating.region_name.as_deref())
        .map(str::len)
        .sum();
    let exclusions: usize = discovery
        .organizational_unit_exclusions
        .iter()
        .flatten()
        .filter_map(|exclusion| exclusion.organizations_entity_path.as_deref())
        .map(str::len)
        .sum();
    discovery
        .description
        .as_deref()
        .unwrap_or_default()
        .len()
        .saturating_add(regions)
        .saturating_add(exclusions)
}

impl ComAmazonawsEc2Amazonec2State {
    /// Apply one `ModifyIpamResourceDiscovery` to the resource discovery it names and answer
    /// the record it leaves behind — or `None` when this store holds no discovery of that id
    /// and nothing was written.
    ///
    /// The ONE writer of such a modification, the counterpart of [`Self::modify_ipam`] for the
    /// component that does the discovering, so what the operation answers is the stored record
    /// a later `DescribeIpamResourceDiscoveries` of the same discovery reports. What the
    /// modification CHANGES is [`IpamResourceDiscoveryModification::applied_to`]; what this
    /// adds is everything the store owns:
    ///
    /// * the discovery is left in the NON-TERMINAL `modify-in-progress` state
    ///   ([`IPAM_STATE_MODIFY_IN_PROGRESS`], a member of `IpamResourceDiscoveryState`) with the
    ///   move to [`IPAM_STATE_MODIFY_COMPLETE`] recorded in
    ///   [`Self::ipam_resource_discovery_modify_complete_at`] one [`TRANSITION_DELAY`] out and
    ///   applied by [`Self::materialize_due_transitions`], so a caller acting straight after
    ///   the call still sees the transient state and nothing is slept for;
    /// * the store's byte budget gives back what the replaced record held and is charged what
    ///   the new one holds ([`ipam_resource_discovery_modifiable_bytes`]), so the budget tracks
    ///   exactly the caller-chosen text that is stored.
    ///
    /// A caller must have asked [`Self::would_exceed_stored_bytes_after_refund`] first: this
    /// method is the single write path, and it is not where a request is refused.
    pub fn modify_ipam_resource_discovery(
        &mut self,
        modification: &IpamResourceDiscoveryModification,
    ) -> Option<IpamResourceDiscovery> {
        let discovery_id = modification.ipam_resource_discovery_id.clone();
        let current = self.ipam_resource_discoveries.get(&discovery_id)?.clone();
        let mut applied = modification.applied_to(&current);
        applied.state = Some(IPAM_STATE_MODIFY_IN_PROGRESS.to_string());

        self.release_stored_bytes(ipam_resource_discovery_modifiable_bytes(&current));
        self.add_stored_bytes(ipam_resource_discovery_modifiable_bytes(&applied));

        self.ipam_resource_discoveries
            .insert(discovery_id.clone(), applied.clone());
        self.ipam_resource_discovery_modify_complete_at
            .insert(discovery_id, Instant::now() + TRANSITION_DELAY);
        Some(applied)
    }

    /// Apply every resource discovery modification `now` owes: a discovery a
    /// `ModifyIpamResourceDiscovery` left `modify-in-progress` is `modify-complete` once its
    /// due instant has passed, whether or not anybody called again.
    ///
    /// The discovery's member of the clock-owed moves [`Self::materialize_due_transitions`]
    /// applies, on the same terms the IPAM's own modification is applied on: the record is
    /// moved only OUT of the state the modification left it in, so one something else has
    /// since moved is left alone.
    pub(super) fn materialize_due_ipam_resource_discovery_modifications(&mut self, now: Instant) {
        let discoveries = &mut self.ipam_resource_discoveries;
        self.ipam_resource_discovery_modify_complete_at
            .retain(|discovery_id, due_at| {
                if now < *due_at {
                    return true;
                }
                if let Some(discovery) = discoveries.get_mut(discovery_id) {
                    if discovery.state.as_deref() == Some(IPAM_STATE_MODIFY_IN_PROGRESS) {
                        discovery.state = Some(IPAM_STATE_MODIFY_COMPLETE.to_string());
                    }
                }
                // The transition is applied once; nothing is owed on this discovery any more.
                false
            });
    }
}
