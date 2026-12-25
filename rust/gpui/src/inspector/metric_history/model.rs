//! Windows, texts and geometry of the metric history, with the text of
//! `src/features/external-metrics/history.ts`.

use crate::inspector::external_providers::controls::number;
use kubecove_lib::models::{
    MetricHistoryResult, MetricPoint, MetricSeries, MetricTemplate, MetricUnit, MetricWindow,
};
use std::collections::HashMap;

/// In the order of the charts.
pub(super) const TEMPLATES: [MetricTemplate; 5] = [
    MetricTemplate::CpuUsage,
    MetricTemplate::CpuThrottling,
    MetricTemplate::MemoryWorkingSet,
    MetricTemplate::OomKills,
    MetricTemplate::Restarts,
];

pub(super) fn title(template: MetricTemplate) -> &'static str {
    match template {
        MetricTemplate::CpuUsage => "CPU",
        MetricTemplate::CpuThrottling => "CPU throttling",
        MetricTemplate::MemoryWorkingSet => "Memory",
        MetricTemplate::OomKills => "OOM kills",
        MetricTemplate::Restarts => "Restarts",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Range {
    Hour,
    SixHours,
    Day,
    Week,
}

impl Range {
    pub(super) const ALL: [Self; 4] = [Self::Hour, Self::SixHours, Self::Day, Self::Week];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Hour => "1 hour",
            Self::SixHours => "6 hours",
            Self::Day => "24 hours",
            Self::Week => "7 days",
        }
    }

    /// The window that ends now, on whole steps so that a repeated read asks for the same samples.
    pub(super) fn window(self, now: i64) -> MetricWindow {
        let (seconds, step_seconds) = match self {
            Self::Hour => (3_600, 30),
            Self::SixHours => (21_600, 120),
            Self::Day => (86_400, 300),
            Self::Week => (604_800, 1_800),
        };
        let step = i64::from(step_seconds);
        let end = now.div_euclid(step) * step;
        MetricWindow {
            start: end - seconds,
            end,
            step_seconds,
        }
    }
}

pub(super) fn format(value: f64, unit: MetricUnit) -> String {
    const MIB: f64 = 1024. * 1024.;
    match unit {
        MetricUnit::Cores => format!("{} cores", number(value, if value < 0.1 { 3 } else { 2 })),
        MetricUnit::Ratio => format!("{}%", number(value * 100., 0)),
        MetricUnit::Bytes if value >= 1024. * MIB => {
            format!("{} GiB", number(value / (1024. * MIB), 2))
        }
        MetricUnit::Bytes => format!("{} MiB", number(value / MIB, 0)),
        MetricUnit::Count => number(value, 2),
    }
}

pub(super) fn series_name(series: &MetricSeries) -> String {
    match &series.container {
        Some(container) => format!("{} / {container}", series.pod),
        None => series.pod.clone(),
    }
}

/// The value of one step, or of the last sample when no step is read.
pub(super) fn sample_text(series: &MetricSeries, unit: MetricUnit, step: Option<usize>) -> String {
    let value = match step {
        Some(step) => series.points.get(step).and_then(|point| point.value),
        None => series.points.iter().rev().find_map(|point| point.value),
    };
    value.map_or_else(|| "No sample".to_owned(), |value| format(value, unit))
}

/// The step that a key moves to, or `None` for a key that the chart leaves alone.
pub(super) fn step_for_key(key: &str, current: Option<usize>, last: usize) -> Option<usize> {
    let from = current.unwrap_or(last);
    let to = match key {
        "left" => from.saturating_sub(1),
        "right" => from + 1,
        "pageup" => from.saturating_sub(10),
        "pagedown" => from + 10,
        "home" => 0,
        "end" => last,
        _ => return None,
    };
    Some(to.min(last))
}

/// Consecutive samples. A line connects the samples of one run and nothing else.
pub(super) type Run = Vec<(usize, f64)>;

/// Splits at each missing sample, so nothing is drawn across a gap.
fn runs(points: &[MetricPoint]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut open = false;
    for (step, point) in points.iter().enumerate() {
        match point.value {
            Some(value) if open => runs.last_mut().expect("an open run").push((step, value)),
            Some(value) => runs.push(vec![(step, value)]),
            None => {}
        }
        open = point.value.is_some();
    }
    runs
}

pub(super) struct Line {
    /// The position of the series among all series of the history, which picks its color.
    pub(super) color: usize,
    pub(super) runs: Vec<Run>,
}

/// What one chart draws, without a size.
pub(super) struct Plot {
    pub(super) lines: Vec<Line>,
    /// The dashed lines, only in a chart with one series.
    pub(super) references: Vec<f64>,
    /// The request and the limit in words. Without a value there is no text.
    pub(super) reference_texts: Vec<String>,
    /// The top of the scale. The bottom is zero.
    pub(super) max: f64,
    pub(super) last: usize,
}

/// The colors of a container stay the same in every chart of a history.
pub(super) fn color_slots(results: &[MetricHistoryResult]) -> HashMap<String, usize> {
    let mut slots = HashMap::new();
    for series in results.iter().flat_map(|result| &result.series) {
        let next = slots.len();
        slots.entry(series_name(series)).or_insert(next);
    }
    slots
}

