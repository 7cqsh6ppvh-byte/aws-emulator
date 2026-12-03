// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the S3 ACCESS POINT ALIAS a sequence store's read set files
//! are addressed under.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rule under test: a sequence store's files are reached through an S3 access point
//! whose alias is what a client addresses as the bucket, and S3 forms that alias as
//! `<access point name>-<34 lowercase alphanumerics>-s3alias`; the access point fronting a
//! sequence store is named for the account that owns the store plus a 7-digit
//! service-assigned segment, so the alias leads with that 12-digit account id — the same
//! one that leads the object key — and is 63 characters wide. The alias is assigned once
//! per store, so it is the same in every file of every read set that store holds, differs
//! between stores, and does not change between reads.
//!
//! The service-assigned segments are environment-specific, so what is asserted about them
//! is their width and their alphabet, never their value.

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::{
    service_state, S3_ACCESS_POINT_ALIAS_SUFFIX, S3_ACCESS_POINT_ALIAS_WIDTH,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_upload, created_upload_id, emulator_holding_its_engine, REFERENCE_ARN,
};
use crate::private_workflow_runs::call;
use crate::read_set_upload_parts::{complete_upload, parts_list, upload_all};
use crate::sequence_stores::{create_store, created_store_id};

/// The width of the service-assigned segment of the access point's own name.
/// Source: S3's alias form `<access point name>-<34 lowercase alphanumerics>-s3alias`,
/// where a sequence store's access point name is `<account id>-<7 decimal digits>`.
const ALIAS_DIGIT_SEGMENT_WIDTH: usize = 7;

/// The width of the service-assigned string S3 appends to the name, from the same form.
const ALIAS_ALNUM_SEGMENT_WIDTH: usize = 34;

/// Every `ReadSetFiles` member a read set can report a file under.
/// Source: `smithy_query(query="shape",shape="ReadSetFiles")` -> source1, source2, index.
const READ_SET_FILE_MEMBERS: &[&str] = &["source1", "source2", "index"];

/// Assert `bucket` is the alias of the S3 access point a sequence store owned by this
/// account is fronted by, and answer the account id it leads with.
///
/// The widths, the alphabets, the segment count and the suffix are the requirement; the
/// two service-assigned segments' values are environment-specific and are not asserted.
pub(crate) fn assert_s3_access_point_alias(case: &str, bucket: &str) -> String {
    assert_eq!(
        bucket.len(),
        S3_ACCESS_POINT_ALIAS_WIDTH,
        "case {case:?}: expected a {S3_ACCESS_POINT_ALIAS_WIDTH}-character access point \
         alias, got {bucket:?}"
    );
    // Every character of the alias must also be one the modelled `S3Uri` bucket pattern
    // (`[a-z0-9][a-z0-9-.]{1,61}[a-z0-9]`) admits.
    assert!(
        bucket
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.'),
        "case {case:?}: expected a bucket name the modelled S3Uri pattern admits, got \
         {bucket:?}"
    );
    let segments: Vec<&str> = bucket.split('-').collect();
    let [account, digits, alphanumerics, suffix] = segments.as_slice() else {
        panic!(
            "case {case:?}: expected <account id>-<digits>-<alphanumerics>-\
             {S3_ACCESS_POINT_ALIAS_SUFFIX}, got {bucket:?}"
        )
    };
    assert_eq!(
        *suffix, S3_ACCESS_POINT_ALIAS_SUFFIX,
        "case {case:?}: expected the access point alias suffix, got {bucket:?}"
    );
    assert_eq!(
        *account,
        engine::emulator_account_id(),
        "case {case:?}: expected the owning account id to lead the access point name, got \
         {bucket:?}"
    );
    assert_eq!(
        digits.len(),
        ALIAS_DIGIT_SEGMENT_WIDTH,
        "case {case:?}: expected a {ALIAS_DIGIT_SEGMENT_WIDTH}-digit first segment, got \
         {digits:?} in {bucket:?}"
    );
    assert!(
        digits.bytes().all(|b| b.is_ascii_digit()),
        "case {case:?}: expected decimal digits in the first segment, got {digits:?}"
    );
    assert_eq!(
        alphanumerics.len(),
        ALIAS_ALNUM_SEGMENT_WIDTH,
        "case {case:?}: expected a {ALIAS_ALNUM_SEGMENT_WIDTH}-character second segment, \
         got {alphanumerics:?} in {bucket:?}"
    );
    assert!(
        alphanumerics
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase()),
        "case {case:?}: expected lowercase alphanumerics in the second segment, got \
         {alphanumerics:?}"
    );
    (*account).to_string()
}

