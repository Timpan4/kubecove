//! When certificates end: cert-manager's own date, webhook CA bundles and, when the user asked
//! for them, TLS Secrets. Only the date leaves this module.

use super::reads::{Format, Kind, Listing, Query, Reader, coverage, owner};
use super::{rfc3339, x509};
use crate::models::{
    AppError, FLEET_EXPIRY_WARNING_DAYS, FleetArea, FleetCertificate, FleetCertificateSource,
    FleetCertificateState, FleetCoverage, FleetCoverageState, FleetFinding, FleetFindingKind,
    FleetGap, FleetSeverity,
};
use chrono::{DateTime, Utc};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::ListParams;
use kubecove_kube::commands::list_projection;
use serde::Deserialize;

const MAX_OBJECTS: usize = 5_000;

#[derive(Clone, Deserialize)]
struct CertificateRow {
    #[serde(default, deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    status: CertificateStatus,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CertificateStatus {
    not_after: Option<String>,
    renewal_time: Option<String>,
}

#[derive(Clone, Deserialize)]
struct WebhookRow {
    #[serde(default, deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    webhooks: Vec<Webhook>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Webhook {
    name: String,
    #[serde(default)]
    client_config: ClientConfig,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ClientConfig {
    ca_bundle: Option<String>,
}

/// A TLS Secret without its key: `tls.key` is skipped while the list is decoded.
#[derive(Clone, Deserialize)]
struct SecretRow {
    #[serde(default, deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    data: SecretData,
}

#[derive(Clone, Default, Deserialize)]
struct SecretData {
    #[serde(rename = "tls.crt")]
    certificate: Option<String>,
}

pub(super) struct Certificates {
    pub rows: Vec<FleetCertificate>,
    pub findings: Vec<FleetFinding>,
    pub coverage: [FleetCoverage; 3],
    pub gaps: Vec<FleetGap>,
}

struct Rows<'a> {
    reader: &'a Reader,
    now: DateTime<Utc>,
    rows: Vec<FleetCertificate>,
}

pub(super) async fn read(
    reader: &Reader,
    include_tls_secrets: bool,
    now: DateTime<Utc>,
) -> Result<Certificates, AppError> {
    let certificate = Kind::new("cert-manager.io", "v1", "Certificate", "certificates", true);
    let webhook =
        |kind, plural| Kind::new("admissionregistration.k8s.io", "v1", kind, plural, false);
    let validating = webhook(
        "ValidatingWebhookConfiguration",
        "validatingwebhookconfigurations",
    );
    let mutating = webhook(
        "MutatingWebhookConfiguration",
        "mutatingwebhookconfigurations",
    );
    let secret = Kind::new("", "v1", "Secret", "secrets", true);
    let query = |area, kind| Query {
        area,
        kind,
        format: Format::Object,
        params: ListParams::default(),
        max: MAX_OBJECTS,
        by_namespace: true,
    };
    let secrets = async {
        if !include_tls_secrets {
            return Ok(None);
        }
        let query = Query {
            params: ListParams::default().fields("type=kubernetes.io/tls"),
            ..query(FleetArea::TlsSecrets, &secret)
        };
        reader.list::<SecretRow>(query).await.map(Some)
    };
    let (certificates, validating_list, mutating_list, secrets) = futures_util::try_join!(
        reader.list::<CertificateRow>(query(FleetArea::Certificates, &certificate)),
        reader.list::<WebhookRow>(query(FleetArea::CaBundles, &validating)),
        reader.list::<WebhookRow>(query(FleetArea::CaBundles, &mutating)),
        secrets,
    )?;

    let mut rows = Rows {
        reader,
        now,
        rows: Vec::new(),
    };
    let coverage = [
        coverage(FleetArea::Certificates, &[seen(&certificates)]),
        coverage(
            FleetArea::CaBundles,
            &[seen(&validating_list), seen(&mutating_list)],
        ),
        secrets.as_ref().map_or(
            FleetCoverage {
                area: FleetArea::TlsSecrets,
                state: FleetCoverageState::NotRequested,
                known: None,
            },
            |list| coverage(FleetArea::TlsSecrets, &[seen(list)]),
        ),
    ];
    let mut gaps = certificates.gaps;
    for row in &certificates.items {
        rows.cert_manager(&certificate, row);
    }
    for (kind, list) in [(&validating, validating_list), (&mutating, mutating_list)] {
        gaps.extend(list.gaps);
        for row in &list.items {
            rows.ca_bundles(kind, row);
        }
    }
    if let Some(list) = secrets {
        gaps.extend(list.gaps);
        for row in &list.items {
            let end = row.data.certificate.as_deref().and_then(x509::ends);
            // The first certificate is the server's own.
            let end = end.and_then(|ends| ends.first().copied());
            let source = FleetCertificateSource::TlsSecret;
            rows.push(source, &secret, &row.metadata, None, end, None);
        }
    }

    let mut rows = rows.rows;
    rows.sort_by_cached_key(|row| (row.not_after.is_none(), row.not_after.clone()));
    let findings = rows.iter().filter_map(|row| finding(row, now)).collect();
    Ok(Certificates {
        rows,
        findings,
        coverage,
        gaps,
    })
}

