//! The plain-text outcomes report: durations in hours, or days past 48
//! hours, never in seconds or an undefined session unit.

use super::{OutcomeReport, Point, Started, TaskOutcome};
use crate::state_words::record_label;

pub(super) fn text(report: &OutcomeReport) -> crate::git::TextBlock {
    // Record titles and paths are quoted: each `writeln!` is one line
    // under the block rule (TSK-388).
    let mut out = crate::git::TextBlock::new();
    let _ = writeln!(out, "estimate outcomes: {}", report.adoption);
    let t = &report.thresholds;
    let _ = writeln!(
        out,
        "thresholds: a verdict needs {} ratios; outcomes contradict the forecast when the median ratio is below {} or above {} ({})",
        t.minimum, t.low, t.high, t.note
    );
    for forecast in &report.forecasts {
        let (path, joined) = (
            crate::git::display_line(&forecast.path),
            forecast.joined_tasks,
        );
        let _ = writeln!(out, "forecast: {path} ({joined} task(s) joined)");
    }
    if report.tasks.is_empty() {
        let _ = writeln!(
            out,
            "tasks: no task record that is {} or {} matches",
            record_label("complete"),
            record_label("cancelled")
        );
    }
    for task in &report.tasks {
        let _ = writeln!(
            out,
            "{} {} {}: {}",
            task.task_id,
            task.work_type,
            record_label(&task.status),
            task.title
        );
        line(&mut out, "planned", task.planned.as_ref());
        match &task.started {
            Some(Started::Known(point)) => line(&mut out, "started", Some(point)),
            Some(Started::Unknown { unknown }) => {
                let _ = writeln!(out, "  started    unknown: {unknown}");
            }
            None => {}
        }
        for span in &task.blocked {
            let until = span
                .to
                .as_ref()
                .map_or_else(|| "still blocked".to_string(), describe);
            let _ = writeln!(out, "  blocked    {} until {until}", describe(&span.from));
        }
        if task.status == "cancelled" {
            line(&mut out, "cancelled", task.cancelled.as_ref());
        } else {
            line(&mut out, "completed", task.completed.as_ref());
            match &task.landed {
                Some(point) => line(&mut out, "landed", Some(point)),
                None => {
                    let _ = writeln!(out, "  landed     not on its target yet");
                }
            }
        }
        let summary = summary(task);
        if !summary.is_empty() {
            let _ = writeln!(out, "  {}", summary.join("; "));
        }
    }
    for group in &report.groups {
        let range = match (group.min, group.max) {
            (Some(min), Some(max)) => format!(", range {min:.2} to {max:.2}"),
            _ => String::new(),
        };
        let verdict = match group.verdict {
            "contradicts" => "outcomes contradict the forecast".to_string(),
            "consistent" => "within the thresholds".to_string(),
            _ => format!(
                "below minimum ({} of {}), no verdict",
                group.count, t.minimum
            ),
        };
        let median = match (group.verdict, group.median) {
            ("below_minimum", _) | (_, None) => String::new(),
            (_, Some(median)) => format!(", median {median:.2}"),
        };
        let _ = writeln!(
            out,
            "group {}: {} ratio(s){median}{range}: {verdict}",
            group.work_type, group.count
        );
    }
    for finding in &report.findings {
        let _ = writeln!(out, "{}: {}", finding.code, finding.message);
    }
    let _ = writeln!(out, "{}", report.limitation);
    out
}

/// The measured and planned times of one task, each part only when known.
fn summary(task: &TaskOutcome) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(active) = task.elapsed_active_seconds {
        parts.push(format!("active {}", duration(active)));
    }
    if let Some(lead) = task.lead_seconds {
        parts.push(format!("lead {}", duration(lead)));
    }
    if let Some(prediction) = &task.forecast {
        parts.push(format!(
            "planning {} ({} package {})",
            duration(i64::try_from(prediction.predicted_active_seconds).unwrap_or(i64::MAX)),
            prediction.path,
            prediction.package_id
        ));
    }
    if let Some(ratio) = task.ratio {
        parts.push(format!("ratio {ratio:.2}"));
    }
    parts
}

fn line(out: &mut crate::git::TextBlock, label: &str, point: Option<&Point>) {
    let text = point.map_or_else(|| "not found in history".to_string(), describe);
    let _ = writeln!(out, "  {label:<10} {text}");
}

fn describe(point: &Point) -> String {
    format!(
        "{} {}",
        point.at,
        point.commit.get(..12).unwrap_or(&point.commit)
    )
}

/// Hours with one decimal, or days past 48 hours.
fn duration(seconds: i64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let hours = seconds as f64 / 3600.0;
    if hours >= 48.0 {
        format!("{:.1} days", hours / 24.0)
    } else {
        format!("{hours:.1} hours")
    }
}
