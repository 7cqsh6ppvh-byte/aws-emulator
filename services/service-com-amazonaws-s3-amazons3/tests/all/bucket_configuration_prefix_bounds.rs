// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the BYTE bounds on the key prefixes an id-addressed bucket
//! sub-resource configuration states.
//!
//! The rule under test: a prefix a bucket configuration document names is bounded in ENCODED
//! BYTES — an object-filter prefix by the bytes an object key name may carry, an export
//! destination prefix by the shorter bound published for the prefix reports are written
//! under — and a write naming a longer one is refused 400 with nothing recorded, so the
//! paired `Get*` still answers `NoSuchConfiguration` and the paired `List*` does not report
//! it.
//!
//! WHICH refusal the write answers is each family's own, the way the families already differ
//! on an id outside the id rule: the analytics and S3 Intelligent-Tiering sub-resources
//! report a filter prefix against the predicate (`InvalidPrefix`), the S3 Inventory
//! sub-resource names that predicate in a code of its own (`InvalidFilterPrefix`), the
//! metrics sub-resource reports its document members as the document failing to validate
//! against the published schema (`MalformedXML`), and a destination prefix is reported
//! against the destination element the sentence names
//! (`InvalidS3DestinationBucketPrefix`).
//!
//! The tables span what the rule generalises over rather than the one recorded call:
//!
//! * every family that states such a prefix, and both places a filter may state one — on its
//!   own and inside the conjunction, since it is the same predicate in both;
//! * the bound itself, from both sides: a prefix exactly AT it is recorded and read back, one
//!   byte past it is refused;
//! * how the prefix is spelled — one, two and four bytes per character — so the count is over
//!   BYTES and not over characters: a prefix well inside the bound counted in characters is
//!   past it counted in bytes;
//! * the two bounds against each other, so neither family's prefix is judged by the other's
//!   number.
//!
//! Every expectation — both bounds and every sentence — is written out in this file rather
//! than read from the crate, so a change to either has something to be wrong about.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{create_bucket, router, send, Answer};

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The bytes an object-FILTER prefix may carry.
///
/// A filter prefix is a prefix of an object key name, so what bounds it is what bounds a key:
/// "the name for a key is a sequence of Unicode characters whose UTF-8 encoding is at most
/// 1,024 bytes long" (Amazon S3 User Guide, *Creating object key names*) — the number the
/// refusal's own sentence states as well.
const FILTER_PREFIX_BYTES: usize = 1_024;

/// The bytes an export DESTINATION prefix may carry: the shorter bound S3's own refusal of a
/// longer one states, which is not the filter prefix's.
const DESTINATION_PREFIX_BYTES: usize = 512;

/// The code S3 refuses a filter `Prefix` with on the families that report a prefix against
/// the predicate.
const INVALID_PREFIX_CODE: &str = "InvalidPrefix";

/// The S3 Inventory family's own code for that same predicate: one rule, reported against the
/// same member, under the code each sub-resource publishes for it.
const INVALID_FILTER_PREFIX_CODE: &str = "InvalidFilterPrefix";

/// The sentence those refusals carry: the LIMIT, with nothing of the request in it.
const OVER_LONG_FILTER_PREFIX_MESSAGE: &str = "Filter Prefix cannot be longer than 1024 bytes.";

/// The code the families that report their document members as a schema failure answer with.
const MALFORMED_XML_CODE: &str = "MalformedXML";

/// The fixed sentence `MalformedXML` carries, however a document failed to validate.
const MALFORMED_XML_MESSAGE: &str =
    "The XML you provided was not well-formed or did not validate against our published schema";

/// The code an export destination `Prefix` past its bound is refused with.
const INVALID_DESTINATION_PREFIX_CODE: &str = "InvalidS3DestinationBucketPrefix";

/// The sentence that refusal carries: it names the element the prefix belongs to and states
/// the limit.
const OVER_LONG_DESTINATION_PREFIX_MESSAGE: &str =
    "S3BucketDestination Prefix cannot be longer than 512 bytes.";

/// The code a read of a configuration the bucket carries none of answers with.
const NO_SUCH_CONFIGURATION_CODE: &str = "NoSuchConfiguration";

