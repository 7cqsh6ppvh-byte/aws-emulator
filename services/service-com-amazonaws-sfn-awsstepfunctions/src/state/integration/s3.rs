// SPDX-License-Identifier: CC0-1.0

//! Amazon S3's own wire facts, which this crate reaches for a reason none of the
//! OPTIMIZED family's services are reached for.
//!
//! S3 publishes no optimized integration, so no `Task` state's `Resource` names it that
//! way: it is reached as the DATASET a `Map` state's `ItemReader` names, as the place its
//! `ResultWriter` writes, and through the AWS SDK integration family's own token. Its
//! entry is therefore kept out of [`APIS`] — the table the optimized family is looked up
//! in — and lives here with the REST bindings of the operations those readers and writes
//! make, so the one concern sits in one file.

use super::*;

/// Amazon S3, for the calls this crate makes to it: the DATASET a `Map` state's
/// `ItemReader` names ([`super::item_reader`]), the result objects its `ResultWriter`
/// writes ([`super::result_writer`]), and a `Task` state whose `Resource` names one of
/// its operations through the AWS SDK integration family.
///
/// Deliberately NOT one of [`APIS`], which is where the OPTIMIZED family's services are
/// looked up: S3 publishes no optimized integration, so `arn:aws:states:::s3:<action>`
/// names no `Task` state's work — it is how a `Map` state's `ItemReader` and
/// `ResultWriter` name their dataset. [`read`] reaches these facts for the AWS SDK
/// family's own token (`aws-sdk:s3:<action>`) through [`AWS_SDK_APIS`], and reports an
/// optimized `Resource` as work nothing was run for, exactly as before.
///
/// `services/service-com-amazonaws-s3-amazons3/smithy-model/
/// com-amazonaws-s3-amazons3.json`: restXml, sigv4Name `s3`, endpointPrefix `s3`,
/// sdkId `S3`, arnNamespace `s3`.
pub(super) static S3_API: Api = Api {
    namespace: S3_NAMESPACE,
    action_prefix: None,
    signing_name: S3_NAMESPACE,
    endpoint_prefix: S3_NAMESPACE,
    wire: Wire::Rest(S3_REST),
    sdk_id: "S3",
    error_prefix: "S3",
    // The AWS SDK names the service `S3`, which its own `S3` client carries.
    sdk_error_prefix: "S3",
    // The client class `AmazonS3Client`, whose base exception is `AmazonS3Exception`.
    sdk_client: "AmazonS3",
    sdk_exception: "AmazonS3Exception",
    access_denied_status: TARGET_FORBIDDEN_STATUS,
    access_denied_code: super::COMMON_ACCESS_DENIED_CODE,
    lowercases_refused_action: false,
    // `GetObject`'s input: `Bucket`, `Key`; `ListObjectsV2`'s: `Bucket`, `Prefix`.
    member_case: MemberCase::Pascal,
    query_compatible: false,
    models_errors: true,
};

/// S3's ARN namespace, its signing name and its endpoint prefix, which are the same
/// label.
pub(super) const S3_NAMESPACE: &str = "s3";

