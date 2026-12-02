// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the members a READ of this service materialises: the ones CloudWatch
//! Logs always reports for a resource, whatever the write that created it happened to carry.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass.
//!
//! The rule under test: a read reports every member the service materialises for the resource
//! it projects — a collection member as the EMPTY collection where the resource has none, the
//! value the service fills in for a member the write omitted, and the resource's associated
//! state — rather than only the members the write named. Three families of it:
//!
//! * `DescribeQueryDefinitions` always carries `logGroupNames` and `parameters` on every
//!   entry;
//! * a resource policy always carries the revision it is at, counted from its first accepted
//!   write, through `PutResourcePolicy` and `DescribeResourcePolicies` alike;
//! * a stored transformer carries the values `PutTransformer` fills in — a `csv` processor's
//!   delimiter and text qualifier, a `parseToOCSF` processor's mapping release and a
//!   `dateTimeConverter` processor's overwrite switch — and a log group carries the KMS key
//!   `AssociateKmsKey` associated with it.
//!
//! The tables span what the rule generalises over (a collection absent / empty / one entry /
//! several, a defaulted member omitted / stated / stated at its bound, the schema versions the
//! model's enum names, the forms a log group is named by, and the writes a policy has
//! accepted); any single resource an issue happens to mention is one row.

use serde_json::{json, Value};

use crate::harness::{Logs, REGION};

/// The code the operations under test declare for a parameter they refuse.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The code a resource-policy write answers when the revision it presents has been
/// superseded.
const CONFLICT: &str = "OperationAbortedException";

/// The array a reported collection member carries, asserted to be present: the member is
/// materialised, so an absent one is the defect under test rather than a missing value.
fn array(case: &str, value: &Value, member: &str) -> Vec<Value> {
    value
        .get(member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: {member} must be reported, got {value}"))
        .clone()
}

/// One string member of a reported structure, or `None` when it is absent.
fn member(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// One row of the query-definition table: what the put names of each collection member.
struct DefinitionRow {
    /// What this row varies, named in every assertion.
    case: &'static str,
    name: &'static str,
    /// `None` for a put that names no `logGroupNames` at all, `Some(&[])` for one that names
    /// the empty list.
    log_groups: Option<&'static [&'static str]>,
    /// `None` for a put that names no `parameters` at all, `Some(&[])` for one that names the
    /// empty list.
    parameters: Option<&'static [&'static str]>,
}

/// The definitions the table saves: each collection absent, empty, with one entry and with
/// several, in both members and in combination.
fn definition_rows() -> Vec<DefinitionRow> {
    vec![
        DefinitionRow {
            case: "neither collection named",
            name: "bare",
            log_groups: None,
            parameters: None,
        },
        DefinitionRow {
            case: "both collections named empty",
            name: "empty-lists",
            log_groups: Some(&[]),
            parameters: Some(&[]),
        },
        DefinitionRow {
            case: "one log group, no parameters",
            name: "one-group",
            log_groups: Some(&["/aws/emulator/one"]),
            parameters: None,
        },
        DefinitionRow {
            case: "no log groups, one parameter",
            name: "one-parameter",
            log_groups: None,
            parameters: Some(&["since"]),
        },
        DefinitionRow {
            case: "several of each",
            name: "several",
            log_groups: Some(&["/aws/emulator/a", "/aws/emulator/b"]),
            parameters: Some(&["since", "until", "level"]),
        },
    ]
}

impl DefinitionRow {
    /// The `PutQueryDefinition` body this row saves.
    fn put_body(&self) -> Value {
        let mut body = json!({
            "name": self.name,
            "queryString": "fields @timestamp, @message | limit 20",
        });
        if let Some(groups) = self.log_groups {
            body["logGroupNames"] = json!(groups);
        }
        if let Some(parameters) = self.parameters {
            body["parameters"] = Value::Array(
                parameters
                    .iter()
                    .map(|name| json!({"name": name}))
                    .collect(),
            );
        }
        body
    }

