// SPDX-License-Identifier: CC0-1.0

//! Where the BYTES of a submitted `Image` come from, and why one cannot be read.
//!
//! An `Image` carries its content "either as base64-encoded image bytes or as a reference
//! to an image in an Amazon S3 bucket" (`DetectFaces`' own documentation) — EITHER, so the
//! two members are ALTERNATIVES: an `Image` naming both, like one naming neither, identifies
//! no single image to analyse and is refused for the parameter it violated before a byte is
//! read. Half of this service's image surface is therefore an object of the object store —
//! and this emulator holds an
//! Amazon S3 of its own, reached the way any emulated service reaches another: through the
//! operation callback ([`smithy_server_runtime::OperationContext::callback`]), which routes
//! IN PROCESS, with no socket, no outbound request and no host resolution. An image a
//! caller staged with `PutObject` is therefore the image Rekognition analyses, and once its
//! bytes are here they are decoded exactly like inline bytes — one image answers the same
//! whichever way it was submitted.
//!
//! WHAT IS ANALYSED IS BOUNDED BY THE CALLING OPERATION'S OWN LIMITS, as AWS publishes them
//! for that operation: every image path hands [`image_bytes`] and the decode an
//! [`ImageLimits`], and both the content ceiling and the resolution ceiling in it are that
//! operation's. Content past the ceiling is the modelled `ImageTooLargeException` whichever
//! way it was submitted. For an S3-sourced image the ceiling is checked twice — against the
//! length Amazon S3's own answer DECLARES before a byte of the body is taken into this
//! process, and against the bytes that did arrive, so an answer that declared no length
//! cannot get past it either. An image past the operation's RESOLUTION is refused in that
//! operation's own wording, which is what [`DimensionRefusal`] carries.
//!
//! [`UnreadableImage`] is the one reason type the image paths refuse with: each variant has
//! exactly one modelled answer, which the handler picks.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

use crate::ops::types::Image;

/// The largest image the general image surface of this service analyses.
///
/// AWS publishes 15 MB for an image stored in an Amazon S3 bucket (the inline form is
/// capped at 5 MB by the model's own `ImageBlob` length constraint, which is refused before
/// a handler runs). It is the ceiling every operation of that surface hands
/// [`image_bytes`], and it is checked against what Amazon S3 DECLARES the object holds
/// before any of its bytes are taken into this process.
pub const MAX_S3_IMAGE_BYTES: usize = 15 * 1024 * 1024;

/// The largest image `DetectProtectiveEquipment` analyses.
///
/// That operation's published ceiling is SMALLER than the general image surface's — 4 MB of
/// image bytes, which is also under the 5 MB the model's own `ImageBlob` constraint admits —
/// and `ImageTooLargeException` says so for the operation by name: "the input image size
/// exceeds the allowed limit. If you are calling DetectProtectiveEquipment, the image size or
/// resolution exceeds the allowed limit"
/// (`smithy_query(query="doc",shape="ImageTooLargeException")`). It bounds the image whichever
/// way it was submitted, because it is a limit on the image the analysis runs on and not on
/// how it arrived.
pub const MAX_PROTECTIVE_EQUIPMENT_IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// The message `InvalidS3ObjectException` is stated with: it names what the service could
/// not do and what the caller should check, and carries nothing from the request — the
/// caller already knows the location it sent.
pub const UNREADABLE_OBJECT_MESSAGE: &str =
    "Unable to get object metadata from S3. Check object key, region and/or access permissions.";

/// The message an `Image` carrying neither form is refused with, as AWS words it for that
/// error class: fixed text that interpolates nothing — neither a request value nor a member
/// name — so it is the same for every image operation. The model marks both members
/// optional, so such a request reaches the handler and is refused there.
pub const MISSING_IMAGE_CONTENT_MESSAGE: &str =
    "Requested image should either contain bytes or s3 object.";

/// The message an `Image` carrying BOTH forms is refused with, as AWS words it for that
/// error class: fixed text that interpolates nothing — neither a request value nor a member
/// name — so it is the same for every image operation. The shape "provides the input image
/// either as bytes or an S3 object" (`smithy_query(query="shape",shape="Image")`), so a
/// request naming both violates the constraint on the parameter; the model marks both
/// members optional, so such a request reaches the handler and is refused there.
pub const CONFLICTING_IMAGE_CONTENT_MESSAGE: &str =
    "Cannot provide both S3 Location and Image Bytes.";

