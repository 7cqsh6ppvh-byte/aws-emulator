// SPDX-License-Identifier: CC0-1.0

//! The account's CAPTCHA application integration: the URL every operation that reports one
//! publishes, and the integration this emulator SERVES at that URL.
//!
//! `ListAPIKeysResponse$ApplicationIntegrationURL` is "the CAPTCHA application integration
//! URL, for use in your JavaScript implementation" and `GetWebACLResponse$ApplicationIntegrationURL`
//! "the URL to use in SDK integrations" — an address a client LOADS the integration FROM: a
//! script element in a page, a build step that fetches the integration, a host allow-list
//! entry something then loads from. AWS publishes it as
//! `https://<id>.<region>.captcha-sdk.awswaf.com/<id>/` and serves the integration itself at
//! the host it names, so a client that follows the URL gets the integration.
//!
//! That is two halves, and both are this module's:
//!
//! * WHERE the URL is published. The form AWS publishes is kept whole apart from the ZONE
//!   those labels sit over: a public AWS host is not an address this emulator answers on — a
//!   client that followed one would leave the emulated environment altogether, and load
//!   nothing of this emulator's — so the integration id, the Region and the label that says
//!   what the host serves are published over the zone this emulator announces its own names
//!   in, carrying the port the answering request arrived on
//!   ([`application_integration_url`], [`integration_host`], read through the tree's own
//!   `service_common::data_plane_addressing`). RFC 6761 reserves that zone for the interface
//!   the core binds its listeners on, so the published name resolves to this process. The
//!   path keeps the account's [`CAPTCHA_INTEGRATION_ID_LENGTH`]-character integration id as
//!   its single segment and the trailing `/` a client appends an entry point to.
//! * WHAT is served there. An address that answers nothing publishes no integration, so the
//!   documents the plane answers with are here ([`integration_asset`], served by
//!   [`crate::service::captcha_integration`]): the integration URL itself, which IS the
//!   address a page loads the integration from, the two entry points WAF's client application
//!   integration documents a page loading it by — `jsapi.js` for the CAPTCHA API and
//!   `challenge.js` for the challenge API — and an index naming them for a reader that opens
//!   the address in a browser.
//!
//! What the served script carries is what this emulator can BACK: the WAF token the document
//! already holds — the `aws-waf-token` cookie WAF's own scripts keep it in, which is the
//! cookie this service's data plane inspects ([`crate::service::edge`]) — the fetch that
//! carries that cookie, and the reading of the action header that plane stamps on a request it
//! intercepted. It acquires no token of its own: nothing in this emulator solves a CAPTCHA
//! puzzle or runs a challenge, which is the limit the data plane's own token inspection
//! already states, so the script reports a document that holds no token as holding none
//! rather than handing a client a value WAF never issued.

use super::*;

/// The domain AWS itself serves the CAPTCHA and challenge JavaScript integration from.
///
/// The NAME of the integration, which the account's own integration id is derived from
/// ([`captcha_integration_id`]). It is never the host this emulator publishes: this emulator
/// neither owns nor answers on it (see the module docs), so the URL it hands a caller names
/// the address this emulator was reached at instead ([`application_integration_url`]).
const CAPTCHA_SDK_DOMAIN: &str = "captcha-sdk.awswaf.com";

/// How many lowercase hex characters the integration id in
/// [`application_integration_url`] carries.
///
/// The id WAF publishes the CAPTCHA integration under is a SIX-byte id rendered as
/// hex, so the path segment is twelve characters wide. A client that splits the id
/// out of the URL — to build a script tag, a host allow-list entry or a CSP entry —
/// or that recovers the integration id from it, reads an id of that width, so that is
/// the width the URL is composed from.
pub const CAPTCHA_INTEGRATION_ID_LENGTH: usize = 12;

/// How many bytes of the account digest the id is rendered from: two lowercase hex
/// characters per byte.
const CAPTCHA_INTEGRATION_ID_BYTES: usize = CAPTCHA_INTEGRATION_ID_LENGTH / 2;