/// A row of the table: the store the read set is ingested into, what was uploaded, and
/// which files that upload forms.
struct AliasCase {
    /// How the row is reported in a failure, and the read set's name.
    case: &'static str,
    /// The `CreateSequenceStore` body, so the rule is asserted over stores that differ in
    /// what the create carried.
    store: Value,
    /// The `sourceFileType` the row uploads.
    source_file_type: &'static str,
    /// The members the upload is initiated with around the required ones.
    upload: Value,
    /// The parts uploaded into it: source file, part number, content.
    parts: Vec<(&'static str, i32, Vec<u8>)>,
    /// The `ReadSetFiles` members the completed read set must report a file under.
    files: &'static [&'static str],
}

/// The table: one row per way the store, the upload and the ingested content can differ,
/// so the rule is asserted over the class and not over one request. The rows vary along
/// which members the create carried, the ETag algorithm family, the source format
/// (compressed and uncompressed, aligned and unaligned), the number of source files, the
/// number and size of the parts, and the length of the read set's name.
fn alias_cases() -> Vec<AliasCase> {
    vec![
        AliasCase {
            case: "one uncompressed FASTQ source in a store created with only a name",
            store: json!({ "name": "alias-store-plain" }),
            source_file_type: "FASTQ",
            upload: json!({}),
            parts: vec![(
                "SOURCE1",
                1,
                b"@read1\nACGTACGTACGT\n+\n!!!!!!!!!!!!\n".to_vec(),
            )],
            files: &["source1"],
        },
        AliasCase {
            case: "a paired gzip FASTQ upload into a store with an access log location",
            store: json!({
                "name": "alias-store-with-access-log",
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/alias/" },
            }),
            source_file_type: "FASTQ",
            upload: json!({ "description": "reads for the alias table" }),
            parts: vec![
                ("SOURCE1", 1, vec![0x1f, 0x8b, 0x08, 0x00, 0xff, 0xfe]),
                ("SOURCE2", 1, vec![b'N'; 32]),
                ("SOURCE2", 2, vec![b'A'; 7]),
            ],
            files: &["source1", "source2"],
        },
        AliasCase {
            case: "a uBAM upload into a SHA256up store",
            store: json!({
                "name": "alias-store-sha256",
                "eTagAlgorithmFamily": "SHA256up",
            }),
            source_file_type: "UBAM",
            upload: json!({ "generatedFrom": "1000 Genomes" }),
            parts: vec![("SOURCE1", 4, vec![0x42; 128])],
            files: &["source1"],
        },
        AliasCase {
            case: "an aligned CRAM upload into a described SHA512up store",
            store: json!({
                "name": "alias-store-sha512",
                "description": "the store the aligned row ingests into",
                "eTagAlgorithmFamily": "SHA512up",
            }),
            source_file_type: "CRAM",
            upload: json!({ "referenceArn": REFERENCE_ARN }),
            parts: vec![
                ("SOURCE1", 7, vec![b'T'; 10]),
                ("SOURCE1", 9, vec![b'G'; 3]),
            ],
            files: &["source1"],
        },
    ]
}

/// `GET /sequencestore/{store}/readset/{id}/metadata`.
async fn read_set_metadata(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    read_set_id: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/sequencestore/{sequence_store_id}/readset/{read_set_id}/metadata"),
        None,
    )
    .await
}

