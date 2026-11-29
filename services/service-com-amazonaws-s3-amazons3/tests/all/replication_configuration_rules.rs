// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the RULES a submitted `ReplicationConfiguration` has to satisfy
//! before `PutBucketReplication` records it.
//!
//! Every assertion drives a real HTTP request through the router (the harness
//! [`super::bucket_lifecycle`] owns), so what is pinned is the wire behaviour — status, error
//! code, message — rather than any handler's internals. The configurations the operation
//! already refused (no rule at all, more than the published maximum, a `Role` or a
//! `Destination.Bucket` that is not an ARN, a V2 rule missing an element that schema requires,
//! two rules at one `Priority`, a destination objects could not be replicated into) are pinned
//! by [`super::bucket_replication`] and [`super::replication_rule_priorities`]; this suite is
//! about everything else the request alone decides.
//!
//! The rules under test, with their sources:
//!
//! * `Destination$Account` is the "destination bucket owner account ID", so a value stating
//!   nothing names no account and a value that is not the account the destination really
//!   belongs to states an ownership it does not have. An `AccessControlTranslation` without an
//!   `Account` at all is the related requirement ("`Account` … if you direct Amazon S3 to
//!   change replica ownership … by specifying the `AccessControlTranslation` property").
//! * A `Filter` conjunction is "a container for specifying rule filters"
//!   (`ReplicationRuleFilter$And`) whose `Prefix` is ONE member and whose `Tags` is the list,
//!   so a conjunction naming two prefixes asks for a selection it cannot express.
//! * The two SCHEMAS of a rule scope it two ways — the deprecated bare `Prefix` and the
//!   `Filter` of the later version ("if you don't specify the `Filter` element, Amazon S3
//!   assumes that the replication configuration is the earlier version, V1",
//!   `smithy_query(query="shape",shape="ReplicaModifications")`) — so a rule naming both is
//!   written in neither, and two rules of the EARLIER schema, which has no `Priority` to settle
//!   a conflict, may not cover overlapping prefixes.
//! * "A unique identifier for the rule. The maximum value is 255 characters"
//!   (`ReplicationRule$ID`): an identifier past that bound, or one outside the ASCII an
//!   identifier is written in, identifies no rule.
//! * "If your `Filter` includes a `Tag` element, including within a `Not` or `Or` element, the
//!   `DeleteMarkerReplication` `Status` must be set to Disabled, because Amazon S3 does not
//!   support replicating delete markers for tag-based rules"
//!   (`smithy_query(query="doc",shape="DeleteMarkerReplication")`), and a tag predicate matches
//!   one key to one value, so a predicate with no key selects nothing.
//! * S3 Replication Time Control "must be specified together with a `Metrics` block"
//!   (`Destination$ReplicationTime`) — the metrics measure the control, so their status has to
//!   agree with it and they carry the threshold it is measured against — and a
//!   `ReplicationTimeValue` has one published value: "Valid value: 15"
//!   (`ReplicationTimeValue$Minutes`).
//! * "By default, Amazon S3 doesn't replicate objects that are stored at rest using server-side
//!   encryption with KMS keys. To replicate Amazon Web Services KMS-encrypted objects, add the
//!   following: `SourceSelectionCriteria`, `SseKmsEncryptedObjects`, `Status`,
//!   `EncryptionConfiguration`, and `ReplicaKmsKeyID`" (`PutBucketReplication`'s own
//!   documentation): a rule that opts in needs the key its replicas are sealed under, and
//!   criteria that do not opt in — `ReplicaModifications` alone — need none.
//!
//! Every refusal is HTTP 400 and leaves the bucket's stored configuration exactly as it was,
//! which the second test here pins.

