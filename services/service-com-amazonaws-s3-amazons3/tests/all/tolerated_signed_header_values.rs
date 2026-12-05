// SPDX-License-Identifier: CC0-1.0

//! The boundary of the rule [`super::signed_request_bytes_as_sent`] pins: WHICH readings of a
//! signed header's value a signed request may be verified under, and which one it may not.
//!
//! SigV4 states each signed header's value "trimmed of excess white space before and after,
//! with sequential spaces converted into a single space" (AWS General Reference, *Create a
//! canonical request*). The fold is of SPACE: a value's other bytes stand where the request
//! put them. So a sender that folds every run of WHITESPACE — a tab among them — computes a
//! signature over a string this request's canonical form is not, and that signature is not
//! this request's: it is refused 403 `SignatureDoesNotMatch` in AWS's own words, and the write
//! it carried stores nothing.
//!
//! Pinned beside the positive rule because the two together are the rule: a service that
//! tolerated every reading of a value would verify a signature no sender of this request
//! computed, and one that tolerated only the folded reading refuses the senders this suite's
//! sibling admits.

use super::signed_request_bytes_as_sent::{emulator_holding, keys_in, send, Reading, Signed};
use super::signature_refusal_wording::SIGNATURE_MISMATCH_MESSAGE;

/// RULE: a signature taken over a reading of a signed value SigV4 does not state is not this
/// request's signature, so the request is refused and nothing is stored.
///
/// The rows differ along the whitespace the value carries, which is what decides whether the
/// sender's fold changed anything: a value with an interior tab and a value with a tab among
/// single spaces (neither of which SigV4 folds, so the signature is over another string), and
/// — the boundary — a value whose only run is of spaces, which both readings fold alike, so
/// the signature IS this request's and the write is served.
#[tokio::test]
async fn a_signature_over_a_reading_sigv4_does_not_state_is_refused() {
    let bucket = "uncanonical-header-bytes";
    let mut emulator = emulator_holding(bucket).await;

    // (case, the value as sent, whether folding every run of whitespace changes its canonical
    // form — i.e. whether the signature this row computes is the wrong one)
    let rows: [(&str, &[u8], bool); 3] = [
        ("an interior tab, folded away", b"left\tright", true),
        ("a tab among spaces, folded away", b"left \t right", true),
        ("a run of spaces, folded alike", b"left   right", false),
    ];

    for (index, (case, value, refused)) in rows.into_iter().enumerate() {
        let path = format!("/{bucket}/folded-{index}.txt");
        let answer = send(
            &emulator,
            &Signed {
                method: "PUT",
                path: &path,
                signs: &[("x-amz-meta-note", value.to_vec())],
                body: b"the signed bytes",
                declares: None,
                reading: Reading::EveryWhitespace,
            },
        )
        .await;
        match refused {
            true => assert_eq!(
                (answer.status, answer.error_code(), answer.error_message()),
                (
                    403,
                    "SignatureDoesNotMatch".to_string(),
                    SIGNATURE_MISMATCH_MESSAGE.to_string()
                ),
                "case {case:?}: expected AWS's signature-mismatch refusal, got {} with body \
                 {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            ),
            false => assert_eq!(
                answer.status, 200,
                "case {case:?}: the two readings agree on this value, so the signature is this \
                 request's, got {} with body {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            ),
        }
    }

    // And the refused writes stored nothing: the bucket holds only the key the one admitted
    // write made.
    let held = keys_in(&mut emulator, bucket).await;
    assert_eq!(
        held,
        vec!["folded-2.txt".to_string()],
        "a refused write must store nothing, got {held:?}"
    );
}
