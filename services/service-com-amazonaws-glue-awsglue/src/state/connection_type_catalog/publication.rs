// SPDX-License-Identifier: CC0-1.0

//! The DISPLAY NAME the catalog publishes for one connection type, beside the way it is
//! reached, with the DESCRIPTION it publishes and the LOGO ASSET it resolves to.
//!
//! It is the type's own data, like the data source its entry names: the listing of the
//! connection types binds it as `ConnectionTypeBrief$DisplayName` ("the human-readable name
//! for the connection type that is displayed in the Glue console"), and a read of ONE type
//! reports the same name beside the descriptors of its properties. It cannot be derived from
//! the way a source is reached — two stores reached over JDBC are published under their own
//! product names — so it is recorded here, one row per type the service ships, keyed by that
//! type.
//!
//! A row is the published data of the connector, not prose about it: the display name is the
//! product as its vendor writes it, the description is the vendor's own account of that
//! product, and the logo is the published asset of the type where the catalog holds one and
//! the shared default asset where it does not. A type with no row of its own is displayed
//! under its own name, and the catalog holds a display-name row for every type it serves,
//! which this crate's tests keep true.
//!
//! The VENDOR of a type is not recorded here: `ConnectionTypeBrief$Vendor` is the vendor id
//! of the connector rather than prose naming the organisation, and for every connector the
//! service ships that id is the connection type's own name
//! ([`ConnectionTypeEntry::summary`]), so nothing about it is per-type data.

/// The human-readable name `connection_type` is displayed under: the row recorded for it, and
/// otherwise the type's own name. The type named is one of the catalog's own
/// ([`CONNECTION_TYPE_CATALOG`](super::CONNECTION_TYPE_CATALOG)), whose names are the
/// modelled ones.
#[must_use]
pub fn connection_type_display_name(connection_type: &'static str) -> &'static str {
    CONNECTION_TYPE_DISPLAY_NAMES
        .iter()
        .find_map(|(declared, display_name)| (*declared == connection_type).then_some(*display_name))
        .unwrap_or(connection_type)
}

/// The DESCRIPTION the catalog publishes for `connection_type`, or `None` for a type whose
/// published text this catalog does not hold.
///
/// `ConnectionTypeBrief$Description` is published CATALOG DATA, not prose composed about the
/// type: it is the vendor's own account of the product a connection of the type reaches, so a
/// console that renders the connection-type picker shows the same sentence the service
/// serves. It therefore cannot be derived from the way a source is reached — two SaaS sources
/// read over REST are described by their own vendors in their own words — and is recorded
/// here, one row per type the published text is held for ([`CONNECTION_TYPE_DESCRIPTIONS`]).
/// A type with no row of its own is described from what the catalog does state about it: the
/// product its entry names and the way its family reaches it
/// ([`ConnectionFamily::describe`](super::ConnectionFamily::describe)).
#[must_use]
pub fn connection_type_description(connection_type: &str) -> Option<&'static str> {
    CONNECTION_TYPE_DESCRIPTIONS
        .iter()
        .find_map(|(declared, description)| (*declared == connection_type).then_some(*description))
}

/// The published description of each connection type the catalog holds one for: the type,
/// then the vendor's own account of the product, as the service publishes it.
///
/// RECORDED catalog data — fixed text per type, with no request- or state-derived part — so
/// the rows are the published sentences themselves and not a template over them. Source: the
/// `glue-catalog-list-connection-types` listing, whose entries carry the published
/// `Description` of each type.
///
/// INCOMPLETE, deliberately: the published text is recorded for the two types above and for
/// no other, because the corpus discloses no other entry's prose. A type with no row keeps
/// the description composed from its entry and its family
/// ([`ConnectionFamily::describe`](super::ConnectionFamily::describe)), which is what the
/// catalog states about it here and NOT the vendor's own sentence — so a row should be added
/// for every type whose published text becomes available, rather than a sentence being
/// written for it.
pub const CONNECTION_TYPE_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "ADOBEANALYTICS",
        "Adobe Analytics is a business intelligence solution for combining and analyzing data \
         from any digital point in the customer journey.",
    ),
    (
        "ASANA",
        "Asana is a work management platform used by individuals and teams to track tasks and \
         deliverables in one place.",
    ),
];

