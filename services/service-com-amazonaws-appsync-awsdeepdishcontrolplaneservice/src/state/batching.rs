// SPDX-License-Identifier: CC0-1.0

//! The BATCHING a resolver or a function is written with: the member that asks for it, the
//! data source that provides it, and the refusal for a definition that asks for it anywhere
//! else.
//!
//! `maxBatchSize` is "The maximum batching size for a resolver"
//! (`CreateResolverRequest$maxBatchSize`, `CreateFunctionRequest$maxBatchSize`), modelled
//! `@range` 0..2000 with a default of `0`
//! (`smithy_query(query="shape", shape="MaxBatchSize")`) — so `0` is the member's own
//! default, i.e. no batching asked for, and any value above it asks AppSync to invoke the
//! data source for several field resolutions at once ([`asks_for_batching`]).
//!
//! Being invoked for several resolutions at once is a property of the BACKEND: only a data
//! source whose type is a function AppSync calls can be handed a batch of them —
//! `AWS_LAMBDA`, "the data source is an Lambda function" (`DataSource$type`,
//! [`BATCHING_DATA_SOURCE_TYPE`]) — and this emulator's own execution path reads the member
//! on exactly that invocation (`crate::service::graphql_api::execution`). Every other type
//! names a store or an endpoint AppSync reads one resolution at a time, so a definition that
//! asks for batching against one asks for something that backend cannot do:
//! [`MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE`] is AppSync's fixed sentence for it, carried by the
//! `BadRequestException` (HTTP 400) every operation that writes the member models, and the
//! refusal comes before anything is stored — so a refused write leaves the resolver or the
//! function exactly as it was, which is what a later read and a later listing report.
//!
//! The rule is over the MEMBER and the data source the definition resolves against, so it
//! holds for every operation that writes one (`CreateFunction`, `UpdateFunction`,
//! `CreateResolver`, `UpdateResolver`): a definition that names no data source at all — a
//! pipeline resolver, which resolves through its functions — names none that could batch,
//! the same reading [`crate::state::versioned_data_source_refusal`] makes of the sync
//! configuration.

use super::DataSourceRecord;

/// The `DataSourceType` AppSync invokes in BATCHES: the type whose backend is a function of
/// the account's, which is the one backend several field resolutions can be handed to at
/// once. Source: the `DataSourceType` enum
/// (`smithy_query(query="shape", shape="DataSourceType")`).
pub const BATCHING_DATA_SOURCE_TYPE: &str = "AWS_LAMBDA";

/// The text a `BadRequestException` (HTTP 400) carries for a definition asking for batching
/// against a data source that cannot be batched: AppSync's fixed sentence, which names
/// nothing of the request that asked for it.
pub const MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE: &str =
    "maxBatchSize is not supported for this data source.";

/// Whether `max_batch_size` ASKS for batched invocation: any size above the member's own
/// default of `0`, which is what "no batching" is modelled as (see the module docs).
///
/// A value below the modelled range never reaches this reading — the operation refuses a
/// `maxBatchSize` outside `MaxBatchSize`'s `@range` before the data source is resolved — so
/// what is read here is a size the range admits.
pub fn asks_for_batching(max_batch_size: i32) -> bool {
    max_batch_size > 0
}

/// Whether `data_source` is invoked in batches, i.e. whether batching can be asked for
/// against it at all ([`BATCHING_DATA_SOURCE_TYPE`]).
fn is_batched(data_source: &DataSourceRecord) -> bool {
    data_source.r#type == BATCHING_DATA_SOURCE_TYPE
}

/// The refusal text for a definition that asks for batching against a data source that does
/// not provide it, or `None` for one that asks for none or names a data source that does.
///
/// `data_source` is the data source the resolver or the function resolves against as its API
/// holds it, and `None` where the definition names none.
pub fn max_batch_size_refusal(
    max_batch_size: i32,
    data_source: Option<&DataSourceRecord>,
) -> Option<String> {
    if !asks_for_batching(max_batch_size) {
        return None;
    }
    (!data_source.is_some_and(is_batched)).then(|| MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::DATA_SOURCE_TYPE_VALUES;

    /// A stored data source of `type`, carrying no configuration: the rule reads the TYPE and
    /// nothing else.
    fn data_source(r#type: &str) -> DataSourceRecord {
        DataSourceRecord {
            name: "items".to_string(),
            arn: "arn:aws:appsync:us-west-2:000000000000:apis/abc/datasources/items".to_string(),
            description: None,
            r#type: r#type.to_string(),
            service_role_arn: None,
            dynamodb_config: None,
            lambda_config: None,
            elasticsearch_config: None,
            open_search_service_config: None,
            http_config: None,
            relational_database_config: None,
            event_bridge_config: None,
            metrics_config: None,
        }
    }

    /// The sizes a definition can ask for inside the modelled range: the published maximum,
    /// the smallest size that asks for batching at all, and one between them. Source:
    /// `smithy_query(query="shape", shape="MaxBatchSize")` — `@range` 0..2000.
    const BATCHED_SIZES: &[i32] = &[1, 999, 2_000];

    /// RULE: batching asked for against a data source of any type but the batched one is
    /// refused, and so is batching asked for by a definition naming no data source.
    ///
    /// The rows cover EVERY `DataSourceType` the model declares except the batched one, each
    /// at each size inside the range that asks for batching.
    #[test]
    fn batching_against_an_unbatched_data_source_is_refused() {
        for r#type in DATA_SOURCE_TYPE_VALUES
            .iter()
            .filter(|value| **value != BATCHING_DATA_SOURCE_TYPE)
        {
            let held = data_source(r#type);
            for size in BATCHED_SIZES {
                let refusal = max_batch_size_refusal(*size, Some(&held));
                assert_eq!(
                    refusal.as_deref(),
                    Some(MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE),
                    "case a {type} data source at maxBatchSize {size}: expected \
                     {MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE:?}, got {refusal:?}"
                );
            }
        }
        for size in BATCHED_SIZES {
            let refusal = max_batch_size_refusal(*size, None);
            assert_eq!(
                refusal.as_deref(),
                Some(MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE),
                "case no data source at all at maxBatchSize {size}: expected \
                 {MAX_BATCH_SIZE_UNSUPPORTED_MESSAGE:?}, got {refusal:?}"
            );
        }
    }

    /// RULE's other half: batching against the batched data source is served at every size
    /// the range admits, and a definition asking for none is served against every type —
    /// against no data source at all included.
    #[test]
    fn batching_against_the_batched_data_source_and_asking_for_none_are_served() {
        let batched = data_source(BATCHING_DATA_SOURCE_TYPE);
        for size in BATCHED_SIZES {
            let refusal = max_batch_size_refusal(*size, Some(&batched));
            assert!(
                refusal.is_none(),
                "case the batched data source at maxBatchSize {size}: expected no refusal, \
                 got {refusal:?}"
            );
        }
        for r#type in DATA_SOURCE_TYPE_VALUES {
            let held = data_source(r#type);
            let refusal = max_batch_size_refusal(0, Some(&held));
            assert!(
                refusal.is_none(),
                "case a {type} data source asking for no batching: expected no refusal, got \
                 {refusal:?}"
            );
        }
        let refusal = max_batch_size_refusal(0, None);
        assert!(
            refusal.is_none(),
            "case no data source asking for no batching: expected no refusal, got {refusal:?}"
        );
    }
}
