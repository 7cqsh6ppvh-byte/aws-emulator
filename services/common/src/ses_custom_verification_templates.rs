// SPDX-License-Identifier: CC0-1.0

//! The ACCOUNT'S CUSTOM VERIFICATION EMAIL TEMPLATES: the set of custom verification email
//! templates one account holds, and what each of them carries.
//!
//! Amazon SES publishes TWO APIs over ONE set of them: the classic `awsQuery` surface
//! (`CreateCustomVerificationEmailTemplate`, `GetCustomVerificationEmailTemplate`,
//! `UpdateCustomVerificationEmailTemplate`, `ListCustomVerificationEmailTemplates`,
//! `DeleteCustomVerificationEmailTemplate`, and the send that uses one) and the v2 REST
//! surface, whose operations carry the same names. A template recorded through either one is
//! the SAME account resource: the other surface reads it, lists it, refuses a second create
//! under its name, sends with it, and loses it when it is deleted.
//!
//! So the set lives HERE, once in the shared engine, rather than in each surface's own store
//! — exactly as the account's email templates ([`super::ses_templates`]), identities
//! ([`super::ses_identities`]) and configuration sets ([`super::ses_configuration_sets`]) do:
//! a surface PUBLISHES the templates it records and ADOPTS the ones it does not hold yet, and
//! keeps beside that only what its own API adds (the v2 surface's tags).
//!
//! Nothing here names a wire shape. The registry holds a template as its creator spelled it —
//! the sender, the subject line, the content and the two redirection URLs, the members both
//! models carry — and each surface spells those onto the shapes ITS model declares.
//!
//! The registry is BOUNDED at [`MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES`], the
//! quota SES documents per account per Region, so a caller looping on a create cannot grow it
//! without end.

use std::collections::BTreeMap;

/// The custom verification email templates one account may hold, and so the ceiling on this
/// registry: SES documents a limit of 50 custom verification email templates per account per
/// Region, and a publication past it is refused rather than letting caller input grow the
/// registry without end.
pub const MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES: usize = 50;

/// One custom verification email template the account holds, as the registry records it: the
/// facts both SES APIs publish about one.
///
/// A publisher states ALL of them, because both models carry all of them: a value here is the
/// one the account holds rather than one the publishing API could not express, so a member
/// another surface replaced is replaced here too.
///
/// Kept VERBATIM as the caller submitted it: a reader reports back the text that was stored
/// rather than a re-rendering of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SesCustomVerificationEmailTemplateRecord {
    /// The template's name as the request that recorded it spelled it, which is the value
    /// both surfaces report in a listing and address the template by.
    pub name: String,
    /// The address the verification email is sent from.
    pub from_email_address: String,
    /// The subject line of the verification email.
    pub subject: String,
    /// The content of the verification email.
    pub content: String,
    /// Where a recipient whose address was verified is sent.
    pub success_redirection_url: String,
    /// Where a recipient whose address was not verified is sent.
    pub failure_redirection_url: String,
}

/// The registry itself: template name -> the template the account holds under it.
///
/// Registered in the shared engine under THIS type, so the two SES surfaces reach one set of
/// custom verification email templates instead of each holding its own.
///
/// Keyed by the template's NAME, compared exactly: neither surface normalises one case into
/// the other, and each reports a name it holds nothing under as absent. Ordered by it, so the
/// listing either surface pages is in one stable order for every caller — which is what makes
/// a continuation token resumable at all.
#[derive(Debug, Default)]
pub struct SesCustomVerificationEmailTemplateDirectory {
    /// The records, by template name.
    templates: BTreeMap<String, SesCustomVerificationEmailTemplateRecord>,
}

