// SPDX-License-Identifier: CC0-1.0

//! The URLs a reported action carries: the deep link an action's state names for the
//! resource the action acts on.
//!
//! # The rule this module implements
//!
//! An action type publishes URL TEMPLATES rather than URLs
//! (`ActionTypeSettings$entityUrlTemplate` is "[t]he URL returned to the CodePipeline
//! console that provides a deep link to the resources of the external system"), and a
//! template refers to the action's own configuration by name: `CreateCustomActionType`
//! documents "[y]ou can refer to a name in the configuration properties of the custom
//! action within the URL templates by following the format of {Config:name}".
//! `ActionState$entityUrl` is the other end of that: "[a] URL link for more information
//! about the state of the action, such as a deployment group details page". So the URL a
//! state reports is the template of the action type the action NAMES, with every
//! `{Config:<property>}` reference replaced by the value that action's configuration
//! gives that property — a fact about the stored declaration, which is why it is reported
//! for a declared action whether or not an execution has run it yet.
//!
//! # Which HOST the reported URL names
//!
//! `ActionState$entityUrl` is a link a CALLER FOLLOWS ("[a] URL link for more information
//! about the state of the action, such as a deployment group details page"), so it is
//! announced on the address this emulator was reached at
//! ([`super::announced_authority`]) — the only address a client of this emulator resolves.
//! A link announced on any other host is one no component of this deployment serves: a
//! client that follows it leaves the emulated environment altogether.
//!
//! So a reported link is the published template with the console and Region placeholders
//! it carries resolved for this read, its `{Config:<property>}` references filled in, and
//! its scheme and authority replaced by this emulator's ([`announced_on`]): WHICH resource
//! the link names — the path, the query and the fragment the template lays out, carrying
//! the segments the action's own configuration gives — is the action type's and the
//! action's, and WHERE it is served is this emulator's.
//!
//! That is not the reading for the TEXT of a modelled member this service PUBLISHES about
//! another system. An action type's `entityUrlTemplate` is "[t]he URL returned to the
//! CodePipeline console that provides a deep link to the resources of the external
//! system", a template a console resolves rather than an address this service hands out,
//! so the catalog reports it as that system publishes it, placeholders and all
//! ([`super::built_in_catalog`]), and only the link RESOLVED from it is announced here.
//!
//! Nothing here opens a connection or resolves a name: the template is a response string
//! and the result is one too.

use super::*;

/// The reference an action type's URL template names one of the action's configuration
/// properties with, as `CreateCustomActionTypeInput$configurationProperties` documents
/// it (`{Config:<property>}`).
const CONFIG_REFERENCE_PREFIX: &str = "{Config:";

/// The most characters a reported URL carries: `ActionState$entityUrl` targets `Url`,
/// `@length(min: 1, max: 2048)` (`smithy_query query="shape" shape="ActionState"`).
const MAX_URL: usize = 2_048;

/// The settings the action type `id` publishes, or `None` when this account can reach no
/// action type with that identity, or that action type publishes none.
///
/// A registration of the identity wins over the catalog the service provides itself,
/// exactly as the listing's own view of both does
/// ([`ComAmazonawsCodepipelineCodepipeline20150709State::action_type_catalog`]), so one
/// action type cannot publish two different sets of URLs.
pub fn action_type_settings(
    store: &ComAmazonawsCodepipelineCodepipeline20150709State,
    id: &ActionTypeId,
) -> Option<ActionTypeSettings> {
    match store.registered_action_type(&ActionTypeKey::from_id(id)) {
        Some(record) => record.settings.clone(),
        None => built_in_action_type(id)?.record().settings,
    }
}

/// The `ActionState$entityUrl` of the declared action `action`, or `None` when its action
/// type publishes no `entityUrlTemplate` or the template names a configuration property
/// the action does not configure.
///
/// `execution` is the execution whose run of the action is being reported, when one has
/// run it: its variables are what the action's configuration placeholders resolve to
/// ([`execution::resolved_configuration`]), so the link names the resource the action
/// really acted on rather than the unresolved `#{namespace.key}` text.
///
/// `region` is the Region the state is being read for — the Region whose console page the
/// action type's template lays out ([`resolve_catalog_placeholders`]).
///
/// `authority` is the `host[:port]` this emulator was reached at
/// ([`super::announced_authority`]), which the reported link is announced on (see the
/// module note on the host a followed link carries).
pub fn action_entity_url(
    store: &ComAmazonawsCodepipelineCodepipeline20150709State,
    action: &ActionDeclaration,
    execution: Option<&PipelineExecutionRecord>,
    region: &str,
    authority: &str,
) -> Option<String> {
    let template = action_type_settings(store, &action.action_type_id)?.entity_url_template?;
    let template = resolve_catalog_placeholders(&template, region, authority);
    let variables = execution
        .map(PipelineExecutionRecord::resolution_variables)
        .unwrap_or_default();
    let configuration = execution::resolved_configuration(action, &variables);
    announced_on(authority, &resolve_url_template(&template, &configuration)?)
}