    /// The `logGroupNames` the read must report: the list the put named, and the empty list
    /// where it named none.
    fn expected_log_groups(&self) -> Vec<Value> {
        self.log_groups
            .unwrap_or_default()
            .iter()
            .map(|group| json!(group))
            .collect()
    }

    /// The `parameters` the read must report, on the same rule.
    fn expected_parameters(&self) -> Vec<Value> {
        self.parameters
            .unwrap_or_default()
            .iter()
            .map(|name| json!({"name": name}))
            .collect()
    }
}

/// Both collection members of a reported query definition are materialised on every entry,
/// whatever the put named — including on a page carrying several entries at once, and under a
/// name prefix that selects one.
#[tokio::test]
async fn a_reported_query_definition_always_carries_both_collection_members() {
    let logs = Logs::new();
    let rows = definition_rows();
    let mut saved: Vec<(&DefinitionRow, String)> = Vec::new();
    for row in &rows {
        let answer = logs.ok("PutQueryDefinition", &row.put_body()).await;
        let id = member(&answer, "queryDefinitionId")
            .unwrap_or_else(|| panic!("case {}: the put answers an id, got {answer}", row.case));
        saved.push((row, id));
    }

    // One page carrying every definition, so the rule holds for every entry of a page rather
    // than for a page of one.
    let page = logs.ok("DescribeQueryDefinitions", &json!({})).await;
    let reported = array("every definition", &page, "queryDefinitions");
    assert_eq!(
        reported.len(),
        rows.len(),
        "case every definition: the page reports every saved definition, got {page}"
    );
    for (row, id) in &saved {
        let found = reported
            .iter()
            .find(|found| member(found, "queryDefinitionId").as_deref() == Some(id.as_str()))
            .unwrap_or_else(|| panic!("case {}: the definition must be reported, got {page}", row.case));
        assert_eq!(
            array(row.case, found, "logGroupNames"),
            row.expected_log_groups(),
            "case {}: logGroupNames is materialised on every entry, got {found}",
            row.case
        );
        assert_eq!(
            array(row.case, found, "parameters"),
            row.expected_parameters(),
            "case {}: parameters is materialised on every entry, got {found}",
            row.case
        );
    }

    // The same projection through the filtered and the paged enumeration: the members are the
    // entry's, not the page's.
    for (row, id) in &saved {
        for selector in [
            json!({"queryDefinitionNamePrefix": row.name}),
            json!({"maxResults": 1, "queryDefinitionNamePrefix": row.name}),
        ] {
            let page = logs.ok("DescribeQueryDefinitions", &selector).await;
            let found = array(row.case, &page, "queryDefinitions")
                .into_iter()
                .find(|found| member(found, "queryDefinitionId").as_deref() == Some(id.as_str()))
                .unwrap_or_else(|| {
                    panic!("case {} by {selector}: the definition must be reported, got {page}", row.case)
                });
            assert_eq!(
                array(row.case, &found, "logGroupNames"),
                row.expected_log_groups(),
                "case {} by {selector}: logGroupNames is materialised, got {found}",
                row.case
            );
            assert_eq!(
                array(row.case, &found, "parameters"),
                row.expected_parameters(),
                "case {} by {selector}: parameters is materialised, got {found}",
                row.case
            );
        }
    }
}

/// A resource policy document, as `PutResourcePolicy$policyDocument` documents one.
fn policy_document(principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "Materialised",
            "Effect": "Allow",
            "Principal": {"Service": [principal]},
            "Action": ["logs:PutLogEvents"],
            "Resource": "*",
        }],
    })
    .to_string()
}

/// The `revisionId` a resource-scoped write answers.
fn revision_of(case: &str, answer: &Value) -> String {
    member(answer, "revisionId")
        .unwrap_or_else(|| panic!("case {case}: a resource-scoped write answers a revisionId, got {answer}"))
}

