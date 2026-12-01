// SPDX-License-Identifier: CC0-1.0

//! The BYTES of the artifact an armed Lambda notification's handler derives: that a package
//! built inside the function and stored through the function's own credentials is the package a
//! client reads back, unchanged.
//!
//! The rule under test: **an object event a bucket's notification configuration admits is
//! published to the configured Lambda destination once per matching write, and the bytes that
//! function's own SDK call stores are kept and served byte for byte, under the media type the
//! write stamped them with, whatever bytes they are.**
//!
//! What this suite OVERLAPS, deliberately and only as its setting:
//! [`crate::s3_notification_pipeline_lifecycle`] already drives the same wiring — an armed
//! `s3:ObjectCreated:*` configuration filtered to a `raw/` prefix and a `.csv` suffix, a
//! `python3.12` handler that builds an OPC spreadsheet package — and already pins that the
//! stored object opens as a package, carries the OPC parts and holds the source rows, over
//! signed requests, with the teardown that follows;
//! [`crate::s3_notification_key_filter_is_literal`] spans what the key-name filter admits and
//! [`crate::s3_notification_suffix_rule_case_decides_delivery`] spans the case of a rule's own
//! value. None of them compares the bytes.
//!
//! What only this suite reaches is that comparison, and it is the one thing a reading of the
//! package's PARTS cannot see: a package that is re-encoded, truncated or round-tripped through
//! a text decoding between the handler's write and the client's read still opens and still
//! carries its parts. So the handler here digests the package it is about to WRITE, reads its
//! own output back out of Amazon S3 and digests that too, and the client reads the same object
//! and takes its own digest of it — three readings of the same bytes, which have to agree.
//! Beside that it reaches two things the lifecycle suite does not: the media type the handler
//! stamped the write with, as served, and a fresh admitted write made only AFTER the first
//! conversions were read back — which tells a configuration that keeps delivering from one that
//! delivered once.
//!
//! The handler judges no key itself: every record it is handed is converted. The one row that
//! expects no output can therefore only pass because Amazon S3 never published that key.
//!
//! The rows differ along what the rule generalises over: the shape of the key (flat, several
//! prefixes deep, differing from a rule only in case), the content of the source object (its
//! row and column counts, a field holding XML metacharacters, a quoted field holding the
//! delimiter) and WHEN the key is written.
//!
//! The harness — the assembled router, the credential scope that routes a call, `CreateBucket`,
//! S3's REST surface and the awsQuery call CloudFormation is reached by — is the one
//! [`crate::s3_notification_invokes_its_lambda_target`] exports, so this suite cannot drift from
//! the way its siblings reach this emulator. What it adds of its own is the one request shape
//! that harness has no need for: a read that keeps the body as BYTES and reports the response's
//! `Content-Type`.
//!
//! Every request is dispatched through a BOXED future ([`Box::pin`]): the assembled router's
//! dispatch future carries the whole emulator's handler state inline, so a test holding several
//! of them across await points lays that state out on the test thread's stack.

use std::collections::BTreeSet;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, outputs_of};
use crate::s3_notification_invokes_its_lambda_target::{
    authorization, build_router, create_bucket, driven, query, s3,
};

/// The Region every request here is signed for — the one the shared harness addresses.
const REGION: &str = "us-east-1";

/// The XML namespace a client's Amazon S3 payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `StackStatus` the one stack this suite deploys has to reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The service principal Amazon S3 publishes notifications under, and the action it performs on
/// a function destination (`AddPermission$Principal`).
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The event class the configuration names: every object-created event of the bucket.
const OBJECT_CREATED: &str = "s3:ObjectCreated:*";

/// The two key-name rules the configuration's filter carries — the rule kinds `FilterRuleName`
/// publishes (`smithy_query(query="shape",shape="FilterRuleName")` reports `[prefix, suffix]`) —
/// and the prefix the handler writes under, which neither rule admits, so a conversion never
/// triggers another one.
const FILTER_PREFIX: &str = "raw/";
const FILTER_SUFFIX: &str = ".csv";
const OUTPUT_PREFIX: &str = "converted/";

