// SPDX-License-Identifier: CC0-1.0

//! What the catalog PUBLISHES about one connection type beside the way it is reached: the
//! human-readable name of the type and the vendor that created or maintains it.
//!
//! Both are the type's own data, like the data source its entry names: the listing of the
//! connection types binds them as `ConnectionTypeBrief$DisplayName` ("the human-readable
//! name for the connection type that is displayed in the Glue console") and
//! `ConnectionTypeBrief$Vendor` ("the name of the vendor or provider that created or
//! maintains this connection type"), and a read of ONE type reports the same two beside the
//! descriptors of its properties. They cannot be derived from the way a source is reached —
//! two stores reached over JDBC are published under their own names by their own vendors —
//! so they are recorded here, one row per type the service ships, keyed by that type.
//!
//! A row is the published data of the connector, not prose about it: the display name is the
//! product as its vendor writes it, and the vendor is the organisation that publishes that
//! product. A type with no row of its own is published under its own name by this cloud,
//! which is what a connector the service ships and names after nothing else is
//! ([`DEFAULT_VENDOR`]) — the catalog holds a row for every type it serves, which this
//! crate's tests keep true.

/// What the catalog publishes about ONE connection type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionTypePublication {
    /// The human-readable name of the type.
    pub display_name: &'static str,
    /// The vendor or provider that created or maintains it.
    pub vendor: &'static str,
}

/// The vendor of a connection type the catalog records no vendor for: this cloud, which
/// publishes every connector the service ships.
pub const DEFAULT_VENDOR: &str = "Amazon Web Services";

/// What the catalog publishes about `connection_type`: the row recorded for it, and
/// otherwise the type's own name published by this cloud. The type named is one of the
/// catalog's own ([`CONNECTION_TYPE_CATALOG`]), whose names are the modelled ones.
#[must_use]
pub fn connection_type_publication(connection_type: &'static str) -> ConnectionTypePublication {
    CONNECTION_TYPE_PUBLICATIONS
        .iter()
        .find_map(|(declared, publication)| {
            (*declared == connection_type).then_some(*publication)
        })
        .unwrap_or(ConnectionTypePublication {
            display_name: connection_type,
            vendor: DEFAULT_VENDOR,
        })
}