/// The revision a resource policy reports counts the accepted writes of THAT policy: the write
/// that creates one puts it at the first revision, each later one moves it on by one, and the
/// read reports the revision the policy is at.
#[tokio::test]
async fn a_resource_policy_reports_the_revision_its_own_writes_counted() {
    let logs = Logs::new();
    // Two log groups, so a revision counts one policy's writes rather than the account's: the
    // second policy starts at the same first revision as the first one did.
    let groups = ["/revisions/first", "/revisions/second"];
    for group in groups {
        logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
            .await;
    }

    // (case, how many accepted writes the policy has had) — a create, and updates on top of
    // it, so the reported revisions are the first few counter values in order.
    let principals = [
        "route53.amazonaws.com",
        "es.amazonaws.com",
        "delivery.logs.amazonaws.com",
        "appsync.amazonaws.com",
    ];
    for group in groups {
        let (_, arn) = logs.group_arns(group).await;
        let mut held: Option<String> = None;
        for (writes, principal) in principals.iter().enumerate() {
            let case = format!("{group} after {} write(s)", writes + 1);
            let mut body = json!({
                "policyName": "materialised",
                "policyDocument": policy_document(principal),
                "resourceArn": arn,
            });
            if let Some(current) = &held {
                body["expectedRevisionId"] = json!(current);
            }
            let answer = logs.ok("PutResourcePolicy", &body).await;
            let revision = revision_of(&case, &answer);
            assert_eq!(
                revision,
                (writes + 1).to_string(),
                "case {case}: the revision counts this policy's accepted writes, got {answer}"
            );
            // The policy the write reports carries the same revision as the response's own
            // member, so a client reading either sees one revision.
            let projected = answer
                .get("resourcePolicy")
                .cloned()
                .unwrap_or_else(|| panic!("case {case}: the write reports the policy, got {answer}"));
            assert_eq!(
                member(&projected, "revisionId").as_deref(),
                Some(revision.as_str()),
                "case {case}: the projected policy carries the revision it is at, got {projected}"
            );

            // The read reports the same revision, which is what a client presents on its next
            // write.
            let page = logs
                .ok(
                    "DescribeResourcePolicies",
                    &json!({"resourceArn": arn, "policyScope": "RESOURCE"}),
                )
                .await;
            let found = array(&case, &page, "resourcePolicies")
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("case {case}: the policy must be reported, got {page}"));
            assert_eq!(
                member(&found, "revisionId").as_deref(),
                Some(revision.as_str()),
                "case {case}: the read reports the revision the policy is at, got {found}"
            );

            // The revision the previous write issued has been superseded: presenting it is the
            // conflict the caller is to re-read and retry, which is what makes the counter an
            // ordering rather than a label.
            if let Some(stale) = &held {
                let mut retried = body.clone();
                retried["expectedRevisionId"] = json!(stale);
                assert_eq!(
                    logs.err("PutResourcePolicy", &retried).await,
                    CONFLICT,
                    "case {case}: the superseded revision {stale} is a conflict"
                );
            }
            held = Some(revision);
        }
    }
}

/// The `PutTransformer` body for one group and pipeline.
fn put_transformer(identifier: &str, config: &Value) -> Value {
    json!({"logGroupIdentifier": identifier, "transformerConfig": config})
}

/// One row of the transformer table: the pipeline a put names and the pipeline the read must
/// report once the service has filled in what the put omitted.
struct TransformerRow {
    /// What this row varies, named in every assertion.
    case: &'static str,
    group: &'static str,
    /// The pipeline the put names.
    put: Value,
    /// The pipeline the read must report.
    stored: Value,
}

