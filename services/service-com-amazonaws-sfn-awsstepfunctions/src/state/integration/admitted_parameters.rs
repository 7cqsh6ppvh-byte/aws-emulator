// SPDX-License-Identifier: CC0-1.0

//! Which members of its request an integration's own API ADMITS, so a definition that
//! misspells one is told which member it meant where the definition is written rather
//! than failing once per execution.
//!
//! A `Task` state's service integration performs one API operation, and the document the
//! state's payload template builds IS that operation's request ([`super`]): the members
//! that request may carry are the invoked operation's own input members, which are a fact
//! of the INVOKED model and not of the Amazon States Language — the language declares a
//! payload template's shape and leaves the names in it to whatever the template is a
//! request for. So each entry below names the `smithy_query` it was read from, exactly as
//! the entries stating which of those members the call cannot be made without do
//! ([`super::REQUIRED_PARAMETERS`], the same table read for the other half of the rule).
//!
//! What is reported is the field itself, and the member it was MEANT to be where it is a
//! near miss of one: the set is CLOSED, so a field naming no member of the invoked
//! operation's input describes a request that service cannot serve, and a field one edit
//! from a member is that member mistyped
//! ([`super::super::asl::diagnose`] states both in the one sentence this layer reports an
//! unsupported field with). An integration with no entry at all states nothing, so its
//! definition is created exactly as before and its request is judged by the service the
//! call is made to.
//!
//! An entry serves BOTH integration families and both spellings of a member: the AWS SDK
//! family (`aws-sdk:<service>:<action>`) names the same operation as the optimized one,
//! and a member is written in the spelling the invoked model gives it or in the
//! integration's own ([`super::MemberCase`]), so both are admitted — the wire request is
//! built from whichever of the two the template wrote ([`super::wire_request`]).

use super::*;

/// The members one integration's call may carry.
#[derive(Debug)]
pub struct AdmittedParameters {
    /// The ARN namespace of the service the integration calls, as [`Api::namespace`]
    /// spells it.
    pub namespace: &'static str,
    /// The operation the integration's action names, as the invoked model spells it
    /// ([`Call::operation`]).
    pub operation: &'static str,
    /// Every member of that operation's input, in the order the model declares them —
    /// which is the order a suggestion is read out of them in. The whole set, because a
    /// field outside it is refused: an entry stating part of an operation's input would
    /// refuse a request the invoked service serves.
    pub members: &'static [&'static str],
}

impl AdmittedParameters {
    /// Whether `field` names one of the members this operation admits, under either
    /// spelling of it ([`MemberCase`]).
    ///
    /// A member written for EVALUATION carries the `.$` suffix the JSONPath half of the
    /// language marks such a field with, so the suffix is dropped before the name is
    /// judged: what the field builds is still that member of the request.
    #[must_use]
    pub fn admits(&self, field: &str) -> bool {
        let written = field.strip_suffix(".$").unwrap_or(field);
        self.members.iter().any(|member| {
            *member == written
                || MemberCase::Pascal.spell(member) == written
                || MemberCase::LowerCamel.spell(member) == written
        })
    }

    /// Every member this operation admits, under the spelling the invoked model gives it
    /// and under the integration's own, which is the set a misspelling is suggested out
    /// of.
    #[must_use]
    pub fn spellings(&self) -> Vec<String> {
        let mut spelled: Vec<String> = Vec::new();
        for member in self.members {
            for written in [
                MemberCase::Pascal.spell(member),
                MemberCase::LowerCamel.spell(member),
            ] {
                if !spelled.contains(&written) {
                    spelled.push(written);
                }
            }
        }
        spelled
    }
}