/// The media type a spreadsheet package is served under, which the handler stamps its write
/// with: the OPC package's own registered type.
const WORKBOOK_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// The first four bytes of a zip local file header, which is what makes a package a package.
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";

/// How long one invocation of the handler is given, as the function's own `Timeout`. Nothing
/// here tests a function's own timeout, so it is given generous room.
const FUNCTION_TIMEOUT: u64 = 60;

/// How long this suite looks for work the clock owes — a stack's resources coming up, a function
/// reported `Active`, the asynchronous delivery of an object event — and how often it looks while
/// waiting. Every wait is on a CONDITION; nothing here asserts how long one took.
const WAIT: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long the set of derived objects is watched once every admitted row has been converted,
/// before an absence is read as an absence. Read only after the pipeline is known live and known
/// to have drained an event.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// The handler the pipeline runs: for every record it is handed it reads the object the record
/// named, parses the CSV it holds, builds a minimal OPC spreadsheet package out of those rows and
/// stores it — through the AWS SDK its runtime supplies, so the write is a real Amazon S3 call
/// made with the function's own execution-role credentials.
///
/// It digests the package it is about to WRITE, then reads the stored package BACK and reports
/// the length and the SHA-256 of both the bytes it wrote and the bytes Amazon S3 served it,
/// together with the part names and the cell text a zip reader got out of those served bytes.
/// Those digests are what let the client below compare the stored package with the one the
/// function built, without a zip reader of its own: a package altered when it was stored reports
/// a served digest its own write digest does not match, and one altered when it is read reports
/// a digest the client's own reading of the same object does not match.
///
/// A record's key "is URL encoded" (Amazon S3 User Guide, *Event message structure*), so it is
/// decoded before being used as a key again. The handler judges no key itself: every record it is
/// handed is converted, which is what makes the absence below mean something.
const CONVERTING_HANDLER: &str = r#"
import csv
import hashlib
import io
import json
import re
import urllib.parse
import zipfile

import boto3

CLIENT = boto3.client("s3")

OUTPUT_PREFIX = "converted/"
WORKBOOK_CONTENT_TYPE = (
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
)

CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels"'
    ' ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/xl/workbook.xml"'
    ' ContentType="application/vnd.openxmlformats-officedocument'
    '.spreadsheetml.sheet.main+xml"/>'
    '<Override PartName="/xl/worksheets/sheet1.xml"'
    ' ContentType="application/vnd.openxmlformats-officedocument'
    '.spreadsheetml.worksheet+xml"/>'
    '</Types>'
)

ROOT_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Relationships'
    ' xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1"'
    ' Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships'
    '/officeDocument" Target="xl/workbook.xml"/>'
    '</Relationships>'
)

WORKBOOK = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
    ' xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
    '<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>'
    '</workbook>'
)

WORKBOOK_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Relationships'
    ' xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1"'
    ' Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships'
    '/worksheet" Target="worksheets/sheet1.xml"/>'
    '</Relationships>'
)


def _escaped(value):
    return value.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def _unescaped(value):
    return value.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")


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
        cells = []
        for index, value in enumerate(row):
            cells.append(
                '<c r="%s%d" t="inlineStr"><is><t>%s</t></is></c>'
                % (_column(index), number, _escaped(value))
            )
        body.append('<row r="%d">%s</row>' % (number, "".join(cells)))
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet'
        ' xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        '<sheetData>%s</sheetData></worksheet>' % "".join(body)
    )


