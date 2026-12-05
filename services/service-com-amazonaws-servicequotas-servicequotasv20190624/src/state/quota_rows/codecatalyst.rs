// SPDX-License-Identifier: CC0-1.0

//! Amazon CodeCatalyst's published default-quota catalog.

use super::*;

/// Amazon CodeCatalyst's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `codecatalyst` service code, which
/// states which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order: the
/// SSO-group plane of a team (`L-1EE0DDBE`), the team plane (`L-5047C089`) and the
/// package-repository plane (`L-FBB0CB2B`) are published beside the package and
/// membership planes this catalog already carried, each with the limit that listing
/// states for its own code. That listing also states the PROJECT-BLUEPRINT plane
/// (`L-4C7E2CDD`) and the package-asset FILE-SIZE plane (`L-6FC3E6A1`, which it publishes
/// as not adjustable), each at the limit it carries for the code.
///
/// The rest of that listing's codes are left to the default-quota-set gap rather than
/// published under a guessed name or value, the way [`super::access_analyzer_quotas`]
/// leaves the rest of that service's catalog: the comment plane of a pull request
/// (`L-32F74AB5`) among them, whose published limit no source available here states.
///
/// The RULE the recorded listing states for one of these rows is that the sentence of the
/// package-asset plane (`L-861435F6`) is the counted plane's own phrase in the
/// `The maximum number of …` form ([`super::maximum_number_phrase`]), without a closing
/// stop. It is the sentence of THAT row only: the same form around another row's own phrase
/// is not what this service publishes for it, so every other row carries no sentence rather
/// than one worded here.
///
/// Every COUNTED row this service publishes is published as NOT adjustable: the quotas are
/// fixed by the product's own structure, so each row states that rather than taking the
/// adjustable shape most published quotas have.
pub(in crate::state) fn codecatalyst_quotas() -> Vec<QuotaRow> {
    vec![
        // The identity planes of a team: the SSO groups it may draw members from, beside
        // the members themselves further down.
        quota("Number of SSO groups in a team", 5.0)
            .code("L-1EE0DDBE")
            .fixed(),
        // The PROJECT BLUEPRINTS of the product, under the code the recorded listing binds
        // that plane to and at the limit it states for it.
        quota("Number of project blueprints", 100.0)
            .code("L-4C7E2CDD")
            .fixed(),
        // The TEAM plane of the product itself.
        quota("Number of teams", 100.0).code("L-5047C089").fixed(),
        // The size ONE package asset's file may reach, under the code the recorded listing
        // binds that plane to, at the limit and with the adjustability it states for it.
        // The catalog's own `None` is the unit: this service publishes the measure of a
        // sized plane in the row's sentence rather than in `Unit`, the way the
        // capacity planes of [`super::fsx_quotas`] are published, and that sentence is not
        // among the data available here, so the row carries none.
        quota("Package asset file size", 5.0)
            .code("L-6FC3E6A1")
            .fixed(),
        // The asset plane of ONE package version, with the sentence the recorded listing
        // states for the row — which words the plane by the PACKAGE version it counts in.
        quota("Number of assets in a version", 150.0)
            .code("L-861435F6")
            .fixed()
            .describe(&maximum_number_phrase("assets in a package version")),
        // How many package repositories one search of this service's package plane
        // reaches.
        quota("Upstream package repositories searched", 25.0)
            .code("L-AF962739")
            .fixed(),
        // The membership plane of a team.
        quota("Number of users in a team", 1000.0)
            .code("L-B22DB613")
            .fixed(),
        // How many repositories one package repository may draw directly from.
        quota("Number of direct upstream repositories", 10.0)
            .code("L-C5F8A35A")
            .fixed(),
        // The package-repository plane of the product.
        quota("Number of package repositories", 1000.0)
            .code("L-FBB0CB2B")
            .fixed(),
    ]
}
