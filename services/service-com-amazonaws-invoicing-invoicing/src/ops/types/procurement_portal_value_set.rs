// SPDX-License-Identifier: CC0-1.0

//! The one request that NAMES a procurement portal, as the request boundary reads it:
//! the modelled shape, declared from the overlay model beside the snapshot so the
//! `ProcurementPortalName` member admits every portal this service serves.
//!
//! WHY this declaration exists. The model snapshot in `smithy-model/` is kept exactly as
//! shipped and declares a NARROWER `ProcurementPortalName` value set than the service
//! onboards (`smithy-model/LOCAL-ADDITIONS.md` states which portals and on what evidence),
//! and the constraint walk in front of a handler refuses a value outside the set the
//! request's own schema carries. So this request is declared from the overlay model
//! (`smithy-model/local-additions.json`), which restates the snapshot's own member list,
//! `@required` markings, string bounds and patterns, list lengths and `@idempotencyToken`
//! and carries the whole value set on the one enum. Nothing about the wire is
//! hand-written: the shape id, the member names and every constraint come from that file,
//! and the value set a refusal advertises is the order the overlay declares it in.
//!
//! WHY it is declared HERE rather than beside the rendered copy of the shape. Every file
//! under `types/` that carries `@generated` is rewritten from the snapshot by a model
//! update, which takes the overlay declaration back off; this module is hand-written, so
//! an update neither overwrites nor deletes it. Its `mod` line lives in
//! `src/ops/types_local/mod.rs` for the same reason — `types/mod.rs` carries
//! `@generated`.
//!
//! The request converts into the modelled input every other layer of this crate speaks
//! ([`BoundaryCreateProcurementPortalPreferenceInput::into_modelled`]), so the handler
//! holds the modelled shape from its first line on.
#![allow(unused_imports)]

// The shapes this request's members target are the MODELLED ones, rendered from the
// snapshot beside the other generated types, so they read and write exactly the types
// every other shape of this crate does. Reached by their absolute path rather than
// through `super`, because this module is declared from `crate::service::types_local` —
// the module a model update does not rewrite — rather than from the generated
// `types/mod.rs`.
use crate::ops::types::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// `CreateProcurementPortalPreferenceRequest` as the boundary reads it: the modelled
/// request with the whole `ProcurementPortalName` value set on its portal member.
#[smithy_macros::smithy(
    shape = "com.amazonaws.invoicing#CreateProcurementPortalPreferenceRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct BoundaryCreateProcurementPortalPreferenceInput {
    pub procurement_portal_name: String,
    pub buyer_domain: String,
    pub buyer_identifier: String,
    pub einvoice_delivery_email: Option<String>,
    pub supplier_domain: String,
    pub supplier_identifier: String,
    pub selector: Option<ProcurementPortalPreferenceSelector>,
    pub procurement_portal_shared_secret: Option<String>,
    pub procurement_portal_instance_endpoint: Option<String>,
    pub test_env_preference: Option<TestEnvPreferenceInput>,
    pub einvoice_delivery_enabled: bool,
    pub einvoice_delivery_preference: Option<EinvoiceDeliveryPreference>,
    pub purchase_order_retrieval_enabled: bool,
    pub marketplace_punch_out_enabled: Option<bool>,
    pub marketplace_punch_out_preference: Option<MarketplacePunchOutPreference>,
    pub contacts: Vec<Contact>,
    pub resource_tags: Option<Vec<ResourceTag>>,
    pub client_token: Option<String>,
}

impl BoundaryCreateProcurementPortalPreferenceInput {
    /// This request as the modelled input the handler serves.
    pub fn into_modelled(self) -> CreateProcurementPortalPreferenceInput {
        CreateProcurementPortalPreferenceInput {
            procurement_portal_name: self.procurement_portal_name,
            buyer_domain: self.buyer_domain,
            buyer_identifier: self.buyer_identifier,
            einvoice_delivery_email: self.einvoice_delivery_email,
            supplier_domain: self.supplier_domain,
            supplier_identifier: self.supplier_identifier,
            selector: self.selector,
            procurement_portal_shared_secret: self.procurement_portal_shared_secret,
            procurement_portal_instance_endpoint: self.procurement_portal_instance_endpoint,
            test_env_preference: self.test_env_preference,
            einvoice_delivery_enabled: self.einvoice_delivery_enabled,
            einvoice_delivery_preference: self.einvoice_delivery_preference,
            purchase_order_retrieval_enabled: self.purchase_order_retrieval_enabled,
            marketplace_punch_out_enabled: self.marketplace_punch_out_enabled,
            marketplace_punch_out_preference: self.marketplace_punch_out_preference,
            contacts: self.contacts,
            resource_tags: self.resource_tags,
            client_token: self.client_token,
        }
    }
}
