//! The optional live reading beside the menu-bar icon, off by default. It changes only when a
//! new sample arrives (every 30 seconds by default) and never animates.
//!
//! Every change of the text makes macOS lay out and redraw the menu bar (measured: about 8
//! wakeups each time), so the numbers are rounded to 5% steps and held with hysteresis: a shown
//! value stays until the reading has moved more than 1.5 steps away from it.

use super::*;

const STEP: f64 = 5.0;
/// How far a reading must move from the shown value before the text changes.
const HOLD: f64 = 1.5 * STEP;

/// What the menu bar shows, with the numbers behind it so the next reading can hold them.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub text: String,
    pub cpu: Option<u32>,
    pub memory: Option<u32>,
}

/// `raw` rounded to a step, unless it is still close to what is shown.
fn hold(shown: Option<u32>, raw: f64) -> u32 {
    match shown {
        Some(shown) if (raw - f64::from(shown)).abs() < HOLD => shown,
        _ => ((raw / STEP).round() * STEP).clamp(0.0, 100.0) as u32,
    }
}

/// The reading beside the icon, or `None` to show the icon alone (before the first sample,
/// after a failed one, or while paused). `shown` is what the menu bar shows now. Kept short:
/// the menu bar is shared with every other app. A value that cannot be read is left out, never 0.
pub fn readout(monitor: &Monitor, lang: Lang, shown: Option<&Reading>) -> Option<Reading> {
    if monitor.paused() {
        return None;
    }
    let latest = monitor.current()?;
    let snapshot = &latest.snapshot;
    let cpu = snapshot
        .activity
        .cpu_busy_percent
        .map(|v| hold(shown.and_then(|s| s.cpu), v));
    let memory = snapshot.memory.breakdown.as_ref().map(|b| {
        let used = b.used_bytes as f64 / snapshot.memory.total_bytes.max(1) as f64 * 100.0;
        hold(shown.and_then(|s| s.memory), used)
    });
    let parts: Vec<String> = [
        cpu.map(|v| format!("CPU {v}%")),
        memory.map(|v| tr!(lang, format!("内存 {v}%"), format!("MEM {v}%"))),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| Reading {
        text: parts.join("  "),
        cpu,
        memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advice::tests::{ready, snapshot};
    use crate::monitor::tests::at;

    #[test]
    fn rounds_holds_and_leaves_out_what_cannot_be_read() {
        let sample = |t, cpu: Option<f64>| {
            let mut s = at(snapshot(Pressure::Normal, 300 * GIB), t);
            s.activity = ready(0.0, 0.0);
            s.activity.cpu_busy_percent = cpu;
            // 9.8 GiB of 16 GiB used: 61%, shown as 60%.
            s.memory.breakdown = Some(crate::model::MemoryBreakdown {
                used_bytes: 9_800 * GIB / 1000,
                app_bytes: 0,
                wired_bytes: 0,
                compressed_bytes: 0,
                cached_files_bytes: 0,
                free_bytes: 0,
            });
            s
        };
        let mut monitor = Monitor::new(30);
        assert_eq!(readout(&monitor, Lang::Zh, None), None, "no sample yet");
        monitor.record(Ok(sample(0, Some(23.4))), 0);
        let first = readout(&monitor, Lang::En, None).unwrap();
        assert_eq!(first.text, "CPU 25%  MEM 60%");
        // 29% is still within 1.5 steps of the shown 25%: the text, and the menu bar, stay.
        monitor.record(Ok(sample(30, Some(29.0))), 30);
        let held = readout(&monitor, Lang::En, Some(&first)).unwrap();
        assert_eq!(held, first);
        // 34% has moved clearly away: it shows, rounded.
        monitor.record(Ok(sample(60, Some(34.0))), 60);
        let moved = readout(&monitor, Lang::En, Some(&held)).unwrap();
        assert_eq!(moved.text, "CPU 35%  MEM 60%");
        // CPU needs two samples after a restart; until then only memory shows.
        monitor.record(Ok(sample(90, None)), 90);
        assert_eq!(
            readout(&monitor, Lang::Zh, Some(&moved)).unwrap().text,
            "内存 60%"
        );
        monitor.set_paused(true, 91);
        assert_eq!(
            readout(&monitor, Lang::Zh, None),
            None,
            "paused shows the icon alone"
        );
    }
}
