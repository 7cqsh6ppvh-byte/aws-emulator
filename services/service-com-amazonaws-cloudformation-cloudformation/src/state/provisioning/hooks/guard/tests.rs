// SPDX-License-Identifier: CC0-1.0

//! What a Guard Hook's rule set makes of a target: the verdict the evaluation produces, and the
//! document each kind of target is evaluated as.

use super::*;

/// A rule set of the shape a client writes for a Guard Hook: it selects the resources of one
/// type out of the document the operation deploys and requires each of them to carry one of the
/// two members Amazon SQS encrypts a queue with.
///
/// Source for the two members: `AWS::SQS::Queue`'s own properties — `KmsMasterKeyId` ("the ID
/// of an AWS managed customer master key") and `SqsManagedSseEnabled` ("enables server-side
/// queue encryption using SQS owned encryption keys").
const ENCRYPTION_RULES: &str = r"
let queues = Resources.*[ Type == 'AWS::SQS::Queue' ]

rule sqs_queue_must_be_encrypted when %queues !empty {
  %queues {
    Properties.KmsMasterKeyId exists or
    Properties.SqsManagedSseEnabled == true
  }
}
";

/// One template, as a client submits it: the resources it declares, in the spelling named.
fn template(resources: Value) -> Value {
    ::serde_json::json!({ "Resources": resources })
}

