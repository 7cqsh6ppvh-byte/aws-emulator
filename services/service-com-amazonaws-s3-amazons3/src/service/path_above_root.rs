// SPDX-License-Identifier: CC0-1.0

//! The one thing a request's URI PATH must satisfy before it addresses any resource at all:
//! its relative segments may not climb above the root.
//!
//! A path's `..` segment "removes the preceding segment and the `/`" when the reference is
//! resolved (RFC 3986, *Remove Dot Segments*), so a path carrying more parent segments than
//! there are segments in front of them names nothing under the root it was sent to — there
//! is no resource above `/`. Such a request is refused by the front door for its ADDRESS,
//! with a bare HTTP 400 and no body: nothing about a bucket, a key, a credential or a
//! signature has been read, so there is no error document to word and no caller to refuse.
//! What makes it matter is the request that carries it — a signed or presigned URL whose key
//! climbs out of the path it was signed for must not be served, in either direction: it is
//! neither the resource the signature covers nor one the sender can be told was written.
//!
//! An object KEY is an opaque string in which `.` and `..` are ordinary characters, so a
//! path whose segments resolve to a resource still under the root addresses the key exactly
//! as written and nothing here touches it (`tests/all/relative_path_segment_keys.rs` pins
//! that half). The address is read in the PATH-STYLE form every route of this service is
//! bound in, so the two address forms — the bucket in the path and the bucket in the host —
//! are judged by the same depth.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use ::aws_smithy_types::body::SdkBody;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// The routing key the refusal of such an address is held in this service's own table under:
/// a key the model's protocol never resolves, so no modelled request reaches it by name.
pub const REFUSE_PATH_ABOVE_ROOT: &str = "@refuse-path-above-root";

/// The status that refusal carries: the request-URI is unusable, which is a BAD REQUEST and
/// not an authorization failure.
const BAD_REQUEST_STATUS: u16 = 400;

/// Whether the relative segments of `path` climb above the root — at some point in the walk
/// a parent segment is reached with no segment left in front of it.
///
/// `path` is the request's address in path-style form (`/<bucket>/<key>`), so the root it is
/// judged against is the service root the request was sent to.
#[must_use]
pub(super) fn climbs_above_root(path: &str) -> bool {
    let mut depth: usize = 0;
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        match segment {
            "." => {}
            ".." => match depth.checked_sub(1) {
                Some(above) => depth = above,
                None => return true,
            },
            _ => depth += 1,
        }
    }
    false
}

/// The operation this service answers such a request with.
pub struct RefusePathAboveRoot;

impl RefusePathAboveRoot {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Default for RefusePathAboveRoot {
    fn default() -> Self {
        Self::new()
    }
}

impl ErasedOperation for RefusePathAboveRoot {
    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        _req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let status = StatusCode::try_from(BAD_REQUEST_STATUS)
                .expect("the status of an unusable request-URI is a status");
            RtResponse::new(status, SdkBody::empty())
        })
    }

    /// Served under NO scheme the framework verifies: the address is refused before anything
    /// about a credential is read, which is what a front door that never reaches the API
    /// does. Nothing is waved through — this operation IS the refusal of such a request.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a path climbs above the root exactly when its walk reaches a parent segment
    /// with nothing in front of it.
    #[test]
    fn only_a_path_whose_walk_leaves_the_root_climbs_above_it() {
        // The rows differ along where the parent segments sit, how many there are, whether
        // a current-directory segment or an empty one sits between them, and how deep the
        // path was when they were reached.
        let rows: [(&str, bool); 14] = [
            ("/", false),
            ("/bucket", false),
            ("/bucket/key.txt", false),
            ("/bucket/reports/../summary.txt", false),
            ("/bucket/reports/2026/../../escaped.txt", false),
            ("/bucket/..", false),
            ("/bucket/../", false),
            ("/bucket/reports/..", false),
            ("/bucket/./key.txt", false),
            ("/..", true),
            ("/../bucket/key.txt", true),
            ("/bucket/../../key.txt", true),
            ("/bucket/media/../../../clip.txt", true),
            ("/bucket/media/.././../../clip.txt", true),
        ];
        for (path, expected) in rows {
            let actual = climbs_above_root(path);
            assert_eq!(
                actual, expected,
                "case {path:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
