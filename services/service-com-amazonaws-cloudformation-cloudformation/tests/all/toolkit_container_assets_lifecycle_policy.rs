// SPDX-License-Identifier: CC0-1.0

//! The LIFECYCLE POLICY a toolkit bootstrap's container-assets repository carries, as the
//! repository the deployment created reports it through Amazon ECR itself.
//!
//! RULE: a nested settings document a resource's declaration states, whose owning-service
//! member is modelled a STRING carrying a JSON document, reaches that service's own
//! configuring call as the TEXT of the document the declaration RESOLVED to — so a read of
//! the configuration after the deployment answers that document, whatever spelling the
//! template produced it with. For an `AWS::ECR::Repository`'s `LifecyclePolicy` that call
//! is `PutLifecyclePolicy`, so `GetLifecyclePolicy` answers the declared policy instead of
//! reporting the repository has none.
//!
//! That is the declaration `cdk bootstrap` gives its container-assets repository: one rule
//! expiring untagged images counted since they were pushed, written as the TEXT of a JSON
//! document on a repository whose name the template composes from its qualifier parameter
//! and the account and Region pseudo parameters.
//!
//! The rows differ along what the rule generalises over: the SPELLING the template states
//! the document's text with (a YAML literal block whose text carries newlines and
//! indentation, a YAML folded block, the text an `Fn::Join` over a `Ref` composed, and the
//! document itself written inline), how many rules the document carries and which selection
//! form each counts by, and whether the qualifier the repository is named from is the
//! template's own default or one the deployment supplied.
//!
//! Every expected value is computed from what the row declares; nothing is fixed to one
//! recorded environment.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::physical_resource_id;
use crate::provisioned_ecr_repository::{deploy_until_settled, ecr, lifecycle_rule, repository};
use crate::stack_lifecycle::{member, router, ACCOUNT_ID, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The qualifier a toolkit template carries as its parameter's own `Default`, used by every
/// row that supplies no qualifier of its own.
const DEFAULT_QUALIFIER: &str = "hnb659fds";

/// The tag mutability the toolkit states for the repository beside its lifecycle policy —
/// asserted by every row, so what the policy assertions pin is one configuration of a whole
/// declaration that deployed rather than the only one that did.
const DECLARED_TAG_MUTABILITY: &str = "IMMUTABLE";

/// The one-rule policy a toolkit bootstrap declares: untagged images expire once they are
/// older than `days` days, counted since they were pushed.
fn untagged_expiry_policy(description: &str, days: i64) -> Value {
    json!({"rules": [lifecycle_rule(
        1,
        description,
        json!({
            "tagStatus": "untagged",
            "countType": "sinceImagePushed",
            "countUnit": "days",
            "countNumber": days,
        }),
    )]})
}

/// The same policy with a SECOND rule beside it, counting by the other selection form the
/// format publishes — a document of a different size and shape under the same rule.
fn two_rule_policy(description: &str, days: i64, kept: i64) -> Value {
    let mut policy = untagged_expiry_policy(description, days);
    let rules = policy["rules"].as_array_mut().expect("the rules are a list");
    rules.push(lifecycle_rule(
        2,
        "Keep the last published asset images",
        json!({
            "tagStatus": "tagged",
            "tagPrefixList": ["asset"],
            "countType": "imageCountMoreThan",
            "countNumber": kept,
        }),
    ));
    policy
}

/// How a row's template SPELLS the policy document's text.
#[derive(Debug, Clone, Copy)]
enum Spelling {
    /// A YAML literal block (`|`): the text keeps the newlines and the indentation the
    /// template wrote it over.
    YamlLiteralBlock,
    /// A YAML folded block (`>-`): the template's line breaks are folded into spaces.
    YamlFoldedBlock,
    /// JSON, the text composed by an `Fn::Join` over a `Ref` to the stack's parameter.
    JsonJoinedText,
    /// JSON, the document itself written inline rather than as text.
    JsonDocument,
}

/// The fixed part of this suite's YAML template, up to the block scalar the policy's text is
/// written as. The repository's name is composed exactly as a toolkit template composes it.
const YAML_HEAD: &str = concat!(
    "Parameters:\n",
    "  Qualifier:\n",
    "    Type: String\n",
    "    Default: hnb659fds\n",
    "Resources:\n",
    "  ContainerAssetsRepository:\n",
    "    Type: AWS::ECR::Repository\n",
    "    Properties:\n",
    "      ImageTagMutability: IMMUTABLE\n",
    "      RepositoryName:\n",
    "        Fn::Sub: cdk-${Qualifier}-container-assets-${AWS::AccountId}-${AWS::Region}\n",
    "      LifecyclePolicy:\n",
    "        LifecyclePolicyText: ",
);

/// The YAML template of a row that writes the policy's text as a block scalar: the document
/// pretty-printed over several lines, indented under the member it is written for.
fn yaml_template(document: &Value, folded: bool) -> String {
    let pretty = serde_json::to_string_pretty(document).expect("the policy renders as JSON");
    let mut template = String::from(YAML_HEAD);
    // A FOLDED block joins its lines with spaces, so every line is written at the block's own
    // indentation; a LITERAL block keeps what it is given, so the document's own indentation
    // travels into the text as written.
    template.push_str(if folded { ">-\n" } else { "|\n" });
    for line in pretty.lines() {
        let line = if folded { line.trim_start() } else { line };
        template.push_str("          ");
        template.push_str(line);
        template.push('\n');
    }
    template
}

/// The JSON template of a row that writes the policy's text as an `Fn::Join` over a `Ref`:
/// the document's own text, split where it names the qualifier, so the text the resource is
/// declared with EXISTS only once the stack's parameter has been resolved into it.
fn json_joined_template(document: &Value, qualifier: &str) -> String {
    let text = document.to_string();
    let (before, after) = text
        .split_once(qualifier)
        .expect("the policy's description names the qualifier");
    json_template(json!({
        "Fn::Join": ["", [before, {"Ref": "Qualifier"}, after]],
    }))
}

/// The JSON template of a row that writes the policy as the document itself.
fn json_document_template(document: &Value) -> String {
    json_template(document.clone())
}

/// The JSON spelling of this suite's template, around whatever the row states the policy's
/// `LifecyclePolicyText` as.
fn json_template(declared_text: Value) -> String {
    json!({
        "Parameters": {"Qualifier": {"Type": "String", "Default": DEFAULT_QUALIFIER}},
        "Resources": {"ContainerAssetsRepository": {
            "Type": "AWS::ECR::Repository",
            "Properties": {
                "ImageTagMutability": DECLARED_TAG_MUTABILITY,
                "RepositoryName": {
                    "Fn::Sub":
                        "cdk-${Qualifier}-container-assets-${AWS::AccountId}-${AWS::Region}",
                },
                "LifecyclePolicy": {"LifecyclePolicyText": declared_text},
            },
        }},
    })
    .to_string()
}

/// One case: the template's spelling, the qualifier the repository is named from, and the
/// policy document the repository must answer a read with.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `None` where the row supplies no qualifier, so the template's own `Default` is the
    /// one the repository is named from.
    supplied_qualifier: Option<&'static str>,
    spelling: Spelling,
    document: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "yaml, the text written as a literal block, under the template's own \
                   default qualifier",
            stack: "toolkit-assets-literal",
            supplied_qualifier: None,
            spelling: Spelling::YamlLiteralBlock,
            document: untagged_expiry_policy(
                "Untagged images should not exist, but expire any older than one year",
                365,
            ),
        },
        Row {
            case: "yaml, two rules written as a folded block, under a supplied qualifier",
            stack: "toolkit-assets-folded",
            supplied_qualifier: Some("altq1"),
            spelling: Spelling::YamlFoldedBlock,
            document: two_rule_policy(
                "Untagged images should not exist, but expire any older than one day",
                1,
                10,
            ),
        },
        Row {
            case: "json, the text composed by Fn::Join over the qualifier",
            stack: "toolkit-assets-joined",
            supplied_qualifier: Some("joinq2"),
            spelling: Spelling::JsonJoinedText,
            document: untagged_expiry_policy(
                "Untagged images of joinq2 should not exist, but expire any older than \
                 thirty days",
                30,
            ),
        },
        Row {
            // The inline document is the one spelling a sibling suite also grades
            // (`provisioned_ecr_repository.rs`); it is a row here so this table spans the
            // whole spelling axis in one place, and so a regression in one spelling is
            // reported beside the three the toolkit's own template needs.
            case: "json, the policy written as the document itself",
            stack: "toolkit-assets-document",
            supplied_qualifier: Some("docq3"),
            spelling: Spelling::JsonDocument,
            document: untagged_expiry_policy(
                "Untagged images should not exist, but expire any older than ninety days",
                90,
            ),
        },
    ]
}

