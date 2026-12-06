// SPDX-License-Identifier: CC0-1.0

//! The properties a resource type's schema marks READ-ONLY: values the owning service
//! COMPUTES for a resource rather than inputs any handler of the type takes.
//!
//! A resource provider schema classifies a type's properties, and the ones it lists under
//! `readOnlyProperties` are the ones a read of the resource ANSWERS with and no create or
//! update accepts — a resource's assigned identifier, the endpoint a service serves it on.
//! They are still properties of the type, so a template may carry one and a schema
//! validation passes it; what the deployment then does with it is NOTHING: there is no
//! member of any call it could travel as, so the document the owning service is asked to
//! create the resource with is the declaration WITHOUT it, and the value the resource
//! really carries stays that service's own.
//!
//! That is what this module holds: one row per resource type whose schema's read-only
//! classification this emulator knows, and the reading of the deployed property document
//! that drops them ([`without_read_only`], which
//! [`super::resolve_properties`] applies as it evaluates each declaration). A type with no
//! row is left exactly as declared, the same way every other catalogue of a type's schema
//! facts here is deliberately partial ([`crate::state::property_validation`] says so in
//! full).
//!
//! What a type's own HANDLER then does about a read-only property it was handed is that
//! handler's, and the two answers are both recorded: most ignore it, and the ones that REFUSE
//! the declaration for carrying it are named in [`REFUSED_READ_ONLY_PROPERTIES`] — such a
//! property is left in the document so the handler has it to refuse
//! ([`crate::state::provisioning::model_validation`] words that refusal), since dropping it
//! would deploy a declaration the real service does not.

use ::serde_json::Value;

/// One resource type and the properties its schema marks read-only.
#[derive(Debug, Clone, Copy)]
pub struct ReadOnlyProperties {
    /// The resource type the row is about, as a template declares it.
    pub resource_type: &'static str,
    /// Every property its schema lists under `readOnlyProperties`, in the order that list
    /// publishes them.
    pub read_only: &'static [&'static str],
}