impl SesCustomVerificationEmailTemplateDirectory {
    /// Publish `record` as a custom verification email template of this account, and hand
    /// back the stored record.
    ///
    /// The publisher states the whole template ([`SesCustomVerificationEmailTemplateRecord`]),
    /// so a name already registered takes it entire — that is what carries a member another
    /// surface REPLACED, which no "leave what you have no value for" rule could express.
    ///
    /// `None` when the registry already holds
    /// [`MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES`] templates and this is a new
    /// one: the caller refuses the request rather than growing the registry past the
    /// account's quota.
    pub fn publish(
        &mut self,
        record: SesCustomVerificationEmailTemplateRecord,
    ) -> Option<&SesCustomVerificationEmailTemplateRecord> {
        let name = record.name.clone();
        if !self.templates.contains_key(&name)
            && self.templates.len() >= MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES
        {
            return None;
        }
        self.templates.insert(name.clone(), record);
        self.templates.get(&name)
    }

    /// Drop the template `name` names: it was deleted, so the account no longer holds it and
    /// neither surface reports it.
    ///
    /// Deleting a template the registry does not hold changes nothing, which is what makes a
    /// delete served on one surface and then replayed on the other harmless.
    pub fn forget(&mut self, name: &str) {
        self.templates.remove(name);
    }

    /// The template `name` names, or `None` when the account holds no such template.
    pub fn get(&self, name: &str) -> Option<&SesCustomVerificationEmailTemplateRecord> {
        self.templates.get(name)
    }

    /// Every custom verification email template the account holds, ordered by name.
    pub fn records(&self) -> impl Iterator<Item = &SesCustomVerificationEmailTemplateRecord> {
        self.templates.values()
    }

    /// How many custom verification email templates the account holds.
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether the account holds no custom verification email template at all.
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Bring one surface's own template `table` and this registry back into agreement, so
    /// every API over the account's custom verification email templates answers for ONE set
    /// of them.
    ///
    /// The whole reconciliation, written ONCE here rather than per surface, so no two of them
    /// can resolve a hand-off differently. Four steps, in this order:
    ///
    /// 1. a template the table holds that the registry does not know about yet is PUBLISHED —
    ///    which is how a record written straight into the table (a test fixture) reaches the
    ///    other surface;
    /// 2. a template the table holds that the registry no longer holds was DELETED through
    ///    another surface, so it goes from the table too;
    /// 3. a template the registry holds that the table does not is ADOPTED
    ///    ([`AccountCustomVerificationEmailTemplateRecord::adopt`]);
    /// 4. a template BOTH sides hold takes what the account holds for it
    ///    ([`AccountCustomVerificationEmailTemplateRecord::take_shared`]), which is how a
    ///    member written through one API becomes visible through the other instead of only the
    ///    template itself.
    ///
    /// Takes no instant: nothing a custom verification email template carries is decided by
    /// the clock.
    ///
    /// The work is proportional to the account's template count, which
    /// [`MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES`] bounds, and allocates only when
    /// there is a publication, an adoption or a member the two sides disagree on.
    pub fn reconcile<R: AccountCustomVerificationEmailTemplateRecord>(
        &mut self,
        table: &mut BTreeMap<String, R>,
    ) {
        if table.values().any(|held| !held.is_registered()) {
            let unpublished: Vec<(String, SesCustomVerificationEmailTemplateRecord)> = table
                .values()
                .filter(|held| !held.is_registered())
                .map(|held| (held.template_name().to_string(), held.published()))
                .collect();
            for (key, record) in unpublished {
                // A publication the registry refuses (the account is at its quota) leaves the
                // record unpublished rather than marking it registered: it is this surface's
                // own template, not one another surface deleted.
                if self.publish(record).is_none() {
                    continue;
                }
                if let Some(held) = table.get_mut(&key) {
                    held.mark_registered();
                }
            }
        }

        table.retain(|_, held| !held.is_registered() || self.get(held.template_name()).is_some());

        if self.records().any(|record| !table.contains_key(&record.name)) {
            let adopted: Vec<(String, R)> = self
                .records()
                .filter(|record| !table.contains_key(&record.name))
                .map(|record| (record.name.clone(), R::adopt(record)))
                .collect();
            for (key, record) in adopted {
                table.insert(key, record);
            }
        }

        // What the ACCOUNT holds for a template both sides already hold is the account's, not
        // the holding surface's: a record kept from an earlier call takes it, so a member
        // another API wrote after this surface recorded or adopted the template is reported
        // here too instead of only on the API that wrote it.
        for held in table.values_mut() {
            if let Some(published) = self.templates.get(held.template_name()) {
                held.take_shared(published);
            }
        }
    }
}