use service_com_amazonaws_s3_amazons3::state::{
    overlapping_prefixes_message, rule_id_length_message, AND_OPERATOR_ONE_PREFIX_MESSAGE,
    DELETE_MARKERS_WITH_TAG_FILTER_MESSAGE, EMPTY_TAG_KEY_MESSAGE, EVENT_THRESHOLD_REQUIRED_MESSAGE,
    FOREIGN_DESTINATION_OWNER_MESSAGE, INVALID_ARGUMENT_CODE, INVALID_DESTINATION_ACCOUNT_MESSAGE,
    INVALID_EVENT_THRESHOLD_MINUTES_MESSAGE, INVALID_REQUEST_CODE, INVALID_TIME_MINUTES_MESSAGE,
    MALFORMED_XML_CODE, MALFORMED_XML_MESSAGE, MAX_REPLICATION_DOCUMENT_DEPTH,
    MAX_REPLICATION_DOCUMENT_SIBLING_NAMES, MAX_RULE_ID_CHARS, METRICS_STATUS_MUST_MATCH_MESSAGE,
    MISSING_REPLICA_KEY_MESSAGE, NON_ASCII_RULE_ID_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::object_and_tagging_roundtrip::text;

/// The `Role` every configuration here names — "the Amazon Resource Name (ARN) of the Identity
/// and Access Management (IAM) role that Amazon S3 assumes when replicating objects"
/// (`ReplicationConfiguration$Role`).
const ROLE: &str = "arn:aws:iam::000000000000:role/s3-replication-role";

/// The destination every rule here replicates into, as `Destination$Bucket` takes it.
const DESTINATION: &str = "replication-rules-destination";

/// A KMS key ARN for the rows that name a replica key: this suite never reaches KMS, because
/// what is under test is which CONFIGURATIONS the operation records.
const REPLICA_KEY: &str =
    "arn:aws:kms:us-east-1:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// One `<Tag>` predicate, for the rows a tag-based filter is about.
const ONE_TAG: &str = "<Tag><Key>stage</Key><Value>live</Value></Tag>";

/// The `Status` of a rule that replicates, and of a container that is on.
const ENABLED: &str = "Enabled";

/// What a row expects of the put.
#[derive(Debug, Clone)]
enum Outcome {
    /// The configuration is one S3 records: HTTP 200 and an empty body.
    Stored,
    /// The configuration is refused: HTTP 400 with this code and this message.
    Refused {
        /// The `<Code>` of the error document.
        code: &'static str,
        /// The `<Message>` beside it.
        message: String,
    },
}

impl Outcome {
    /// A refusal under [`INVALID_REQUEST_CODE`] — a configuration S3 cannot carry out.
    fn invalid_request(message: &str) -> Self {
        Self::Refused {
            code: INVALID_REQUEST_CODE,
            message: message.to_string(),
        }
    }

    /// A refusal under [`INVALID_ARGUMENT_CODE`] — a member carrying a value that is not one
    /// for it.
    fn invalid_argument(message: &str) -> Self {
        Self::Refused {
            code: INVALID_ARGUMENT_CODE,
            message: message.to_string(),
        }
    }

    /// A refusal under [`MALFORMED_XML_CODE`] — a document the published schema does not
    /// admit, under that code's own fixed sentence.
    fn malformed_xml() -> Self {
        Self::Refused {
            code: MALFORMED_XML_CODE,
            message: MALFORMED_XML_MESSAGE.to_string(),
        }
    }
}

/// One `<Rule>` of a configuration, spelled member by member so a row can leave any of them
/// out.
#[derive(Debug, Clone, Default)]
struct Rule {
    /// `ReplicationRule$ID`.
    id: Option<String>,
    /// `ReplicationRule$Priority`.
    priority: Option<i32>,
    /// The deprecated bare `ReplicationRule$Prefix`, which is how the EARLIER schema scopes a
    /// rule.
    prefix: Option<String>,
    /// The `<Filter>` element, which is how the LATER schema scopes one.
    filter: Option<String>,
    /// The `<SourceSelectionCriteria>` element.
    criteria: Option<String>,
    /// The `<DeleteMarkerReplication>` element's `Status`.
    delete_markers: Option<String>,
    /// The members the `<Destination>` carries beside its bucket ARN.
    destination_members: String,
}

impl Rule {
    /// A rule of the LATER schema, carrying the `Priority` and the `DeleteMarkerReplication`
    /// that schema requires of every rule ("when you add the Filter element in the
    /// configuration, you must also add the following elements: DeleteMarkerReplication,
    /// Status, and Priority", `PutBucketReplication`'s own documentation) — so a row that is
    /// not about those two elements never trips over them.
    fn identified(id: &str) -> Self {
        Self {
            id: Some(id.to_string()),
            priority: Some(1),
            delete_markers: Some("Disabled".to_string()),
            ..Self::default()
        }
    }

    /// A rule of the EARLIER schema: the deprecated bare `Prefix`, and neither of those two
    /// elements.
    fn scoped_by_prefix(prefix: &str) -> Self {
        Self {
            prefix: Some(prefix.to_string()),
            ..Self::default()
        }
    }

    fn with_filter(mut self, filter: &str) -> Self {
        self.filter = Some(filter.to_string());
        self
    }

    fn with_prefix(mut self, prefix: &str) -> Self {
        self.prefix = Some(prefix.to_string());
        self
    }

    fn with_priority(mut self, priority: i32) -> Self {
        self.priority = Some(priority);
        self
    }

    fn with_criteria(mut self, criteria: &str) -> Self {
        self.criteria = Some(criteria.to_string());
        self
    }

    fn with_delete_markers(mut self, status: &str) -> Self {
        self.delete_markers = Some(status.to_string());
        self
    }

    fn with_destination_members(mut self, members: &str) -> Self {
        self.destination_members = members.to_string();
        self
    }

    /// The rule as XML, in the member order the shape declares.
    fn xml(&self) -> String {
        let mut body = String::from("<Rule>");
        if let Some(id) = &self.id {
            body.push_str(&format!("<ID>{id}</ID>"));
        }
        if let Some(priority) = self.priority {
            body.push_str(&format!("<Priority>{priority}</Priority>"));
        }
        if let Some(prefix) = &self.prefix {
            body.push_str(&format!("<Prefix>{prefix}</Prefix>"));
        }
        if let Some(filter) = &self.filter {
            body.push_str(filter);
        }
        body.push_str(&format!("<Status>{ENABLED}</Status>"));
        if let Some(criteria) = &self.criteria {
            body.push_str(criteria);
        }
        body.push_str(&format!(
            "<Destination><Bucket>arn:aws:s3:::{DESTINATION}</Bucket>{}</Destination>",
            self.destination_members
        ));
        if let Some(status) = &self.delete_markers {
            body.push_str(&format!(
                "<DeleteMarkerReplication><Status>{status}</Status></DeleteMarkerReplication>"
            ));
        }
        body.push_str("</Rule>");
        body
    }
}

/// One row: the rules a configuration carries and what the put must answer.
#[derive(Debug, Clone)]
struct Case {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The rules of the payload.
    rules: Vec<Rule>,
    /// What the put must answer.
    outcome: Outcome,
}

/// A `<ReplicationTime>` container of `status` and `time` (the `<Time>` element's children).
fn replication_time(status: &str, time: &str) -> String {
    format!("<ReplicationTime><Status>{status}</Status><Time>{time}</Time></ReplicationTime>")
}

/// A `<Metrics>` container of `status` and `threshold` (the `<EventThreshold>` element, or
/// nothing at all).
fn metrics(status: &str, threshold: &str) -> String {
    format!("<Metrics><Status>{status}</Status>{threshold}</Metrics>")
}

/// The `<SourceSelectionCriteria>` that opts in to the objects stored under SSE-KMS, or (for a
/// `status` of `Disabled`) states that it does not.
fn sse_kms_criteria(status: &str) -> String {
    format!(
        "<SourceSelectionCriteria><SseKmsEncryptedObjects><Status>{status}</Status>\
         </SseKmsEncryptedObjects></SourceSelectionCriteria>"
    )
}

/// The rows every configuration rule of this suite is read over.
///
/// They differ along what each rule generalises over: WHICH member carries the offending value
/// (`Account`, `ID`, `Prefix`, `Filter`, `ReplicationTime`, `Metrics`,
/// `SourceSelectionCriteria`), what the value is (absent, empty, outside the published space,
/// inside it), how many rules the configuration carries, and which schema each is written in —
/// with an accepted row beside every refused one, so no rule is pinned by refusals alone.
fn rows() -> Vec<Case> {
    let owner = ::engine::emulator_account_id();
    let threshold = "<EventThreshold><Minutes>15</Minutes></EventThreshold>";
    vec![
        Case {
            case: "a destination Account the document spelled empty",
            rules: vec![Rule::identified("empty-account")
                .with_destination_members("<Account></Account>")],
            outcome: Outcome::invalid_argument(INVALID_DESTINATION_ACCOUNT_MESSAGE),
        },
        Case {
            case: "a destination Account naming another account",
            rules: vec![Rule::identified("foreign-account")
                .with_destination_members("<Account>123456789012</Account>")],
            outcome: Outcome::invalid_argument(FOREIGN_DESTINATION_OWNER_MESSAGE),
        },
        Case {
            case: "a destination Account that is not digits at all",
            rules: vec![Rule::identified("worded-account")
                .with_destination_members("<Account>not-an-account</Account>")],
            outcome: Outcome::invalid_argument(FOREIGN_DESTINATION_OWNER_MESSAGE),
        },
        Case {
            case: "a destination Account naming the account that owns the bucket",
            rules: vec![Rule::identified("own-account")
                .with_destination_members(&format!("<Account>{owner}</Account>"))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "an owner override with no Account at all",
            rules: vec![Rule::identified("override-no-account").with_destination_members(
                "<AccessControlTranslation><Owner>Destination</Owner></AccessControlTranslation>",
            )],
            outcome: Outcome::invalid_request(
                "Account must be specified if the Owner in AccessControlTranslation has a value",
            ),
        },
        Case {
            case: "an owner override whose Account the document spelled empty",
            rules: vec![Rule::identified("override-empty-account").with_destination_members(
                "<Account></Account><AccessControlTranslation><Owner>Destination</Owner>\
                 </AccessControlTranslation>",
            )],
            outcome: Outcome::invalid_argument(INVALID_DESTINATION_ACCOUNT_MESSAGE),
        },
        Case {
            case: "an owner override beside the owning account",
            rules: vec![Rule::identified("override-own-account").with_destination_members(
                &format!(
                    "<Account>{owner}</Account><AccessControlTranslation><Owner>Destination\
                     </Owner></AccessControlTranslation>"
                ),
            )],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a filter conjunction naming two prefixes",
            rules: vec![Rule::identified("two-prefixes").with_filter(&format!(
                "<Filter><And><Prefix>logs/</Prefix><Prefix>data/</Prefix>{ONE_TAG}</And></Filter>"
            ))],
            outcome: Outcome::invalid_request(AND_OPERATOR_ONE_PREFIX_MESSAGE),
        },
        Case {
            case: "a filter conjunction naming one prefix and two tags",
            rules: vec![Rule::identified("one-prefix-two-tags").with_filter(&format!(
                "<Filter><And><Prefix>logs/</Prefix>{ONE_TAG}\
                 <Tag><Key>team</Key><Value>core</Value></Tag></And></Filter>"
            ))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a rule written in both schemas",
            rules: vec![Rule::identified("both-schemas")
                .with_prefix("logs/")
                .with_filter("<Filter><Prefix>logs/</Prefix></Filter>")],
            outcome: Outcome::malformed_xml(),
        },
        Case {
            case: "a rule ID carrying a character outside ASCII",
            rules: vec![Rule::identified("réplique")],
            outcome: Outcome::invalid_argument(NON_ASCII_RULE_ID_MESSAGE),
        },
        Case {
            case: "a rule ID written in another script",
            rules: vec![Rule::identified("規則")],
            outcome: Outcome::invalid_argument(NON_ASCII_RULE_ID_MESSAGE),
        },
        Case {
            case: "a rule ID of one character",
            rules: vec![Rule::identified("i")],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a rule ID exactly at the published bound",
            rules: vec![Rule::identified(&"i".repeat(MAX_RULE_ID_CHARS))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a rule ID one character past the published bound",
            rules: vec![Rule::identified(&"i".repeat(MAX_RULE_ID_CHARS + 1))],
            outcome: Outcome::invalid_argument(&rule_id_length_message()),
        },
        Case {
            case: "a tag filter asking for its delete markers to be replicated",
            rules: vec![Rule::identified("tag-markers")
                .with_filter(&format!("<Filter>{ONE_TAG}</Filter>"))
                .with_delete_markers(ENABLED)],
            outcome: Outcome::invalid_request(DELETE_MARKERS_WITH_TAG_FILTER_MESSAGE),
        },
        Case {
            case: "a conjunction carrying a tag, asking for its delete markers to be replicated",
            rules: vec![Rule::identified("and-tag-markers")
                .with_filter(&format!(
                    "<Filter><And><Prefix>logs/</Prefix>{ONE_TAG}</And></Filter>"
                ))
                .with_delete_markers(ENABLED)],
            outcome: Outcome::invalid_request(DELETE_MARKERS_WITH_TAG_FILTER_MESSAGE),
        },
        Case {
            case: "a tag filter whose delete markers stay where they are",
            rules: vec![
                Rule::identified("tag-no-markers").with_filter(&format!("<Filter>{ONE_TAG}</Filter>"))
            ],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a PREFIX filter asking for its delete markers to be replicated",
            rules: vec![Rule::identified("prefix-markers")
                .with_filter("<Filter><Prefix>logs/</Prefix></Filter>")
                .with_delete_markers(ENABLED)],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a tag predicate whose Key carries no characters",
            rules: vec![Rule::identified("empty-tag-key")
                .with_filter("<Filter><Tag><Key></Key><Value>live</Value></Tag></Filter>")],
            outcome: Outcome::invalid_request(EMPTY_TAG_KEY_MESSAGE),
        },
        Case {
            case: "two rules of the earlier schema whose prefixes overlap",
            rules: vec![
                Rule::scoped_by_prefix("logs/"),
                Rule::scoped_by_prefix("logs/app/"),
            ],
            outcome: Outcome::invalid_request(&overlapping_prefixes_message("logs/", "logs/app/")),
        },
        Case {
            case: "two rules of the earlier schema naming the same prefix",
            rules: vec![
                Rule::scoped_by_prefix("logs/"),
                Rule::scoped_by_prefix("logs/"),
            ],
            outcome: Outcome::invalid_request(&overlapping_prefixes_message("logs/", "logs/")),
        },
        Case {
            case: "a rule of the earlier schema covering the whole bucket beside a scoped one",
            rules: vec![Rule::scoped_by_prefix(""), Rule::scoped_by_prefix("logs/")],
            outcome: Outcome::invalid_request(&overlapping_prefixes_message("", "logs/")),
        },
        Case {
            case: "two rules of the earlier schema whose prefixes are disjoint",
            rules: vec![
                Rule::scoped_by_prefix("logs/"),
                Rule::scoped_by_prefix("data/"),
            ],
            outcome: Outcome::Stored,
        },
        Case {
            case: "two rules of the LATER schema whose filter prefixes overlap",
            rules: vec![
                Rule::identified("outer").with_filter("<Filter><Prefix>logs/</Prefix></Filter>"),
                Rule::identified("inner")
                    .with_priority(2)
                    .with_filter("<Filter><Prefix>logs/app/</Prefix></Filter>"),
            ],
            outcome: Outcome::Stored,
        },
        Case {
            case: "Replication Time Control beside metrics that are not enabled",
            rules: vec![Rule::identified("rtc-metrics-disabled").with_destination_members(
                &format!(
                    "{}{}",
                    replication_time(ENABLED, "<Minutes>15</Minutes>"),
                    metrics("Disabled", threshold)
                ),
            )],
            outcome: Outcome::invalid_argument(METRICS_STATUS_MUST_MATCH_MESSAGE),
        },
        Case {
            case: "Replication Time Control beside metrics naming no event threshold",
            rules: vec![Rule::identified("rtc-no-threshold").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, "<Minutes>15</Minutes>"),
                metrics(ENABLED, "")
            ))],
            outcome: Outcome::invalid_argument(EVENT_THRESHOLD_REQUIRED_MESSAGE),
        },
        Case {
            case: "Replication Time Control and metrics both enabled at the published value",
            rules: vec![Rule::identified("rtc-complete").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, "<Minutes>15</Minutes>"),
                metrics(ENABLED, threshold)
            ))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "a replication time of one minute past the published value",
            rules: vec![Rule::identified("rtc-sixteen").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, "<Minutes>16</Minutes>"),
                metrics(ENABLED, threshold)
            ))],
            outcome: Outcome::invalid_argument(INVALID_TIME_MINUTES_MESSAGE),
        },
        Case {
            case: "a replication time of one minute below the published value",
            rules: vec![Rule::identified("rtc-fourteen").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, "<Minutes>14</Minutes>"),
                metrics(ENABLED, threshold)
            ))],
            outcome: Outcome::invalid_argument(INVALID_TIME_MINUTES_MESSAGE),
        },
        Case {
            case: "a replication time of no minutes at all",
            rules: vec![Rule::identified("rtc-no-minutes").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, ""),
                metrics(ENABLED, threshold)
            ))],
            outcome: Outcome::malformed_xml(),
        },
        Case {
            case: "an event threshold of one minute past the published value",
            rules: vec![Rule::identified("threshold-sixteen").with_destination_members(&format!(
                "{}{}",
                replication_time(ENABLED, "<Minutes>15</Minutes>"),
                metrics(ENABLED, "<EventThreshold><Minutes>16</Minutes></EventThreshold>")
            ))],
            outcome: Outcome::invalid_argument(INVALID_EVENT_THRESHOLD_MINUTES_MESSAGE),
        },
        Case {
            case: "an event threshold of no minutes at all",
            rules: vec![Rule::identified("threshold-no-minutes").with_destination_members(
                &format!(
                    "{}{}",
                    replication_time(ENABLED, "<Minutes>15</Minutes>"),
                    metrics(ENABLED, "<EventThreshold></EventThreshold>")
                ),
            )],
            outcome: Outcome::malformed_xml(),
        },
        Case {
            case: "replication metrics on their own, with no time control to measure",
            rules: vec![Rule::identified("metrics-alone")
                .with_destination_members(&metrics(ENABLED, threshold))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "an opt-in to the SSE-KMS objects with no replica key",
            rules: vec![Rule::identified("kms-no-key").with_criteria(&sse_kms_criteria(ENABLED))],
            outcome: Outcome::invalid_request(MISSING_REPLICA_KEY_MESSAGE),
        },
        Case {
            case: "an opt-in to the SSE-KMS objects naming the replica key",
            rules: vec![Rule::identified("kms-with-key")
                .with_criteria(&sse_kms_criteria(ENABLED))
                .with_destination_members(&format!(
                    "<EncryptionConfiguration><ReplicaKmsKeyID>{REPLICA_KEY}</ReplicaKmsKeyID>\
                     </EncryptionConfiguration>"
                ))],
            outcome: Outcome::Stored,
        },
        Case {
            case: "an opt-in to the SSE-KMS objects using the source multi-Region key",
            rules: vec![Rule::identified("kms-multi-region")
                .with_criteria(&sse_kms_criteria(ENABLED))
                .with_destination_members(
                    "<EncryptionConfiguration><UseSourceMultiRegionKey><Status>Enabled</Status>\
                     </UseSourceMultiRegionKey></EncryptionConfiguration>",
                )],
            outcome: Outcome::Stored,
        },
        Case {
            case: "criteria carrying only ReplicaModifications, which opt in to nothing",
            rules: vec![Rule::identified("replica-modifications").with_criteria(
                "<SourceSelectionCriteria><ReplicaModifications><Status>Enabled</Status>\
                 </ReplicaModifications></SourceSelectionCriteria>",
            )],
            outcome: Outcome::Stored,
        },
        Case {
            case: "criteria that do not opt in to the SSE-KMS objects",
            rules: vec![Rule::identified("kms-disabled").with_criteria(&sse_kms_criteria("Disabled"))],
            outcome: Outcome::Stored,
        },
    ]
}

