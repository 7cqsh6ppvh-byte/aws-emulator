// SPDX-License-Identifier: CC0-1.0

//! What this service's answers ANNOUNCE as their media type.
//!
//! RULE: an answer whose body is the JSON document the `restJson1` renderer produced
//! announces that document's media type WITH the character set those bytes are encoded in
//! — `application/json; charset=utf-8` — while an answer whose media type the MODEL binds
//! as an output member (`ContentType` on the map plane's reads) announces the value that
//! operation computed, and an answer carrying no document announces no encoding for one.
//!
//! The parameter is a fact of the recorded wire rather than of the model: a `restJson1`
//! body is UTF-8 by the protocol's own definition, so the parameter names the encoding the
//! bytes already use, and a client that decodes a body by the character set the response
//! declares — falling back to a platform default when none is declared — mis-reads any
//! non-ASCII text in it.
//!
//! The rows below span what the rule generalises over: the method and the shape of the
//! call (a create carrying a body, a read with none, a list, a forecast), the status class
//! of the answer (a success, a refusal, a no-content answer), and whether the operation's
//! own output binds the media-type header.
//!
//! Each case is a separate HTTP request through the shared harness
//! (`crate::harness::call_raw`), so what is read is the header a client receives.

use serde_json::{json, Value};

use crate::harness::{
    call_raw, create_map, emulator, encode, RawAnswer, ACCOUNT, REGION, STYLE_CONTENT_TYPE,
    TILE_CONTENT_TYPE,
};

/// The media type a `restJson1` document of this service is announced under: the protocol's
/// own media type, carrying the character set the body is encoded in.
const JSON_WITH_CHARSET: &str = "application/json; charset=utf-8";

/// The media type the protocol trait implies on its own, which is what an answer carrying
/// no document, and a refusal, is announced under.
const BARE_JSON: &str = "application/json";

/// The collection every case of this suite reads.
const COLLECTION: &str = "announced-media-type";

/// One answer's media type, or `None` when it announced none.
fn announced(answer: &RawAnswer) -> Option<String> {
    answer.header("content-type")
}

/// One case: a call to make, and what its answer must announce.
struct Row {
    about: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// The status the call must answer at, so a row cannot pass by failing differently
    /// from the way it means to.
    status: u16,
    announced: Option<&'static str>,
}

/// RULE (success path): the rendered JSON document is announced with its charset; a
/// modelled media type and an answer with no document are left as they are.
#[tokio::test]
async fn every_rendered_json_document_announces_its_charset() {
    let router = emulator();
    let map = "announced-media-type-map";
    create_map(&router, map, "VectorEsriStreets").await;

    let created = call_raw(
        &router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": COLLECTION })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the collection must be created, got {} {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    assert_eq!(
        announced(&created).as_deref(),
        Some(JSON_WITH_CHARSET),
        "a create's document is announced with its charset, got {:?}",
        announced(&created)
    );
    let arn = serde_json::from_slice::<Value>(&created.body)
        .ok()
        .and_then(|body| {
            body.get("CollectionArn")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            format!("arn:aws:geo:{REGION}:{ACCOUNT}:geofence-collection/{COLLECTION}")
        });

    let rows = vec![
        Row {
            about: "a read whose body is the rendered document",
            method: "GET",
            path: format!("/geofencing/v0/collections/{COLLECTION}"),
            body: None,
            status: 200,
            announced: Some(JSON_WITH_CHARSET),
        },
        Row {
            about: "a list whose body is the rendered document",
            method: "POST",
            path: "/geofencing/v0/list-collections".to_string(),
            body: Some(json!({})),
            status: 200,
            announced: Some(JSON_WITH_CHARSET),
        },
        Row {
            about: "a forecast whose body is the rendered document",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            body: Some(json!({
                "DeviceState": { "Position": [0.0, 0.0], "Speed": 36.0 },
                "TimeHorizonMinutes": 10.0,
                "DistanceUnit": "Kilometers",
                "SpeedUnit": "KilometersPerHour",
            })),
            status: 200,
            announced: Some(JSON_WITH_CHARSET),
        },
        Row {
            about: "a forecast of an empty collection, whose document carries an empty list",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            body: Some(json!({ "DeviceState": { "Position": [10.0, 10.0] } })),
            status: 200,
            announced: Some(JSON_WITH_CHARSET),
        },
        Row {
            about: "a refusal of a request this service's own rules reject",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            body: Some(json!({
                "DeviceState": { "Position": [0.0, 0.0], "Speed": 36.0 },
                "TimeHorizonMinutes": 10.0,
                "DistanceUnit": "Kilometers",
                "SpeedUnit": "MilesPerHour",
            })),
            status: 400,
            announced: Some(BARE_JSON),
        },
        Row {
            about: "a refusal naming a collection that is not stored",
            method: "GET",
            path: "/geofencing/v0/collections/announced-media-type-absent".to_string(),
            body: None,
            status: 404,
            announced: Some(BARE_JSON),
        },
        Row {
            about: "a mutation whose answer carries no content",
            method: "POST",
            path: format!("/tags/{}", encode(&arn)),
            body: Some(json!({ "Tags": { "team": "maps" } })),
            status: 204,
            announced: Some(BARE_JSON),
        },
        Row {
            about: "a map read whose output binds the media type itself",
            method: "GET",
            path: format!("/maps/v0/maps/{map}/style-descriptor"),
            body: None,
            status: 200,
            announced: Some(STYLE_CONTENT_TYPE),
        },
        Row {
            about: "a tile read whose output binds a media type of its own",
            method: "GET",
            path: format!("/maps/v0/maps/{map}/tiles/0/0/0"),
            body: None,
            status: 200,
            announced: Some(TILE_CONTENT_TYPE),
        },
    ];

    for row in rows {
        let case = row.about;
        let answer = call_raw(&router, row.method, &row.path, row.body).await;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected HTTP {}, got {} {:?}",
            row.status,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            announced(&answer).as_deref(),
            row.announced,
            "case {case:?}: expected content-type {:?}, got {:?}",
            row.announced,
            announced(&answer)
        );
    }
}