fn seen<P>(list: &Listing<P>) -> (FleetCoverageState, usize) {
    (list.state(), list.items.len())
}

impl Rows<'_> {
    fn cert_manager(&mut self, kind: &Kind, row: &CertificateRow) {
        let date = |text: &str| text.parse::<DateTime<Utc>>().ok();
        self.push(
            FleetCertificateSource::CertManager,
            kind,
            &row.metadata,
            None,
            row.status.not_after.as_deref().and_then(date),
            row.status.renewal_time.as_deref().and_then(date),
        );
    }

    /// One row for each different bundle, because most configurations repeat one bundle.
    fn ca_bundles(&mut self, kind: &Kind, row: &WebhookRow) {
        let mut bundles: Vec<(&str, &str)> = Vec::new();
        for webhook in &row.webhooks {
            // Without a bundle the API server uses its own trust roots.
            let bundle = webhook.client_config.ca_bundle.as_deref();
            if let Some(bundle) = bundle.filter(|bundle| !bundle.is_empty())
                && !bundles.iter().any(|(_, own)| *own == bundle)
            {
                bundles.push((&webhook.name, bundle));
            }
        }
        let several = bundles.len() > 1;
        for (name, bundle) in bundles {
            // Any certificate in a bundle can still verify the server.
            let end = x509::ends(bundle).and_then(|ends| ends.into_iter().max());
            self.push(
                FleetCertificateSource::CaBundle,
                kind,
                &row.metadata,
                several.then(|| name.to_owned()),
                end,
                None,
            );
        }
    }

    fn push(
        &mut self,
        source: FleetCertificateSource,
        kind: &Kind,
        metadata: &ObjectMeta,
        entry: Option<String>,
        end: Option<DateTime<Utc>>,
        renewal: Option<DateTime<Utc>>,
    ) {
        self.rows.push(FleetCertificate {
            source,
            object: self.reader.object(kind, metadata),
            owner: owner(metadata),
            entry,
            not_after: end.map(rfc3339),
            days_left: end.map(|end| days_left(end, self.now)),
            state: state(end, renewal, self.now),
        });
    }
}

/// Whole days, and at least one day past for a certificate that has ended.
fn days_left(end: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    let days = (end - now).num_days();
    if end <= now { days.min(-1) } else { days }
}

/// A certificate that cert-manager will still renew on schedule is not expiring, however short
/// its life is.
fn state(
    end: Option<DateTime<Utc>>,
    renewal: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> FleetCertificateState {
    match end {
        None => FleetCertificateState::Unreadable,
        Some(end) if end <= now => FleetCertificateState::Expired,
        Some(_) if renewal.is_some_and(|renewal| renewal > now) => FleetCertificateState::Valid,
        Some(end) if (end - now).num_days() < FLEET_EXPIRY_WARNING_DAYS => {
            FleetCertificateState::Expiring
        }
        Some(_) => FleetCertificateState::Valid,
    }
}

fn finding(row: &FleetCertificate, now: DateTime<Utc>) -> Option<FleetFinding> {
    let end: DateTime<Utc> = row.not_after.as_deref()?.parse().ok()?;
    let days = |days: i64| format!("{days} {}", if days == 1 { "day" } else { "days" });
    let (kind, severity, message) = match row.state {
        FleetCertificateState::Expired => (
            FleetFindingKind::CertificateExpired,
            FleetSeverity::Critical,
            match (now - end).num_days() {
                0 => "The certificate ended within the last day.".to_owned(),
                past => format!("The certificate ended {} ago.", days(past)),
            },
        ),
        FleetCertificateState::Expiring => (
            FleetFindingKind::CertificateExpiring,
            FleetSeverity::Warning,
            match (end - now).num_days() {
                0 => "The certificate ends within a day.".to_owned(),
                left => format!("The certificate ends in {}.", days(left)),
            },
        ),
        FleetCertificateState::Valid | FleetCertificateState::Unreadable => return None,
    };
    Some(FleetFinding {
        kind,
        severity,
        object: row.object.clone(),
        owner: row.owner.clone(),
        message,
    })
}