def _package(rows):
    held = io.BytesIO()
    with zipfile.ZipFile(held, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("[Content_Types].xml", CONTENT_TYPES)
        archive.writestr("_rels/.rels", ROOT_RELS)
        archive.writestr("xl/workbook.xml", WORKBOOK)
        archive.writestr("xl/_rels/workbook.xml.rels", WORKBOOK_RELS)
        archive.writestr("xl/worksheets/sheet1.xml", _sheet(rows))
    return held.getvalue()


def _cells(sheet):
    read = []
    for row in re.findall(r"<row[^>]*>(.*?)</row>", sheet):
        read.append([_unescaped(text) for text in re.findall(r"<t>(.*?)</t>", row)])
    return read


def _stem(key):
    name = key.rsplit("/", 1)[-1]
    if name.lower().endswith(".csv"):
        return name[: -len(".csv")]
    return name


def handler(event, context):
    written = []
    for record in event["Records"]:
        bucket = record["s3"]["bucket"]["name"]
        key = urllib.parse.unquote_plus(record["s3"]["object"]["key"])
        source = CLIENT.get_object(Bucket=bucket, Key=key)["Body"].read().decode("utf-8")
        rows = [row for row in csv.reader(io.StringIO(source)) if row]
        stem = _stem(key)
        workbook_key = OUTPUT_PREFIX + stem + ".xlsx"
        package = _package(rows)
        CLIENT.put_object(
            Bucket=bucket,
            Key=workbook_key,
            Body=package,
            ContentType=WORKBOOK_CONTENT_TYPE,
        )
        served = CLIENT.get_object(Bucket=bucket, Key=workbook_key)["Body"].read()
        with zipfile.ZipFile(io.BytesIO(served)) as archive:
            parts = sorted(archive.namelist())
            sheet = archive.read("xl/worksheets/sheet1.xml").decode("utf-8")
        CLIENT.put_object(
            Bucket=bucket,
            Key=OUTPUT_PREFIX + stem + ".manifest.json",
            Body=json.dumps(
                {
                    "parts": parts,
                    "cells": _cells(sheet),
                    "writtenBytes": len(package),
                    "writtenSha256": hashlib.sha256(package).hexdigest(),
                    "bytes": len(served),
                    "sha256": hashlib.sha256(served).hexdigest(),
                }
            ).encode("utf-8"),
        )
        written.append(workbook_key)
    return {"written": written}
"#;

/// One row: the key the client writes, the bytes it writes there, the cells those bytes hold,
/// whether every rule of the configuration's filter admits that key, and which round of writes
/// it belongs to.
///
/// The cells are stated rather than parsed back out of `source`, so no reading of this suite's
/// own can agree with a handler that read the CSV wrongly.
struct Row {
    case: &'static str,
    key: &'static str,
    source: &'static str,
    cells: &'static [&'static [&'static str]],
    admitted: bool,
    /// `false` for a key written in the first round, `true` for one written only after the first
    /// round's conversions have been read back.
    later: bool,
}

/// The rows span the shape of the key, the content of the object and when it is written.
const ROWS: &[Row] = &[
    Row {
        case: "a flat key both rules admit",
        key: "raw/orders.csv",
        source: "order,total\nA-1,42\nA-2,7\n",
        cells: &[&["order", "total"], &["A-1", "42"], &["A-2", "7"]],
        admitted: true,
        later: false,
    },
    Row {
        case: "a key several prefixes deep, which the literal prefix rule admits",
        key: "raw/nested/deep.csv",
        source: "region\neu-west-1\n",
        cells: &[&["region"], &["eu-west-1"]],
        admitted: true,
        later: false,
    },
    Row {
        case: "fields holding XML metacharacters and the delimiter itself",
        key: "raw/escaped.csv",
        source: "label,note\n\"ampersand & angle <\",\"a, comma\"\n",
        cells: &[
            &["label", "note"],
            &["ampersand & angle <", "a, comma"],
        ],
        admitted: true,
        later: false,
    },
    Row {
        case: "the suffix spelled in upper case",
        key: "raw/upper.CSV",
        source: "order,total\nA-9,1\n",
        cells: &[],
        admitted: false,
        later: false,
    },
    Row {
        case: "a fresh key written after the first round was converted",
        key: "raw/second.csv",
        source: "a,b,c\n1,2,3\n4,5,6\n7,8,9\n",
        cells: &[
            &["a", "b", "c"],
            &["1", "2", "3"],
            &["4", "5", "6"],
            &["7", "8", "9"],
        ],
        admitted: true,
        later: true,
    },
];

impl Row {
    /// The stem the handler names its output after: the key's last path segment, without the
    /// `.csv` extension — read case-insensitively, exactly as the handler reads it, so the two
    /// agree for a key whose extension is spelled in another case.
    fn stem(&self) -> &str {
        let name = self.key.rsplit('/').next().unwrap_or(self.key);
        if name.to_ascii_lowercase().ends_with(FILTER_SUFFIX) {
            &name[..name.len() - FILTER_SUFFIX.len()]
        } else {
            name
        }
    }

    /// The package the handler owes for this row.
    fn workbook_key(&self) -> String {
        format!("{OUTPUT_PREFIX}{}.xlsx", self.stem())
    }

    /// The manifest the handler writes beside it.
    fn manifest_key(&self) -> String {
        format!("{OUTPUT_PREFIX}{}.manifest.json", self.stem())
    }

    /// The cells the row's own bytes hold, as the worksheet has to report them.
    fn expected_cells(&self) -> Value {
        Value::Array(
            self.cells
                .iter()
                .map(|row| {
                    Value::Array(
                        row.iter()
                            .map(|cell| Value::String((*cell).to_string()))
                            .collect(),
                    )
                })
                .collect(),
        )
    }
}

/// One read whose body is kept as BYTES, with the `Content-Type` it was served under: the one
/// request shape the shared harness has no need for, because every sibling reads text.
struct Served {
    status: u16,
    content_type: Option<String>,
    body: Bytes,
}

/// `GET /<bucket>/<key>` — `GetObject`, keeping the body verbatim.
async fn get_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Served {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}/{bucket}/{key}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let (parts, body) = response.into_parts();
    Served {
        status: parts.status.as_u16(),
        content_type: parts
            .headers
            .get(::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body,
    }
}

/// One AWS Lambda call over its `restJson1` wire.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, String) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `PUT /<bucket>?notification` with ONE Lambda configuration naming `function_arn` for
/// [`OBJECT_CREATED`], filtered by both key-name rules.
///
/// The elements are the ones S3's own model binds the Lambda list to
/// (`smithy_query(query="shape",shape="NotificationConfiguration")`:
/// `LambdaFunctionConfigurations` is bound as `CloudFunctionConfiguration`, whose ARN member is
/// bound as `CloudFunction`).
async fn arm_notification(router: &MultiServiceRouter, bucket: &str, function_arn: &str) {
    let body = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\"><CloudFunctionConfiguration>\
         <Id>convert-the-uploaded-csv</Id><CloudFunction>{function_arn}</CloudFunction>\
         <Event>{OBJECT_CREATED}</Event><Filter><S3Key>\
         <FilterRule><Name>prefix</Name><Value>{FILTER_PREFIX}</Value></FilterRule>\
         <FilterRule><Name>suffix</Name><Value>{FILTER_SUFFIX}</Value></FilterRule>\
         </S3Key></Filter></CloudFunctionConfiguration></NotificationConfiguration>"
    );
    let answer = s3(router, "PUT", &format!("/{bucket}?notification"), &body).await;
    assert_eq!(
        answer.status, 200,
        "setup: expected HTTP 200 from PutBucketNotificationConfiguration, got {} with {}",
        answer.status, answer.body
    );
}

/// The keys `bucket` holds under [`OUTPUT_PREFIX`] right now, read through `ListObjectsV2`.
async fn derived_keys(router: &MultiServiceRouter, case: &str, bucket: &str) -> BTreeSet<String> {
    let answer = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={OUTPUT_PREFIX}"),
        "",
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200 from ListObjectsV2({bucket:?}), got {} with {}",
        answer.status, answer.body
    );
    elements(&answer.body, "Key").into_iter().collect()
}

