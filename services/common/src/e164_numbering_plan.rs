// SPDX-License-Identifier: CC0-1.0

//! Which COUNTRY a phone number in E.164 form belongs to.
//!
//! Several emulated services take a phone number from a caller and then have to report the
//! country it is in: AWS End User Messaging SMS reports it on every message-sending event it
//! publishes, and any service that prices, routes or applies a country's rules to a number
//! reads the same thing off it. The reading is the number's own leading digits — its E.164
//! COUNTRY CODE — and nothing else, so it lives here once rather than in each service that
//! needs it.
//!
//! Source: the ITU-T Recommendation E.164 assigned country-code list (ITU-T Operational
//! Bulletin "List of ITU-T Recommendation E.164 assigned country codes"), paired with each
//! code's country in ISO 3166-1 alpha-2. Three properties of that list are what make this a
//! lookup rather than a parse:
//!
//! * A country code is 1 to 3 digits ([`MAX_COUNTRY_CODE_DIGITS`]).
//! * The assigned codes are PREFIX-FREE: no assigned code is a prefix of another, which is
//!   why the first code the leading digits match is the only one that can match.
//! * A code is assigned to ONE country, except for the handful several countries share (`1`
//!   across the North American Numbering Plan, `7`, `44`, `61`, `590`, `599`, …). A shared
//!   code's entry names the country the code is assigned to and whose national numbers fill
//!   it, which is the country a number of that code is reported in when nothing narrower than
//!   the code is known.
//!
//! The codes the list assigns to GLOBAL services rather than to countries — `800` and `808`
//! (international freephone and shared cost), `870`/`878`/`881`/`882`/`883` (mobile satellite
//! and networks), `888` (disaster relief), `979` (premium rate) and `991` — are deliberately
//! absent: a number of one of those belongs to no country, so [`iso_country_code`] answers
//! `None` for it rather than naming one.
//!
//! `service-com-amazonaws-connect-amazonconnectservice/src/state.rs` holds this same catalog
//! in the OTHER direction (`COUNTRY_CALLING_CODES`, the calling code of each country its own
//! model's `PhoneNumberCountryCode` enum names), written before this module existed and
//! pinned by that service's own inventory suite; it is to be MIGRATED onto this module in the
//! change that owns that service rather than copied again. Nothing new should restate either
//! direction — call this module.

/// The most digits an E.164 country code carries, so the most leading digits of a number this
/// module has to look at.
pub const MAX_COUNTRY_CODE_DIGITS: usize = 3;

/// The ISO 3166-1 alpha-2 code of the country `phone_number` belongs to, or `None` when its
/// leading digits are no assigned country code at all (an unassigned code, or one of the
/// global-service codes this module's own documentation lists).
///
/// `phone_number` is read as E.164 with or without the leading `+`, which is the form every
/// service's `PhoneNumber`-style member admits; everything after the country code is the
/// national number and is not read. A value carrying anything but digits past an optional `+`
/// names no country.
#[must_use]
pub fn iso_country_code(phone_number: &str) -> Option<&'static str> {
    let digits = phone_number.strip_prefix('+').unwrap_or(phone_number);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // The assigned codes are prefix-free, so the shortest leading run that is an assigned
    // code is the number's country code and no longer run can be another.
    (1..=MAX_COUNTRY_CODE_DIGITS)
        .filter_map(|length| digits.get(..length))
        .find_map(country_of_code)
}

/// The country one assigned E.164 country code belongs to, or `None` when `code` is no
/// assigned code.
#[must_use]
pub fn country_of_code(code: &str) -> Option<&'static str> {
    COUNTRY_CODE_ASSIGNMENTS
        .binary_search_by(|(assigned, _)| assigned.len().cmp(&code.len()).then(assigned.cmp(&code)))
        .ok()
        .and_then(|found| COUNTRY_CODE_ASSIGNMENTS.get(found))
        .map(|(_, country)| *country)
}

