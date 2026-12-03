// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a sequence store reports about ITSELF: the status it
//! rests in, its S3 access metadata, and the propagated set-level tag keys its create
//! configured.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns.
//!
//! The rules under test:
//!
//! * a sequence store is usable from the moment its create answers, so the create and
//!   every later read report it in the one terminal status it rests in — there is no
//!   transient status a caller has to poll through, and an upload can be initiated into
//!   the store straight away;
//! * a sequence store is fronted by an S3 access point from the moment it exists, so every
//!   response that reports a store carries its `s3Access`: the store's own `s3Uri` and the
//!   `s3AccessPointArn` of that access point, each satisfying the `@pattern` its modelled
//!   shape declares, and `accessLogLocation` only when the create configured one;
//! * the `s3Access` of a store is assigned once: it is the same in the create's answer and
//!   in every later read, and each store addresses its own prefix;
//! * the `propagatedSetLevelTags` a create configured are reported back — those keys, as
//!   the set they are, in one order and without repetition — and a create that configured
//!   none reports no such member.
//!
//! The access point's own address is environment-specific — a client reads it off the store
//! rather than constructing it — so what is asserted about it is its modelled pattern, how
//! it composes out of the store's identity, and that it does not move between reads; never
//! a recorded value.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{create_upload, created_upload_id};
use crate::private_workflow_runs::{assert_absent, assert_members, emulator, ACCOUNT, REGION};
use crate::sequence_store_s3_access_alias::assert_s3_access_point_alias;
use crate::sequence_stores::{create_store, created_store_id, get_store};

/// The `@pattern` of the modelled `S3Uri` the `s3Access$s3Uri` member targets.
/// Source: `smithy_query(query="shape",shape="SequenceStoreS3Access")` -> member `s3Uri`.
const S3_URI_PATTERN: &str = "^s3://([a-z0-9][a-z0-9-.]{1,61}[a-z0-9])/(.{1,1024})$";

/// The `@pattern` of the modelled `S3AccessPointArn` the `s3Access$s3AccessPointArn`
/// member targets.
/// Source: the same shape -> member `s3AccessPointArn` (also len 1..1024).
const S3_ACCESS_POINT_ARN_PATTERN: &str = "^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$";

/// The published bounds of that member's length (1..1024), from the same member.
const S3_ACCESS_POINT_ARN_LENGTH: (usize, usize) = (1, 1024);

/// The status a sequence store rests in, which is the one its create reports.
/// Source: `smithy_query(query="shape",shape="SequenceStoreStatus")` -> CREATING | ACTIVE |
/// UPDATING | DELETING | FAILED; a store is usable as soon as the create returns.
const SEQUENCE_STORE_STATUS: &str = "ACTIVE";

/// The suffix S3 appends, after the service-assigned string, to an access point's name to
/// form the alias a client addresses as a bucket.
/// Source: S3's alias form `<access point name>-<34 lowercase alphanumerics>-s3alias`.
const ALIAS_SUFFIX: &str = "-s3alias";

/// A row of the table: a create request, and what its `s3Access` and propagated tag keys
/// must answer with.
struct AccessCase {
    /// How the row is reported in a failure, and the store's `name`.
    case: &'static str,
    /// The request body, without the `name` the row's `case` fills in.
    request: Value,
    /// The `accessLogLocation` the responses must report, or `None` when the create
    /// configured no access logging and the member must be absent.
    access_log_location: Option<&'static str>,
    /// The `propagatedSetLevelTags` the responses must report, or `None` when the create
    /// configured none and the member must be absent.
    propagated: Option<Vec<&'static str>>,
}

/// Distinct tag keys inside the modelled `TagKey` length (1..128), one per entry.
fn tag_keys(count: usize) -> Vec<&'static str> {
    // The modelled `propagatedSetLevelTags` length is 0..50, so this names enough keys to
    // fill a list at that published bound.
    const KEYS: [&str; 50] = [
        "key00", "key01", "key02", "key03", "key04", "key05", "key06", "key07", "key08",
        "key09", "key10", "key11", "key12", "key13", "key14", "key15", "key16", "key17",
        "key18", "key19", "key20", "key21", "key22", "key23", "key24", "key25", "key26",
        "key27", "key28", "key29", "key30", "key31", "key32", "key33", "key34", "key35",
        "key36", "key37", "key38", "key39", "key40", "key41", "key42", "key43", "key44",
        "key45", "key46", "key47", "key48", "key49",
    ];
    KEYS[..count].to_vec()
}

