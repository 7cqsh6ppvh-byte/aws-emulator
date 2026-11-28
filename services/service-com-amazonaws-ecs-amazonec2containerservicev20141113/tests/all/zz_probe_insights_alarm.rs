// SPDX-License-Identifier: CC0-1.0

//! REMOVED — this file is intentionally empty. It carries no test; it stays only because
//! `automod` declares one module per file under `tests/all/`, and an empty module compiles to
//! nothing.
//!
//! It briefly held a throw-away probe that timed a breaching alarm over the Container Insights
//! series of a cluster with one idle service, to find out why a client that configures such an
//! alarm and then polls it waits so long for the state its missing-data treatment implies. It
//! waited for the next minute boundary. What the probe found is pinned, as a rule over every
//! missing-data treatment, by
//! `services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/tests/all/missing_data_arm_decides_while_the_open_period_fills.rs`.
//!
//! The content is gone rather than the file because this fixer's tool set can write a file but
//! not remove one; the next change to touch this directory should delete it.
