// SPDX-License-Identifier: CC0-1.0

//! The custom-verification-email-template surface, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this service
//! registered — through the shared harness in the sibling [`crate::configuration_sets`]
//! suite, so routing, deserialization, the handler and serialization are all exercised.
//!
//! The rule these cases pin: a custom verification email template is a NAMED record of the
//! account, so a create PERSISTS every member the request carried under the name it names and
//! answers an empty 200, the read of that name reports exactly those members back (with the
//! tag list this API holds beside them), the listing REPORTS every template the account holds
//! — the five members the modelled metadata shape carries, never the content — ordered by
//! `TemplateName` and windowed by the request's `PageSize` with a `NextToken` that resumes the
//! walk where the page was cut, an update REPLACES the members it carries and a delete removes
//! the record; and a call the service cannot serve is refused with the modelled error for its
//! reason — a name the account holds nothing under with `NotFoundException`, a second create of
//! a name with `AlreadyExistsException`, a `PageSize` outside the documented range, a token no
//! listing of this account's templates handed out and content past the documented size with
//! `BadRequestException` — leaving what a later caller sees unchanged.
//!
//! The tables below span what the rule generalises over: which members a create carries and
//! their form (markup, non-ASCII text, URLs with a path, a query and a non-default scheme),
//! how many tags it attaches (none, one, several), the number of templates stored (none, one,
//! several, more than one page), the form of their names (one character, punctuation, mixed
//! case, digits, a long name, non-ASCII), every page size from one entry to one past the whole
//! store plus the absent one, each published page-size bound and one past it, and every
//! refusal leg.
//!
//! What the CLASSIC SES surface sees of these templates — the same set, because they belong to
//! the account rather than to one API — needs both services on one engine and is asserted in
//! `core/router/tests/all/ses_custom_verification_templates_shared_across_v1_and_v2.rs`.

use serde_json::{json, Value};

use crate::configuration_sets::{Reply, Ses};
use crate::contact_lists::query_escaped;

/// The page size the listing serves when the request names none: "Pass this token to a
/// subsequent call to ListCustomVerificationEmailTemplates to retrieve the next 50 custom
/// verification email templates"
/// (`smithy_query(query="operation",operation="ListCustomVerificationEmailTemplates")`, the
/// output's `NextToken`).
const DEFAULT_PAGE_SIZE: usize = 50;

/// The page sizes `ListCustomVerificationEmailTemplatesRequest$PageSize` admits: "The value
/// you specify has to be at least 1, and can be no more than 50."
const PAGE_SIZE_BOUNDS: (i32, i32) = (1, 50);

/// The size one custom verification email's content must stay under:
/// `CreateCustomVerificationEmailTemplateRequest$TemplateContent` is "The content of the
/// custom verification email. The total size of the email must be less than 10 MB."
const MAX_CONTENT_BYTES: usize = 10_000_000;

/// The one sentence this service states a custom verification email template the account
/// holds nothing under in, for every operation that resolves one by name: it names the
/// template the request asked for.
fn missing_template_message(name: &str) -> String {
    format!("Custom verification email template <{name}> does not exist")
}

/// The members a create or an update carries, in the order the modelled metadata reports the
/// five it also carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Template {
    name: String,
    from_email_address: String,
    subject: String,
    content: String,
    success_url: String,
    failure_url: String,
    /// The tags only this API's model carries, in the order supplied.
    tags: Vec<(String, String)>,
}

impl Template {
    /// A template whose every member is derived from `name`, so each one is checked against a
    /// value no other template carries.
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            from_email_address: format!("verify-{name}@example.com"),
            subject: format!("Please confirm your address ({name})"),
            content: format!("<html><body>Confirm your address for {name}.</body></html>"),
            success_url: format!("https://example.com/ok/{name}"),
            failure_url: format!("https://example.com/no/{name}"),
            tags: Vec::new(),
        }
    }

    /// The create/update body, with `Tags` only when the template carries any: `Tags` is not a
    /// member of the update request at all.
    fn body(&self, with_tags: bool) -> Value {
        let mut body = json!({
            "TemplateName": self.name,
            "FromEmailAddress": self.from_email_address,
            "TemplateSubject": self.subject,
            "TemplateContent": self.content,
            "SuccessRedirectionURL": self.success_url,
            "FailureRedirectionURL": self.failure_url,
        });
        if with_tags && !self.tags.is_empty() {
            body["Tags"] = Value::Array(
                self.tags
                    .iter()
                    .map(|(key, value)| json!({"Key": key, "Value": value}))
                    .collect(),
            );
        }
        body
    }

    /// The five members the listing's metadata shape reports, in its own order.
    fn metadata(&self) -> Vec<String> {
        vec![
            self.name.clone(),
            self.from_email_address.clone(),
            self.subject.clone(),
            self.success_url.clone(),
            self.failure_url.clone(),
        ]
    }
}

