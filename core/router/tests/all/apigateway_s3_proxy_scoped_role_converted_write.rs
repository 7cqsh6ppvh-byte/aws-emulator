// SPDX-License-Identifier: CC0-1.0

//! What an Amazon S3 "proxy" write through a REST API method stores when the integration both
//! STATES a payload conversion and acts under a role whose grant covers only part of the
//! bucket.
//!
//! RULE: the FORM an `AWS` integration carries its request payload in is the integration's own
//! `contentHandling` (`smithy_query(query="shape",shape="ContentHandlingStrategy")`:
//! `CONVERT_TO_BINARY | CONVERT_TO_TEXT`, which
//! `smithy_query(query="doc",shape="PutIntegrationRequest",member="contentHandling")` states
//! "specifies how to handle request payload content type conversions", with a payload passed
//! through unmodified where the member is not defined), and that conversion is independent of
//! whether the integration's `credentials` role may make the call: a call the role's policies
//! ALLOW stores exactly the converted bytes, and a call they do NOT allow is refused by the
//! service and stores nothing at all, whichever conversion the integration states.
//!
//! The rows vary what the rule generalises over: the conversion stated (each value the enum
//! declares, and none at all), the LENGTH of the payload (empty, one byte, a length that is a
//! whole number of base64 groups, and lengths either side of one), the form the payload arrives
//! in (text, and bytes that are no text at all under a media type the api declares binary), and
//! whether the key the request addresses falls inside the role's granted prefix.
//!
//! Only a cross-service suite can pin this: the object and its length are Amazon S3's, the role
//! and its grant are IAM's, and the api, the stage and the conversion are API Gateway's. The
//! harness is the sibling suite's, which owns how a stage, a role and an object are made
//! ([`super::apigateway_s3_service_integration`]), so the suites cannot drift on the setup.

use aws_smithy_types::base64;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_s3_service_integration::{
    apigw_ok, emulator, invoke, member, policy, resource, role, s3, APIGATEWAY_TRUST, REGION,
    STAGE,
};

/// The bucket every write below addresses.
const BUCKET: &str = "proxy-scoped-converted-writes";

/// The one key prefix of that bucket the integration's role may write under.
const GRANTED_PREFIX: &str = "inbox";

/// A prefix of the same bucket the role's grant does not cover.
const UNGRANTED_PREFIX: &str = "elsewhere";

/// A media type the apis below declare BINARY, so a payload under it is already the binary form
/// (`RestApi$binaryMediaTypes`).
const BINARY_MEDIA_TYPE: &str = "application/octet-stream";

/// A media type they declare nothing about, so a payload under it is the text form.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The name of the SESSION API Gateway opens when it assumes an integration's `credentials`
/// role, which is the identity the refused call would have been made as.
const INTEGRATION_SESSION_NAME: &str = "BackplaneAssumeRoleSession";

/// The action a write through these methods asks the service for.
const WRITE_ACTION: &str = "s3:PutObject";

/// The payload lengths every row is exercised at: empty, one byte, a whole number of base64
/// groups, and one byte either side of one — so a conversion is pinned at a LENGTH rather than
/// at one group of the alphabet, padding included.
const PAYLOAD_LENGTHS: [usize; 6] = [0, 1, 2, 48, 65, 257];

/// A payload of `bytes` bytes that is no text at all: the signature every PNG begins with,
/// then a run of byte values that carries past any one base64 group.
fn binary_payload(bytes: usize) -> Vec<u8> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    (0..bytes)
        .map(|index| {
            SIGNATURE.get(index).copied().unwrap_or_else(|| {
                u8::try_from(index % 251).expect("a value below 251 is one byte")
            })
        })
        .collect()
}

/// The route whose integration states each conversion, and the conversion it states.
const ROUTES: [(&str, Option<&str>); 3] = [
    ("tobinary", Some("CONVERT_TO_BINARY")),
    ("totext", Some("CONVERT_TO_TEXT")),
    ("asis", None),
];

/// (case, the route, the media type the client declares, the payload it sends, the bytes Amazon
/// S3 has to hold for a write the role's grant admits)
type Row = (String, &'static str, &'static str, Vec<u8>, Vec<u8>);

/// Every row of the table, one per conversion per payload length.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for bytes in PAYLOAD_LENGTHS {
        let blob = binary_payload(bytes);
        let text = base64::encode(blob.as_slice()).into_bytes();
        rows.push((
            format!("CONVERT_TO_BINARY decodes the base64 text of {bytes} bytes"),
            "tobinary",
            TEXT_MEDIA_TYPE,
            text.clone(),
            blob.clone(),
        ));
        rows.push((
            format!("CONVERT_TO_TEXT encodes a payload of {bytes} binary bytes"),
            "totext",
            BINARY_MEDIA_TYPE,
            blob.clone(),
            text,
        ));
        rows.push((
            format!("nothing stated carries {bytes} binary bytes unmodified"),
            "asis",
            BINARY_MEDIA_TYPE,
            blob.clone(),
            blob,
        ));
    }
    rows
}

/// The `uri` of an Amazon S3 object integration whose key is the placeholder the method's own
/// path parameter is mapped onto.
fn object_uri() -> String {
    format!("arn:aws:apigateway:{REGION}:s3:path/{BUCKET}/{{object}}")
}

/// The SESSION of the role `role_arn` a call made under it acts as.
fn session_of(role_arn: &str) -> String {
    let account = role_arn.split(':').nth(4).unwrap_or_default();
    let name = role_arn.split('/').next_back().unwrap_or_default();
    format!("arn:aws:sts::{account}:assumed-role/{name}/{INTEGRATION_SESSION_NAME}")
}