/// Look for the object at `key` until `GetObject` serves it, and answer what it served. The wait
/// is on the CONDITION; nothing asserts how long it took.
async fn awaited_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Option<Served> {
    let looks = WAIT.as_millis() / LOOK_INTERVAL.as_millis();
    for _ in 0..looks {
        let read = get_object(router, bucket, key).await;
        if read.status == 200 {
            return Some(read);
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    None
}

/// The stack this suite deploys ONCE: the execution role the handler's own Amazon S3 calls are
/// made as, and the function itself, whose inline source CloudFormation archives into its
/// deployment package. The grant Amazon S3 needs and the bucket's configuration are stated
/// through each service's own API below, the way a client wires a function it has deployed.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "HandlerRole": {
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
                    // The handler reads the notified object, writes the package and reads it
                    // back, all with temporary credentials for this role.
                    "Policies": [{
                        "PolicyName": "convert-the-uploaded-csv",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["s3:GetObject", "s3:PutObject", "logs:*"],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Handler": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": ["HandlerRole", "Arn"] },
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": { "ZipFile": CONVERTING_HANDLER },
                },
            },
        },
        "Outputs": {
            "FunctionArn": { "Value": { "Fn::GetAtt": ["Handler", "Arn"] } },
            "FunctionName": { "Value": { "Ref": "Handler" } },
        },
    })
    .to_string()
}