/// The table: one row per way a create can differ, so the rules are asserted over the
/// class and not over one request. The rows vary along whether S3 access logging was
/// configured and in what form, the number and the form of the propagated tag keys, the
/// order they were supplied in, and which other optional members the create carried.
fn access_cases() -> Vec<AccessCase> {
    vec![
        AccessCase {
            case: "only the required name",
            request: json!({}),
            access_log_location: None,
            propagated: None,
        },
        AccessCase {
            case: "an access log location with a prefix",
            request: json!({
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/access/" },
            }),
            access_log_location: Some("s3://omics-emulator-logs/access/"),
            propagated: None,
        },
        AccessCase {
            case: "a bucket-only access log location",
            request: json!({
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs" },
            }),
            access_log_location: Some("s3://omics-emulator-logs"),
            propagated: None,
        },
        AccessCase {
            // The modelled `AccessLogLocation` pattern admits the empty string, which is
            // how a caller says "no access log location" explicitly; it is still a value
            // the create was given, so it is reported back.
            case: "an empty access log location",
            request: json!({ "s3AccessConfig": { "accessLogLocation": "" } }),
            access_log_location: Some(""),
            propagated: None,
        },
        AccessCase {
            case: "an S3 access config carrying no location at all",
            request: json!({ "s3AccessConfig": {} }),
            access_log_location: None,
            propagated: None,
        },
        AccessCase {
            case: "an empty propagated tag list",
            request: json!({ "propagatedSetLevelTags": [] }),
            access_log_location: None,
            propagated: Some(vec![]),
        },
        AccessCase {
            case: "one propagated tag key",
            request: json!({ "propagatedSetLevelTags": ["cohort"] }),
            access_log_location: None,
            propagated: Some(vec!["cohort"]),
        },
        AccessCase {
            // Service-prefixed keys, and in an order a request can perfectly well use:
            // the keys are a set, so what is reported is the set itself.
            case: "prefixed propagated tag keys the request listed unsorted",
            request: json!({
                "propagatedSetLevelTags": ["omics:subjectId", "omics:sampleId", "aaa"],
            }),
            access_log_location: None,
            propagated: Some(vec!["aaa", "omics:sampleId", "omics:subjectId"]),
        },
        AccessCase {
            // A key named twice is one key: what the store holds is the SET of keys.
            case: "a propagated tag key listed twice",
            request: json!({ "propagatedSetLevelTags": ["cohort", "project", "cohort"] }),
            access_log_location: None,
            propagated: Some(vec!["cohort", "project"]),
        },
        AccessCase {
            case: "propagated tag keys at the published bound",
            request: json!({ "propagatedSetLevelTags": tag_keys(50) }),
            access_log_location: None,
            propagated: Some(tag_keys(50)),
        },
        AccessCase {
            case: "every S3 access member at once",
            request: json!({
                "description": "the store the whole row configures",
                "eTagAlgorithmFamily": "SHA512up",
                "fallbackLocation": "s3://omics-emulator-fallback/failed/",
                "propagatedSetLevelTags": ["project", "omics:sampleId"],
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/all/" },
            }),
            access_log_location: Some("s3://omics-emulator-logs/all/"),
            propagated: Some(vec!["omics:sampleId", "project"]),
        },
    ]
}

/// The request body for a row: its own members plus the `name` the row's `case` names it
/// by.
fn request_for(row: &AccessCase) -> Value {
    let mut body = row.request.as_object().cloned().unwrap_or_default();
    body.insert("name".to_string(), Value::String(row.case.to_string()));
    Value::Object(body)
}

/// The `s3Access` structure of a response, after asserting it is present.
fn s3_access(case: &str, via: &str, body: &Value) -> Value {
    body.get("s3Access")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?} read via {via}: expected an s3Access, got {body:?}")
        })
}

/// One string member of an `s3Access`, after asserting it is present.
fn member(case: &str, access: &Value, name: &str) -> String {
    access
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an s3Access.{name}, got {access:?}"))
        .to_string()
}