/// Convenience calls for the custom-verification-email-template surface, over the shared
/// harness.
trait CustomVerificationTemplates {
    async fn create_custom_template(&self, template: &Template) -> Reply;
    async fn get_custom_template(&self, name: &str) -> Reply;
    async fn update_custom_template(&self, template: &Template) -> Reply;
    async fn delete_custom_template(&self, name: &str) -> Reply;
    async fn list_custom_templates(
        &self,
        page_size: Option<i32>,
        next_token: Option<&str>,
    ) -> Reply;
}

impl CustomVerificationTemplates for Ses {
    async fn create_custom_template(&self, template: &Template) -> Reply {
        self.call(
            "POST",
            "/v2/email/custom-verification-email-templates",
            Some(template.body(true)),
        )
        .await
    }

    async fn get_custom_template(&self, name: &str) -> Reply {
        self.call(
            "GET",
            &format!("/v2/email/custom-verification-email-templates/{name}"),
            None,
        )
        .await
    }

    async fn update_custom_template(&self, template: &Template) -> Reply {
        self.call(
            "PUT",
            &format!(
                "/v2/email/custom-verification-email-templates/{}",
                template.name
            ),
            Some(template.body(false)),
        )
        .await
    }

    async fn delete_custom_template(&self, name: &str) -> Reply {
        self.call(
            "DELETE",
            &format!("/v2/email/custom-verification-email-templates/{name}"),
            None,
        )
        .await
    }

    /// `ListCustomVerificationEmailTemplates` as an SDK sends it: a GET over the collection
    /// with the paging members in the query string, escaped the way an SDK escapes them.
    async fn list_custom_templates(
        &self,
        page_size: Option<i32>,
        next_token: Option<&str>,
    ) -> Reply {
        let mut query: Vec<String> = Vec::new();
        if let Some(page_size) = page_size {
            query.push(format!("PageSize={page_size}"));
        }
        if let Some(next_token) = next_token {
            query.push(format!("NextToken={}", query_escaped(next_token)));
        }
        let path = if query.is_empty() {
            "/v2/email/custom-verification-email-templates".to_string()
        } else {
            format!(
                "/v2/email/custom-verification-email-templates?{}",
                query.join("&")
            )
        };
        self.call("GET", &path, None).await
    }
}

/// The emulator with every domain these rows' senders lie in VERIFIED.
///
/// A custom verification email template is written for a sender the account has proved it
/// owns, so a case about anything else sets that up first: a verified DOMAIN identity covers
/// every mailbox in it, which is what lets each row derive its own sender from its name
/// ([`Template::new`]). The one case about the gate itself
/// (`a_sender_this_account_has_not_verified_is_refused`) uses an address outside these
/// domains.
async fn emulator() -> Ses {
    let ses = Ses::new();
    for domain in ["example.com", "mail.example.net"] {
        ses.verify_identity(domain).await;
    }
    ses
}

/// Assert a call succeeded, quoting the refusal when it did not.
fn succeeded(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected HTTP 200, got {} {:?}",
        reply.status,
        reply.message()
    );
}

/// The metadata rows a listing reply reported, in the order reported.
fn listed(case: &str, reply: &Reply) -> Vec<Vec<String>> {
    succeeded(case, reply);
    reply
        .member("CustomVerificationEmailTemplates")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            [
                "TemplateName",
                "FromEmailAddress",
                "TemplateSubject",
                "SuccessRedirectionURL",
                "FailureRedirectionURL",
            ]
            .iter()
            .map(|member| {
                entry
                    .get(*member)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: an entry must carry {member}, got {entry:?}")
                    })
                    .to_string()
            })
            .collect()
        })
        .collect()
}

/// The `NextToken` a reply carried, or `None` when it carried none.
fn next_token(reply: &Reply) -> Option<String> {
    reply
        .member("NextToken")
        .as_str()
        .map(str::to_string)
        .filter(|token| !token.is_empty())
}

