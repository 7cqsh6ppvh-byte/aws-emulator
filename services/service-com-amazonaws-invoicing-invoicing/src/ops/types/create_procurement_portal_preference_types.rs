// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached only by the `create_procurement_portal_preference` operation.
//!
//! This file is HAND-WRITTEN at a generated path, and the `@generated` marker is absent on
//! purpose: the published model snapshot beside it is kept EXACTLY as shipped, and this
//! operation's input names a portal by a `ProcurementPortalName`, whose value set the
//! service accepts two more portals in than the snapshot declares, so the input is declared
//! from the small overlay model `smithy-model/local-additions.json` instead (see
//! `smithy-model/LOCAL-ADDITIONS.md`). The overlay restates this request against the
//! snapshot's own target shapes, so every other part of it — the member names, the
//! `@required` markings, the string bounds and patterns, the list lengths, the
//! `@idempotencyToken` — is captured exactly as the snapshot spells it, and only that one
//! value set is the service's. Nothing about the wire is hand-written here: the member
//! names, the shape ids and the constraints all come from a model file.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-invoicing-invoicing.json");

/// The create's input, declared from the overlay model — the shape whose
/// `ProcurementPortalName` member reaches the one enum the snapshot declares narrower than
/// the service accepts (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.invoicing#CreateProcurementPortalPreferenceRequest",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct CreateProcurementPortalPreferenceInput {
    pub procurement_portal_name: String,
    pub buyer_domain: String,
    pub buyer_identifier: String,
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

#[smithy_macros::smithy(shape = "com.amazonaws.invoicing#CreateProcurementPortalPreferenceResponse")]
#[derive(Debug, Clone, Default)]
pub struct CreateProcurementPortalPreferenceOutput {
    pub procurement_portal_preference_arn: String,
}