/// The configuration payload for `rules`, spelled the way a client's XML writer spells it:
/// `ReplicationConfiguration$Rules` is `xmlFlattened` with `xmlName` `Rule`.
fn payload(rules: &[Rule]) -> String {
    let rules: String = rules.iter().map(Rule::xml).collect();
    format!("<ReplicationConfiguration><Role>{ROLE}</Role>{rules}</ReplicationConfiguration>")
}

/// `PUT /<bucket>?replication` — `PutBucketReplication`.
async fn put_replication(router: &MultiServiceRouter, bucket: &str, rules: &[Rule]) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket}?replication"),
        &[],
        &payload(rules),
    )
    .await
}

/// `GET /<bucket>?replication` — `GetBucketReplication`.
async fn get_replication(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?replication"), &[], "").await
}

/// A bucket with versioning enabled, which is the state a replication configuration requires
/// of both ends of a replication.
async fn versioned_bucket(router: &MultiServiceRouter, name: &str) {
    let created = send(router, "PUT", &format!("/{name}"), &[], "").await;
    assert_eq!(
        created.status, 200,
        "the bucket {name:?} must be created first, got {} with {:?}",
        created.status,
        text(&created)
    );
    let versioned = send(
        router,
        "PUT",
        &format!("/{name}?versioning"),
        &[],
        "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>",
    )
    .await;
    assert_eq!(
        versioned.status, 200,
        "versioning must be enabled on {name:?}, got {} with {:?}",
        versioned.status,
        text(&versioned)
    );
}

