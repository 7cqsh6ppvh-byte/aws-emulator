// SPDX-License-Identifier: CC0-1.0

//! The MEDIA TYPE the object a flow run transfers is stored with, read back out of the object
//! store over the wire.
//!
//! The rule under test: a run UPLOADS the file it assembled, and that upload names the generic
//! binary media type `application/octet-stream` whatever `fileType` the destination's output
//! format config declares — the record format is carried by the flow's own configuration, not
//! by the stored object's media type. Because the write NAMES a type, a later read of that
//! object reports it rather than the object store's own default for a write that named none
//! (`binary/octet-stream`, which is what the SOURCE object each row puts reports, and the
//! contrast every row reads).
//!
//! The rows differ along what the rule generalises over: the `fileType` the destination
//! declares (none at all, and each of the three the two file-type enumerations name), whether
//! the destination writes under a prefix, and how many records the run moves — none of which
//! moves the media type.
//!
//! Both services are mounted on the ONE shared engine the router mounts them on, so what the
//! run wrote is what the object store then serves: the AppFlow calls go in as the `restJson1`
//! requests a client sends, the reads as the path-style Amazon S3 requests a client sends.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use crate::flow_lifecycle::{
    appflow_bucket_policy, appflow_with_engine, call, map_task, on_demand_trigger, settled_runs,
    EVERY_RUN_ACTION, FIXTURE_ACCESS_KEY_ID, REGION,
};

/// The media type the upload a run performs names.
const TRANSFERRED_MEDIA_TYPE: &str = "application/octet-stream";

/// The media type the object store itself records for a write that names none — the contrast
/// each row reads off the source object it put with no `Content-Type` of its own.
const STORE_DEFAULT_MEDIA_TYPE: &str = "binary/octet-stream";

/// What one Amazon S3 request answered.
struct S3Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl S3Answer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// AppFlow and Amazon S3 on ONE engine.
fn appflow_and_object_store() -> MultiServiceRouter {
    let (mut router, engine) = appflow_with_engine();
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// One request addressed to the object store, path-style.
async fn s3_request(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &[u8],
) -> S3Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://s3.{REGION}.amazonaws.com{path}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={FIXTURE_ACCESS_KEY_ID}/20260101/{REGION}/s3/\
                 aws4_request, SignedHeaders=host, Signature=unverified"
            ),
        )
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("the request builds");
    let (parts, body) = router.dispatch(request).await.into_parts();
    S3Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// `PUT /<bucket>` and the policy AppFlow asks a caller to place on the bucket.
async fn stand_up_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = s3_request(router, "PUT", &format!("/{bucket}"), b"").await;
    assert_eq!(
        created.status,
        200,
        "expected CreateBucket of {bucket} to succeed, got {} {:?}",
        created.status,
        created.text()
    );
    let policy = appflow_bucket_policy(bucket, &EVERY_RUN_ACTION).to_string();
    let placed = s3_request(
        router,
        "PUT",
        &format!("/{bucket}?policy"),
        policy.as_bytes(),
    )
    .await;
    assert_eq!(
        placed.status,
        204,
        "expected PutBucketPolicy on {bucket} to succeed, got {} {:?}",
        placed.status,
        placed.text()
    );
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The `fileType` the destination's output format config declares, or `None` for a
    /// destination declaring none.
    file_type: Option<&'static str>,
    /// The `bucketPrefix` the destination writes under, or `None` for the top of the bucket.
    bucket_prefix: Option<&'static str>,
    /// The bytes the source location holds.
    source: &'static str,
}

/// The rows. The file types are the ones the two enumerations name
/// (`smithy_query(query="shape", shape="FileType,S3InputFileType")`), including the one no
/// recorded run of this fixture family declared.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a destination declaring no file type, at the top of the bucket",
            file_type: None,
            bucket_prefix: None,
            source: r#"[{"id":"1"}]"#,
        },
        Row {
            case: "a JSON destination under a prefix",
            file_type: Some("JSON"),
            bucket_prefix: Some("output"),
            source: r#"[{"id":"1"},{"id":"2"}]"#,
        },
        Row {
            case: "a CSV destination under a nested prefix",
            file_type: Some("CSV"),
            bucket_prefix: Some("archive/raw"),
            source: r#"[{"id":"1"},{"id":"2"},{"id":"3"}]"#,
        },
        Row {
            case: "a PARQUET destination under a prefix",
            file_type: Some("PARQUET"),
            bucket_prefix: Some("output"),
            source: r#"[{"id":"1"}]"#,
        },
    ]
}

