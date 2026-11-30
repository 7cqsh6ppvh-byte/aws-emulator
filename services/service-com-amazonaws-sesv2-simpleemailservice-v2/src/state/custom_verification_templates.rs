// SPDX-License-Identifier: CC0-1.0

//! This surface's view of the ACCOUNT's custom verification email templates, and everything
//! an operation over one answers from.
//!
//! The table beside this module
//! ([`super::ComAmazonawsSesv2SimpleemailserviceV2State::custom_verification_email_templates`])
//! is this API's VIEW of one account-wide set of custom verification email templates, which
//! lives in the shared engine as
//! [`::service_common::ses_custom_verification_templates::SesCustomVerificationEmailTemplateDirectory`]
//! and which the classic SES surface records into and reads as well: such a template belongs
//! to the ACCOUNT rather than to the API that created it. So an operation of this surface
//! answers for every one the account holds — including the ones recorded through the classic
//! surface — and for none it has deleted. What a record here adds to that set is what THIS
//! API adds to a template: its tags.

use std::collections::BTreeMap;

use ::service_common::ses_custom_verification_templates::{
    AccountCustomVerificationEmailTemplateRecord, SesCustomVerificationEmailTemplateDirectory,
    SesCustomVerificationEmailTemplateRecord,
};

/// The custom verification email templates the account may hold, and so the ceiling on this
/// table: the registry's own quota, named here so the operations that refuse a create past it
/// and the registry that applies it cannot disagree.
pub use ::service_common::ses_custom_verification_templates::MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES as MAX_CUSTOM_VERIFICATION_EMAIL_TEMPLATES;

/// The bytes one custom verification email template's content may carry, and so the size a
/// call that writes content is refused from.
///
/// The model documents it on the member itself:
/// `CreateCustomVerificationEmailTemplateRequest$TemplateContent` is "The content of the
/// custom verification email. The total size of the email must be less than 10 MB." Read in
/// decimal megabytes, as the sentence writes them, so the bound is 10,000,000 bytes rather
/// than ten binary mebibytes. Applied where the content is taken in, so the table is bounded
/// in BYTES and not only in entries ([`MAX_CUSTOM_VERIFICATION_EMAIL_TEMPLATES`]).
pub const MAX_CUSTOM_VERIFICATION_EMAIL_CONTENT_BYTES: usize = 10_000_000;

/// The tag `ListCustomVerificationEmailTemplates`'s own tokens carry, in the form this
/// service's other listings tag theirs
/// ([`super::encode_tagged_page_token`]).
pub const CUSTOM_VERIFICATION_EMAIL_TEMPLATES_PAGE_TOKEN_TAG: &str =
    "sesv2:custom-verification-email-templates:";

/// One custom verification email template in the account's set, as this surface holds it.
///
/// The members are the model's own, as the creating request carries them
/// (`CreateCustomVerificationEmailTemplateRequest`): the name, the sender, the subject, the
/// content and the two URLs a recipient is sent to — plus the tags, which only this surface's
/// model carries. Kept VERBATIM as the caller submitted it: a reader reports back the text
/// that was stored rather than a re-rendering of it.
#[derive(Debug, Clone, Default)]
pub struct CustomVerificationEmailTemplateRecord {
    /// The `TemplateName` this record is keyed by, as the request spelled it.
    pub name: String,
    /// `FromEmailAddress` — "The email address that the custom verification email is sent
    /// from."
    pub from_email_address: String,
    /// `TemplateSubject` — "The subject line of the custom verification email."
    pub subject: String,
    /// `TemplateContent` — "The content of the custom verification email", bounded at
    /// [`MAX_CUSTOM_VERIFICATION_EMAIL_CONTENT_BYTES`] by the operations that take it in.
    pub content: String,
    /// `SuccessRedirectionURL` — where a recipient whose address was verified is sent.
    pub success_redirection_url: String,
    /// `FailureRedirectionURL` — where a recipient whose address was not verified is sent.
    pub failure_redirection_url: String,
    /// Tags, in the order they were supplied. This surface's own addition to the account's
    /// record of a template: the classic surface's model carries none.
    pub tags: Vec<(String, String)>,
    /// Whether the account's registry already carries this template. False on a record this
    /// surface has just recorded and not published yet; a record that is registered here and
    /// gone from the registry was DELETED through the classic SES surface, so a reconciliation
    /// drops it.
    pub registered: bool,
}