/// The REST bindings of the S3 operations this crate calls: the ones a dataset read
/// and a dataset write make, and the ones a `Task` state's AWS SDK integration names.
///
/// `smithy_query(query="operation",operation="ListObjectsV2,GetObject,PutObject,
/// HeadBucket,DeleteObject,HeadObject,CopyObject",model_path="services/
/// service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json")`:
///
/// * `ListObjectsV2` is `http` GET `/{Bucket}?list-type=2` with `Bucket` an `httpLabel`
///   and `Prefix`, `ContinuationToken`, `Delimiter`, `StartAfter` and `MaxKeys`
///   `httpQuery` members; its output binds NO member to the body, so the body is that
///   output's own document — which this protocol carries as XML, rooted in the element
///   the output shape names (`output_traits.xmlName` `ListBucketResult`) — beside the
///   one `RequestCharged` header.
/// * `GetObject` is GET `/{Bucket}/{Key+}?x-id=GetObject` with `Bucket` and the GREEDY
///   `Key` as `httpLabel`s and `VersionId` an `httpQuery` member; its output binds
///   `Body` as its `httpPayload` and every other member to a header.
/// * `PutObject` is PUT `/{Bucket}/{Key+}?x-id=PutObject` over the same two labels, with
///   `Body` as the request's own `httpPayload` and `ETag` bound to the answer's `ETag`
///   header.
/// * `HeadBucket` is HEAD `/{Bucket}` over the one label, every member of its output
///   bound to a header.
/// * `ListBuckets` is GET `/?x-id=ListBuckets` with `Prefix`, `ContinuationToken`,
///   `BucketRegion` and `MaxBuckets` `httpQuery` members and no label at all; its output
///   binds no member to the body either, so the body is that output's own document
///   (`output_traits.xmlName` `ListAllMyBucketsResult`), whose `Buckets` list is WRAPPED:
///   its entries sit under the element its own member names
///   (`smithy_query(query="shape",shape="Buckets")`: `member.xmlName` `Bucket`).
/// * `DeleteObject` is DELETE `/{Bucket}/{Key+}?x-id=DeleteObject` over the two labels,
///   with `VersionId` an `httpQuery` member, `MFA`, `BypassGovernanceRetention`,
///   `IfMatch` and the rest `httpHeader`s, and every member of its output bound to a
///   header.
/// * `HeadObject` is HEAD `/{Bucket}/{Key+}` over the two labels, with `VersionId` and
///   `PartNumber` `httpQuery` members and `Range`, `IfMatch`, `ChecksumMode` and the
///   rest `httpHeader`s; every member of its output is bound to a header — "The response
///   is identical to the GET response except that there is no response body".
/// * `CopyObject` is PUT `/{Bucket}/{Key+}?x-id=CopyObject` over the two labels, with
///   the required `CopySource`, the two directives, the metadata headers and the storage
///   class `httpHeader`s; its output binds `CopyObjectResult` as the `httpPayload` this
///   protocol carries as an XML document, and every other member to a header.
///
/// A member of an answer the model types as a number, a flag, an instant or a flattened
/// list is reported as that value rather than as the text its header or its element
/// carried ([`super::ANSWER_KINDS`]).
pub(super) const S3_REST: &[Rest] = &[
    Rest {
        operation: LIST_OBJECTS_OPERATION,
        method: "GET",
        uri: "/{Bucket}?list-type=2",
        request_body: Body::Empty,
        headers: &[],
        query: &[
            ("Prefix", "prefix"),
            ("ContinuationToken", "continuation-token"),
            ("Delimiter", "delimiter"),
            ("StartAfter", "start-after"),
            ("MaxKeys", "max-keys"),
        ],
        // The listing binds no output member to its body, so the body IS that output's
        // own document and its elements are the operation's output members. Both of its
        // list members are `xmlFlattened`, so the document wraps neither and each is
        // reported as the list it is by its own kind instead.
        response_body: Body::XmlDocument { lists: &[] },
        response_status: "",
        response_headers: &[("RequestCharged", "x-amz-request-charged")],
    },
    Rest {
        operation: GET_OBJECT_OPERATION,
        method: "GET",
        uri: "/{Bucket}/{Key+}?x-id=GetObject",
        request_body: Body::Empty,
        headers: &[],
        query: &[("VersionId", "versionId")],
        response_body: Body::Text(DATASET_BODY),
        response_status: "",
        // The output members a read's answer carries beside the object's bytes
        // ([`S3_OBJECT_METADATA_HEADERS`]).
        response_headers: S3_OBJECT_METADATA_HEADERS,
    },
    Rest {
        operation: PUT_OBJECT_OPERATION,
        method: "PUT",
        uri: "/{Bucket}/{Key+}?x-id=PutObject",
        // The object's own bytes are the request's body: the operation binds `Body` as
        // its `httpPayload`, so what the write carries under that member IS the object.
        request_body: Body::Member(DATASET_BODY),
        headers: &[],
        query: &[],
        // A write answers no document at all — every member of its output is a header —
        // so the one the caller of a write reads is the entity tag the answer carried.
        response_body: Body::Empty,
        response_status: "",
        response_headers: &[("ETag", "ETag")],
    },
    Rest {
        operation: HEAD_BUCKET_OPERATION,
        method: "HEAD",
        uri: "/{Bucket}",
        // `Bucket` is the path, and `ExpectedBucketOwner` the one other input member,
        // is a header: a HEAD of a bucket sends no body at all.
        request_body: Body::Empty,
        headers: &[("ExpectedBucketOwner", "x-amz-expected-bucket-owner")],
        query: &[],
        // A HEAD carries no body: every member of this operation's output is a header,
        // so the answer's headers ARE its output.
        response_body: Body::Empty,
        response_status: "",
        response_headers: &[
            ("BucketArn", "x-amz-bucket-arn"),
            ("BucketRegion", "x-amz-bucket-region"),
            ("BucketLocationName", "x-amz-bucket-location-name"),
            ("BucketLocationType", "x-amz-bucket-location-type"),
            ("AccessPointAlias", "x-amz-access-point-alias"),
        ],
    },
    Rest {
        operation: LIST_BUCKETS_OPERATION,
        method: "GET",
        uri: "/?x-id=ListBuckets",
        // Every input member of the listing of an account's buckets is a query
        // parameter: it addresses no bucket, so it sends no body and carries no label.
        request_body: Body::Empty,
        headers: &[],
        query: &[
            ("Prefix", "prefix"),
            ("ContinuationToken", "continuation-token"),
            ("BucketRegion", "bucket-region"),
            ("MaxBuckets", "max-buckets"),
        ],
        // The body IS this output's own document, as the object listing's is; its
        // `Buckets` list is WRAPPED, so its entries are read out of the element its own
        // member names.
        response_body: Body::XmlDocument {
            lists: &[("Buckets", "Bucket")],
        },
        response_status: "",
        response_headers: &[],
    },
    Rest {
        operation: DELETE_OBJECT_OPERATION,
        method: "DELETE",
        uri: "/{Bucket}/{Key+}?x-id=DeleteObject",
        // Both labels are in the path and every other input member is a header or a
        // query parameter, so a delete sends no body.
        request_body: Body::Empty,
        headers: &[
            ("MFA", "x-amz-mfa"),
            ("RequestPayer", "x-amz-request-payer"),
            (
                "BypassGovernanceRetention",
                "x-amz-bypass-governance-retention",
            ),
            ("ExpectedBucketOwner", "x-amz-expected-bucket-owner"),
            ("IfMatch", "If-Match"),
        ],
        query: &[("VersionId", "versionId")],
        // A delete answers no body either: its output is the headers its answer
        // carried, exactly as a write's is.
        response_body: Body::Empty,
        response_status: "",
        response_headers: &[
            ("VersionId", "x-amz-version-id"),
            ("RequestCharged", "x-amz-request-charged"),
            ("DeleteMarker", "x-amz-delete-marker"),
        ],
    },
    Rest {
        operation: HEAD_OBJECT_OPERATION,
        method: "HEAD",
        uri: "/{Bucket}/{Key+}",
        // Both labels are in the path and every other input member is a header or a
        // query parameter, so a HEAD of an object sends no body either.
        request_body: Body::Empty,
        headers: &[
            ("Range", "Range"),
            ("IfMatch", "If-Match"),
            ("IfNoneMatch", "If-None-Match"),
            ("RequestPayer", "x-amz-request-payer"),
            ("ExpectedBucketOwner", "x-amz-expected-bucket-owner"),
            ("ChecksumMode", "x-amz-checksum-mode"),
        ],
        query: &[("VersionId", "versionId"), ("PartNumber", "partNumber")],
        // Every member of this operation's output is a header, so the answer's headers
        // ARE its output — the same members a read reports beside the object's bytes.
        response_body: Body::Empty,
        response_status: "",
        response_headers: S3_OBJECT_METADATA_HEADERS,
    },
    Rest {
        operation: COPY_OBJECT_OPERATION,
        method: "PUT",
        uri: "/{Bucket}/{Key+}?x-id=CopyObject",
        // Every input member of a copy is a label or a header: the object the copy is
        // made FROM is named by `x-amz-copy-source` rather than carried in a body.
        request_body: Body::Empty,
        headers: &[
            ("CopySource", "x-amz-copy-source"),
            ("CopySourceIfMatch", "x-amz-copy-source-if-match"),
            ("CopySourceIfNoneMatch", "x-amz-copy-source-if-none-match"),
            ("MetadataDirective", "x-amz-metadata-directive"),
            ("TaggingDirective", "x-amz-tagging-directive"),
            ("Tagging", "x-amz-tagging"),
            ("StorageClass", "x-amz-storage-class"),
            ("ACL", "x-amz-acl"),
            ("CacheControl", "Cache-Control"),
            ("ContentDisposition", "Content-Disposition"),
            ("ContentEncoding", "Content-Encoding"),
            ("ContentLanguage", "Content-Language"),
            ("ContentType", "Content-Type"),
            ("WebsiteRedirectLocation", "x-amz-website-redirect-location"),
            ("ExpectedBucketOwner", "x-amz-expected-bucket-owner"),
            (
                "ExpectedSourceBucketOwner",
                "x-amz-source-expected-bucket-owner",
            ),
        ],
        query: &[],
        // The one output member a copy binds to its body is `CopyObjectResult`, which
        // this protocol carries as the XML document that body is; the structure holds no
        // list member, so there is no wrapper to read entries out of.
        response_body: Body::XmlMember {
            member: COPY_OBJECT_RESULT_MEMBER,
            // Nothing is read from an ANSWER's namespace, and no request of this
            // operation carries an XML body at all.
            namespace: "",
            lists: &[],
        },
        response_status: "",
        response_headers: &[
            ("Expiration", "x-amz-expiration"),
            ("CopySourceVersionId", "x-amz-copy-source-version-id"),
            ("VersionId", "x-amz-version-id"),
            ("ServerSideEncryption", "x-amz-server-side-encryption"),
            ("RequestCharged", "x-amz-request-charged"),
        ],
    },
];

