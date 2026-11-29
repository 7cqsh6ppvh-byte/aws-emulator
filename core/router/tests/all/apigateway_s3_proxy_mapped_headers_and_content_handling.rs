// SPDX-License-Identifier: CC0-1.0

//! The three things an Amazon S3 "proxy" method — a REST API method whose integration is of
//! type `AWS` with an `s3` `uri` and a `credentials` role — states about the payloads and the
//! headers it carries, and the refusal it answers a call its role may not make with.
//!
//! RULE 1 (mapped response headers): a 200 integration response's `responseParameters` project
//! a value onto each header the METHOD response declares — `method.response.header.{name}` from
//! `integration.response.header.{name}`, from a static value in single quotes, or from the
//! answer itself — so the headers the backend ANSWERED are the ones the method response can
//! carry (`PutIntegrationResponse$responseParameters`,
//! `PutMethodResponse$responseParameters`). For an object read those headers are the object's
//! own metadata, each under the name Amazon S3's REST API binds that answer's member to
//! (`smithy_query(query="operation",operation="GetObject")`: `ETag`, `Last-Modified`,
//! `Content-Length`, `Content-Type`), so two requests to one method differing only in the key
//! they name are answered with the metadata of the object each of them read. A mapping the
//! method response does not declare, and one whose source the answer carries nothing for, send
//! no header at all.
//!
//! RULE 2 (the integration request's form): `Integration$contentHandling`
//! (`CONVERT_TO_BINARY | CONVERT_TO_TEXT`) decides the FORM the payload reaches the backend in —
//! "converts a request payload from a base64-encoded string to the corresponding binary blob",
//! and the other way round — over the form the method request's own media type is in against
//! the api's `binaryMediaTypes`. So a write through such a method stores the CONVERTED bytes,
//! byte for byte, and a payload that cannot be converted is an integration this plane cannot
//! perform (`500`) that writes nothing.
//!
//! RULE 3 (the method response's form): `IntegrationResponse$contentHandling` decides the same
//! two forms on the way back, and a response TEMPLATE renders TEXT — so an answer in the binary
//! form reaches `$input.body` as the base64 text that stands for those bytes, which is how a
//! template carries an object's bytes in a JSON document, while a sibling method that renders no
//! template serves the object's bytes themselves.
//!
//! RULE 4 (the refusal): a call the integration role's own policies do not allow is refused the
//! way Amazon S3 refuses an unauthorized call — `AccessDenied`, whose sentence names the SESSION
//! of that role the call would have been made as, the action it asked for and the resource it
//! addressed — and nothing is written for it.
//!
//! Only a cross-service suite can pin these: the object and its metadata are Amazon S3's, the
//! role and its grant are IAM's, and the api, the stage, the mappings and the conversions are
//! API Gateway's. The harness is the sibling suite's, which owns the rest of this integration
//! type's rule ([`super::apigateway_s3_service_integration`]), so the suites cannot drift on how
//! a stage, a role or an object is made.

use aws_smithy_types::base64;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_s3_service_integration::{
    apigw_ok, emulator, invoke, member, policy, resource, role, s3, APIGATEWAY_TRUST, REGION,
    STAGE,
};

/// The media types each api below declares BINARY, which is what says the form a payload under
/// one of them is already in (`RestApi$binaryMediaTypes`).
const BINARY_MEDIA_TYPES: [&str; 2] = ["application/octet-stream", "image/png"];

/// A text media type those apis declare nothing about, so a payload under it is text.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The media type a JSON document travels under.
const JSON_MEDIA_TYPE: &str = "application/json";

/// The name of the SESSION API Gateway opens when it assumes an integration's `credentials`
/// role, which is the identity a call made under that role acts as.
const INTEGRATION_SESSION_NAME: &str = "BackplaneAssumeRoleSession";

/// The sentence API Gateway answers a call it could not perform the integration of.
const INTERNAL_SERVER_ERROR: &str = "Internal server error";

/// Bytes that are not text at all: the first bytes of a PNG, plus two that are no UTF-8
/// sequence.
fn not_text() -> Vec<u8> {
    vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00, 0xfe]
}

/// A payload of `bytes` bytes that are not text either, long enough that a conversion of it is
/// seen at a length rather than at one group of the base64 alphabet.
fn long_payload(bytes: usize) -> Vec<u8> {
    (0..bytes).map(|index| u8::try_from(index % 256).unwrap_or(0)).collect()
}

