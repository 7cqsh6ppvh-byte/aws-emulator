// SPDX-License-Identifier: CC0-1.0

//! The ONE read of the content an application is created from: WHAT the Amazon S3
//! location a request's `ApplicationSourceUri` names holds, and whether it can be read
//! at all.
//!
//! "Enter an Amazon S3 URI to a bucket that contains your game or other application"
//! (`CreateApplication`'s `ApplicationSourceUri`), and the create "copies the content
//! and caching for future deployment in a stream group" (`ApplicationStatus`'s
//! `PROCESSING`). So the create is the one call that reads the caller's bucket
//! ("Creating an application is the only time Amazon GameLift Streams accesses your
//! Amazon S3 bucket"), and three things about that location are properties of the
//! OBJECTS there at the instant of the create:
//!
//! * whether any object is there at all — content the service cannot find is not an
//!   application that streams nothing, it is a request to correct;
//! * whether the objects may be LISTED and READ — the two actions the copy needs;
//! * how many bytes they hold, which the application's read path reports as
//!   `StorageBytes` — so it is read once, here, and recorded on the application record
//!   rather than recomputed on every read.
//!
//! All three come from ONE answer ([`SourceContent`]), given by the object store itself:
//! nothing here decides that a location is missing or unreadable on its own, and a call
//! nothing answered establishes neither.
//!
//! The read is made the way any emulated service reaches another: the AWS SDK for Amazon
//! S3 driven over this emulator's own in-process transport, through the operation
//! callback ([`smithy_server_runtime::OperationContext::callback`]), built by the one
//! shared constructor ([`service_common::s3_client`]). No socket is opened, no name is
//! resolved and nothing outside this process is reachable from it, so the objects a
//! caller staged with `PutObject` are the objects this read sums.
//!
//! The walk is BOUNDED in every direction — at most [`MAX_CONTENT_PAGES`] pages,
//! [`MAX_CONTENT_OBJECTS`] objects and [`MAX_ACCESS_PROBES`] read probes — because one
//! call of `CreateApplication` has to reach an answer whatever a bucket holds.

/// How many listing pages of the content location this read walks before it stops.
///
/// A listing that kept handing back a continuation token would otherwise be awaited
/// without end.
const MAX_CONTENT_PAGES: usize = 100;

/// How many objects of the content location this read counts before it stops.
const MAX_CONTENT_OBJECTS: usize = 100_000;

/// How many of the objects found at the content location this read asks the store for
/// read access to.
///
/// The copy needs to read EVERY object under the location, so every object found is a
/// probe — up to this bound, which keeps one `CreateApplication` call bounded over a
/// location holding more objects than a request can walk.
const MAX_ACCESS_PROBES: usize = 100;

/// What a read of the content at an application's source URI established.
///
/// Each variant is something the OBJECT STORE answered, never something this read
/// assumed: an absence is the store saying it holds nothing there, a denial is the store
/// refusing the actions the copy needs, and a call nothing answered establishes neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceContent {
    /// The store served the listing, and the objects at the location hold this many
    /// bytes in total.
    Stored(i64),
    /// The store answered that it holds no object at the location — an empty prefix, or
    /// no such bucket — or the value names no Amazon S3 location at all.
    Empty,
    /// The store answered that listing the location, or reading an object of it, is not
    /// permitted.
    Denied,
    /// Nothing answered the read: this emulator holds no object store to ask, or the
    /// call could not be dispatched. Nothing about the location is established.
    Unanswered,
}

/// `source_uri` as the PREFIX it names: the same value with exactly one trailing `/`.
///
/// "The location can have a multi-level prefix structure, but it must include all the
/// files needed to run the content. Amazon GameLift Streams copies everything under the
/// specified location" (`ApplicationSourceUri`), so the value is a LOCATION rather than
/// an object — and the service reports it back in that one spelling: a value already
/// ending in the separator is answered unchanged, and one that does not gains a single
/// separator. The application's read path reports the normalized value, because the
/// stored record is what every read answers from.
///
/// It is the REPORTED spelling only. What the content is read from is the value as the
/// request wrote it ([`source_content`]), since a listing prefix is a byte prefix of the
/// key and a separator added to it would exclude the object a URI names directly.
#[must_use]
pub fn normalized_source_uri(source_uri: &str) -> String {
    match source_uri.ends_with('/') {
        true => source_uri.to_string(),
        false => format!("{source_uri}/"),
    }
}

