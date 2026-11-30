// SPDX-License-Identifier: CC0-1.0

//! The published reference data the read-only map and place payloads serve, end
//! to end over the wire: the sprite sheet's offsets document, the style
//! descriptor's source attribution, and the place a text search resolves its
//! query to.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is
//! a separate HTTP request against one shared engine: the document a read
//! answers with is derived from the resource an earlier call PERSISTED.
//!
//! The rules these suites assert, each over a table that spans what it
//! generalises over rather than the one case a recording covers:
//!
//! * a sprite read's offsets document publishes one entry per icon the map's own
//!   style declares and no others, each naming the rectangle that icon occupies
//!   in the PNG served beside it;
//! * a style descriptor's `sources.<source>.attribution` is the provider's full
//!   legal credit — an anchor to the page that provider publishes its data
//!   attributions on, labelled with the provider the map reports — rather than a
//!   placeholder label;
//! * a text search answers the place its `Text` NAMES: the result's
//!   `Place.Municipality` and `Place.Label` describe that place, the answer
//!   changes with the query, and text naming a locality the provider does not
//!   hold is not answered by some other place in the same region;
//! * a `Place.Label` is the provider's formatted address of the record — the
//!   region in the short form an address of its country is written with, and the
//!   postal code only on the street-address line.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_location_locationservice::state;

use crate::harness::{call, call_bytes, create_map, emulator, published_styles, style_descriptor};

/// The pixel ratios the sprite files are published at, with the two file names
/// of each.
///
/// Source: the `GetMapSpritesRequest$FileName` member doc — "sprites.png
/// sprites@2x.png for high pixel density displays" and "sprites.json
/// sprites@2x.json".
const SPRITE_RATIOS: [(u64, &str, &str); 2] = [
    (1, "sprites.png", "sprites.json"),
    (2, "sprites@2x.png", "sprites@2x.json"),
];

/// The attribution a recorded style descriptor carries for an Esri-backed map,
/// verbatim.
///
/// Source: recorded behaviour of `GetMapStyleDescriptor` — the anchor to Esri's
/// data-attributions page followed by the data providers that contribute to the
/// basemap, ending with the OpenStreetMap credit.
const RECORDED_ESRI_ATTRIBUTION: &str = "<a style='color:#0073bb;' \
     href='https://www.esri.com/en-us/legal/terms/data-attributions'>Esri</a>, TomTom, Garmin, \
     FAO, NOAA, USGS, \u{a9} OpenStreetMap";

/// One icon's rectangle, as the offsets document reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: u64,
    y: u64,
    width: u64,
    height: u64,
    pixel_ratio: u64,
    sdf: bool,
}

/// The icons the published asset of `style` declares, in their own name order.
fn declared_icons(style: &str) -> Vec<&'static str> {
    let published = state::published_styles::published_style(style)
        .unwrap_or_else(|| panic!("style {style:?} must have a published asset"));
    let mut names: Vec<&'static str> = published
        .sprite_icons
        .iter()
        .map(|icon| icon.name)
        .collect();
    names.sort_unstable();
    names
}

/// The offsets document of `map`'s sheet, keyed by icon name in name order.
async fn offsets(
    router: &MultiServiceRouter,
    case: &str,
    map: &str,
    file: &str,
) -> Vec<(String, Rect)> {
    let served = call_bytes(router, "GET", &format!("/maps/v0/maps/{map}/sprites/{file}")).await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: the offsets document must be served, got {} {:?}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    let document: Value = serde_json::from_slice(&served.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the offsets document must be JSON, got {error}: {:?}",
            String::from_utf8_lossy(&served.body)
        )
    });
    let object = document.as_object().unwrap_or_else(|| {
        panic!("case {case:?}: the offsets document must be an object, got {document}")
    });
    let number = |entry: &Value, member: &str| -> u64 {
        entry
            .get(member)
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                panic!("case {case:?}: every entry carries {member}, got {entry}")
            })
    };
    let mut entries: Vec<(String, Rect)> = object
        .iter()
        .map(|(icon, entry)| {
            (
                icon.clone(),
                Rect {
                    x: number(entry, "x"),
                    y: number(entry, "y"),
                    width: number(entry, "width"),
                    height: number(entry, "height"),
                    pixel_ratio: number(entry, "pixelRatio"),
                    sdf: entry.get("sdf").and_then(Value::as_bool).unwrap_or_else(|| {
                        panic!("case {case:?}: every entry carries sdf, got {entry}")
                    }),
                },
            )
        })
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries
}