/// One bucket, created through Amazon S3's own API.
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = s3(router, "PUT", &format!("/{bucket}"), &[], Bytes::new()).await;
    assert_eq!(
        created.status,
        200,
        "setup: CreateBucket({bucket}) must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
}

/// One object, written through Amazon S3's own API — so what a stage serves for it is what that
/// service holds.
async fn put_object(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    media_type: &str,
    bytes: &[u8],
) {
    let written = s3(
        router,
        "PUT",
        &format!("/{bucket}/{key}"),
        &[("content-type", media_type)],
        Bytes::from(bytes.to_vec()),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "setup: PutObject({bucket}/{key}) must succeed, got {} with {:?}",
        written.status,
        written.text()
    );
}

/// One REST API declaring [`BINARY_MEDIA_TYPES`], answering its id and its root resource.
async fn create_api(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let body = apigw_ok(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name, "binaryMediaTypes": BINARY_MEDIA_TYPES })),
        201,
    )
    .await;
    (
        member("CreateRestApi", &body, "id"),
        member("CreateRestApi", &body, "rootResourceId"),
    )
}

/// One method of `resource_id` whose integration is `integration`, with one method response and
/// one integration response per entry of `responses`.
async fn method(
    router: &MultiServiceRouter,
    api: &str,
    resource_id: &str,
    verb: &str,
    integration: Value,
    responses: &[(&str, Value, Value)],
) {
    let case = format!("{verb} {resource_id}");
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}"),
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}/integration"),
        Some(integration),
        201,
    )
    .await;
    for (status, method_response, integration_response) in responses {
        apigw_ok(
            router,
            &case,
            "PUT",
            &format!("/restapis/{api}/resources/{resource_id}/methods/{verb}/responses/{status}"),
            Some(method_response.clone()),
            201,
        )
        .await;
        apigw_ok(
            router,
            &case,
            "PUT",
            &format!(
                "/restapis/{api}/resources/{resource_id}/methods/{verb}/integration/responses/{status}"
            ),
            Some(integration_response.clone()),
            201,
        )
        .await;
    }
}

