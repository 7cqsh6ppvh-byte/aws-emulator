// SPDX-License-Identifier: CC0-1.0

//! What the `Texture` concept of a frame's composition is read off — and what the DETAIL within a
//! surface decides about it, which is nothing — end to end over the wire (`awsJson1_1`, `POST /`
//! with `X-Amz-Target: RekognitionService.DetectLabels`) through the same [`MultiServiceRouter`]
//! the production emulator mounts.
//!
//! THE RULE UNDER TEST: the concept names the SURFACE of one thing as the frame shows it, so it is
//! established over the share of a frame's own pixels whose measured step is gentler, in every
//! colour channel, than a boundary between two things. What the steepness of a step tells apart is
//! a surface from a boundary, not a surface from nothing: a surface the frame carries SMOOTHLY — a
//! frame drawn flat, the unbroken inside of a wide band — is as much of the concept as one whose
//! grain is coarse, so it is established over every pixel a step was measured at, while a frame
//! whose every step is steep enough to divide it establishes none of it at all. The frame's
//! outermost ring, where a central difference has no pixel on one side, carries no reading either
//! way, so the share is a share of the frame the reading is a reading OF.
//!
//! The rows span what the rule generalises over: how the frame is drawn (flat, a step of one tone
//! per column, a wider drift, steps steep enough to be boundaries, wide bands flat inside, and a
//! drift with boundaries through it), the tone and colour family drawn, the size of the frame and
//! the encoded format. Each row asserts BOTH halves: whether the concept is reported at all, and —
//! where it is — that it is reported at the share the test measures off the same pixels the
//! service read.

use image::{ImageFormat, Rgb, RgbImage};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::face_collections::{bytes_image, call, harness, Reply};
// The frames are drawn, and the two step shares measured, with the kit the measurement suite
// owns, so one frame is drawn one way and one share measured one way for the whole crate.
use crate::measured_labels_cover_every_frame::{encoded, flat, steps, striped, Draw};

/// The concept this suite is about, and the one it must not be confused with.
const TEXTURE: &str = "Texture";
const MONOCHROME: &str = "Monochrome";

/// How far a reported percentage may sit from the one the test measured off the same pixels: the
/// two are the same arithmetic, so only the single precision the wire carries separates them.
const MEASURED_TOLERANCE: f64 = 0.05;

/// The floor of the scale, which narrows nothing away, so every reading the frame established is
/// visible in the answer.
const PERCENT_MIN: f64 = 0.0;

/// One `DetectLabels` call.
async fn detect(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "DetectLabels", body).await
}

/// The `Labels` of a successful answer.
fn labels_of(case: &str, reply: &Reply) -> Vec<Value> {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: DetectLabels answers a frame it can decode, got {} with {:?}",
        reply.status, reply.body
    );
    reply
        .field("Labels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: Labels is present, got {:?}", reply.body))
}

/// The confidence reported for `name`, where it was reported at all.
fn measured(labels: &[Value], name: &str) -> Option<f64> {
    labels
        .iter()
        .find(|label| label.get("Name").and_then(Value::as_str) == Some(name))
        .and_then(|label| label.get("Confidence").and_then(Value::as_f64))
}

/// A frame whose tone steps by `apart` tones every `every` columns: the gentle grain of a surface
/// where `apart` is gentler than a boundary, and a set of boundaries where it is not.
fn stepped(width: u32, height: u32, base: u8, apart: u8, every: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, _| {
        let steps = u32::from(apart) * (x / every.max(1));
        let tone = (u32::from(base) + steps).min(240) as u8;
        Rgb([tone, tone, tone])
    })
}