/// Poll `GetFunctionConfiguration` until Lambda first reports the function `Active` — "the
/// function is ready to be invoked" (`FunctionConfiguration$State`). The span is that service's
/// own, so nothing here sleeps a fixed span on its behalf.
async fn await_active_function(router: &MultiServiceRouter, name: &str) {
    let looks = WAIT.as_millis() / LOOK_INTERVAL.as_millis();
    for _ in 0..looks {
        let (_, reported) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await;
        let state = serde_json::from_str::<Value>(&reported)
            .ok()
            .and_then(|held| held.get("State").and_then(Value::as_str).map(str::to_string));
        if state.as_deref() == Some("Active") {
            return;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    panic!("setup: Lambda never reported {name} Active");
}

/// `PUT /<bucket>/<key>` — `PutObject`, which is accepted whatever the configuration does with
/// the event it produces.
async fn put_object(router: &MultiServiceRouter, row: &Row, bucket: &str) {
    let answer = s3(router, "PUT", &format!("/{bucket}/{}", row.key), row.source).await;
    assert_eq!(
        answer.status,
        200,
        "case {:?}: expected HTTP 200 from PutObject({:?}), got {} with {}",
        row.case,
        row.key,
        answer.status,
        answer.body
    );
}

/// Read back, and judge, the package and the manifest one admitted row owes.
async fn assert_converted(router: &MultiServiceRouter, bucket: &str, row: &Row) {
    let case = row.case;
    let workbook_key = row.workbook_key();
    let served = awaited_object(router, bucket, &workbook_key)
        .await
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the package the invoked handler owes at \
                 {workbook_key:?} for {:?}, got none",
                row.key
            )
        });

    assert!(
        served.body.starts_with(ZIP_MAGIC),
        "case {case:?}: expected the stored object to open as a package, got the leading bytes \
         {:?}",
        &served.body[..served.body.len().min(ZIP_MAGIC.len())]
    );
    assert_eq!(
        served.content_type.as_deref(),
        Some(WORKBOOK_CONTENT_TYPE),
        "case {case:?}: expected the media type the handler stamped the write with, got {:?}",
        served.content_type
    );

    let manifest_key = row.manifest_key();
    let manifest = awaited_object(router, bucket, &manifest_key)
        .await
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the handler's manifest at {manifest_key:?}, got none")
        });
    let reported: Value = serde_json::from_slice(&manifest.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the handler's manifest document, got {error} for {:?}",
            String::from_utf8_lossy(&manifest.body)
        )
    });

    // THE comparison, over three readings of the same bytes: the package the handler built, the
    // package Amazon S3 served it back, and the package this client reads — same length, same
    // digest. A package re-encoded or truncated when it was STORED fails the first pair; one
    // altered when it is READ fails the second; and neither failure is visible to a reading of
    // the package's parts, because such a package would still open and still carry them.
    for (member, expected) in [
        ("writtenBytes", served.body.len() as u64),
        ("bytes", served.body.len() as u64),
    ] {
        assert_eq!(
            reported.get(member).and_then(Value::as_u64),
            Some(expected),
            "case {case:?}: expected the manifest's {member} to be the length served \
             ({expected}), got {:?}",
            reported.get(member)
        );
    }
    let digest = hex::encode(Sha256::digest(&served.body));
    for member in ["writtenSha256", "sha256"] {
        assert_eq!(
            reported.get(member).and_then(Value::as_str),
            Some(digest.as_str()),
            "case {case:?}: expected the manifest's {member} to be the digest of the served \
             package ({digest}), got {:?}",
            reported.get(member)
        );
    }

    // And those bytes are a package a reader opens: the handler read its parts and its cells out
    // of what Amazon S3 served, so the rows of the source object survived the round trip.
    assert_eq!(
        reported.get("cells").cloned().unwrap_or(Value::Null),
        row.expected_cells(),
        "case {case:?}: expected the worksheet to hold the rows of {:?}, got {:?}",
        row.key,
        reported.get("cells")
    );
}

