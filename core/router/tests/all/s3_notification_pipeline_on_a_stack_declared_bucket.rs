// SPDX-License-Identifier: CC0-1.0

//! An event-driven CSV-to-workbook pipeline whose BUCKET IS DECLARED BY A STACK: the estate is
//! deployed by CloudFormation, the bucket's name and the prefixes the handler works between are
//! read off the stack's own outputs, and only then is the notification configuration recorded
//! over that bucket and the uploads made.
//!
//! The rule under test: **a bucket whose notification configuration names a Lambda function for
//! an event class invokes that function for every object event whose key every rule of the
//! configuration's key-name `Filter` admits — the `prefix` and `suffix` rules being literal and
//! case-sensitive — and for no other, whatever created the bucket; the objects the bucket
//! already held when the configuration was recorded are published to nobody, and a configuration
//! that no longer names a destination publishes nothing at all.**
//!
//! What only this suite reaches is the bucket's PROVENANCE. The sibling
//! `s3_notification_pipeline_lifecycle` arms a bucket a client created with `CreateBucket` and
//! names the function from a stack; here the BUCKET itself is a stack resource whose name
//! CloudFormation chose, the handler's output prefix travels from the stack's parameter into the
//! function's environment and into the stack's published outputs, and the client knows the
//! bucket only by what the stack published — so a delivery that depended on the bucket having
//! been created by a client's own call, or on a prefix a suite spelled out twice, fails here.
//!
//! The rows differ along what the rule generalises over: whether the uploaded key satisfies the
//! configuration's prefix rule, its suffix rule, both, or neither, and whether it differs from a
//! rule only in CASE — and each row asserts the only outcome its key admits, so a conversion
//! that never happens and one the filter excluded are told apart.
//!
//! Every call is SIGNED and the router VERIFIES it, which is the configuration the emulator
//! serves traffic in: the stack's own provisioning calls, the invocation the configuration makes,
//! the handler's SDK calls and the teardown all travel through a router that authenticates.

use std::collections::BTreeMap;
use std::time::Duration;

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element, outputs_of};

/// The Region every request here is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The XML namespace a client's S3 payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `StackStatus` a deployed stack must reach, and the one a deleted one settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The service principal Amazon S3 publishes notifications under, and the action it performs on
/// a function destination.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The prefix and the suffix the bucket's notification configuration filters uploads by, and the
/// prefix the handler writes its own output under. They are what the STACK declares: the first
/// two as the filter the client records, the third as the parameter the function's environment
/// and the stack's output both carry.
const SOURCE_PREFIX: &str = "raw/";
const SOURCE_SUFFIX: &str = ".csv";
const OUTPUT_PREFIX: &str = "converted/";

/// The media type the handler stamps the package it writes with.
const SPREADSHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// How long this suite waits for work the clock owes — a stack's resources coming up and going
/// away, and the asynchronous delivery of an object event — and how often it looks while
/// waiting. The wait is generous: nothing here is a measurement of how fast the host runs.
const WAIT: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How long a leg that must see NOTHING keeps looking before concluding nothing came. It runs
/// only after a conversion has already been read back, so the pipeline is known live and known
/// to have drained an event before an absence is read as an absence.
const QUIET_WINDOW: Duration = Duration::from_secs(5);

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here. The worker
/// stack is the one the emulator's own boot path gives its workers, because request handling —
/// and the delivery task below — runs on a worker.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;
const WORKER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// The CSV every upload here carries, and the cells it holds.
fn source_rows() -> Vec<Vec<&'static str>> {
    vec![
        vec!["invoice", "amount"],
        vec!["INV-7", "19"],
        vec!["INV-8", "23"],
    ]
}

/// The handler the pipeline runs: for each record it is handed it reads the CSV the event named
/// with the AWS SDK the runtime bundles, turns its rows into an Office Open XML spreadsheet
/// package with the standard library's own archive writer, and writes that package back under
/// the prefix ITS ENVIRONMENT names — the one the stack passed it.
///
/// The archive is written STORED (`zipfile.ZIP_STORED`) rather than deflated, so this suite can
/// read the worksheet part out of the stored package itself and assert the cells the handler
/// really wrote.
const CONVERTING_HANDLER: &str = r#"
import csv
import io
import os
import zipfile