/// How many bytes the digest the id is drawn from carries, read off the digest type
/// itself rather than written out, so the bound below stays true of whichever digest
/// [`captcha_integration_id`] renders.
const CAPTCHA_DIGEST_BYTES: usize =
    <<::sha2::Sha256 as ::sha2::digest::OutputSizeUser>::OutputSize as ::sha2::digest::typenum::Unsigned>::USIZE;

/// The id is a whole number of bytes of a digest that HAS that many bytes, so the
/// slice [`captcha_integration_id`] renders is always there and always renders the
/// full width above.
const _: () = assert!(
    CAPTCHA_INTEGRATION_ID_BYTES <= CAPTCHA_DIGEST_BYTES
        && CAPTCHA_INTEGRATION_ID_LENGTH.is_multiple_of(2)
);

/// The id of this account's CAPTCHA integration: the path segment of
/// [`application_integration_url`], and the segment the plane that serves the integration
/// recognises a request for it by ([`addressed_integration`]).
///
/// An account's integration is not a resource a caller creates — nothing in this
/// model mints or names one — so the id is a PROPERTY of the account: the same
/// value on every call, derived from the account the emulator serves (the `sha2`
/// digest this crate renders every other derived value with), never from the
/// request that happens to ask for the URL.
pub fn captcha_integration_id() -> String {
    use ::sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(CAPTCHA_SDK_DOMAIN.as_bytes());
    hasher.update(::engine::emulator_account_id().as_bytes());
    let digest = hasher.finalize();
    ::hex::encode(&digest[..CAPTCHA_INTEGRATION_ID_BYTES])
}

/// The scheme an address this emulator publishes is dialled over when nothing in front of it
/// states another: this emulator's own listener serves TLS.
const HTTPS_SCHEME: &str = "https";

/// The label WAF's integration host carries between the Region and the zone it is served in
/// (`<id>.<region>.captcha-sdk.awswaf.com`): the fixed text that says WHAT the host serves,
/// which is what a client reading the URL recognises the CAPTCHA integration by.
///
/// A label of the published NAME, kept over the zone this emulator announces its own names in
/// ([`integration_host`]) — never over the zone AWS serves, which is what
/// [`CAPTCHA_SDK_DOMAIN`] spells and what this emulator does not answer on.
const CAPTCHA_SDK_LABEL: &str = "captcha-sdk";

/// The `ApplicationIntegrationURL` this account's clients load the JavaScript integration
/// from, for the request `parts` that asked for it on a process served at `served_base` (the
/// base `smithy_server_runtime::OperationContext::endpoint` reports).
///
/// WAF hosts the integration per ACCOUNT and answers its URL whatever keys the account holds
/// — a client reads the URL from a listing BEFORE it mints its first key — so the URL is
/// composed from the account, the Region the request addressed and the address it was
/// answered at, and is the same URL on every call to the same endpoint.
///
/// The form AWS publishes is kept whole apart from the ZONE: the integration id as the
/// leading host label, the Region, the [`CAPTCHA_SDK_LABEL`] that names what the host serves,
/// the same id again as the single path segment, and the trailing `/` a client appends an
/// entry point to. What changes is the zone those labels sit over and the port they carry
/// ([`integration_host`]): a name in AWS's own zone is not an address this emulator answers
/// on — a client that followed one would leave the emulated environment and load nothing —
/// while a name in the zone this emulator announces its own names in resolves to the
/// interface its listeners are bound on, and carries the port the answering request arrived
/// on, so a client that follows the URL reaches the integration this service serves there
/// ([`integration_asset`], [`crate::service::captcha_integration`]).
pub fn application_integration_url(parts: &::http::request::Parts, served_base: &str) -> String {
    let authority =
        ::service_common::data_plane_addressing::announced_emulator_authority(parts, served_base);
    let scheme = ::service_common::data_plane_addressing::forwarded_scheme(&parts.headers)
        .unwrap_or(HTTPS_SCHEME);
    let region = crate::service::requests::request_region(parts);
    format!(
        "{scheme}://{}{}",
        integration_host(&authority, &region),
        integration_path()
    )
}