/// RULE: announcing the charset changes nothing else about the answer — the document a
/// client parses out of it is the same one, and it really is UTF-8 text.
///
/// The case carries non-ASCII text through the payload (a geofence id and a geofence
/// property value are both free text), which is exactly what a client decoding by the
/// declared charset reads.
#[tokio::test]
async fn the_announced_charset_describes_the_document_the_answer_carries() {
    let router = emulator();
    let collection = "announced-media-type-utf8";
    let geofence = "zone-Ø-Ṃ";
    let created = call_raw(
        &router,
        "POST",
        "/geofencing/v0/collections",
        Some(json!({ "CollectionName": collection })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the collection must be created, got {} {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );

    let stored = call_raw(
        &router,
        "PUT",
        &format!(
            "/geofencing/v0/collections/{collection}/geofences/{}",
            encode(geofence)
        ),
        Some(json!({
            "Geometry": { "Circle": { "Center": [0.0, 0.0], "Radius": 1_000.0 } },
            "GeofenceProperties": { "label": "Grüße, 世界" },
        })),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "the geofence must be stored, got {} {:?}",
        stored.status,
        String::from_utf8_lossy(&stored.body)
    );

    let forecast = call_raw(
        &router,
        "POST",
        &format!("/geofencing/v0/collections/{collection}/forecast-geofence-events"),
        Some(json!({ "DeviceState": { "Position": [0.0, 0.0] } })),
    )
    .await;
    assert_eq!(
        forecast.status, 200,
        "the forecast must be served, got {} {:?}",
        forecast.status,
        String::from_utf8_lossy(&forecast.body)
    );
    assert_eq!(
        announced(&forecast).as_deref(),
        Some(JSON_WITH_CHARSET),
        "the forecast's document is announced with its charset, got {:?}",
        announced(&forecast)
    );
    let text = std::str::from_utf8(&forecast.body).unwrap_or_else(|error| {
        panic!("the announced charset must describe the bytes: {error}");
    });
    let body: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("the document must parse: {error}: {text:?}"));
    let events = body
        .get("ForecastedEvents")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the forecast reports its events, got {body}"));
    let reported = events
        .iter()
        .filter_map(|event| event.get("GeofenceId").and_then(Value::as_str))
        .collect::<Vec<&str>>();
    assert_eq!(
        reported,
        vec![geofence],
        "the geofence's own id must come back through the announced encoding, got {reported:?}"
    );
    let label = events
        .first()
        .and_then(|event| event.get("GeofenceProperties"))
        .and_then(|properties| properties.get("label"))
        .and_then(Value::as_str);
    assert_eq!(
        label,
        Some("Grüße, 世界"),
        "the property's text must come back unchanged, got {label:?}"
    );
}