impl Row {
    /// The qualifier this row's repository is named from: the one it supplied, or the
    /// template's own default where it supplied none.
    fn qualifier(&self) -> &str {
        self.supplied_qualifier.unwrap_or(DEFAULT_QUALIFIER)
    }

    /// The repository name the template composes, as a toolkit template composes it.
    fn repository_name(&self) -> String {
        format!(
            "cdk-{}-container-assets-{ACCOUNT_ID}-{REGION}",
            self.qualifier()
        )
    }

    /// This row's template, in the spelling it states the policy's text with.
    fn template(&self) -> String {
        match self.spelling {
            Spelling::YamlLiteralBlock => yaml_template(&self.document, false),
            Spelling::YamlFoldedBlock => yaml_template(&self.document, true),
            Spelling::JsonJoinedText => json_joined_template(&self.document, self.qualifier()),
            Spelling::JsonDocument => json_document_template(&self.document),
        }
    }
}

/// Deploy a row's template through the shared deployment waiter of the suites that deploy
/// a repository of this registry ([`deploy_until_settled`]), and assert it completed.
async fn deploy(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let mut parameters = Vec::new();
    if let Some(qualifier) = row.supplied_qualifier {
        parameters.push(member("Parameters.member.1.ParameterKey", "Qualifier"));
        parameters.push(member("Parameters.member.1.ParameterValue", qualifier));
    }
    let template = row.template();
    let (settled, reason) =
        deploy_until_settled(case, router, row.stack, &template, &parameters).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {settled:?} ({reason:?}); \
         the template was {template}"
    );
}