impl CustomVerificationEmailTemplateRecord {
    /// The modelled `CustomVerificationEmailTemplateMetadata` view of this record, as
    /// `ListCustomVerificationEmailTemplates` reports it.
    ///
    /// That shape carries no `TemplateContent` and no `Tags` — only
    /// `GetCustomVerificationEmailTemplate` reports those — so neither is part of a listing.
    pub fn metadata(&self) -> crate::ops::types::CustomVerificationEmailTemplateMetadata {
        crate::ops::types::CustomVerificationEmailTemplateMetadata {
            template_name: Some(self.name.clone()),
            from_email_address: Some(self.from_email_address.clone()),
            template_subject: Some(self.subject.clone()),
            success_redirection_url: Some(self.success_redirection_url.clone()),
            failure_redirection_url: Some(self.failure_redirection_url.clone()),
        }
    }

    /// The modelled `TagList` view of this record's tags.
    pub fn tag_list(&self) -> Vec<crate::ops::types::Tag> {
        self.tags
            .iter()
            .map(|(key, value)| crate::ops::types::Tag {
                key: key.clone(),
                value: value.clone(),
            })
            .collect()
    }
}

/// How this service states the absence of a custom verification email template, for every
/// operation that resolves one by name.
///
/// `NotFoundException` is "The resource you attempted to access doesn't exist", and the
/// sentence the service answers for this class NAMES the template the request asked for — the
/// one variable part of it — in the angle brackets this surface quotes a custom verification
/// email template's name in. ONE wording for all of them — the read, the replacement and the
/// delete — because it is one condition, and a second sentence for it would be exactly the
/// drift this function exists to prevent.
pub fn custom_verification_email_template_not_found(template_name: &str) -> String {
    format!("Custom verification email template <{template_name}> does not exist")
}

/// How this service refuses a custom verification email template whose SENDER this account
/// has not verified, for every operation that gates one on it.
///
/// The sender is the address the verification message would be sent from, so it has to be an
/// identity this account has verified: a template written for an address it has not proved it
/// owns is one no verification email could ever be sent from. The sentence names the address
/// the request asked for — the one variable part of it — in the angle brackets this surface
/// quotes such a value in.
pub fn unverified_from_email_address(address: &str) -> String {
    format!("The from email address <{address}> is not verified")
}

/// Whether this account holds an identity, in `region`, that authorises sending from
/// `address`.
///
/// The same reading of a verified sender as every send this service serves
/// ([`super::ComAmazonawsSesv2SimpleemailserviceV2State::sending_identity_in`]), read off the
/// verification status the store holds at the instant of the call — so an address identity
/// authorises itself, a verified domain covers the mailboxes in it and in its subdomains, and
/// an identity whose verification was only asked for is not a sender a template may be written
/// for. The address is read as the mailbox it names ([`super::addr_spec`]), so a value
/// carrying a display name is weighed on the address inside it.
pub fn custom_verification_sender_is_verified(
    store: &super::ComAmazonawsSesv2SimpleemailserviceV2State,
    region: &str,
    address: &str,
) -> bool {
    store
        .sending_identity_in(region, super::addr_spec(address))
        .is_some_and(|identity| identity.verified_for_sending)
}

/// How this service words `AlreadyExistsException` for a custom verification email template
/// name the account already holds one under.
///
/// `AlreadyExistsException` is "The resource specified in your request already exists", and
/// the sentence names the template the request asked for — the one variable part of it.
pub fn custom_verification_email_template_already_exists(template_name: &str) -> String {
    format!("Custom verification email template <{template_name}> already exists.")
}

/// How this service words the refusal of content past the size the model documents for one
/// custom verification email.
///
/// The sentence states that documented condition, in the model's own words and in the
/// megabytes it states them in, read off the bound this crate holds it at
/// ([`MAX_CUSTOM_VERIFICATION_EMAIL_CONTENT_BYTES`]) rather than a figure of its own, so the
/// sentence and the bound cannot disagree. One wording for every operation that writes a
/// template's content, so a client sees the same sentence whichever call first tells it the
/// content is too large.
pub fn custom_verification_email_exceeds_maximum_size() -> String {
    format!(
        "The total size of the custom verification email must be less than {} MB.",
        MAX_CUSTOM_VERIFICATION_EMAIL_CONTENT_BYTES / 1_000_000
    )
}