/// The deployment every row is invoked through.
async fn deploy(router: &MultiServiceRouter, api: &str) {
    apigw_ok(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
}

/// The `uri` of an Amazon S3 object integration whose key is the placeholder the method's own
/// path parameter is mapped onto.
fn object_uri(bucket: &str) -> String {
    format!("arn:aws:apigateway:{REGION}:s3:path/{bucket}/{{object}}")
}

/// The `requestParameters` that map the method request's `key` path parameter onto that
/// placeholder.
fn mapped_key() -> Value {
    json!({ "integration.request.path.object": "method.request.path.key" })
}

/// The SESSION of the role `role_arn` a call made under it acts as.
fn session_of(role_arn: &str) -> String {
    let account = role_arn.split(':').nth(4).unwrap_or_default();
    let name = role_arn.split('/').next_back().unwrap_or_default();
    format!("arn:aws:sts::{account}:assumed-role/{name}/{INTEGRATION_SESSION_NAME}")
}

/// The static value one mapping below projects, which is a `responseParameters` source of its
/// own ("a static value enclosed within a pair of single quotes").
const STATIC_SHELF: &str = "aisle-4";

#[tokio::test]
async fn a_200_integration_response_maps_the_object_headers_onto_the_method_response() {
    const BUCKET: &str = "proxy-mapped-headers";
    let router = emulator();
    create_bucket(&router, BUCKET).await;

    // Two objects the rows read through ONE method: the mapped values are each request's own,
    // so they differ with the object rather than being fixed to the method.
    let objects: [(&str, &str, Vec<u8>); 3] = [
        ("notes/hello.txt", TEXT_MEDIA_TYPE, b"hello".to_vec()),
        ("images/pixel.png", "image/png", not_text()),
        ("notes/empty.txt", TEXT_MEDIA_TYPE, Vec::new()),
    ];
    for (key, media_type, bytes) in &objects {
        put_object(&router, BUCKET, key, media_type, bytes).await;
    }

    let reader = role(
        &router,
        "proxy-mapped-header-reader",
        APIGATEWAY_TRUST,
        &policy(r#""s3:GetObject""#, &format!("arn:aws:s3:::{BUCKET}/*")),
    )
    .await;
    let (api, root) = create_api(&router, "s3-proxy-mapped-headers").await;
    let under = resource(&router, &api, &root, "headers").await;
    let keyed = resource(&router, &api, &under, "{key+}").await;
    // The method response DECLARES the headers it may carry, and the integration response maps
    // each one: from the backend's own header, from a static value, from a backend header the
    // answer carries none of, and one the method response declares nothing about.
    let declared = json!({
        "method.response.header.ETag": true,
        "method.response.header.Last-Modified": true,
        "method.response.header.Content-Length": true,
        "method.response.header.X-Shelf": true,
        "method.response.header.X-Absent": true,
    });
    let mapped = json!({
        "method.response.header.ETag": "integration.response.header.ETag",
        "method.response.header.Last-Modified": "integration.response.header.Last-Modified",
        "method.response.header.Content-Length": "integration.response.header.Content-Length",
        "method.response.header.X-Shelf": format!("'{STATIC_SHELF}'"),
        "method.response.header.X-Absent": "integration.response.header.X-Nothing",
        "method.response.header.X-Undeclared": "integration.response.header.ETag",
    });
    for verb in ["GET", "HEAD"] {
        method(
            &router,
            &api,
            &keyed,
            verb,
            json!({
                "type": "AWS",
                "httpMethod": verb,
                "uri": object_uri(BUCKET),
                "credentials": reader,
                "requestParameters": mapped_key(),
            }),
            &[(
                "200",
                json!({ "responseParameters": declared }),
                json!({ "statusCode": "200", "responseParameters": mapped }),
            )],
        )
        .await;
    }
    deploy(&router, &api).await;

    for (key, media_type, bytes) in &objects {
        // What Amazon S3 itself reports for the object, which is what the mapping has to carry.
        let head = s3(&router, "HEAD", &format!("/{BUCKET}/{key}"), &[], Bytes::new()).await;
        assert_eq!(
            head.status, 200,
            "setup: HeadObject({key}) must succeed, got {} with {:?}",
            head.status,
            head.text()
        );
        let etag = head.header("etag");
        let modified = head.header("last-modified");
        assert!(
            etag.is_some() && modified.is_some(),
            "setup: Amazon S3 must report an ETag and a Last-Modified for {key:?}, got {:?} and \
             {modified:?}",
            etag
        );
        for verb in ["GET", "HEAD"] {
            let case = format!("{verb} {key}");
            let answered = invoke(
                &router,
                &api,
                verb,
                &format!("/headers/{key}"),
                &[],
                Bytes::new(),
            )
            .await;
            assert_eq!(
                answered.status,
                200,
                "case {case:?}: expected HTTP 200, got {} with {:?}",
                answered.status,
                answered.text()
            );
            let rows: &[(&str, Option<String>)] = &[
                ("etag", etag.clone()),
                ("last-modified", modified.clone()),
                ("x-shelf", Some(STATIC_SHELF.to_string())),
                // The source this mapping names is a header the answer carries nothing under,
                // so no header is sent for it.
                ("x-absent", None),
                // Mapped by the integration response and NOT declared by the method response,
                // which sends nothing either.
                ("x-undeclared", None),
            ];
            for (header, expected) in rows {
                let actual = answered.header(header);
                assert_eq!(
                    actual, *expected,
                    "case {case:?}: expected {header} {expected:?}, got {actual:?}"
                );
            }
            // The media type is the one the object is stored under, which the answer declared.
            assert_eq!(
                answered.header("content-type").as_deref(),
                Some(*media_type),
                "case {case:?}: expected the stored media type, got {:?}",
                answered.header("content-type")
            );
        }
        // A read carries the object's length, which is also the length of the body it serves.
        let read = invoke(
            &router,
            &api,
            "GET",
            &format!("/headers/{key}"),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(
            read.header("content-length"),
            Some(bytes.len().to_string()),
            "case {key:?}: expected the object's own length, got {:?}",
            read.header("content-length")
        );
        assert_eq!(
            read.body.as_ref(),
            bytes.as_slice(),
            "case {key:?}: expected the stored bytes, got {:?}",
            read.text()
        );
    }

    // The mapped values are each object's own: no two objects are answered the same ETag.
    let first = invoke(
        &router,
        &api,
        "GET",
        &format!("/headers/{}", objects[0].0),
        &[],
        Bytes::new(),
    )
    .await;
    let second = invoke(
        &router,
        &api,
        "GET",
        &format!("/headers/{}", objects[1].0),
        &[],
        Bytes::new(),
    )
    .await;
    assert_ne!(
        first.header("etag"),
        second.header("etag"),
        "two objects must be answered their own ETags, got {:?} twice",
        first.header("etag")
    );
}

#[tokio::test]
async fn content_handling_decides_the_bytes_a_write_through_the_proxy_stores() {
    const BUCKET: &str = "proxy-written-bytes";
    let router = emulator();
    create_bucket(&router, BUCKET).await;

    let writer = role(
        &router,
        "proxy-content-handling-writer",
        APIGATEWAY_TRUST,
        &policy(
            r#""s3:PutObject","s3:GetObject""#,
            &format!("arn:aws:s3:::{BUCKET}/*"),
        ),
    )
    .await;
    let (api, root) = create_api(&router, "s3-proxy-content-handling").await;
    // One route per conversion the integration may state; a row then varies the media type the
    // CLIENT declares and the payload it sends.
    for (route, stated) in [
        ("tobinary", Some("CONVERT_TO_BINARY")),
        ("totext", Some("CONVERT_TO_TEXT")),
        ("asis", None),
    ] {
        let under = resource(&router, &api, &root, route).await;
        let keyed = resource(&router, &api, &under, "{key+}").await;
        let mut integration = json!({
            "type": "AWS",
            "httpMethod": "PUT",
            "uri": object_uri(BUCKET),
            "credentials": writer,
            "requestParameters": mapped_key(),
        });
        if let Some(stated) = stated {
            integration["contentHandling"] = json!(stated);
        }
        method(
            &router,
            &api,
            &keyed,
            "PUT",
            integration,
            &[("200", json!({}), json!({ "statusCode": "200" }))],
        )
        .await;
    }
    deploy(&router, &api).await;

    let short = not_text();
    let long = long_payload(300);
    /// (case, the route, the media type the client declares, the payload it sends, the bytes
    /// Amazon S3 has to hold)
    type Row = (String, &'static str, &'static str, Vec<u8>, Vec<u8>);
    let rows: Vec<Row> = vec![
        (
            "CONVERT_TO_BINARY decodes a base64 text body".to_string(),
            "tobinary",
            TEXT_MEDIA_TYPE,
            base64::encode(short.as_slice()).into_bytes(),
            short.clone(),
        ),
        (
            "CONVERT_TO_BINARY decodes a longer base64 body whole".to_string(),
            "tobinary",
            TEXT_MEDIA_TYPE,
            base64::encode(long.as_slice()).into_bytes(),
            long.clone(),
        ),
        (
            "CONVERT_TO_BINARY decodes a base64 body sent as JSON text".to_string(),
            "tobinary",
            JSON_MEDIA_TYPE,
            base64::encode(short.as_slice()).into_bytes(),
            short.clone(),
        ),
        (
            "CONVERT_TO_BINARY over a payload the api declares binary passes it through"
                .to_string(),
            "tobinary",
            BINARY_MEDIA_TYPES[0],
            short.clone(),
            short.clone(),
        ),
        (
            "CONVERT_TO_TEXT encodes a payload the api declares binary".to_string(),
            "totext",
            BINARY_MEDIA_TYPES[0],
            short.clone(),
            base64::encode(short.as_slice()).into_bytes(),
        ),
        (
            "CONVERT_TO_TEXT over a text payload passes it through".to_string(),
            "totext",
            TEXT_MEDIA_TYPE,
            b"plain words".to_vec(),
            b"plain words".to_vec(),
        ),
        (
            "nothing stated: the text body is stored as it was sent".to_string(),
            "asis",
            TEXT_MEDIA_TYPE,
            base64::encode(short.as_slice()).into_bytes(),
            base64::encode(short.as_slice()).into_bytes(),
        ),
        (
            "nothing stated: a binary body is stored as it was sent".to_string(),
            "asis",
            BINARY_MEDIA_TYPES[0],
            short.clone(),
            short.clone(),
        ),
        (
            "CONVERT_TO_BINARY over an empty body stores nothing".to_string(),
            "tobinary",
            TEXT_MEDIA_TYPE,
            Vec::new(),
            Vec::new(),
        ),
    ];

    for (index, (case, route, media_type, sent, stored)) in rows.iter().enumerate() {
        let key = format!("written/{route}-{index}.bin");
        let answered = invoke(
            &router,
            &api,
            "PUT",
            &format!("/{route}/{key}"),
            &[("content-type", *media_type)],
            Bytes::from(sent.clone()),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answered.status,
            answered.text()
        );
        // ROUND TRIP: what the write stored is read back through Amazon S3's own API.
        let read = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[], Bytes::new()).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the object the write stored must be readable, got {} with {:?}",
            read.status,
            read.text()
        );
        assert_eq!(
            read.body.as_ref(),
            stored.as_slice(),
            "case {case:?}: expected the {} stored bytes, got {} bytes {:?}",
            stored.len(),
            read.body.len(),
            read.text()
        );
        assert_eq!(
            read.header("content-length"),
            Some(stored.len().to_string()),
            "case {case:?}: expected a length of {}, got {:?}",
            stored.len(),
            read.header("content-length")
        );
    }

    // Text the integration carries as bytes and that is not base64 at all: the integration
    // cannot be performed over it, so the call is answered the configuration error it is and
    // NOTHING is stored under the key it addressed.
    for (case, sent) in [
        ("a character outside the alphabet", "AAEC*AA="),
        ("a length that is not a multiple of four", "AAECA"),
        ("padding with nothing before it", "=="),
        ("prose", "not base64 at all"),
    ] {
        let key = format!("written/unconvertible-{}.bin", sent.len());
        let answered = invoke(
            &router,
            &api,
            "PUT",
            &format!("/tobinary/{key}"),
            &[("content-type", TEXT_MEDIA_TYPE)],
            Bytes::from(sent.as_bytes().to_vec()),
        )
        .await;
        assert_eq!(
            answered.status,
            500,
            "case {case:?}: expected HTTP 500 for {sent:?}, got {} with {:?}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.json(),
            json!({ "message": INTERNAL_SERVER_ERROR }),
            "case {case:?}: expected the api's own integration-failure response, got {:?}",
            answered.text()
        );
        let read = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[], Bytes::new()).await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused conversion must store nothing, got {} with {:?}",
            read.status,
            read.text()
        );
    }
}

