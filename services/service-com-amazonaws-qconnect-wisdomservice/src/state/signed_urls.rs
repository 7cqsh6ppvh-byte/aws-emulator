// SPDX-License-Identifier: CC0-1.0

//! The URLs this service hands out for a caller to FOLLOW later, and the one place it
//! signs them.
//!
//! `StartContentUpload` answers where to write an asset, `CreateContent` answers where to
//! read one back, and `CreateMessageTemplateAttachment` answers where an attachment's file
//! is downloaded from. None of those paths binds a modelled operation, so each is served
//! by this service's own data plane (`crate::service`) rather than by the generated
//! routing table.
//!
//! Every one of them is SIGNED here, through the emulator's own URL signer: the signature
//! names the method and path it was minted for and the instant it stops verifying, and the
//! emulator verifies it before the plane runs, so following such a URL is admitted by a
//! credential this emulator issued rather than by possession of an identifier. The record
//! the URL names, its own expiry and the headers a start call published stay as the
//! further constraints they were — the signature says the URL came from here, the record
//! says what the request may touch.
//!
//! AWS answers these three members with an Amazon S3 presigned URL, which is a
//! query-signed URL with an expiry: the same shape, signed by whoever serves it.

use std::time::{Duration, SystemTime};

use super::*;

/// One signed URL this service hands out: the text for the output member that carries it,
/// the instant it stops verifying for the member that reports that, and the headers a
/// caller must send with it.
#[derive(Debug, Clone)]
pub struct SignedDataPlaneUrl {
    /// The URL text, query-signed and absolute.
    pub url: String,
    /// The whole second the signature was minted in — a SigV4 date carries no fraction, so
    /// the instant the signature names is the second this one was signed in and not the
    /// fraction of it the call was served at.
    pub signed_at: SystemTime,
    /// When the signature stops verifying, for the `urlExpiry` member beside it.
    pub expires_at: SystemTime,
    /// The headers the caller must send for the signature to verify, over and above the
    /// ones the operation itself publishes: for a request that sends a body to a service
    /// outside the Amazon S3 family, the unsigned-payload marker.
    pub required_headers: Vec<(String, String)>,
}

impl SignedDataPlaneUrl {
    /// The instant a record carrying this URL reports for ITSELF, for a call served at `at`.
    ///
    /// The record reports its own instant and, beside it, the instant this signature stops
    /// verifying, and a reader compares the two: the difference is what the URL's time to
    /// live is. So the instant the record reports is never EARLIER than the second its own
    /// URL was signed in — the URL was signed while this very call was served, and a record
    /// written in the fraction of a second before the signature's own second would otherwise
    /// report a URL that expires MORE than its time to live after the record came into
    /// being, which no time to live would explain.
    pub fn instant_of(&self, at: SystemTime) -> SystemTime {
        at.max(self.signed_at)
    }
}

/// Sign `path` for `method`, valid for `time_to_live`, as the URL a caller follows.
///
/// THE ONE PLACE this service signs a URL, so every plane's locator is minted the same
/// way: the service's own signing name ([`ARN_NAMESPACE`], which is this endpoint's SigV4
/// signing name as well), the Region the request being served was signed for, and the path
/// exactly as the plane parses it back.
///
/// `None` when the signer refuses the request — an expiry outside the range it accepts, or
/// a path it cannot sign — which leaves the caller a modelled refusal rather than a URL
/// that could not be verified.
pub fn sign_data_plane_url(
    signer: &::smithy_server_runtime::UrlSigner,
    method: ::http::Method,
    region: &str,
    path: &str,
    time_to_live: Duration,
) -> Option<SignedDataPlaneUrl> {
    let request = ::smithy_server_runtime::SignedUrlRequest::new(method, ARN_NAMESPACE, path)
        .region(region);
    let signed = signer.sign(request, time_to_live).ok()?;
    let expires_at = signed.expires_at();
    Some(SignedDataPlaneUrl {
        url: signed.as_str().to_string(),
        // The signature stops verifying its time to live after the second it was minted in,
        // so that second is what the expiry it reports is counted from.
        signed_at: expires_at - time_to_live,
        expires_at,
        required_headers: signed
            .required_headers()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record's own instant, beside the expiry of the URL it carries, always says that URL
    /// lives its time to live — never more — whichever fraction of the signature's second the
    /// call was served in.
    ///
    /// The rows span where the call's instant falls against the second the signature was
    /// minted in: before it (a call served in the fraction before the clock rolled over), at
    /// it, inside it, and in a later second. The end-to-end cover is in this crate's
    /// `tests/all/message_template.rs`, which reads the two members back over the wire.
    #[test]
    fn a_signed_records_own_instant_is_never_before_the_second_its_url_was_signed_in() {
        let time_to_live = Duration::from_secs(30 * 60);
        let signed_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let signed = SignedDataPlaneUrl {
            url: "https://localhost/path".to_string(),
            signed_at,
            expires_at: signed_at + time_to_live,
            required_headers: Vec::new(),
        };
        // (case, the instant the call was served at). The record's instant and the signature
        // are read in ONE call, so they fall in the same second: the rows span where in that
        // second the call's own instant lands, and the fraction before it where a call served
        // as the clock rolled over lands.
        let cases: [(&str, SystemTime); 4] = [
            ("a call served before the signature's second", signed_at - Duration::from_millis(999)),
            ("a call served at that second", signed_at),
            ("a call served just inside that second", signed_at + Duration::from_millis(1)),
            ("a call served as that second ends", signed_at + Duration::from_millis(999)),
        ];
        for (case, at) in cases {
            let reported = signed.instant_of(at);
            assert!(
                reported >= signed_at,
                "case {case:?}: a record is never reported earlier than the second its URL was \
                 signed in ({signed_at:?}), got {reported:?}"
            );
            assert!(
                reported >= at,
                "case {case:?}: a record is never reported earlier than the call that wrote it \
                 ({at:?}), got {reported:?}"
            );
            let lives_for = signed
                .expires_at
                .duration_since(reported)
                .unwrap_or_else(|_| panic!("case {case:?}: {reported:?} is past the expiry"));
            assert!(
                lives_for <= time_to_live
                    && lives_for > time_to_live.saturating_sub(Duration::from_secs(1)),
                "case {case:?}: the URL must live at most its time to live {time_to_live:?} \
                 after the instant the record reports, and less than a second short of it, \
                 got {lives_for:?}"
            );
        }
    }
}
