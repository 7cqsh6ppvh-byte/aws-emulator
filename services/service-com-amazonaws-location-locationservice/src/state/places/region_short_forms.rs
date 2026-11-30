// SPDX-License-Identifier: CC0-1.0

//! How a region is written in a formatted address label.
//!
//! `Place$Region` is "A name for an area or geographical division, such as a
//! province or state name", and that is the name a place REPORTS. A formatted
//! label is the provider's addressed form of the place, and an address of some
//! countries is written with the region's short code rather than its name:
//! recorded behaviour of the Places plane is that the label of a place in the
//! United States carries its state's two-letter code where the `Region` member
//! carries the state's full name.
//!
//! The table below is therefore keyed by country, and holds the one country this
//! plane's records are addressed that way in. A region of any other country \u2014 or
//! a region this table does not name \u2014 is written in the label exactly as the
//! record reports it, so nothing is abbreviated on a guess.

/// The two-letter code each United States region is addressed by.
///
/// Source: the ISO 3166-2:US subdivision codes, which are the two-letter state,
/// district and territory codes a United States postal address is written with.
/// Keyed by the region name a record carries.
const UNITED_STATES_REGION_CODES: [(&str, &str); 57] = [
    ("Alabama", "AL"),
    ("Alaska", "AK"),
    ("American Samoa", "AS"),
    ("Arizona", "AZ"),
    ("Arkansas", "AR"),
    ("California", "CA"),
    ("Colorado", "CO"),
    ("Connecticut", "CT"),
    ("Delaware", "DE"),
    ("District of Columbia", "DC"),
    ("Florida", "FL"),
    ("Georgia", "GA"),
    ("Guam", "GU"),
    ("Hawaii", "HI"),
    ("Idaho", "ID"),
    ("Illinois", "IL"),
    ("Indiana", "IN"),
    ("Iowa", "IA"),
    ("Kansas", "KS"),
    ("Kentucky", "KY"),
    ("Louisiana", "LA"),
    ("Maine", "ME"),
    ("Maryland", "MD"),
    ("Massachusetts", "MA"),
    ("Michigan", "MI"),
    ("Minnesota", "MN"),
    ("Mississippi", "MS"),
    ("Missouri", "MO"),
    ("Montana", "MT"),
    ("Nebraska", "NE"),
    ("Nevada", "NV"),
    ("New Hampshire", "NH"),
    ("New Jersey", "NJ"),
    ("New Mexico", "NM"),
    ("New York", "NY"),
    ("North Carolina", "NC"),
    ("North Dakota", "ND"),
    ("Northern Mariana Islands", "MP"),
    ("Ohio", "OH"),
    ("Oklahoma", "OK"),
    ("Oregon", "OR"),
    ("Pennsylvania", "PA"),
    ("Puerto Rico", "PR"),
    ("Rhode Island", "RI"),
    ("South Carolina", "SC"),
    ("South Dakota", "SD"),
    ("Tennessee", "TN"),
    ("Texas", "TX"),
    ("United States Minor Outlying Islands", "UM"),
    ("Utah", "UT"),
    ("Vermont", "VT"),
    ("Virgin Islands", "VI"),
    ("Virginia", "VA"),
    ("Washington", "WA"),
    ("West Virginia", "WV"),
    ("Wisconsin", "WI"),
    ("Wyoming", "WY"),
];

/// The ISO 3166 alpha-3 code of the one country whose regions this plane
/// addresses by code.
const UNITED_STATES: &str = "USA";

/// How `region` of `country` is written in a formatted label: its short code
/// where an address of that country is written with one, and the region's own
/// name everywhere else.
pub fn region_short_form<'a>(country: &str, region: &'a str) -> &'a str {
    if country != UNITED_STATES {
        return region;
    }
    UNITED_STATES_REGION_CODES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(region))
        .map_or(region, |(_, code)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every code of the table is the two-letter form an address is written
    /// with, and no two regions are addressed by the same code.
    #[test]
    fn every_region_code_is_a_distinct_two_letter_code() {
        let mut seen: Vec<&str> = Vec::new();
        for (region, code) in UNITED_STATES_REGION_CODES {
            assert!(
                code.len() == 2 && code.chars().all(|letter| letter.is_ascii_uppercase()),
                "region {region:?}: expected a two-letter upper-case code, got {code:?}"
            );
            assert!(
                !seen.contains(&code),
                "region {region:?}: the code {code:?} already addresses another region"
            );
            seen.push(code);
        }
    }

    /// A region is abbreviated only where an address of that country is written
    /// with a code, and only when the table names the region.
    #[test]
    fn a_region_is_abbreviated_only_where_an_address_is_written_with_a_code() {
        // (country, region, the form a label writes it in)
        let rows: [(&str, &str, &str); 6] = [
            // A state of the country this plane addresses by code, written in
            // the case a record carries and in another case.
            ("USA", "New York", "NY"),
            ("USA", "oregon", "OR"),
            ("USA", "District of Columbia", "DC"),
            // A region no code addresses stays as the record reports it.
            ("USA", "Terra Incognita", "Terra Incognita"),
            // Another country's region is never abbreviated, even when its name
            // is also a United States region's.
            ("CAN", "British Columbia", "British Columbia"),
            ("AUS", "Washington", "Washington"),
        ];
        for (country, region, expected) in rows {
            let written = region_short_form(country, region);
            assert_eq!(
                written, expected,
                "case {country:?}/{region:?}: expected {expected:?}, got {written:?}"
            );
        }
    }
}