/// The sentence that read carries.
const NO_SUCH_CONFIGURATION_MESSAGE: &str = "The specified configuration does not exist.";

/// The destination bucket every document below exports to, in the ARN form a bucket ARN
/// takes: `arn:aws:s3:::<name>`, carrying neither a Region nor an account id.
const DESTINATION_ARN: &str = "arn:aws:s3:::prefix-bound-destination";

/// The only value `StorageClassAnalysisSchemaVersion` takes
/// (`smithy_query(query="shape",shape="StorageClassAnalysisSchemaVersion")`).
const SCHEMA_VERSION: &str = "V_1";

/// The only value `AnalyticsS3ExportFileFormat` takes
/// (`smithy_query(query="shape",shape="AnalyticsS3ExportFileFormat")`).
const EXPORT_FORMAT: &str = "CSV";

/// A tag predicate, which is what a conjunction carries beside its prefix so that it names
/// the two predicates a logical AND applies to.
const TAG_PREDICATE: &str = "<Tag><Key>prefix-bound</Key><Value>row</Value></Tag>";

/// One place a family's filter may state a prefix: the case, and the filter element the
/// family's document carries for that prefix.
type FilterPlace = (&'static str, fn(&str) -> String);

/// One family whose configuration document states an object-filter prefix: the sub-resource
/// that addresses it, a document builder, the filter forms it admits, and the refusal it
/// answers a prefix past the bound with.
struct FilterFamily {
    case: &'static str,
    subresource: &'static str,
    /// A document for `id` carrying `filter` as its `Filter` element's content.
    document: fn(&str, &str) -> String,
    /// Each place this family's filter may state a prefix, as a builder over the prefix.
    filters: &'static [FilterPlace],
    code: &'static str,
    message: &'static str,
}

/// A `Prefix` predicate stated on the filter itself.
fn prefix_predicate(prefix: &str) -> String {
    format!("<Prefix>{prefix}</Prefix>")
}

/// The same predicate inside the conjunction, beside the tag that makes the conjunction one.
fn conjoined_prefix_predicate(prefix: &str) -> String {
    format!("<And><Prefix>{prefix}</Prefix>{TAG_PREDICATE}</And>")
}

/// Both places a filter that has a conjunction may state a prefix.
const PREFIX_AND_CONJUNCTION: &[FilterPlace] = &[
    ("the prefix predicate", prefix_predicate),
    ("the prefix inside the conjunction", conjoined_prefix_predicate),
];

/// The one place an S3 Inventory filter states a prefix: `InventoryFilter` declares `Prefix`
/// and nothing else (`smithy_query(query="shape",shape="InventoryFilter")`).
const PREFIX_ONLY: &[FilterPlace] = &[("the prefix predicate", prefix_predicate)];

fn analytics_document(id: &str, filter: &str) -> String {
    format!(
        "<AnalyticsConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><Filter>{filter}</Filter>\
         <StorageClassAnalysis></StorageClassAnalysis></AnalyticsConfiguration>"
    )
}

fn metrics_document(id: &str, filter: &str) -> String {
    format!(
        "<MetricsConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><Filter>{filter}</Filter>\
         </MetricsConfiguration>"
    )
}

fn intelligent_tiering_document(id: &str, filter: &str) -> String {
    format!(
        "<IntelligentTieringConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><Filter>{filter}\
         </Filter><Status>Enabled</Status><Tiering><Days>90</Days>\
         <AccessTier>ARCHIVE_ACCESS</AccessTier></Tiering></IntelligentTieringConfiguration>"
    )
}

fn inventory_document(id: &str, filter: &str) -> String {
    inventory_document_with(id, &format!("<Filter>{filter}</Filter>"), "")
}

/// A whole `InventoryConfiguration` for `id`, carrying `filter_element` and
/// `destination_prefix_element` (either may be empty, which leaves the member out).
fn inventory_document_with(
    id: &str,
    filter_element: &str,
    destination_prefix_element: &str,
) -> String {
    format!(
        "<InventoryConfiguration xmlns=\"{XMLNS}\"><Destination><S3BucketDestination>\
         <Bucket>{DESTINATION_ARN}</Bucket><Format>{EXPORT_FORMAT}</Format>\
         {destination_prefix_element}</S3BucketDestination></Destination>\
         <IsEnabled>true</IsEnabled>{filter_element}<Id>{id}</Id>\
         <IncludedObjectVersions>All</IncludedObjectVersions><Schedule><Frequency>Daily\
         </Frequency></Schedule></InventoryConfiguration>"
    )
}

/// A whole `AnalyticsConfiguration` for `id` exporting to [`DESTINATION_ARN`] under
/// `destination_prefix_element` (empty leaves the member out).
fn analytics_export_document(id: &str, destination_prefix_element: &str) -> String {
    format!(
        "<AnalyticsConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><StorageClassAnalysis>\
         <DataExport><OutputSchemaVersion>{SCHEMA_VERSION}</OutputSchemaVersion><Destination>\
         <S3BucketDestination><Format>{EXPORT_FORMAT}</Format><Bucket>{DESTINATION_ARN}</Bucket>\
         {destination_prefix_element}</S3BucketDestination></Destination></DataExport>\
         </StorageClassAnalysis></AnalyticsConfiguration>"
    )
}

/// The four families a bucket holds per-id configurations of, each with the refusal it
/// answers a filter prefix past the bound with.
const FILTER_FAMILIES: [FilterFamily; 4] = [
    FilterFamily {
        case: "analytics",
        subresource: "analytics",
        document: analytics_document,
        filters: PREFIX_AND_CONJUNCTION,
        code: INVALID_PREFIX_CODE,
        message: OVER_LONG_FILTER_PREFIX_MESSAGE,
    },
    FilterFamily {
        case: "S3 Intelligent-Tiering",
        subresource: "intelligent-tiering",
        document: intelligent_tiering_document,
        filters: PREFIX_AND_CONJUNCTION,
        code: INVALID_PREFIX_CODE,
        message: OVER_LONG_FILTER_PREFIX_MESSAGE,
    },
    FilterFamily {
        case: "metrics",
        subresource: "metrics",
        document: metrics_document,
        filters: PREFIX_AND_CONJUNCTION,
        code: MALFORMED_XML_CODE,
        message: MALFORMED_XML_MESSAGE,
    },
    FilterFamily {
        case: "S3 Inventory",
        subresource: "inventory",
        document: inventory_document,
        filters: PREFIX_ONLY,
        code: INVALID_FILTER_PREFIX_CODE,
        message: OVER_LONG_FILTER_PREFIX_MESSAGE,
    },
];

/// One prefix to judge against a bound: the case, the prefix itself and whether a write
/// naming it is recorded.
struct PrefixCase {
    case: String,
    prefix: String,
    recorded: bool,
}

/// One row of [`prefix_cases`]: the case, the prefix and whether it is recorded.
type PrefixRow = (&'static str, String, bool);

/// Prefixes spanning `bound` from both sides and spelled at one, two and four bytes per
/// character, so what is counted is BYTES: the multi-byte rows are far inside the bound
/// counted in characters and past it counted in bytes.
fn prefix_cases(bound: usize) -> Vec<PrefixCase> {
    let rows: [PrefixRow; 6] = [
        ("one-byte characters, at the bound", "a".repeat(bound), true),
        (
            "two-byte characters, at the bound",
            "é".repeat(bound / 2),
            true,
        ),
        (
            "four-byte characters, at the bound",
            "😀".repeat(bound / 4),
            true,
        ),
        (
            "one-byte characters, one byte past the bound",
            "a".repeat(bound + 1),
            false,
        ),
        (
            "two-byte characters, two bytes past the bound",
            "é".repeat(bound / 2 + 1),
            false,
        ),
        (
            "four-byte characters, four bytes past the bound",
            "😀".repeat(bound / 4 + 1),
            false,
        ),
    ];
    rows.into_iter()
        .map(|(case, prefix, recorded)| PrefixCase {
            case: case.to_string(),
            prefix,
            recorded,
        })
        .collect()
}

/// `PUT /<bucket>?<subresource>&id=<id>` with `payload`.
async fn put_configuration(
    router: &MultiServiceRouter,
    subresource: &str,
    bucket: &str,
    id: &str,
    payload: &str,
) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket}?{subresource}&id={id}"),
        &[],
        payload,
    )
    .await
}

