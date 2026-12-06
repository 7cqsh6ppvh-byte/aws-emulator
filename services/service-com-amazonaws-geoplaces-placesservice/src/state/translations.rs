// SPDX-License-Identifier: CC0-1.0

//! The names an address component is KNOWN by: what a request asking for
//! translations of that component gets back beside the one name the component
//! itself reports.
//!
//! "Specifies which address components to include translations for. Translations
//! include all name variants and alternative names for the requested fields in all
//! available languages. Valid values are District, Locality, Region, and SubRegion"
//! (`GeocodeRequest$AddressTranslations`), and the slot they come back in is "all
//! name translations and alternative names for the requested address fields in all
//! available languages" (`GeocodeResultItem$Translations`).
//!
//! So the member names COMPONENTS, and for each of them the response reports every
//! name the catalog holds for that component OF THE RESULT'S OWN ADDRESS:
//!
//! * the PRIMARY names — the name the entry's own language gives the component
//!   ([`AddressRecord::language`]) and the name each language variant gives it
//!   ([`AddressRecord::names_by_language`]), one per available language;
//! * the ALTERNATIVE names — the other names the catalog's own record for that very
//!   area is known by: its title, its alternate names and its localized titles
//!   ([`PlaceRecord::alternate_names`], [`PlaceRecord::titles_by_language`]).
//!
//! The two sets are the two `AdminNames` groups the modeled list holds (`len 1..2`),
//! told apart by their `Preference`. A component the result's address does not name
//! has no name to report, so it is absent, and so is the whole structure for a
//! request that asked for no translations at all.
//!
//! The translations are a property of the AREA, not of the request's rendering: they
//! list every available language whatever `Language` asked the result's text to be
//! rendered in, and whatever naming `AddressNamesMode` chose for the component
//! itself ([`AddressNaming`]). A `TranslationName` member the catalog records
//! nothing for — whether a name is a transliteration rather than a translation — is
//! absent rather than guessed.

use super::*;
use crate::ops::types::{AdminNames, TranslationDetails, TranslationName};

/// The address components translations may be asked for, COARSEST FIRST, which are
/// also the members `TranslationDetails` carries.
///
/// SOURCE: `com.amazonaws.geoplaces#AddressTranslationComponent`
/// (`ADDRESS_TRANSLATION_COMPONENT_VALUES` in `ops::types::shared_types`): District,
/// Locality, Region, SubRegion.
pub const TRANSLATED_COMPONENTS: [&str; 4] = ["Region", "SubRegion", "Locality", "District"];

/// `AdminNames$Preference`: "indicates the preference level of the administrative
/// name" — the group holding the names the component is primarily known by.
///
/// SOURCE: `com.amazonaws.geoplaces#AdminNamesPreference`
/// (`ADMIN_NAMES_PREFERENCE_VALUES` in `ops::types::shared_types`).
pub const PREFERENCE_PRIMARY: &str = "Primary";

/// See [`PREFERENCE_PRIMARY`]: the group holding the component's other names.
pub const PREFERENCE_ALTERNATIVE: &str = "Alternative";

/// `TranslationName$Type` for the name a language of its own writes: the component's
/// base name in that language.
///
/// SOURCE: `com.amazonaws.geoplaces#TranslationNameType`
/// (`TRANSLATION_NAME_TYPE_VALUES` in `ops::types::shared_types`).
const NAME_TYPE_BASE_NAME: &str = "BaseName";

/// See [`NAME_TYPE_BASE_NAME`]: the name ANOTHER language gives the component —
/// what an exonym is.
const NAME_TYPE_EXONYM: &str = "Exonym";

/// See [`NAME_TYPE_BASE_NAME`]: another name the same area is known by, beside the
/// name its own language gives it.
const NAME_TYPE_SYNONYM: &str = "Synonym";

/// The name this address holds for one address component, or `None` where the
/// address names no such component.
fn component_name(address: &AddressRecord, component: &str) -> Option<String> {
    let name = match component {
        "Region" => address.region_name.clone(),
        "SubRegion" => address.sub_region_name.clone(),
        "Locality" => address.locality.clone(),
        "District" => address.district.clone().unwrap_or_default(),
        _ => String::new(),
    };
    (!name.is_empty()).then_some(name)
}

/// The name ONE language variant gives an address component, or `None` where that
/// variant renames nothing at that component.
fn variant_name(names: &AddressNames, component: &str) -> Option<String> {
    let name = match component {
        "Region" => names.region_name.clone(),
        "SubRegion" => names.sub_region_name.clone(),
        "Locality" => names.locality.clone(),
        "District" => names.district.clone(),
        _ => None,
    };
    name.filter(|name| !name.is_empty())
}

/// The AREA one address names down to `component`: that component's name and the
/// name of every level above it, so the catalog's record FOR THAT AREA is told apart
/// from a homonym in another country, region or settlement.
///
/// `None` when the address does not name the component, or when `component` is not
/// one translations can be asked for.
fn area_key(address: &AddressRecord, component: &str) -> Option<Vec<String>> {
    component_name(address, component)?;
    // The country is named by its code, which no language renames.
    let mut key = vec![address.country_code2.clone()];
    for level in TRANSLATED_COMPONENTS {
        key.push(component_name(address, level).unwrap_or_default());
        if level == component {
            return Some(key);
        }
    }
    None
}

