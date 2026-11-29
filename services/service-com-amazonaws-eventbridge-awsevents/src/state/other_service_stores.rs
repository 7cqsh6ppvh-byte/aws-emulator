// SPDX-License-Identifier: CC0-1.0

//! The stores of the OTHER services in this same shared engine, each reached
//! through that service's own state accessor.
//!
//! What EventBridge needs of another service is sometimes a RECORD rather than a
//! call: the documents that decide a delivery, the series its metrics live in, the
//! roles a target names. Every one of them is read where that service keeps it —
//! the very records its own operations wrote and report — so this service never
//! holds a second opinion about another's state. `None` from any of these is an
//! engine with that service not mounted, which is evidence of nothing.
//!
//! Moved out of `crate::state` unchanged, so one file holds one concern.

/// The IAM store a target's `RoleArn` is resolved against.
///
/// It is the IAM service's OWN state struct, reached through the SAME shared
/// engine this service's store lives in, so EventBridge reads the very records
/// `CreateRole`, `PutRolePolicy` and `AttachRolePolicy` wrote rather than a
/// second copy of them.
pub type IamState =
    ::service_com_amazonaws_iam_awsidentitymanagementv20100508::ComAmazonawsIamAwsidentitymanagementv20100508State;

/// The IAM store in the SAME shared engine, which is where the account's roles
/// live. `None` means the engine carries no such store — a deployment with no
/// IAM to ask, which is evidence of nothing.
pub fn iam_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<IamState>> {
    ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state::service_state(engine)
}

/// The CloudWatch store EventBridge's own metrics live in.
///
/// It is the CloudWatch service's OWN state struct, reached through the SAME
/// shared engine this service's store lives in, so what EventBridge counts is
/// what `ListMetrics` and `GetMetricStatistics` report.
pub type CloudWatchState =
    ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::ComAmazonawsCloudwatchGraniteserviceversion20100801State;

/// The CloudWatch store in the SAME shared engine. `None` means the engine
/// carries no such store — a deployment with no CloudWatch to count on.
pub fn cloudwatch_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<CloudWatchState>> {
    ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::service_state(engine)
}

/// The Amazon SQS store a QUEUE target's own documents are read from.
///
/// It is the Amazon SQS service's OWN state struct, reached through the SAME
/// shared engine this service's store lives in, so what decides a delivery is the
/// very `Policy` and `KmsMasterKeyId` that queue's `CreateQueue` and
/// `SetQueueAttributes` wrote rather than a second copy of them.
pub type SqsState = ::service_com_amazonaws_sqs_amazonsqs::state::ComAmazonawsSqsAmazonsqsState;

/// The Amazon SQS store in the SAME shared engine, which is where the account's
/// queues live. `None` means the engine carries no such store — a deployment with
/// no Amazon SQS to deliver to, which is evidence of nothing.
pub fn sqs_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<SqsState>> {
    ::service_com_amazonaws_sqs_amazonsqs::state::service_state(engine)
}

/// The identity of ONE CloudWatch series, as CloudWatch's own store keys it: the
/// namespace, the metric name and the dimension set together.
pub type MetricSeriesKey =
    ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state::MetricKey;

/// The Glue store a rule's WORKFLOW target is delivered to.
///
/// It is the Glue service's OWN state struct, reached through the SAME shared
/// engine this service's store lives in, so a delivery is counted against the
/// very EVENT trigger `CreateTrigger` wrote and the run it starts is the one
/// `GetWorkflowRuns` reports. Glue publishes no API for the ingress EventBridge
/// uses — the action a target's role carries is `glue:notifyEvent`, which no
/// operation of the Glue model serves — so the delivery reaches that store
/// directly, the way this service's own metrics reach CloudWatch's
/// ([`count_rule_metric`]).
pub type GlueState = ::service_com_amazonaws_glue_awsglue::ComAmazonawsGlueAwsglueState;

/// The Glue store in the SAME shared engine, which is where a workflow and its
/// triggers live. `None` means the engine carries no such store — a deployment
/// with no Glue to deliver to, which is evidence of nothing.
pub fn glue_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<GlueState>> {
    ::service_com_amazonaws_glue_awsglue::state::service_state(engine)
}

/// The AppSync store, for the same reason the Glue one above is reached: a rule
/// target that is a field of an AppSync GraphQL API is delivered to by EXECUTING
/// the target's own GraphQL operation on that API, and the API's `GRAPHQL`
/// endpoint is a socket that service serves per API rather than a route of this
/// emulator's front door — so there is no address to make a request at, and the
/// operation is handed to the very code that endpoint serves
/// (`crate::ops::put_events::app_sync`), reading and writing the records that
/// service's own operations do.
pub type AppSyncState =
    ::service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::ComAmazonawsAppsyncAwsdeepdishcontrolplaneserviceState;

/// The AppSync store in the SAME shared engine, which is where a GraphQL API, its
/// resolvers and the endpoints it is served on live. `None` means the engine
/// carries no such store — a deployment with no AppSync to deliver to, which is
/// evidence of nothing.
pub fn appsync_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<AppSyncState>> {
    ::service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state::service_state(engine)
}