/// The message as the error document spells it: the XML writer escapes the apostrophes a
/// published sentence carries, so a body is searched for the escaped form.
fn escaped(message: &str) -> String {
    message.replace('\'', "&apos;")
}

#[tokio::test]
async fn every_configuration_rule_is_read_over_the_whole_class() {
    let router = router();
    versioned_bucket(&router, DESTINATION).await;
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let bucket = format!("replication-rules-source-{index}");
        versioned_bucket(&router, &bucket).await;
        let answer = put_replication(&router, &bucket, &row.rules).await;
        match &row.outcome {
            Outcome::Stored => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected the put to answer 200, got {} with {:?}",
                    answer.status,
                    text(&answer)
                );
                assert!(
                    answer.body.is_empty(),
                    "case {case:?}: a stored configuration answers an empty body, got {:?}",
                    text(&answer)
                );
                let read = get_replication(&router, &bucket).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: the stored configuration must read back, got {} with {:?}",
                    read.status,
                    text(&read)
                );
            }
            Outcome::Refused { code, message } => {
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: expected the put to answer 400, got {} with {:?}",
                    answer.status,
                    text(&answer)
                );
                assert_eq!(
                    answer.error_code(),
                    *code,
                    "case {case:?}: expected the code {code:?}, got {:?} ({:?})",
                    answer.error_code(),
                    text(&answer)
                );
                let body = text(&answer);
                assert!(
                    body.contains(&escaped(message)),
                    "case {case:?}: expected the message {message:?}, got {body:?}"
                );
                let read = get_replication(&router, &bucket).await;
                assert_eq!(
                    read.status, 404,
                    "case {case:?}: a refused put records nothing, got {} with {:?}",
                    read.status,
                    text(&read)
                );
            }
        }
    }
}