/// One name of a component, reported once per `(value, language)` pair: the same
/// name written by two languages is two variants, while one language writing it
/// twice is one.
fn dedup(names: &mut Vec<TranslationName>) {
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    names.retain(|name| {
        let key = (name.value.clone(), name.language.clone());
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
}

/// A `TranslationName` of `value`, written in `language` where one is known.
fn translation_name(
    value: String,
    language: Option<&str>,
    name_type: &str,
    primary: bool,
) -> TranslationName {
    TranslationName {
        value,
        language: language
            .filter(|language| !language.is_empty())
            .map(str::to_string),
        r#type: name_type.to_string(),
        primary: Some(primary),
        // Whether a name is a transliteration rather than a native-script
        // translation is not something this catalog records, so the member is
        // absent.
        transliterated: None,
    }
}

/// The PRIMARY names of one address component: the name the entry's own language
/// gives it, and the name each language variant gives it. `None` when the address
/// names no such component.
fn primary_names(address: &AddressRecord, component: &str) -> Option<Vec<TranslationName>> {
    let own = component_name(address, component)?;
    let mut names = vec![translation_name(
        own,
        Some(address.language.as_str()),
        NAME_TYPE_BASE_NAME,
        true,
    )];
    for (tag, variant) in &address.names_by_language {
        // A variant RENAMES a component the record holds; it never adds one, so a
        // variant naming nothing at this component contributes nothing.
        let Some(value) = variant_name(variant, component) else {
            continue;
        };
        // A variant held under the entry's OWN language tag is a second name in
        // that language rather than the one it is primarily known by there, which
        // is the record's own text.
        let own_language = tag.eq_ignore_ascii_case(&address.language);
        let name_type = if own_language {
            NAME_TYPE_BASE_NAME
        } else {
            NAME_TYPE_EXONYM
        };
        names.push(translation_name(value, Some(tag), name_type, !own_language));
    }
    dedup(&mut names);
    Some(names)
}

impl ComAmazonawsGeoplacesPlacesserviceState {
    /// `Translations` for one result: the names the catalog holds for each address
    /// component the request asked translations for, under the political view the
    /// result is served in.
    ///
    /// `None` when the request asked for none — the member "specifies which address
    /// components to include translations for", so a request naming no component
    /// asks for no translations — and when the result's address names none of the
    /// components it did ask for.
    pub fn translations_of(
        &self,
        place: &PlaceRecord,
        political_view: Option<&str>,
        requested: &[String],
    ) -> Option<TranslationDetails> {
        if requested.is_empty() {
            return None;
        }
        let address = place.address_in(political_view);
        // A component named more than once is still one component, and a value the
        // model does not name selects none.
        let group = |component: &str| {
            requested
                .iter()
                .any(|asked| asked == component)
                .then(|| self.admin_names(address, political_view, component))
                .flatten()
        };
        let details = TranslationDetails {
            region: group("Region"),
            sub_region: group("SubRegion"),
            locality: group("Locality"),
            district: group("District"),
        };
        let reported = [
            &details.region,
            &details.sub_region,
            &details.locality,
            &details.district,
        ]
        .iter()
        .any(|group| group.is_some());
        reported.then_some(details)
    }

    /// The `AdminNamesList` of one address component: its primary names, and the
    /// alternative ones where the catalog holds another name for that area.
    fn admin_names(
        &self,
        address: &AddressRecord,
        political_view: Option<&str>,
        component: &str,
    ) -> Option<Vec<AdminNames>> {
        let primary = primary_names(address, component)?;
        let alternative = self.alternative_names(address, political_view, component, &primary);
        let mut groups = vec![AdminNames {
            names: primary,
            preference: Some(PREFERENCE_PRIMARY.to_string()),
        }];
        if !alternative.is_empty() {
            groups.push(AdminNames {
                names: alternative,
                preference: Some(PREFERENCE_ALTERNATIVE.to_string()),
            });
        }
        Some(groups)
    }

    /// The ALTERNATIVE names of one address component: the other names the
    /// catalog's own record for that area is known by — its title, its alternate
    /// names and the names other languages give it — under the same political view
    /// the result is served in, since a view that reattributes an area files it
    /// under its own divisions.
    ///
    /// A name the primary group already reports is not an alternative name of the
    /// component: it IS the component's name in that language. An area the catalog
    /// holds no record of, and one whose record is known by no other name, has no
    /// alternatives, so the group is left out rather than repeating the primary one.
    fn alternative_names(
        &self,
        address: &AddressRecord,
        political_view: Option<&str>,
        component: &str,
        primary: &[TranslationName],
    ) -> Vec<TranslationName> {
        let Some(area) = area_key(address, component) else {
            return Vec::new();
        };
        // The record that IS this component sits at the granularity its level
        // names ([`COMPONENT_GRANULARITY`]).
        let Some(place_types) = COMPONENT_GRANULARITY
            .iter()
            .find(|(level, _)| *level == component)
            .map(|(_, place_types)| *place_types)
        else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for candidate in &self.places {
            if !place_types.contains(&candidate.place_type.as_str()) {
                continue;
            }
            if area_key(candidate.address_in(political_view), component).as_ref() != Some(&area) {
                continue;
            }
            // The record's title is its own text, so it is written in the language
            // the record itself is written in, whatever view attributes the area.
            names.push(translation_name(
                candidate.title.clone(),
                Some(candidate.address.language.as_str()),
                NAME_TYPE_SYNONYM,
                false,
            ));
            for alternate in &candidate.alternate_names {
                // An alternate name is held without a language: it is the name the
                // area is commonly searched by, whoever writes it.
                names.push(translation_name(
                    alternate.clone(),
                    None,
                    NAME_TYPE_SYNONYM,
                    false,
                ));
            }
            for (tag, localized) in &candidate.titles_by_language {
                names.push(translation_name(
                    localized.clone(),
                    Some(tag),
                    NAME_TYPE_EXONYM,
                    false,
                ));
            }
        }
        names.retain(|name| !primary.iter().any(|known| known.value == name.value));
        dedup(&mut names);
        names
    }
}