import boto3

CLIENT = boto3.client("s3")

OUTPUT_PREFIX = os.environ["OUTPUT_PREFIX"]

SPREADSHEET = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"

CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType='
    '"application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/xl/workbook.xml" ContentType='
    '"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
    '<Override PartName="/xl/worksheets/sheet1.xml" ContentType='
    '"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
    "</Types>"
)

ROOT_RELATIONSHIPS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/'
    'relationships/officeDocument" Target="xl/workbook.xml"/>'
    "</Relationships>"
)

WORKBOOK = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
    'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
    '<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>'
)

WORKBOOK_RELATIONSHIPS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/'
    'relationships/worksheet" Target="worksheets/sheet1.xml"/>'
    "</Relationships>"
)


def _escaped(value):
    return value.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def _column(index):
    name = ""
    index += 1
    while index:
        index, remainder = divmod(index - 1, 26)
        name = chr(ord("A") + remainder) + name
    return name


def _sheet(rows):
    body = []
    for number, row in enumerate(rows, start=1):
        cells = "".join(
            '<c r="%s%d" t="inlineStr"><is><t>%s</t></is></c>'
            % (_column(column), number, _escaped(value))
            for column, value in enumerate(row)
        )
        body.append('<row r="%d">%s</row>' % (number, cells))
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        "<sheetData>%s</sheetData></worksheet>" % "".join(body)
    )


def _output_key(key):
    return OUTPUT_PREFIX + os.path.basename(key).rsplit(".", 1)[0] + ".xlsx"


def handler(event, context):
    written = []
    for record in event["Records"]:
        bucket = record["s3"]["bucket"]["name"]
        key = record["s3"]["object"]["key"]
        source = CLIENT.get_object(Bucket=bucket, Key=key)["Body"].read().decode("utf-8")
        rows = [row for row in csv.reader(io.StringIO(source)) if row]
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
            archive.writestr("[Content_Types].xml", CONTENT_TYPES)
            archive.writestr("_rels/.rels", ROOT_RELATIONSHIPS)
            archive.writestr("xl/workbook.xml", WORKBOOK)
            archive.writestr("xl/_rels/workbook.xml.rels", WORKBOOK_RELATIONSHIPS)
            archive.writestr("xl/worksheets/sheet1.xml", _sheet(rows))
        output = _output_key(key)
        CLIENT.put_object(
            Bucket=bucket,
            Key=output,
            Body=buffer.getvalue(),
            ContentType=SPREADSHEET,
        )
        written.append(output)
    return {"written": written}
"#;

/// The emulator as it is ASSEMBLED, on one engine, with request authentication ON — the
/// configuration the emulator serves traffic in: the stack's provisioning calls, the handler's
/// SDK calls and the delivery the bucket's notification configuration makes are all dispatched
/// back into this same router.
fn build_router() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(true);
    router
}

/// The credential every call below signs with: the pair this process publishes once request
/// authentication is on.
fn published() -> &'static (String, String) {
    static PUBLISHED: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    PUBLISHED.get_or_init(|| {
        let minted = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning request authentication on publishes this process's keys");
        (
            minted.access_key_id.clone(),
            minted.secret_access_key.clone(),
        )
    })
}