/// The largest a submitted image may be ON A SIDE, in pixels, for the general image surface
/// of this service: Rekognition's documented maximum image dimension. It bounds each side on
/// its own — an image AT it is analysed however many pixels it holds in all — and an image
/// past it is refused with the answer the calling operation carries for that condition
/// ([`DimensionRefusal`]).
pub const MAX_IMAGE_DIMENSION: u32 = 10_000;

/// The smallest an image `DetectProtectiveEquipment` analyses may be on a side, in pixels.
///
/// This operation's dimension limits are ITS OWN: where the rest of the image surface
/// analyses any image it can decode up to [`MAX_IMAGE_DIMENSION`], this one also states a
/// FLOOR, and an image under it on either side carries too little of a person for the
/// analysis it runs — so such an image is the parameter that violated a constraint and the
/// operation refuses it as one, whichever way it was submitted, because it is a limit on the
/// image the analysis runs on and not on how it arrived.
pub const MIN_PROTECTIVE_EQUIPMENT_IMAGE_DIMENSION: u32 = 64;

/// The message `InvalidImageFormatException` is stated with — the error AWS answers for
/// bytes that are not an image in a format it reads.
pub const INVALID_IMAGE_FORMAT_MESSAGE: &str = "Request has invalid image format";

/// The message `ImageTooLargeException` is stated with, as AWS words it for the error
/// class.
pub const IMAGE_TOO_LARGE_MESSAGE: &str = "Image size is too large";

/// The message `InvalidParameterException` is stated with where the image itself is the
/// parameter that violated a constraint, as AWS words it for that error class: fixed text
/// that interpolates nothing from the request.
pub const INVALID_PARAMETERS_MESSAGE: &str = "Request has invalid parameters";

/// The message an over-dimension image is refused with where the refusal states the
/// dimensions that were measured and the limit they are past: fixed text around the
/// submitted image's own width and height and the maximum dimension the calling operation
/// measured them against.
pub fn over_dimension_message(width: u32, height: u32, max_dimension: u32) -> String {
    format!(
        "Input image dimensions {width} x {height} exceed maximum dimension size of \
         {max_dimension} pixels"
    )
}

/// What one operation analyses an image UP TO: the content it reads, the dimensions it
/// decodes, and how it reports an image outside them — which is worded per END, because the
/// condition "smaller than this operation analyses" and the condition "larger than this
/// operation analyses" are different conditions and AWS reports them with different error
/// classes.
///
/// Every limit here is AWS's own for the CALLING operation, so an image is accepted,
/// refused and worded identically whatever is being measured off it and whichever way it
/// was submitted — and an operation whose published limits are its own refuses, in its own
/// words, what the rest of the surface analyses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    /// The most bytes of image content the operation reads.
    pub max_bytes: usize,
    /// The floor under each side of the image, where the operation publishes one, and how an
    /// image under it is reported. `None` where the operation publishes no floor.
    pub min_dimension: Option<DimensionFloor>,
    /// The most pixels either side of the image may measure.
    pub max_dimension: u32,
    /// How an image past that maximum is reported.
    pub over_maximum: DimensionRefusal,
}

/// The floor under each side of an image one operation analyses, with the answer for an image
/// under it: the two travel together, because a floor no refusal is worded for would refuse
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionFloor {
    /// The fewest pixels either side may measure.
    pub pixels: u32,
    /// How an image under it is reported.
    pub refusal: DimensionRefusal,
}

/// The modelled answer an operation refuses an image OUTSIDE ITS DIMENSIONS with. One
/// condition per end, four wordings, because AWS reports them differently per operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DimensionRefusal {
    /// An image past the dimension the operation decodes is reported as an image whose
    /// format it does not read: `InvalidImageFormatException`, with that class's own fixed
    /// sentence.
    UnreadableFormat,
    /// The refusal states the dimensions measured and the maximum they are past:
    /// `ImageTooLargeException` with [`over_dimension_message`].
    StatedDimensions,
    /// The image's size or resolution is past what the operation analyses:
    /// `ImageTooLargeException`, with that class's own fixed sentence. It is what
    /// `ImageTooLargeException` is documented for — "the input image size exceeds the allowed
    /// limit. If you are calling DetectProtectiveEquipment, the image size or resolution
    /// exceeds the allowed limit"
    /// (`smithy_query(query="doc",shape="ImageTooLargeException")`).
    TooLarge,
    /// The image is the parameter that violated a constraint:
    /// `InvalidParameterException`, with that class's own fixed sentence.
    InvalidParameter,
}