/// RULE: a refused configuration leaves the one the bucket already carries exactly as it was —
/// every rule above is decided before anything is written.
#[tokio::test]
async fn a_refused_configuration_leaves_the_stored_one_in_place() {
    let router = router();
    versioned_bucket(&router, DESTINATION).await;
    let bucket = "replication-rules-standing";
    versioned_bucket(&router, bucket).await;

    let standing = vec![Rule::identified("standing")
        .with_priority(7)
        .with_filter("<Filter><Prefix>kept/</Prefix></Filter>")];
    let applied = put_replication(&router, bucket, &standing).await;
    assert_eq!(
        applied.status, 200,
        "the standing configuration must be stored first, got {} with {:?}",
        applied.status,
        text(&applied)
    );
    let before = text(&get_replication(&router, bucket).await);

    for row in rows() {
        if matches!(row.outcome, Outcome::Stored) {
            continue;
        }
        let case = row.case;
        let refused = put_replication(&router, bucket, &row.rules).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the put to answer 400, got {} with {:?}",
            refused.status,
            text(&refused)
        );
        let after = text(&get_replication(&router, bucket).await);
        assert_eq!(
            after, before,
            "case {case:?}: a refused put must leave the stored configuration as it was"
        );
    }
}

/// RULE: criteria carrying only `ReplicaModifications` are a configuration S3 records, and
/// `GetBucketReplication` reports the container back member for member under the rule's id.
#[tokio::test]
async fn criteria_carrying_only_replica_modifications_read_back_member_for_member() {
    let router = router();
    versioned_bucket(&router, DESTINATION).await;
    let bucket = "replication-rules-replica-modifications";
    versioned_bucket(&router, bucket).await;

    let rules = vec![Rule::identified("replica-mods")
        .with_priority(3)
        .with_filter("<Filter><Prefix>docs/</Prefix></Filter>")
        .with_criteria(
            "<SourceSelectionCriteria><ReplicaModifications><Status>Enabled</Status>\
             </ReplicaModifications></SourceSelectionCriteria>",
        )];
    let stored = put_replication(&router, bucket, &rules).await;
    assert_eq!(
        stored.status, 200,
        "the configuration must be stored, got {} with {:?}",
        stored.status,
        text(&stored)
    );

    let read = get_replication(&router, bucket).await;
    assert_eq!(
        read.status, 200,
        "the stored configuration must read back, got {} with {:?}",
        read.status,
        text(&read)
    );
    let body = text(&read);
    for member in [
        "<ID>replica-mods</ID>",
        "<Priority>3</Priority>",
        "<Prefix>docs/</Prefix>",
        "<ReplicaModifications>",
        "<Status>Enabled</Status>",
    ] {
        assert!(
            body.contains(member),
            "expected the reported rule to carry {member:?}, got {body:?}"
        );
    }
}