/// The output member a copy's answer carries as its body: "Container for all response
/// elements" (`CopyObjectOutput$CopyObjectResult`).
const COPY_OBJECT_RESULT_MEMBER: &str = "CopyObjectResult";

/// The output members the two reads of ONE OBJECT's metadata carry, each under the field
/// its own binding names.
///
/// `HeadObject`'s output is `GetObject`'s "except that there is no response body", so
/// both answers carry the same members bound the same way: they are stated once and read
/// for each. A member the model types as a number, a flag or an instant is reported as
/// that value rather than as the text its header carried ([`super::ANSWER_KINDS`]), so
/// what the result reports is the answer's own member whatever its type.
///
/// The one output member of these two no entry names is `Metadata`, which the model binds
/// to a PREFIX of header fields (`httpPrefixHeaders`) rather than to one field: this
/// table states one field per member, and a member no field names is left to the answer's
/// own headers rather than read out of a prefix this binding does not describe.
const S3_OBJECT_METADATA_HEADERS: &[(&str, &str)] = &[
    ("ETag", "ETag"),
    ("ContentLength", "Content-Length"),
    ("ContentType", "Content-Type"),
    ("ContentRange", "Content-Range"),
    ("ContentDisposition", "Content-Disposition"),
    ("ContentEncoding", "Content-Encoding"),
    ("ContentLanguage", "Content-Language"),
    ("CacheControl", "Cache-Control"),
    ("Expires", "Expires"),
    ("LastModified", "Last-Modified"),
    ("VersionId", "x-amz-version-id"),
    ("AcceptRanges", "accept-ranges"),
    ("StorageClass", "x-amz-storage-class"),
    ("Expiration", "x-amz-expiration"),
    ("Restore", "x-amz-restore"),
    ("ArchiveStatus", "x-amz-archive-status"),
    ("MissingMeta", "x-amz-missing-meta"),
    ("PartsCount", "x-amz-mp-parts-count"),
    ("TagCount", "x-amz-tagging-count"),
    ("DeleteMarker", "x-amz-delete-marker"),
    ("WebsiteRedirectLocation", "x-amz-website-redirect-location"),
    ("ServerSideEncryption", "x-amz-server-side-encryption"),
    (
        "BucketKeyEnabled",
        "x-amz-server-side-encryption-bucket-key-enabled",
    ),
    ("ReplicationStatus", "x-amz-replication-status"),
    ("ObjectLockMode", "x-amz-object-lock-mode"),
    (
        "ObjectLockRetainUntilDate",
        "x-amz-object-lock-retain-until-date",
    ),
    ("ObjectLockLegalHoldStatus", "x-amz-object-lock-legal-hold"),
    ("RequestCharged", "x-amz-request-charged"),
];