impl ImageLimits {
    /// What the general image surface of this service analyses: 15 MB of content, up to
    /// [`MAX_IMAGE_DIMENSION`] on a side with no floor published under it, and an image past
    /// that dimension reported as one this service does not decode.
    pub const fn general() -> Self {
        Self {
            max_bytes: MAX_S3_IMAGE_BYTES,
            min_dimension: None,
            max_dimension: MAX_IMAGE_DIMENSION,
            over_maximum: DimensionRefusal::UnreadableFormat,
        }
    }

    /// What `DetectLabels` analyses: the general surface's content and dimension limits, with
    /// an image past that dimension refused in the wording that states the dimensions
    /// measured and the maximum they are past.
    pub const fn labels() -> Self {
        Self {
            over_maximum: DimensionRefusal::StatedDimensions,
            ..Self::general()
        }
    }

    /// What `DetectProtectiveEquipment` analyses: its own, smaller content ceiling, and its
    /// own floor under each side — an image under that floor is the parameter that violated a
    /// constraint, while one past the maximum is the size-or-resolution condition
    /// `ImageTooLargeException` names this operation for.
    pub const fn protective_equipment() -> Self {
        Self {
            max_bytes: MAX_PROTECTIVE_EQUIPMENT_IMAGE_BYTES,
            min_dimension: Some(DimensionFloor {
                pixels: MIN_PROTECTIVE_EQUIPMENT_IMAGE_DIMENSION,
                refusal: DimensionRefusal::InvalidParameter,
            }),
            over_maximum: DimensionRefusal::TooLarge,
            ..Self::general()
        }
    }

    /// Whether an image of these dimensions is outside what the calling operation analyses:
    /// either side under its floor, or either side over its maximum.
    pub fn outside_dimensions(&self, width: u32, height: u32) -> bool {
        self.under_floor(width, height) || width > self.max_dimension || height > self.max_dimension
    }

    /// Whether either side is under the floor the operation publishes, if it publishes one.
    fn under_floor(&self, width: u32, height: u32) -> bool {
        self.min_dimension
            .is_some_and(|floor| width < floor.pixels || height < floor.pixels)
    }

    /// The refusal for an image of these dimensions, in the wording the calling operation
    /// carries for the END it is outside.
    pub fn dimension_refusal(&self, width: u32, height: u32) -> UnreadableImage {
        let refusal = match self.min_dimension {
            Some(floor) if self.under_floor(width, height) => floor.refusal,
            _ => self.over_maximum,
        };
        match refusal {
            DimensionRefusal::UnreadableFormat => UnreadableImage::invalid_format(),
            DimensionRefusal::StatedDimensions => UnreadableImage::TooLarge(
                over_dimension_message(width, height, self.max_dimension),
            ),
            DimensionRefusal::TooLarge => {
                UnreadableImage::TooLarge(IMAGE_TOO_LARGE_MESSAGE.to_string())
            }
            DimensionRefusal::InvalidParameter => {
                UnreadableImage::InvalidParameter(INVALID_PARAMETERS_MESSAGE.to_string())
            }
        }
    }
}

/// The Amazon S3 error codes in which the store ANSWERS that it does not serve the object a
/// request named: the four in which it reports that an address holds nothing, and the two
/// in which it reports that the read is not permitted. Every other answer is this emulator
/// failing to ask its own object store, which establishes nothing about the object — a
/// synchronous analysis has no result to give either way, so both refuse alike, but only
/// the second is worth a warning.
pub(super) const UNREADABLE_OBJECT_CODES: &[&str] = &[
    "NoSuchBucket",
    "NoSuchKey",
    "NoSuchVersion",
    "NotFound",
    "AccessDenied",
    "AllAccessDisabled",
];

