// SPDX-License-Identifier: CC0-1.0

//! WHERE the video a stored-video analysis runs on lives, and why one cannot be reached.
//!
//! A `Video` carries exactly one member — "the Amazon S3 bucket name and file name for the
//! video" (`smithy_query(query="shape",shape="Video")`) — so, unlike an `Image`, a video is
//! never submitted inline: it is always an object of the object store. This emulator holds
//! an Amazon S3 of its own, reached the way any emulated service reaches another, through
//! the operation callback, so a video a caller staged with `PutObject` is a video this
//! service can start a job on, and an address nothing was staged at is one it refuses.
//!
//! WHICH HALF OF THE REFERENCE IS MISSING is what the refusal says. `Video.S3Object`, and
//! that object's `Bucket` and `Name`, are each modelled OPTIONAL, so an incomplete reference
//! reaches the handler; it names no object, but it is the PARAMETER that is at fault and not
//! the store, so each of the three conditions is refused with `InvalidParameterException`
//! and the sentence for the half that is missing ([`MISSING_VIDEO_LOCATION_MESSAGE`],
//! [`MISSING_BUCKET_MESSAGE`], [`MISSING_KEY_MESSAGE`]). `InvalidS3ObjectException` is kept
//! for a reference that is COMPLETE and that the store does not serve, which is the only one
//! of the four where the store was asked at all.
//!
//! WHAT IS READ is the object itself: a start operation "starts asynchronous detection" over
//! the media, so the media's own bytes are what the analysis runs on, read once at the start
//! that minted the job and measured by [`super::video_media`] — the codec, the geometry, the
//! rate and the duration the container declares, and the labels its pictures carry. The read
//! is bounded by [`MAX_VIDEO_BYTES`], against the length Amazon S3's own answer DECLARES
//! before a byte of the body is taken into this process and against the bytes that did
//! arrive; an object the store serves but this emulator does not read whole starts its job
//! all the same, with nothing measured off media nothing here holds.
//!
//! [`UnreachableVideo`] is the one reason type the video paths refuse with: each variant has
//! exactly one modelled answer, which the handler picks.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

use crate::ops::types::{S3Object, Video};

/// The largest stored video this emulator reads into the process to analyse.
///
/// NOT an AWS limit — AWS serves a stored-video analysis of up to 10 GB — but this
/// emulator's object store holds its objects in memory and the measurement below reads the
/// media whole, so one start cannot be made to take an unbounded buffer. An object past it
/// still starts a job: its media is simply not measured.
pub const MAX_VIDEO_BYTES: usize = 64 * 1024 * 1024;

/// The message a `Video` carrying no `S3Object` at all is refused with, as AWS words it for
/// that error class: fixed text that interpolates nothing — the caller sent the reference, so
/// the refusal only has to say which part of it never arrived.
pub const MISSING_VIDEO_LOCATION_MESSAGE: &str = "S3 location of input video file not specified.";

/// The message an `S3Object` naming a key but no bucket is refused with, as AWS words that
/// class: fixed text naming the parameter that is missing, and nothing of the request.
pub const MISSING_BUCKET_MESSAGE: &str =
    "The bucket name parameter must be specified when requesting an object's metadata";

/// The message an `S3Object` naming a bucket but no key is refused with — the same sentence
/// for the other half of the reference.
pub const MISSING_KEY_MESSAGE: &str =
    "The key parameter must be specified when requesting an object's metadata";

/// Why the video a request named cannot be analysed. Each variant has exactly one modelled
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnreachableVideo {
    /// The request does not identify one object: its `Video` carries no `S3Object`, or that
    /// object names no bucket or no key — each of which the model allows (every one of those
    /// members is optional) so the request reaches the handler. Answered with
    /// `InvalidParameterException`, worded for the half that is missing.
    Incomplete(String),
    /// The request names an object this emulator's Amazon S3 does not serve. Answered with
    /// `InvalidS3ObjectException`.
    Unreadable(String),
}

impl UnreachableVideo {
    /// The reason, as the modelled error's `Message`.
    pub fn message(&self) -> &str {
        match self {
            Self::Incomplete(message) | Self::Unreadable(message) => message,
        }
    }

    /// The refusal for a request whose `Video` identifies no video object at all.
    pub fn no_object() -> Self {
        Self::Incomplete(MISSING_VIDEO_LOCATION_MESSAGE.to_string())
    }

    /// The refusal for an object named without the bucket that serves it.
    pub fn no_bucket() -> Self {
        Self::Incomplete(MISSING_BUCKET_MESSAGE.to_string())
    }

    /// The refusal for an object named without its key.
    pub fn no_key() -> Self {
        Self::Incomplete(MISSING_KEY_MESSAGE.to_string())
    }