/// `request`, signed for `signing_name` in [`REGION`] the way an SDK signs one.
fn signed(mut request: http::Request<Vec<u8>>, signing_name: &str) -> http::Request<Bytes> {
    let (key_id, secret) = published();
    let identity = Credentials::new(key_id, secret, None, None, "test").into();
    let params = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(signing_name)
        .time(std::time::SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete")
        .into();
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        &method,
        &uri,
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(request.body()),
    )
    .expect("the request is signable");
    let (instructions, _) = sign(signable, &params)
        .expect("the request signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    let (parts, payload) = request.into_parts();
    http::Request::from_parts(parts, Bytes::from(payload))
}

/// One awsQuery call of `service`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body.into_bytes())
        .expect("a well-formed request");
    let response = router.dispatch(signed(request, service)).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One response of a REST surface: the status, the body and the headers a judgement here reads.
struct Answer {
    status: u16,
    body: Vec<u8>,
    content_type: Option<String>,
}

impl Answer {
    /// The body as text, for a refusal or an XML document.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Dispatch one request against S3's REST surface, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &[u8]) -> Answer {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/octet-stream")
        .body(body.to_vec())
        .expect("a well-formed request");
    let response = router.dispatch(signed(request, "s3")).await;
    Answer {
        status: response.status().as_u16(),
        body: response.body().to_vec(),
        content_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
    }
}

/// Dispatch one Lambda `restJson1` request.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Answer {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let payload = body.map(|body| body.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json")
        .body(payload.into_bytes())
        .expect("a well-formed request");
    let response = router.dispatch(signed(request, "lambda")).await;
    Answer {
        status: response.status().as_u16(),
        body: response.body().to_vec(),
        content_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
    }
}

/// The whole estate, declared in ONE stack: the bucket the pipeline runs over, the converter's
/// execution role, the converting function — whose environment carries the output prefix the
/// stack's parameter names — and the grant Amazon S3 needs to invoke it for that bucket.
///
/// The bucket is declared with no `BucketName`, so CloudFormation names it and the client below
/// knows it only by what the stack published.
fn etl_stack() -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "OutputPrefix": { "Type": "String", "Default": OUTPUT_PREFIX },
        },
        "Resources": {
            "EtlBucket": { "Type": "AWS::S3::Bucket", "Properties": {} },
            "ConverterRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "convert-the-upload",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["s3:GetObject", "s3:PutObject", "logs:*"],
                                "Resource": [
                                    { "Fn::Join": [
                                        "",
                                        [{ "Fn::GetAtt": ["EtlBucket", "Arn"] }, "/*"],
                                    ] },
                                    "*",
                                ],
                            }],
                        },
                    }],
                },
            },
            "Converter": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": ["ConverterRole", "Arn"] },
                    "Timeout": 30,
                    "Environment": {
                        "Variables": { "OUTPUT_PREFIX": { "Ref": "OutputPrefix" } },
                    },
                    "Code": { "ZipFile": CONVERTING_HANDLER },
                },
            },
            "InvokePermission": {
                "Type": "AWS::Lambda::Permission",
                "Properties": {
                    "FunctionName": { "Fn::GetAtt": ["Converter", "Arn"] },
                    "Action": INVOKE_ACTION,
                    "Principal": S3_PRINCIPAL,
                    "SourceArn": { "Fn::GetAtt": ["EtlBucket", "Arn"] },
                },
            },
        },
        "Outputs": {
            "EtlBucketName": { "Value": { "Ref": "EtlBucket" } },
            "EtlBucketArn": { "Value": { "Fn::GetAtt": ["EtlBucket", "Arn"] } },
            "OutputPrefix": { "Value": { "Ref": "OutputPrefix" } },
            "FunctionArn": { "Value": { "Fn::GetAtt": ["Converter", "Arn"] } },
            "FunctionName": { "Value": { "Ref": "Converter" } },
        },
    })
}

/// The `StackStatus` `stack` reports now, with the answer it was read from. `None` when the
/// stack no longer resolves at all, which is what a deleted stack a client names is answered.
async fn stack_status(router: &MultiServiceRouter, stack: &str) -> (Option<String>, String) {
    let (status, body) = query(
        router,
        "cloudformation",
        "2010-05-15",
        "DescribeStacks",
        &[("StackName", stack)],
    )
    .await;
    if status == 400 {
        return (None, body);
    }
    assert_eq!(
        status, 200,
        "DescribeStacks({stack:?}) must be answered, got {status} with {body}"
    );
    (opt_element(&body, "StackStatus"), body)
}