/// The `host[:port]` this account's integration is published at, for an answering request
/// reached at `authority` and addressed to the Region `region`: the account's integration id,
/// the Region and [`CAPTCHA_SDK_LABEL`] as the leading labels, over the zone this emulator
/// announces its own names in and the port `authority` names.
///
/// The zone is the tree's one reading of which zone this emulator may announce a name of its
/// own in (`service_common::data_plane_addressing::announced_zone_of_authority`), which
/// answers the loopback zone for a process reached at an address literal: RFC 6761 reserves
/// that zone and every name under it for the interface the core binds its listeners on, so a
/// client resolves the published name to this process rather than to anything of AWS's own.
/// The PORT is kept as the answering request carried it, because that is the socket a fetch
/// has to arrive at; an authority naming none is published without one, which is the port
/// the scheme implies.
///
/// Every label drawn from the request is folded into one DNS label through the tree's own
/// reading of that (`service_common::data_plane_addressing::dns_label`), so no value a
/// caller sent can make the published host name an authority the caller chose.
fn integration_host(authority: &str, region: &str) -> String {
    use ::service_common::data_plane_addressing as addressing;

    let zone = addressing::announced_zone_of_authority(authority);
    let labels: Vec<String> = [
        captcha_integration_id(),
        addressing::dns_label(region),
        CAPTCHA_SDK_LABEL.to_string(),
        zone,
    ]
    .into_iter()
    .filter(|label| !label.is_empty())
    .collect();
    let host = labels.join(".");
    match addressing::addressed_port(Some(authority)) {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// The request path this account's CAPTCHA integration is served at: the account's
/// integration id as the path segment and the trailing `/` a client appends an entry point
/// to.
///
/// Shared by the URL every operation publishes ([`application_integration_url`]) and by the
/// route that answers there ([`addressed_integration`]), so the address this service
/// publishes is the address it serves.
pub fn integration_path() -> String {
    format!("/{}/", captcha_integration_id())
}

/// The entry point a request `uri` asks this account's integration for — the path BELOW
/// [`integration_path`], empty for the integration URL itself — or `None` when the request
/// addresses no integration of this account.
///
/// The inverse of the composition above, read through the shared addressing module, so a URL
/// this service published resolves back to the integration it names. The id segment is the
/// account's own, so a path under any other first segment is not this plane's.
pub fn addressed_integration(uri: &str) -> Option<&str> {
    let path = ::service_common::request_path(uri);
    let (segment, within) = ::service_common::data_plane_addressing::first_segment(path)?;
    (segment == captcha_integration_id()).then(|| within.trim_start_matches('/'))
}

/// One document the integration serves: what it is, and the bytes a client loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationAsset {
    /// The media type the document is served as, read off the document's own name through
    /// the tree's one reading of that question
    /// (`service_common::web_media_type::media_type_of_path`) — a script served as anything
    /// else is not executed by a browser that loaded it.
    pub media_type: &'static str,
    /// The document itself.
    pub content: &'static str,
}

/// The entry point WAF's client application integration documents for the CAPTCHA
/// JavaScript API: the page loads `<integration URL>jsapi.js`.
const CAPTCHA_API_ENTRY_POINT: &str = "jsapi.js";

/// The entry point it documents for the challenge JavaScript API:
/// `<integration URL>challenge.js`.
const CHALLENGE_API_ENTRY_POINT: &str = "challenge.js";

/// The name the integration's own index is served under, which is where its media type is
/// read from; the index answers the integration URL itself, which carries no document name.
const INTEGRATION_INDEX_NAME: &str = "index.html";

/// Every document this integration serves: the entry point it is asked for, the name its
/// media type is read from, and the document.
///
/// The integration URL ITSELF (`""`, the URL with nothing appended) answers the client
/// script, because that URL is the integration: "the CAPTCHA application integration URL,
/// for use in your JavaScript implementation" is what a page loads, and a page that appends
/// either of the two entry points WAF documents loads the same integration. The index names
/// those entry points for a reader that opens the address in a browser. Everything else under
/// the integration is a document it does not publish.
const INTEGRATION_ASSETS: &[(&str, &str, &str)] = &[
    ("", CAPTCHA_API_ENTRY_POINT, INTEGRATION_CLIENT_SCRIPT),
    (
        CAPTCHA_API_ENTRY_POINT,
        CAPTCHA_API_ENTRY_POINT,
        INTEGRATION_CLIENT_SCRIPT,
    ),
    (
        CHALLENGE_API_ENTRY_POINT,
        CHALLENGE_API_ENTRY_POINT,
        INTEGRATION_CLIENT_SCRIPT,
    ),
    (
        INTEGRATION_INDEX_NAME,
        INTEGRATION_INDEX_NAME,
        INTEGRATION_INDEX,
    ),
];

/// The document the integration serves for the entry point `within`
/// ([`addressed_integration`]), or `None` for one it publishes nothing at.
pub fn integration_asset(within: &str) -> Option<IntegrationAsset> {
    INTEGRATION_ASSETS
        .iter()
        .find(|(entry_point, _, _)| *entry_point == within)
        .map(|(_, name, content)| IntegrationAsset {
            media_type: ::service_common::web_media_type::media_type_of_path(name),
            content,
        })
}

/// The integration's own index: the document the integration URL itself answers, naming the
/// entry points a page loads the integration by.
const INTEGRATION_INDEX: &str = "<!DOCTYPE html>\n\
    <html lang=\"en\">\n\
    <head><meta charset=\"utf-8\"><title>WAF client application integration</title></head>\n\
    <body>\n\
    <p>This address serves this account's WAF client application integration.</p>\n\
    <ul>\n\
    <li><a href=\"jsapi.js\">jsapi.js</a>: the CAPTCHA JavaScript API.</li>\n\
    <li><a href=\"challenge.js\">challenge.js</a>: the challenge JavaScript API.</li>\n\
    </ul>\n\
    </body>\n\
    </html>\n";

/// The client script the integration URL itself and both documented entry points serve.
///
/// A real script, loadable and runnable by the page that reads the integration URL out of an
/// API answer: it exposes the token this document holds, the fetch that carries it, and the
/// reading of the header the data plane stamps on a request it intercepted. It acquires no
/// token, for the reason the module docs give.
const INTEGRATION_CLIENT_SCRIPT: &str = r#"// The WAF client application integration served
// for this account. It carries the WAF token a document holds and reads what the web ACL in
// front of a protected resource answered; it issues no token of its own.
(function (scope) {
  "use strict";

  // The cookie WAF's own CAPTCHA and challenge scripts keep an acquired token in, and the
  // cookie a web ACL's token inspection reads a request's token out of.
  var TOKEN_COOKIE = "aws-waf-token";
  // The header WAF stamps on a response it served itself for a request a CAPTCHA or a
  // challenge action intercepted.
  var ACTION_HEADER = "x-amzn-waf-action";

  // The token this document holds, or null when it holds none.
  function storedToken() {
    var jar = (scope.document && scope.document.cookie) || "";
    var entries = jar.split(";");
    for (var index = 0; index < entries.length; index++) {
      var entry = entries[index];
      var split = entry.indexOf("=");
      if (split < 0) {
        continue;
      }
      if (entry.slice(0, split).trim() !== TOKEN_COOKIE) {
        continue;
      }
      var value = entry.slice(split + 1).trim();
      if (value.length > 0) {
        return decodeURIComponent(value);
      }
    }
    return null;
  }

  var integration = {
    // Whether this document holds a WAF token at all.
    hasToken: function () {
      return storedToken() !== null;
    },
    // The token this document holds. A document holding none is told so: this integration
    // mints no token, so it hands back no value WAF did not issue.
    getToken: function () {
      var token = storedToken();
      if (token === null) {
        return Promise.reject(new Error("this document holds no " + TOKEN_COOKIE));
      }
      return Promise.resolve(token);
    },
    // A fetch that carries this document's cookies, so the token travels with the request
    // and the web ACL in front of the resource inspects it.
    fetch: function (input, init) {
      var options = {};
      if (init) {
        for (var key in init) {
          if (Object.prototype.hasOwnProperty.call(init, key)) {
            options[key] = init[key];
          }
        }
      }
      options.credentials = "include";
      return scope.fetch(input, options);
    },
    // The action a web ACL took on a response this document already has, or null for a
    // response WAF did not serve itself.
    actionTaken: function (response) {
      var headers = response && response.headers;
      if (!headers || typeof headers.get !== "function") {
        return null;
      }
      return headers.get(ACTION_HEADER);
    }
  };

  scope.AwsWafIntegration = integration;
})(typeof globalThis === "object" ? globalThis : this);
"#;

/// Whether `web_acl` uses the client-application JavaScript integration, which is what
/// decides whether a read of it reports [`application_integration_url`].
///
/// `GetWebACLResponse$ApplicationIntegrationURL` is "the URL to use in SDK integrations
/// with Amazon Web Services managed rule groups … This is only populated if you are
/// using a rule group in your web ACL that integrates with your applications in this
/// way" — so the URL is reported for a web ACL that integrates with the application it
/// protects, and left out for one that does not. Two things make a web ACL one of those:
///
/// * it asks WAF to INJECT the JavaScript SDK into the responses of a protected resource
///   type (`AssociationConfig$ChallengeJavascriptSdkInjection`), which is the integration
///   carried out for the application rather than by it; or
/// * one of its rules runs a managed rule group that integrates with the application —
///   the intelligent-threat-mitigation groups, which acquire their tokens through that
///   SDK ([`ManagedRuleGroupDescriptor::is_advanced_managed_rule_set`]), the group kind
///   the member's own doc names (`AWSManagedRulesATPRuleSet`,
///   `AWSManagedRulesACFPRuleSet`).
///
/// The rule list is walked whole, nestings included ([`nested_statements`]), because a
/// managed rule group reference may sit inside one.
pub fn uses_application_integration(web_acl: &WebACL) -> bool {
    let injects_the_sdk = web_acl.association_config.as_ref().is_some_and(|config| {
        config
            .challenge_javascript_sdk_injection
            .as_ref()
            .is_some_and(|injection| !injection.is_empty())
    });
    if injects_the_sdk {
        return true;
    }
    // A rule group a Firewall Manager policy put in front of or behind this web ACL's
    // own rules runs here too, so a group of that kind integrates with the application
    // just as one of the account's own rules does.
    let managed_for_the_account = web_acl
        .pre_process_firewall_manager_rule_groups
        .iter()
        .chain(web_acl.post_process_firewall_manager_rule_groups.iter())
        .flatten()
        .filter_map(|group| {
            group
                .firewall_manager_statement
                .managed_rule_group_statement
                .as_ref()
        })
        .any(|managed| integrates_with_the_application(&managed.vendor_name, &managed.name));
    if managed_for_the_account {
        return true;
    }
    let mut pending: Vec<&Statement> = web_acl
        .rules
        .iter()
        .flatten()
        .map(|rule| &rule.statement)
        .collect();
    while let Some(statement) = pending.pop() {
        if statement
            .managed_rule_group_statement
            .as_deref()
            .is_some_and(|managed| {
                integrates_with_the_application(&managed.vendor_name, &managed.name)
            })
        {
            return true;
        }
        pending.extend(nested_statements(statement));
    }
    false
}

/// Whether the managed rule group a `(VendorName, Name)` pair names is one that
/// integrates with the protected application: a catalogued group that provides "an
/// advanced set of protections, such as the … rule groups that are used for WAF
/// intelligent threat mitigation"
/// ([`ManagedRuleGroupDescriptor::is_advanced_managed_rule_set`]), which are the groups
/// that acquire their tokens through the client application's SDK. A pair the catalogue
/// holds no group for names nothing that could integrate.
fn integrates_with_the_application(vendor_name: &str, name: &str) -> bool {
    managed_rule_group(vendor_name, name).is_some_and(|group| group.is_advanced_managed_rule_set)
}