/// The binding a DATASET read's own listing is made with, which is the one operation this
/// crate's two callers read differently.
///
/// A `Map` state's `ItemReader` reads the listing's DOCUMENT itself — it walks the entries
/// and the continuation token out of it ([`super::super::item_reader`]) — so its answer
/// comes back as that document's TEXT, under the member a dataset call reports a body in.
/// A `Task` state's call on the same operation reports the operation's own output members
/// instead ([`S3_REST`]), which is what the AWS SDK integration answers. Every other
/// dataset call is bound exactly as that task's call is.
const S3_DATASET_REST: &[Rest] = &[Rest {
    operation: LIST_OBJECTS_OPERATION,
    method: "GET",
    uri: "/{Bucket}?list-type=2",
    request_body: Body::Empty,
    headers: &[],
    query: &[
        ("Prefix", "prefix"),
        ("ContinuationToken", "continuation-token"),
        ("MaxKeys", "max-keys"),
    ],
    response_body: Body::Text(DATASET_BODY),
    response_status: "",
    response_headers: &[],
}];

/// The DATASET binding of `operation` ([`S3_DATASET_REST`]); `None` for an operation a
/// dataset call makes exactly as a `Task` state's own call does.
pub(super) fn dataset_rest(operation: &str) -> Option<&'static Rest> {
    S3_DATASET_REST
        .iter()
        .find(|rest| rest.operation == operation)
}
