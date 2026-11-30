// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-credentialbroker-awstesseradataplane service.

/// Per-service state for com-amazonaws-credentialbroker-awstesseradataplane. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsCredentialbrokerAwstesseradataplaneState {
    // TODO: add service-specific state fields
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsCredentialbrokerAwstesseradataplaneState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsCredentialbrokerAwstesseradataplaneState>)
}
