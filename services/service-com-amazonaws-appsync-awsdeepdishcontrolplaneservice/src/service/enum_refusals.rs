// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE this service states a value outside a modelled enumerated type's value set
//! in, for the members whose refusal AppSync words ITSELF.
//!
//! A refusal of this service is stated in one of two voices (the rule the crate's
//! `aws_worded_refusals` suite holds the whole surface to): a member whose refusal AppSync
//! words itself takes that sentence, and a member whose refusal is the generic CONSTRAINT
//! REPORT takes the report the validating walk builds. Which of the two a member takes is a
//! property of the MEMBER and of the OPERATION carrying it, so one shape reached by two
//! operations can take one voice on each — and the same member can be worded differently by
//! two operations ([`metricsConfig`](WORDED), which names the resolver on a resolver
//! operation and the data source on a data-source one).
//!
//! Every sentence below is AppSync's own, fixed text: it names neither the member path the
//! walk reports, nor the permitted value set, nor the rejected value — so nothing of the
//! request reaches the message. They answer under the service's own `BadRequestException`
//! (400), the one client-input error each of these operations models
//! (`smithy_query(query="operation", operation="CreateDataSource,UpdateDataSource,
//! CreateResolver,UpdateResolver,CreateFunction,UpdateFunction,ListGraphqlApis,
//! CreateGraphqlApi,UpdateGraphqlApi,AssociateSourceGraphqlApi,UpdateSourceApiAssociation,
//! AssociateMergedGraphqlApi")` — rather than under the validating layer's own code, which
//! names a shape this model binds nowhere.
//!
//! A member absent from the table below keeps the report the walk builds, under the code
//! that layer answers with (`super::without_rejected_enum_values`): the voice a member
//! takes is not derivable from the model, so a member whose sentence this service is not
//! known to state is left as the layer states it rather than given an invented one.

use aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use smithy_server_runtime::Refused;

/// One member whose refusal for a value outside its enumerated value set AppSync words
/// itself, on the operations that word it that way.
#[derive(Clone, Copy, Debug)]
struct Worded {
    /// The path the validating walk reports the offending member at — the whole path, so a
    /// nested member is matched where it sits and a top-level member of the same name is
    /// not.
    path: &'static str,
    /// The operations stating this sentence for that member, by the name the model gives
    /// them; empty when every operation carrying the member states it alike.
    operations: &'static [&'static str],
    /// AppSync's sentence for that member: fixed text, nothing from the request.
    sentence: &'static str,
}

impl Worded {
    /// Whether this entry covers `operation` — the operation the request named, or `None`
    /// where the refusal reaches the seam with no operation in hand, which only the
    /// operation-independent entries can answer.
    fn covers(&self, operation: Option<&str>) -> bool {
        self.operations.is_empty()
            || operation.is_some_and(|named| self.operations.contains(&named))
    }
}

/// The resolver operations and the data-source operations, which word the one
/// `metricsConfig` member differently: a resolver's own opt-in targets
/// `ResolverLevelMetricsConfig` and a data source's `DataSourceLevelMetricsConfig`
/// (`smithy_query(query="operation", operation="CreateResolver,UpdateResolver,
/// CreateDataSource,UpdateDataSource")`), and AppSync names the resource in the sentence.
const RESOLVER_WRITES: &[&str] = &["CreateResolver", "UpdateResolver"];
const DATA_SOURCE_WRITES: &[&str] = &["CreateDataSource", "UpdateDataSource"];

/// The operations that FILTER a listing by an enumerated member, where the sentence states
/// the value as a filter input rather than as a property being written
/// (`ListGraphqlApis$apiType` / `$owner`, both `@httpQuery`).
const GRAPHQL_API_LISTING: &[&str] = &["ListGraphqlApis"];

/// The operation that WRITES a GraphQL API's own type, which states that member as a
/// specification rather than as a filter (`CreateGraphqlApi$apiType`; `UpdateGraphqlApi`
/// carries no such member).
const GRAPHQL_API_CREATE: &[&str] = &["CreateGraphqlApi"];

/// The operations that STORE a definition and so carry an `AppSyncRuntime` for it
/// (`smithy_query(query="operation", operation="CreateFunction,UpdateFunction,
/// CreateResolver,UpdateResolver")`), which diagnose the runtime in the service's own
/// words.
///
/// The data-plane operation that carries one instead states the validating layer's own
/// constraint report under its own modelled client error
/// (`super::EVALUATING_OPERATIONS`), which is the voice that surface refuses a member's
/// value set in.
const RUNTIME_WRITES: &[&str] = &[
    "CreateFunction",
    "UpdateFunction",
    "CreateResolver",
    "UpdateResolver",
];