/// `GET /<bucket>?<subresource>&id=<id>` — the family's own `Get*`.
async fn get_configuration(
    router: &MultiServiceRouter,
    subresource: &str,
    bucket: &str,
    id: &str,
) -> Answer {
    send(
        router,
        "GET",
        &format!("/{bucket}?{subresource}&id={id}"),
        &[],
        "",
    )
    .await
}

/// The ids the family's own `List*` reports for `bucket`.
async fn listed_ids(router: &MultiServiceRouter, subresource: &str, bucket: &str) -> Vec<String> {
    let listed = send(router, "GET", &format!("/{bucket}?{subresource}"), &[], "").await;
    assert!(
        (200..300).contains(&listed.status),
        "case {subresource:?}: the listing must be served, got {} ({})",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    listed.elements("Id")
}

/// A bucket this emulator holds, created through `CreateBucket`.
async fn bucket(router: &MultiServiceRouter, name: &str) {
    let created = create_bucket(router, name, None, None).await;
    assert!(
        (200..300).contains(&created.status),
        "case setup: the bucket {name:?} must be created first, got {} ({})",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// Assert that a REFUSED write recorded nothing: the paired read answers
/// `NoSuchConfiguration` and the paired listing does not report the id.
async fn nothing_was_recorded(
    router: &MultiServiceRouter,
    subresource: &str,
    bucket: &str,
    id: &str,
    case: &str,
) {
    let read = get_configuration(router, subresource, bucket, id).await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: the refused configuration must not be readable, got {} ({})",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    assert_eq!(
        read.error_code(),
        NO_SUCH_CONFIGURATION_CODE,
        "case {case:?}: expected {NO_SUCH_CONFIGURATION_CODE}, got {}",
        read.error_code()
    );
    assert_eq!(
        read.error_message(),
        NO_SUCH_CONFIGURATION_MESSAGE,
        "case {case:?}: expected {NO_SUCH_CONFIGURATION_MESSAGE:?}, got {:?}",
        read.error_message()
    );
    let listed = listed_ids(router, subresource, bucket).await;
    assert!(
        !listed.contains(&id.to_string()),
        "case {case:?}: the refused configuration must not be listed, got {listed:?}"
    );
}

/// RULE: a filter prefix past the bytes an object key name may carry is refused before
/// anything is written, with the code and sentence the addressed family publishes; a prefix
/// AT the bound is recorded, whatever it is spelled in.
#[tokio::test]
async fn an_over_long_filter_prefix_is_refused_and_nothing_is_recorded() {
    let router = router();

    for family in &FILTER_FAMILIES {
        let name = format!("filter-prefix-bound-{}", family.subresource);
        bucket(&router, &name).await;

        for (place, filter_of) in family.filters {
            for (index, row) in prefix_cases(FILTER_PREFIX_BYTES).into_iter().enumerate() {
                let case = format!("{} / {place} / {}", family.case, row.case);
                let id = format!("{}-{index}", place.replace(' ', "-"));
                let document = (family.document)(&id, &filter_of(&row.prefix));
                let answer =
                    put_configuration(&router, family.subresource, &name, &id, &document).await;

                if row.recorded {
                    assert!(
                        (200..300).contains(&answer.status),
                        "case {case:?}: a prefix of {} bytes is at the bound and must be \
                         recorded, got {} ({})",
                        row.prefix.len(),
                        answer.status,
                        String::from_utf8_lossy(&answer.body)
                    );
                    let read = get_configuration(&router, family.subresource, &name, &id).await;
                    assert_eq!(
                        read.status, 200,
                        "case {case:?}: the recorded configuration must read back, got {} ({})",
                        read.status,
                        String::from_utf8_lossy(&read.body)
                    );
                    assert_eq!(
                        read.element("Prefix").as_deref(),
                        Some(row.prefix.as_str()),
                        "case {case:?}: the read must report the prefix the put named"
                    );
                    let listed = listed_ids(&router, family.subresource, &name).await;
                    assert!(
                        listed.contains(&id),
                        "case {case:?}: the recorded configuration must be listed, got {listed:?}"
                    );
                    continue;
                }

                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: a prefix of {} bytes over {} characters is past the bound \
                     and must be refused, got {} ({})",
                    row.prefix.len(),
                    row.prefix.chars().count(),
                    answer.status,
                    String::from_utf8_lossy(&answer.body)
                );
                assert_eq!(
                    answer.error_code(),
                    family.code,
                    "case {case:?}: expected {}, got {}",
                    family.code,
                    answer.error_code()
                );
                assert_eq!(
                    answer.error_message(),
                    family.message,
                    "case {case:?}: expected {:?}, got {:?}",
                    family.message,
                    answer.error_message()
                );
                nothing_was_recorded(&router, family.subresource, &name, &id, &case).await;
            }
        }
    }
}

/// One family whose configuration document states an export DESTINATION prefix.
struct DestinationFamily {
    case: &'static str,
    subresource: &'static str,
    /// A document for `id` carrying `destination_prefix_element` inside its
    /// `S3BucketDestination`.
    document: fn(&str, &str) -> String,
}

/// An S3 Inventory document whose destination carries `prefix_element` and no filter.
fn inventory_destination_document(id: &str, prefix_element: &str) -> String {
    inventory_document_with(id, "", prefix_element)
}

/// The two families that publish an export destination under a prefix of its own.
const DESTINATION_FAMILIES: [DestinationFamily; 2] = [
    DestinationFamily {
        case: "S3 Inventory",
        subresource: "inventory",
        document: inventory_destination_document,
    },
    DestinationFamily {
        case: "analytics",
        subresource: "analytics",
        document: analytics_export_document,
    },
];

/// RULE: an export destination prefix past the bytes such a prefix may carry is refused
/// before anything is written, reported against that element; a prefix AT its (shorter) bound
/// is recorded, whatever it is spelled in — so neither prefix is judged by the other's bound.
#[tokio::test]
async fn an_over_long_destination_prefix_is_refused_and_nothing_is_recorded() {
    let router = router();

    for family in &DESTINATION_FAMILIES {
        let name = format!("destination-prefix-bound-{}", family.subresource);
        bucket(&router, &name).await;

        let mut rows = prefix_cases(DESTINATION_PREFIX_BYTES);
        // The FILTER prefix's bound is twice this one, so a destination prefix of that many
        // bytes is past this one: the two bounds are not one number.
        rows.push(PrefixCase {
            case: "one-byte characters, at the filter prefix's own bound".to_string(),
            prefix: "a".repeat(FILTER_PREFIX_BYTES),
            recorded: false,
        });

        for (index, row) in rows.into_iter().enumerate() {
            let case = format!("{} / {}", family.case, row.case);
            let id = format!("destination-prefix-{index}");
            let document =
                (family.document)(&id, &format!("<Prefix>{}</Prefix>", row.prefix));
            let answer =
                put_configuration(&router, family.subresource, &name, &id, &document).await;

            if row.recorded {
                assert!(
                    (200..300).contains(&answer.status),
                    "case {case:?}: a destination prefix of {} bytes is at the bound and must \
                     be recorded, got {} ({})",
                    row.prefix.len(),
                    answer.status,
                    String::from_utf8_lossy(&answer.body)
                );
                let read = get_configuration(&router, family.subresource, &name, &id).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: the recorded configuration must read back, got {} ({})",
                    read.status,
                    String::from_utf8_lossy(&read.body)
                );
                assert_eq!(
                    read.element("Prefix").as_deref(),
                    Some(row.prefix.as_str()),
                    "case {case:?}: the read must report the destination prefix the put named"
                );
                continue;
            }

            assert_eq!(
                answer.status, 400,
                "case {case:?}: a destination prefix of {} bytes over {} characters is past \
                 the bound and must be refused, got {} ({})",
                row.prefix.len(),
                row.prefix.chars().count(),
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            assert_eq!(
                answer.error_code(),
                INVALID_DESTINATION_PREFIX_CODE,
                "case {case:?}: expected {INVALID_DESTINATION_PREFIX_CODE}, got {}",
                answer.error_code()
            );
            assert_eq!(
                answer.error_message(),
                OVER_LONG_DESTINATION_PREFIX_MESSAGE,
                "case {case:?}: expected {OVER_LONG_DESTINATION_PREFIX_MESSAGE:?}, got {:?}",
                answer.error_message()
            );
            nothing_was_recorded(&router, family.subresource, &name, &id, &case).await;
        }
    }
}

/// The sentence S3 refuses a configuration id spelled with a character the id character class
/// does not hold with, on the families that report an id against the id itself: it QUOTES the
/// pattern the id has to match and echoes nothing of the value.
const INVALID_CONFIG_ID_PATTERN_MESSAGE: &str =
    r"Config Id does not match the pattern ^[a-zA-Z0-9\-_.]+$";

/// The code those families answer an id outside the id rule with.
const INVALID_CONFIG_ID_CODE: &str = "InvalidConfigId";

/// RULE: a configuration id is spelled in ONE published character class — letters, digits,
/// periods, dashes and underscores — whichever family it addresses; a put naming a character
/// outside it is refused 400 with nothing recorded, each family reporting it the way it
/// reports every other id-rule break.
///
/// The rows are the characters a caller is most likely to reach for and each family's own
/// refusal; an id spelled across the WHOLE class is recorded, which is what keeps the refusal
/// about the character class rather than about ids generally.
#[tokio::test]
async fn an_id_outside_the_published_character_class_is_refused_and_nothing_is_recorded() {
    let router = router();

    // Each family's (code, message) for an id outside the class: the two sub-resources that
    // report an id against the id itself quote the pattern, and the two that report their
    // document members as a schema failure answer that instead.
    let refusals: [(&str, &str); 4] = [
        (INVALID_CONFIG_ID_CODE, INVALID_CONFIG_ID_PATTERN_MESSAGE),
        (INVALID_CONFIG_ID_CODE, INVALID_CONFIG_ID_PATTERN_MESSAGE),
        (MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE),
        (MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE),
    ];

    for (family, (code, message)) in FILTER_FAMILIES.iter().zip(refusals) {
        let name = format!("configuration-id-class-{}", family.subresource);
        bucket(&router, &name).await;

        // Every character the class DOES hold, in one id: recorded, so the refusals below are
        // about the characters outside it.
        let inside = "aZ09-_.";
        let accepted = put_configuration(
            &router,
            family.subresource,
            &name,
            inside,
            &(family.document)(inside, &prefix_predicate("logs/")),
        )
        .await;
        assert!(
            (200..300).contains(&accepted.status),
            "case {:?}: an id spelled across the whole class must be recorded, got {} ({})",
            family.case,
            accepted.status,
            String::from_utf8_lossy(&accepted.body)
        );

        for (outside_case, id) in [
            ("a slash", "reports/daily"),
            ("a colon", "arn:reports"),
            ("an exclamation mark", "daily!reports"),
            ("a tilde", "report~2024"),
            ("an asterisk", "report*s"),
            ("a comma", "daily,weekly"),
        ] {
            let case = format!("{} / {outside_case}", family.case);
            let refused = put_configuration(
                &router,
                family.subresource,
                &name,
                id,
                &(family.document)(id, &prefix_predicate("logs/")),
            )
            .await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400, got {} ({})",
                refused.status,
                String::from_utf8_lossy(&refused.body)
            );
            assert_eq!(
                refused.error_code(),
                code,
                "case {case:?}: expected {code}, got {}",
                refused.error_code()
            );
            assert_eq!(
                refused.error_message(),
                message,
                "case {case:?}: expected {message:?}, got {:?}",
                refused.error_message()
            );
            let listed = listed_ids(&router, family.subresource, &name).await;
            assert_eq!(
                listed,
                vec![inside.to_string()],
                "case {case:?}: only the accepted id may be listed, got {listed:?}"
            );
        }
    }
}