/// The bucket and key prefix an `s3://bucket/prefix` URI names, or `None` when the
/// value is not such a URI at all.
///
/// The prefix is the key portion exactly as written: `s3://b/build/` names the keys
/// under `build/`, `s3://b` names every key of the bucket. A trailing separator is
/// NOT added or removed — an S3 listing prefix is a byte prefix of the key, and adding
/// one would exclude the object a URI names directly.
#[must_use]
pub fn source_location(source_uri: &str) -> Option<(&str, &str)> {
    let rest = source_uri.strip_prefix("s3://")?;
    let (bucket, prefix) = match rest.split_once('/') {
        Some((bucket, prefix)) => (bucket, prefix),
        None => (rest, ""),
    };
    (!bucket.is_empty()).then_some((bucket, prefix))
}

/// What the content at `source_uri` is, read through this emulator's own Amazon S3 in
/// `region`, with the URI's key portion as the listing prefix exactly as the request
/// wrote it ([`source_location`]).
///
/// The location is LISTED — the `s3:ListBucket` half of what the copy needs — and the
/// objects it reports are then asked for individually — the `s3:GetObject` half — so a
/// location the store will not let this service read is reported as refused rather than
/// as empty. A listing that names no object is [`SourceContent::Empty`], and a listing
/// the store served is [`SourceContent::Stored`] with the sum of the sizes of its
/// objects.
pub async fn source_content(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source_uri: &str,
) -> SourceContent {
    let Some((bucket, prefix)) = source_location(source_uri) else {
        return SourceContent::Empty;
    };
    // A Region that is not a Region LABEL would re-point the authority of the endpoint
    // URL the client below carries, so nothing is asked of it — and nothing about the
    // location is then established, which is what [`SourceContent::Unanswered`] says.
    let Some(region) = ::service_common::arn::region_label(region) else {
        return SourceContent::Unanswered;
    };
    // Built by the one shared constructor, so this hop is configured exactly as every
    // other emulated service's hop into the object store is. The endpoint it carries is
    // addressing for the emulator's own router, not a host anything connects to.
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    let mut total: i64 = 0;
    let mut counted: usize = 0;
    // The objects whose read access is probed below, collected while the listing is
    // walked so the store is asked about the keys it ITSELF reported.
    let mut probes: Vec<String> = Vec::new();
    let mut continuation: Option<String> = None;
    for _ in 0..MAX_CONTENT_PAGES {
        let mut listing = client.list_objects_v2().bucket(bucket).prefix(prefix);
        if let Some(token) = continuation {
            listing = listing.continuation_token(token);
        }
        let page = match listing.send().await {
            Ok(page) => page,
            Err(failure) => {
                ::tracing::debug!(
                    bucket,
                    prefix,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
                    "the content location of an application could not be listed"
                );
                return answered_about_the_location(&failure);
            }
        };
        for object in page.contents() {
            counted = counted.saturating_add(1);
            if counted > MAX_CONTENT_OBJECTS {
                ::tracing::debug!(
                    bucket,
                    prefix,
                    "the content location of an application holds more objects than this \
                     read sizes"
                );
                return SourceContent::Stored(total);
            }
            // Saturating: the total is reported as a `Long`, so no bucket's contents
            // can make the arithmetic overflow.
            total = total.saturating_add(object.size().unwrap_or(0).max(0));
            if probes.len() < MAX_ACCESS_PROBES {
                if let Some(key) = object.key() {
                    probes.push(key.to_string());
                }
            }
        }
        continuation = page.next_continuation_token().map(str::to_string);
        if continuation.is_none() {
            break;
        }
    }
    if counted == 0 {
        return SourceContent::Empty;
    }
    // The copy reads each object it found, so each one is asked for: a HEAD, because
    // what is asked is whether this service may read the object and not what is in it.
    // An object the listing named and that is no longer there is a store that changed
    // under the walk, which establishes nothing about the caller's request.
    for key in &probes {
        if let Err(failure) = client.head_object().bucket(bucket).key(key).send().await {
            if answered_about_the_location(&failure) == SourceContent::Denied {
                ::tracing::debug!(
                    bucket,
                    key,
                    "an object of an application's content location may not be read"
                );
                return SourceContent::Denied;
            }
        }
    }
    SourceContent::Stored(total)
}

/// What the object store's refusal `failure` established about the content location,
/// read through the tree's ONE reading of such an answer
/// ([`service_common::s3_object_read::answered_refusal`]) so this service and every
/// other one take an S3 answer to mean the same thing.
fn answered_about_the_location<E>(failure: &E) -> SourceContent
where
    E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata + ::std::fmt::Debug,
{
    match ::service_common::s3_object_read::answered_refusal(failure) {
        ::service_common::s3_object_read::ObjectRead::Denied => SourceContent::Denied,
        ::service_common::s3_object_read::ObjectRead::Absent => SourceContent::Empty,
        // The store answered something else, or nothing answered at all: neither says
        // the location is missing and neither says it may not be read.
        _ => SourceContent::Unanswered,
    }
}

/// How many objects of a content location are read into the runtime environment of a
/// stream session ([`content_objects`]).
const MAX_READ_OBJECTS: usize = 256;