/// The types this emulator knows the READ-ONLY properties of.
///
/// Source for each row: the resource type's `readOnlyProperties` pointers, with the
/// `/properties/` prefix of each dropped — the properties the type's "Return values"
/// section publishes as `Fn::GetAtt` attributes and its property reference does not
/// document as settable, which is the same classification Cloud Control API reads a
/// resource model's identity out of.
pub const READ_ONLY_PROPERTIES: &[ReadOnlyProperties] = &[
    // `AWS::ApplicationInsights::Application`: the `ApplicationARN` Application Insights
    // addresses the application by, which that service builds from the resource group the
    // application monitors and no member of `CreateApplication` accepts.
    ReadOnlyProperties {
        resource_type: super::APPLICATION_INSIGHTS_APPLICATION,
        read_only: &[super::APPLICATION_INSIGHTS_APPLICATION_ARN_ATTRIBUTE],
    },
    // `AWS::ApiGatewayV2::Api`: the api's own id, the endpoint API Gateway v2 serves it on —
    // "the default endpoint for an API" — and the ARN of that api's own invoke surface. That
    // service assigns the id when it makes the api and the other two are built from it, and
    // none of the three is a member of `CreateApi`, `ImportApi` or `UpdateApi`.
    ReadOnlyProperties {
        resource_type: super::APIGATEWAYV2_API,
        read_only: &["ApiEndpoint", "ApiId", "ExecuteApiArn"],
    },
    // `AWS::ApiGatewayV2::RoutingRule`: the rule's own id and the ARN API Gateway v2 builds
    // around it. That service assigns the id when it makes the rule and the ARN carries it, and
    // neither is a member of `CreateRoutingRule` or `PutRoutingRule`.
    ReadOnlyProperties {
        resource_type: super::APIGATEWAYV2_ROUTING_RULE,
        read_only: &[
            crate::state::provisioner::ROUTING_RULE_ARN_ATTRIBUTE,
            crate::state::provisioner::ROUTING_RULE_ID_ATTRIBUTE,
        ],
    },
    // `AWS::ApiGatewayV2::PortalProduct`: the id API Gateway v2 minted for the product, the
    // ARN it built around it and the instant it records the product was last changed at. That
    // service assigns the id when it makes the product, the ARN carries it, the instant is its
    // own clock's, and none of the three is a member of `CreatePortalProduct` or
    // `UpdatePortalProduct`.
    ReadOnlyProperties {
        resource_type: crate::state::provisioner::apigatewayv2_portal_products::APIGATEWAYV2_PORTAL_PRODUCT,
        read_only: &[
            crate::state::provisioner::PORTAL_PRODUCT_LAST_MODIFIED_ATTRIBUTE,
            crate::state::provisioner::PORTAL_PRODUCT_ARN_ATTRIBUTE,
            crate::state::provisioner::PORTAL_PRODUCT_ID_ATTRIBUTE,
        ],
    },
    // `AWS::ApiGatewayV2::ApiGatewayManagedOverrides`: the resource's own `Id`, which no call
    // of API Gateway v2 takes at all — the overrides are written onto resources that service
    // manages for the api, and each patch is addressed by the api and that resource's own
    // identifier.
    ReadOnlyProperties {
        resource_type: crate::state::provisioner::apigatewayv2_managed_overrides::APIGATEWAYV2_MANAGED_OVERRIDES,
        read_only: &[crate::state::provisioner::MANAGED_OVERRIDES_ID_ATTRIBUTE],
    },
    // The `AWS::AppSync::*` types, whose read-only properties are the identifiers, ARNs and
    // endpoints AWS AppSync ASSIGNS a resource as it makes it: that service takes no identifier
    // on any of these creates — it answers the one it minted — and builds every ARN and every
    // served address around it, so none of them is a member of a create or an update of the
    // type and a declaration stating one is deployed as though it had not.
    //
    // An EVENT API publishes the id AppSync minted, the ARN built on it and the `Dns` records of
    // the two endpoints it is served at; what a declaration states is the API's `Name`, its
    // `EventConfig`, its `OwnerContact` and its `Tags`.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_API,
        read_only: &["ApiArn", "ApiId", "Dns"],
    },
    // A CHANNEL NAMESPACE publishes the ARN AppSync builds for it under the API that holds it,
    // which carries that API's minted id; what a declaration states is the API, the namespace's
    // name, its handlers and its authorization modes.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_CHANNEL_NAMESPACE,
        read_only: &["ChannelNamespaceArn"],
    },
    // A GRAPHQL API publishes the same pair and the four addresses it is served at — the two
    // endpoints' urls and the DNS records they are built on.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_GRAPHQL_API,
        read_only: &[
            "ApiId",
            "Arn",
            "GraphQLDns",
            "GraphQLUrl",
            "RealtimeDns",
            "RealtimeUrl",
        ],
    },
    // The children of a GraphQL API each publish the ARN AppSync builds under that API, and a
    // pipeline function the `FunctionId` that service minted beside it. A data source's `Name`
    // and a function's are NOT read-only: each is what its create is made under.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_DATA_SOURCE,
        read_only: &["DataSourceArn"],
    },
    ReadOnlyProperties {
        resource_type: super::APPSYNC_RESOLVER,
        read_only: &["ResolverArn"],
    },
    ReadOnlyProperties {
        resource_type: super::APPSYNC_FUNCTION_CONFIGURATION,
        read_only: &["FunctionArn", "FunctionId"],
    },
    // An API KEY publishes the key AppSync GENERATED — which is both the value a caller
    // presents and the key's own id — and the ARN built on it; what a declaration states is the
    // API, the description and the expiry. The key's own ID is the one of the three this
    // emulator records this type's handler REFUSING a declaration for
    // ([`REFUSED_READ_ONLY_PROPERTIES`]), so it stays in the document for that refusal to be
    // made of; the key and the ARN beside it are ignored.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_API_KEY,
        read_only: &["ApiKey", APPSYNC_API_KEY_ID, "Arn"],
    },
    // One TYPE of an API's schema publishes its ARN and the `Name` and `Description` AppSync
    // reads off the definition the declaration states, which is why neither of those two is an
    // input ([`crate::state::provisioning::appsync_resources`] says the same of them).
    ReadOnlyProperties {
        resource_type: super::APPSYNC_TYPE,
        read_only: &["Description", "Name", "TypeArn"],
    },
    // The LINK of a source API into a Merged API publishes the association's own id, the ARN
    // built on it, and the id and ARN of each side of the link beside the state AppSync reports
    // the merge in; what a declaration states is the two APIs' identifiers, the description and
    // the merge type.
    ReadOnlyProperties {
        resource_type: super::APPSYNC_SOURCE_API_ASSOCIATION,
        read_only: &[
            "AssociationArn",
            "AssociationId",
            "MergedApiArn",
            "MergedApiId",
            "SourceApiArn",
            "SourceApiAssociationStatus",
            "SourceApiId",
        ],
    },
    // A custom DOMAIN publishes the endpoint AppSync serves it through, the hosted zone that
    // endpoint lives in and the ARN naming the domain, and the MAPPING of an API onto one
    // publishes the association's own identifier.
    ReadOnlyProperties {
        resource_type: crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME,
        read_only: &["AppSyncDomainName", "DomainNameArn", "HostedZoneId"],
    },
    ReadOnlyProperties {
        resource_type:
            crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME_API_ASSOCIATION,
        read_only: &["ApiAssociationIdentifier"],
    },
    // `AWS::LakeFormation::PrincipalPermissions`: the two halves of the grant's composite
    // primary identifier, which the type's handler computes from the principal and the
    // resource the declaration names and no create or update accepts.
    ReadOnlyProperties {
        resource_type:
            crate::state::provisioner::lake_formation_permissions::LAKEFORMATION_PRINCIPAL_PERMISSIONS,
        read_only: &[
            crate::state::provisioner::lake_formation_permissions::PRINCIPAL_IDENTIFIER_PROPERTY,
            crate::state::provisioner::lake_formation_permissions::RESOURCE_IDENTIFIER_PROPERTY,
        ],
    },
    // `AWS::SQS::Queue`: the two values Amazon SQS computes for a queue — the `QueueUrl` it
    // serves the queue at, which is also this type's primary identifier, and the `Arn` built
    // from it. Neither is a member of `CreateQueue` or `SetQueueAttributes`: a queue's
    // properties ARE its settable attributes, and these two are answered by a read of the
    // queue instead ([`crate::state::provisioner::application_services`] maps the rest).
    // `QueueUrl` is one of the two properties this emulator records a handler REFUSING
    // ([`REFUSED_READ_ONLY_PROPERTIES`]), so it stays in the document for that refusal to be
    // made of; the ARN is ignored, and the queue is created as though the declaration had not
    // carried it.
    ReadOnlyProperties {
        resource_type: super::SQS_QUEUE,
        read_only: &[SQS_QUEUE_ARN, SQS_QUEUE_URL],
    },
    // `AWS::SecretsManager::Secret`, `AWS::SecretsManager::ResourcePolicy` and
    // `AWS::SecretsManager::RotationSchedule` each publish ONE read-only property, `Id`: the
    // ARN Secrets Manager assigns the secret, which the type's own "Return values" section
    // publishes as its `Fn::GetAtt` attribute and no member of `CreateSecret`,
    // `PutResourcePolicy` or `RotateSecret` accepts. A secret's ARN ends in six characters
    // that service draws per secret, so nothing but that service could state it.
    ReadOnlyProperties {
        resource_type: super::SECRETSMANAGER_SECRET,
        read_only: &[SECRETSMANAGER_ID],
    },
    ReadOnlyProperties {
        resource_type: "AWS::SecretsManager::ResourcePolicy",
        read_only: &[SECRETSMANAGER_ID],
    },
    ReadOnlyProperties {
        resource_type: "AWS::SecretsManager::RotationSchedule",
        read_only: &[SECRETSMANAGER_ID],
    },
    // `AWS::Redshift::EventSubscription`: the six values Amazon Redshift ANSWERS for a
    // subscription and no member of `CreateEventSubscription` or `ModifyEventSubscription`
    // accepts — the account it belongs to, the name that service holds it under, its status,
    // the instant it was created, and the source and category lists as that service RESOLVED
    // them (the declaration states its own under `SourceIds` and `EventCategories`).
    ReadOnlyProperties {
        resource_type:
            crate::state::provisioner::redshift_event_subscriptions::REDSHIFT_EVENT_SUBSCRIPTION,
        read_only: &[
            "CustSubscriptionId",
            "CustomerAwsId",
            "EventCategoriesList",
            "SourceIdsList",
            "Status",
            "SubscriptionCreationTime",
        ],
    },
    // `AWS::SES::MultiRegionEndpoint`: the three values the Amazon SES API v2 ANSWERS for an
    // endpoint and no member of `CreateMultiRegionEndpoint` accepts — the `EndpointId` that
    // service drew for it, the provisioning `Status` it reports it in, and the instant it made
    // it.
    ReadOnlyProperties {
        resource_type: crate::state::provisioner::ses_v2_resources::SES_MULTI_REGION_ENDPOINT,
        read_only: &["CreatedTimestamp", "EndpointId", "Status"],
    },
    // `AWS::SES::ConfigurationSetEventDestination`: the destination's own `Id`, which is the
    // name it was created under — what the type's `Ref` returns — rather than a member of
    // `CreateConfigurationSetEventDestination`.
    ReadOnlyProperties {
        resource_type:
            crate::state::provisioner::ses_v2_resources::SES_CONFIGURATION_SET_EVENT_DESTINATION,
        read_only: &["Id"],
    },
    // `AWS::SES::VdmAttributes`: the identifier of the account's own VDM configuration, which
    // names the account rather than being a member of `PutAccountVdmAttributes`.
    ReadOnlyProperties {
        resource_type: crate::state::provisioner::ses_v2_resources::SES_VDM_ATTRIBUTES,
        read_only: &[
            crate::state::provisioner::ses_v2_resources::VDM_ATTRIBUTES_RESOURCE_ID_ATTRIBUTE,
        ],
    },
];