/// One surface's OWN record of an account custom verification email template, as
/// [`SesCustomVerificationEmailTemplateDirectory::reconcile`] reaches it.
///
/// Each API over the account's custom verification email templates keeps, beside the registry,
/// what IT adds to one — the v2 surface's tags. This trait is the little each of those records
/// has to answer for the reconciliation to be written once: which template it is for, whether
/// the registry carries it yet, how the registry carries it, and how to make one from a
/// registry record.
///
/// A surface's table is keyed by the template's name, which is how both of them look a
/// template up, so there is no per-surface keying to state.
pub trait AccountCustomVerificationEmailTemplateRecord: Sized {
    /// The template this record is for, as the request that recorded it spelled it.
    fn template_name(&self) -> &str;

    /// Whether the registry already carries this template.
    ///
    /// This is what tells a template DELETED through another surface — registered here, gone
    /// from the registry — from one this surface recorded but has not published yet.
    fn is_registered(&self) -> bool;

    /// Note that the registry now carries this template.
    fn mark_registered(&mut self);

    /// Take onto this record everything the ACCOUNT holds for the template, as `published`
    /// holds it.
    ///
    /// Called for every template this surface and the registry BOTH hold, so a member another
    /// API wrote after this surface recorded or adopted the template is reported here as well.
    /// What this surface's own API adds beside it is untouched.
    ///
    /// Idempotent, and it allocates only when the two sides disagree.
    fn take_shared(&mut self, published: &SesCustomVerificationEmailTemplateRecord);

    /// How the registry carries this record: everything this surface now holds for the
    /// template.
    fn published(&self) -> SesCustomVerificationEmailTemplateRecord;