/// Every member whose enum refusal AppSync words itself, with the sentence it states.
///
/// The members are the model's (`smithy_query(query="shape",
/// shape="RelationalDatabaseDataSourceConfig,AppSyncRuntime,SyncConfig,
/// SourceApiAssociationConfig,EnhancedMetricsConfig")` and the operation inputs above); the
/// SENTENCES are the service's own vocabulary, which nothing in the model states — AppSync
/// words no two of them alike, so each is carried as the one sentence that member takes
/// rather than derived from a pattern.
const WORDED: &[Worded] = &[
    // The kind of relational source a data source reaches, which has one declared value
    // (`RelationalDatabaseSourceType`: `RDS_HTTP_ENDPOINT`).
    Worded {
        path: "relationalDatabaseConfig.relationalDatabaseSourceType",
        operations: &[],
        sentence: "Invalid relational database source type",
    },
    // The runtime a request names for the code it STORES (`RuntimeName`: `APPSYNC_JS`):
    // the service diagnoses the runtime as unsupported rather than reciting the set. The
    // data-plane operation that EVALUATES code recites the set instead
    // ([`RUNTIME_WRITES`]).
    Worded {
        path: "runtime.name",
        operations: RUNTIME_WRITES,
        sentence: "The provided runtime is not supported.",
    },
    // A sync configuration's two strategies, each stated as a value that has to be of that
    // strategy's own type (`SyncConfig$conflictHandler` / `$conflictDetection`).
    Worded {
        path: "syncConfig.conflictHandler",
        operations: &[],
        sentence: "Conflict Handler specified must be a valid Conflict Handler type.",
    },
    Worded {
        path: "syncConfig.conflictDetection",
        operations: &[],
        sentence: "Conflict Detection specified must be a valid Conflict Detection type.",
    },
    // The merging option a source-API association carries, stated by the TYPE's name
    // (`SourceApiAssociationConfig$mergeType`, reached alike by every association
    // operation) and with no full stop, which this sentence does not carry.
    Worded {
        path: "sourceApiAssociationConfig.mergeType",
        operations: &[],
        sentence: "Invalid MergeType value",
    },
    // The three members of an API's enhanced-metrics configuration, each named by the
    // LABEL AppSync states that member under, which is not uniformly the member's own
    // name: the data-source behaviour keeps its plural, while the resolver behaviour and
    // the operation-level opt-in are stated a plural short of it
    // ([`super::REFUSAL_LABELS`] carries the same vocabulary for the refusals stated from
    // the member name).
    Worded {
        path: "enhancedMetricsConfig.dataSourceLevelMetricsBehavior",
        operations: &[],
        sentence: "Invalid dataSourceLevelMetricsBehavior given.",
    },
    Worded {
        path: "enhancedMetricsConfig.resolverLevelMetricsBehavior",
        operations: &[],
        sentence: "Invalid resolverLevelMetricBehavior given.",
    },
    Worded {
        path: "enhancedMetricsConfig.operationLevelMetricsConfig",
        operations: &[],
        sentence: "Invalid operationLevelMetricConfig given.",
    },
    // A resolver's kind (`ResolverKind`), stated by the RESOURCE the kind belongs to.
    Worded {
        path: "kind",
        operations: RESOLVER_WRITES,
        sentence: "Invalid Resolver kind.",
    },
    // The authorization an HTTP data source's endpoint requires
    // (`AuthorizationConfig$authorizationType`, one declared value `AWS_IAM`), stated in
    // the service's form for a member whose value it will not take: the member named in
    // the service's own words, and the documentation pointed at.
    Worded {
        path: "httpConfig.authorizationConfig.authorizationType",
        operations: &[],
        sentence: "The AuthorizationType is invalid. Please refer to the documentation for \
                   more details.",
    },
    // The KIND of backend a data source reaches (`DataSourceType`), stated as the kind
    // itself: scoped to the data-source operations, because another surface's `type`
    // member names another enumerated type altogether (an API cache's).
    Worded {
        path: "type",
        operations: DATA_SOURCE_WRITES,
        sentence: "Invalid data source type",
    },
    // The one member two surfaces word differently: a resource's own metrics opt-in names
    // the resource it opts in.
    Worded {
        path: "metricsConfig",
        operations: RESOLVER_WRITES,
        sentence: "Invalid metricsConfig for resolver given.",
    },
    Worded {
        path: "metricsConfig",
        operations: DATA_SOURCE_WRITES,
        sentence: "Invalid metricsConfig for data source given.",
    },
    // The two enumerated FILTERS of the GraphQL API listing, each stated as a filter input.
    Worded {
        path: "apiType",
        operations: GRAPHQL_API_LISTING,
        sentence: "Invalid api type filter input.",
    },
    Worded {
        path: "owner",
        operations: GRAPHQL_API_LISTING,
        sentence: "Invalid owner input.",
    },
    // The same member on the create, where it is the type being SPECIFIED rather than a
    // filter — so the sentence is the service's other one for it.
    Worded {
        path: "apiType",
        operations: GRAPHQL_API_CREATE,
        sentence: "Invalid API type specified.",
    },
];