/// How this service words `LimitExceededException` for a create past the account's ceiling on
/// these templates, which names the limit in the unit the account's quota is stated in.
pub fn custom_verification_email_template_limit_exceeded() -> String {
    format!(
        "The account already holds the maximum of {MAX_CUSTOM_VERIFICATION_EMAIL_TEMPLATES} \
         custom verification email templates."
    )
}

/// The account's custom verification email template registry in the shared engine, which this
/// service and the classic SES surface both record into and read: call it with a handler's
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

/// Bring this service's custom verification email template table and the account's registry
/// back into agreement, so every API over the account's set answers for ONE of them.
///
/// The reconciliation itself is the registry's
/// ([`SesCustomVerificationEmailTemplateDirectory::reconcile`]), written once there rather
/// than per surface; what this service contributes is its
/// [`AccountCustomVerificationEmailTemplateRecord`] impl below.
pub(super) fn reconcile_custom_verification_templates(
    state: &::engine::ServiceState<super::ComAmazonawsSesv2SimpleemailserviceV2State>,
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
/// What an operation that CREATES or REPLACES one calls once it has written it. Changes
/// nothing when the account holds no such template, and writes nothing but the registry's
/// record of it. Reads this service's store WITHOUT reconciling it ([`super::own_state`]): the
/// change being published is newer than the registry's copy of it.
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
/// service's own table and from the account registry both — so neither SES surface reports it
/// afterwards.
///
/// Answers whether the account held it, which is what lets the delete operation refuse a name
/// it holds nothing under instead of reporting a deletion it did not perform.
pub fn forget_custom_verification_template<Eng: Send + Sync + 'static>(
    engine: &Eng,
    name: &str,
) -> bool {
    let Some(state) = super::own_state(engine) else {
        return false;
    };
    let Some(registry) = custom_verification_template_registry(engine) else {
        return false;
    };
    let mut state = state.lock();
    let mut registry = registry.lock();
    let held = state
        .custom_verification_email_templates
        .remove(name)
        .is_some();
    registry.forget(name);
    held
}

impl AccountCustomVerificationEmailTemplateRecord for CustomVerificationEmailTemplateRecord {
    fn template_name(&self) -> &str {
        &self.name
    }

    fn is_registered(&self) -> bool {
        self.registered
    }

    fn mark_registered(&mut self) {
        self.registered = true;
    }

    /// What the account holds for the template, onto the members this surface's own model
    /// spells them with. The tags this API adds beside them are untouched.
    fn take_shared(&mut self, published: &SesCustomVerificationEmailTemplateRecord) {
        if self.from_email_address != published.from_email_address {
            self.from_email_address = published.from_email_address.clone();
        }
        if self.subject != published.subject {
            self.subject = published.subject.clone();
        }
        if self.content != published.content {
            self.content = published.content.clone();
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
            name: self.name.clone(),
            from_email_address: self.from_email_address.clone(),
            subject: self.subject.clone(),
            content: self.content.clone(),
            success_redirection_url: self.success_redirection_url.clone(),
            failure_redirection_url: self.failure_redirection_url.clone(),
        }
    }

    /// A template the account holds through the other surface carries no tags of this API:
    /// tagging one is a call of this surface's own, and none has been made.
    fn adopt(record: &SesCustomVerificationEmailTemplateRecord) -> Self {
        Self {
            name: record.name.clone(),
            from_email_address: record.from_email_address.clone(),
            subject: record.subject.clone(),
            content: record.content.clone(),
            success_redirection_url: record.success_redirection_url.clone(),
            failure_redirection_url: record.failure_redirection_url.clone(),
            tags: Vec::new(),
            registered: true,
        }
    }
}

/// This service's view of the account's custom verification email templates, as every
/// operation over one reads it: the table the reconciliation above keeps in agreement with the
/// account's registry.
pub type CustomVerificationEmailTemplateTable =
    BTreeMap<String, CustomVerificationEmailTemplateRecord>;