/// Whether the catalog publishes a logo asset OF ITS OWN for `connection_type`, as against
/// the shared default one every other type resolves to
/// ([`connection_type_logo_asset`](super::connection_type_logo_asset)).
#[must_use]
pub fn has_own_logo_asset(connection_type: &str) -> bool {
    CONNECTION_TYPES_WITH_THEIR_OWN_LOGO.contains(&connection_type)
}

/// The connection types the catalog publishes a logo asset of their own for.
///
/// RECORDED catalog data: which types have a logo of their own and which share the default
/// one is published per type, so it is recorded here rather than assumed of every type.
/// Source: the `glue-connection-type-catalog` listing (its first ten entries), which resolves
/// `AZURECOSMOS`, `AZURESQL` and `BIGQUERY` to an asset named after the type and every other
/// entry it carries (`ADOBEANALYTICS`, `ASANA`, `BLACKBAUD`, `BLACKBAUDRAISEREDGENXT`,
/// `CIRCLECI`, `CLOUDERAHIVE`, `CLOUDERAIMPALA`) to the shared default asset.
///
/// INCOMPLETE for the same reason [`CONNECTION_TYPE_DESCRIPTIONS`] is: a type the corpus does
/// not cover is published under the shared default asset, which is the answer for a type that
/// has no logo of its own; a row belongs here once a listing shows that type resolving to an
/// asset of its own.
pub const CONNECTION_TYPES_WITH_THEIR_OWN_LOGO: &[&str] = &["AZURECOSMOS", "AZURESQL", "BIGQUERY"];

