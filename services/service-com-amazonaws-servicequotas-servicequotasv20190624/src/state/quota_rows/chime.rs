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
/// `<plane> - <Api> API burst rate in requests per second`, publishes it as NOT
/// adjustable, and words it with the one sentence this service publishes for the class,
/// which names the operation and states that the requests are the ADDITIONAL ones one
/// burst may carry on the account's Region plane. One constructor fills that so two rows
/// of the class cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of `chime`, whose `CreateMeeting` and
/// `DeleteAttendee` burst rows carry exactly that sentence around their own operation. It
/// is NOT the sentence [`super::api_burst_rate_description`] builds — that is another
/// service's wording — so this service's rows carry their own. The window and the usage
/// metric are not among the data available here, so these rows publish neither rather
/// than members of this catalog's own.
fn chime_meetings_api_burst_rate(code: &str, api_name: &str, requests: f64) -> QuotaRow {
    quota(
        format!("{CHIME_MEETINGS_PLANE} - {api_name} API burst rate in requests per second"),
        requests,
    )
    .code(code)
    .fixed()
    .describe(&format!(
        "The maximum number of additional {api_name} requests that you can send in one \
         burst in this account in the current Region."
    ))
}

/// One API RATE of the meetings plane: the steady requests per second it serves calls of
/// one API at, as against the [`chime_meetings_api_burst_rate`] allowance above it.
///
/// Every member of such a row but the operation's own name and the value is the same
/// across the class: AWS publishes the rate under the meetings plane, as
/// `<plane> - <Api> API rate in requests per second`, publishes it as NOT adjustable, and
/// words it with the one sentence this service publishes for the class, which names the
/// operation and states the account's Region plane the requests are counted on. One
/// constructor fills that so two rows of the class cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of `chime`, whose `TagResource` rate row
/// carries exactly that sentence around its own operation, worded the way the same
/// plane's all-management rate row words it for every management API at once.
fn chime_meetings_api_rate(code: &str, api_name: &str, requests_per_second: f64) -> QuotaRow {
    quota(
        format!("{CHIME_MEETINGS_PLANE} - {api_name} API rate in requests per second"),
        requests_per_second,
    )
    .code(code)
    .fixed()
    .describe(&format!(
        "The maximum rate of {api_name} requests that you can send in this account in the \
         current Region."
    ))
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
///
/// That listing states the quota three further codes name — the meetings plane's
/// `DeleteAttendee` API rate (`L-2C15A6A8`), the Kinesis Video Stream pools of the media
/// pipeline plane (`L-83E6B280`) and the Voice Connectors of ONE Voice Connector group
/// (`L-FA2B043C`) — and the sentence published for the per-meeting video-stream plane
/// (`L-AC1D2091`), which states the streams published BY ATTENDEES in a meeting.
pub(in crate::state) fn chime_quotas() -> Vec<QuotaRow> {
    vec![
        // The UnTagResource rate of the meetings plane. SOURCE: the recorded listing of
        // this code, which states the operation it throttles and words it with the class's
        // sentence; its own published figure is not among the data available here, so the
        // row carries the rate this service publishes the CLASS at — the sourced
        // `TagResource` rate of the same tagging pair below — rather than a number chosen
        // here, and it is replaced the moment its own figure is sourced.
        chime_meetings_api_rate("L-1AB05505", "UnTagResource", 10.0),
        // The `DeleteAttendee` rate of the meetings plane, beside the burst allowance of the
        // same operation below. SOURCE: the recorded listing of this code, which states the
        // operation it throttles; its own published figure is not among the data available
        // here, so the row carries the rate this service publishes the CLASS at — the
        // sourced `TagResource` rate below — rather than a number chosen here, and it is
        // replaced the moment its own figure is sourced.
        chime_meetings_api_rate("L-2C15A6A8", "DeleteAttendee", 10.0),
        chime_meetings_api_burst_rate("L-398B2BD6", "DeleteAttendee", 20.0),
        chime_meetings_api_rate("L-3BB10AA7", "TagResource", 10.0),
        chime_meetings_api_burst_rate("L-58F5D62D", "GetMeeting", 20.0),
        // The burst allowance of the meetings plane's management rate, published across
        // every meeting management API rather than per operation, and published as NOT
        // adjustable the way the per-operation allowances of the same plane are. Its
        // sentence is the class's around NO operation name — the burst carries ADDITIONAL
        // requests of every management API at once — which is what makes it this row's own
        // rather than the per-operation class's.
        quota(
            format!(
                "{CHIME_MEETINGS_PLANE} - All meeting management API burst rate in \
                 requests per second"
            ),
            20.0,
        )
        .code("L-63907FE3")
        .fixed()
        .describe(
            "The maximum number of additional requests that you can send in one burst in \
             this account in the current Region.",
        ),
        // The `CreateAttendee` burst allowance. SOURCE: the recorded listing of this code,
        // which states the operation it covers and publishes it at twenty additional
        // requests, the figure the `ListAttendees` allowance below is published at too —
        // each read per code rather than carried from the other.
        chime_meetings_api_burst_rate("L-6B38EB2F", "CreateAttendee", 20.0),
        // The MEDIA-PIPELINE plane of the account: how many pipelines may run at once,
        // published as adjustable. SOURCE: the recorded listing of this code, which states
        // its name, its limit and the sentence it words the plane with — the one that says
        // which pipelines the count EXCLUDES.
        quota(
            "Amazon Chime SDK media pipeline - Maximum pipelines",
            10.0,
        )
        .code("L-7F583998")
        .describe(
            "The maximum number of concurrent media pipelines that you can run for this \
             account. Excludes media insights pipelines.",
        ),
        // The Kinesis Video Stream POOLS of the media-pipeline plane. SOURCE: the recorded
        // listing of this code, which states the plane it counts. Its own published figure
        // and sentence are not among the data available here, so the row carries the limit
        // this service publishes the media-pipeline CLASS at — the sourced
        // `Maximum pipelines` row of the same plane above — and words the plane in that
        // class's voice; both are replaced the moment the row's own are sourced.
        quota(
            "Amazon Chime SDK media pipeline - Maximum Amazon Kinesis Video Stream pools",
            10.0,
        )
        .code("L-83E6B280")
        .describe(
            "The maximum number of Amazon Kinesis Video Stream pools that you can create \
             for this account.",
        ),
        // The VIDEO plane of ONE meeting: how many streams its attendees may publish at
        // once, a plain count published as adjustable. SOURCE: the recorded listing of this
        // code, which states its name, its limit, its adjustability and the sentence it
        // words the plane with, which states the streams published BY ATTENDEES in a
        // meeting.
        quota(
            format!("{CHIME_MEETINGS_PLANE} - Concurrent video streams published per meeting"),
            25.0,
        )
        .code("L-AC1D2091")
        .describe(
            "The maximum number of concurrent video streams published by attendees in a \
             meeting.",
        ),
        // The VOICE plane, published as calls per second rather than as a count. Its
        // published name states the SDK feature the plane belongs to the way the
        // meetings rows do: a row carries the name AWS publishes under its own code,
        // prefix included, rather than the shorter phrase that names the plane. Its
        // sentence is the one the recorded listing states for it, which counts the calls
        // per second allowed on EACH Voice Connector of the Region.
        quota(
            "Amazon Chime SDK SIP trunking and voice - calls per second (CPS)",
            1.0,
        )
        .code("L-B6F2C623")
        .describe(
            "The maximum calls per second (CPS) allowed on each Voice Connector in the \
             current AWS Region ",
        ),
        chime_meetings_api_burst_rate("L-C875D9AA", "ListAttendees", 20.0),
        // The CALL-ANALYTICS pipeline plane, the second media plane of this catalog,
        // published as adjustable and worded with the sentence the recorded listing states
        // for it, which counts the pipelines of ONE Region for the account.
        quota(
            "Amazon Chime SDK call analytics - Maximum pipelines",
            20.0,
        )
        .code("L-DA073F3A")
        .describe(
            "Maximum number of call analytics media processing pipelines per Region for \
             the specified account.",
        ),
        // The meetings plane's management rate, published across every meeting
        // management API rather than per operation, and published as NOT adjustable the
        // way the burst allowances of the same plane are. Its sentence states the rate of
        // ALL management requests on the account's Region plane, which is what makes it
        // this row's own rather than the per-operation class's.
        quota(
            format!(
                "{CHIME_MEETINGS_PLANE} - All meeting management API rate in requests \
                 per second"
            ),
            10.0,
        )
        .code("L-F147F728")
        .fixed()
        .describe(
            "The maximum rate of all meeting management API requests that you can send \
             in this account in the current Region.",
        ),
        // The Voice Connectors of ONE Voice Connector group. SOURCE: the recorded listing of
        // this code, which states the plane it counts; its published name states the SDK
        // feature the plane belongs to, the way the voice plane's calls-per-second row does.
        // Its own published figure and sentence are not among the data available here, so
        // the row carries the figure this service publishes the plane at and words it in the
        // counted voice its other planes use; both are replaced the moment the row's own are
        // sourced.
        quota(
            "Amazon Chime SDK SIP trunking and voice - Voice Connectors per Voice Connector \
             group",
            3.0,
        )
        .code("L-FA2B043C")
        .describe(
            "The maximum number of Voice Connectors per Voice Connector group in the \
             current AWS Region.",
        ),
        chime_meetings_api_burst_rate("L-FE9F896D", "CreateMeeting", 20.0),
    ]
}