/// The integrations whose invoked operation's input members this service states.
///
/// Each list is the WHOLE input of that operation as the `smithy_query` named below
/// answered it off this checkout's copy of the invoked model, not a selection from it: the
/// set is closed, so a list that is missing a member would refuse a request the invoked
/// service serves. An entry is therefore added by reading the model it cites again rather
/// than by hand, and an operation no entry is stated for is judged on nothing.
///
/// Amazon DynamoDB's item-level operations are stated from
/// `smithy_query(query="operation",operation="PutItem,GetItem,UpdateItem,DeleteItem",
/// model_path="services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/
/// com-amazonaws-dynamodb-dynamodb-20120810.json")`; AWS Lambda's invocation from
/// `smithy_query(query="operation",operation="Invoke",
/// model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/
/// com-amazonaws-lambda-awsgirapiservice.json")`; Amazon SQS's send from
/// `smithy_query(query="operation",operation="SendMessage",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/
/// com-amazonaws-sqs-amazonsqs.json")`; Amazon SNS's publish from
/// `smithy_query(query="operation",operation="Publish",
/// model_path="services/service-com-amazonaws-sns-amazonsimplenotificationservice/
/// smithy-model/com-amazonaws-sns-amazonsimplenotificationservice.json")`; Amazon
/// EventBridge's publication from `smithy_query(query="operation",operation="PutEvents",
/// model_path="services/service-com-amazonaws-eventbridge-awsevents/smithy-model/
/// com-amazonaws-eventbridge-awsevents.json")`; and this service's own nested execution
/// from `smithy_query(query="operation",operation="StartExecution",
/// model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/
/// com-amazonaws-sfn-awsstepfunctions.json")`.
pub const ADMITTED_PARAMETERS: &[AdmittedParameters] = &[
    AdmittedParameters {
        namespace: "dynamodb",
        operation: "PutItem",
        members: &[
            "TableName",
            "Item",
            "Expected",
            "ReturnValues",
            "ReturnConsumedCapacity",
            "ReturnItemCollectionMetrics",
            "ConditionalOperator",
            "ConditionExpression",
            "ExpressionAttributeNames",
            "ExpressionAttributeValues",
            "ReturnValuesOnConditionCheckFailure",
        ],
    },
    AdmittedParameters {
        namespace: "dynamodb",
        operation: "GetItem",
        members: &[
            "TableName",
            "Key",
            "AttributesToGet",
            "ConsistentRead",
            "ReturnConsumedCapacity",
            "ProjectionExpression",
            "ExpressionAttributeNames",
        ],
    },
    AdmittedParameters {
        namespace: "dynamodb",
        operation: "UpdateItem",
        members: &[
            "TableName",
            "Key",
            "AttributeUpdates",
            "Expected",
            "ConditionalOperator",
            "ReturnValues",
            "ReturnConsumedCapacity",
            "ReturnItemCollectionMetrics",
            "UpdateExpression",
            "ConditionExpression",
            "ExpressionAttributeNames",
            "ExpressionAttributeValues",
            "ReturnValuesOnConditionCheckFailure",
        ],
    },
    AdmittedParameters {
        namespace: "dynamodb",
        operation: "DeleteItem",
        members: &[
            "TableName",
            "Key",
            "Expected",
            "ConditionalOperator",
            "ReturnValues",
            "ReturnConsumedCapacity",
            "ReturnItemCollectionMetrics",
            "ConditionExpression",
            "ExpressionAttributeNames",
            "ExpressionAttributeValues",
            "ReturnValuesOnConditionCheckFailure",
        ],
    },
    AdmittedParameters {
        namespace: "lambda",
        operation: "Invoke",
        members: &[
            "FunctionName",
            "InvocationType",
            "LogType",
            "ClientContext",
            "DurableExecutionName",
            "Payload",
            "Qualifier",
            "TenantId",
        ],
    },
    AdmittedParameters {
        namespace: "sqs",
        operation: "SendMessage",
        members: &[
            "QueueUrl",
            "MessageBody",
            "DelaySeconds",
            "MessageAttributes",
            "MessageSystemAttributes",
            "MessageDeduplicationId",
            "MessageGroupId",
        ],
    },
    AdmittedParameters {
        namespace: "sns",
        operation: "Publish",
        members: &[
            "TopicArn",
            "TargetArn",
            "PhoneNumber",
            "Message",
            "Subject",
            "MessageStructure",
            "MessageAttributes",
            "MessageDeduplicationId",
            "MessageGroupId",
        ],
    },
    AdmittedParameters {
        namespace: "events",
        operation: "PutEvents",
        members: &["Entries", "EndpointId"],
    },
    AdmittedParameters {
        namespace: "states",
        operation: "StartExecution",
        members: &["stateMachineArn", "name", "input", "traceHeader"],
    },
];

/// The members the call `resource` names may carry, and `None` for a `Resource` that
/// names no call at all or one no entry is stated for.
///
/// The `Resource` is read by the ONE reading of it this service has ([`read`]), so a
/// definition is judged against the same call its execution would make — exactly as the
/// required-member half of the rule reads it ([`required_parameters`]).
#[must_use]
pub fn admitted_parameters(resource: &str) -> Option<&'static AdmittedParameters> {
    let call = read(resource).ok()?;
    // A `Resource` whose work is an HTTP REQUEST (this service's own HTTP Task, the API
    // Gateway invoke) or the invocation of a Lambda FUNCTION by its ARN calls no
    // operation whose input model states anything about it.
    if call.endpoint.is_some() || call.invokes.is_some() {
        return None;
    }
    ADMITTED_PARAMETERS.iter().find(|entry| {
        entry.namespace == call.api.namespace && entry.operation == call.operation
    })
}
