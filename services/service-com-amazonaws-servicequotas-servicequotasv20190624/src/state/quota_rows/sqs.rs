// SPDX-License-Identifier: CC0-1.0

//! Amazon Simple Queue Service's published default-quota catalog.

use super::*;

/// Amazon SQS's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `sqs` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code sqs` reports, which is
/// the "Amazon SQS quotas" page of the Amazon SQS Developer Guide), and the `QuotaCode`s
/// that catalog is keyed on.
///
/// SQS publishes almost all of its quotas as NOT adjustable: they are properties of the
/// queue the service implements — how large a message may be, how long it may be hidden
/// or kept, how many of them may be in flight — rather than allowances an account may ask
/// to have raised. A row that measures something carries the unit AWS publishes it in
/// (bytes for a size, seconds for a window, days for a retention) rather than being a
/// bare count.
///
/// The recorded listing states the quota published under `L-98134C75` (`Attributes per
/// Message`, 10, with the sentence SQS words it with), under `L-81970B52` (`Message Size
/// in S3 Bucket`, 2 Gigabytes), under `L-BBEFA6CF` (`Queue Policy Size`, 8192 Bytes, NOT
/// adjustable), under `L-BF2A6161` (`UTF-8 Queue Tag Value Length`, 256), under
/// `L-9F628B95` (`Statements per Queue Policy`, 20), under `L-4FF3DAAF` (`Batched Message
/// ID Length`, 80), under `L-B2A3B9D5` (`Message Invisibility Period`, 0 Seconds), under
/// `L-2DA3E3B2` (`Message Retention Time`, in seconds), under `L-A01B4DF0` (`UTF-8 Queue
/// Tag Key Length`, 128), under `L-F115E65A` (`Messages per Batch`, 10), under
/// `L-C491D5A4` (`In-Flight Messages per Standard Queue`, 120000, in `Unit` `None`), under
/// `L-E8A9C91E` (`Queue Name Length`, 80, in `Unit` `None`), under `L-A7816957` (`Queue
/// Delivery Delay`, the delay a delay queue applies, published in `Unit` `None` with the
/// minutes in the quota's own sentence), under `L-49DA5CEC` (`Message Size`, 1024
/// Kilobytes), under `L-79B6240C` (`Actions per Queue Policy`, 7) and under `L-4BE1B2BD`
/// (`Tags per Queue`), beside the sentence it states for each of those.
///
/// THE SENTENCE CLASS. SQS words a queue property as a bare noun phrase of what the
/// figure counts — `The number of actions in a queue policy.`, `The queue name length.`,
/// `The size of a message, in kilobytes.` — naming the unit in the sentence where the
/// figure has one. Each row below carries the sentence its own recorded row states.
///
/// The two transaction rates, the second in-flight-message plane, the queue tag count
/// and the batch-entry count this catalog used to key on those codes are NOT published
/// here: no source available here states AWS's code for them, so they are left to the
/// default-quota-set gap rather than served under another quota's code. A row whose
/// published `Description` no source available here states carries none, rather than a
/// sentence this emulator words itself.
///
/// THE CODE NO SOURCE BINDS. `L-6A03DCE9` is a code this catalog publishes whose own quota
/// no source available here names, so it carries the plane one of the bindings above
/// displaced — the visibility timeout of a consumed message — as the module header says
/// such a row does. That is not a claim that AWS publishes that plane under that code. The
/// message group ID length, the redrive-policy receive count, the receive request's wait
/// time and the message deduplication-ID length are left with no code of their own and are
/// therefore published under no row.
pub(in crate::state) fn sqs_quotas() -> Vec<QuotaRow> {
    vec![
        // The retention of ONE message. The quota is published in seconds, at the four
        // days a queue retains a message by default (the "Amazon SQS message retention
        // period" of the Amazon SQS Developer Guide), with the fourteen-day ceiling in
        // the quota's own text rather than in its value.
        quota("Message Retention Time", 345_600.0)
            .code("L-2DA3E3B2")
            .unit("Seconds")
            .fixed()
            .describe(
                "The length of time, in seconds, for which Amazon SQS retains a message if \
                 it isn't deleted. The maximum is 14 days (1,209,600 seconds).",
            ),
        // The size of ONE message, which SQS publishes in KILOBYTES with the unit named
        // in the quota's own sentence as well as in `Unit`.
        quota("Message Size", 1024.0)
            .code("L-49DA5CEC")
            .unit("Kilobytes")
            .fixed()
            .describe("The size of a message, in kilobytes."),
        quota("Tags per Queue", 50.0)
            .code("L-4BE1B2BD")
            .fixed()
            .describe("The number of tags added to a queue."),
        quota("Batched Message ID Length", 80.0)
            .code("L-4FF3DAAF")
            .fixed()
            .describe("The length of a batched message ID."),
        // A code whose own published quota no source available here states, carrying the
        // plane the `L-49DA5CEC` binding displaced (see the header).
        quota("Visibility Timeout", 43_200.0)
            .code("L-6A03DCE9")
            .unit("Seconds")
            .fixed()
            .describe(
                "The time, in seconds, that a received message is hidden from the other \
                 consumers of the queue.",
            ),
        quota("Actions per Queue Policy", 7.0)
            .code("L-79B6240C")
            .fixed()
            .describe("The number of actions in a queue policy."),
        quota("Message Size in S3 Bucket", 2.0)
            .code("L-81970B52")
            .unit("Gigabytes")
            .fixed()
            .describe("The size of a message, in gigabytes, in an Amazon S3 bucket."),
        quota("Attributes per Message", 10.0)
            .code("L-98134C75")
            .fixed()
            .describe("The number of attributes added to a message."),
        quota("Statements per Queue Policy", 20.0)
            .code("L-9F628B95")
            .fixed()
            .describe("The number of statements in a queue policy."),
        quota("UTF-8 Queue Tag Key Length", 128.0)
            .code("L-A01B4DF0")
            .fixed()
            .describe("The length of a UTF-8 queue tag key."),
        // The delay a DELAY QUEUE applies to a message: the recorded listing publishes it
        // under this code in `Unit` `None`, with the minutes it is measured in named in
        // the quota's own sentence rather than in `Unit`.
        quota("Queue Delivery Delay", 15.0)
            .code("L-A7816957")
            .fixed()
            .describe(
                "The length of time, in minutes, by which to delay the initial delivery of \
                 messages to a queue.",
            ),
        // The window a consumed message stays hidden for, which SQS publishes at the zero
        // a queue applies by default.
        quota("Message Invisibility Period", 0.0)
            .code("L-B2A3B9D5")
            .unit("Seconds")
            .fixed()
            .describe(
                "The length of time, in seconds, for which a message consumed from a queue \
                 remains invisible to other consumers.",
            ),
        quota("Queue Policy Size", 8192.0)
            .code("L-BBEFA6CF")
            .unit("Bytes")
            .fixed()
            .describe("The size, in bytes, of a queue policy."),
        quota("UTF-8 Queue Tag Value Length", 256.0)
            .code("L-BF2A6161")
            .fixed()
            .describe("The length of a UTF-8 queue tag value."),
        // The messages one standard queue may have IN FLIGHT at once, which the recorded
        // listing publishes under this code as a bare count rather than in a unit.
        quota("In-Flight Messages per Standard Queue", 120_000.0)
            .code("L-C491D5A4")
            .fixed()
            .describe("The number of in-flight messages in a standard queue."),
        quota("Queue Name Length", 80.0)
            .code("L-E8A9C91E")
            .fixed()
            .describe("The queue name length."),
        quota("Messages per Batch", 10.0)
            .code("L-F115E65A")
            .fixed()
            .describe("The number of messages in a message batch."),
        // The principal plane of a queue policy: a count of the principals the policy
        // document may name, which AWS publishes as fixed.
        quota("Principals per Queue Policy", 50.0)
            .code("L-F61F33C3")
            .fixed()
            .describe("The number of principals in a queue policy."),
    ]
}