/// Every page of the listing at `page_size`, concatenated, following each `NextToken` until
/// none comes back. Also asserts that no page is larger than the page size asked for and that
/// a page which is not the last is full.
async fn every_page(ses: &Ses, case: &str, page_size: Option<i32>) -> Vec<Vec<String>> {
    let expected_size = page_size.map_or(DEFAULT_PAGE_SIZE, |size| size as usize);
    let mut seen: Vec<Vec<String>> = Vec::new();
    let mut token: Option<String> = None;
    // Bounded above every page count these cases can ask for, so a listing that never
    // terminates fails here instead of looping forever.
    for round in 0..1_000 {
        let reply = ses.list_custom_templates(page_size, token.as_deref()).await;
        let page = listed(&format!("{case} page {round}"), &reply);
        assert!(
            page.len() <= expected_size,
            "case {case:?} page {round}: expected at most {expected_size} entries, got {}",
            page.len()
        );
        let next = next_token(&reply);
        assert!(
            next.is_none() || page.len() == expected_size,
            "case {case:?} page {round}: a page that is not the last must be full, got {} of \
             {expected_size}",
            page.len()
        );
        seen.extend(page);
        match next {
            None => return seen,
            Some(next) => token = Some(next),
        }
    }
    panic!("case {case:?}: the listing never ran out of pages");
}

/// Create every template given, in order, failing loudly if any create is refused: a case
/// about a later call is only about that call.
async fn stored(ses: &Ses, case: &str, templates: &[Template]) {
    for template in templates {
        let created = ses.create_custom_template(template).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200 creating {:?}, got {} {:?}",
            template.name,
            created.status,
            created.message()
        );
        assert!(
            created.is_empty_body(),
            "case {case:?}: CreateCustomVerificationEmailTemplateResponse carries no members, \
             got {:?}",
            created.member("TemplateName")
        );
    }
}

/// The rows of the round-trip table: the members a create carries, spanning their forms and
/// the tag counts this API's model admits.
fn round_trip_rows() -> Vec<Template> {
    let mut plain = Template::new("verify-plain");
    plain.tags = vec![("owner".to_string(), "growth".to_string())];

    let mut markup = Template::new("Verify.Mixed_Case-2026");
    markup.subject = "Confirm & continue <now>".to_string();
    markup.content = "<html><body><h1>Confirm &amp; continue</h1></body></html>".to_string();
    markup.tags = vec![
        ("owner".to_string(), "growth".to_string()),
        ("tier".to_string(), "gold".to_string()),
        ("empty".to_string(), String::new()),
    ];

    let mut non_ascii = Template::new("v");
    non_ascii.subject = "Bitte bestätigen Sie Ihre Adresse".to_string();
    non_ascii.content = "<html><body>Adresse bestätigen — danke!</body></html>".to_string();
    non_ascii.from_email_address = "no-reply@mail.example.net".to_string();

    let mut urls = Template::new("verify-urls-0001-the-one-with-a-rather-long-template-name");
    urls.success_url = "http://example.com/ses/ok?token=1&next=/home".to_string();
    urls.failure_url = "http://example.com/ses/no?token=1&next=/help".to_string();

    vec![plain, markup, non_ascii, urls]
}