/// The bucket, the scoped role and one deployed stage with one `PUT {key+}` method per entry of
/// [`ROUTES`], answering the api's id and the role's ARN.
async fn scoped_stage(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let created = s3(router, "PUT", &format!("/{BUCKET}"), &[], Bytes::new()).await;
    assert_eq!(
        created.status,
        200,
        "setup: CreateBucket({BUCKET}) must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
    // The role may write under ONE key prefix of the bucket and nowhere else.
    let scoped = role(
        router,
        name,
        APIGATEWAY_TRUST,
        &policy(
            r#""s3:PutObject""#,
            &format!("arn:aws:s3:::{BUCKET}/{GRANTED_PREFIX}/*"),
        ),
    )
    .await;
    let api = apigw_ok(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name, "binaryMediaTypes": [BINARY_MEDIA_TYPE] })),
        201,
    )
    .await;
    let (id, root) = (
        member("CreateRestApi", &api, "id"),
        member("CreateRestApi", &api, "rootResourceId"),
    );
    for (route, stated) in ROUTES {
        let under = resource(router, &id, &root, route).await;
        let keyed = resource(router, &id, &under, "{key+}").await;
        let mut integration = json!({
            "type": "AWS",
            "httpMethod": "PUT",
            "uri": object_uri(),
            "credentials": scoped,
            "requestParameters": {
                "integration.request.path.object": "method.request.path.key"
            },
        });
        if let Some(stated) = stated {
            integration["contentHandling"] = json!(stated);
        }
        put_method(router, &id, &keyed, integration).await;
    }
    apigw_ok(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{id}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    (id, scoped)
}

/// One `PUT` method of `resource_id` whose integration is `integration`, with the two integration
/// responses a write needs: the one a 200 answer selects, and the one a refusal's 4xx status maps
/// onto ("For all other HTTP and AWS back ends, the HTTP status code is matched",
/// `IntegrationResponse$selectionPattern`).
async fn put_method(
    router: &MultiServiceRouter,
    api: &str,
    resource_id: &str,
    integration: Value,
) {
    let case = format!("PUT {resource_id}");
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/PUT"),
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw_ok(
        router,
        &case,
        "PUT",
        &format!("/restapis/{api}/resources/{resource_id}/methods/PUT/integration"),
        Some(integration),
        201,
    )
    .await;
    for (status, integration_response) in [
        ("200", json!({ "statusCode": "200" })),
        (
            "500",
            json!({ "statusCode": "500", "selectionPattern": r"4\d{2}" }),
        ),
    ] {
        apigw_ok(
            router,
            &case,
            "PUT",
            &format!("/restapis/{api}/resources/{resource_id}/methods/PUT/responses/{status}"),
            Some(json!({})),
            201,
        )
        .await;
        apigw_ok(
            router,
            &case,
            "PUT",
            &format!(
                "/restapis/{api}/resources/{resource_id}/methods/PUT/integration/responses/{status}"
            ),
            Some(integration_response),
            201,
        )
        .await;
    }
}

#[tokio::test]
async fn a_write_the_scoped_role_admits_stores_the_bytes_the_conversion_names() {
    let router = emulator();
    let (api, _role) = scoped_stage(&router, "proxy-scoped-converting-writer").await;

    for (index, (case, route, media_type, sent, stored)) in rows().iter().enumerate() {
        let key = format!("{GRANTED_PREFIX}/{route}-{index}.bin");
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
            "case {case:?}: expected HTTP 200 for a write the grant covers, got {} with {:?}",
            answered.status,
            answered.text()
        );
        // ROUND TRIP: what the write stored is read back through Amazon S3's own API, so the
        // bytes asserted on are the ones that service holds.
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
            "case {case:?}: expected the {} converted bytes {:?}, got {} bytes {:?}",
            stored.len(),
            &stored[..stored.len().min(8)],
            read.body.len(),
            &read.body[..read.body.len().min(8)]
        );
        assert_eq!(
            read.header("content-length"),
            Some(stored.len().to_string()),
            "case {case:?}: expected a stored length of {}, got {:?}",
            stored.len(),
            read.header("content-length")
        );
    }
}

#[tokio::test]
async fn a_write_outside_the_scoped_roles_grant_stores_nothing_whatever_it_converts() {
    let router = emulator();
    let (api, role_arn) = scoped_stage(&router, "proxy-scoped-refused-writer").await;
    let session = session_of(&role_arn);

    for (index, (case, route, media_type, sent, _stored)) in rows().iter().enumerate() {
        let key = format!("{UNGRANTED_PREFIX}/{route}-{index}.bin");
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
            500,
            "case {case:?}: expected the status the refusal maps onto, got {} with {:?}",
            answered.status,
            answered.text()
        );
        let body = answered.text();
        let expected = format!(
            "User: {session} is not authorized to perform: {WRITE_ACTION} on resource: \
             \"arn:aws:s3:::{BUCKET}/{key}\" because no identity-based policy allows the \
             {WRITE_ACTION} action"
        );
        for element in [
            "<Code>AccessDenied</Code>".to_string(),
            format!("<Message>{expected}</Message>"),
        ] {
            assert!(
                body.contains(&element),
                "case {case:?}: expected the refusal to carry {element:?}, got {body:?}"
            );
        }
        // Nothing was written for a call the grant does not cover, whatever the integration
        // states about the form its payload travels in.
        let head = s3(&router, "HEAD", &format!("/{BUCKET}/{key}"), &[], Bytes::new()).await;
        assert_eq!(
            head.status,
            404,
            "case {case:?}: a refused write must store nothing, got {} with {:?}",
            head.status,
            head.text()
        );
    }
}