/// RULE: an admitted object event runs the configured function once per matching write, and the
/// binary package that function stores is served back byte for byte under the media type it was
/// written with — while a key no rule of the filter admits reaches the function not at all.
///
/// Driven on a sized thread; see [`driven`].
#[test]
fn an_armed_notification_stores_its_derived_package_byte_for_byte() {
    driven("s3-notification-derived-package", || {
        Box::pin(an_armed_notification_stores_its_derived_package_byte_for_byte_body())
    });
}

async fn an_armed_notification_stores_its_derived_package_byte_for_byte_body() {
    let router = build_router();
    let bucket = "notification-derived-package";
    create_bucket(&router, "setup", bucket).await;

    let stack = "notification-derived-package-stack";
    let body = template();
    let (status, created) = query(
        &router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected HTTP 200 from CreateStack, got {status} with {created}"
    );
    let (reached, described) = wait_for_stack_status(&router, stack, CREATE_COMPLETE).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the stack to reach {CREATE_COMPLETE}, got {described}"
    );
    let outputs = outputs_of(&described);
    let function_arn = outputs
        .get("FunctionArn")
        .cloned()
        .unwrap_or_else(|| panic!("setup: no FunctionArn output in {described}"));
    let function_name = outputs
        .get("FunctionName")
        .cloned()
        .unwrap_or_else(|| panic!("setup: no FunctionName output in {described}"));
    await_active_function(&router, &function_name).await;

    // The grant Amazon S3 reads before it records the configuration: "in the case of Lambda
    // destinations, Amazon S3 verifies that the Lambda function permissions grant Amazon S3
    // permission to invoke the function from the Amazon S3 bucket"
    // (`PutBucketNotificationConfiguration`'s own documentation).
    let (status, granted) = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{function_name}/policy"),
        Some(json!({
            "StatementId": "allow-this-bucket",
            "Action": INVOKE_ACTION,
            "Principal": S3_PRINCIPAL,
            "SourceArn": format!("arn:aws:s3:::{bucket}"),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: expected HTTP 201 from AddPermission, got {status} with {granted}"
    );

    arm_notification(&router, bucket, &function_arn).await;

    // ROUND ONE: every row written before any conversion is read, so the row the filter rejects
    // is already in the bucket when the admitted ones are judged.
    for row in ROWS.iter().filter(|row| !row.later) {
        put_object(&router, row, bucket).await;
    }
    for row in ROWS.iter().filter(|row| !row.later && row.admitted) {
        assert_converted(&router, bucket, row).await;
    }

    // ROUND TWO: a fresh key written only now. The configuration has already armed and already
    // delivered, so this is what tells a chain that keeps delivering from one that delivered once.
    for row in ROWS.iter().filter(|row| row.later) {
        put_object(&router, row, bucket).await;
        assert_converted(&router, bucket, row).await;
    }

    // And nothing else was ever derived, however long this keeps looking — read against a
    // pipeline every admitted row above has shown live and shown to have drained.
    let expected: BTreeSet<String> = ROWS
        .iter()
        .filter(|row| row.admitted)
        .flat_map(|row| [row.workbook_key(), row.manifest_key()])
        .collect();
    let looks = QUIET_WINDOW.as_millis() / LOOK_INTERVAL.as_millis();
    for _ in 0..looks {
        let held = derived_keys(&router, "the suffix spelled in upper case", bucket).await;
        assert_eq!(
            held, expected,
            "case \"the suffix spelled in upper case\": expected the bucket to hold exactly the \
             artifacts of the admitted keys, got {held:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}