/// The sheet of `map` at `file`, decoded as `(width, height, rgba)`.
async fn sheet(
    router: &MultiServiceRouter,
    case: &str,
    map: &str,
    file: &str,
) -> (u32, u32, Vec<u8>) {
    let served = call_bytes(router, "GET", &format!("/maps/v0/maps/{map}/sprites/{file}")).await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: the sheet must be served, got {} {:?}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    let decoder = png::Decoder::new(served.body.as_slice());
    let mut reader = decoder
        .read_info()
        .unwrap_or_else(|error| panic!("case {case:?}: the sheet must be a PNG, got {error}"));
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .unwrap_or_else(|error| panic!("case {case:?}: the PNG frame must decode, got {error}"));
    buffer.truncate(info.buffer_size());
    (info.width, info.height, buffer)
}

/// Whether the pixel at `(x, y)` of a decoded RGBA raster is fully opaque.
fn drawn_at(width: u32, rgba: &[u8], x: u32, y: u32) -> bool {
    let offset = (y as usize * width as usize + x as usize) * 4;
    rgba.get(offset + 3).copied() == Some(u8::MAX)
}

/// The icon names a recorded offsets document publishes, each a 64-pixel square
/// image reported with `sdf` false.
///
/// Source: recorded behaviour of `GetMapSprites` for a map whose style is
/// sourced from Esri. The offsets in that recording are one packing of the
/// sheet, so only the NAMES are pinned here; where each image sits is asserted
/// against the PNG served beside it.
const RECORDED_SPRITE_ICONS: [&str; 3] = [
    "Special area of interest/Rock or gravel",
    "Water area/Ice mass",
    "Water area/Swamp or marsh",
];

/// One pixel ratio's pair of published sprite files, as they were served: the
/// sheet's size and the rectangles its offsets document reports.
#[derive(Debug)]
struct ServedSheet {
    width: u32,
    height: u32,
    entries: Vec<(String, Rect)>,
}

