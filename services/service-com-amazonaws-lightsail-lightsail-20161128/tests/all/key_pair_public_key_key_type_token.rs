// SPDX-License-Identifier: CC0-1.0

//! Whether the public half a Lightsail response reports can be handed to an SSH
//! tool AS IT STANDS — the `publicKeyBase64` of `CreateKeyPair` and of
//! `DownloadDefaultKeyPair` — driven over the wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk and
//! the handlers are exercised rather than bypassed.
//!
//! The rule under test: a member that is the ONLY place a response reports an
//! SSH public key carries that key's whole OpenSSH public-key line, so its first
//! field is the key-type token the key itself reports and the value is read by
//! the OpenSSH text format reader with nothing added to it and nothing taken
//! off. A value missing that token is a key no SSH implementation accepts, and
//! the service's own reader of a submitted public key takes the reported value
//! unchanged, so a reported pair imports again exactly as it was reported.
//!
//! The rows differ along what the rule generalises over: WHICH reporting call
//! answers the key, how many pairs of one account are reported, the Region the
//! call is made in — including the one a request carrying no credential scope is
//! served in — and the name the pair is held under.

use serde_json::json;
use service_com_amazonaws_lightsail_lightsail_20161128::state::DEFAULT_SSH_KEY_NAME;

use crate::instance_lifecycle::Emulator;
// The key type the member's documentation fixes is the encoding suite's, so this
// suite names it from one place.
use crate::key_pair_public_key_encoding::SSH_RSA;

/// Which call reports the public half of a row.
#[derive(Clone, Copy, Debug)]
enum Reported {
    /// A create of each key pair the row names.
    Created,
    /// A download of the account's default key pair, which the first download
    /// mints. The row's names are the names the reported pair is read back
    /// under, so a download row names exactly the default pair.
    DefaultDownloaded,
}

/// One account's worth of calls that report an SSH public key.
#[derive(Debug)]
struct Row {
    case: &'static str,
    reported: Reported,
    /// The names the row's calls report a pair under.
    key_pair_names: &'static [&'static str],
    /// The Region of the call's credential scope, or `None` for a request that
    /// carries none.
    region: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one create, a hyphenated name, no credential scope",
        reported: Reported::Created,
        key_pair_names: &["kp-key-type-token"],
        region: None,
    },
    Row {
        case: "three creates of one account, mixed names, us-west-2",
        reported: Reported::Created,
        key_pair_names: &["kp_2026_token", "KP-Token-B", "t7"],
        region: Some("us-west-2"),
    },
    Row {
        case: "a create with the shortest admitted name, eu-central-1",
        reported: Reported::Created,
        key_pair_names: &["T9"],
        region: Some("eu-central-1"),
    },
    Row {
        case: "a download of the default pair, ap-northeast-1",
        reported: Reported::DefaultDownloaded,
        key_pair_names: &[DEFAULT_SSH_KEY_NAME],
        region: Some("ap-northeast-1"),
    },
    Row {
        case: "a download of the default pair, no credential scope",
        reported: Reported::DefaultDownloaded,
        key_pair_names: &[DEFAULT_SSH_KEY_NAME],
        region: None,
    },
];

impl Row {
    /// Make this row's calls, answering each reported `publicKeyBase64` beside
    /// the name its pair is held under.
    async fn report(&self, emulator: &Emulator) -> Vec<(&'static str, String)> {
        let mut reported = Vec::new();
        for name in self.key_pair_names {
            let (operation, body) = match self.reported {
                Reported::Created => ("CreateKeyPair", json!({"keyPairName": name})),
                Reported::DefaultDownloaded => ("DownloadDefaultKeyPair", json!({})),
            };
            let (status, parsed) = emulator.call_in(self.region, operation, body).await;
            assert_eq!(
                status, 200,
                "case {}: expected {operation} for {name} to be served, got {parsed:?}",
                self.case
            );
            let value = parsed["publicKeyBase64"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {}: expected publicKeyBase64 for {name}, got {parsed:?}",
                        self.case
                    )
                })
                .to_string();
            reported.push((*name, value));
        }
        reported
    }
}

/// The `fingerprint` the account publishes for the key pair `name`, read back
/// through `GetKeyPair`.
async fn published_fingerprint(
    emulator: &Emulator,
    case: &str,
    region: Option<&str>,
    name: &str,
) -> String {
    let (status, body) = emulator
        .call_in(region, "GetKeyPair", json!({"keyPairName": name}))
        .await;
    assert_eq!(
        status, 200,
        "case {case}: expected the held key pair {name} to be read back, got {body:?}"
    );
    body["keyPair"]["fingerprint"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected a fingerprint, got {body:?}"))
        .to_string()
}

/// RULE: a reported public half opens with the key-type token the key itself
/// reports, so the OpenSSH text reader takes the value with nothing added to it
/// — and the service's own reader of a submitted public key takes that same
/// value, publishing for it the fingerprint the reported pair carries.
#[tokio::test]
async fn a_reported_public_key_carries_the_key_type_token_an_ssh_tool_reads() {
    for row in ROWS {
        // One emulator per row: a row's calls are the first of their kind on a
        // fresh account, which is what mints the pairs they report.
        let emulator = Emulator::new();

        for (name, reported) in row.report(&emulator).await {
            let case = &format!("{}, pair {name}", row.case);

            // The value's FIRST field is a key-type token: the defect this rule
            // is about is a value that opens straight into the key material.
            let token = reported
                .split(' ')
                .next()
                .unwrap_or_else(|| panic!("case {case}: expected a key type, got {reported:?}"));
            assert_eq!(
                token, SSH_RSA,
                "case {case}: expected the key type before the key, got {reported:?}"
            );

            // Read by the crate that implements the OpenSSH text formats with
            // NOTHING added to the value — the step an `authorized_keys` file,
            // `ssh-keygen` and `ssh-import-id` each perform on it.
            let key = ::ssh_key::PublicKey::from_openssh(&reported).unwrap_or_else(|error| {
                panic!(
                    "case {case}: expected {reported:?} to be read as it stands as an SSH public \
                     key: {error}"
                )
            });
            // The token is the one the KEY reports, read off the key rather
            // than assumed, so the token and the key behind it agree.
            assert_eq!(
                key.algorithm().as_str(),
                token,
                "case {case}: expected the key's own type in the token, got {reported:?}"
            );
            // No comment field: a comment names the key's owner, not the key.
            assert!(
                key.comment().is_empty(),
                "case {case}: expected no comment field, got {reported:?}"
            );

            // The value imports back into the service as it stands, and the
            // account publishes for the imported pair the fingerprint it
            // publishes for the pair the value was reported from — so the two
            // sides of the round trip agree about the form and about the key.
            let imported_name = format!("{name}-token-reimported");
            let (status, imported) = emulator
                .call_in(
                    row.region,
                    "ImportKeyPair",
                    json!({"keyPairName": imported_name, "publicKeyBase64": reported}),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case}: expected the reported value to import as it stands, got {imported:?}"
            );
            let source = published_fingerprint(&emulator, case, row.region, name).await;
            let round_tripped =
                published_fingerprint(&emulator, case, row.region, &imported_name).await;
            assert_eq!(
                round_tripped, source,
                "case {case}: expected the imported value to carry the reported pair's key, whose \
                 published fingerprint is {source:?}"
            );
        }
    }
}