/// Why a submitted image cannot be analysed. Each variant has exactly one modelled answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnreadableImage {
    /// The bytes are not an image in a format this service decodes, or they are in one and
    /// the decoder cannot read them. Answered with `InvalidImageFormatException`.
    InvalidFormat(String),
    /// The image is over a published or emulator-side limit.
    /// Answered with `ImageTooLargeException`.
    TooLarge(String),
    /// The image is an S3 object whose bytes this emulator cannot obtain.
    /// Answered with `InvalidS3ObjectException`.
    S3Unreadable(String),
    /// The request does not identify exactly one image: it named neither content member, or
    /// it named both. Answered with `InvalidParameterException`.
    InvalidParameter(String),
    /// The analysis did not complete — a panic or a cancellation on the blocking pool. This
    /// says nothing about the image, so it is answered as the server fault it is, with
    /// `InternalServerError`.
    NotAnalysed(String),
}

impl UnreadableImage {
    /// The reason, as the modelled error's `Message`.
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidFormat(message)
            | Self::TooLarge(message)
            | Self::S3Unreadable(message)
            | Self::InvalidParameter(message)
            | Self::NotAnalysed(message) => message,
        }
    }

    /// The refusal for bytes this service cannot decode as an image.
    pub fn invalid_format() -> Self {
        Self::InvalidFormat(INVALID_IMAGE_FORMAT_MESSAGE.to_string())
    }

    /// The refusal for an S3 object whose bytes did not arrive.
    pub fn s3_unreadable() -> Self {
        Self::S3Unreadable(UNREADABLE_OBJECT_MESSAGE.to_string())
    }
}

/// The bytes of the image a request submitted: its own inline `Bytes`, or the object this
/// emulator's Amazon S3 holds at the location it named.
///
/// `limits` are the CALLING operation's own, as AWS publishes them for that operation
/// ([`ImageLimits::general`] for the general image surface, the tighter
/// [`ImageLimits::protective_equipment`] for the operation whose own limits are smaller).
/// Content past [`ImageLimits::max_bytes`] is refused with the `ImageTooLargeException` the
/// error class is for, before anything is measured off it.
pub async fn image_bytes(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    image: &Image,
    limits: ImageLimits,
) -> Result<Vec<u8>, UnreadableImage> {
    let ceiling = limits.max_bytes;
    // The two content members are ALTERNATIVES, not a pair: an `Image` provides its content
    // "either as bytes or an S3 object". A request naming both identifies no single image to
    // analyse, so it is refused for the parameter it violated before a byte is read — the
    // mirror image of the request that named neither, below.
    if image.bytes.is_some() && image.s3_object.is_some() {
        return Err(UnreadableImage::InvalidParameter(
            CONFLICTING_IMAGE_CONTENT_MESSAGE.to_string(),
        ));
    }
    if let Some(bytes) = image.bytes.as_ref() {
        if !bytes.is_empty() {
            // The operation's own ceiling, on the content the request carried inline. The
            // model's `ImageBlob` constraint refuses an image past ITS length at the
            // boundary; an operation whose published ceiling is lower than that constraint
            // refuses the sizes between the two here, which is what the too-large class is
            // modelled for.
            if bytes.len() > ceiling {
                return Err(too_large());
            }
            return Ok(bytes.clone());
        }
        // `Bytes` present and empty IS inline content, and none of it is an image — a
        // different thing from a request that identified no content at all. The model's own
        // `ImageBlob` length constraint refuses it at the boundary, so this is the answer
        // for a request that somehow gets past that.
        return Err(UnreadableImage::invalid_format());
    }
    let Some(object) = image.s3_object.as_ref() else {
        return Err(UnreadableImage::InvalidParameter(
            MISSING_IMAGE_CONTENT_MESSAGE.to_string(),
        ));
    };
    // An S3 object is identified by its bucket and its key: without both there is no object
    // to read, and nothing was read, so this is the same refusal as an address the store
    // does not serve.
    let (Some(bucket), Some(name)) = (
        object.bucket.as_deref().filter(|value| !value.is_empty()),
        object.name.as_deref().filter(|value| !value.is_empty()),
    ) else {
        return Err(UnreadableImage::s3_unreadable());
    };
    let region = super::request_region(ctx.parts());
    let read = s3_client(ctx, &region)
        .get_object()
        .bucket(bucket)
        .key(name)
        .set_version_id(object.version.clone())
        .send()
        .await;
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            if !store_denies_object(error.code()) {
                // Not the store reporting an unreadable object but this emulator failing to
                // ask its own object store — worth a warning, because a deployment with no
                // Amazon S3 mounted to ask is one where no S3-sourced image is ever read.
                // The caller's own values are rendered in their escaped `Debug` form, so a
                // bucket or key carrying a newline cannot forge a log line.
                ::tracing::warn!(
                    bucket = ?bucket,
                    key = ?name,
                    code = ?error.code(),
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "an image could not be read from the emulator's Amazon S3"
                );
            }
            return Err(UnreadableImage::s3_unreadable());
        }
    };
    // The published ceiling, against what the store SAYS the object holds, before any of it
    // is read into this process.
    if let Some(declared) = read
        .content_length()
        .and_then(|length| usize::try_from(length).ok())
    {
        if declared > ceiling {
            return Err(too_large());
        }
    }
    match read.body.collect().await {
        Ok(body) => {
            let bytes = body.into_bytes();
            if bytes.len() > ceiling {
                return Err(too_large());
            }
            Ok(bytes.to_vec())
        }
        // The store answered, but the body did not arrive: nothing of the image is here.
        Err(error) => {
            ::tracing::warn!(
                bucket = ?bucket,
                key = ?name,
                error = %error,
                "an image's bytes did not arrive from the emulator's Amazon S3"
            );
            Err(UnreadableImage::s3_unreadable())
        }
    }
}