#[tokio::test]
async fn a_toolkit_container_assets_repository_answers_the_lifecycle_policy_it_declared() {
    for row in rows() {
        // A router of its own per row, as the sibling registry suites build one, so a row
        // reads only what its own deployment created.
        let router = router();
        let case = row.case;
        deploy(&router, &row).await;

        // The repository the policy must sit on is the one the stack published, which is the
        // name the template composed from the qualifier in force.
        let name =
            physical_resource_id(&router, case, row.stack, "ContainerAssetsRepository").await;
        assert_eq!(
            name,
            row.repository_name(),
            "case {case:?}: the stack must publish the repository name it composed, got \
             {name:?}"
        );

        // Read through the registry's own wire, the one reader of it these suites share.
        let (http_status, answer) = ecr(
            &router,
            "GetLifecyclePolicy",
            &json!({"repositoryName": &name}),
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: ecr:GetLifecyclePolicy({name:?}) must answer 200 with the \
             declared policy, got {http_status} {answer}"
        );
        let reported = answer["lifecyclePolicyText"].as_str().unwrap_or_default();
        let read: Value = serde_json::from_str(reported).unwrap_or(Value::Null);
        assert_eq!(
            read, row.document,
            "case {case:?}: expected the declared lifecycle policy on {name:?}, got \
             {reported:?}"
        );
        // Amazon ECR reports a stored policy as "the same document with the whitespace
        // between its JSON tokens removed" (the Amazon ECR crate's own `PutLifecyclePolicy`
        // and `GetLifecyclePolicy` state that rendering), so a text a template wrote over
        // several lines comes back as one line rather than being refused or truncated.
        assert!(
            !reported.contains('\n'),
            "case {case:?}: expected the policy to be reported as one JSON document, got \
             {reported:?}"
        );
        assert_eq!(
            answer["repositoryName"].as_str(),
            Some(name.as_str()),
            "case {case:?}: the policy must be reported against {name:?}, got {answer}"
        );
        assert_eq!(
            answer["registryId"].as_str(),
            Some(ACCOUNT_ID),
            "case {case:?}: the policy must be reported under the private registry, got \
             {answer}"
        );

        // And the setting the declaration states BESIDE the policy reached the registry too,
        // so what the assertions above pin is one configuration of a whole declaration that
        // deployed.
        let held = repository(&router, &name)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: Amazon ECR must hold {name:?}"));
        assert_eq!(
            held["imageTagMutability"].as_str(),
            Some(DECLARED_TAG_MUTABILITY),
            "case {case:?}: expected the declared tag mutability on {name:?}, got {held}"
        );
    }
}