/// Initiate an upload of `parts` into `sequence_store_id`, complete it, and answer the
/// read set id the completion formed.
async fn ingest_read_set(
    router: &MultiServiceRouter,
    case: &str,
    sequence_store_id: &str,
    name: &str,
    source_file_type: &str,
    extra: &Value,
    parts: &[(&'static str, i32, Vec<u8>)],
) -> String {
    let mut body = json!({
        "name": name,
        "subjectId": format!("subject for {case}"),
        "sampleId": format!("sample for {case}"),
        "sourceFileType": source_file_type,
    });
    if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (member, value) in extra {
            target.insert(member.clone(), value.clone());
        }
    }
    let (status, created) = create_upload(router, sequence_store_id, &body).await;
    let upload_id = created_upload_id(case, status, &created);
    let listed = upload_all(router, case, sequence_store_id, &upload_id, parts).await;
    let (status, completed) =
        complete_upload(router, sequence_store_id, &upload_id, &parts_list(&listed)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CompleteMultipartReadSetUpload, got {completed:?}"
    );
    completed
        .get("readSetId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: completion carried no readSetId, got {completed:?}")
        })
        .to_string()
}

/// The `s3Access.s3Uri` of every file the read set reports, keyed by its `ReadSetFiles`
/// member, after asserting the read reported exactly `expected` files.
fn reported_file_uris(case: &str, metadata: &Value, expected: &[&str]) -> Vec<(String, String)> {
    let files = metadata
        .get("files")
        .unwrap_or_else(|| panic!("case {case:?}: metadata carried no files, got {metadata:?}"));
    let mut uris = Vec::new();
    for member in READ_SET_FILE_MEMBERS {
        let file = files.get(member);
        if !expected.contains(member) {
            assert!(
                file.is_none(),
                "case {case:?}: expected no {member} file, got {files:?}"
            );
            continue;
        }
        let file = file.unwrap_or_else(|| {
            panic!("case {case:?}: expected a {member} file, got {files:?}")
        });
        let s3_uri = file
            .get("s3Access")
            .and_then(|access| access.get("s3Uri"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an s3Access.s3Uri for {member}, got {file:?}")
            });
        uris.push(((*member).to_string(), s3_uri.to_string()));
    }
    uris
}

/// The bucket and the key of one `s3://` URI.
fn split_s3_uri(case: &str, s3_uri: &str) -> (String, String) {
    let address = s3_uri
        .strip_prefix("s3://")
        .unwrap_or_else(|| panic!("case {case:?}: expected an s3:// URI, got {s3_uri:?}"));
    let (bucket, key) = address
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected a bucket and a key in {s3_uri:?}"));
    (bucket.to_string(), key.to_string())
}

