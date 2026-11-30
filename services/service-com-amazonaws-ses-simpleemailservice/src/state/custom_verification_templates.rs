// SPDX-License-Identifier: CC0-1.0

//! This surface's view of the ACCOUNT's custom verification email templates.
//!
//! The store beside this module
//! ([`super::ComAmazonawsSesSimpleemailserviceState::custom_verification_email_templates`]) is
//! this API's VIEW of one account-wide set of custom verification email templates, which lives
//! in the shared engine as
//! [`::service_common::ses_custom_verification_templates::SesCustomVerificationEmailTemplateDirectory`]
//! and which the SES v2 surface records into and reads as well: such a template belongs to the
//! ACCOUNT rather than to the API that created it. So an operation of this surface answers for
//! every one the account holds — including the ones recorded through the v2 API — and for none
//! it has deleted.

use ::service_common::ses_custom_verification_templates::{
    AccountCustomVerificationEmailTemplateRecord, SesCustomVerificationEmailTemplateDirectory,
    SesCustomVerificationEmailTemplateRecord,
};

use super::CustomVerificationEmailTemplate;

/// The account's custom verification email template registry in the shared engine, which this
/// service and the SES v2 surface both record into and read: call it with a handler's
/// `&*self.engine`.
///
/// An operation that CREATES, REPLACES or DELETES one publishes the change here, so the other
/// surface answers for it from the moment the call returns. Take this lock while holding this
/// service's own store, never the other way round, so two callers on different surfaces cannot
/// wait on each other.
pub fn custom_verification_template_registry<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<SesCustomVerificationEmailTemplateDirectory>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<SesCustomVerificationEmailTemplateDirectory>)
}

/// Bring this service's custom verification email template store and the account's registry
/// back into agreement, so every API over the account's set answers for ONE of them.
///
/// The reconciliation itself is the registry's
/// ([`SesCustomVerificationEmailTemplateDirectory::reconcile`]), written once there rather than
/// per surface; what this service contributes is its
/// [`AccountCustomVerificationEmailTemplateRecord`] impl below.
pub(super) fn reconcile_custom_verification_templates(
    state: &::engine::ServiceState<super::ComAmazonawsSesSimpleemailserviceState>,
    registry: &::engine::ServiceState<SesCustomVerificationEmailTemplateDirectory>,
) {
    // The lock order of this service: its own store, then the registry.
    let mut state = state.lock();
    let mut registry = registry.lock();
    registry.reconcile(&mut state.custom_verification_email_templates);
}

/// Publish the custom verification email template `name` as this service now holds it to the
/// account's registry, so every other API over the account's set reports what this one last
/// wrote.
///
/// What an operation that CREATES or REPLACES one calls once it has written it. Changes nothing
/// when the account holds no such template, and writes nothing but the registry's record of it.
/// Reads this service's store WITHOUT reconciling it ([`super::own_state`]): the change being
/// published is newer than the registry's copy of it.
pub fn publish_custom_verification_template<Eng: Send + Sync + 'static>(engine: &Eng, name: &str) {
    let Some(state) = super::own_state(engine) else {
        return;
    };
    let Some(registry) = custom_verification_template_registry(engine) else {
        return;
    };
    // The lock order of this service: its own store, then the registry.
    let mut state = state.lock();
    let mut registry = registry.lock();
    let Some(held) = state.custom_verification_email_templates.get(name) else {
        return;
    };
    if registry.publish(held.published()).is_some() {
        if let Some(held) = state.custom_verification_email_templates.get_mut(name) {
            held.registered = true;
        }
    }
}

/// Remove the custom verification email template `name` names from this account — from this
/// service's own store and from the account registry both — so neither SES surface reports it
/// afterwards.
///
/// Removing one this account does not hold changes nothing, which is the rule the delete
/// operation of this surface follows.
pub fn forget_custom_verification_template<Eng: Send + Sync + 'static>(engine: &Eng, name: &str) {
    let Some(state) = super::own_state(engine) else {
        return;
    };
    let Some(registry) = custom_verification_template_registry(engine) else {
        return;
    };
    let mut state = state.lock();
    let mut registry = registry.lock();
    state.custom_verification_email_templates.remove(name);
    registry.forget(name);
}

impl AccountCustomVerificationEmailTemplateRecord for CustomVerificationEmailTemplate {
    fn template_name(&self) -> &str {
        &self.template_name
    }

    fn is_registered(&self) -> bool {
        self.registered
    }

    fn mark_registered(&mut self) {
        self.registered = true;
    }

    /// What the account holds for the template, onto the members this surface's own model
    /// spells them with.
    fn take_shared(&mut self, published: &SesCustomVerificationEmailTemplateRecord) {
        if self.from_email_address != published.from_email_address {
            self.from_email_address = published.from_email_address.clone();
        }
        if self.template_subject != published.subject {
            self.template_subject = published.subject.clone();
        }
        if self.template_content != published.content {
            self.template_content = published.content.clone();
        }
        if self.success_redirection_url != published.success_redirection_url {
            self.success_redirection_url = published.success_redirection_url.clone();
        }
        if self.failure_redirection_url != published.failure_redirection_url {
            self.failure_redirection_url = published.failure_redirection_url.clone();
        }
    }

    fn published(&self) -> SesCustomVerificationEmailTemplateRecord {
        SesCustomVerificationEmailTemplateRecord {
            name: self.template_name.clone(),
            from_email_address: self.from_email_address.clone(),
            subject: self.template_subject.clone(),
            content: self.template_content.clone(),
            success_redirection_url: self.success_redirection_url.clone(),
            failure_redirection_url: self.failure_redirection_url.clone(),
        }
    }

    /// This surface adds nothing to a custom verification email template beyond the members
    /// both models carry, so an adopted record is the registry's record spelled this surface's
    /// way.
    fn adopt(record: &SesCustomVerificationEmailTemplateRecord) -> Self {
        Self {
            template_name: record.name.clone(),
            from_email_address: record.from_email_address.clone(),
            template_subject: record.subject.clone(),
            template_content: record.content.clone(),
            success_redirection_url: record.success_redirection_url.clone(),
            failure_redirection_url: record.failure_redirection_url.clone(),
            registered: true,
        }
    }
}
