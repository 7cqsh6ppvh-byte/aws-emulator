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
//! The rule under test: a member that is the only place a response reports an
//! SSH public key carries that key's OpenSSH public-key line — the key-type
//! token, one space and the base64 of the key's own SSH wire encoding — so a
//! client that wants the KEY BYTES reads the line's second field and hands it to
//! a plain base64 decoder, and gets the blob, which names its algorithm inside
//! itself (RFC 4253 section 6.6). The token the value opens with is the one that
//! blob names and no other name of the SSH public-key algorithm registry, and
//! the value carries no further whitespace.
//!
//! This suite reads the member the way a NON-OpenSSH consumer does: the decoded
//! bytes are handed to the key crate's WIRE decoder rather than to its text
//! parser, which is what a caller doing "split, decode, fingerprint from the
//! decoded blob" does.
//!
//! The rows differ along what the rule generalises over: which call reports the
//! key, the Region the call is made in — including the one a request carrying no
//! credential scope is served in — and the name the reported pair is held under.

use serde_json::json;
use service_com_amazonaws_lightsail_lightsail_20161128::state::{
    DEFAULT_REGION, DEFAULT_SSH_KEY_NAME,
};

use crate::instance_lifecycle::Emulator;
// The algorithm name the member's documentation fixes and the cut between the
// key-type token and the key material are the encoding suite's, so this suite
// names neither itself.
use crate::key_pair_public_key_encoding::{reported_key_body, SSH_RSA};

/// Algorithm names an SSH public key line may open with, which a reported
/// `publicKeyBase64` opens with none of — it opens with the one name the key it
/// carries reports ([`SSH_RSA`]).
///
/// The names come from the SSH public-key algorithm registry as the key crate
/// writes them (`ssh_key::Algorithm::as_str`), among them algorithms neither this
/// service nor this issue involves, so the assertion is about the token naming
/// the key's OWN type rather than about one other label.
const OTHER_ALGORITHM_NAMES: &[&str] = &[
    "ssh-dss",
    "ssh-ed25519",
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

/// RULE: a reported `publicKeyBase64` is the key's OpenSSH line, so its second
/// field is decoded by a plain base64 decoder into the key's own SSH wire
/// encoding — and the token the value opens with is the one that blob names and
/// no other of the registry.
#[tokio::test]
async fn a_reported_public_key_decodes_to_the_keys_ssh_wire_blob() {
    use ::base64::Engine;

    for row in ROWS {
        let case = &format!("{} ({})", row.case, row.region());
        // One emulator per row: a row is the FIRST call of its kind on a fresh
        // account, which is what mints the pair it reports.
        let emulator = Emulator::new();
        let reported = row.report(&emulator).await;

        // The key-type token the value opens with is the key's own, and no other
        // label of the SSH public-key algorithm registry stands before the key.
        assert!(
            reported.starts_with(&format!("{SSH_RSA} ")),
            "case {case}: expected the {SSH_RSA} key type before the key, got {reported:?}"
        );
        for name in OTHER_ALGORITHM_NAMES {
            assert!(
                !reported.starts_with(name),
                "case {case}: expected no {name} label before the key, got {reported:?}"
            );
        }
        // Exactly two fields: the key type and the key, so there is no field for
        // a comment to live in and no line ending.
        let body = reported_key_body(case, &reported);
        assert_eq!(
            reported.split_whitespace().count(),
            2,
            "case {case}: expected the key type and one base64 token, got {reported:?}"
        );
        assert!(
            !body.chars().any(char::is_whitespace),
            "case {case}: expected one base64 token of key material, got {reported:?}"
        );

        // The key material, decoded by a plain base64 decoder.
        let decoded = ::base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap_or_else(|error| {
                panic!("case {case}: expected a base64 value, got {body:?}: {error}")
            });

        // The bytes are an SSH public key's own wire encoding, read by the
        // crate that implements it — the WIRE decoder, not the text parser.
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

        // And the value is that key's whole OpenSSH line, which the key's own
        // encoder writes: the two fields of the value are the line's.
        let line = key
            .to_openssh()
            .unwrap_or_else(|error| panic!("case {case}: expected the key to encode: {error}"));
        assert_eq!(
            line.trim_end(),
            reported,
            "case {case}: expected the key's whole OpenSSH line, got {line:?}"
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