/// RULE: the offsets document publishes one entry per icon the map's own style
/// declares and no others, and each entry names the rectangle that icon really
/// occupies in the PNG served beside it.
///
/// The rows span every style the catalog publishes whose basemap is drawn from
/// vector data — so every data provider — at both published pixel ratios.
#[tokio::test]
async fn the_offsets_document_publishes_one_entry_per_icon_the_style_declares() {
    let router = emulator();
    let rows: Vec<(&str, &str)> = published_styles()
        .into_iter()
        .filter(|(style, _, _)| !crate::harness::raster_basemap(style))
        .map(|(style, provider, _)| (style, provider))
        .collect();
    assert!(
        rows.len() > 1,
        "the catalog must publish more than one vector style for this rule to be read over a \
         family, got {rows:?}"
    );

    for (index, (style, provider)) in rows.into_iter().enumerate() {
        let map = format!("icons.{index}_{style}");
        create_map(&router, &map, style).await;
        let declared = declared_icons(style);
        assert!(
            !declared.is_empty(),
            "case {style:?}: the published asset must declare the icons its sheet carries"
        );

        let mut by_ratio: Vec<ServedSheet> = Vec::new();
        for (ratio, sheet_file, index_file) in SPRITE_RATIOS {
            let case = format!("{style} of {provider} at ratio {ratio}");
            let entries = offsets(&router, &case, &map, index_file).await;
            let (width, height, rgba) = sheet(&router, &case, &map, sheet_file).await;

            // One entry per declared icon, keyed by the icon's own name, and
            // nothing the style does not declare.
            let keys: Vec<&str> = entries.iter().map(|(icon, _)| icon.as_str()).collect();
            assert_eq!(
                keys, declared,
                "case {case:?}: expected an entry for every declared icon {declared:?}, got \
                 {keys:?}"
            );

            for (icon, rect) in &entries {
                assert_eq!(
                    rect.pixel_ratio, ratio,
                    "case {case:?}: icon {icon:?} must report pixelRatio {ratio}, got {rect:?}"
                );
                assert!(
                    !rect.sdf,
                    "case {case:?}: icon {icon:?} is a colour image rather than a \
                     signed-distance field, got {rect:?}"
                );
                assert!(
                    rect.width > 0 && rect.height > 0,
                    "case {case:?}: icon {icon:?} must occupy a rectangle, got {rect:?}"
                );
                assert!(
                    rect.x + rect.width <= u64::from(width)
                        && rect.y + rect.height <= u64::from(height),
                    "case {case:?}: icon {icon:?} rectangle {rect:?} must lie inside the \
                     {width}x{height} sheet"
                );
                // The rectangle is where the icon is DRAWN: a pattern image
                // covers its whole rectangle, so its corners are painted.
                for (x, y) in [
                    (rect.x, rect.y),
                    (rect.x + rect.width - 1, rect.y + rect.height - 1),
                ] {
                    assert!(
                        drawn_at(width, &rgba, x as u32, y as u32),
                        "case {case:?}: icon {icon:?} must be drawn at ({x}, {y}) of the paired \
                         sheet, which its rectangle {rect:?} claims"
                    );
                }
            }

            // The icons tile the sheet: no two rectangles overlap, so each one
            // addresses its own image.
            for (icon, rect) in &entries {
                for (other_icon, other) in &entries {
                    if icon == other_icon {
                        continue;
                    }
                    let apart = rect.x + rect.width <= other.x
                        || other.x + other.width <= rect.x
                        || rect.y + rect.height <= other.y
                        || other.y + other.height <= rect.y;
                    assert!(
                        apart,
                        "case {case:?}: icons {icon:?} {rect:?} and {other_icon:?} {other:?} must \
                         not overlap on the sheet"
                    );
                }
            }
            by_ratio.push(ServedSheet {
                width,
                height,
                entries,
            });
        }

        // The `@2x` files are the same layout at twice the scale, so one
        // document describes the sheet it is paired with at either ratio.
        let base = &by_ratio[0];
        let wide = &by_ratio[1];
        assert_eq!(
            (wide.width, wide.height),
            (base.width * 2, base.height * 2),
            "case {style:?}: the @2x sheet must be the same layout at twice the size, got {}x{} \
             against {}x{}",
            wide.width,
            wide.height,
            base.width,
            base.height
        );
        for ((icon, base_rect), (_, wide_rect)) in base.entries.iter().zip(&wide.entries) {
            assert_eq!(
                (wide_rect.x, wide_rect.y, wide_rect.width, wide_rect.height),
                (
                    base_rect.x * 2,
                    base_rect.y * 2,
                    base_rect.width * 2,
                    base_rect.height * 2
                ),
                "case {style:?}: icon {icon:?}'s @2x rectangle must be exactly twice its 1x \
                 rectangle {base_rect:?}, got {wide_rect:?}"
            );
        }

        // The recorded row of the table: a sheet of this plane publishes the
        // icons a recording names, so a renderer reading one of those names out
        // of a style finds its rectangle.
        let keys: Vec<&str> = base
            .entries
            .iter()
            .map(|(icon, _)| icon.as_str())
            .collect();
        for recorded in RECORDED_SPRITE_ICONS {
            assert!(
                keys.contains(&recorded),
                "case {style:?}: the sheet must publish the recorded icon {recorded:?}, got \
                 {keys:?}"
            );
        }
    }
}