/// The destination the row configures.
fn destination(bucket: &str, bucket_prefix: Option<&str>, file_type: Option<&str>) -> Value {
    let mut properties = json!({ "bucketName": bucket });
    if let Some(prefix) = bucket_prefix {
        properties["bucketPrefix"] = json!(prefix);
    }
    if let Some(file_type) = file_type {
        properties["s3OutputFormatConfig"] = json!({ "fileType": file_type });
    }
    json!({
        "connectorType": "S3",
        "destinationConnectorProperties": { "S3": properties }
    })
}

#[tokio::test]
async fn a_transferred_object_is_stored_with_the_media_type_the_upload_names() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = appflow_and_object_store();
        let source_bucket = "media-type-source";
        let destination_bucket = "media-type-destination";
        stand_up_bucket(&router, source_bucket).await;
        stand_up_bucket(&router, destination_bucket).await;

        let source_key = "inbound/orders.json";
        let written = s3_request(
            &router,
            "PUT",
            &format!("/{source_bucket}/{source_key}"),
            row.source.as_bytes(),
        )
        .await;
        assert_eq!(
            written.status,
            200,
            "case {case:?}: expected the source object to be stored, got {} {:?}",
            written.status,
            written.text()
        );

        let flow_name = format!("media-type-flow-{index}");
        let created = call(
            &router,
            "/create-flow",
            &json!({
                "flowName": flow_name,
                "triggerConfig": on_demand_trigger(),
                "sourceFlowConfig": {
                    "connectorType": "S3",
                    "sourceConnectorProperties": {
                        "S3": { "bucketName": source_bucket, "bucketPrefix": "inbound" }
                    }
                },
                "destinationFlowConfigList": [destination(
                    destination_bucket, row.bucket_prefix, row.file_type)],
                "tasks": [map_task("id", "id")],
            }),
        )
        .await;
        assert!(
            created.is_ok(),
            "case {case:?}: expected CreateFlow to succeed, got {} {:?}",
            created.status,
            created.body
        );
        let started = call(&router, "/start-flow", &json!({ "flowName": flow_name })).await;
        assert!(
            started.is_ok(),
            "case {case:?}: expected StartFlow to succeed, got {} {:?}",
            started.status,
            started.body
        );
        let execution_id = started.string("executionId").to_string();
        let runs = settled_runs(&router, &flow_name).await;
        assert_eq!(
            runs.first()
                .and_then(|run| run.get("executionStatus"))
                .and_then(Value::as_str),
            Some("Successful"),
            "case {case:?}: expected the run to succeed, got {runs:?}"
        );

        // The key the run wrote under: the configured prefix, the flow name, the run's id.
        let key = match row.bucket_prefix {
            Some(prefix) => format!(
                "{}/{flow_name}/{execution_id}",
                prefix.trim_end_matches('/')
            ),
            None => format!("{flow_name}/{execution_id}"),
        };

        // The read of the transferred object reports the media type the UPLOAD named.
        let read = s3_request(
            &router,
            "GET",
            &format!("/{destination_bucket}/{key}"),
            b"",
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: expected GetObject of {key} to be served, got {} {:?}",
            read.status,
            read.text()
        );
        assert!(
            !read.body.is_empty(),
            "case {case:?}: expected the transferred object to carry the records it moved, got \
             an empty object"
        );
        assert_eq!(
            read.header("content-type").as_deref(),
            Some(TRANSFERRED_MEDIA_TYPE),
            "case {case:?}: expected the read of {key} to report {TRANSFERRED_MEDIA_TYPE}, got \
             {:?}",
            read.header("content-type")
        );

        // A HEAD of the same object reports the same type: it is stored ON the object rather
        // than decided per read.
        let headed = s3_request(
            &router,
            "HEAD",
            &format!("/{destination_bucket}/{key}"),
            b"",
        )
        .await;
        assert_eq!(
            (headed.status, headed.header("content-type")),
            (200, Some(TRANSFERRED_MEDIA_TYPE.to_string())),
            "case {case:?}: expected HeadObject of {key} to report \
             {TRANSFERRED_MEDIA_TYPE}, got {} {:?}",
            headed.status,
            headed.header("content-type")
        );

        // The CONTRAST, in the same store: the source object was put with no `Content-Type` of
        // its own, so it reports the object store's own default. The transferred object's type
        // is therefore the write's choice and not a default every object carries.
        let source_read = s3_request(
            &router,
            "GET",
            &format!("/{source_bucket}/{source_key}"),
            b"",
        )
        .await;
        assert_eq!(
            (source_read.status, source_read.header("content-type")),
            (200, Some(STORE_DEFAULT_MEDIA_TYPE.to_string())),
            "case {case:?}: expected the source object put with no type to report \
             {STORE_DEFAULT_MEDIA_TYPE}, got {} {:?}",
            source_read.status,
            source_read.header("content-type")
        );
    }
}