    /// The refusal for a complete reference whose object the store does not serve. Worded
    /// exactly as the image path words the same class, because it is the same failure of the
    /// same store.
    pub fn unreadable() -> Self {
        Self::Unreadable(super::image_source::UNREADABLE_OBJECT_MESSAGE.to_string())
    }
}

/// The object a video analysis job runs on: the address the store serves it at, as the
/// request named it.
///
/// It holds no property of the MEDIA: what was measured off the media lives on the job
/// ([`super::video_media::MeasuredMedia`]), because it is the ANALYSIS's result and not part
/// of the address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoLocation {
    /// `S3Object.Bucket` — the bucket the object store serves the video from.
    pub bucket: String,
    /// `S3Object.Name` — the object's key.
    pub name: String,
    /// `S3Object.Version` — the object version the request pinned, when it pinned one.
    pub version: Option<String>,
}

impl VideoLocation {
    /// This address as the modelled `Video` the request named it with.
    ///
    /// The `Get…` operations of the stored-video family report "the video file stored in an
    /// Amazon S3 bucket" their job runs on, and the object this address names IS that video:
    /// the bucket and the key the start was given, and the version only where the request
    /// pinned one.
    pub fn modeled(&self) -> Video {
        Video {
            s3_object: Some(S3Object {
                bucket: Some(self.bucket.clone()),
                name: Some(self.name.clone()),
                version: self.version.clone(),
            }),
        }
    }
}

/// The video a start was given: the address the store serves it at, and the media's own
/// bytes when the store served them inside [`MAX_VIDEO_BYTES`].
#[derive(Debug, Clone)]
pub struct StoredVideo {
    /// Where the video lives, which is what the job records.
    pub location: VideoLocation,
    /// The media itself, or `None` for an object this emulator did not read whole — nothing
    /// is measured off media that is not here.
    pub media: Option<Vec<u8>>,
}

/// The video object `video` names, once the object store has answered that it serves it.
///
/// This is the one check a start operation makes against the video, and it reads the object:
/// the media is what the analysis runs on, so the start that minted the job is where it is
/// read.
pub async fn locate_video(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    video: &Video,
) -> Result<StoredVideo, UnreachableVideo> {
    let Some(object) = video.s3_object.as_ref() else {
        return Err(UnreachableVideo::no_object());
    };
    // An S3 object is identified by its bucket and its key: without both, the request names
    // no object for the store to be asked about, so it is the parameter that is refused — and
    // the refusal names the half that is missing.
    let bucket = object
        .bucket
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(UnreachableVideo::no_bucket)?;
    let name = object
        .name
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(UnreachableVideo::no_key)?;
    let region = super::request_region(ctx.parts());
    let read = super::image_source::s3_client(ctx, &region)
        .get_object()
        .bucket(bucket)
        .key(name)
        .set_version_id(object.version.clone())
        .send()
        .await;
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            if !super::image_source::store_denies_object(error.code()) {
                // Not the store reporting an object it does not serve but this emulator
                // failing to ask its own object store — worth a warning, because a deployment
                // with no Amazon S3 mounted to ask is one where no video is ever reachable.
                // The caller's own values are rendered in their escaped `Debug` form, so a
                // bucket or key carrying a newline cannot forge a log line.
                ::tracing::warn!(
                    bucket = ?bucket,
                    key = ?name,
                    code = ?error.code(),
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "a video's object could not be read from the emulator's Amazon S3"
                );
            }
            return Err(UnreachableVideo::unreadable());
        }
    };
    let location = VideoLocation {
        bucket: bucket.to_string(),
        name: name.to_string(),
        version: object.version.clone(),
    };
    Ok(StoredVideo {
        location,
        media: media_bytes(read, bucket, name).await,
    })
}

/// The media of an object the store served, or `None` when this emulator does not take it
/// into the process: an object whose declared length is past [`MAX_VIDEO_BYTES`], one whose
/// body arrives larger than that, and one whose body does not arrive at all.
///
/// The object EXISTS in every one of those cases — the store answered for it — so the start
/// is not refused: what is left is a job with nothing measured off its media, exactly as for
/// media this process cannot decode.
async fn media_bytes(
    read: ::aws_sdk_s3::operation::get_object::GetObjectOutput,
    bucket: &str,
    name: &str,
) -> Option<Vec<u8>> {
    // The ceiling, against what the store SAYS the object holds, before any of it is read
    // into this process.
    if read
        .content_length()
        .and_then(|length| usize::try_from(length).ok())
        .is_some_and(|declared| declared > MAX_VIDEO_BYTES)
    {
        return None;
    }
    match read.body.collect().await {
        Ok(body) => {
            let bytes = body.into_bytes();
            (bytes.len() <= MAX_VIDEO_BYTES).then(|| bytes.to_vec())
        }
        Err(error) => {
            ::tracing::warn!(
                bucket = ?bucket,
                key = ?name,
                error = %error,
                "a video's bytes did not arrive from the emulator's Amazon S3"
            );
            None
        }
    }
}