/// The rules are really EVALUATED: a target the rule set admits completes succeeded, one it
/// refuses completes FAILED carrying the rule that refused it, and a rule set that selects
/// nothing in the document admits it.
///
/// The rows differ along what the rule generalises over: which member satisfies the rule, the
/// spelling of that member's value, the type of the declared resource (so the rule selects
/// nothing), and how many resources the document declares.
#[test]
fn the_rule_set_decides_the_verdict() {
    struct Row {
        case: &'static str,
        data: Value,
        status: &'static str,
        names_the_rule: bool,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "a queue carrying a managed key",
            data: template(::serde_json::json!({
                "Q": { "Type": "AWS::SQS::Queue", "Properties": { "KmsMasterKeyId": "alias/aws/sqs" } },
            })),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
        Row {
            case: "a queue carrying the service-managed encryption flag",
            data: template(::serde_json::json!({
                "Q": { "Type": "AWS::SQS::Queue", "Properties": { "SqsManagedSseEnabled": true } },
            })),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
        Row {
            case: "the same flag spelled as a template may spell a scalar",
            data: template(::serde_json::json!({
                "Q": { "Type": "AWS::SQS::Queue", "Properties": { "SqsManagedSseEnabled": "true" } },
            })),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
        Row {
            case: "a queue whose flag is false",
            data: template(::serde_json::json!({
                "Q": { "Type": "AWS::SQS::Queue", "Properties": { "SqsManagedSseEnabled": false } },
            })),
            status: hook_status::COMPLETE_FAILED,
            names_the_rule: true,
        },
        Row {
            case: "an unencrypted queue",
            data: template(::serde_json::json!({
                "Q": { "Type": "AWS::SQS::Queue", "Properties": { "QueueName": "q" } },
            })),
            status: hook_status::COMPLETE_FAILED,
            names_the_rule: true,
        },
        Row {
            case: "a queue declaring no properties at all",
            data: template(::serde_json::json!({ "Q": { "Type": "AWS::SQS::Queue" } })),
            status: hook_status::COMPLETE_FAILED,
            names_the_rule: true,
        },
        Row {
            case: "one encrypted and one unencrypted queue",
            data: template(::serde_json::json!({
                "Ok": { "Type": "AWS::SQS::Queue", "Properties": { "SqsManagedSseEnabled": true } },
                "Bad": { "Type": "AWS::SQS::Queue", "Properties": { "QueueName": "q" } },
            })),
            status: hook_status::COMPLETE_FAILED,
            names_the_rule: true,
        },
        Row {
            case: "two encrypted queues",
            data: template(::serde_json::json!({
                "One": { "Type": "AWS::SQS::Queue", "Properties": { "SqsManagedSseEnabled": true } },
                "Two": { "Type": "AWS::SQS::Queue", "Properties": { "KmsMasterKeyId": "k" } },
            })),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
        Row {
            case: "a document the rule set selects nothing in",
            data: template(::serde_json::json!({
                "B": { "Type": "AWS::S3::Bucket", "Properties": {} },
            })),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
        Row {
            case: "a document with no resources section at all",
            data: ::serde_json::json!({ "Outputs": {} }),
            status: hook_status::COMPLETE_SUCCEEDED,
            names_the_rule: false,
        },
    ];
    for row in rows {
        let Row {
            case,
            data,
            status,
            names_the_rule,
        } = row;
        let verdict = evaluate(ENCRYPTION_RULES, &data);
        assert_eq!(
            verdict.status, status,
            "case {case:?}: expected {status}, got {:?} ({:?})",
            verdict.status, verdict.reason
        );
        assert_eq!(
            verdict
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("sqs_queue_must_be_encrypted")),
            names_the_rule,
            "case {case:?}: expected the refused rule to be named={names_the_rule}, got {:?}",
            verdict.reason
        );
    }
}

/// A refusal reports the evaluation's own message to the invocation RESULT and that message
/// inside CloudFormation's envelope for a failed Hook to the stack EVENT.
#[test]
fn a_refusal_reports_the_rules_the_evaluation_named() {
    let verdict = evaluate(
        ENCRYPTION_RULES,
        &template(::serde_json::json!({ "Q": { "Type": "AWS::SQS::Queue" } })),
    );
    assert_eq!(
        verdict.reason.as_deref(),
        Some(
            "Template failed validation, the following rule(s) failed: \
             sqs_queue_must_be_encrypted."
        ),
        "expected the evaluation's own message on the result, got {:?}",
        verdict.reason
    );
    assert_eq!(
        verdict.event_reason.as_deref(),
        Some(
            "Hook failed with message: Template failed validation, the following rule(s) \
             failed: sqs_queue_must_be_encrypted."
        ),
        "expected that message in the envelope on the event, got {:?}",
        verdict.event_reason
    );
}

/// A rule set this cannot EVALUATE is a Hook that FAILED, never one that passed: an evaluation
/// that did not happen produces no verdict about the target.
///
/// The rows differ along what about the text stops it: text that is no rule set at all, a rule
/// set truncated mid-rule, one nested past the bound, one that resolves more values than a step
/// may, one that spends the step budget, and one that reads a variable nothing binds.
#[test]
fn a_rule_set_that_cannot_be_evaluated_fails_the_hook() {
    // A document with many resources, for the rows about the bounds on the WORK.
    let wide: Value = template(Value::Object(
        (0..400)
            .map(|at| {
                (
                    format!("R{at}"),
                    ::serde_json::json!({ "Type": "AWS::SQS::Queue", "Properties": {} }),
                )
            })
            .collect(),
    ));
    let deep = format!(
        "rule nested {{\n{}Resources exists\n{}}}\n",
        "Resources { ".repeat(super::rules::MAX_NESTING + 2),
        "} ".repeat(super::rules::MAX_NESTING + 2),
    );
    // One rule per pass over every resource of the document, enough of them that the walk
    // cannot finish inside the budget.
    let expensive = format!(
        "{}\n{}",
        "let all = Resources.*[ Type == 'AWS::SQS::Queue' ]",
        (0..400)
            .map(|at| format!("rule r{at} {{ %all {{ Properties.X exists }} }}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let rows: Vec<(&str, String, &Value)> = vec![
        (
            "text that is no rule set at all",
            "this is not a rule set {{{".to_string(),
            &wide,
        ),
        (
            "a rule set truncated mid-rule",
            "rule half_a_rule when %queues !empty {".to_string(),
            &wide,
        ),
        (
            "text that opens a quote it never closes",
            "rule q { Resources.*[ Type == 'AWS::SQS::Queue ] exists }".to_string(),
            &wide,
        ),
        ("a rule set nested past the bound", deep, &wide),
        ("a rule set that spends the step budget", expensive, &wide),
        (
            "a rule set reading a variable nothing binds",
            "rule unbound { %nothing exists }".to_string(),
            &wide,
        ),
        (
            "a rule set stating a body with no clause",
            "rule empty_body { }".to_string(),
            &wide,
        ),
    ];
    for (case, rule_set, data) in rows {
        let verdict = evaluate(&rule_set, data);
        assert_eq!(
            verdict.status,
            hook_status::FAILED,
            "case {case:?}: expected HOOK_FAILED, got {:?} ({:?})",
            verdict.status,
            verdict.reason
        );
        assert!(
            !verdict.passed(),
            "case {case:?}: a Hook that evaluated nothing does not pass its target"
        );
        assert!(
            verdict
                .reason
                .as_deref()
                .is_some_and(|reason| !reason.is_empty()),
            "case {case:?}: expected the diagnostic of what stopped it, got {:?}",
            verdict.reason
        );
    }
    // A rule set that states no rule refuses nothing: the evaluation found nothing to report,
    // which is a target it admits rather than an evaluation that failed.
    let silent = evaluate("# nothing but a comment\n", &wide);
    assert_eq!(
        silent.status,
        hook_status::COMPLETE_SUCCEEDED,
        "case \"a rule set stating no rule\": expected the target admitted, got {:?} ({:?})",
        silent.status,
        silent.reason
    );
}

/// Every clause form the language reads, over one document: what each one says about it.
#[test]
fn every_clause_form_is_evaluated() {
    let data = ::serde_json::json!({
        "Resources": {
            "Bucket": {
                "Type": "AWS::S3::Bucket",
                "Properties": {
                    "BucketName": "data",
                    "Versioning": { "Status": "Enabled" },
                    "Tags": [{ "Key": "owner", "Value": "team" }],
                    "RetentionDays": 30,
                    "Empty": {},
                },
            },
        },
    });
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "a path that exists",
            "rule r { Resources.Bucket.Properties.BucketName exists }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a path that does not",
            "rule r { Resources.Bucket.Properties.Missing exists }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "not exists, on a path that does not",
            "rule r { Resources.Bucket.Properties.Missing not exists }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "an equality that holds",
            "rule r { Resources.Bucket.Properties.Versioning.Status == 'Enabled' }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "an equality that does not",
            "rule r { Resources.Bucket.Properties.Versioning.Status == 'Suspended' }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "an inequality",
            "rule r { Resources.Bucket.Properties.BucketName != 'logs' }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a numeric comparison that holds",
            "rule r { Resources.Bucket.Properties.RetentionDays >= 30 }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a numeric comparison that does not",
            "rule r { Resources.Bucket.Properties.RetentionDays > 30 }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "a membership that holds",
            "rule r { Resources.Bucket.Properties.BucketName in [ 'data', 'logs' ] }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a membership that does not",
            "rule r { Resources.Bucket.Properties.BucketName in [ 'logs' ] }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "!empty on a list with an entry",
            "rule r { Resources.Bucket.Properties.Tags !empty }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "empty on a document with no members",
            "rule r { Resources.Bucket.Properties.Empty empty }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a list walked by a wildcard",
            "rule r { Resources.Bucket.Properties.Tags.*.Key == 'owner' }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "an indexed entry",
            "rule r { Resources.Bucket.Properties.Tags[0].Value == 'team' }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a block over a filtered selection",
            "rule r { Resources.*[ Type == 'AWS::S3::Bucket' ] { Properties.BucketName exists } }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a block whose filter selects nothing, which says nothing",
            "rule r { Resources.*[ Type == 'AWS::SQS::Queue' ] { Properties.X exists } }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a disjunction whose second half holds",
            "rule r { Resources.Bucket.Properties.Missing exists or \
             Resources.Bucket.Properties.BucketName exists }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a disjunction neither half holds",
            "rule r { Resources.Bucket.Properties.Missing exists or \
             Resources.Bucket.Properties.Absent exists }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "a conjunction one line of which does not hold",
            "rule r {\n  Resources.Bucket.Properties.BucketName exists\n  \
             Resources.Bucket.Properties.Missing exists\n}",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "a negation",
            "rule r { not Resources.Bucket.Properties.Missing exists }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a group",
            "rule r { ( Resources.Bucket.Properties.BucketName exists ) }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a rule whose when condition does not hold, which is skipped",
            "rule r when Resources.Bucket.Properties.Missing exists { \
             Resources.Bucket.Properties.Absent exists }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a rule whose when condition holds",
            "rule r when Resources.Bucket exists { Resources.Bucket.Properties.Absent exists }",
            hook_status::COMPLETE_FAILED,
        ),
        (
            "a variable bound to a selection",
            "let buckets = Resources.*[ Type == 'AWS::S3::Bucket' ]\nrule r { %buckets !empty }",
            hook_status::COMPLETE_SUCCEEDED,
        ),
        (
            "a comment and a blank line between rules",
            "# the rule below\n\nrule r { Resources.Bucket exists }\n",
            hook_status::COMPLETE_SUCCEEDED,
        ),
    ];
    for (case, rule_set, status) in rows {
        let verdict = evaluate(rule_set, &data);
        assert_eq!(
            verdict.status, status,
            "case {case:?}: expected {status}, got {:?} ({:?})",
            verdict.status, verdict.reason
        );
    }
}

/// What the rules are evaluated OVER, per target: a stack target is the processed template the
/// operation deploys, read in whichever spelling it was submitted; a resource target is that
/// same document with the one resource the invocation is about in it.
#[test]
fn each_target_is_the_document_the_rules_address() {
    let resource = crate::state::StoredResource {
        logical_id: "Q".to_string(),
        resource_type: "AWS::SQS::Queue".to_string(),
        physical_resource_id: String::new(),
        attributes: ::std::collections::BTreeMap::new(),
        metadata: None,
        properties: ::serde_json::json!({ "QueueName": "q" }),
        materialised: false,
        deletion_policy: None,
        update_replace_policy: None,
    };
    let properties = resource.properties.clone();
    let framed = data_document(&HookTarget::Resource {
        resource: &resource,
        properties: &properties,
    });
    assert_eq!(
        framed,
        ::serde_json::json!({
            "Resources": { "Q": { "Type": "AWS::SQS::Queue", "Properties": { "QueueName": "q" } } },
        }),
        "case \"a resource target\": expected the one resource framed as a template's \
         Resources section, got {framed}"
    );
    // A stack target is the template ITSELF, in either spelling a client may submit it in.
    for (case, body) in [
        (
            "a stack target submitted as JSON",
            r#"{"Resources":{"Q":{"Type":"AWS::SQS::Queue","Properties":{"QueueName":"q"}}}}"#,
        ),
        (
            "a stack target submitted as YAML",
            "Resources:\n  Q:\n    Type: AWS::SQS::Queue\n    Properties:\n      QueueName: q\n",
        ),
    ] {
        let read = data_document(&HookTarget::Stack {
            template: Some(body),
            declared: &[],
        });
        assert_eq!(
            read, framed,
            "case {case:?}: expected the submitted template read as the document the rules \
             address, got {read}"
        );
    }
    // ...and an operation whose template could not be read is judged on the declarations the
    // deployment computed, framed the same way.
    let computed = data_document(&HookTarget::Stack {
        template: Some("Resources: [this is no template"),
        declared: &[resource],
    });
    assert_eq!(
        computed, framed,
        "case \"a stack target whose template could not be read\": expected the declarations \
         framed as that section, got {computed}"
    );
}
