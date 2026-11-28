// SPDX-License-Identifier: CC0-1.0

//! The five `AWS::SES::MailManager*` types are resource types a template may DECLARE, and a
//! body declaring any of them is ADMITTED rather than refused as a template-format error.
//!
//! RULE: a resource type Amazon Web Services publishes belongs to the catalogue a submitted
//! template is held to, so a body declaring it is admitted and the type reports the identity
//! and the return values its own "Return values" section publishes; the
//! `Template format error: Unrecognized resource types: [<types>]` refusal is reserved for a
//! type CloudFormation does NOT know, which no row here may ever see.
//!
//! What the stack then DOES with an admitted declaration — the calls to Mail Manager's own
//! `CreateAddressList`, `CreateArchive`, `CreateRelay`, `CreateRuleSet` and
//! `CreateTrafficPolicy`, the identifiers that service mints, the ARNs it reports, the tags it
//! carries and the resources' removal with the stack — needs that service mounted beside this
//! one, so it lives in the router's own cross-service suite
//! (`core/router/tests/all/cloudformation_provisions_mailmanager_resources.rs`). This suite
//! asserts admission and the catalogue entries behind it, which is what a client sees before
//! any resource is attempted.
//!
//! The admission rows differ along what the rule generalises over: which of the five types the
//! body declares, the declared properties (the required ones alone, those plus the type's own
//! `Tags`, those plus an optional one), the template spelling (JSON and YAML), how many
//! resources one body declares, and whether a declaration stands beside a resource of another
//! type.
//!
//! Nothing here waits out a span: no row deploys anything.

use serde_json::json;

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    identity_is_service_assigned, published_attribute_names, SES_MAILMANAGER_ADDRESS_LIST,
    SES_MAILMANAGER_ARCHIVE, SES_MAILMANAGER_RELAY, SES_MAILMANAGER_RULE_SET,
    SES_MAILMANAGER_TRAFFIC_POLICY,
};

use crate::harness::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no admitted row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// One admission row: a template body declaring one or more of the five types, and the name of
/// the stack it is submitted under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own first template: an address list, an archive and a relay in one body,
        // with every published return value read back through `Outputs`, in JSON.
        Row {
            case: "an address list, an archive and a relay in one body, JSON spelling",
            stack_name: "mailmanager-addresslist-archive-relay",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "AddressList": {
                        "Type": SES_MAILMANAGER_ADDRESS_LIST,
                        "Properties": {"AddressListName": "cfn-allow-list"},
                    },
                    "Archive": {
                        "Type": SES_MAILMANAGER_ARCHIVE,
                        "Properties": {
                            "ArchiveName": "cfn-archive",
                            "Retention": {"RetentionPeriod": "SIX_MONTHS"},
                            "Tags": [{"Key": "team", "Value": "mail"}],
                        },
                    },
                    "Relay": {
                        "Type": SES_MAILMANAGER_RELAY,
                        "Properties": {
                            "RelayName": "cfn-relay",
                            "ServerName": "smtp.example.com",
                            "ServerPort": 587,
                            "Authentication": {"NoAuthentication": {}},
                        },
                    },
                },
                "Outputs": {
                    "AddressListId": {"Value": {"Ref": "AddressList"}},
                    "AddressListArn": {
                        "Value": {"Fn::GetAtt": ["AddressList", "AddressListArn"]},
                    },
                    "ArchiveArn": {"Value": {"Fn::GetAtt": ["Archive", "ArchiveArn"]}},
                    "ArchiveState": {"Value": {"Fn::GetAtt": ["Archive", "ArchiveState"]}},
                    "RelayArn": {"Value": {"Fn::GetAtt": ["Relay", "RelayArn"]}},
                },
            })
            .to_string(),
        },
        // The issue's second template: two address lists sharing one declared name, which is
        // admitted at the operation and refused by the owning service INSIDE the stack.
        Row {
            case: "two address lists sharing one declared name",
            stack_name: "mailmanager-duplicate-address-list-name",
            template: json!({
                "Resources": {
                    "First": {
                        "Type": SES_MAILMANAGER_ADDRESS_LIST,
                        "Properties": {"AddressListName": "cfn-shared-name"},
                    },
                    "Second": {
                        "Type": SES_MAILMANAGER_ADDRESS_LIST,
                        "Properties": {"AddressListName": "cfn-shared-name"},
                    },
                },
            })
            .to_string(),
        },
        // The issue's third template: a rule set and a traffic policy, each with the one
        // required list property its create takes.
        Row {
            case: "a rule set and a traffic policy in one body",
            stack_name: "mailmanager-ruleset-and-trafficpolicy",
            template: json!({
                "Resources": {
                    "RuleSet": {
                        "Type": SES_MAILMANAGER_RULE_SET,
                        "Properties": {
                            "RuleSetName": "cfn-rule-set",
                            "Rules": [{"Name": "drop", "Actions": [{"Drop": {}}]}],
                        },
                    },
                    "TrafficPolicy": {
                        "Type": SES_MAILMANAGER_TRAFFIC_POLICY,
                        "Properties": {
                            "TrafficPolicyName": "cfn-traffic-policy",
                            "DefaultAction": "DENY",
                            "PolicyStatements": [{
                                "Action": "ALLOW",
                                "Conditions": [{
                                    "BooleanExpression": {
                                        "Evaluate": {"Analysis": {
                                            "Analyzer": "arn:aws:ses:us-east-1:000000000000:\
                                                         mailmanager-addon-instance/ai-1",
                                            "ResultField": "spam",
                                        }},
                                        "Operator": "IS_TRUE",
                                    },
                                }],
                            }],
                        },
                    },
                },
                "Outputs": {
                    "RuleSetArn": {"Value": {"Fn::GetAtt": ["RuleSet", "RuleSetArn"]}},
                    "TrafficPolicyArn": {
                        "Value": {"Fn::GetAtt": ["TrafficPolicy", "TrafficPolicyArn"]},
                    },
                },
            })
            .to_string(),
        },
        // The YAML spelling with short-form intrinsics, and a relay declaring the Secrets
        // Manager secret variant of its required authentication union.
        Row {
            case: "the YAML spelling, with a relay authenticated by a stored secret",
            stack_name: "mailmanager-relay-yaml",
            template: "\
Resources:
  Relay:
    Type: AWS::SES::MailManagerRelay
    Properties:
      RelayName: cfn-relay-yaml
      ServerName: relay.example.org
      ServerPort: 25
      Authentication:
        SecretArn: arn:aws:secretsmanager:us-east-1:000000000000:secret:relay-smtp
      Tags:
        - Key: team
          Value: mail
Outputs:
  RelayId:
    Value: !Ref Relay
  RelayArn:
    Value: !GetAtt Relay.RelayArn
"
            .to_string(),
        },
        // One of the five beside a resource of ANOTHER service's type: the catalogue is
        // consulted per declared type, so a mixed body is admitted exactly as a pure one is.
        Row {
            case: "a traffic policy beside a queue of another service",
            stack_name: "mailmanager-traffic-policy-mixed",
            template: json!({
                "Resources": {
                    "Policy": {
                        "Type": SES_MAILMANAGER_TRAFFIC_POLICY,
                        "Properties": {
                            "TrafficPolicyName": "cfn-mixed-policy",
                            "DefaultAction": "ALLOW",
                            "MaxMessageSizeBytes": 10485760,
                            "PolicyStatements": [{
                                "Action": "DENY",
                                "Conditions": [{
                                    "StringExpression": {
                                        "Evaluate": {"Attribute": "RECIPIENT"},
                                        "Operator": "ENDS_WITH",
                                        "Values": ["@example.net"],
                                    },
                                }],
                            }],
                        },
                    },
                    "Queue": {"Type": "AWS::SQS::Queue", "Properties": {}},
                },
            })
            .to_string(),
        },
    ]
}

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status_code: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected HTTP 200 for a body declaring a published type, got \
         {status_code} with body {body}"
    );
}

