// SPDX-License-Identifier: CC0-1.0

//! WHICH of the names the catalog holds for an address component a result
//! reports: the choice a request's `AddressNamesMode` member makes.
//!
//! "Specifies how address names are returned. If not set, the service returns
//! normalized (official) names by default. … When set to `Administrative`, the
//! service returns the official administrative names for address components.
//! `Administrative` currently applies only to addresses in the United States"
//! (`GeocodeRequest$AddressNamesMode`), so the member picks a NAMING and the
//! components come back under it.

use super::*;

/// The `AddressNamesMode` value that asks for administrative names: the only value
/// GetPlace and ReverseGeocode model, and the administrative one of Geocode's two
/// (`GEOCODE_ADDRESS_NAMES_MODE_VALUES`, `GET_PLACE_ADDRESS_NAMES_MODE_VALUES` and
/// `REVERSE_GEOCODE_ADDRESS_NAMES_MODE_VALUES` in `ops::types::shared_types`).
pub const ADDRESS_NAMES_MODE_ADMINISTRATIVE: &str = "Administrative";

/// The `Country$Code2` of the country administrative naming applies to:
/// "`Administrative` currently applies only to addresses in the United States".
const ADMINISTRATIVE_COUNTRY_CODE2: &str = "US";

/// How the address components of a result are NAMED.
///
/// The naming is a property of the ADDRESS, not of the operation: every operation
/// that reports an `Address` reports it under one of these, and the three that
/// model `AddressNamesMode` let the request choose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AddressNaming {
    /// "If not set, the service returns normalized (official) names by default":
    /// each component reports the name the catalog holds for it, which for a
    /// sub-region is "name for the county or sub-region" (`Address$SubRegion$Name`)
    /// — what the area is CALLED, without the administrative division word its
    /// display title writes beside it.
    #[default]
    Normalized,
    /// "The service returns the official administrative names for address
    /// components": a component whose administrative name differs from its bare
    /// name reports the administrative one. In the United States that is the
    /// county, named by its division word ("King County" for the county of King);
    /// every other component of a US address is already held under its official
    /// administrative name, so this naming leaves it alone.
    Administrative,
}

/// The naming a request asked for, from the `AddressNamesMode` member it sent.
///
/// A request that sends no member asks for the default normalized naming. So does
/// one sending `Matched` — the second value Geocode's enum carries, which asks for
/// names "based on the input query rather than official names": that is a
/// projection of the QUERY onto a result rather than a choice among the names a
/// record holds, so this record-level naming does not make it.
impl From<Option<&str>> for AddressNaming {
    fn from(mode: Option<&str>) -> Self {
        match mode {
            Some(mode) if mode == ADDRESS_NAMES_MODE_ADMINISTRATIVE => Self::Administrative,
            _ => Self::Normalized,
        }
    }
}

impl AddressRecord {
    /// This address with its components named as `naming` asks for them.
    ///
    /// Administrative naming folds the sub-region's division word into its name,
    /// so the component reports the administrative name
    /// ([`AddressRecord::sub_region_display`]) and no longer carries the word
    /// separately — the display name of the place that IS this sub-region is that
    /// same administrative name, so its `Title` and `Label` are unchanged.
    ///
    /// An address outside the United States, and one whose sub-region is its own
    /// administrative name already (a federal district, a city that IS the
    /// county-equivalent, a name a language writes no division word beside), is
    /// returned unchanged under every naming.
    pub fn named(self, naming: AddressNaming) -> Self {
        if naming != AddressNaming::Administrative
            || self.country_code2 != ADMINISTRATIVE_COUNTRY_CODE2
            || self.sub_region_division.is_empty()
        {
            return self;
        }
        Self {
            sub_region_name: self.sub_region_display(),
            sub_region_division: String::new(),
            ..self
        }
    }
}