/// The one read-only property the `AWS::SecretsManager::*` types above publish.
const SECRETSMANAGER_ID: &str = "Id";

/// The id AWS AppSync mints for an API key, which `AWS::AppSync::ApiKey` publishes as a
/// read-only property and its handler refuses a declaration for
/// ([`REFUSED_READ_ONLY_PROPERTIES`]).
const APPSYNC_API_KEY_ID: &str = "ApiKeyId";

/// The two values Amazon SQS computes for a queue, which `AWS::SQS::Queue` publishes as its
/// read-only properties: the url that service serves the queue at and the ARN built from it.
const SQS_QUEUE_URL: &str = "QueueUrl";
const SQS_QUEUE_ARN: &str = "Arn";

/// The read-only properties a type's own HANDLER REFUSES a declaration for, rather than
/// ignoring — one row per type that has any.
///
/// A read-only property reaches no call of the type either way ([`without_read_only`] says
/// why), so whether the handler validates the model it was handed for one is the HANDLER's
/// own behaviour and cannot be derived from the schema: `AWS::SQS::Queue`'s handler refuses a
/// declaration that states the queue's own `QueueUrl` — the identity of a queue its create
/// would mint — while it ignores the `Arn` beside it, and `AWS::AppSync::ApiKey`'s refuses one
/// that states the `ApiKeyId` AWS AppSync mints while it ignores the key and the ARN beside it,
/// where the read-only properties of every other `AWS::AppSync::*` type are ignored. So this is
/// stated per type, the same way every other per-type fact about a provider is, and a type with
/// no row ignores every read-only property it carries.
///
/// A property named here must be one its type's row above carries: it is read-only first, and
/// refused second, which `a_refused_read_only_property_is_one_the_type_publishes` holds the
/// rows to.
pub const REFUSED_READ_ONLY_PROPERTIES: &[(&str, &[&str])] = &[
    (super::APPSYNC_API_KEY, &[APPSYNC_API_KEY_ID]),
    (super::SQS_QUEUE, &[SQS_QUEUE_URL]),
];