/// Every operation that submits a template for deployment admits a body declaring one of the
/// five Mail Manager types, and so does the operation whose whole answer is a verdict on the
/// body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_mailmanager_types() {
    for row in rows() {
        let router = router();
        let (status_code, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert_admitted(row.case, status_code, &body);
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {:?}: expected CreateStack to answer a stack id, got {body}",
            row.case
        );

        let (status_code, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &row.template)],
        )
        .await;
        assert_admitted(row.case, status_code, &body);

        let (status_code, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", &format!("{}-change-set", row.stack_name)),
                member("ChangeSetName", "a-change-set"),
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", &row.template),
            ],
        )
        .await;
        assert_admitted(row.case, status_code, &body);
    }
}

/// The catalogue entries the rule rests on: all five types are published and recognised, a
/// near-miss spelling of one still is not, and each type reports the identity and the return
/// values its own "Return values" section publishes.
#[test]
fn the_catalogue_publishes_the_mailmanager_types_and_what_they_return() {
    for resource_type in [
        SES_MAILMANAGER_ADDRESS_LIST,
        SES_MAILMANAGER_ARCHIVE,
        SES_MAILMANAGER_RELAY,
        SES_MAILMANAGER_RULE_SET,
        SES_MAILMANAGER_TRAFFIC_POLICY,
    ] {
        assert!(
            AWS_RESOURCE_TYPES.contains(&resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
        // Mail Manager mints the identifier each resource is addressed by, so the identity in
        // force is the one that service answered rather than a name computed from the
        // template.
        assert!(
            identity_is_service_assigned(resource_type),
            "expected the identity of {resource_type:?} to be the one Mail Manager assigns, it \
             is not"
        );
    }
    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does. The namespace's own ingress point is
    // one of these — Mail Manager publishes a `CreateIngressPoint`, but the CloudFormation
    // resource reference does not publish a type for it under this spelling.
    for misspelled in [
        "AWS::SES::MailManagerAddressLists",
        "AWS::SES::MailmanagerArchive",
        "AWS::SES::MailManagerRelays",
        "AWS::SES::MailManagerRuleset",
        "AWS::SES::MailManagerTrafficPolicies",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
    // Each type publishes the ARN Mail Manager minted and the identifier inside it; an archive
    // publishes the state that service reports the archive in beside them.
    for (resource_type, published) in [
        (
            SES_MAILMANAGER_ADDRESS_LIST,
            vec!["AddressListArn", "AddressListId"],
        ),
        (
            SES_MAILMANAGER_ARCHIVE,
            vec!["ArchiveArn", "ArchiveId", "ArchiveState"],
        ),
        (SES_MAILMANAGER_RELAY, vec!["RelayArn", "RelayId"]),
        (SES_MAILMANAGER_RULE_SET, vec!["RuleSetArn", "RuleSetId"]),
        (
            SES_MAILMANAGER_TRAFFIC_POLICY,
            vec!["TrafficPolicyArn", "TrafficPolicyId"],
        ),
    ] {
        assert_eq!(
            published_attribute_names(resource_type),
            published.as_slice(),
            "case {resource_type:?}: expected the published return values {published:?}, got \
             {:?}",
            published_attribute_names(resource_type)
        );
    }
}