/// Create `stack` from `template`, wait for `CREATE_COMPLETE` and answer its outputs.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> BTreeMap<String, String> {
    let (status, body) = query(
        router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let looks = WAIT.as_millis() / LOOK_AGAIN.as_millis();
    let mut reported = stack_status(router, stack).await;
    for _ in 0..looks {
        if reported.0.as_deref() == Some(CREATE_COMPLETE) {
            break;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
        reported = stack_status(router, stack).await;
    }
    assert_eq!(
        reported.0.as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {:?} with {}",
        reported.0,
        reported.1
    );
    outputs_of(&reported.1)
}

/// One output the stack must publish, or a panic naming what it published instead.
fn output(case: &str, outputs: &BTreeMap<String, String>, key: &str) -> String {
    outputs.get(key).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the stack must publish {key:?}, and published {outputs:?}")
    })
}

/// `PUT /<bucket>/<key>` — `PutObject`.
async fn put_object(router: &MultiServiceRouter, case: &str, bucket: &str, key: &str, body: &[u8]) {
    let answer = s3(router, "PUT", &format!("/{bucket}/{key}"), body).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: PutObject({bucket:?}, {key:?}) must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// The keys `bucket` holds under `prefix`, read through `ListObjectsV2`.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let answer = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: ListObjectsV2({bucket:?}, {prefix:?}) must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
    elements(&answer.text(), "Key")
}

