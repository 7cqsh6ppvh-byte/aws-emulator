// SPDX-License-Identifier: CC0-1.0

use super::*;

/// Every handle the catalog hands out is indexed, and no two attributions
/// share one: GetPlace resolves what the search operations hand out, for the
/// default attribution of every record and for each political view that
/// reattributes one.
#[test]
fn every_seeded_place_is_indexed_under_a_unique_id() {
    let state = ComAmazonawsGeoplacesPlacesserviceState::default();
    let handles: usize = state
        .places
        .iter()
        .map(|place| 1 + place.political_attributions.len())
        .sum();
    assert_eq!(
        state.place_index.len(),
        handles,
        "case index-size: expected one index entry per attribution, got {} for \
             {handles} attributions of {} places",
        state.place_index.len(),
        state.places.len()
    );
    for place in &state.places {
        let found = state.place(&place.place_id);
        assert!(
            found.is_some_and(|record| record.title == place.title),
            "case {}: the index must resolve a place's own id back to it, got {:?}",
            place.title,
            found.map(|record| record.title.clone())
        );
    }
    // A view handle resolves back to the attribution it names, not merely to
    // the record: that is the round trip a client makes with a handle it
    // captured from a result served under a political view.
    for place in &state.places {
        for (view, attribution) in &place.political_attributions {
            let found = state.resolve_place(&attribution.place_id);
            assert!(
                found.is_some_and(|(record, resolved)| record.title == place.title
                    && resolved == Some(view.as_str())),
                "case {}-{view}: expected the view's handle to resolve to that \
                     view's attribution of the place, got {:?}",
                place.title,
                found.map(|(record, resolved)| (
                    record.title.clone(),
                    resolved.map(str::to_string)
                ))
            );
        }
    }
}

/// Every seeded record's handle is place data: the one its row names where the
/// data names one, the derived one where it does not, both in a single token
/// class, and each resolvable back to its own record.
///
/// The rows are the whole seeded catalog, so the rule is asserted over every
/// record rather than over the two the recorded fixtures reach.
#[test]
fn every_seeded_record_carries_the_handle_its_place_data_names() {
    let state = ComAmazonawsGeoplacesPlacesserviceState::default();
    let prefix = place_id_token(&PLACE_ID_VERSION);
    let mut named = Vec::new();
    let mut derived = 0_usize;
    for place in &state.places {
        let would_derive = synthesize_place_id(&place.title, place.position);
        // One token class, whichever source the handle came from: the service's
        // version prefix and the length a derived handle carries.
        assert!(
            place.place_id.starts_with(&prefix)
                && place.place_id.len() == would_derive.len(),
            "case {}: expected a handle of one token class ({prefix}, {} \
                 characters), got {:?}",
            place.title,
            would_derive.len(),
            place.place_id
        );
        if place.place_id == would_derive {
            derived += 1;
        } else {
            named.push(place.title.clone());
        }
        assert!(
            state
                .place(&place.place_id)
                .is_some_and(|record| record.title == place.title),
            "case {}: a record's handle resolves back to that record, got {:?}",
            place.title,
            state.place(&place.place_id).map(|record| record.title.clone())
        );
    }
    assert!(
        !named.is_empty(),
        "case named: the catalog carries the handles its place data names, so \
             some record's handle is not the one derived from its own text"
    );
    assert!(
        derived > 0,
        "case derived: a record whose row names no handle keeps the derived one, \
             got {derived} of {} records",
        state.places.len()
    );
}

/// A distance is symmetric, zero at the same point, and correct to within a
/// percent on a known separation.
#[test]
fn distances_are_symmetric_and_calibrated() {
    let white_house = [-77.036_560, 38.897_957];
    let lincoln_memorial = [-77.050_143, 38.889_248];
    let there = distance_metres(white_house, lincoln_memorial);
    let back = distance_metres(lincoln_memorial, white_house);
    assert_eq!(
        there, back,
        "case symmetry: expected equal distances, got {there} and {back}"
    );
    assert_eq!(
        distance_metres(white_house, white_house),
        0,
        "case identity: a point is zero metres from itself"
    );
    // One degree of latitude is ~111.2 km on the sphere used above.
    let degree = distance_metres([0.0, 0.0], [0.0, 1.0]);
    assert!(
        (111_000..=111_400).contains(&degree),
        "case one-degree-of-latitude: expected ~111.2 km, got {degree} m"
    );
}