/// `template` with the two placeholders a PUBLISHED template carries for the console it
/// opens in and the Region that console is read in
/// ([`super::CATALOG_CONSOLE_PLACEHOLDER`], [`super::CATALOG_REGION_PLACEHOLDER`])
/// resolved for this read.
///
/// A published template keeps both (`super::built_in_catalog` states why), and this is the
/// one end that resolves them: a link a caller FOLLOWS names one console and one Region,
/// and the console a client of this deployment can reach is this emulator itself
/// ([`announced_on`] holds every reported link to that same address), so the console
/// placeholder resolves to the address this read arrived on and the Region placeholder to
/// the Region the state is read for. A template naming neither — a partner's own page, or
/// one a caller registered — resolves to itself.
fn resolve_catalog_placeholders(template: &str, region: &str, authority: &str) -> String {
    template
        .replace(
            super::CATALOG_CONSOLE_PLACEHOLDER,
            &format!("{ANNOUNCED_SCHEME}{authority}"),
        )
        .replace(super::CATALOG_REGION_PLACEHOLDER, region)
}

/// The scheme every address this emulator announces is reached over: every listener of
/// this process presents the core's certificate, so a link it hands out is an HTTPS one
/// ([`super::announced_authority`] answers an authority for exactly that reason).
const ANNOUNCED_SCHEME: &str = "https://";

/// `link` as this emulator announces it: the resource `link` names — its path, query and
/// fragment — served on `authority`.
///
/// A published template names the external system's own console, which no component of
/// this deployment serves, so the part of a FOLLOWED link that says WHERE is this
/// emulator's and the part that says WHICH RESOURCE is the template's. `None` when the
/// result would pass [`MAX_URL`], the length the member carrying it is modelled for.
///
/// `link`'s own authority is dropped when it has one — a scheme and authority
/// (`https://host/path`), or an authority alone (`//host/path`) — and a reference that
/// names none is a path of this emulator's as it stands. A `://` that appears only AFTER
/// the path has begun is part of the path, the query or the fragment and names no
/// authority, so a template carrying one in a query keeps it.
pub fn announced_on(authority: &str, link: &str) -> Option<String> {
    let resource = match link.split_once("://") {
        // A scheme, which is the text before the separator, only when the separator comes
        // before the path, the query and the fragment all begin.
        Some((scheme, rest))
            if !scheme.is_empty() && !scheme.contains(['/', '?', '#']) =>
        {
            after_authority(rest)
        }
        _ => match link.strip_prefix("//") {
            Some(rest) => after_authority(rest),
            None => link,
        },
    };
    let announced = match resource.chars().next() {
        None => format!("{ANNOUNCED_SCHEME}{authority}"),
        Some('/') => format!("{ANNOUNCED_SCHEME}{authority}{resource}"),
        // A relative reference, or one opening straight on a query or a fragment, is
        // served at the root of this emulator.
        Some(_) => format!("{ANNOUNCED_SCHEME}{authority}/{resource}"),
    };
    (announced.chars().count() <= MAX_URL).then_some(announced)
}

/// What follows the authority at the start of `rest`: its path, query and fragment, or the
/// empty string for a reference that is an authority and nothing else.
fn after_authority(rest: &str) -> &str {
    match rest.find(['/', '?', '#']) {
        Some(at) => &rest[at..],
        None => "",
    }
}

/// `template` with every `{Config:<property>}` reference replaced by `configuration`'s
/// value for that property.
///
/// `None` — the action reports no URL of this kind at all — when a reference names a
/// property the action does not configure (the link would carry template text where a
/// resource name belongs) or when the result would pass [`MAX_URL`], the length the
/// member carrying it is modelled for. A template with no reference in it resolves to
/// itself.
///
/// A replacement's own text is never re-scanned: a configuration value that itself looks
/// like a reference is substituted literally, so no chain of configuration values can
/// expand one template beyond the single pass this makes.
///
/// The walk is [`references::substitute_references`], the one scanner both reference forms
/// of this service are walked by, under the
/// [`Unresolved::NoResolution`](references::Unresolved::NoResolution) policy: a URL is
/// either the resource's or absent.
pub fn resolve_url_template(
    template: &str,
    configuration: &BTreeMap<String, String>,
) -> Option<String> {
    references::substitute_references(
        template,
        CONFIG_REFERENCE_PREFIX,
        MAX_URL,
        references::Unresolved::NoResolution,
        &references::value_in(configuration),
    )
}
