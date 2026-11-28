// SPDX-License-Identifier: CC0-1.0

//! REMOVED — this file is intentionally empty. It carries no test; it stays only because
//! `automod` declares one module per file under `tests/all/`, and an empty module compiles to
//! nothing.
//!
//! It briefly held a throw-away probe that timed the recorded alarm fan-out — a breaching alarm
//! over a Container Insights series, an SNS topic action and two subscribed queues, one of them
//! granting the delivery nothing — to find out which hop of that chain a client waits on. None
//! of the SNS or Amazon SQS hops: every round of it was answered inside a few hundred
//! milliseconds, and what a client waits for is the alarm's own first verdict, pinned by
//! `tests/all/missing_data_arm_decides_while_the_open_period_fills.rs`.
//!
//! The content is gone rather than the file because this fixer's tool set can write a file but
//! not remove one; the next change to touch this directory should delete it.