/// RULE: the walk over the document is bounded in every factor a caller chooses — how deeply
/// its elements nest and how many distinct children one container of it has — and a document
/// past one of those ceilings is past the shape the published schema declares for this payload,
/// which does not validate.
///
/// The rows are read at each ceiling and one step past it, so the bound is pinned rather than
/// assumed: a document the schema admits is still stored.
#[tokio::test]
async fn a_document_past_the_bounds_of_the_walk_does_not_validate() {
    let router = router();
    versioned_bucket(&router, DESTINATION).await;
    let bucket = "replication-rules-document-bounds";
    versioned_bucket(&router, bucket).await;

    // The elements the ceilings are read over are ones the published schema does not declare,
    // which the codec reads by ignoring — so what each row varies is the DOCUMENT's shape and
    // nothing the configuration says.
    let nested = |depth: usize| -> String {
        let mut body = String::new();
        for level in 0..depth {
            body.push_str(&format!("<n{level}>"));
        }
        for level in (0..depth).rev() {
            body.push_str(&format!("</n{level}>"));
        }
        body
    };
    let siblings = |count: usize| -> String {
        (0..count).map(|index| format!("<s{index}/>")).collect()
    };

    // (case, the elements beside the rule, whether the document validates)
    let rows: [(&str, String, bool); 4] = [
        (
            "elements nested exactly as deep as the walk admits",
            // The rule itself is one level down, so the deepest the row may nest is the
            // ceiling less the root and that level.
            nested(MAX_REPLICATION_DOCUMENT_DEPTH - 2),
            true,
        ),
        (
            "elements nested one level past the walk",
            nested(MAX_REPLICATION_DOCUMENT_DEPTH + 1),
            false,
        ),
        (
            "a container naming as many distinct children as the walk admits",
            // The root already names `Role` and the `Rule`, so the row adds the rest of the
            // ceiling.
            siblings(MAX_REPLICATION_DOCUMENT_SIBLING_NAMES - 2),
            true,
        ),
        (
            "a container naming one distinct child more",
            siblings(MAX_REPLICATION_DOCUMENT_SIBLING_NAMES + 1),
            false,
        ),
    ];

    for (case, extra, validates) in rows {
        let rule = Rule::identified("bounded").xml();
        let payload = format!(
            "<ReplicationConfiguration><Role>{ROLE}</Role>{rule}{extra}\
             </ReplicationConfiguration>"
        );
        let answer = send(
            &router,
            "PUT",
            &format!("/{bucket}?replication"),
            &[],
            &payload,
        )
        .await;
        if validates {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the put to answer 200, got {} with {:?}",
                answer.status,
                text(&answer)
            );
            continue;
        }
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected the put to answer 400, got {} with {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            MALFORMED_XML_CODE,
            "case {case:?}: expected the code {MALFORMED_XML_CODE:?}, got {:?} ({:?})",
            answer.error_code(),
            text(&answer)
        );
        assert!(
            text(&answer).contains(MALFORMED_XML_MESSAGE),
            "case {case:?}: expected the code's own published sentence, got {:?}",
            text(&answer)
        );
    }
}