#[tokio::test]
async fn an_objects_bytes_reach_a_response_template_as_base64_and_a_binary_read_as_bytes() {
    const BUCKET: &str = "proxy-read-forms";
    let router = emulator();
    create_bucket(&router, BUCKET).await;

    let binary = not_text();
    let long = long_payload(300);
    let encoded_text = base64::encode(b"hello".as_slice());
    for (key, media_type, bytes) in [
        ("images/pixel.png", "image/png", binary.clone()),
        ("images/long.bin", BINARY_MEDIA_TYPES[0], long.clone()),
        ("notes/hello.txt", TEXT_MEDIA_TYPE, b"hello".to_vec()),
        (
            "notes/encoded.txt",
            TEXT_MEDIA_TYPE,
            encoded_text.clone().into_bytes(),
        ),
    ] {
        put_object(&router, BUCKET, key, media_type, &bytes).await;
    }

    let reader = role(
        &router,
        "proxy-read-form-reader",
        APIGATEWAY_TRUST,
        &policy(r#""s3:GetObject""#, &format!("arn:aws:s3:::{BUCKET}/*")),
    )
    .await;
    let (api, root) = create_api(&router, "s3-proxy-read-forms").await;
    // One route per (what the integration response states, the template it renders): the JSON
    // route carries the object into a single-member document, the binary routes serve its
    // bytes, and the last route renders the payload a template read STRAIGHT back, so what the
    // stated conversion is applied to is that rendering rather than what the template read.
    for (route, stated, template) in [
        (
            "json",
            Some("CONVERT_TO_TEXT"),
            Some("{\"image\": \"$input.body\"}"),
        ),
        ("raw", Some("CONVERT_TO_BINARY"), None),
        ("rawpass", None, None),
        ("bytesfromtemplate", Some("CONVERT_TO_BINARY"), Some("$input.body")),
    ] {
        let under = resource(&router, &api, &root, route).await;
        let keyed = resource(&router, &api, &under, "{key+}").await;
        let mut response = json!({ "statusCode": "200" });
        if let Some(stated) = stated {
            response["contentHandling"] = json!(stated);
        }
        if let Some(template) = template {
            response["responseTemplates"] = json!({ JSON_MEDIA_TYPE: template });
        }
        method(
            &router,
            &api,
            &keyed,
            "GET",
            json!({
                "type": "AWS",
                "httpMethod": "GET",
                "uri": object_uri(BUCKET),
                "credentials": reader,
                "requestParameters": mapped_key(),
            }),
            &[("200", json!({}), response)],
        )
        .await;
    }
    deploy(&router, &api).await;

    /// (case, the route, the key, what the client accepts, the bytes it has to read)
    type Row = (&'static str, &'static str, &'static str, Option<&'static str>, Vec<u8>);
    let rows: Vec<Row> = vec![
        (
            "a binary object reaches the JSON template as the base64 of its bytes",
            "json",
            "images/pixel.png",
            Some(JSON_MEDIA_TYPE),
            format!("{{\"image\": \"{}\"}}", base64::encode(binary.as_slice())).into_bytes(),
        ),
        (
            "the same, at a length past one base64 group",
            "json",
            "images/long.bin",
            Some(JSON_MEDIA_TYPE),
            format!("{{\"image\": \"{}\"}}", base64::encode(long.as_slice())).into_bytes(),
        ),
        (
            "a TEXT object reaches the same template as the text it is",
            "json",
            "notes/hello.txt",
            Some(JSON_MEDIA_TYPE),
            b"{\"image\": \"hello\"}".to_vec(),
        ),
        (
            "the binary route serves a binary object's own bytes",
            "raw",
            "images/pixel.png",
            Some(BINARY_MEDIA_TYPES[0]),
            binary.clone(),
        ),
        (
            "CONVERT_TO_BINARY decodes an object stored as base64 text",
            "raw",
            "notes/encoded.txt",
            Some(BINARY_MEDIA_TYPES[0]),
            b"hello".to_vec(),
        ),
        (
            "nothing stated, with an Accept the api declares binary: the bytes are served",
            "rawpass",
            "images/pixel.png",
            Some(BINARY_MEDIA_TYPES[0]),
            binary.clone(),
        ),
        (
            "nothing stated and nothing accepted: a binary object travels as it is",
            "rawpass",
            "images/pixel.png",
            None,
            binary.clone(),
        ),
        (
            "nothing stated, with an Accept the api declares nothing about: base64 text",
            "rawpass",
            "images/pixel.png",
            Some(TEXT_MEDIA_TYPE),
            base64::encode(binary.as_slice()).into_bytes(),
        ),
        (
            "CONVERT_TO_BINARY over a TEMPLATED body decodes the text the template rendered, \
             which for a binary object is the base64 the template read",
            "bytesfromtemplate",
            "images/pixel.png",
            Some(JSON_MEDIA_TYPE),
            binary.clone(),
        ),
        (
            "the same over an object stored as base64 text, which the template reads as it is",
            "bytesfromtemplate",
            "notes/encoded.txt",
            Some(JSON_MEDIA_TYPE),
            b"hello".to_vec(),
        ),
    ];

    for (case, route, key, accept, served) in &rows {
        let headers: Vec<(&str, &str)> = accept
            .map(|accept| vec![("accept", accept)])
            .unwrap_or_default();
        let answered = invoke(
            &router,
            &api,
            "GET",
            &format!("/{route}/{key}"),
            &headers,
            Bytes::new(),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.body.as_ref(),
            served.as_slice(),
            "case {case:?}: expected {} bytes {:?}, got {} bytes {:?}",
            served.len(),
            String::from_utf8_lossy(served),
            answered.body.len(),
            answered.text()
        );
    }

    // The templated route answers a JSON document, which is the media type the mapping gives it
    // rather than the one the object is stored under.
    let templated = invoke(
        &router,
        &api,
        "GET",
        "/json/images/pixel.png",
        &[("accept", JSON_MEDIA_TYPE)],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        templated.header("content-type").as_deref(),
        Some(JSON_MEDIA_TYPE),
        "the rendered document must be served as JSON, got {:?}",
        templated.header("content-type")
    );
    assert_eq!(
        templated.json()["image"].as_str().unwrap_or_default(),
        base64::encode(binary.as_slice()),
        "the document's one member must carry the object's bytes, got {:?}",
        templated.text()
    );
}

#[tokio::test]
async fn a_call_outside_the_integration_roles_grant_is_refused_naming_the_session_and_the_key() {
    const BUCKET: &str = "proxy-scoped-grant";
    const GRANTED_PREFIX: &str = "notes";
    let router = emulator();
    create_bucket(&router, BUCKET).await;
    put_object(
        &router,
        BUCKET,
        "notes/readable.txt",
        TEXT_MEDIA_TYPE,
        b"within the grant",
    )
    .await;

    // The role may act on ONE key prefix of the bucket and on nothing else.
    let scoped = role(
        &router,
        "proxy-scoped-role",
        APIGATEWAY_TRUST,
        &policy(
            r#""s3:PutObject","s3:GetObject""#,
            &format!("arn:aws:s3:::{BUCKET}/{GRANTED_PREFIX}/*"),
        ),
    )
    .await;
    let (api, root) = create_api(&router, "s3-proxy-scoped-grant").await;
    for verb in ["GET", "PUT"] {
        let under = resource(&router, &api, &root, &verb.to_ascii_lowercase()).await;
        let keyed = resource(&router, &api, &under, "{key+}").await;
        method(
            &router,
            &api,
            &keyed,
            verb,
            json!({
                "type": "AWS",
                "httpMethod": verb,
                "uri": object_uri(BUCKET),
                "credentials": scoped,
                "requestParameters": mapped_key(),
            }),
            &[
                ("200", json!({}), json!({ "statusCode": "200" })),
                // The refusal class maps onto the status API Gateway surfaces a 4xx backend
                // answer as, which is what carries the service's own document to the caller.
                (
                    "500",
                    json!({}),
                    json!({ "statusCode": "500", "selectionPattern": r"4\d{2}" }),
                ),
            ],
        )
        .await;
    }
    deploy(&router, &api).await;

    let session = session_of(&scoped);
    // (case, the verb, the key the request addresses, the action it asks for)
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a write outside the granted prefix",
            "PUT",
            "outside/refused.txt",
            "s3:PutObject",
        ),
        (
            "a read outside the granted prefix",
            "GET",
            "outside/refused.txt",
            "s3:GetObject",
        ),
        (
            "a write under another prefix of the same bucket",
            "PUT",
            "archive/2026/refused.txt",
            "s3:PutObject",
        ),
        (
            "a read of a key one segment above the granted prefix",
            "GET",
            "readable.txt",
            "s3:GetObject",
        ),
    ];

    for (case, verb, key, action) in rows {
        let answered = invoke(
            &router,
            &api,
            verb,
            &format!("/{}/{key}", verb.to_ascii_lowercase()),
            &[("content-type", TEXT_MEDIA_TYPE)],
            Bytes::from_static(b"refused"),
        )
        .await;
        assert_eq!(
            answered.status,
            500,
            "case {case:?}: expected the status the refusal maps onto, got {} with {:?}",
            answered.status,
            answered.text()
        );
        let expected = format!(
            "User: {session} is not authorized to perform: {action} on resource: \
             \"arn:aws:s3:::{BUCKET}/{key}\" because no identity-based policy allows the \
             {action} action"
        );
        let body = answered.text();
        for element in [
            "<Code>AccessDenied</Code>".to_string(),
            format!("<Message>{expected}</Message>"),
        ] {
            assert!(
                body.contains(&element),
                "case {case:?}: expected the refusal to carry {element:?}, got {body:?}"
            );
        }
        // Nothing was written for a refused call: the service holds nothing under that key.
        let read = s3(&router, "HEAD", &format!("/{BUCKET}/{key}"), &[], Bytes::new()).await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused call must write nothing, got {} with {:?}",
            read.status,
            read.text()
        );
    }

    // The control: a key the grant DOES cover is served, so the refusals above are the grant's
    // doing rather than the method's.
    let written = invoke(
        &router,
        &api,
        "PUT",
        &format!("/put/{GRANTED_PREFIX}/written.txt"),
        &[("content-type", TEXT_MEDIA_TYPE)],
        Bytes::from_static(b"within the grant"),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "a write the grant covers must succeed, got {} with {:?}",
        written.status,
        written.text()
    );
    let read = invoke(
        &router,
        &api,
        "GET",
        &format!("/get/{GRANTED_PREFIX}/written.txt"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.body.as_ref(),
        b"within the grant",
        "a read the grant covers must serve the object, got {:?}",
        read.text()
    );
}