/// The pipelines the table spans: each defaulted member omitted, stated, and stated at a bound
/// its own constraint admits, across the three processors whose stored form carries a value the
/// service fills in.
///
/// The members filled in, and the values they are filled with, are the ones the model documents
/// for them: `CSV$delimiter` ("If you omit this, the processor looks for the comma `,`
/// character as the delimiter"), `CSV$quoteCharacter` ("If you omit this, the double quotation
/// mark `"` character is used"), `ParseToOCSF$mappingVersion` ("the version of the OCSF mapping
/// to use for parsing log data") for the schema version `ParseToOCSF$ocsfVersion` names (the
/// model's `OCSFVersion` enum, `V1.1` | `V1.5`), and the `overwriteIfExists` switch of a
/// `dateTimeConverter` ("If you omit this, the default is `false`").
fn transformer_rows() -> Vec<TransformerRow> {
    vec![
        TransformerRow {
            case: "a csv processor naming neither character",
            group: "/materialised/csv-defaults",
            put: json!([{"csv": {"columns": ["when", "what"]}}]),
            stored: json!([{
                "csv": {"columns": ["when", "what"], "delimiter": ",", "quoteCharacter": "\""},
            }]),
        },
        TransformerRow {
            case: "a csv processor naming only the delimiter",
            group: "/materialised/csv-delimiter",
            put: json!([{"csv": {"delimiter": "|"}}]),
            stored: json!([{"csv": {"delimiter": "|", "quoteCharacter": "\""}}]),
        },
        TransformerRow {
            case: "a csv processor naming only the text qualifier",
            group: "/materialised/csv-quote",
            put: json!([{"csv": {"quoteCharacter": "'"}}]),
            stored: json!([{"csv": {"delimiter": ",", "quoteCharacter": "'"}}]),
        },
        TransformerRow {
            // `Delimiter` is `@length 1..2`, so a two-character delimiter is at the member's
            // upper bound: a stated value is kept whatever its length.
            case: "a csv processor naming both, the delimiter at its longest",
            group: "/materialised/csv-both",
            put: json!([{"csv": {"delimiter": "\t|", "quoteCharacter": "`"}}]),
            stored: json!([{"csv": {"delimiter": "\t|", "quoteCharacter": "`"}}]),
        },
        TransformerRow {
            case: "a parseToOCSF processor at the later schema version",
            group: "/materialised/ocsf-v15",
            put: json!([{"parseToOCSF": {"eventSource": "CloudTrail", "ocsfVersion": "V1.5"}}]),
            stored: json!([{"parseToOCSF": {
                "eventSource": "CloudTrail", "ocsfVersion": "V1.5", "mappingVersion": "v1.5.0",
            }}]),
        },
        TransformerRow {
            case: "a parseToOCSF processor at the earlier schema version",
            group: "/materialised/ocsf-v11",
            put: json!([{"parseToOCSF": {"eventSource": "VPCFlow", "ocsfVersion": "V1.1"}}]),
            stored: json!([{"parseToOCSF": {
                "eventSource": "VPCFlow", "ocsfVersion": "V1.1", "mappingVersion": "v1.1.0",
            }}]),
        },
        TransformerRow {
            case: "a parseToOCSF processor naming its own mapping release",
            group: "/materialised/ocsf-stated",
            put: json!([{"parseToOCSF": {
                "eventSource": "AWSWAF", "ocsfVersion": "V1.1", "mappingVersion": "1.0",
            }}]),
            stored: json!([{"parseToOCSF": {
                "eventSource": "AWSWAF", "ocsfVersion": "V1.1", "mappingVersion": "1.0",
            }}]),
        },
        TransformerRow {
            case: "a dateTimeConverter naming no overwrite switch",
            group: "/materialised/datetime-default",
            put: json!([
                {"parseJSON": {}},
                {"dateTimeConverter": {
                    "source": "when", "target": "when_iso", "matchPatterns": ["yyyy-MM-dd"],
                }},
            ]),
            stored: json!([
                {"parseJSON": {}},
                {"dateTimeConverter": {
                    "source": "when", "target": "when_iso", "matchPatterns": ["yyyy-MM-dd"],
                    "overwriteIfExists": false,
                }},
            ]),
        },
        TransformerRow {
            case: "a dateTimeConverter naming the overwrite switch",
            group: "/materialised/datetime-stated",
            put: json!([
                {"parseJSON": {}},
                {"dateTimeConverter": {
                    "source": "when", "target": "when_iso", "matchPatterns": ["yyyy-MM-dd"],
                    "overwriteIfExists": true,
                }},
            ]),
            stored: json!([
                {"parseJSON": {}},
                {"dateTimeConverter": {
                    "source": "when", "target": "when_iso", "matchPatterns": ["yyyy-MM-dd"],
                    "overwriteIfExists": true,
                }},
            ]),
        },
    ]
}