/// AppSync's own refusal for the first of `violations` that is a value outside an
/// enumerated value set at a member this service words itself, for a request that named
/// `operation`.
///
/// `None` when no violation is such a member's value set, which leaves every other refusal
/// — a value set this service words no sentence for among them — to the wordings the rest
/// of the service states.
pub(super) fn stated(operation: Option<&str>, violations: &[Violation]) -> Option<Refused> {
    violations.iter().find_map(|violation| {
        if !matches!(violation.kind, ViolationKind::EnumValue(_)) {
            return None;
        }
        let worded = WORDED
            .iter()
            .find(|worded| worded.path == violation.path && worded.covers(operation))?;
        Some(Refused {
            code: super::BAD_REQUEST_CODE.to_string(),
            message: worded.sentence.to_string(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation of `path`, over `value`, for a value outside `permitted`.
    fn outside_the_set(path: &str, value: &str, permitted: &[&str]) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::EnumValue(
                permitted.iter().map(|value| (*value).to_string()).collect(),
            ),
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// RULE: a member this service words takes its sentence under the modelled client
    /// error, and the sentence states nothing of the request.
    #[test]
    fn a_worded_member_states_the_services_sentence() {
        for worded in WORDED {
            let operation = worded.operations.first().copied();
            let violations = vec![outside_the_set(worded.path, "NOT_A_VALUE", &["ONE", "TWO"])];
            let refused = stated(operation, &violations);
            assert_eq!(
                refused,
                Some(Refused {
                    code: super::super::BAD_REQUEST_CODE.to_string(),
                    message: worded.sentence.to_string(),
                }),
                "case {:?} on {operation:?}: expected the member's own sentence, got {refused:?}",
                worded.path
            );
        }
    }

    /// RULE's edge: the table answers for the member's value SET only, and only on the
    /// operations that word it — another class at the same member, and another operation
    /// where the sentence is one operation's own, are left to the rest of the service.
    #[test]
    fn only_a_worded_members_value_set_takes_a_sentence() {
        let other_class = vec![Violation {
            path: "metricsConfig".to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        }];
        for (case, operation, violations) in [
            (
                "another class at a worded member",
                Some("CreateResolver"),
                other_class,
            ),
            (
                "a member no sentence is stated for",
                Some("CreateGraphqlApi"),
                vec![outside_the_set(
                    "authenticationType",
                    "NOT_AN_AUTH_TYPE",
                    &["API_KEY"],
                )],
            ),
            (
                "an operation that words the member differently",
                Some("CreateDataSource"),
                vec![outside_the_set("kind", "NOT_A_KIND", &["UNIT", "PIPELINE"])],
            ),
            (
                "an operation-specific member with no operation in hand",
                None,
                vec![outside_the_set("owner", "NOT_AN_OWNER", &["CURRENT_ACCOUNT"])],
            ),
        ] {
            let refused = stated(operation, &violations);
            assert!(
                refused.is_none(),
                "case {case:?}: expected no sentence of this table's, got {refused:?}"
            );
        }
    }

    /// RULE: one member can take two sentences, one per operation, so the table is keyed by
    /// the member AND the operation.
    #[test]
    fn one_member_takes_each_operations_own_sentence() {
        for (operation, expected) in [
            ("CreateResolver", "Invalid metricsConfig for resolver given."),
            ("UpdateResolver", "Invalid metricsConfig for resolver given."),
            (
                "CreateDataSource",
                "Invalid metricsConfig for data source given.",
            ),
            (
                "UpdateDataSource",
                "Invalid metricsConfig for data source given.",
            ),
        ] {
            let violations = vec![outside_the_set(
                "metricsConfig",
                "NOT_A_STATE",
                &["ENABLED", "DISABLED"],
            )];
            let refused = stated(Some(operation), &violations);
            assert_eq!(
                refused.map(|refused| refused.message),
                Some(expected.to_string()),
                "case {operation:?}: expected that operation's own sentence"
            );
        }
    }
}