/// A frame of the same stepped grain with one band of a far tone through its middle: a surface
/// carrying grain AND boundaries, so the two shares are both non-zero.
fn stepped_with_a_band(width: u32, height: u32, base: u8, apart: u8) -> RgbImage {
    let mut frame = stepped(width, height, base, apart, 1);
    for y in (height / 2)..(height / 2 + height / 8).min(height) {
        for x in 0..width {
            frame.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    frame
}

/// RULE: the concept is reported exactly where the frame is the surface of one thing — a step
/// measured, gentler than a boundary — at the share of the frame that is, and is absent from the
/// answer for a frame every step of which divides it.
#[tokio::test]
async fn a_texture_is_reported_for_the_surface_a_frame_carries_and_for_nothing_else() {
    let router = harness();
    // (case, the frame, the format it is submitted in)
    let rows: Vec<(&str, RgbImage, ImageFormat)> = vec![
        (
            // Drawn flat: every step in it is a step of nothing, which is a step within one
            // surface rather than a boundary between two things.
            "a frame drawn flat in one chromatic colour",
            flat(64, 64, [200, 30, 30]),
            ImageFormat::Png,
        ),
        (
            "a larger frame drawn flat in an achromatic colour",
            flat(96, 96, [255, 255, 255]),
            ImageFormat::Png,
        ),
        (
            "a smaller frame drawn flat in a colour two families share a hue with",
            flat(32, 48, [120, 70, 20]),
            ImageFormat::Png,
        ),
        (
            // One tone per column: a surface with grain, everywhere a step can be measured.
            "a frame stepping one tone every column",
            stepped(80, 40, 60, 1, 1),
            ImageFormat::Png,
        ),
        (
            // A wider drift, still gentler than a boundary.
            "a frame stepping four tones every column",
            stepped(80, 40, 60, 4, 1),
            ImageFormat::Png,
        ),
        (
            // Grain on a quarter of the columns and flat between them: the whole of it is still
            // one surface, because none of those steps divides it.
            "a frame stepping two tones every fourth column",
            stepped(80, 40, 60, 2, 4),
            ImageFormat::Png,
        ),
        (
            // Steps steep enough to divide the frame everywhere: what they are is boundaries, so
            // no part of it is the surface of one thing.
            "a finely banded frame of two distant tones",
            striped(120, 120, 2, 40, 215),
            ImageFormat::Png,
        ),
        (
            // Bands thirty rows deep: the unbroken surface of one thing inside, boundaries only
            // at their few edges.
            "a coarsely banded frame of two distant tones",
            striped(120, 120, 30, 40, 215),
            ImageFormat::Png,
        ),
        (
            // Both at once: a drift across the frame with a far band through it.
            "a stepped surface one band's edges divide",
            stepped_with_a_band(96, 64, 60, 2),
            ImageFormat::Png,
        ),
        (
            "the same stepped surface in the other format the service reads",
            stepped(80, 40, 60, 4, 1),
            ImageFormat::Jpeg,
        ),
    ];

    for (case, frame, format) in rows {
        let bytes = encoded(&frame, format);
        let labels = labels_of(
            case,
            &detect(
                &router,
                json!({ "Image": bytes_image(&bytes), "MinConfidence": PERCENT_MIN }),
            )
            .await,
        );
        // The same reading, off the same pixels the service read: a JPEG is decoded before it is
        // measured, so the frame the test measures is the one it submitted only for PNG — for
        // the JPEG row the assertion is the presence of the concept, which the format cannot
        // change for a frame no step of which divides it.
        let (surface, _divided) = steps(&frame);
        let reported = measured(&labels, TEXTURE);
        if surface == 0.0 {
            assert!(
                reported.is_none(),
                "case {case:?}: every step measured in this frame divides it, so no part of it \
                 is the surface of one thing and it is not reported by the concept, got \
                 {reported:?} in {labels:?}"
            );
            continue;
        }
        let Some(reported) = reported else {
            panic!(
                "case {case:?}: the frame is the surface of one thing over {surface} per cent of \
                 itself, so the concept is reported, got {labels:?}"
            );
        };
        if matches!(format, ImageFormat::Png) {
            assert!(
                (reported - surface).abs() <= MEASURED_TOLERANCE,
                "case {case:?}: the concept is reported at the {surface} per cent of the frame \
                 the test measured off the same pixels, got {reported}"
            );
        }
    }
}

/// The DETAIL a surface carries decides nothing about the concept: two frames of one size, one
/// drawn flat and one carrying grain at every pixel, are the surface of one thing over the same
/// share of themselves and are reported at the same confidence — what separates them is a
/// measurement of the pixels themselves, reported under `ImageProperties.Quality.Sharpness`, where
/// the model puts a property of the picture.
#[tokio::test]
async fn the_grain_within_a_surface_decides_nothing_about_the_concept() {
    let router = harness();
    let sharpness_of = |case: &str, reply: &Reply| -> f64 {
        reply
            .field("ImageProperties")
            .and_then(|properties| properties.get("Quality"))
            .and_then(|quality| quality.get("Sharpness"))
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: the sharpness is measured, got {:?}", reply.body))
    };
    // (case, the frame): the same size, drawn with less and less grain.
    let rows: Vec<(&str, RgbImage)> = vec![
        ("grain of four tones a column", stepped(64, 64, 60, 4, 1)),
        ("grain of one tone a column", stepped(64, 64, 60, 1, 1)),
        ("no grain at all", flat(64, 64, [60, 60, 60])),
    ];
    let mut reported: Vec<(f64, f64)> = Vec::new();
    for (case, frame) in rows {
        let bytes = encoded(&frame, ImageFormat::Png);
        let reply = detect(
            &router,
            json!({
                "Image": bytes_image(&bytes),
                "Features": ["GENERAL_LABELS", "IMAGE_PROPERTIES"],
                "MinConfidence": PERCENT_MIN,
            }),
        )
        .await;
        let labels = labels_of(case, &reply);
        let surface = measured(&labels, TEXTURE).unwrap_or_else(|| {
            panic!("case {case:?}: none of these frames carries a boundary, so each is the \
                    surface of one thing, got {labels:?}")
        });
        reported.push((surface, sharpness_of(case, &reply)));
    }
    let (grainy, grainy_sharpness) = reported[0];
    for (surface, sharpness) in &reported[1..] {
        assert!(
            (surface - grainy).abs() <= MEASURED_TOLERANCE,
            "the surface is the same share of two frames of one size however much grain either \
             carries, got {surface} against {grainy}"
        );
        assert!(
            *sharpness < grainy_sharpness,
            "the grain of a surface is what the sharpness of the pixels measures, so less grain \
             measures less sharply, got {sharpness} against {grainy_sharpness}"
        );
    }
}

/// The two concepts are read off different things, so one says nothing about the other: a frame
/// drawn flat is the completest instance of the single colour family there is AND the unbroken
/// surface of one thing, while a frame of two near tones banded finely is covered by one family
/// entirely and is the surface of nothing, every step of it being a boundary.
#[tokio::test]
async fn the_colour_a_frame_carries_decides_nothing_about_its_texture() {
    let router = harness();
    // (case, the frame, whether a surface is established, whether one family covers all of it)
    let rows: Vec<(&str, RgbImage, bool, bool)> = vec![
        (
            "flat, one family covering all of it",
            flat(64, 64, [200, 30, 30]),
            true,
            true,
        ),
        (
            "grain within one family",
            stepped(40, 40, 100, 2, 1),
            true,
            true,
        ),
        (
            "grain across several families",
            stepped(200, 40, 20, 1, 1),
            true,
            false,
        ),
        (
            // Two tones forty levels apart banded two rows at a time: both tones are of one
            // colour family, and every step between them divides the frame.
            "banded finely within one family",
            striped(120, 120, 2, 110, 150),
            false,
            true,
        ),
        (
            // The same fine banding between two distant tones: no surface, and two families
            // splitting the frame between them.
            "banded finely across two families",
            striped(120, 120, 2, 40, 215),
            false,
            false,
        ),
    ];
    for (case, frame, surface, one_family) in rows {
        let bytes = encoded(&frame, ImageFormat::Png);
        let labels = labels_of(
            case,
            &detect(
                &router,
                json!({ "Image": bytes_image(&bytes), "MinConfidence": PERCENT_MIN }),
            )
            .await,
        );
        assert_eq!(
            measured(&labels, TEXTURE).is_some(),
            surface,
            "case {case:?}: expected the surface to be {} in the answer, got {labels:?}",
            if surface { "reported" } else { "absent" }
        );
        assert_eq!(
            measured(&labels, MONOCHROME) == Some(100.0),
            one_family,
            "case {case:?}: expected the single colour family to cover {} of the frame, got \
             {labels:?}",
            if one_family { "all" } else { "part" }
        );
    }
}

/// The invariant, swept over GENERATED frames drawn from a stated seed: a frame drawn flat is
/// reported by the concept at the share of itself a step was measured over, whatever colour and
/// size it comes out at, while the same frame banded two rows at a time between two distant tones
/// — every step of it a boundary — is never reported by it. The seed of a failing case is named by
/// its assertion, so the frame that failed is drawn again from it.
#[tokio::test]
async fn a_swept_flat_frame_is_one_surface_and_a_swept_banded_one_is_none() {
    let router = harness();
    for case in 0..10_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(case + 1);
        let mut draw = Draw::from(seed);
        let colour = [draw.next_byte(), draw.next_byte(), draw.next_byte()];
        let width = 8 + u32::from(draw.next_byte() % 89);
        let height = 8 + u32::from(draw.next_byte() % 53);

        let drawn = format!("a frame of {width}x{height} drawn flat in {colour:?} from seed {seed}");
        let frame = flat(width, height, colour);
        let labels = labels_of(
            &drawn,
            &detect(
                &router,
                json!({
                    "Image": bytes_image(&encoded(&frame, ImageFormat::Png)),
                    "MinConfidence": PERCENT_MIN,
                }),
            )
            .await,
        );
        let (surface, _divided) = steps(&frame);
        let reported = measured(&labels, TEXTURE);
        assert!(
            reported.is_some_and(|reported| (reported - surface).abs() <= MEASURED_TOLERANCE),
            "case {drawn:?}: a flat frame is the surface of one thing over the {surface} per cent \
             of itself a step was measured over, got {labels:?}"
        );

        let banded_case =
            format!("a frame of {width}x{height} banded two rows at a time from seed {seed}");
        let bytes = encoded(&striped(width, height, 2, 40, 215), ImageFormat::Png);
        let labels = labels_of(
            &banded_case,
            &detect(
                &router,
                json!({ "Image": bytes_image(&bytes), "MinConfidence": PERCENT_MIN }),
            )
            .await,
        );
        assert!(
            measured(&labels, TEXTURE).is_none(),
            "case {banded_case:?}: every step measured in this frame divides it, so no part of it \
             is the surface of one thing, got {labels:?}"
        );
    }
}