/// Assert the `s3Access` of the store `id` is the S3 access metadata of that store: an
/// `s3Uri` and an `s3AccessPointArn` that satisfy their modelled patterns, address the
/// store's own prefix under its access point, and name one access point; plus the
/// `accessLogLocation` the create configured, and nothing when it configured none.
fn assert_s3_access(case: &str, id: &str, access: &Value, access_log_location: Option<&str>) {
    // The members' own modelled `@pattern`s, compiled rather than restated by hand.
    let s3_uri_pattern = regex::Regex::new(S3_URI_PATTERN).expect("the S3Uri pattern compiles");
    let arn_pattern = regex::Regex::new(S3_ACCESS_POINT_ARN_PATTERN)
        .expect("the S3AccessPointArn pattern compiles");

    let s3_uri = member(case, access, "s3Uri");
    assert!(
        s3_uri_pattern.is_match(&s3_uri),
        "case {case:?}: expected an s3Uri the modelled pattern {S3_URI_PATTERN} admits, got \
         {s3_uri:?}"
    );
    let arn = member(case, access, "s3AccessPointArn");
    assert!(
        arn_pattern.is_match(&arn),
        "case {case:?}: expected an s3AccessPointArn the modelled pattern \
         {S3_ACCESS_POINT_ARN_PATTERN} admits, got {arn:?}"
    );
    let (min, max) = S3_ACCESS_POINT_ARN_LENGTH;
    assert!(
        arn.len() >= min && arn.len() <= max,
        "case {case:?}: expected an s3AccessPointArn inside the modelled length {min}..{max}, \
         got {} characters in {arn:?}",
        arn.len()
    );

    // The URI addresses this store's own prefix, through the alias of the access point it
    // is fronted by: the bucket is that alias and the key is the account that owns the
    // objects followed by the store's own resource path.
    let address = s3_uri
        .strip_prefix("s3://")
        .unwrap_or_else(|| panic!("case {case:?}: expected an s3:// URI, got {s3_uri:?}"));
    let (bucket, key) = address
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected a bucket and a key in {s3_uri:?}"));
    let account_id = assert_s3_access_point_alias(case, bucket);
    assert_eq!(
        key,
        format!("{account_id}/sequenceStore/{id}/"),
        "case {case:?}: expected the store's own prefix as the s3Uri key, got {s3_uri:?}"
    );

    // The ARN names the access point the alias stands for: the alias is that access
    // point's name followed by the service-assigned string S3 appends and the suffix, and
    // the ARN carries that name under the region the call was signed for and the account
    // that owns the store.
    let stem = bucket
        .strip_suffix(ALIAS_SUFFIX)
        .unwrap_or_else(|| panic!("case {case:?}: expected an access point alias, got {bucket:?}"));
    let (name, _service_assigned) = stem.rsplit_once('-').unwrap_or_else(|| {
        panic!("case {case:?}: expected a service-assigned alias segment in {bucket:?}")
    });
    assert!(
        name.starts_with(&format!("{account_id}-")),
        "case {case:?}: expected the owning account id to lead the access point name, got \
         {name:?}"
    );
    assert_eq!(
        arn,
        format!("arn:aws:s3:{REGION}:{ACCOUNT}:accesspoint/{name}"),
        "case {case:?}: expected the ARN of the access point the alias {bucket:?} stands for, \
         got {arn:?}"
    );

    match access_log_location {
        Some(expected) => assert_eq!(
            access.get("accessLogLocation").and_then(Value::as_str),
            Some(expected),
            "case {case:?}: expected the configured accessLogLocation, got {access:?}"
        ),
        None => assert!(
            access.get("accessLogLocation").is_none(),
            "case {case:?}: expected no accessLogLocation for a store that configured none, \
             got {access:?}"
        ),
    }
}

/// Assert a response reports the propagated tag keys the create configured — those keys, in
/// one order and without repetition — and carries no such member when the create configured
/// none.
fn assert_propagated(case: &str, via: &str, row: &AccessCase, body: &Value) {
    let Some(keys) = &row.propagated else {
        assert_absent(case, &["propagatedSetLevelTags"], body);
        return;
    };
    assert_members(
        case,
        via,
        &json!({ "propagatedSetLevelTags": Value::Array(keys.iter().map(|key| json!(key)).collect()) }),
        body,
    );
}

/// `POST /sequencestore/{id}/upload` for a minimal unaligned upload: what a caller does
/// with the store it just created.
async fn initiate_upload(router: &MultiServiceRouter, case: &str, id: &str) -> (u16, Value) {
    create_upload(
        router,
        id,
        &json!({
            "name": format!("upload for {case}"),
            "subjectId": format!("subject for {case}"),
            "sampleId": format!("sample for {case}"),
            "sourceFileType": "FASTQ",
        }),
    )
    .await
}

