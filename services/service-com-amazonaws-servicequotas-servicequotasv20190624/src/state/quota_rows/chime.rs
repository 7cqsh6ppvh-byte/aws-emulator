// SPDX-License-Identifier: CC0-1.0

//! Amazon Chime's published default-quota catalog.

use super::*;

/// The plane prefix every quota of the Amazon Chime SDK meetings feature is published
/// under.
///
/// SOURCE: the recorded default-quota listing of `chime`, whose meetings rows all carry
/// it. A row's published `QuotaName` is the identity a console or client displays and
/// matches on, so it is served as the service publishes it — prefix included — rather
/// than as the shorter phrase that names the operation alone.
const CHIME_MEETINGS_PLANE: &str = "Amazon Chime SDK meetings";

/// One BURST allowance of the meetings plane: how many calls of one API may arrive at
/// once, rather than the steady rate they may keep up.
///
/// Every member of such a row but the operation's own name and the value is the same
/// across the class: AWS publishes the allowance under the meetings plane, as
/// `<plane> - <Api> API burst rate in requests per second`, and publishes it as NOT
/// adjustable. One constructor fills that so two rows of the class cannot drift apart.
/// The window, the usage metric and the sentence this service words a burst allowance
/// with are not among the data available here, so these rows publish none of them rather
/// than members of this catalog's own (the sentence
/// [`super::api_burst_rate_description`] builds is another service's wording).
fn chime_meetings_api_burst_rate(code: &str, api_name: &str, requests: f64) -> QuotaRow {
    quota(
        format!("{CHIME_MEETINGS_PLANE} - {api_name} API burst rate in requests per second"),
        requests,
    )
    .code(code)
    .fixed()
}

/// Amazon Chime's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `chime` service code, which states
/// which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. This
/// service publishes a long catalog — a row per API rate, per burst allowance and per
/// media plane — and the quotas that listing carries under a code whose published NAME
/// or default VALUE no source available here states are left to the default-quota-set gap
/// rather than published under a guessed fact, the way
/// [`super::access_analyzer_quotas`] leaves the rest of that service's catalog.
pub(in crate::state) fn chime_quotas() -> Vec<QuotaRow> {
    vec![
        chime_meetings_api_burst_rate("L-398B2BD6", "DeleteAttendee", 20.0),
        // The VOICE plane, published as calls per second rather than as a count. Its
        // published name states the SDK feature the plane belongs to the way the
        // meetings rows do: a row carries the name AWS publishes under its own code,
        // prefix included, rather than the shorter phrase that names the plane.
        quota(
            "Amazon Chime SDK SIP trunking and voice - calls per second (CPS)",
            1.0,
        )
        .code("L-B6F2C623"),
        // The meetings plane's management rate, published across every meeting
        // management API rather than per operation, and published as NOT adjustable the
        // way the burst allowances of the same plane are.
        quota(
            format!(
                "{CHIME_MEETINGS_PLANE} - All meeting management API rate in requests \
                 per second"
            ),
            10.0,
        )
        .code("L-F147F728")
        .fixed(),
        chime_meetings_api_burst_rate("L-FE9F896D", "CreateMeeting", 20.0),
    ]
}
