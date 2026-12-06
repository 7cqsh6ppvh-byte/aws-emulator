// SPDX-License-Identifier: CC0-1.0

//! What a client that follows `UserImportJobType.PreSignedUrl` verbatim is answered, driven
//! on an emulator that VERIFIES every request signature — the only emulator on which a
//! published pre-signed address has to be redeemable at all.
//!
//! RULE: the signature of a SigV4 query-signed address covers exactly the headers its own
//! `X-Amz-SignedHeaders` element names, so a `PUT` that sends those headers with the values
//! the address bound is the request that address was signed for: it VERIFIES and the object
//! store takes the file (HTTP 200), whatever OTHER headers the client happens to send beside
//! them, however many records the file carries and whichever Region the address was signed
//! for. The answer then reports the server-side encryption the stored object is held under —
//! `x-amz-server-side-encryption`, and for an Amazon Web Services KMS one the key it resolved
//! to in `x-amz-server-side-encryption-aws-kms-key-id` — and the file is the one the job
//! imports, so the start the empty-handed job is refused now succeeds. A `PUT` that LEAVES
//! one of the signed headers out is not that request: it is refused HTTP 403 with the code and
//! the fixed sentence the signing layer words for a signature that does not verify, reports no
//! encryption, and stores nothing.
//!
//! The rows differ along what the rule generalises over: the headers the client sends beside
//! the ones the address binds (none, the file's content type, and the set an HTTP client adds
//! of its own), the number of records the file carries (its floor of none, one, several, and
//! a file of many), and the Region the create — and so the address — was signed for. Each row
//! drives pools and jobs of its OWN, so no row's answer rests on what another row wrote.
//!
//! The emulator, the write and the reading of its answer are the upload plane's shared ones
//! (`crate::user_import_csv_presigned_target`), so what this suite sends and how it reads a
//! refusal cannot drift from what the suites beside it send and read.
//!
//! Nothing here waits for a span of time: every verdict asserted is answered by the call that
//! earns it.

use std::collections::{BTreeMap, BTreeSet};

use crate::user_import_csv_presigned_target::{
    authenticating_router, can_start_in, put, query_fields, signed_job_in, signed_pool_in,
    store_error, Answer, ENCRYPTION_HEADER, ENCRYPTION_RESPONSE_HEADER, KEY_ID_RESPONSE_HEADER,
};

/// The query field a pre-signed address names the headers its signature covers in (AWS
/// Signature Version 4, "Authenticating requests: using query parameters").
const SIGNED_HEADERS_FIELD: &str = "X-Amz-SignedHeaders";

/// The headers the published address BINDS: the `host` every pre-signed address signs, and the
/// server-side encryption the import bucket's writes carry, which AWS's own import procedure
/// sends as `x-amz-server-side-encryption: aws:kms` (Amazon Cognito Developer Guide,
/// "Importing users into user pools from a CSV file"). `host` is the address's own authority,
/// so only the second carries a value a client has to be told.
const BOUND_HEADER_NAMES: [&str; 2] = ["host", ENCRYPTION_HEADER.0];

/// The code the signing layer answers a signature that does not verify with, and the fixed
/// sentence it words that one condition in. Neither carries a value from the request.
const SIGNATURE_DOES_NOT_MATCH: (&str, &str) = (
    "SignatureDoesNotMatch",
    "The request signature we calculated does not match the signature you provided. Check \
     your key and signing method.",
);

/// One row of the table.
struct Row {
    case: &'static str,
    /// The Region the create, and so the address it publishes, is signed for.
    region: &'static str,
    /// The headers the client sends BESIDE the ones the address binds. The signature covers
    /// none of them.
    beside: &'static [(&'static str, &'static str)],
    /// How many records the file carries after its header row.
    records: usize,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the documented upload: the file's content type beside the bound header",
            region: "us-east-1",
            beside: &[("content-type", "text/csv")],
            records: 1,
        },
        Row {
            case: "an upload sending nothing beside the bound header",
            region: "us-east-1",
            beside: &[],
            records: 3,
        },
        Row {
            case: "an upload sending the headers an HTTP client adds of its own",
            region: "us-east-1",
            beside: &[
                ("content-type", "text/csv"),
                ("accept", "*/*"),
                ("accept-encoding", "identity"),
                ("user-agent", "emulator-upload-client/1.0"),
            ],
            records: 25,
        },
        Row {
            case: "an upload of a file carrying its header row alone",
            region: "us-east-1",
            beside: &[("content-type", "text/csv")],
            records: 0,
        },
        Row {
            case: "an upload to an address signed for another Region",
            region: "eu-west-3",
            beside: &[("content-type", "text/csv")],
            records: 1,
        },
    ]
}

/// The CSV file of a row: the import header row this suite writes, then one record per user.
///
/// The usernames are the row's own, so a row's users are never another row's.
fn csv_of(case_index: usize, records: usize) -> String {
    let mut file = String::from("cognito:username,email\n");
    for record in 0..records {
        let user = format!("user-{case_index}-{record}");
        file.push_str(&format!("{user},{user}@example.com\n"));
    }
    file
}

/// Whether `value` addresses a KMS key of the account every emulated resource belongs to:
/// `arn:aws:kms:<region>:<account>:key/<key-id>`, with a Region, that account and a key id.
///
/// Written out here rather than read off any service, so what the answer is required to carry
/// is stated independently of how the store resolved it. The Region of the key is not asserted
/// because a query-presigned request's own Region is not yet read from its credential scope
/// (`issues/things-that-do-not-work/20261207T000000Z-s3-the-region-of-a-query-presigned-request.md`).
fn names_a_kms_key(value: &str) -> bool {
    let fields: Vec<&str> = value.split(':').collect();
    let ["arn", "aws", "kms", region, account, resource] = fields[..] else {
        return false;
    };
    !region.is_empty()
        && account == ::engine::emulator_account_id()
        && resource.strip_prefix("key/").is_some_and(|id| !id.is_empty())
}