/// A created sequence store reports its own status, S3 access metadata and propagated tag
/// keys, and reports exactly the same ones when read back.
#[tokio::test]
async fn a_created_store_reports_its_status_s3_access_and_propagated_tags() {
    let router = emulator();
    for row in access_cases() {
        let case = row.case;
        let (status, created) = create_store(&router, &request_for(&row)).await;
        let id = created_store_id(case, status, &created);

        assert_members(
            case,
            "CreateSequenceStore",
            &json!({ "status": SEQUENCE_STORE_STATUS }),
            &created,
        );
        let access = s3_access(case, "CreateSequenceStore", &created);
        assert_s3_access(case, &id, &access, row.access_log_location);
        assert_propagated(case, "CreateSequenceStore", &row, &created);

        // The same record, read back through the implemented reader: every member of
        // `s3Access` is the one the create reported, and the status has not moved.
        let (status, read) = get_store(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetSequenceStore, got {read:?}"
        );
        assert_members(
            case,
            "GetSequenceStore",
            &json!({ "status": SEQUENCE_STORE_STATUS, "s3Access": access }),
            &read,
        );
        assert_s3_access(
            case,
            &id,
            &s3_access(case, "GetSequenceStore", &read),
            row.access_log_location,
        );
        assert_propagated(case, "GetSequenceStore", &row, &read);
    }
}

/// A store is usable as soon as its create answers: it is never reported in a transient
/// status, and an upload can be initiated into it immediately — no poll loop in between.
#[tokio::test]
async fn a_created_store_is_usable_as_soon_as_the_create_answers() {
    let router = emulator();
    // The rule generalises over what the create carried: every store is ready when it
    // answers, whatever was configured on it.
    for row in access_cases() {
        let case = row.case;
        let (status, created) = create_store(&router, &request_for(&row)).await;
        let id = created_store_id(case, status, &created);
        assert_members(
            case,
            "CreateSequenceStore",
            &json!({ "status": SEQUENCE_STORE_STATUS }),
            &created,
        );

        let (status, body) = initiate_upload(&router, case, &id).await;
        let upload = created_upload_id(case, status, &body);
        assert!(
            !upload.is_empty(),
            "case {case:?}: expected an upload into the store the create just answered with"
        );

        // Two reads taken straight after, with no wait: the status is where the create
        // left it, so nothing is owed to the clock and no caller observes a move.
        for read in ["first read", "second read"] {
            let (status, body) = get_store(&router, &id).await;
            assert_eq!(
                status, 200,
                "case {case:?} ({read}): expected 200 from GetSequenceStore, got {body:?}"
            );
            assert_members(
                &format!("{case} ({read})"),
                "GetSequenceStore",
                &json!({ "status": SEQUENCE_STORE_STATUS }),
                &body,
            );
            assert_absent(case, &["statusMessage", "updateTime"], &body);
        }
    }
}

/// Each store is fronted by its own access point, assigned once: two stores report
/// different `s3Uri`s and different access point ARNs, and repeated reads of one store
/// report the values its create did.
#[tokio::test]
async fn each_store_reports_its_own_access_point_and_keeps_it() {
    let router = emulator();
    // Rows that differ only in what was configured, so what separates their access points
    // is the store, not the request.
    let rows = [
        ("the first store", json!({ "name": "access-point-one" })),
        ("the second store", json!({ "name": "access-point-two" })),
        (
            "a store configured with access logging",
            json!({
                "name": "access-point-three",
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/three/" },
            }),
        ),
    ];

    let mut seen: Vec<(String, String, String)> = Vec::new();
    for (case, body) in &rows {
        let (status, created) = create_store(&router, body).await;
        let id = created_store_id(case, status, &created);
        let access = s3_access(case, "CreateSequenceStore", &created);
        let s3_uri = member(case, &access, "s3Uri");
        let arn = member(case, &access, "s3AccessPointArn");

        // Reading does not re-derive the address: every read answers with the one the
        // create assigned.
        for read in ["first read", "second read"] {
            let (status, body) = get_store(&router, &id).await;
            assert_eq!(
                status, 200,
                "case {case:?} ({read}): expected 200 from GetSequenceStore, got {body:?}"
            );
            assert_eq!(
                body.get("s3Access"),
                Some(&access),
                "case {case:?} ({read}): expected the s3Access the create assigned, got {body:?}"
            );
        }
        seen.push((id, s3_uri, arn));
    }

    for (left, right) in [(0usize, 1usize), (0, 2), (1, 2)] {
        assert_ne!(
            seen[left].1, seen[right].1,
            "expected a different s3Uri per store, got {} for {} and {}",
            seen[left].1, seen[left].0, seen[right].0
        );
        assert_ne!(
            seen[left].2, seen[right].2,
            "expected a different access point ARN per store, got {} for {} and {}",
            seen[left].2, seen[left].0, seen[right].0
        );
    }
}