/// Whether the object at `key` is held, looked for again until it is or until `window` is up.
async fn held_within(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    window: Duration,
) -> bool {
    let looks = window.as_millis() / LOOK_AGAIN.as_millis();
    for _ in 0..looks {
        let head = s3(router, "HEAD", &format!("/{bucket}/{key}"), &[]).await;
        if (200..300).contains(&head.status) {
            return true;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    false
}

/// Which of `keys` appear in `bucket` while `window` runs — nothing when none of them does.
async fn appeared_within(
    router: &MultiServiceRouter,
    bucket: &str,
    keys: &[String],
    window: Duration,
) -> Vec<String> {
    let looks = window.as_millis() / LOOK_AGAIN.as_millis();
    for _ in 0..looks {
        let mut appeared = Vec::new();
        for key in keys {
            let head = s3(router, "HEAD", &format!("/{bucket}/{key}"), &[]).await;
            if (200..300).contains(&head.status) {
                appeared.push(key.clone());
            }
        }
        if !appeared.is_empty() {
            return appeared;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    Vec::new()
}

/// `PUT /<bucket>?notification` with `body`, which must be accepted.
async fn put_notification(router: &MultiServiceRouter, case: &str, bucket: &str, body: &str) {
    let answer = s3(
        router,
        "PUT",
        &format!("/{bucket}?notification"),
        body.as_bytes(),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: PutBucketNotificationConfiguration({bucket:?}) must succeed, got {} \
         with {}",
        answer.status,
        answer.text()
    );
}

/// `GET /<bucket>?notification` — the recorded configuration, as a client reads it back.
async fn read_notification(router: &MultiServiceRouter, case: &str, bucket: &str) -> String {
    let answer = s3(router, "GET", &format!("/{bucket}?notification"), &[]).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: GetBucketNotificationConfiguration({bucket:?}) must succeed, got {} \
         with {}",
        answer.status,
        answer.text()
    );
    answer.text()
}

/// The configuration the pipeline is armed with: one Lambda destination for every
/// `ObjectCreated` event, filtered to [`SOURCE_PREFIX`] and [`SOURCE_SUFFIX`].
///
/// The elements are the ones S3's own model binds the Lambda list to
/// (`smithy_query(query="shape",shape="NotificationConfiguration")`:
/// `LambdaFunctionConfigurations` is bound as `CloudFunctionConfiguration`, whose ARN member is
/// bound as `CloudFunction`).
fn armed_configuration(function_arn: &str) -> String {
    format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\"><CloudFunctionConfiguration>\
         <Id>convert</Id><CloudFunction>{function_arn}</CloudFunction>\
         <Event>s3:ObjectCreated:*</Event><Filter><S3Key>\
         <FilterRule><Name>prefix</Name><Value>{SOURCE_PREFIX}</Value></FilterRule>\
         <FilterRule><Name>suffix</Name><Value>{SOURCE_SUFFIX}</Value></FilterRule>\
         </S3Key></Filter></CloudFunctionConfiguration></NotificationConfiguration>"
    )
}

/// The CSV text the rows hold.
fn csv_text(rows: &[Vec<&str>]) -> Vec<u8> {
    let mut text = String::new();
    for row in rows {
        text.push_str(&row.join(","));
        text.push('\n');
    }
    text.into_bytes()
}

/// The key the handler writes the conversion of `key` to: its own output prefix, the source's
/// base name and the workbook extension.
fn output_key(key: &str) -> String {
    let base = key.rsplit('/').next().unwrap_or(key);
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    format!("{OUTPUT_PREFIX}{stem}.xlsx")
}

/// One row: the key uploaded and whether the configuration's filter admits it.
struct Row {
    case: &'static str,
    key: &'static str,
    converted: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a key under the published source prefix carrying the filtered suffix",
        key: "raw/orders.csv",
        converted: true,
    },
    Row {
        case: "a key several prefixes deep under the published source prefix",
        key: "raw/2026/01/ledger.csv",
        converted: true,
    },
    Row {
        case: "a key differing from the suffix rule only in case",
        key: "raw/uppercase.CSV",
        converted: false,
    },
    Row {
        case: "a key under the prefix carrying another suffix",
        key: "raw/notes.txt",
        converted: false,
    },
    Row {
        case: "a key outside the published source prefix",
        key: "staged/report.csv",
        converted: false,
    },
];

/// The keys seeded into the bucket BEFORE any configuration named a destination.
const SEEDED: &[&str] = &["raw/seed_one.csv", "raw/seed_two.csv"];

/// Assert that the object at `key` is the package the handler built: an archive holding every
/// part of an Office Open XML spreadsheet, stamped as a spreadsheet, whose worksheet carries the
/// source's own cells.
async fn assert_package_holds(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    key: &str,
    rows: &[Vec<&str>],
) {
    let answer = s3(router, "GET", &format!("/{bucket}/{key}"), &[]).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: GetObject({bucket:?}, {key:?}) must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
    assert_eq!(
        answer.content_type.as_deref(),
        Some(SPREADSHEET),
        "case {case:?}: expected {key:?} to be served as a spreadsheet, got {:?}",
        answer.content_type
    );
    let stored = answer.body.clone();
    assert_eq!(
        stored.get(..4),
        Some(b"PK\x03\x04".as_slice()),
        "case {case:?}: expected {key:?} to be an archive, got {} byte(s) beginning {:?}",
        stored.len(),
        stored.get(..4)
    );
    let text = String::from_utf8_lossy(&stored).into_owned();
    for part in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/worksheets/sheet1.xml",
    ] {
        assert!(
            text.contains(part),
            "case {case:?}: expected the package at {key:?} to hold the part {part:?}, got {} \
             byte(s)",
            stored.len()
        );
    }
    // The worksheet part is read out of the STORED archive itself (the handler writes
    // `ZIP_STORED`, so a reader needs nothing to decompress it), and each cell is asserted at the
    // reference the format addresses it by — so a value that appears anywhere else in the package
    // does not satisfy this.
    let sheet = text
        .split("<sheetData>")
        .nth(1)
        .and_then(|rest| rest.split("</sheetData>").next())
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the package at {key:?} to hold a worksheet, got {} \
                 byte(s)",
                stored.len()
            )
        })
        .to_string();
    for (index, row) in rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            let reference = format!("{}{}", column_name(column), index + 1);
            let written =
                format!("<c r=\"{reference}\" t=\"inlineStr\"><is><t>{cell}</t></is></c>");
            assert!(
                sheet.contains(&written),
                "case {case:?}: expected the worksheet in {key:?} to hold the source cell \
                 {cell:?} at {reference:?}, got {sheet}"
            );
        }
    }
}

/// The letters a spreadsheet addresses the column at `index` by, which is how the cell
/// references above are spelled.
fn column_name(index: usize) -> String {
    let mut name = String::new();
    let mut left = index + 1;
    while left > 0 {
        let remainder = (left - 1) % 26;
        name.insert(0, char::from(b'A' + u8::try_from(remainder).unwrap_or(0)));
        left = (left - 1) / 26;
    }
    name
}