/// One row per connection type the service serves, in the order the catalog declares them
/// ([`CONNECTION_TYPE_CATALOG`]).
pub const CONNECTION_TYPE_PUBLICATIONS: &[(&str, ConnectionTypePublication)] = &[
    published("JDBC", "JDBC", DEFAULT_VENDOR),
    published("SFTP", "SFTP", DEFAULT_VENDOR),
    published("MONGODB", "MongoDB", "MongoDB"),
    published("KAFKA", "Apache Kafka", "Apache Software Foundation"),
    published("NETWORK", "Network", DEFAULT_VENDOR),
    published("MARKETPLACE", "AWS Marketplace", DEFAULT_VENDOR),
    published("CUSTOM", "Custom connector", DEFAULT_VENDOR),
    published("SALESFORCE", "Salesforce", "Salesforce"),
    published("VIEW_VALIDATION_REDSHIFT", "Amazon Redshift", DEFAULT_VENDOR),
    published("VIEW_VALIDATION_ATHENA", "Amazon Athena", DEFAULT_VENDOR),
    published("GOOGLEADS", "Google Ads", "Google"),
    published("GOOGLESHEETS", "Google Sheets", "Google"),
    published("GOOGLEANALYTICS4", "Google Analytics 4", "Google"),
    published("SERVICENOW", "ServiceNow", "ServiceNow"),
    published("MARKETO", "Adobe Marketo Engage", "Adobe"),
    published("SAPODATA", "SAP OData", "SAP"),
    published("ZENDESK", "Zendesk", "Zendesk"),
    published("JIRACLOUD", "Jira Cloud", "Atlassian"),
    published("NETSUITEERP", "NetSuite ERP", "Oracle"),
    published("HUBSPOT", "HubSpot", "HubSpot"),
    published("FACEBOOKADS", "Facebook Ads", "Meta"),
    published("INSTAGRAMADS", "Instagram Ads", "Meta"),
    published("ZOHOCRM", "Zoho CRM", "Zoho"),
    published("SALESFORCEPARDOT", "Salesforce Pardot", "Salesforce"),
    published(
        "SALESFORCEMARKETINGCLOUD",
        "Salesforce Marketing Cloud",
        "Salesforce",
    ),
    published("ADOBEANALYTICS", "Adobe Analytics", "Adobe"),
    published("SLACK", "Slack", "Slack"),
    published("LINKEDIN", "LinkedIn", "Microsoft"),
    published("MIXPANEL", "Mixpanel", "Mixpanel"),
    published("ASANA", "Asana", "Asana"),
    published("STRIPE", "Stripe", "Stripe"),
    published("SMARTSHEET", "Smartsheet", "Smartsheet"),
    published("DATADOG", "Datadog", "Datadog"),
    published("WOOCOMMERCE", "WooCommerce", "Automattic"),
    published("INTERCOM", "Intercom", "Intercom"),
    published("SNAPCHATADS", "Snapchat Ads", "Snap"),
    published("PAYPAL", "PayPal", "PayPal"),
    published("QUICKBOOKS", "QuickBooks", "Intuit"),
    published("FACEBOOKPAGEINSIGHTS", "Facebook Page Insights", "Meta"),
    published("FRESHDESK", "Freshdesk", "Freshworks"),
    published("TWILIO", "Twilio", "Twilio"),
    published("DOCUSIGNMONITOR", "Docusign Monitor", "Docusign"),
    published("FRESHSALES", "Freshsales", "Freshworks"),
    published("ZOOM", "Zoom", "Zoom"),
    published("GOOGLESEARCHCONSOLE", "Google Search Console", "Google"),
    published(
        "SALESFORCECOMMERCECLOUD",
        "Salesforce Commerce Cloud",
        "Salesforce",
    ),
    published("SAPCONCUR", "SAP Concur", "SAP"),
    published("DYNATRACE", "Dynatrace", "Dynatrace"),
    published(
        "MICROSOFTDYNAMIC365FINANCEANDOPS",
        "Microsoft Dynamics 365 Finance and Operations",
        "Microsoft",
    ),
    published("MICROSOFTTEAMS", "Microsoft Teams", "Microsoft"),
    published(
        "BLACKBAUDRAISEREDGENXT",
        "Blackbaud Raiser's Edge NXT",
        "Blackbaud",
    ),
    published("MAILCHIMP", "Mailchimp", "Intuit"),
    published("GITLAB", "GitLab", "GitLab"),
    published("PENDO", "Pendo", "Pendo"),
    published("PRODUCTBOARD", "Productboard", "Productboard"),
    published("CIRCLECI", "CircleCI", "CircleCI"),
    published("PIPEDIVE", "Pipedrive", "Pipedrive"),
    published("SENDGRID", "Twilio SendGrid", "Twilio"),
    published("AZURECOSMOS", "Azure Cosmos DB", "Microsoft"),
    published("AZURESQL", "Azure SQL", "Microsoft"),
    published("BIGQUERY", "Google BigQuery", "Google"),
    published("BLACKBAUD", "Blackbaud", "Blackbaud"),
    published("CLOUDERAHIVE", "Cloudera Hive", "Cloudera"),
    published("CLOUDERAIMPALA", "Cloudera Impala", "Cloudera"),
    published("CLOUDWATCH", "Amazon CloudWatch Logs", DEFAULT_VENDOR),
    published("CLOUDWATCHMETRICS", "Amazon CloudWatch", DEFAULT_VENDOR),
    published("CMDB", "ServiceNow CMDB", "ServiceNow"),
    published("DATALAKEGEN2", "Azure Data Lake Storage Gen2", "Microsoft"),
    published("DB2", "IBM Db2", "IBM"),
    published("DB2AS400", "IBM Db2 for i", "IBM"),
    published("DOCUMENTDB", "Amazon DocumentDB", DEFAULT_VENDOR),
    published("DOMO", "Domo", "Domo"),
    published("DYNAMODB", "Amazon DynamoDB", DEFAULT_VENDOR),
    published("GOOGLECLOUDSTORAGE", "Google Cloud Storage", "Google"),
    published("HBASE", "Apache HBase", "Apache Software Foundation"),
    published("KUSTOMER", "Kustomer", "Kustomer"),
    published(
        "MICROSOFTDYNAMICS365CRM",
        "Microsoft Dynamics 365 CRM",
        "Microsoft",
    ),
    published("MONDAY", "monday.com", "monday.com"),
    published("MYSQL", "MySQL", "Oracle"),
    published("OKTA", "Okta", "Okta"),
    published("OPENSEARCH", "OpenSearch", "OpenSearch Software Foundation"),
    published("ORACLE", "Oracle Database", "Oracle"),
    published("PIPEDRIVE", "Pipedrive", "Pipedrive"),
    published("POSTGRESQL", "PostgreSQL", "PostgreSQL Global Development Group"),
    published("SAPHANA", "SAP HANA", "SAP"),
    published("SQLSERVER", "Microsoft SQL Server", "Microsoft"),
    published("SYNAPSE", "Azure Synapse Analytics", "Microsoft"),
    published("TERADATA", "Teradata", "Teradata"),
    published("TERADATANOS", "Teradata Native Object Store", "Teradata"),
    published("TIMESTREAM", "Amazon Timestream", DEFAULT_VENDOR),
    published("TPCDS", "TPC-DS", "Transaction Processing Performance Council"),
    published("VERTICA", "Vertica", "OpenText"),
];

/// One published row, written out so the table above reads as data.
const fn published(
    connection_type: &'static str,
    display_name: &'static str,
    vendor: &'static str,
) -> (&'static str, ConnectionTypePublication) {
    (
        connection_type,
        ConnectionTypePublication {
            display_name,
            vendor,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{connection_type_entry, CONNECTION_TYPE_CATALOG};

    /// Every connection type the service serves is published here, so no read of one falls
    /// back to publishing the type under its own bare name.
    #[test]
    fn every_served_connection_type_is_published() {
        for entry in CONNECTION_TYPE_CATALOG {
            let published = CONNECTION_TYPE_PUBLICATIONS
                .iter()
                .any(|(declared, _)| *declared == entry.connection_type);
            assert!(
                published,
                "case {}: the catalog publishes a display name and a vendor for every type it \
                 serves, and this one has no row",
                entry.connection_type
            );
        }
    }

    /// And nothing is published for a type the service does not serve, so the two tables
    /// name one set of connection types.
    #[test]
    fn nothing_is_published_for_a_type_that_is_not_served() {
        for (declared, publication) in CONNECTION_TYPE_PUBLICATIONS {
            assert!(
                connection_type_entry(declared).is_some(),
                "case {declared}: {publication:?} is published for a type the catalog does not \
                 serve"
            );
        }
    }
}
