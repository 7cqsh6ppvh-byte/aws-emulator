// SPDX-License-Identifier: CC0-1.0

//! The PORTAL ICON of an application-provider catalog entry is not a route of this service.
//!
//! `DisplayData$IconUrl` is an absolute URL a client fetches next, and IAM Identity Center
//! publishes it on its own static asset host rather than on the signed API endpoint this
//! service fronts (`crate::state::provider_icon_url`): the address is the catalog entry's own
//! published data, which both provider reads report as data.
//!
//! So this service claims only the requests its routing key names, and serves no route the
//! Smithy model does not describe: the emulator holds no artwork for an AWS-published catalog
//! entry, opens no connection to the asset host, and answers no anonymous asset fetch on the
//! endpoint its modelled operations are served on. A client renders the tile from the
//! published address exactly as it would against the service itself.