/// How many bytes of ONE of those objects are read.
const MAX_READ_OBJECT_BYTES: usize = 1024 * 1024;

/// How many bytes of them are read in total.
///
/// Each bound keeps ONE call that reads the content reaching an answer whatever the bucket
/// holds, and they are the ceilings of the tree the content is copied into
/// (`super::application_run`): reading more than that tree holds would establish nothing.
const MAX_READ_BYTES: usize = 4 * 1024 * 1024;

/// One object of an application's content location: where it sits under that location, and
/// what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentObject {
    /// The path the object has UNDER the content location — the path the application's own
    /// folder holds its copy of the file at.
    pub path: String,
    /// The object's own bytes, as the object store served them.
    pub bytes: Vec<u8>,
}

/// The objects at the content location `source_uri` names, with their BYTES, read through
/// this emulator's own Amazon S3 in `region`.
///
/// [`source_content`] asks how LARGE the content is and whether it may be read at all, which
/// is what a create needs; this reads what is IN it, which is what the runtime environment
/// of a stream session holds: "Amazon GameLift Streams copies everything under the specified
/// location" (`ApplicationSourceUri`), so the copy a session runs is these objects, at the
/// paths they have under the location.
///
/// An object the store did not serve is not among them — a file whose bytes are unknown is
/// not a file the runtime holds — and so is a key that names the location itself or a folder
/// marker under it. The walk is bounded in every direction ([`MAX_CONTENT_PAGES`],
/// [`MAX_READ_OBJECTS`], [`MAX_READ_OBJECT_BYTES`], [`MAX_READ_BYTES`]).
///
/// Call it with NO state guard held — it awaits.
pub async fn content_objects(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source_uri: &str,
) -> Vec<ContentObject> {
    // A Region that is not a Region LABEL would re-point the authority of the endpoint URL
    // the client below carries, so nothing is read for it.
    let Some(region) = ::service_common::arn::region_label(region) else {
        return Vec::new();
    };
    let Some((bucket, prefix)) = source_location(source_uri) else {
        return Vec::new();
    };
    let client = ::service_common::s3_client::s3_client(ctx.callback(), region);
    // The keys to read, with the size the listing reported for each: an object the listing
    // reports as empty holds no byte to ask for, and is an empty file of the copy.
    let mut found: Vec<(String, i64)> = Vec::new();
    let mut continuation: Option<String> = None;
    for _ in 0..MAX_CONTENT_PAGES {
        let mut listing = client.list_objects_v2().bucket(bucket).prefix(prefix);
        if let Some(token) = continuation {
            listing = listing.continuation_token(token);
        }
        let page = match listing.send().await {
            Ok(page) => page,
            Err(failure) => {
                ::tracing::debug!(
                    bucket,
                    prefix,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
                    "the content of an application could not be listed"
                );
                break;
            }
        };
        for object in page.contents() {
            if found.len() >= MAX_READ_OBJECTS {
                ::tracing::debug!(
                    bucket,
                    prefix,
                    "an application's content location holds more objects than this read copies"
                );
                break;
            }
            let Some(key) = object.key() else {
                continue;
            };
            if content_path(key, prefix).is_none() {
                continue;
            }
            found.push((key.to_string(), object.size().unwrap_or(0).max(0)));
        }
        continuation = page.next_continuation_token().map(str::to_string);
        if continuation.is_none() || found.len() >= MAX_READ_OBJECTS {
            break;
        }
    }
    let mut objects: Vec<ContentObject> = Vec::with_capacity(found.len());
    let mut budget = MAX_READ_BYTES;
    for (key, size) in found {
        let Some(path) = content_path(&key, prefix) else {
            continue;
        };
        let bytes = match size {
            // Nothing to ask for: the store reported the object holds no byte.
            0 => Vec::new(),
            _ => {
                let bound = budget.min(MAX_READ_OBJECT_BYTES);
                match ::service_common::s3_object_read::read_object(
                    ctx.callback(),
                    region,
                    bucket,
                    &key,
                    None,
                    bound,
                )
                .await
                {
                    ::service_common::s3_object_read::ObjectRead::Served(bytes) => bytes,
                    // The store did not serve this object, so what is in it is unknown and
                    // the copy holds no file for it.
                    unserved => {
                        ::tracing::debug!(
                            bucket,
                            key = ?key,
                            read = ?unserved,
                            "an object of an application's content was not copied"
                        );
                        continue;
                    }
                }
            }
        };
        budget = budget.saturating_sub(bytes.len());
        objects.push(ContentObject {
            path: path.to_string(),
            bytes,
        });
    }
    objects
}