impl Plot {
    /// `None` when there is no sample to draw.
    pub(super) fn new(
        result: &MetricHistoryResult,
        colors: &HashMap<String, usize>,
    ) -> Option<Self> {
        let lines: Vec<_> = result
            .series
            .iter()
            .map(|series| Line {
                color: colors.get(&series_name(series)).copied().unwrap_or(0),
                runs: runs(&series.points),
            })
            .collect();
        let peak = lines
            .iter()
            .flat_map(|line| line.runs.iter().flatten())
            .map(|(_, value)| *value)
            .reduce(f64::max)?;
        // The sums cover all Pods, while a line is one container. Next to several lines they would
        // read as the limit of each.
        let drawn = result.series.len() == 1 && !result.truncated;
        let known: Vec<_> = [
            (
                "Request",
                result.series.iter().find_map(|series| series.request),
            ),
            (
                "Limit",
                result.series.iter().find_map(|series| series.limit),
            ),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect();
        let suffix = if drawn { " (dashed line)" } else { "" };
        let reference_texts = known
            .iter()
            .map(|(name, value)| {
                format!("{name}, all Pods: {}{suffix}", format(*value, result.unit))
            })
            .collect();
        let references: Vec<_> = known
            .iter()
            .filter(|_| drawn)
            .map(|(_, value)| *value)
            .collect();
        let max = references.iter().copied().fold(peak, f64::max);
        Some(Self {
            lines,
            references,
            reference_texts,
            max: if max > 0. { max } else { 1. },
            last: last_step(result),
        })
    }
}

pub(super) fn last_step(result: &MetricHistoryResult) -> usize {
    result
        .series
        .iter()
        .map(|series| series.points.len().saturating_sub(1))
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_lib::models::MetricCoverage;

    fn series(container: &str, values: &[Option<f64>]) -> MetricSeries {
        MetricSeries {
            pod: "api-0".into(),
            container: Some(container.into()),
            points: values
                .iter()
                .enumerate()
                .map(|(step, value)| MetricPoint {
                    time: step as i64 * 30,
                    value: *value,
                })
                .collect(),
            request: None,
            limit: None,
        }
    }

    fn cpu(series: Vec<MetricSeries>) -> MetricHistoryResult {
        MetricHistoryResult {
            template: MetricTemplate::CpuUsage,
            unit: MetricUnit::Cores,
            coverage: MetricCoverage::Partial,
            message: None,
            series,
            truncated: false,
        }
    }

    fn plot(result: &MetricHistoryResult) -> Option<Plot> {
        Plot::new(result, &color_slots(std::slice::from_ref(result)))
    }

    #[test]
    fn a_gap_breaks_the_line_and_is_never_zero() {
        let result = cpu(vec![series(
            "app",
            &[None, Some(0.2), Some(0.3), None, Some(0.), None, None],
        )]);
        let plot = plot(&result).expect("samples");
        assert_eq!(
            plot.lines[0].runs,
            [vec![(1, 0.2), (2, 0.3)], vec![(4, 0.)]]
        );
        let app = &result.series[0];
        assert_eq!(sample_text(app, result.unit, Some(3)), "No sample");
        assert_eq!(sample_text(app, result.unit, Some(4)), "0 cores");
        assert_eq!(sample_text(app, result.unit, None), "0 cores");
    }

    #[test]
    fn no_sample_draws_no_chart() {
        assert!(plot(&cpu(vec![series("app", &[None, None])])).is_none());
        assert!(plot(&cpu(Vec::new())).is_none());
    }

    #[test]
    fn a_sum_over_all_pods_is_a_line_only_beside_one_series() {
        let app = MetricSeries {
            request: Some(0.25),
            limit: Some(1.),
            ..series("app", &[Some(0.2)])
        };
        let one = plot(&cpu(vec![app.clone()])).expect("samples");
        assert_eq!(one.references, [0.25, 1.]);
        assert_eq!(one.max, 1.);
        assert_eq!(
            one.reference_texts,
            [
                "Request, all Pods: 0.25 cores (dashed line)",
                "Limit, all Pods: 1 cores (dashed line)"
            ]
        );
        let two = plot(&cpu(vec![app.clone(), app])).expect("samples");
        assert!(two.references.is_empty());
        assert_eq!(two.max, 0.2);
        assert_eq!(
            two.reference_texts,
            ["Request, all Pods: 0.25 cores", "Limit, all Pods: 1 cores"]
        );
    }

    #[test]
    fn a_missing_request_or_limit_shows_nothing() {
        let app = MetricSeries {
            limit: Some(1.),
            ..series("app", &[Some(0.2)])
        };
        let limit = plot(&cpu(vec![app])).expect("samples");
        assert_eq!(limit.references, [1.]);
        assert_eq!(
            limit.reference_texts,
            ["Limit, all Pods: 1 cores (dashed line)"]
        );
        let none = plot(&cpu(vec![series("app", &[Some(0.2)])])).expect("samples");
        assert!(none.references.is_empty());
        assert!(none.reference_texts.is_empty());
    }

    #[test]
    fn a_window_ends_on_a_whole_step() {
        let window = Range::SixHours.window(1_000_000_055);
        assert_eq!(window.end, 999_999_960);
        assert_eq!(window.end - window.start, 21_600);
        assert_eq!(window.end % 120, 0);
    }

    #[test]
    fn values_read_like_the_web() {
        assert_eq!(format(0.25, MetricUnit::Cores), "0.25 cores");
        assert_eq!(format(0.0126, MetricUnit::Cores), "0.013 cores");
        assert_eq!(format(0.12, MetricUnit::Ratio), "12%");
        assert_eq!(format(201_326_592., MetricUnit::Bytes), "192 MiB");
        assert_eq!(format(2., MetricUnit::Count), "2");
    }

    #[test]
    fn keys_stay_inside_the_window() {
        assert_eq!(step_for_key("left", None, 180), Some(179));
        assert_eq!(step_for_key("right", Some(180), 180), Some(180));
        assert_eq!(step_for_key("pageup", Some(4), 180), Some(0));
        assert_eq!(step_for_key("tab", Some(4), 180), None);
    }
}
