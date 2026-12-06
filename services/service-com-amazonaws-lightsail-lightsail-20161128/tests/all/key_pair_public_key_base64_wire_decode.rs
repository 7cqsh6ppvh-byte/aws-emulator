// SPDX-License-Identifier: CC0-1.0

//! What a plain base64 client does with the public half a Lightsail response
//! reports — the `publicKeyBase64` of `CreateKeyPair` and of
//! `DownloadDefaultKeyPair` — driven over the wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk and
//! the handlers are exercised rather than bypassed.
//!
//! The rule under test: a member whose modelled type is `Base64` and whose
//! documentation fixes the key's type ("a base64-encoded public key of the
//! `ssh-rsa` type") carries the base64 of that key's own SSH wire encoding
//! ALONE, so a client DECODES the member as it stands — with a plain base64
//! decoder, nothing stripped off the front — and gets the key blob, which names
//! its algorithm inside itself (RFC 4253 section 6.6). No algorithm name of the
//! SSH public-key algorithm registry stands before the value, and the value
//! carries no whitespace.
//!
//! This suite reads the member the way a NON-OpenSSH consumer does: the decoded
//! bytes are handed to the key crate's WIRE decoder rather than to its text
//! parser, which is what a caller doing "decode, re-encode, fingerprint from the
//! decoded blob" does — the round trip the labelled rendering broke.
//!
//! The rows differ along what the rule generalises over: which call reports the
//! key, the Region the call is made in — including the one a request carrying no
//! credential scope is served in — and the name the reported pair is held under.

use serde_json::json;
use service_com_amazonaws_lightsail_lightsail_20161128::state::{
    DEFAULT_REGION, DEFAULT_SSH_KEY_NAME,
};

use crate::instance_lifecycle::Emulator;
// The algorithm name the member's documentation fixes is the encoding suite's,
// so this suite names it from one place.
use crate::key_pair_public_key_encoding::SSH_RSA;

/// Algorithm names an SSH public key line may open with, which a reported
/// `publicKeyBase64` opens with NONE of.
///
/// The names come from the SSH public-key algorithm registry as the key crate
/// writes them (`ssh_key::Algorithm::as_str`): the two this crate can name
/// through the crate itself are taken from it, and the rest are written out
/// here — among them algorithms neither this service nor this issue involves, so
/// the assertion is about a LABEL being absent rather than about the one label
/// this member used to carry.
const OTHER_ALGORITHM_NAMES: &[&str] = &[
    "ssh-dss",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "rsa-sha2-256",
    "rsa-sha2-512",
];

/// Which call reports the public key of a row.
#[derive(Clone, Copy, Debug)]
enum Reported {
    /// A create of the key pair the request names.
    Created,
    /// A download of the account's default key pair, which the first download
    /// mints.
    DefaultDownloaded,
}

/// One call that reports an SSH public key.
#[derive(Debug)]
struct Row {
    case: &'static str,
    reported: Reported,
    /// The name the reported pair is held under — the name a create asks for,
    /// and [`DEFAULT_SSH_KEY_NAME`] for the account's default pair.
    key_pair_name: &'static str,
    /// The Region of the call's credential scope, or `None` for a request that
    /// carries none, which is served in [`DEFAULT_REGION`].
    region: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a create with a hyphenated name, no credential scope",
        reported: Reported::Created,
        key_pair_name: "kp-wire-decode",
        region: None,
    },
    Row {
        case: "a create with underscores and digits, us-west-2",
        reported: Reported::Created,
        key_pair_name: "kp_2026_wire",
        region: Some("us-west-2"),
    },
    Row {
        case: "a create with the shortest admitted name, sa-east-1",
        reported: Reported::Created,
        key_pair_name: "W9",
        region: Some("sa-east-1"),
    },
    Row {
        case: "a download of the default pair, no credential scope",
        reported: Reported::DefaultDownloaded,
        key_pair_name: DEFAULT_SSH_KEY_NAME,
        region: None,
    },
    Row {
        case: "a download of the default pair, eu-west-3",
        reported: Reported::DefaultDownloaded,
        key_pair_name: DEFAULT_SSH_KEY_NAME,
        region: Some("eu-west-3"),
    },
];

impl Row {
    /// The Region this row's call is served in — its credential scope's, or the
    /// Region a request carrying none is served in.
    fn region(&self) -> &str {
        self.region.unwrap_or(DEFAULT_REGION)
    }