/// Whether `code` is the object store's own answer that it does not serve the object a
/// request named — one of [`UNREADABLE_OBJECT_CODES`] — rather than this emulator failing
/// to ask its object store at all. Both refuse the request alike; only the second is worth
/// a warning, and both the image and the video path classify it the same way.
pub(super) fn store_denies_object(code: Option<&str>) -> bool {
    UNREADABLE_OBJECT_CODES.contains(&code.unwrap_or_default())
}

/// The refusal for an image larger than AWS serves the calling operation's analysis for.
///
/// The ceiling it was measured against is AWS's own published one for that operation, so the
/// refusal is AWS's own wording for the error class and carries nothing from the request:
/// neither the ceiling nor the size, both of which the caller can already state.
fn too_large() -> UnreadableImage {
    UnreadableImage::TooLarge(IMAGE_TOO_LARGE_MESSAGE.to_string())
}

/// The Amazon S3 client this service reads a submitted object with, addressed to `region`.
///
/// One client for every object this service reads out of the store, whether that is an
/// `Image`'s bytes here or the metadata of an `Image`/`Video`'s object elsewhere in
/// [`super`]: they all reach the SAME emulated Amazon S3 the same way.
///
/// The transport is the emulator's own in-process callback, so the `endpoint_url` below is
/// an ADDRESS the in-process router reads rather than a host any resolver looks up: this
/// client reaches the emulator's own Amazon S3 and nothing else, whatever bucket or key a
/// caller names. The one caller-supplied value that reaches its authority is the signing
/// region, and it is narrowed before it gets here — [`super::request_region`] admits only a
/// value shaped like a Region identifier and otherwise answers the default Region.
///
/// There is nothing to retry, time out or watch for a stalled stream, each of which would
/// need a sleep implementation this client is not given. The same goes for caching the
/// identity: the credentials the callback hands over are used directly, and they only sign
/// this operation's in-process calls.
pub(super) fn s3_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_s3::Client {
    let config = ::aws_sdk_s3::Config::builder()
        .behavior_version(::aws_sdk_s3::config::BehaviorVersion::latest())
        .region(::aws_sdk_s3::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://s3.{region}.amazonaws.com"))
        // The in-process transport routes on the request's own path, and a virtual-host
        // bucket name is not a host this emulator resolves, so the request addresses its
        // bucket in the path.
        .force_path_style(true)
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .http_client(ctx.callback().http_client())
        .retry_config(::aws_sdk_s3::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_s3::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_s3::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_s3::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_s3::Client::from_conf(config)
}
