// SPDX-License-Identifier: CC0-1.0

//! Which members of its request an integration's own API REQUIRES, so a definition that
//! builds a request without one is refused where it is written rather than where it runs.
//!
//! A `Task` state's service integration performs one API operation, and the document the
//! state's payload template builds IS that operation's request ([`super`]). A request
//! that does not carry a member the operation's model marks `required` is a request that
//! service cannot serve — whatever the execution's data turns out to be — so the
//! definition is refused at create time ([`super::super::asl::diagnose`]) instead of
//! deploying a workflow whose task can only fail.
//!
//! One entry per integration, because which members an operation requires is the invoked
//! model's own fact: each entry below names the `smithy_query` it was read from, exactly
//! as the entries stating where an integration's request names its target do
//! ([`super::TARGET_RESOURCES`]). An integration with no entry states nothing, so nothing
//! is checked for it and its definition is created as before — an entry is added from the
//! invoked service's model rather than guessed at.
//!
//! An entry serves BOTH integration families: the AWS SDK family (`aws-sdk:<service>:
//! <action>`) names the same service and the same operation as the optimized one, so the
//! same members are required either way. WHICH SPELLINGS of a member a template may write
//! it under is the family's own fact, stated once beside the admitted-member half of the
//! rule ([`super::member_spellings`]) and read from here, so neither half can judge a
//! field by a spelling the other does not. The integration PATTERN after the action
//! (`.sync`, `.waitForTaskToken`) says what finishes the task rather than what the call
//! carries, so it changes nothing here.

use super::*;

/// The members one integration's call cannot be made without.
#[derive(Debug)]
pub struct RequiredParameters {
    /// The ARN namespace of the service the integration calls, as [`Api::namespace`]
    /// spells it.
    pub namespace: &'static str,
    /// The operation the integration's action names, as the invoked model spells it
    /// ([`Call::operation`]).
    pub operation: &'static str,
    /// Every member of that operation's input the model marks `required`, in the order
    /// the model declares them — which is the order a refusal lists the missing ones in.
    pub members: &'static [&'static str],
}

/// The integrations whose invoked operation's required members this service states.
///
/// One entry per operation an integration calls, for EVERY operation whose input members
/// this service states ([`super::ADMITTED_PARAMETERS`], the same table read for the other
/// half of the rule): which of those members the call cannot be made without is the same
/// model's own `required`, read by the same `smithy_query` that table cites, so the two
/// halves are stated from one reading of one model rather than one of them being stated
/// for a few integrations and guessed at for the rest.
///
/// DynamoDB's item-level operations are stated from
/// `smithy_query(query="operation",operation="PutItem,GetItem,UpdateItem,DeleteItem",
/// model_path="services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/
/// com-amazonaws-dynamodb-dynamodb-20120810.json")`: each of the four requires
/// `TableName`, the write of an item requires the `Item` it writes, and the three that
/// address one item by its key require that `Key`. AWS Lambda's invocation is stated from
/// `smithy_query(query="operation",operation="Invoke",
/// model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/
/// com-amazonaws-lambda-awsgirapiservice.json")`: the `FunctionName` it invokes. Amazon
/// SQS's send from `smithy_query(query="operation",operation="SendMessage",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/
/// com-amazonaws-sqs-amazonsqs.json")`: the `QueueUrl` it addresses and the `MessageBody`
/// it sends. Amazon SNS's publish from `smithy_query(query="operation",
/// operation="Publish",model_path="services/
/// service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/
/// com-amazonaws-sns-amazonsimplenotificationservice.json")`: the `Message` alone, since
/// a publish names its destination through one of three members the model leaves
/// optional. Amazon EventBridge's publication from `smithy_query(query="operation",
/// operation="PutEvents",model_path="services/service-com-amazonaws-eventbridge-awsevents/
/// smithy-model/com-amazonaws-eventbridge-awsevents.json")`: the `Entries` it publishes.
/// And this service's own nested execution from `smithy_query(query="operation",
/// operation="StartExecution",model_path="services/
/// service-com-amazonaws-sfn-awsstepfunctions/smithy-model/
/// com-amazonaws-sfn-awsstepfunctions.json")`: the `stateMachineArn` it starts.
pub const REQUIRED_PARAMETERS: &[RequiredParameters] = &[
    RequiredParameters {
        namespace: "dynamodb",
        operation: "PutItem",
        members: &["TableName", "Item"],
    },
    RequiredParameters {
        namespace: "dynamodb",
        operation: "GetItem",
        members: &["TableName", "Key"],
    },
    RequiredParameters {
        namespace: "dynamodb",
        operation: "UpdateItem",
        members: &["TableName", "Key"],
    },
    RequiredParameters {
        namespace: "dynamodb",
        operation: "DeleteItem",
        members: &["TableName", "Key"],
    },
    RequiredParameters {
        namespace: "lambda",
        operation: "Invoke",
        members: &["FunctionName"],
    },
    RequiredParameters {
        namespace: "sqs",
        operation: "SendMessage",
        members: &["QueueUrl", "MessageBody"],
    },
    RequiredParameters {
        namespace: "sns",
        operation: "Publish",
        members: &["Message"],
    },
    RequiredParameters {
        namespace: "events",
        operation: "PutEvents",
        members: &["Entries"],
    },
    RequiredParameters {
        namespace: "states",
        operation: "StartExecution",
        members: &["stateMachineArn"],
    },
];