/// Every entry of the hand-carried ISO 3166-1 register is well formed, listed
/// once, and resolvable from either of its forms; a code the register assigns
/// to no country resolves to nothing.
///
/// The checked entries are ones no request in this service's issues names, so
/// the table is a register and not a list fitted to a recorded value.
#[test]
fn the_country_code_register_is_well_formed() {
    let mut alpha2: Vec<&str> = ISO_3166_1_COUNTRIES.iter().map(|(code, _)| *code).collect();
    let mut alpha3: Vec<&str> = ISO_3166_1_COUNTRIES.iter().map(|(_, code)| *code).collect();
    for (code, length) in [(&mut alpha2, 2_usize), (&mut alpha3, 3)] {
        for entry in code.iter() {
            assert!(
                entry.len() == length
                    && entry.chars().all(|character| character.is_ascii_uppercase()),
                "case {entry}: every code is {length} uppercase ASCII letters"
            );
        }
        let listed = code.len();
        code.sort_unstable();
        code.dedup();
        assert_eq!(
            code.len(),
            listed,
            "case duplicates: a country is listed once, got {listed} entries and \
                 {} distinct codes",
            code.len()
        );
    }

    for (alpha2, alpha3) in [("NZ", "NZL"), ("MA", "MAR"), ("IN", "IND"), ("KM", "COM")] {
        assert_eq!(
            (country_alpha3(alpha2), country_alpha3(alpha3)),
            (Some(alpha3), Some(alpha3)),
            "case {alpha2}: both forms of a country resolve to its alpha-3 code"
        );
    }
    for unassigned in ["ZZ", "ZZZ", "XX", "QQQ"] {
        assert!(
            country_alpha3(unassigned).is_none(),
            "case {unassigned}: a code the register assigns to no country resolves \
                 to nothing, got {:?}",
            country_alpha3(unassigned)
        );
    }
}

/// A position outside the World Geodetic System range the modeled `Position`
/// documents is no position at all, whatever its length.
#[test]
fn a_position_outside_the_wgs84_range_is_not_a_position() {
    for inside in [
        [0.0, 0.0],
        [180.0, 90.0],
        [-180.0, -90.0],
        [33.859_39, 45.714_2],
    ] {
        assert!(
            is_wgs84(inside),
            "case {inside:?}: a position on or inside the published bounds is one"
        );
    }
    for outside in [
        [180.000_001, 0.0],
        [-180.000_001, 0.0],
        [0.0, 90.000_001],
        [0.0, -90.000_001],
        [1.0e9, 0.0],
        [f64::NAN, 0.0],
        [0.0, f64::INFINITY],
    ] {
        assert!(
            !is_wgs84(outside),
            "case {outside:?}: a pair outside the WGS 84 range is no position"
        );
    }
}

/// A `BoundingBox` is two coordinates, so each of its corners is held to the same
/// WGS 84 contract a `Position` is: a box is taken only when both corners are
/// coordinates, whichever of the four doubles leaves the range, and the
/// antimeridian-crossing box (west east of east) is still an area.
#[test]
fn a_bounding_box_corner_outside_the_wgs84_range_is_no_box() {
    for inside in [
        [-180.0, -90.0, 180.0, 90.0],
        [170.0, -10.0, -170.0, 10.0],
        [2.352_2, 48.856_6, 2.352_2, 48.856_6],
    ] {
        assert_eq!(
            bounding_box(&inside),
            Some(inside),
            "case {inside:?}: a box of real coordinates is a box"
        );
    }
    for outside in [
        [-180.000_001, -10.0, 10.0, 10.0],
        [-10.0, -10.0, 180.000_001, 10.0],
        [-10.0, -90.000_001, 10.0, 10.0],
        [-10.0, -10.0, 10.0, 90.000_001],
        [-500.0, -500.0, 500.0, 500.0],
        [f64::NAN, f64::NAN, f64::NAN, f64::NAN],
        [-10.0, -10.0, f64::INFINITY, 10.0],
    ] {
        assert!(
            bounding_box(&outside).is_none(),
            "case {outside:?}: a box with a corner that is no coordinate is no box, \
             got {:?}",
            bounding_box(&outside)
        );
    }
    for wrong_length in [vec![-10.0, -10.0, 10.0], vec![-10.0, -10.0, 10.0, 10.0, 0.0]] {
        assert!(
            bounding_box(&wrong_length).is_none(),
            "case {wrong_length:?}: a box is exactly four doubles"
        );
    }
}

/// A page token resumes only the operation and query that issued it.
#[test]
fn a_page_token_is_bound_to_its_operation_and_query() {
    let token = encode_page_token("SearchText", "fingerprint", 3);
    assert_eq!(
        decode_page_token(&token, "SearchText", "fingerprint"),
        Some(3),
        "case own-token: a token must resume at the offset it carries"
    );
    assert!(
        decode_page_token(&token, "SearchNearby", "fingerprint").is_none(),
        "case foreign-operation: a SearchText token must not resume SearchNearby"
    );
    assert!(
        decode_page_token(&token, "SearchText", "other").is_none(),
        "case foreign-query: a token must not resume a different query"
    );
    assert!(
        decode_page_token("not-a-token", "SearchText", "fingerprint").is_none(),
        "case garbage: an unparseable token must be refused"
    );
}