/// The path `key` has under the content location `prefix` names, or `None` when it names no
/// file the copy may hold: the location itself, a folder marker under it, a key outside it,
/// or a key whose path would not stay INSIDE the folder the copy lands in.
///
/// An object key is a caller's value, and Amazon S3 accepts one holding `..`, `.`, an empty
/// segment or a leading separator. Such a key is not a path under the application's own
/// folder — once the copy is materialised there it would name a place outside it — so it
/// names no file of the content at all, which is the one reading both the copy and the
/// runtime it is seeded into go through.
fn content_path<'key>(key: &'key str, prefix: &str) -> Option<&'key str> {
    let relative = key.strip_prefix(prefix)?;
    if relative.is_empty() || relative.ends_with('/') {
        return None;
    }
    // Confined: every component is a name of its own, and nothing but the one separator
    // stands between them.
    let confined = !relative.contains('\\')
        && relative
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..");
    confined.then_some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an `s3://bucket/key` URI names a bucket and the key prefix under it, and a
    /// value that is not such a URI names no location at all.
    #[test]
    fn a_content_uri_names_a_bucket_and_a_key_prefix() {
        let rows: &[(&str, Option<(&str, &str)>)] = &[
            ("s3://content/build/", Some(("content", "build/"))),
            ("s3://content/build", Some(("content", "build"))),
            ("s3://content/", Some(("content", ""))),
            ("s3://content", Some(("content", ""))),
            (
                "s3://content/deep/nested/path/",
                Some(("content", "deep/nested/path/")),
            ),
            ("s3://", None),
            ("s3:///build/", None),
            ("https://content/build/", None),
            ("content/build/", None),
            ("", None),
        ];
        for (uri, expected) in rows {
            let actual = source_location(uri);
            assert_eq!(
                actual, *expected,
                "case {uri:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a key under the content location names the file at the path it has under it,
    /// and a key that is the location itself, a folder marker, outside the location, or one
    /// whose path would not stay inside the folder the copy lands in names no file at all.
    #[test]
    fn a_content_path_is_the_key_under_the_location() {
        let rows: &[(&str, &str, &str, Option<&str>)] = &[
            (
                "a file at the top",
                "build/game.exe",
                "build/",
                Some("game.exe"),
            ),
            (
                "a file nested under it",
                "build/data/pak0.bin",
                "build/",
                Some("data/pak0.bin"),
            ),
            (
                "a location that is the whole bucket",
                "game.exe",
                "",
                Some("game.exe"),
            ),
            ("the location itself", "build/", "build/", None),
            ("a folder marker under it", "build/data/", "build/", None),
            ("a key outside the location", "other/game.exe", "build/", None),
            // A key whose path leaves the folder the copy lands in, in each of the forms
            // Amazon S3 accepts one: the component that goes up, the one that stays, an
            // empty one (which is also a leading separator), and the other separator.
            ("a key going up out of the folder", "build/../escaped", "build/", None),
            ("a key going up deeper in", "build/data/../../escaped", "build/", None),
            ("a key holding a here component", "build/./game.exe", "build/", None),
            ("a key with a leading separator", "build//game.exe", "build/", None),
            ("a key of separators alone", "build///", "build/", None),
            (
                "a key holding the other separator",
                "build/..\\escaped",
                "build/",
                None,
            ),
        ];
        for (case, key, prefix, expected) in rows {
            let actual = content_path(key, prefix);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({key} under {prefix:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the content location is reported as the prefix it names — exactly one
    /// trailing separator, whatever the request spelled.
    ///
    /// The rows differ along what the rule generalises over: whether the separator is
    /// already there, how deep the prefix is, whether the value names a bucket alone,
    /// and whether the key looks like a file rather than a folder.
    #[test]
    fn a_content_location_is_reported_as_one_prefix() {
        let rows: &[(&str, &str, &str)] = &[
            (
                "a prefix already ending in the separator",
                "s3://content/build/",
                "s3://content/build/",
            ),
            (
                "a prefix without the separator",
                "s3://content/build",
                "s3://content/build/",
            ),
            (
                "a multi-level prefix",
                "s3://content/games/alpha/build",
                "s3://content/games/alpha/build/",
            ),
            (
                "a bucket with a bare separator",
                "s3://content/",
                "s3://content/",
            ),
            ("a bucket alone", "s3://content", "s3://content/"),
            (
                "a key spelled like a file",
                "s3://content/build/game.zip",
                "s3://content/build/game.zip/",
            ),
        ];
        for (case, submitted, expected) in rows {
            let actual = normalized_source_uri(submitted);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({submitted}): expected {expected:?}, got {actual:?}"
            );
            // Normalizing twice is normalizing once: the stored value is already the
            // one spelling, so a later write of it cannot grow another separator.
            let again = normalized_source_uri(&actual);
            assert_eq!(
                again, actual,
                "case {case:?}: normalizing the stored value again must not change it, \
                 got {again:?}"
            );
        }
    }
}