impl RequiredParameters {
    /// Whether a request whose payload template is `template` CARRIES `member`, under any
    /// spelling the family that named the call writes a member in
    /// ([`member_spellings`]) and whether the template writes it as a literal or for
    /// EVALUATION (`"<name>.$"`, the suffix the JSONPath half of the language marks such a
    /// field with).
    ///
    /// A member written for evaluation is carried: what the field builds is still that
    /// member of the request, and what it then holds is an execution's own data, judged by
    /// the reference-field rule rather than here. The spellings are the same ones a field
    /// is judged ADMITTED under ([`AdmittedParameters::admits`]), so a request this half
    /// reports as owing a member cannot be one the other half accepted the member of.
    #[must_use]
    pub fn carried(template: &Map<String, Value>, member: &str, spelling: Spelling) -> bool {
        member_spellings(member, spelling).iter().any(|written| {
            template.contains_key(written) || template.contains_key(&format!("{written}.$"))
        })
    }

    /// The FIELD a payload template writes `member` under, which is the name a refusal
    /// about a member the request owes states.
    ///
    /// An integration's parameters are written in the integration's own PascalCase
    /// convention whatever the invoked API spells its own members in
    /// ([`MemberCase`]), so that is the field the definition is told to write — for a
    /// model that already spells the member that way it is the member's own name, and for
    /// one that does not it is the name the definition must use rather than the model's.
    #[must_use]
    pub fn field(member: &str) -> String {
        MemberCase::Pascal.spell(member)
    }
}

/// The members the call `resource` names cannot be made without and the spellings its own
/// family writes them in, and `None` for a `Resource` that names no call at all or one no
/// entry is stated for.
///
/// The `Resource` is read by the ONE reading of it this service has ([`read`]), so a
/// definition is judged against the same call its execution would make: the service, the
/// operation and the family are that reading's, and a `Resource` it cannot read names no
/// operation whose model could require anything. The family that decides the spellings is
/// that reading's own ([`Call::family`]), exactly as the admitted-member half of the rule
/// reads it ([`admitted_parameters`]).
#[must_use]
pub fn required_parameters(resource: &str) -> Option<(&'static RequiredParameters, Spelling)> {
    let call = read(resource).ok()?;
    // A `Resource` whose work is an HTTP REQUEST (this service's own HTTP Task, the API
    // Gateway invoke) or the invocation of a Lambda FUNCTION by its ARN calls no
    // operation whose input model states anything about it.
    if call.endpoint.is_some() || call.invokes.is_some() {
        return None;
    }
    let spelling = spelling_of(call.family);
    REQUIRED_PARAMETERS
        .iter()
        .find(|entry| entry.namespace == call.api.namespace && entry.operation == call.operation)
        .map(|entry| (entry, spelling))
}