/// One row per connection type the service serves, in the order the catalog declares them
/// ([`CONNECTION_TYPE_CATALOG`](super::CONNECTION_TYPE_CATALOG)): the type, then the name it
/// is displayed under.
pub const CONNECTION_TYPE_DISPLAY_NAMES: &[(&str, &str)] = &[
    ("JDBC", "JDBC"),
    ("SFTP", "SFTP"),
    ("MONGODB", "MongoDB"),
    ("KAFKA", "Apache Kafka"),
    ("NETWORK", "Network"),
    ("MARKETPLACE", "AWS Marketplace"),
    ("CUSTOM", "Custom connector"),
    ("SALESFORCE", "Salesforce"),
    ("VIEW_VALIDATION_REDSHIFT", "Amazon Redshift"),
    ("VIEW_VALIDATION_ATHENA", "Amazon Athena"),
    ("GOOGLEADS", "Google Ads"),
    ("GOOGLESHEETS", "Google Sheets"),
    ("GOOGLEANALYTICS4", "Google Analytics 4"),
    ("SERVICENOW", "ServiceNow"),
    ("MARKETO", "Adobe Marketo Engage"),
    ("SAPODATA", "SAP OData"),
    ("ZENDESK", "Zendesk"),
    ("JIRACLOUD", "Jira Cloud"),
    ("NETSUITEERP", "NetSuite ERP"),
    ("HUBSPOT", "HubSpot"),
    ("FACEBOOKADS", "Facebook Ads"),
    ("INSTAGRAMADS", "Instagram Ads"),
    ("ZOHOCRM", "Zoho CRM"),
    ("SALESFORCEPARDOT", "Salesforce Pardot"),
    ("SALESFORCEMARKETINGCLOUD", "Salesforce Marketing Cloud"),
    ("ADOBEANALYTICS", "Adobe Analytics"),
    ("SLACK", "Slack"),
    ("LINKEDIN", "LinkedIn"),
    ("MIXPANEL", "Mixpanel"),
    ("ASANA", "Asana"),
    ("STRIPE", "Stripe"),
    ("SMARTSHEET", "Smartsheet"),
    ("DATADOG", "Datadog"),
    ("WOOCOMMERCE", "WooCommerce"),
    ("INTERCOM", "Intercom"),
    ("SNAPCHATADS", "Snapchat Ads"),
    ("PAYPAL", "PayPal"),
    ("QUICKBOOKS", "QuickBooks"),
    ("FACEBOOKPAGEINSIGHTS", "Facebook Page Insights"),
    ("FRESHDESK", "Freshdesk"),
    ("TWILIO", "Twilio"),
    ("DOCUSIGNMONITOR", "Docusign Monitor"),
    ("FRESHSALES", "Freshsales"),
    ("ZOOM", "Zoom"),
    ("GOOGLESEARCHCONSOLE", "Google Search Console"),
    ("SALESFORCECOMMERCECLOUD", "Salesforce Commerce Cloud"),
    ("SAPCONCUR", "SAP Concur"),
    ("DYNATRACE", "Dynatrace"),
    (
        "MICROSOFTDYNAMIC365FINANCEANDOPS",
        "Microsoft Dynamics 365 Finance and Operations",
    ),
    ("MICROSOFTTEAMS", "Microsoft Teams"),
    ("BLACKBAUDRAISEREDGENXT", "Blackbaud Raiser's Edge NXT"),
    ("MAILCHIMP", "Mailchimp"),
    ("GITLAB", "GitLab"),
    ("PENDO", "Pendo"),
    ("PRODUCTBOARD", "Productboard"),
    ("CIRCLECI", "CircleCI"),
    ("PIPEDIVE", "Pipedrive"),
    ("SENDGRID", "Twilio SendGrid"),
    ("AZURECOSMOS", "Azure Cosmos DB"),
    ("AZURESQL", "Azure SQL"),
    ("BIGQUERY", "Google BigQuery"),
    ("BLACKBAUD", "Blackbaud"),
    ("CLOUDERAHIVE", "Cloudera Hive"),
    ("CLOUDERAIMPALA", "Cloudera Impala"),
    ("CLOUDWATCH", "Amazon CloudWatch Logs"),
    ("CLOUDWATCHMETRICS", "Amazon CloudWatch"),
    ("CMDB", "ServiceNow CMDB"),
    ("DATALAKEGEN2", "Azure Data Lake Storage Gen2"),
    ("DB2", "IBM Db2"),
    ("DB2AS400", "IBM Db2 for i"),
    ("DOCUMENTDB", "Amazon DocumentDB"),
    ("DOMO", "Domo"),
    ("DYNAMODB", "Amazon DynamoDB"),
    ("GOOGLECLOUDSTORAGE", "Google Cloud Storage"),
    ("HBASE", "Apache HBase"),
    ("KUSTOMER", "Kustomer"),
    ("MICROSOFTDYNAMICS365CRM", "Microsoft Dynamics 365 CRM"),
    ("MONDAY", "monday.com"),
    ("MYSQL", "MySQL"),
    ("OKTA", "Okta"),
    ("OPENSEARCH", "OpenSearch"),
    ("ORACLE", "Oracle Database"),
    ("PIPEDRIVE", "Pipedrive"),
    ("POSTGRESQL", "PostgreSQL"),
    ("SAPHANA", "SAP HANA"),
    ("SQLSERVER", "Microsoft SQL Server"),
    ("SYNAPSE", "Azure Synapse Analytics"),
    ("TERADATA", "Teradata"),
    ("TERADATANOS", "Teradata Native Object Store"),
    ("TIMESTREAM", "Amazon Timestream"),
    ("TPCDS", "TPC-DS"),
    ("VERTICA", "Vertica"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{connection_type_entry, CONNECTION_TYPE_CATALOG};

    /// Every connection type the service serves is displayed under a name of its own, so no
    /// read of one falls back to publishing the type under its bare modelled name.
    #[test]
    fn every_served_connection_type_is_published() {
        for entry in CONNECTION_TYPE_CATALOG {
            let published = CONNECTION_TYPE_DISPLAY_NAMES
                .iter()
                .any(|(declared, _)| *declared == entry.connection_type);
            assert!(
                published,
                "case {}: the catalog publishes a display name for every type it serves, and \
                 this one has no row",
                entry.connection_type
            );
        }
    }

    /// And nothing is published for a type the service does not serve, so the two tables
    /// name one set of connection types.
    #[test]
    fn nothing_is_published_for_a_type_that_is_not_served() {
        for (declared, display_name) in CONNECTION_TYPE_DISPLAY_NAMES {
            assert!(
                connection_type_entry(declared).is_some(),
                "case {declared}: {display_name} is published for a type the catalog does not \
                 serve"
            );
        }
    }
}
