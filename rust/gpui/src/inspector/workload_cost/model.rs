//! Windows and texts of the cost views, with the text of `src/features/external-metrics/cost.ts`.

use crate::inspector::external_providers::controls::number;
use kubecove_lib::models::{CostAllocation, CostAllocationRow, ResourceSummary};

const NOT_AVAILABLE: &str = "Not available";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Range {
    Day,
    Week,
    Month,
}

impl Range {
    pub(super) const ALL: [Self; 3] = [Self::Day, Self::Week, Self::Month];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Day => "24 hours",
            Self::Week => "7 days",
            Self::Month => "30 days",
        }
    }

    /// Start and end on whole hours, which is the resolution of OpenCost.
    pub(super) fn window(self, now: i64) -> (i64, i64) {
        const HOUR: i64 = 3_600;
        let hours = match self {
            Self::Day => 24,
            Self::Week => 168,
            Self::Month => 720,
        };
        let end = now.div_euclid(HOUR) * HOUR;
        (end - hours * HOUR, end)
    }
}

fn cost_text(cost: f64, currency: Option<&str>) -> String {
    let amount = if cost > 0. && cost < 0.01 {
        "<0.01".to_owned()
    } else {
        format!("{cost:.2}")
    };
    match currency {
        Some(currency) => format!("{amount} {currency}"),
        None => amount,
    }
}

/// `payments`, or `payments / Deployment payments-api`.
pub(super) fn row_name(row: &CostAllocationRow) -> String {
    let join = |parts: [Option<&str>; 2], separator: &str| {
        let parts: Vec<_> = parts
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(separator))
    };
    let workload = join(
        [row.workload_kind.as_deref(), row.workload_name.as_deref()],
        " ",
    );
    join([row.namespace.as_deref(), workload.as_deref()], " / ")
        .unwrap_or_else(|| "Not allocated".to_owned())
}

/// CPU, memory, cost and covered, in column order.
pub(super) fn cells(row: &CostAllocationRow, currency: Option<&str>) -> [String; 4] {
    const GIB: f64 = 1024. * 1024. * 1024.;
    let known = |text: Option<String>| text.unwrap_or_else(|| NOT_AVAILABLE.to_owned());
    [
        known(
            row.cpu_core_hours
                .map(|hours| format!("{} core hours", number(hours, 2))),
        ),
        known(
            row.memory_byte_hours
                .map(|hours| format!("{} GiB hours", number(hours / GIB, 2))),
        ),
        known(row.cost.map(|cost| cost_text(cost, currency))),
        // Rounds down: a window with a small gap is not fully covered.
        known(
            row.covered
                .map(|part| format!("{:.0}%", (part * 100. + 1e-9).floor())),
        ),
    ]
}

pub(super) fn idle_text(cost: &CostAllocation) -> String {
    match cost.idle_cost {
        Some(idle) => format!(
            "Idle cost of the cluster: {}",
            cost_text(idle, cost.currency.as_deref())
        ),
        None => "Idle cost not available.".to_owned(),
    }
}

/// The rows of an object, or else of its nearest owner that OpenCost knows. OpenCost has no rows for
/// Pods, so the note says whose cost it is, or why there is none.
pub(super) fn workload_rows<'a>(
    cost: &'a CostAllocation,
    target: &ResourceSummary,
) -> (Vec<&'a CostAllocationRow>, Option<String>) {
    let rows_of = |kind: &str, name: &str| -> Vec<&'a CostAllocationRow> {
        cost.rows
            .iter()
            .filter(|row| {
                row.namespace == target.namespace
                    && row.workload_name.as_deref() == Some(name)
                    && row
                        .workload_kind
                        .as_ref()
                        .is_some_and(|known| known.eq_ignore_ascii_case(kind))
            })
            .collect()
    };
    let own = rows_of(&target.kind, &target.name);
    if !own.is_empty() || cost.rows.is_empty() {
        return (own, None);
    }
    let object = format!("{} {}", target.kind, target.name);
    for owner in &cost.owners {
        let found = rows_of(&owner.kind, &owner.name);
        if !found.is_empty() {
            let note = format!(
                "This is the cost of {} {} with all its Pods, not of {object} alone.",
                owner.kind, owner.name
            );
            return (found, Some(note));
        }
    }
    let none = format!("OpenCost has no row for {object}");
    let note = if let Some(message) = &cost.owners_message {
        format!(
            "{none} in this window. The workload that owns it is not known, so its cost is not shown. {message}"
        )
    } else if cost.owners.is_empty() {
        format!("{none} in this window. It reports cost for the workload that owns the Pods.")
    } else {
        let owners: Vec<_> = cost
            .owners
            .iter()
            .map(|owner| format!("{} {}", owner.kind, owner.name))
            .collect();
        format!(
            "{none} or its owners in this window: {}.",
            owners.join(", ")
        )
    };
    (Vec::new(), Some(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> CostAllocationRow {
        CostAllocationRow {
            namespace: Some("payments".into()),
            workload_kind: Some("Deployment".into()),
            workload_name: Some("payments-api".into()),
            cpu_core_hours: Some(36.),
            memory_byte_hours: Some(72. * 1024. * 1024. * 1024.),
            cost: Some(1.62),
            covered: Some(1.),
        }
    }

    #[test]
    fn a_missing_amount_never_reads_as_zero() {
        assert_eq!(
            cells(&row(), Some("EUR")),
            ["36 core hours", "72 GiB hours", "1.62 EUR", "100%"]
        );
        let missing = CostAllocationRow {
            cpu_core_hours: None,
            memory_byte_hours: None,
            cost: None,
            covered: None,
            ..row()
        };
        assert_eq!(cells(&missing, None), [NOT_AVAILABLE; 4]);
        let small = CostAllocationRow {
            cost: Some(0.004),
            covered: Some(0.999),
            ..row()
        };
        assert_eq!(cells(&small, None)[2..], ["<0.01", "99%"]);
    }

    #[test]
    fn a_row_names_what_it_covers() {
        assert_eq!(row_name(&row()), "payments / Deployment payments-api");
        let namespace = CostAllocationRow {
            workload_kind: None,
            workload_name: None,
            ..row()
        };
        assert_eq!(row_name(&namespace), "payments");
        let none = CostAllocationRow {
            namespace: None,
            ..namespace
        };
        assert_eq!(row_name(&none), "Not allocated");
    }
}