    /// This surface's record of a template the registry holds and it does not.
    ///
    /// Everything this surface's own API adds starts where its create starts it, since none of
    /// it has been asked for.
    fn adopt(record: &SesCustomVerificationEmailTemplateRecord) -> Self;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for one surface's own record: the template, the registry flag, and one
    /// member of its "own" that a reconciliation must leave alone.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Surface {
        held: SesCustomVerificationEmailTemplateRecord,
        registered: bool,
        own: Option<String>,
    }

    impl Surface {
        fn new(name: &str) -> Self {
            Self {
                held: record(name),
                registered: false,
                own: None,
            }
        }
    }

    impl AccountCustomVerificationEmailTemplateRecord for Surface {
        fn template_name(&self) -> &str {
            &self.held.name
        }

        fn is_registered(&self) -> bool {
            self.registered
        }

        fn mark_registered(&mut self) {
            self.registered = true;
        }

        fn take_shared(&mut self, published: &SesCustomVerificationEmailTemplateRecord) {
            self.held = published.clone();
        }

        fn published(&self) -> SesCustomVerificationEmailTemplateRecord {
            self.held.clone()
        }

        fn adopt(record: &SesCustomVerificationEmailTemplateRecord) -> Self {
            Self {
                held: record.clone(),
                registered: true,
                own: None,
            }
        }
    }

    fn record(name: &str) -> SesCustomVerificationEmailTemplateRecord {
        SesCustomVerificationEmailTemplateRecord {
            name: name.to_string(),
            from_email_address: "verify@example.com".to_string(),
            subject: format!("Verify your address for {name}"),
            content: "<p>Confirm your address.</p>".to_string(),
            success_redirection_url: "https://example.com/ok".to_string(),
            failure_redirection_url: "https://example.com/no".to_string(),
        }
    }

    fn table(records: &[Surface]) -> BTreeMap<String, Surface> {
        records
            .iter()
            .map(|held| (held.held.name.clone(), held.clone()))
            .collect()
    }

    #[test]
    fn a_template_one_surface_recorded_is_published_and_adopted_by_the_other() {
        let mut directory = SesCustomVerificationEmailTemplateDirectory::default();
        let mut one = table(&[Surface::new("welcome")]);
        directory.reconcile(&mut one);
        assert!(
            one["welcome"].registered,
            "case published: expected the record to be marked registered, got {:?}",
            one["welcome"]
        );

        let mut other: BTreeMap<String, Surface> = BTreeMap::new();
        directory.reconcile(&mut other);
        assert_eq!(
            other.keys().cloned().collect::<Vec<String>>(),
            vec!["welcome".to_string()],
            "case adopted: expected the other surface to adopt the template, got {:?}",
            other.keys().collect::<Vec<&String>>()
        );
        assert_eq!(
            other["welcome"].held,
            record("welcome"),
            "case adopted: expected the recorded template, got {:?}",
            other["welcome"].held
        );
    }

    #[test]
    fn a_member_written_on_one_surface_is_reported_by_the_other() {
        let mut directory = SesCustomVerificationEmailTemplateDirectory::default();
        let mut one = table(&[Surface::new("welcome")]);
        directory.reconcile(&mut one);
        let mut other: BTreeMap<String, Surface> = BTreeMap::new();
        directory.reconcile(&mut other);

        // One surface replaces the template and publishes it as it now holds it.
        let held = one.get_mut("welcome").expect("the recorded template");
        held.held.subject = "Please confirm".to_string();
        held.held.content = "<p>Please confirm.</p>".to_string();
        held.own = Some("this surface only".to_string());
        directory.publish(held.published());

        directory.reconcile(&mut other);
        assert_eq!(
            other["welcome"].held.subject, "Please confirm",
            "case written subject: expected the written subject, got {:?}",
            other["welcome"].held.subject
        );
        assert_eq!(
            other["welcome"].held.content, "<p>Please confirm.</p>",
            "case written content: expected the written content, got {:?}",
            other["welcome"].held.content
        );
        assert_eq!(
            other["welcome"].own, None,
            "case own member: expected the other surface's own member untouched, got {:?}",
            other["welcome"].own
        );
    }

    #[test]
    fn a_deleted_template_goes_from_every_surface() {
        let mut directory = SesCustomVerificationEmailTemplateDirectory::default();
        let mut one = table(&[Surface::new("welcome")]);
        directory.reconcile(&mut one);
        let mut other: BTreeMap<String, Surface> = BTreeMap::new();
        directory.reconcile(&mut other);

        directory.forget("welcome");
        directory.reconcile(&mut other);
        assert!(
            other.is_empty(),
            "case deleted: expected the template gone from the other surface, got {:?}",
            other.keys().collect::<Vec<&String>>()
        );
        directory.reconcile(&mut one);
        assert!(
            one.is_empty(),
            "case deleted: expected the template gone from the recording surface, got {:?}",
            one.keys().collect::<Vec<&String>>()
        );
    }

    #[test]
    fn the_registry_is_bounded() {
        let mut directory = SesCustomVerificationEmailTemplateDirectory::default();
        for index in 0..MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES {
            assert!(
                directory.publish(record(&format!("template-{index}"))).is_some(),
                "case under the quota: expected template-{index} to publish"
            );
        }
        assert!(
            directory.publish(record("one-too-many")).is_none(),
            "case at the quota: expected the publication to be refused, got {:?}",
            directory.get("one-too-many")
        );
        assert_eq!(
            directory.len(),
            MAX_REGISTERED_CUSTOM_VERIFICATION_EMAIL_TEMPLATES,
            "case at the quota: expected the registry to stay at its ceiling, got {}",
            directory.len()
        );
        // A template the registry already holds is REPLACED at the quota rather than
        // refused: it adds nothing to the set.
        let mut replaced = record("template-0");
        replaced.subject = "Replaced".to_string();
        assert_eq!(
            directory.publish(replaced).map(|held| held.subject.clone()),
            Some("Replaced".to_string()),
            "case replaced at the quota: expected the replacement to be stored, got {:?}",
            directory.get("template-0").map(|held| held.subject.clone())
        );
    }
}
