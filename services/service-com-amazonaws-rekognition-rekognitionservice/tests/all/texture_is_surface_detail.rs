// SPDX-License-Identifier: CC0-1.0

//! What the `Texture` concept of a frame's composition is read off, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.DetectLabels`) through the same
//! [`MultiServiceRouter`] the production emulator mounts.
//!
//! THE RULE UNDER TEST: a texture is the DETAIL within a surface — a surface one sees the grain of
//! — so the concept is established over the share of a frame's own pixels carrying a step that was
//! measured, was gentler, in every colour channel, than a boundary between two things, and was
//! steeper than nothing at all. A frame whose neighbouring pixels are identical carries no detail
//! anywhere in it, so it establishes NONE of the concept and is not reported by it, however
//! completely one colour family covers it; a frame whose every step is steep enough to divide it
//! establishes none of it either, because what those steps are is boundaries. The concept is
//! therefore not the absence of a boundary: it is the presence of detail.
//!
//! The rows span what the rule generalises over: the detail drawn (none at all, a step of one
//! tone per column, a wider drift, steps steep enough to be boundaries, and a mix of a drift
//! with boundaries through it), the tone and colour family drawn, the size of the frame and the
//! encoded format. Each row asserts BOTH halves: whether the concept is reported at all, and —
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

/// A frame whose tone steps by `apart` tones every `every` columns: the detail of a surface where
/// `apart` is gentler than a boundary, and a set of boundaries where it is not.
fn stepped(width: u32, height: u32, base: u8, apart: u8, every: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, _| {
        let steps = u32::from(apart) * (x / every.max(1));
        let tone = (u32::from(base) + steps).min(240) as u8;
        Rgb([tone, tone, tone])
    })
}

/// A frame of the same stepped detail with one band of a far tone through its middle: a surface
/// carrying detail AND boundaries, so the two shares are both non-zero.
fn stepped_with_a_band(width: u32, height: u32, base: u8, apart: u8) -> RgbImage {
    let mut frame = stepped(width, height, base, apart, 1);
    for y in (height / 2)..(height / 2 + height / 8).min(height) {
        for x in 0..width {
            frame.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    frame
}

/// RULE: the concept is reported exactly where the frame carries detail — a step measured,
/// gentler than a boundary and steeper than nothing — at the share of the frame carrying it, and
/// is absent from the answer for a frame that carries none.
#[tokio::test]
async fn a_texture_is_reported_for_the_detail_a_frame_carries_and_for_nothing_else() {
    let router = harness();
    // (case, the frame, the format it is submitted in)
    let rows: Vec<(&str, RgbImage, ImageFormat)> = vec![
        (
            // No detail at all: every neighbour is the same tone, so no step is measured
            // anywhere in the frame.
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
            // One tone per column: detail everywhere a step can be measured.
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
            // Detail on a quarter of the columns: the share is what the reading measures, not
            // whether a frame is smooth.
            "a frame stepping two tones every fourth column",
            stepped(80, 40, 60, 2, 4),
            ImageFormat::Png,
        ),
        (
            // Steps steep enough to divide the frame: what they are is boundaries, so no part
            // of it is a textured surface.
            "a finely banded frame of two distant tones",
            striped(120, 120, 2, 40, 215),
            ImageFormat::Png,
        ),
        (
            // Bands thirty rows deep: flat inside, boundaries at their edges.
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
        // change for a frame drawn with detail everywhere.
        let (textured, _divided) = steps(&frame);
        let reported = measured(&labels, TEXTURE);
        if textured == 0.0 {
            assert!(
                reported.is_none(),
                "case {case:?}: this frame carries no detail for a texture to be read in, so it \
                 is not reported by the concept, got {reported:?} in {labels:?}"
            );
            continue;
        }
        let Some(reported) = reported else {
            panic!(
                "case {case:?}: the frame carries detail over {textured} per cent of itself, so \
                 the concept is reported, got {labels:?}"
            );
        };
        if matches!(format, ImageFormat::Png) {
            assert!(
                (reported - textured).abs() <= MEASURED_TOLERANCE,
                "case {case:?}: the concept is reported at the {textured} per cent of the frame \
                 the test measured off the same pixels, got {reported}"
            );
        }
    }
}

/// The two concepts are read off different things, so one says nothing about the other: a frame
/// drawn flat is the completest instance of the single colour family there is and no instance of
/// a texture at all, while a frame carrying detail within one family is reported by both.
#[tokio::test]
async fn the_colour_a_frame_carries_decides_nothing_about_its_texture() {
    let router = harness();
    // (case, the frame, whether a texture is established, whether one family covers all of it)
    let rows: Vec<(&str, RgbImage, bool, bool)> = vec![
        (
            "flat, one family covering all of it",
            flat(64, 64, [200, 30, 30]),
            false,
            true,
        ),
        (
            "detail within one family",
            stepped(40, 40, 100, 2, 1),
            true,
            true,
        ),
        (
            "detail across several families",
            stepped(200, 40, 20, 1, 1),
            true,
            false,
        ),
    ];
    for (case, frame, textured, one_family) in rows {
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
            textured,
            "case {case:?}: expected the texture to be {} in the answer, got {labels:?}",
            if textured { "reported" } else { "absent" }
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
/// never reported by a texture, whatever colour and size it comes out at, while the same frame
/// with one tone of detail stepped across it always is. The seed of a failing case is named by
/// its assertion, so the frame that failed is drawn again from it.
#[tokio::test]
async fn a_swept_flat_frame_carries_no_texture_and_a_swept_stepped_one_does() {
    let router = harness();
    for case in 0..10_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(case + 1);
        let mut draw = Draw::from(seed);
        let colour = [draw.next_byte(), draw.next_byte(), draw.next_byte()];
        let width = 8 + u32::from(draw.next_byte() % 89);
        let height = 8 + u32::from(draw.next_byte() % 53);

        let drawn = format!("a frame of {width}x{height} drawn flat in {colour:?} from seed {seed}");
        let bytes = encoded(&flat(width, height, colour), ImageFormat::Png);
        let labels = labels_of(
            &drawn,
            &detect(
                &router,
                json!({ "Image": bytes_image(&bytes), "MinConfidence": PERCENT_MIN }),
            )
            .await,
        );
        assert!(
            measured(&labels, TEXTURE).is_none(),
            "case {drawn:?}: a flat frame carries no detail, so no texture is reported for it, \
             got {labels:?}"
        );

        let stepped_case =
            format!("a frame of {width}x{height} stepping one tone a column from seed {seed}");
        let bytes = encoded(
            &stepped(width, height, colour[0] % 100, 1, 1),
            ImageFormat::Png,
        );
        let labels = labels_of(
            &stepped_case,
            &detect(
                &router,
                json!({ "Image": bytes_image(&bytes), "MinConfidence": PERCENT_MIN }),
            )
            .await,
        );
        assert!(
            measured(&labels, TEXTURE).is_some(),
            "case {stepped_case:?}: a frame stepping a tone a column carries detail, so a \
             texture is reported for it, got {labels:?}"
        );
    }
}