/// RULE: a style descriptor's source attribution is the provider's full legal
/// credit — an anchor to the page that provider publishes its data attributions
/// on, labelled with the provider the map reports — and not a placeholder label.
///
/// The rows span every style the catalog publishes, so every data provider and
/// both tile formats; the Esri row is pinned against the recorded credit
/// verbatim.
#[tokio::test]
async fn a_sources_attribution_is_the_providers_full_credit() {
    let router = emulator();
    for (index, (style, provider, _)) in published_styles().into_iter().enumerate() {
        let map = format!("credit.{index}_{style}");
        create_map(&router, &map, style).await;
        let case = format!("{style} of {provider}");
        let document = style_descriptor(&router, &map).await;
        let sources = document
            .get("sources")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("case {case:?}: the style carries sources, got {document}"));
        assert_eq!(
            sources.len(),
            1,
            "case {case:?}: the style declares the map's own tiles as its one source, got \
             {sources:?}"
        );
        let credit = sources
            .values()
            .next()
            .and_then(|source| source.get("attribution"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the source carries an attribution, got {document}"))
            .to_string();

        assert!(
            credit.contains("<a ") && credit.contains("</a>"),
            "case {case:?}: a client parses the attribution's anchor for the provider's \
             attributions page, got {credit:?}"
        );
        assert!(
            credit.contains("href='https://"),
            "case {case:?}: the anchor must lead to the provider's own page, got {credit:?}"
        );
        assert!(
            credit.contains(&format!(">{provider}</a>")),
            "case {case:?}: the anchor must be labelled with the provider the map reports, got \
             {credit:?}"
        );
        assert_ne!(
            credit,
            format!("\u{a9} {provider}"),
            "case {case:?}: a bare provider label is not the provider's attribution"
        );
        if provider == "Esri" {
            assert_eq!(
                credit, RECORDED_ESRI_ATTRIBUTION,
                "case {case:?}: expected the recorded Esri credit, got {credit:?}"
            );
        }

        // The credit belongs to the provider's published basemap, so a second
        // read of it answers the same string.
        let again = style_descriptor(&router, &map).await;
        assert_eq!(
            again.pointer("/sources").map(|sources| sources.to_string()),
            document.pointer("/sources").map(|sources| sources.to_string()),
            "case {case:?}: a repeat read must answer the same sources"
        );
    }
}

/// One text search against `index`, as its `Results` list.
async fn search(router: &MultiServiceRouter, case: &str, index: &str, text: &str) -> Vec<Value> {
    let answer = call(
        router,
        "POST",
        &format!("/places/v0/indexes/{index}/search/text"),
        Some(json!({ "Text": text })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the search must be served, got {} {:?}",
        answer.status, answer.body
    );
    answer
        .json()
        .get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: a search answers a Results list, got {:?}", answer.body))
        .clone()
}

/// Create the place index `name` against `provider`.
async fn create_index(router: &MultiServiceRouter, name: &str, provider: &str) {
    let created = call(
        router,
        "POST",
        "/places/v0/indexes",
        Some(json!({ "IndexName": name, "DataSource": provider })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {name:?}/{provider:?}: the place index must be created, got {} {:?}",
        created.status, created.body
    );
}

/// One member of a result's `Place`.
fn place_member(case: &str, result: &Value, member: &str) -> String {
    result
        .pointer(&format!("/Place/{member}"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the result's Place carries {member}, got {result}"))
        .to_string()
}

/// RULE: a text search answers the place its `Text` names — the result's
/// `Place.Municipality` and `Place.Label` describe that place — so the answer
/// changes with the query, and text naming a locality the provider does not hold
/// is answered by nothing rather than by another place in the same region.
///
/// The rows span the forms a locality query takes (the bare name, the name with
/// its region, a name in another language) across four countries, and two
/// localities no record holds whose region several records lie in.
#[tokio::test]
async fn a_text_search_answers_the_locality_its_text_names() {
    let router = emulator();
    create_index(&router, "named-places", "Esri").await;

    // (the query, the municipality it names)
    let rows: [(&str, &str); 9] = [
        ("Spokane", "Spokane"),
        ("Spokane, Washington", "Spokane"),
        ("Tacoma, Washington", "Tacoma"),
        ("Portland, Oregon", "Portland"),
        ("Seattle, Washington", "Seattle"),
        ("Melbourne, Victoria", "Melbourne"),
        ("Munich", "Munich"),
        ("M\u{fc}nchen", "Munich"),
        ("Osaka", "Osaka"),
    ];

    let mut answered: Vec<(&str, String)> = Vec::new();
    for (query, municipality) in rows {
        let results = search(&router, query, "named-places", query).await;
        let first = results
            .first()
            .unwrap_or_else(|| panic!("case {query:?}: expected the locality to be answered"));
        let reported = place_member(query, first, "Municipality");
        assert_eq!(
            reported, municipality,
            "case {query:?}: expected the municipality {municipality:?}, got {reported:?}"
        );
        let label = place_member(query, first, "Label");
        assert!(
            label.starts_with(municipality),
            "case {query:?}: expected a label naming {municipality:?} first, got {label:?}"
        );
        answered.push((query, label));
    }

    // The answer follows the query: no two of the localities asked for were
    // answered with the same place.
    for (query, label) in &answered {
        for (other_query, other_label) in &answered {
            if query == other_query || label == other_label {
                continue;
            }
            assert_ne!(
                label, other_label,
                "case {query:?}: the answer must follow the query, but {other_query:?} was \
                 answered with the same place"
            );
        }
    }
    let distinct = {
        let mut labels: Vec<&String> = answered.iter().map(|(_, label)| label).collect();
        labels.sort();
        labels.dedup();
        labels.len()
    };
    assert!(
        distinct >= 7,
        "the nine queries name eight distinct localities, so the answers cannot all be one \
         place, got {distinct} distinct labels in {answered:?}"
    );

    // A locality the provider does not hold is answered by nothing: a place
    // that merely lies in the region the text mentioned is not a place the text
    // named.
    for (query, region_holds) in [
        ("Yakima, Washington", "Spokane, Tacoma and Seattle"),
        ("Bergen, Bavaria", "Munich"),
    ] {
        let results = search(&router, query, "named-places", query).await;
        let labels: Vec<String> = results
            .iter()
            .map(|result| place_member(query, result, "Label"))
            .collect();
        assert!(
            labels.is_empty(),
            "case {query:?}: the region holds {region_holds}, but none of them is the place the \
             text named, got {labels:?}"
        );
    }
}

/// RULE: a label is the provider's formatted address of the record — see the
/// suite above — and the text a geocode reads it against is bounded by the
/// model: `SearchPlaceIndexForTextRequest$Text` is `@length 1..200`
/// (`smithy_query(query="shape",shape="SearchPlaceIndexForTextRequest")`), so a
/// query at that bound is searched and one past it is refused as a bad field,
/// which is what keeps the work one query costs a constant of the model.
///
/// The rows are the published bound itself, one character past it, and the
/// shallow bound.
#[tokio::test]
async fn the_text_a_geocode_reads_is_bounded_by_its_modelled_length() {
    let router = emulator();
    create_index(&router, "bounded-text", "Esri").await;

    // (case, the text's length, whether the search is served)
    let rows: [(&str, usize, bool); 3] = [
        ("the shallow bound", 1, true),
        ("the published maximum", 200, true),
        ("one character past the maximum", 201, false),
    ];

    for (case, length, served) in rows {
        // A term no record names, repeated: the row is about the LENGTH, so the
        // text must not be answered by a place in one row and not in another.
        let text = "z".repeat(length);
        let answer = call(
            &router,
            "POST",
            "/places/v0/indexes/bounded-text/search/text",
            Some(json!({ "Text": text })),
        )
        .await;
        if served {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a text of {length} characters is within the modelled bound, got \
                 {} {:?}",
                answer.status, answer.body
            );
            let results = answer
                .json()
                .get("Results")
                .and_then(Value::as_array)
                .map(Vec::len);
            assert_eq!(
                results,
                Some(0),
                "case {case:?}: text naming no place answers no results, got {:?}",
                answer.body
            );
        } else {
            assert_eq!(
                answer.status, 400,
                "case {case:?}: a text of {length} characters is past the modelled bound, got {} \
                 {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {:?} ({:?})",
                answer.error_code(),
                answer.body
            );
            assert_eq!(
                answer.message(),
                "'Text' must have length at most 200",
                "case {case:?}: expected the modelled length refusal, got {:?}",
                answer.message()
            );
        }
    }
}
/// RULE: a `Place.Label` is the provider's formatted address of the record: its
/// name, its street line, its municipality, its region in the short form an
/// address of that country is written with, the postal code of that street line,
/// then the country — so a locality reads as its own name, region and country,
/// and a street address carries its postal code.
///
/// The rows span a locality and a street-addressed place in a country whose
/// addresses carry a region code, and the same pair in countries whose addresses
/// do not.
#[tokio::test]
async fn a_label_is_the_providers_formatted_address_of_the_place() {
    let router = emulator();
    create_index(&router, "labelled-places", "Esri").await;

    // (the query, the whole label it is answered with)
    let rows: [(&str, &str); 5] = [
        // A locality of a country addressed by region code: the region is its
        // code and no postal code is named.
        ("Spokane", "Spokane, WA, USA"),
        ("New York", "New York, NY, USA"),
        // A street-addressed place of that country: the postal code belongs to
        // the street line.
        (
            "Space Needle",
            "Space Needle, 400 Broad Street, Seattle, WA, 98109, USA",
        ),
        // A locality and a street-addressed place of countries whose addresses
        // carry the region's own name.
        ("Munich", "Munich, Bavaria, DEU"),
        (
            "Sydney Opera House",
            "Sydney Opera House, Bennelong Point, Sydney, New South Wales, 2000, AUS",
        ),
    ];

    for (query, expected) in rows {
        let results = search(&router, query, "labelled-places", query).await;
        let first = results
            .first()
            .unwrap_or_else(|| panic!("case {query:?}: expected the place to be answered"));
        let label = place_member(query, first, "Label");
        assert_eq!(
            label, expected,
            "case {query:?}: expected the label {expected:?}, got {label:?}"
        );
        // The members beside the label keep the record's own spelling: the
        // region's full name, whatever form the label writes it in.
        let region = place_member(query, first, "Region");
        assert!(
            !region.is_empty(),
            "case {query:?}: the place reports its region, got {first}"
        );
        let postal = first
            .pointer("/Place/PostalCode")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let addressed = first.pointer("/Place/Street").is_some();
        assert_eq!(
            !postal.is_empty() && label.contains(postal),
            addressed,
            "case {query:?}: the postal code belongs to the street-address line, got label \
             {label:?} for postal {postal:?}"
        );
    }
}
