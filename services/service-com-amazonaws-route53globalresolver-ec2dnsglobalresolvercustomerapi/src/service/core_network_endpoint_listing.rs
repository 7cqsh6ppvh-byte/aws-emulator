// SPDX-License-Identifier: CC0-1.0

//! Serving `ListCoreNetworkEndpoints` off its own query-string binding.
//!
//! The reason this operation is not served by the generated walk, and the gate that serves it
//! instead, are stated once in [`super::query_bound_listing`]; this file is only the instance
//! for this operation — which input binding it is fronted with
//! ([`crate::ops::list_core_network_endpoints::input_from_query`]).

use std::sync::Arc;

use super::query_bound_listing::QueryBoundListing;

/// The operation this gate fronts.
type Listing<Eng> = crate::ops::list_core_network_endpoints::ListCoreNetworkEndpoints<Eng>;

/// `ListCoreNetworkEndpoints` served off its own query-string binding.
pub(crate) type ListCoreNetworkEndpointsFromQuery<Eng> = QueryBoundListing<Listing<Eng>>;

/// Build the gate from the shared engine.
pub(crate) fn serving<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
) -> ListCoreNetworkEndpointsFromQuery<Eng> {
    QueryBoundListing::new(
        Listing::new(engine),
        crate::ops::list_core_network_endpoints::input_from_query,
    )
}