#[tokio::test]
async fn a_created_template_is_read_back_exactly_as_it_was_stored() {
    let ses = emulator().await;
    let rows = round_trip_rows();
    stored(&ses, "round trip", &rows).await;

    for row in &rows {
        let case = format!("round trip {:?}", row.name);
        let read = ses.get_custom_template(&row.name).await;
        succeeded(&case, &read);
        for (member, expected) in [
            ("TemplateName", &row.name),
            ("FromEmailAddress", &row.from_email_address),
            ("TemplateSubject", &row.subject),
            ("TemplateContent", &row.content),
            ("SuccessRedirectionURL", &row.success_url),
            ("FailureRedirectionURL", &row.failure_url),
        ] {
            assert_eq!(
                read.member(member).as_str().unwrap_or_default(),
                expected.as_str(),
                "case {case:?}: expected {member} to be reported as it was stored, got {:?}",
                read.member(member)
            );
        }
        // A template that carries no tag is read back with an EMPTY list rather than no
        // member at all, so a client reading the member of a template that exists always
        // gets a list.
        let tags: Vec<(String, String)> = read
            .member("Tags")
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Tags list, got {:?}", read.member("Tags")))
            .iter()
            .map(|tag| {
                (
                    tag.get("Key")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    tag.get("Value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        assert_eq!(
            tags, row.tags,
            "case {case:?}: expected the tags the create attached, got {tags:?}"
        );

        // A read is a REPORT: reading again answers exactly the same.
        let again = ses.get_custom_template(&row.name).await;
        succeeded(&case, &again);
        assert_eq!(
            again.member("TemplateContent"),
            read.member("TemplateContent"),
            "case {case:?}: a second read must report the same content"
        );
    }

    // And the listing reports every one of them, in name order, with the five members the
    // metadata shape carries and no content.
    let mut expected: Vec<Vec<String>> = rows.iter().map(Template::metadata).collect();
    expected.sort();
    let seen = every_page(&ses, "round trip listing", None).await;
    assert_eq!(
        seen, expected,
        "case round trip listing: expected every stored template once, in name order, got \
         {seen:?}"
    );
    let first_page = ses.list_custom_templates(None, None).await;
    for entry in first_page
        .member("CustomVerificationEmailTemplates")
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        assert!(
            entry.get("TemplateContent").is_none() && entry.get("Tags").is_none(),
            "case round trip listing: the metadata shape carries neither TemplateContent nor \
             Tags, got {entry:?}"
        );
    }
}

#[tokio::test]
async fn a_deleted_template_is_gone_from_the_read_and_from_the_listing() {
    let ses = emulator().await;
    let rows = round_trip_rows();
    stored(&ses, "deletion", &rows).await;
    let mut remaining: Vec<Vec<String>> = rows.iter().map(Template::metadata).collect();
    remaining.sort();

    for row in &rows {
        let case = format!("delete {:?}", row.name);
        let deleted = ses.delete_custom_template(&row.name).await;
        succeeded(&case, &deleted);
        assert!(
            deleted.is_empty_body(),
            "case {case:?}: DeleteCustomVerificationEmailTemplateResponse carries no members, \
             got {:?}",
            deleted.member("TemplateName")
        );
        remaining.retain(|entry| entry[0] != row.name);

        let read = ses.get_custom_template(&row.name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: expected the deleted template to be gone, got {} {:?}",
            read.status,
            read.message()
        );
        let seen = every_page(&ses, &case, Some(2)).await;
        assert_eq!(
            seen, remaining,
            "case {case:?}: expected only the templates that remain, got {seen:?}"
        );
        // A create under the freed name is accepted again, and the record it leaves is the
        // new one.
        let recreated = Template::new(&row.name);
        stored(
            &ses,
            &format!("{case} recreated"),
            std::slice::from_ref(&recreated),
        )
        .await;
        let read = ses.get_custom_template(&row.name).await;
        succeeded(&case, &read);
        assert_eq!(
            read.member("TemplateSubject").as_str().unwrap_or_default(),
            recreated.subject,
            "case {case:?}: expected the re-created template's own subject, got {:?}",
            read.member("TemplateSubject")
        );
        let deleted_again = ses.delete_custom_template(&row.name).await;
        succeeded(&case, &deleted_again);
    }

    let seen = every_page(&ses, "nothing left", None).await;
    assert!(
        seen.is_empty(),
        "case nothing left: expected an empty listing, got {seen:?}"
    );
}

#[tokio::test]
async fn an_update_replaces_every_member_it_carries_and_leaves_the_tags() {
    let ses = emulator().await;
    let mut original = Template::new("verify-updates");
    original.tags = vec![("owner".to_string(), "growth".to_string())];
    stored(&ses, "update", std::slice::from_ref(&original)).await;

    // The rows differ along which members the replacement changes and the form of the values
    // it writes: every member of the update request is required, so each row replaces all of
    // them.
    let mut rows: Vec<Template> = Vec::new();
    let mut replaced = Template::new("verify-updates");
    replaced.subject = "Confirm your address".to_string();
    replaced.content = "<html><body>Second content</body></html>".to_string();
    rows.push(replaced);
    let mut again = Template::new("verify-updates");
    again.from_email_address = "no-reply@mail.example.net".to_string();
    again.subject = "Bitte bestätigen".to_string();
    again.content = "x".to_string();
    again.success_url = "http://example.com/ok?next=/home".to_string();
    again.failure_url = "http://example.com/no?next=/help".to_string();
    rows.push(again);
    // Back to exactly what the create wrote, which pins that an update is a replacement in
    // both directions.
    rows.push(original.clone());

    for row in &rows {
        let case = format!("update to {:?}", row.subject);
        let updated = ses.update_custom_template(row).await;
        succeeded(&case, &updated);
        assert!(
            updated.is_empty_body(),
            "case {case:?}: UpdateCustomVerificationEmailTemplateResponse carries no members, \
             got {:?}",
            updated.member("TemplateName")
        );

        let read = ses.get_custom_template(&row.name).await;
        succeeded(&case, &read);
        for (member, expected) in [
            ("FromEmailAddress", &row.from_email_address),
            ("TemplateSubject", &row.subject),
            ("TemplateContent", &row.content),
            ("SuccessRedirectionURL", &row.success_url),
            ("FailureRedirectionURL", &row.failure_url),
        ] {
            assert_eq!(
                read.member(member).as_str().unwrap_or_default(),
                expected.as_str(),
                "case {case:?}: expected {member} to be what the update wrote, got {:?}",
                read.member(member)
            );
        }
        // `Tags` is not a member of the update request, so the tags the create attached are
        // what the record still carries.
        assert_eq!(
            read.member("Tags"),
            json!([{"Key": "owner", "Value": "growth"}]),
            "case {case:?}: expected the tags the create attached, got {:?}",
            read.member("Tags")
        );
        // The listing reports the replaced members too: both read the one record.
        let seen = every_page(&ses, &case, None).await;
        assert_eq!(
            seen,
            vec![row.metadata()],
            "case {case:?}: expected the listing to report the replaced members, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn paging_visits_every_stored_template_exactly_once_at_every_page_size() {
    // More templates than the page sizes the cases walk with, and in an order whose
    // lexicographic sort differs from the insertion order.
    const STORED: usize = 9;
    let ses = emulator().await;
    let rows: Vec<Template> = (0..STORED)
        .map(|index| Template::new(&format!("verify-{:04}", STORED - index)))
        .collect();
    stored(&ses, "paging", &rows).await;
    let mut expected: Vec<Vec<String>> = rows.iter().map(Template::metadata).collect();
    expected.sort();

    // EVERY page size from one entry to one past the whole store, plus the absent one, so the
    // rule is asserted over the whole class rather than at one size.
    let sizes: Vec<Option<i32>> = std::iter::once(None)
        .chain((1..=(STORED + 1)).map(|size| Some(size as i32)))
        .collect();
    for page_size in sizes {
        let case = format!("PageSize={page_size:?}");
        let seen = every_page(&ses, &case, page_size).await;
        assert_eq!(
            seen, expected,
            "case {case:?}: expected every stored template once, in name order, got {seen:?}"
        );
    }

    // The default page size is the documented 50, which this store fits inside, so nothing is
    // cut and no token comes back.
    let reply = ses.list_custom_templates(None, None).await;
    let page = listed("absent PageSize", &reply);
    assert_eq!(
        page.len(),
        STORED.min(DEFAULT_PAGE_SIZE),
        "case absent PageSize: expected the whole store inside the default page, got {}",
        page.len()
    );
    assert_eq!(
        next_token(&reply),
        None,
        "case absent PageSize: a store inside one default page yields no NextToken, got {:?}",
        next_token(&reply)
    );
}

#[tokio::test]
async fn an_account_with_no_templates_lists_nothing() {
    let ses = emulator().await;
    for page_size in [None, Some(PAGE_SIZE_BOUNDS.0), Some(PAGE_SIZE_BOUNDS.1)] {
        let case = format!("PageSize={page_size:?} with nothing stored");
        let reply = ses.list_custom_templates(page_size, None).await;
        let page = listed(&case, &reply);
        assert!(
            page.is_empty(),
            "case {case:?}: expected no templates, got {page:?}"
        );
        assert_eq!(
            next_token(&reply),
            None,
            "case {case:?}: expected no NextToken, got {:?}",
            next_token(&reply)
        );
    }
}

#[tokio::test]
async fn templates_of_every_name_form_are_listed_in_name_order() {
    // The rows span the forms an `EmailTemplateName` takes: one character, punctuation,
    // mixed case, digits, a long name and a non-ASCII name.
    let rows: Vec<Template> = [
        "T",
        "Order.Verify_v2-2026__the-one-that-is-sixty-four-characters-long",
        "verify",
        "Verify",
        "verify-v2",
        "verify.v2",
        "領収書",
    ]
    .iter()
    .map(|name| Template::new(name))
    .collect();
    let ses = emulator().await;
    stored(&ses, "name forms", &rows).await;

    let mut expected: Vec<Vec<String>> = rows.iter().map(Template::metadata).collect();
    expected.sort();
    for page_size in [None, Some(1), Some(2), Some(rows.len() as i32)] {
        let case = format!("name forms at PageSize={page_size:?}");
        let seen = every_page(&ses, &case, page_size).await;
        assert_eq!(
            seen, expected,
            "case {case:?}: expected every name once, in order, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_page_size_outside_the_documented_range_is_refused() {
    let ses = emulator().await;
    let rows: Vec<Template> = (0..5)
        .map(|index| Template::new(&format!("verify-{index}")))
        .collect();
    stored(&ses, "page size bounds", &rows).await;
    let (floor, ceiling) = PAGE_SIZE_BOUNDS;

    // Each published bound is served, and the one page size past each is refused.
    for page_size in [floor, floor + 1, ceiling - 1, ceiling] {
        let case = format!("PageSize={page_size} inside the range");
        let reply = ses.list_custom_templates(Some(page_size), None).await;
        let page = listed(&case, &reply);
        assert_eq!(
            page.len(),
            (page_size as usize).min(rows.len()),
            "case {case:?}: expected a page of {} entries, got {}",
            (page_size as usize).min(rows.len()),
            page.len()
        );
    }
    for page_size in [floor - 1, -1, i32::MIN, ceiling + 1, 1_000, i32::MAX] {
        let case = format!("PageSize={page_size} outside the range");
        let refused = ses.list_custom_templates(Some(page_size), None).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.error_code(),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.message(),
            format!("The page size must be between {floor} and {ceiling}"),
            "case {case:?}: expected the refusal to state the published bounds and nothing \
             of the request, got {:?}",
            refused.message()
        );
    }
}

#[tokio::test]
async fn a_page_token_this_listing_never_issued_is_refused() {
    let ses = emulator().await;
    let rows: Vec<Template> = (0..6)
        .map(|index| Template::new(&format!("verify-{index}")))
        .collect();
    stored(&ses, "token refusals", &rows).await;
    let mut expected: Vec<Vec<String>> = rows.iter().map(Template::metadata).collect();
    expected.sort();

    // The cursor the listing itself hands out is accepted, and resumes where the page it was
    // cut from ended.
    let first = ses.list_custom_templates(Some(2), None).await;
    let first_page = listed("the issued cursor", &first);
    let issued = next_token(&first).expect("a store larger than the page size yields a NextToken");
    let second = ses.list_custom_templates(Some(2), Some(&issued)).await;
    assert_eq!(
        listed("the issued cursor", &second),
        expected[first_page.len()..first_page.len() + 2].to_vec(),
        "case the issued cursor: expected the page after the first"
    );

    // Each row is a value shaped unlike anything this listing issues, or one it issued with
    // its tag tampered with. (The cursor a token carries is a POSITION in the order, so a
    // token whose cursor bytes are changed names another position rather than nothing: what
    // makes a token this listing's own is the tag it carries.)
    let tampered = {
        let mut bytes = ::aws_smithy_types::base64::decode(&issued).expect("a token is base64");
        bytes[0] ^= 0x01;
        ::aws_smithy_types::base64::encode(&bytes)
    };
    let rows_of_tokens: Vec<(&str, String)> = vec![
        (
            "a token the caller made up",
            "not-a-real-pagination-token".to_string(),
        ),
        ("a template name sent bare", expected[0][0].clone()),
        ("base64 that carries no tag", "AAAAAA==".to_string()),
        ("a token with a tampered tag", tampered),
        (
            "a token truncated by a character",
            issued[..issued.len() - 2].to_string(),
        ),
        ("a token with characters appended", format!("{issued}ff")),
        (
            "another listing's token over a real position",
            ::aws_smithy_types::base64::encode("sesv2:contact-lists:verify-0"),
        ),
    ];
    for (case, token) in &rows_of_tokens {
        let refused = ses.list_custom_templates(None, Some(token)).await;
        assert_eq!(
            refused.status, 400,
            "case {case} ({token:?}): expected HTTP 400, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.error_code(),
            "BadRequestException",
            "case {case} ({token:?}): expected BadRequestException, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.message(),
            "Invalid next token.",
            "case {case} ({token:?}): expected this service's one wording for a refused cursor, \
             got {:?}",
            refused.message()
        );
    }

    // A refused token changes nothing: the listing still reports every stored template.
    let seen = every_page(&ses, "after the refusals", None).await;
    assert_eq!(
        seen, expected,
        "case after {} refusals: the store must be untouched, got {seen:?}",
        rows_of_tokens.len()
    );
}

#[tokio::test]
async fn a_name_the_account_holds_no_template_under_is_refused_not_found() {
    let ses = emulator().await;
    stored(&ses, "not found", &[Template::new("verify-held")]).await;

    // The rows span the ways a name can miss: a name nothing was ever stored under, one
    // differing from a stored name only in case, one with a stored name as its prefix, and
    // one whose bytes are a stored name's with punctuation added.
    for name in [
        "verify-absent",
        "VERIFY-HELD",
        "verify-held-2",
        "verify-held.",
    ] {
        for (operation, refused) in [
            ("GetCustomVerificationEmailTemplate", ses.get_custom_template(name).await),
            (
                "UpdateCustomVerificationEmailTemplate",
                ses.update_custom_template(&Template::new(name)).await,
            ),
            (
                "DeleteCustomVerificationEmailTemplate",
                ses.delete_custom_template(name).await,
            ),
        ] {
            let case = format!("{operation} on {name:?}");
            assert_eq!(
                refused.status, 404,
                "case {case:?}: expected HTTP 404, got {} {:?}",
                refused.status,
                refused.message()
            );
            assert_eq!(
                refused.error_code(),
                "NotFoundException",
                "case {case:?}: expected NotFoundException, got {:?}",
                refused.error_code()
            );
            assert_eq!(
                refused.message(),
                missing_template_message(name),
                "case {case:?}: expected this service's one wording for the absence, got {:?}",
                refused.message()
            );
        }
    }

    // None of the refusals touched the template the account does hold.
    let read = ses.get_custom_template("verify-held").await;
    succeeded("the held template after the refusals", &read);
    let seen = every_page(&ses, "the held template after the refusals", None).await;
    assert_eq!(
        seen,
        vec![Template::new("verify-held").metadata()],
        "case after the refusals: expected the one stored template, got {seen:?}"
    );
}

#[tokio::test]
async fn a_second_create_under_one_name_is_refused_already_exists() {
    let ses = emulator().await;
    let held = Template::new("verify-taken");
    stored(&ses, "duplicate", std::slice::from_ref(&held)).await;

    // The rows differ in how much of the second create's content differs from the stored
    // template: the name is what decides the conflict, not the rest.
    let mut different = Template::new("verify-taken");
    different.subject = "Something else".to_string();
    different.content = "<html><body>Something else</body></html>".to_string();
    for row in [held.clone(), different] {
        let case = format!("second create of {:?}", row.name);
        let refused = ses.create_custom_template(&row).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.error_code(),
            "AlreadyExistsException",
            "case {case:?}: expected AlreadyExistsException, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.message(),
            format!(
                "Custom verification email template <{}> already exists.",
                row.name
            ),
            "case {case:?}: expected the refusal to name the template, got {:?}",
            refused.message()
        );
        // The refused create left the stored template exactly as it was.
        let read = ses.get_custom_template(&row.name).await;
        succeeded(&case, &read);
        assert_eq!(
            read.member("TemplateContent").as_str().unwrap_or_default(),
            held.content,
            "case {case:?}: expected the stored content to be untouched, got {:?}",
            read.member("TemplateContent")
        );
    }
}

#[tokio::test]
async fn a_sender_this_account_has_not_verified_is_refused() {
    let ses = emulator().await;
    let held = Template::new("verify-held");
    stored(&ses, "sender gate", std::slice::from_ref(&held)).await;

    // The rows span the ways a sender can be one the account has not proved it owns: a
    // mailbox in a domain it holds no identity for, a mailbox whose domain only resembles a
    // verified one, a subdomain of nothing verified, and a sender carrying a display name
    // around such an address.
    let unverified: Vec<&str> = vec![
        "verify@elsewhere.example",
        "verify@notexample.com",
        "verify@example.com.example",
        "Verification <verify@elsewhere.example>",
    ];
    for sender in &unverified {
        // A CREATE for such a sender is refused, and nothing is stored for it.
        let mut created = Template::new("verify-unverified-sender");
        created.from_email_address = (*sender).to_string();
        let case = format!("create from {sender:?}");
        let refused = ses.create_custom_template(&created).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.error_code(),
            "NotFoundException",
            "case {case:?}: expected NotFoundException, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.message(),
            format!("The from email address <{sender}> is not verified"),
            "case {case:?}: expected the refusal to name the sender, got {:?}",
            refused.message()
        );
        let read = ses.get_custom_template(&created.name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: expected no template to have been stored, got {} {:?}",
            read.status,
            read.message()
        );

        // So is an UPDATE that would leave a template with such a sender, and the stored
        // template keeps the sender it had.
        let mut replacement = held.clone();
        replacement.from_email_address = (*sender).to_string();
        let case = format!("update to {sender:?}");
        let refused = ses.update_custom_template(&replacement).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.message(),
            format!("The from email address <{sender}> is not verified"),
            "case {case:?}: expected the refusal to name the sender, got {:?}",
            refused.message()
        );
        let read = ses.get_custom_template(&held.name).await;
        succeeded(&case, &read);
        assert_eq!(
            read.member("FromEmailAddress").as_str().unwrap_or_default(),
            held.from_email_address,
            "case {case:?}: expected the stored sender to be untouched, got {:?}",
            read.member("FromEmailAddress")
        );

        // An update naming BOTH an unverified sender and a name the account holds nothing
        // under is refused on the SENDER: the sender is weighed before the name is looked up.
        let mut ghost = Template::new("verify-absent");
        ghost.from_email_address = (*sender).to_string();
        let case = format!("update of an absent name from {sender:?}");
        let refused = ses.update_custom_template(&ghost).await;
        assert_eq!(
            refused.message(),
            format!("The from email address <{sender}> is not verified"),
            "case {case:?}: expected the sender to be weighed first, got {:?}",
            refused.message()
        );
    }

    // A sender in a verified DOMAIN is served, in the domain itself and in a subdomain of it,
    // which is what the gate reads.
    for sender in [
        "anything@example.com",
        "anything@mail.example.com",
        "Verification <anything@example.com>",
    ] {
        let mut served = Template::new("verify-served");
        served.from_email_address = sender.to_string();
        let case = format!("create from {sender:?}");
        let created = ses.create_custom_template(&served).await;
        succeeded(&case, &created);
        let deleted = ses.delete_custom_template(&served.name).await;
        succeeded(&case, &deleted);
    }
}

#[tokio::test]
async fn content_from_the_documented_size_on_is_refused() {
    let ses = emulator().await;
    // The published bound, and the size just inside it: "the total size of the email must be
    // less than 10 MB", so the bound itself is already too large.
    let mut inside = Template::new("verify-inside-the-bound");
    inside.content = "c".repeat(MAX_CONTENT_BYTES - 1);
    stored(&ses, "content inside the bound", std::slice::from_ref(&inside)).await;
    let read = ses.get_custom_template(&inside.name).await;
    succeeded("content inside the bound", &read);
    assert_eq!(
        read.member("TemplateContent")
            .as_str()
            .unwrap_or_default()
            .len(),
        MAX_CONTENT_BYTES - 1,
        "case content inside the bound: expected the whole content to be stored"
    );

    for (case, size) in [
        ("at the bound", MAX_CONTENT_BYTES),
        ("past the bound", MAX_CONTENT_BYTES + 1),
    ] {
        let mut too_large = Template::new("verify-past-the-bound");
        too_large.content = "c".repeat(size);
        let refused = ses.create_custom_template(&too_large).await;
        assert_eq!(
            refused.status, 400,
            "case create {case}: expected HTTP 400, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.error_code(),
            "BadRequestException",
            "case create {case}: expected BadRequestException, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.message(),
            "The total size of the custom verification email must be less than 10 MB.",
            "case create {case}: expected the documented condition, got {:?}",
            refused.message()
        );
        // Nothing was stored for the refused create.
        let read = ses.get_custom_template(&too_large.name).await;
        assert_eq!(
            read.status, 404,
            "case create {case}: expected no template to have been stored, got {} {:?}",
            read.status,
            read.message()
        );

        // The same bound on the update path, which leaves the stored content alone.
        let mut replacement = inside.clone();
        replacement.content = "c".repeat(size);
        let refused = ses.update_custom_template(&replacement).await;
        assert_eq!(
            refused.status, 400,
            "case update {case}: expected HTTP 400, got {} {:?}",
            refused.status,
            refused.message()
        );
        assert_eq!(
            refused.message(),
            "The total size of the custom verification email must be less than 10 MB.",
            "case update {case}: expected the documented condition, got {:?}",
            refused.message()
        );
        let read = ses.get_custom_template(&inside.name).await;
        assert_eq!(
            read.member("TemplateContent")
                .as_str()
                .unwrap_or_default()
                .len(),
            MAX_CONTENT_BYTES - 1,
            "case update {case}: expected the stored content to be untouched"
        );
    }
}