/// A stored transformer carries the values the service filled in for the members the put
/// omitted, and reports them on every read — under either form the log group is named by.
#[tokio::test]
async fn a_stored_transformer_reports_the_values_the_service_filled_in() {
    let logs = Logs::new();
    for row in transformer_rows() {
        logs.ok("CreateLogGroup", &json!({"logGroupName": row.group}))
            .await;
        let (_, group_arn) = logs.group_arns(row.group).await;
        logs.ok("PutTransformer", &put_transformer(row.group, &row.put))
            .await;

        for identifier in [row.group, group_arn.as_str()] {
            let found = logs
                .ok("GetTransformer", &json!({"logGroupIdentifier": identifier}))
                .await;
            assert_eq!(
                found.get("transformerConfig"),
                Some(&row.stored),
                "case {} by {identifier}: the read reports the stored pipeline with the values \
                 the service filled in, got {found}",
                row.case
            );
            // The identifier is reported as the request named it, which is the member the
            // request carries.
            assert_eq!(
                member(&found, "logGroupIdentifier").as_deref(),
                Some(identifier),
                "case {} by {identifier}: the read echoes the identifier the request named, \
                 got {found}",
                row.case
            );
        }
    }
}

/// The members whose absence the model gives a meaning to but which the service does not store:
/// a read reports them exactly as absent as the put left them, so a client can tell a value it
/// stated from one it left to the service.
#[tokio::test]
async fn a_stored_transformer_keeps_the_members_the_service_does_not_fill_in() {
    let logs = Logs::new();
    const GROUP: &str = "/materialised/untouched";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    logs.ok(
        "PutTransformer",
        &put_transformer(
            GROUP,
            &json!([
                {"csv": {}},
                {"dateTimeConverter": {
                    "source": "when", "target": "when_iso", "matchPatterns": ["yyyy-MM-dd"],
                }},
                {"parseKeyValue": {}},
            ]),
        ),
    )
    .await;
    let found = logs
        .ok("GetTransformer", &json!({"logGroupIdentifier": GROUP}))
        .await;
    let config = array("untouched members", &found, "transformerConfig");

    // (the processor's position, its member, the member this put left to the service)
    let absent: [(usize, &str, &str); 7] = [
        (0, "csv", "columns"),
        (0, "csv", "source"),
        (0, "csv", "destination"),
        (1, "dateTimeConverter", "targetFormat"),
        (1, "dateTimeConverter", "sourceTimezone"),
        (1, "dateTimeConverter", "locale"),
        (2, "parseKeyValue", "fieldDelimiter"),
    ];
    for (at, processor, member) in absent {
        let stored = config
            .get(at)
            .and_then(|element| element.get(processor))
            .unwrap_or_else(|| panic!("case {processor}.{member}: the processor is reported, got {found}"));
        assert!(
            stored.get(member).is_none(),
            "case {processor}.{member}: a member the service does not fill in stays absent, \
             got {stored}"
        );
    }
}

/// The KMS key identifiers the association names: key ARNs, the form `kmsKeyId` documents
/// ("The Amazon Resource Name (ARN) of the KMS key to use when encrypting log data").
fn kms_key_ids() -> [String; 2] {
    [
        engine::emulator_arn("kms", REGION, "key/1234abcd-12ab-34cd-56ef-1234567890ab"),
        engine::emulator_arn("kms", REGION, "key/fedcba98-76fe-54dc-32ba-0987654321fe"),
    ]
}