/// Every file of an ingested read set is addressed under the store's own access point
/// alias: the account-scoped, 63-character `-s3alias` form, leading with the same account
/// id the object key leads with, identical across the files of one read set, and the alias
/// the store itself holds.
#[tokio::test]
async fn read_set_files_are_addressed_under_the_store_access_point_alias() {
    let (router, engine) = emulator_holding_its_engine();
    for row in alias_cases() {
        let case = row.case;
        let (status, created) = create_store(&router, &row.store).await;
        let store = created_store_id(case, status, &created);
        let read_set_id = ingest_read_set(
            &router,
            case,
            &store,
            case,
            row.source_file_type,
            &row.upload,
            &row.parts,
        )
        .await;

        let (status, metadata) = read_set_metadata(&router, &store, &read_set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReadSetMetadata, got {metadata:?}"
        );
        let uris = reported_file_uris(case, &metadata, row.files);
        assert_eq!(
            uris.len(),
            row.files.len(),
            "case {case:?}: expected one s3Uri per ingested source, got {uris:?}"
        );

        // The alias the store itself holds: the bucket is read off that record, not
        // re-derived per file or per read.
        let stored_alias = {
            let state = service_state(&*engine).expect("the omics service state");
            let registry = state.lock();
            registry
                .sequence_store(&store)
                .unwrap_or_else(|| panic!("case {case:?}: no sequence store {store} is stored"))
                .s3_access_point_alias
                .clone()
        };
        assert_s3_access_point_alias(case, &stored_alias);

        for (member, s3_uri) in &uris {
            let (bucket, key) = split_s3_uri(case, s3_uri);
            let account_id = assert_s3_access_point_alias(case, &bucket);
            assert_eq!(
                bucket, stored_alias,
                "case {case:?}: expected the {member} file under the alias the store holds, \
                 got {s3_uri:?}"
            );
            // The account the alias names is the account that owns the objects, which is
            // the first segment of the key.
            let key_account = key.split('/').next().unwrap_or_default();
            assert_eq!(
                key_account, account_id,
                "case {case:?}: expected the alias account id to lead the {member} key, got \
                 {s3_uri:?}"
            );
            let expected_prefix =
                format!("{account_id}/sequenceStore/{store}/readSet/{read_set_id}/");
            assert!(
                key.starts_with(&expected_prefix),
                "case {case:?}: expected the {member} key under this store and read set, got \
                 {s3_uri:?}"
            );
        }
    }
}

/// One alias per store, assigned once: the files of two read sets in one store report the
/// same bucket, a second read of the same read set reports the same URI, and two stores of
/// the same account report different aliases that nonetheless lead with that one account.
#[tokio::test]
async fn each_store_keeps_one_alias_and_no_two_stores_share_it() {
    let (router, _engine) = emulator_holding_its_engine();
    let parts: Vec<(&'static str, i32, Vec<u8>)> =
        vec![("SOURCE1", 1, b"@read1\nACGT\n+\n!!!!\n".to_vec())];

    let mut aliases: Vec<(String, String)> = Vec::new();
    for store_name in ["alias-stability-one", "alias-stability-two"] {
        let (status, created) = create_store(&router, &json!({ "name": store_name })).await;
        let store = created_store_id(store_name, status, &created);

        let mut buckets: Vec<String> = Vec::new();
        for read_set_name in ["first read set", "second read set"] {
            let case = format!("{store_name}/{read_set_name}");
            let read_set_id = ingest_read_set(
                &router,
                &case,
                &store,
                read_set_name,
                "FASTQ",
                &json!({}),
                &parts,
            )
            .await;
            // Two reads of one read set report the same address: a read derives nothing.
            for read in ["first read", "second read"] {
                let case = format!("{case}/{read}");
                let (status, metadata) = read_set_metadata(&router, &store, &read_set_id).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200 from GetReadSetMetadata, got {metadata:?}"
                );
                let uris = reported_file_uris(&case, &metadata, &["source1"]);
                for (_, s3_uri) in &uris {
                    let (bucket, _) = split_s3_uri(&case, s3_uri);
                    assert_s3_access_point_alias(&case, &bucket);
                    buckets.push(bucket);
                }
            }
        }
        assert!(
            buckets.windows(2).all(|pair| pair[0] == pair[1]),
            "case {store_name:?}: expected one alias for every read set file of a store, got \
             {buckets:?}"
        );
        let bucket = buckets
            .first()
            .unwrap_or_else(|| panic!("case {store_name:?}: no read set file was reported"))
            .clone();
        aliases.push((store.clone(), bucket));
    }

    let [(first_store, first_alias), (second_store, second_alias)] = aliases.as_slice() else {
        panic!("expected one alias per created store, got {aliases:?}");
    };
    assert_ne!(
        first_alias, second_alias,
        "case {first_store:?} vs {second_store:?}: expected a different access point alias \
         per store"
    );
    for (store, alias) in &aliases {
        assert!(
            alias.starts_with(&format!("{}-", engine::emulator_account_id())),
            "case {store:?}: expected every alias of this account to lead with its id, got \
             {alias:?}"
        );
    }
}
