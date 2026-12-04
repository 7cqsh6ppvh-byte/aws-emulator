// SPDX-License-Identifier: CC0-1.0

//! The DISPLAY NAME the catalog publishes for one connection type, beside the way it is
//! reached.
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
//! product as its vendor writes it. A type with no row of its own is displayed under its own
//! name, and the catalog holds a row for every type it serves, which this crate's tests keep
//! true.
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