/// The whole assembled emulator is built on this suite's thread and the handler runs on a worker
/// of its runtime, so the suite is driven on an explicitly sized thread, as `boot_serve.rs` is.
#[test]
fn a_stack_declared_bucket_converts_the_uploads_its_notification_admits() {
    std::thread::Builder::new()
        .name("s3-notification-stack-declared-bucket".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(WORKER_STACK_SIZE)
                .build()
                .expect("build a multi-thread runtime");
            runtime.block_on(drive());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// The pipeline's whole life over a bucket the stack declared.
async fn drive() {
    let case = "the deployed estate";
    let router = build_router();
    let stack = "etl-pipeline-stack";
    let outputs = deployed(&router, case, stack, &etl_stack().to_string()).await;

    let bucket = output(case, &outputs, "EtlBucketName");
    let bucket_arn = output(case, &outputs, "EtlBucketArn");
    let prefix = output(case, &outputs, "OutputPrefix");
    let function_arn = output(case, &outputs, "FunctionArn");
    let function = output(case, &outputs, "FunctionName");
    assert_eq!(
        prefix, OUTPUT_PREFIX,
        "case {case:?}: the stack must publish the prefix its parameter named, got {prefix:?}"
    );
    assert_eq!(
        bucket_arn,
        format!("arn:aws:s3:::{bucket}"),
        "case {case:?}: the published bucket ARN must name the published bucket {bucket:?}, got \
         {bucket_arn:?}"
    );

    // The bucket the stack declared is a bucket Amazon S3 itself holds, not a name the stack
    // reported: a client reaches it by what was published.
    let head = s3(&router, "HEAD", &format!("/{bucket}"), &[]).await;
    assert_eq!(
        head.status,
        200,
        "case {case:?}: the published bucket {bucket:?} must resolve, got {} with {}",
        head.status,
        head.text()
    );

    // ---- the objects the bucket already holds when the configuration is recorded.
    let rows = source_rows();
    let source = csv_text(&rows);
    for key in SEEDED {
        put_object(&router, "the seeded estate", &bucket, key, &source).await;
    }

    put_notification(&router, case, &bucket, &armed_configuration(&function_arn)).await;
    let recorded = read_notification(&router, case, &bucket).await;
    for named in [
        function_arn.as_str(),
        "s3:ObjectCreated:*",
        SOURCE_PREFIX,
        SOURCE_SUFFIX,
    ] {
        assert!(
            recorded.contains(named),
            "case {case:?}: the recorded configuration must name {named:?}, got {recorded}"
        );
    }

    // ---- the admitted uploads convert with no further API call.
    for row in ROWS.iter().filter(|row| row.converted) {
        let case = row.case;
        let output = output_key(row.key);
        put_object(&router, case, &bucket, row.key, &source).await;
        let held = held_within(&router, &bucket, &output, WAIT).await;
        assert!(
            held,
            "case {case:?}: expected the notification to convert {:?} into {output:?} with no \
             further call, and nothing appeared within {WAIT:?}; {OUTPUT_PREFIX} holds {:?}",
            row.key,
            listed(&router, case, &bucket, OUTPUT_PREFIX).await
        );
        assert_package_holds(&router, case, &bucket, &output, &rows).await;
    }

    // ---- and the uploads the filter rejects convert to nothing. They are written together and
    // read after one window, which only opens after a conversion above was already read back: the
    // pipeline is known live, so an absence here is a delivery that never happened.
    let rejected: Vec<String> = ROWS
        .iter()
        .filter(|row| !row.converted)
        .map(|row| output_key(row.key))
        .collect();
    for row in ROWS.iter().filter(|row| !row.converted) {
        put_object(&router, row.case, &bucket, row.key, &source).await;
    }
    let appeared = appeared_within(&router, &bucket, &rejected, QUIET_WINDOW).await;
    assert!(
        appeared.is_empty(),
        "case {case:?}: the filter admits none of {:?}, so nothing may be written for them, and \
         {appeared:?} appeared within {QUIET_WINDOW:?}",
        ROWS.iter()
            .filter(|row| !row.converted)
            .map(|row| row.key)
            .collect::<Vec<_>>()
    );

    // The objects the bucket already held are published to nobody — their creations happened
    // while no configuration named a destination — and a client reaches them through its own
    // invocation of the same function with the same event record.
    let seeded_outputs: Vec<String> = SEEDED.iter().map(|key| output_key(key)).collect();
    let appeared = appeared_within(&router, &bucket, &seeded_outputs, QUIET_WINDOW).await;
    assert!(
        appeared.is_empty(),
        "case {case:?}: recording the configuration publishes nothing for the objects the bucket \
         already held, and {appeared:?} appeared within {QUIET_WINDOW:?}"
    );
    for key in SEEDED {
        let case = "the backfill a client asks for itself";
        let event = json!({
            "Records": [{
                "eventSource": "aws:s3",
                "eventName": "ObjectCreated:Put",
                "s3": {
                    "bucket": { "name": bucket.clone() },
                    "object": { "key": (*key).to_string() },
                },
            }],
        });
        let invoked = lambda(
            &router,
            "POST",
            &format!("/2015-03-31/functions/{function}/invocations"),
            Some(&event),
        )
        .await;
        assert_eq!(
            invoked.status,
            200,
            "case {case:?}: Invoke({function:?}) for {key:?} must succeed, got {} with {}",
            invoked.status,
            invoked.text()
        );
        let output = output_key(key);
        assert!(
            invoked.text().contains(&output),
            "case {case:?}: the run must report writing {output:?}, got {}",
            invoked.text()
        );
        assert_package_holds(&router, case, &bucket, &output, &rows).await;
    }

    // ---- exactly the conversions above, and no other, are held under the output prefix.
    let mut expected: Vec<String> = ROWS
        .iter()
        .filter(|row| row.converted)
        .map(|row| output_key(row.key))
        .collect();
    expected.extend(seeded_outputs.iter().cloned());
    expected.sort();
    let mut under_output = listed(&router, case, &bucket, OUTPUT_PREFIX).await;
    under_output.sort();
    assert_eq!(
        under_output, expected,
        "case {case:?}: expected {OUTPUT_PREFIX} to hold exactly the conversions the filter \
         admitted and the backfill wrote, got {under_output:?}"
    );

    // ---- the grant the stack declared is the one the function's own policy reports.
    let policy = lambda(
        &router,
        "GET",
        &format!("/2015-03-31/functions/{function}/policy"),
        None,
    )
    .await;
    assert_eq!(
        policy.status,
        200,
        "case {case:?}: GetPolicy({function:?}) must succeed, got {} with {}",
        policy.status,
        policy.text()
    );
    let document: Value = serde_json::from_str(&policy.text())
        .ok()
        .and_then(|answer: Value| {
            answer
                .get("Policy")
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str(text).ok())
        })
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: GetPolicy({function:?}) must answer a policy document, got {}",
                policy.text()
            )
        });
    let statements = document
        .get("Statement")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        statements.len(),
        1,
        "case {case:?}: the stack declared one grant, so the policy must carry one statement, \
         got {document}"
    );
    let statement = &statements[0];
    for (member, expected) in [
        ("Action", INVOKE_ACTION.to_string()),
        ("Effect", "Allow".to_string()),
    ] {
        assert_eq!(
            statement.get(member).and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: the statement's {member} must be {expected:?}, got {statement}"
        );
    }
    assert_eq!(
        statement
            .get("Principal")
            .and_then(|principal| principal.get("Service"))
            .and_then(Value::as_str),
        Some(S3_PRINCIPAL),
        "case {case:?}: the statement must name the Amazon S3 service principal, got {statement}"
    );
    assert_eq!(
        statement
            .get("Condition")
            .and_then(|condition| condition.get("ArnLike"))
            .and_then(|like| like.get("AWS:SourceArn"))
            .and_then(Value::as_str),
        Some(bucket_arn.as_str()),
        "case {case:?}: the statement must be conditioned on the published bucket's ARN, got \
         {statement}"
    );

    // ---- dismantling: a configuration that names no destination publishes nothing, and a write
    // the filter would have admitted is still accepted.
    let case = "the dismantled pipeline";
    put_notification(
        &router,
        case,
        &bucket,
        &format!("<NotificationConfiguration xmlns=\"{S3_XMLNS}\"></NotificationConfiguration>"),
    )
    .await;
    let cleared = read_notification(&router, case, &bucket).await;
    assert!(
        !cleared.contains("CloudFunction"),
        "case {case:?}: expected the cleared configuration to name no destination, got {cleared}"
    );
    let after = "raw/after_the_clearing.csv";
    put_object(&router, case, &bucket, after, &source).await;
    let appeared = appeared_within(
        &router,
        &bucket,
        &[output_key(after)],
        QUIET_WINDOW,
    )
    .await;
    assert!(
        appeared.is_empty(),
        "case {case:?}: a cleared configuration publishes nothing, and {appeared:?} appeared \
         within {QUIET_WINDOW:?}"
    );

    // ---- teardown: the bucket is emptied the way a client empties one whose stack it is about
    // to delete, and then the stack takes the whole estate with it.
    for key in listed(&router, case, &bucket, "").await {
        let removed = s3(&router, "DELETE", &format!("/{bucket}/{key}"), &[]).await;
        assert_eq!(
            removed.status,
            204,
            "case {case:?}: DeleteObject({bucket:?}, {key:?}) must succeed, got {} with {}",
            removed.status,
            removed.text()
        );
    }
    let left = listed(&router, case, &bucket, "").await;
    assert!(
        left.is_empty(),
        "case {case:?}: expected the emptied bucket to hold nothing, got {left:?}"
    );

    let (status, body) = query(
        &router,
        "cloudformation",
        "2010-05-15",
        "DeleteStack",
        &[("StackName", stack)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let looks = WAIT.as_millis() / LOOK_AGAIN.as_millis();
    let mut reported = stack_status(&router, stack).await;
    for _ in 0..looks {
        match reported.0.as_deref() {
            None | Some(DELETE_COMPLETE) => break,
            _ => {}
        }
        tokio::time::sleep(LOOK_AGAIN).await;
        reported = stack_status(&router, stack).await;
    }
    assert!(
        matches!(reported.0.as_deref(), None | Some(DELETE_COMPLETE)),
        "case {case:?}: the stack must settle deleted, got {:?} with {}",
        reported.0,
        reported.1
    );

    // What the stack took with it: the bucket it declared and the function it declared are both
    // gone, so nothing of the pipeline is left to deliver anything.
    let absent = s3(&router, "HEAD", &format!("/{bucket}"), &[]).await;
    assert_eq!(
        absent.status,
        404,
        "case {case:?}: the declared bucket must go with its stack, got {} with {}",
        absent.status,
        absent.text()
    );
    let gone = lambda(
        &router,
        "GET",
        &format!("/2015-03-31/functions/{function}/configuration"),
        None,
    )
    .await;
    assert_eq!(
        gone.status,
        404,
        "case {case:?}: the declared function must go with its stack, got {} with {}",
        gone.status,
        gone.text()
    );
    let buckets = s3(&router, "GET", "/", &[]).await;
    assert_eq!(
        buckets.status,
        200,
        "case {case:?}: ListBuckets must succeed, got {} with {}",
        buckets.status,
        buckets.text()
    );
    assert!(
        !buckets.text().contains(&bucket),
        "case {case:?}: expected ListBuckets not to name the deleted {bucket:?}, got {}",
        buckets.text()
    );
    // The refusal a deleted bucket's configuration read is answered with, so the teardown is
    // reported rather than merely silent.
    let configuration = s3(&router, "GET", &format!("/{bucket}?notification"), &[]).await;
    assert_eq!(
        configuration.status,
        404,
        "case {case:?}: the deleted bucket's configuration must not resolve, got {} with {}",
        configuration.status,
        configuration.text()
    );
    assert_eq!(
        element(&configuration.text(), "Code"),
        "NoSuchBucket",
        "case {case:?}: expected the deleted bucket to be named absent, got {}",
        configuration.text()
    );
}