/// A log group reports the KMS key associated with it, under every target form the association
/// names it by and every selection the read addresses it with — and reports none again once the
/// key is disassociated.
#[tokio::test]
async fn a_log_group_reports_the_kms_key_it_was_associated_with() {
    let logs = Logs::new();
    let keys = kms_key_ids();
    // Log group names spanning the forms `LogGroupName`'s pattern (`^[\.\-_/#A-Za-z0-9]+$`)
    // admits, including one carrying the `#` that pattern allows — a name whose ARN carries it
    // too, so the identifier the association names it by carries it.
    let groups = ["/materialised/kms-by-name", "materialised#kms-by-arn"];
    for group in groups {
        logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
            .await;
    }

    // (case, the association's target member, the key) — the two target forms the operation
    // documents for a log group: its name, and the ARN of the resource.
    let (by_name, by_arn) = (groups[0], groups[1]);
    let (_, arn_of_by_arn) = logs.group_arns(by_arn).await;
    let associations: [(&str, Value, &str); 2] = [
        (
            "by logGroupName",
            json!({"logGroupName": by_name, "kmsKeyId": keys[0]}),
            by_name,
        ),
        (
            "by resourceIdentifier naming the log group ARN",
            json!({"resourceIdentifier": arn_of_by_arn, "kmsKeyId": keys[1]}),
            by_arn,
        ),
    ];
    for (case, body, group) in &associations {
        logs.ok("AssociateKmsKey", body).await;
        let expected = member(body, "kmsKeyId")
            .unwrap_or_else(|| panic!("case {case}: the association names a key"));
        // Every selection that addresses the group directly reports its configuration, so the
        // key is the group's rather than one lookup's.
        for selector in [
            json!({"logGroupIdentifiers": [*group]}),
            json!({"logGroupNamePrefix": *group}),
        ] {
            let page = logs.ok("DescribeLogGroups", &selector).await;
            let found = array(case, &page, "logGroups")
                .into_iter()
                .find(|found| member(found, "logGroupName").as_deref() == Some(*group))
                .unwrap_or_else(|| panic!("case {case} by {selector}: the group is reported, got {page}"));
            assert_eq!(
                member(&found, "kmsKeyId").as_deref(),
                Some(expected.as_str()),
                "case {case} by {selector}: the group reports the key associated with it, got {found}"
            );
        }
    }

    // The association is the group's own: disassociating one leaves the other reporting its
    // key, and the group it took the key off reports none.
    logs.ok("DisassociateKmsKey", &json!({"logGroupName": by_name}))
        .await;
    let page = logs
        .ok("DescribeLogGroups", &json!({"logGroupIdentifiers": groups}))
        .await;
    for (group, expected) in [(by_name, None), (by_arn, Some(keys[1].as_str()))] {
        let found = array("after the disassociation", &page, "logGroups")
            .into_iter()
            .find(|found| member(found, "logGroupName").as_deref() == Some(group))
            .unwrap_or_else(|| panic!("case {group}: the group is reported, got {page}"));
        assert_eq!(
            member(&found, "kmsKeyId").as_deref(),
            expected,
            "case {group} after the disassociation: expected {expected:?}, got {found}"
        );
    }

    // A target this account does not hold is still refused, so the projection above reports an
    // association that really happened.
    assert_eq!(
        logs.err(
            "AssociateKmsKey",
            &json!({"logGroupName": "materialised/absent", "kmsKeyId": keys[0]}),
        )
        .await,
        "ResourceNotFoundException",
        "case an absent log group: there is nothing to associate a key with"
    );
    assert_eq!(
        logs.err(
            "AssociateKmsKey",
            &json!({"logGroupName": by_arn, "kmsKeyId": "not-a-key-arn"}),
        )
        .await,
        INVALID_PARAMETER,
        "case a kmsKeyId that is no key ARN: it names no key"
    );
}