/// The decoded value of the query field `name` of `url`.
fn query_field(case: &str, url: &str, name: &str) -> String {
    query_fields(case, url)
        .into_iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("case {case:?}: the address carries {name}, got {url}"))
}

/// A `PUT` sending exactly the headers the published address signs is the request that
/// address was minted for: it is taken, the answer reports the encryption the stored object is
/// held under, and the file is the one the job imports. One that leaves a signed header out is
/// refused for the signature and stores nothing.
#[tokio::test]
async fn a_put_sending_the_headers_the_address_signs_is_taken_and_reports_its_encryption() {
    let router = authenticating_router();

    // The keys the uploads made with each Region's addresses were encrypted under, so the
    // report can be checked for being the store's own key rather than a value minted per
    // write.
    let mut keys_by_region: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            region,
            beside,
            records,
        } = row;
        let user_pool_id =
            signed_pool_in(&router, region, &format!("signed-headers-pool-{index}")).await;
        let file = csv_of(index, records);

        let taken = signed_job_in(&router, region, &user_pool_id, &format!("taken-{index}")).await;

        // The address states which headers its signature covers, and they are the ones this
        // suite sends: a list naming any other header would mean the client is sending a set
        // the signature was not made over.
        let signed_headers = query_field(case, &taken.url, SIGNED_HEADERS_FIELD);
        let named: BTreeSet<&str> = signed_headers.split(';').collect();
        assert_eq!(
            named,
            BOUND_HEADER_NAMES.iter().copied().collect::<BTreeSet<&str>>(),
            "case {case:?}: expected the address to sign {BOUND_HEADER_NAMES:?}, got \
             {signed_headers:?}"
        );

        // The write: the bound header with the value the address bound it with, plus whatever
        // else this row's client sends.
        let mut headers: Vec<(&str, &str)> = vec![ENCRYPTION_HEADER];
        headers.extend(beside.iter().copied());
        let answer = put(&router, &taken.url, &headers, file.clone().into_bytes()).await;
        assert_eq!(
            (answer.status, answer.text().as_str()),
            (200, ""),
            "case {case:?}: the published address must take the {} byte file beside headers \
             {beside:?}, got {} with {:?}",
            file.len(),
            answer.status,
            answer.text()
        );

        // What the answer reports is the encryption the object is STORED under: the
        // server-side encryption the write asked for, and the key that encryption resolved to.
        assert_eq!(
            answer.encryption.as_deref(),
            Some(ENCRYPTION_HEADER.1),
            "case {case:?}: expected {ENCRYPTION_RESPONSE_HEADER}: {}, got {:?}",
            ENCRYPTION_HEADER.1,
            answer.encryption
        );
        let key_id = key_of(case, &answer);
        // The value is a KEY this emulator holds, addressed the way a KMS key is addressed —
        // `arn:aws:kms:<region>:<account>:key/<key-id>`, a regional resource of the account
        // every emulated resource belongs to — rather than a value invented for the answer.
        assert!(
            names_a_kms_key(&key_id),
            "case {case:?}: expected {KEY_ID_RESPONSE_HEADER} to name a KMS key of this \
             account (arn:aws:kms:<region>:{account}:key/<key-id>), got {key_id:?}",
            account = ::engine::emulator_account_id(),
        );
        keys_by_region.entry(region).or_default().insert(key_id);

        // The file reached the job the address named: the start that an empty-handed job is
        // refused is served for this one.
        let (started, payload) = can_start_in(&router, region, &user_pool_id, &taken.job_id).await;
        assert!(
            started,
            "case {case:?}: the job whose file arrived must start, got {payload}"
        );

        // The same write, to a job of its own, with the bound header LEFT OUT: not the request
        // the address was signed for.
        let refused =
            signed_job_in(&router, region, &user_pool_id, &format!("refused-{index}")).await;
        let answer = put(&router, &refused.url, beside, file.clone().into_bytes()).await;
        assert_eq!(
            answer.status, 403,
            "case {case:?}: a write omitting {} must be refused 403, got {} with {:?}",
            ENCRYPTION_HEADER.0,
            answer.status,
            answer.text()
        );
        // The document, its form and its naming of the request are read the way every suite of
        // this plane reads a refusal, which also asserts that nothing was encrypted.
        let (code, message) = store_error(case, &answer);
        assert_eq!(
            (code.as_str(), message.as_str()),
            SIGNATURE_DOES_NOT_MATCH,
            "case {case:?}: expected the signature refusal of the signing layer, got \
             {code:?} with {message:?}"
        );
        let (started, payload) =
            can_start_in(&router, region, &user_pool_id, &refused.job_id).await;
        assert!(
            !started,
            "case {case:?}: a refused write must leave the job with nothing to import, got \
             {payload}"
        );
    }

    // The key is the Amazon Web Services managed key of the store rather than one minted per
    // write: every upload made with an address signed for one Region is encrypted under the
    // same key.
    for (region, keys) in &keys_by_region {
        assert_eq!(
            keys.len(),
            1,
            "region {region:?}: every upload must name the one managed key the store encrypts \
             under, got {keys:?}"
        );
    }
}

/// The key `answer` reports the stored object's encryption under.
fn key_of(case: &str, answer: &Answer) -> String {
    answer.key_id.clone().unwrap_or_else(|| {
        panic!(
            "case {case:?}: an Amazon Web Services KMS encryption names its key in \
             {KEY_ID_RESPONSE_HEADER}, got none"
        )
    })
}