/// Every E.164 country code and the country it is assigned to, ordered by code LENGTH and
/// then by the code itself, which is the order [`country_of_code`] searches.
///
/// Source and the three properties this table has: the module documentation. A territory
/// that has no officially assigned ISO 3166-1 alpha-2 code of its own carries the two-letter
/// code in common use for it (`AC` Ascension Island, `XK` Kosovo), because the member these
/// values are reported in is a two-letter country code and those territories hold a country
/// code of their own.
const COUNTRY_CODE_ASSIGNMENTS: &[(&str, &str)] = &[
    // One digit: the North American Numbering Plan, and the plan Russia and Kazakhstan share.
    ("1", "US"),
    ("7", "RU"),
    // Two digits.
    ("20", "EG"),
    ("27", "ZA"),
    ("30", "GR"),
    ("31", "NL"),
    ("32", "BE"),
    ("33", "FR"),
    ("34", "ES"),
    ("36", "HU"),
    ("39", "IT"),
    ("40", "RO"),
    ("41", "CH"),
    ("43", "AT"),
    ("44", "GB"),
    ("45", "DK"),
    ("46", "SE"),
    ("47", "NO"),
    ("48", "PL"),
    ("49", "DE"),
    ("51", "PE"),
    ("52", "MX"),
    ("53", "CU"),
    ("54", "AR"),
    ("55", "BR"),
    ("56", "CL"),
    ("57", "CO"),
    ("58", "VE"),
    ("60", "MY"),
    ("61", "AU"),
    ("62", "ID"),
    ("63", "PH"),
    ("64", "NZ"),
    ("65", "SG"),
    ("66", "TH"),
    ("81", "JP"),
    ("82", "KR"),
    ("84", "VN"),
    ("86", "CN"),
    ("90", "TR"),
    ("91", "IN"),
    ("92", "PK"),
    ("93", "AF"),
    ("94", "LK"),
    ("95", "MM"),
    ("98", "IR"),
    // Three digits.
    ("211", "SS"),
    ("212", "MA"),
    ("213", "DZ"),
    ("216", "TN"),
    ("218", "LY"),
    ("220", "GM"),
    ("221", "SN"),
    ("222", "MR"),
    ("223", "ML"),
    ("224", "GN"),
    ("225", "CI"),
    ("226", "BF"),
    ("227", "NE"),
    ("228", "TG"),
    ("229", "BJ"),
    ("230", "MU"),
    ("231", "LR"),
    ("232", "SL"),
    ("233", "GH"),
    ("234", "NG"),
    ("235", "TD"),
    ("236", "CF"),
    ("237", "CM"),
    ("238", "CV"),
    ("239", "ST"),
    ("240", "GQ"),
    ("241", "GA"),
    ("242", "CG"),
    ("243", "CD"),
    ("244", "AO"),
    ("245", "GW"),
    ("246", "IO"),
    ("247", "AC"),
    ("248", "SC"),
    ("249", "SD"),
    ("250", "RW"),
    ("251", "ET"),
    ("252", "SO"),
    ("253", "DJ"),
    ("254", "KE"),
    ("255", "TZ"),
    ("256", "UG"),
    ("257", "BI"),
    ("258", "MZ"),
    ("260", "ZM"),
    ("261", "MG"),
    ("262", "RE"),
    ("263", "ZW"),
    ("264", "NA"),
    ("265", "MW"),
    ("266", "LS"),
    ("267", "BW"),
    ("268", "SZ"),
    ("269", "KM"),
    ("290", "SH"),
    ("291", "ER"),
    ("297", "AW"),
    ("298", "FO"),
    ("299", "GL"),
    ("350", "GI"),
    ("351", "PT"),
    ("352", "LU"),
    ("353", "IE"),
    ("354", "IS"),
    ("355", "AL"),
    ("356", "MT"),
    ("357", "CY"),
    ("358", "FI"),
    ("359", "BG"),
    ("370", "LT"),
    ("371", "LV"),
    ("372", "EE"),
    ("373", "MD"),
    ("374", "AM"),
    ("375", "BY"),
    ("376", "AD"),
    ("377", "MC"),
    ("378", "SM"),
    ("379", "VA"),
    ("380", "UA"),
    ("381", "RS"),
    ("382", "ME"),
    ("383", "XK"),
    ("385", "HR"),
    ("386", "SI"),
    ("387", "BA"),
    ("389", "MK"),
    ("420", "CZ"),
    ("421", "SK"),
    ("423", "LI"),
    ("500", "FK"),
    ("501", "BZ"),
    ("502", "GT"),
    ("503", "SV"),
    ("504", "HN"),
    ("505", "NI"),
    ("506", "CR"),
    ("507", "PA"),
    ("508", "PM"),
    ("509", "HT"),
    ("590", "GP"),
    ("591", "BO"),
    ("592", "GY"),
    ("593", "EC"),
    ("594", "GF"),
    ("595", "PY"),
    ("596", "MQ"),
    ("597", "SR"),
    ("598", "UY"),
    ("599", "CW"),
    ("670", "TL"),
    ("672", "NF"),
    ("673", "BN"),
    ("674", "NR"),
    ("675", "PG"),
    ("676", "TO"),
    ("677", "SB"),
    ("678", "VU"),
    ("679", "FJ"),
    ("680", "PW"),
    ("681", "WF"),
    ("682", "CK"),
    ("683", "NU"),
    ("685", "WS"),
    ("686", "KI"),
    ("687", "NC"),
    ("688", "TV"),
    ("689", "PF"),
    ("690", "TK"),
    ("691", "FM"),
    ("692", "MH"),
    ("850", "KP"),
    ("852", "HK"),
    ("853", "MO"),
    ("855", "KH"),
    ("856", "LA"),
    ("880", "BD"),
    ("886", "TW"),
    ("960", "MV"),
    ("961", "LB"),
    ("962", "JO"),
    ("963", "SY"),
    ("964", "IQ"),
    ("965", "KW"),
    ("966", "SA"),
    ("967", "YE"),
    ("968", "OM"),
    ("970", "PS"),
    ("971", "AE"),
    ("972", "IL"),
    ("973", "BH"),
    ("974", "QA"),
    ("975", "BT"),
    ("976", "MN"),
    ("977", "NP"),
    ("992", "TJ"),
    ("993", "TM"),
    ("994", "AZ"),
    ("995", "GE"),
    ("996", "KG"),
    ("998", "UZ"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The table [`country_of_code`] binary-searches has to be in the order it searches, and
    /// the codes it holds have to be the shape the plan assigns: 1 to
    /// [`MAX_COUNTRY_CODE_DIGITS`] digits, each assigned once, and no code a prefix of
    /// another.
    #[test]
    fn the_catalog_is_ordered_prefix_free_and_well_formed() {
        for (index, (code, country)) in COUNTRY_CODE_ASSIGNMENTS.iter().enumerate() {
            assert!(
                (1..=MAX_COUNTRY_CODE_DIGITS).contains(&code.len())
                    && code.bytes().all(|byte| byte.is_ascii_digit()),
                "case {code:?}: a country code is 1 to {MAX_COUNTRY_CODE_DIGITS} digits"
            );
            assert!(
                country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_uppercase()),
                "case {code:?}: expected a two-letter country code, got {country:?}"
            );
            if let Some((next, _)) = COUNTRY_CODE_ASSIGNMENTS.get(index + 1) {
                assert!(
                    (code.len(), code) < (next.len(), next),
                    "case {code:?}: the catalog is ordered by code length then code, so \
                     {next:?} must not follow it"
                );
            }
            for (other, _) in COUNTRY_CODE_ASSIGNMENTS {
                assert!(
                    other == code || !other.starts_with(*code),
                    "case {code:?}: the assigned codes are prefix-free, so {other:?} cannot \
                     start with it"
                );
            }
        }
    }

    /// Every entry of the catalog is found by the lookup, through a number of that country.
    #[test]
    fn every_assigned_code_resolves_its_own_country() {
        for (code, country) in COUNTRY_CODE_ASSIGNMENTS {
            let number = format!("+{code}5550123");
            assert_eq!(
                iso_country_code(&number),
                Some(*country),
                "case {number:?}: expected {country:?}"
            );
        }
    }

    /// What names no country: an unassigned code, a global-service code, and a value that is
    /// not a number at all.
    #[test]
    fn a_value_that_names_no_country_resolves_none() {
        for value in [
            "",
            "+",
            "+0",
            "0123456789",
            "+8005550123",
            "+8705550123",
            "+9795550123",
            "+2105550123",
            "+9995550123",
            "+1-206-555-0100",
            "not a number",
        ] {
            assert_eq!(
                iso_country_code(value),
                None,
                "case {value:?}: expected no country"
            );
        }
    }
}