    /// Make this row's call, answering the reported `publicKeyBase64`.
    async fn report(&self, emulator: &Emulator) -> String {
        let (operation, body) = match self.reported {
            Reported::Created => ("CreateKeyPair", json!({"keyPairName": self.key_pair_name})),
            Reported::DefaultDownloaded => ("DownloadDefaultKeyPair", json!({})),
        };
        let (status, parsed) = emulator.call_in(self.region, operation, body).await;
        assert_eq!(
            status, 200,
            "case {}: expected {operation} in {} to be served, got {parsed:?}",
            self.case,
            self.region()
        );
        parsed["publicKeyBase64"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {}: expected publicKeyBase64, got {parsed:?}",
                    self.case
                )
            })
            .to_string()
    }
}

/// RULE: a reported `publicKeyBase64` is decoded as it stands by a plain base64
/// decoder and the bytes it yields are the key's own SSH wire encoding — so the
/// value carries no algorithm label and no whitespace, and the blob names the
/// documented algorithm itself.
#[tokio::test]
async fn a_reported_public_key_decodes_to_the_keys_ssh_wire_blob() {
    use ::base64::Engine;

    for row in ROWS {
        let case = &format!("{} ({})", row.case, row.region());
        // One emulator per row: a row is the FIRST call of its kind on a fresh
        // account, which is what mints the pair it reports.
        let emulator = Emulator::new();
        let reported = row.report(&emulator).await;

        // No label of the SSH public-key algorithm registry before the value —
        // not the algorithm this member's own documentation names, and not any
        // other.
        assert!(
            !reported.starts_with(SSH_RSA),
            "case {case}: expected no {SSH_RSA} label before the key, got {reported:?}"
        );
        for name in OTHER_ALGORITHM_NAMES {
            assert!(
                !reported.starts_with(name),
                "case {case}: expected no {name} label before the key, got {reported:?}"
            );
        }
        // No whitespace anywhere: a single base64 token, so there is no field
        // for a label or a comment to live in.
        assert!(
            !reported.chars().any(char::is_whitespace),
            "case {case}: expected one base64 token, got {reported:?}"
        );

        // Decoded as it stands, by a plain base64 decoder: this is the step the
        // labelled rendering failed.
        let decoded = ::base64::engine::general_purpose::STANDARD
            .decode(&reported)
            .unwrap_or_else(|error| {
                panic!("case {case}: expected a base64 value, got {reported:?}: {error}")
            });

        // The bytes are an SSH public key's own wire encoding, read by the
        // crate that implements it — the WIRE decoder, not the text parser, so
        // nothing of the value had to be stripped first.
        let key = ::ssh_key::PublicKey::from_bytes(&decoded).unwrap_or_else(|error| {
            panic!("case {case}: expected the decoded bytes to be an SSH public key: {error}")
        });
        assert_eq!(
            key.algorithm().as_str(),
            SSH_RSA,
            "case {case}: expected the blob to name the documented algorithm, got {reported:?}"
        );
        let rsa = key
            .key_data()
            .rsa()
            .unwrap_or_else(|| panic!("case {case}: expected an RSA public key, got {reported:?}"));
        assert!(
            !rsa.n().as_positive_bytes().unwrap_or_default().is_empty(),
            "case {case}: expected the blob to carry the key's modulus, got {reported:?}"
        );

        // And the value is the body of that key's OpenSSH line rather than the
        // line: the two renderings differ exactly by the label this member does
        // not carry.
        let line = key
            .to_openssh()
            .unwrap_or_else(|error| panic!("case {case}: expected the key to encode: {error}"));
        assert_ne!(
            line.trim_end(),
            reported,
            "case {case}: expected the key's blob rather than its whole OpenSSH line"
        );
        assert_eq!(
            line.split_whitespace().nth(1),
            Some(reported.as_str()),
            "case {case}: expected the body of the key's OpenSSH line, got {line:?}"
        );

        // The decoded blob is enough to re-import the pair: a client that holds
        // only what it decoded can hand the key back to the service, which is
        // the round trip the member exists for.
        let re_encoded = ::base64::engine::general_purpose::STANDARD.encode(&decoded);
        let (status, imported) = emulator
            .call_in(
                row.region,
                "ImportKeyPair",
                json!({
                    "keyPairName": format!("{}-decoded", row.key_pair_name),
                    "publicKeyBase64": re_encoded,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected the decoded and re-encoded key to import, got {imported:?}"
        );
    }
}