/// The properties of `resource_type` its schema marks read-only ([`READ_ONLY_PROPERTIES`]),
/// and the empty set for a type with no row.
pub fn read_only_properties(resource_type: &str) -> &'static [&'static str] {
    READ_ONLY_PROPERTIES
        .iter()
        .find(|row| row.resource_type == resource_type)
        .map_or(&[], |row| row.read_only)
}

/// The read-only properties of `resource_type` its own handler REFUSES a declaration for
/// ([`REFUSED_READ_ONLY_PROPERTIES`]), and the empty set for a type with no row.
pub fn refused_read_only_properties(resource_type: &str) -> &'static [&'static str] {
    REFUSED_READ_ONLY_PROPERTIES
        .iter()
        .find(|(row_type, _)| *row_type == resource_type)
        .map_or(&[], |(_, refused)| *refused)
}

/// `properties` as the document the owning service is asked to apply: the declaration
/// without any member its type's schema marks read-only.
///
/// Such a member is no input to any call of the type, so a deployment that carried it would
/// have nowhere to send it — and one that refused the declaration for it would refuse a
/// template the real service deploys. Dropping it is what makes the value the resource
/// carries the OWNING service's own, which is what every reader of the resource then
/// reports.
///
/// One read-only member is KEPT: the one its type's own handler refuses a declaration for
/// ([`REFUSED_READ_ONLY_PROPERTIES`]). That handler never sends it anywhere either — it makes
/// no call at all — but the document it validates is the one the declaration stated, so the
/// member it refuses has to still be in it.
///
/// A document that is not an object carries no member to drop, and a type with no row keeps
/// every member exactly as declared.
pub fn without_read_only(resource_type: &str, properties: Value) -> Value {
    let read_only = read_only_properties(resource_type);
    if read_only.is_empty() {
        return properties;
    }
    let refused = refused_read_only_properties(resource_type);
    let Value::Object(declared) = properties else {
        return properties;
    };
    Value::Object(
        declared
            .into_iter()
            .filter(|(property, _)| {
                !read_only.contains(&property.as_str()) || refused.contains(&property.as_str())
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::serde_json::json;

    /// RULE: a member a type's schema marks read-only is left out of the document the owning
    /// service is asked to apply, and every other member is carried exactly as declared — for
    /// a type whose read-only classification this emulator knows. A type with no row keeps
    /// every member, whatever it is called.
    ///
    /// The rows span what the rule generalises over: which read-only property is carried, how
    /// many at once, the form of its value, a document carrying none of them, a document that
    /// is not an object at all, and a type the catalogue holds no row for — including one
    /// whose own property set states a member another type marks read-only.
    #[test]
    fn a_read_only_property_is_left_out_of_the_deployed_document() {
        // (case, resource type, the declaration, the document the deployment applies).
        let rows: &[(&str, &str, Value, Value)] = &[
            (
                "an api carrying the read-only endpoint beside its own members",
                super::super::APIGATEWAYV2_API,
                json!({"Name": "an-api", "ProtocolType": "HTTP", "ApiEndpoint": "https://x"}),
                json!({"Name": "an-api", "ProtocolType": "HTTP"}),
            ),
            (
                "an api carrying both read-only properties, one of them not text",
                super::super::APIGATEWAYV2_API,
                json!({"Body": {"openapi": "3.0.1"}, "ApiEndpoint": "https://x", "ApiId": 7}),
                json!({"Body": {"openapi": "3.0.1"}}),
            ),
            (
                "an api carrying the read-only ARN of its own invoke surface",
                super::super::APIGATEWAYV2_API,
                json!({"Name": "an-api", "ExecuteApiArn": "arn:aws:execute-api:us-east-1:0:x"}),
                json!({"Name": "an-api"}),
            ),
            (
                "an api carrying none of them",
                super::super::APIGATEWAYV2_API,
                json!({"Name": "an-api", "ProtocolType": "WEBSOCKET"}),
                json!({"Name": "an-api", "ProtocolType": "WEBSOCKET"}),
            ),
            (
                "an api declaring no property document at all",
                super::super::APIGATEWAYV2_API,
                Value::Null,
                Value::Null,
            ),
            (
                "a type the catalogue holds no row for, whose own properties include a \
                 member another type marks read-only",
                super::super::APIGATEWAYV2_STAGE,
                json!({"ApiId": {"Ref": "Api"}, "StageName": "prod"}),
                json!({"ApiId": {"Ref": "Api"}, "StageName": "prod"}),
            ),
        ];
        for (case, resource_type, declared, applied) in rows {
            let deployed = without_read_only(resource_type, declared.clone());
            assert_eq!(
                &deployed, applied,
                "case {case:?}: expected the document the deployment applies, got {deployed:?}"
            );
        }
    }

    /// RULE: a read-only member its type's own handler REFUSES a declaration for is kept in
    /// the document that handler validates, while every other read-only member of the same
    /// type is dropped from it.
    ///
    /// The rows span what the rule generalises over: which type the declaration is of, which of
    /// that type's read-only members it carries, several of them at once, the form of the value,
    /// and a declaration carrying only the ones its handler ignores.
    #[test]
    fn a_read_only_property_a_handler_refuses_is_kept_for_that_refusal() {
        // (case, resource type, the declaration, the document the handler is handed).
        let rows: &[(&str, &str, Value, Value)] = &[
            (
                "a queue carrying the ARN its service computes",
                super::super::SQS_QUEUE,
                json!({"QueueName": "q", "Arn": "arn:aws:sqs:us-east-1:000000000000:q"}),
                json!({"QueueName": "q"}),
            ),
            (
                "a queue carrying the url its service serves it at",
                super::super::SQS_QUEUE,
                json!({"QueueName": "q", "QueueUrl": "https://example.invalid/000/q"}),
                json!({"QueueName": "q", "QueueUrl": "https://example.invalid/000/q"}),
            ),
            (
                "a queue carrying both, the ignored one stated as a document",
                super::super::SQS_QUEUE,
                json!({"VisibilityTimeout": 30, "Arn": {"Ref": "Other"}, "QueueUrl": 7}),
                json!({"VisibilityTimeout": 30, "QueueUrl": 7}),
            ),
            (
                "a queue carrying neither",
                super::super::SQS_QUEUE,
                json!({"QueueName": "q.fifo", "FifoQueue": true}),
                json!({"QueueName": "q.fifo", "FifoQueue": true}),
            ),
            (
                "an api key carrying the id AWS AppSync mints for it",
                super::super::APPSYNC_API_KEY,
                json!({"ApiId": "anapiid", "ApiKeyId": "da2-0123456789abcdefghijkl"}),
                json!({"ApiId": "anapiid", "ApiKeyId": "da2-0123456789abcdefghijkl"}),
            ),
            (
                "an api key carrying all three, the two ignored ones dropped",
                super::super::APPSYNC_API_KEY,
                json!({
                    "ApiId": "anapiid",
                    "Description": "d",
                    "ApiKey": "da2-0123456789abcdefghijkl",
                    "ApiKeyId": 7,
                    "Arn": {"Ref": "Other"},
                }),
                json!({"ApiId": "anapiid", "Description": "d", "ApiKeyId": 7}),
            ),
            (
                "an api key carrying only the two its handler ignores",
                super::super::APPSYNC_API_KEY,
                json!({"ApiId": "anapiid", "ApiKey": "da2-x", "Arn": "arn:aws:appsync:::x"}),
                json!({"ApiId": "anapiid"}),
            ),
        ];
        for (case, resource_type, declared, handled) in rows {
            let deployed = without_read_only(resource_type, declared.clone());
            assert_eq!(
                &deployed, handled,
                "case {case:?}: expected the document the handler is handed, got {deployed:?}"
            );
        }
    }

    /// RULE: a property a type's handler refuses is one that type's schema marks read-only —
    /// it is read-only first and refused second, so every row of the refusal catalogue names a
    /// property the type's own read-only row carries.
    #[test]
    fn a_refused_read_only_property_is_one_the_type_publishes() {
        for (resource_type, refused) in REFUSED_READ_ONLY_PROPERTIES {
            let read_only = read_only_properties(resource_type);
            for property in *refused {
                assert!(
                    read_only.contains(property),
                    "case {resource_type:?}: expected the refused {property:?} to be one of \
                     the type's read-only properties {read_only:?}"
                );
            }
        }
    }
}
