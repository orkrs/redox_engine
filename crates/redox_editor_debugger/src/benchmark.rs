//! Benchmark report schema (F5-07): measured samples in, honest summaries out.
//!
//! Production reports are built with [`BenchReport::from_samples`] from real
//! measured frames (see the editor's `--bench` host). `from_dummy_frames`
//! survives only as a schema fixture for unit tests.

use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::cpu_timeline::CpuTimeline;
use crate::profiler::FrameProfiler;

/// Metadata written with every benchmark report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchMetadata {
    /// Best-effort GPU name (or "n/a").
    pub gpu_name: String,
    /// Driver string (or "n/a").
    pub driver: String,
    /// Git commit hash when available.
    pub git_commit: Option<String>,
    /// ISO-8601-ish timestamp.
    pub timestamp: String,
    /// Frames captured.
    pub frames: u32,
    /// Project path benchmarked.
    pub project: String,
}

/// One frame sample in a benchmark run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchFrameSample {
    /// Frame index.
    pub index: u32,
    /// Frame time ms (wall time until GPU completion in GPU mode).
    pub frame_ms: f32,
    /// CPU total ms for the frame (sum of spans / renderer CPU timings).
    pub cpu_total_ms: f32,
    /// GPU profiler total ms, when the adapter supports timestamp queries.
    #[serde(default)]
    pub gpu_ms: Option<f32>,
}

/// Full benchmark output file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchReport {
    /// Run metadata.
    pub meta: BenchMetadata,
    /// Per-frame samples (dummy timings OK in unit tests).
    pub samples: Vec<BenchFrameSample>,
    /// Summary FPS (1000 / median frame ms).
    pub avg_fps: f32,
    /// Median frame time ms (robust central value for run-to-run compare).
    #[serde(default)]
    pub median_ms: f32,
}

impl BenchReport {
    /// Builds a report from real measured samples: FPS derives from the
    /// median frame time, so first-frame compilation spikes (callers warm
    /// up separately) and outliers do not skew the headline number.
    pub fn from_samples(meta: BenchMetadata, samples: Vec<BenchFrameSample>) -> Self {
        let median_ms = median_frame_ms(&samples);
        let avg_fps = if median_ms > 0.0 {
            1000.0 / median_ms
        } else {
            0.0
        };
        Self {
            meta,
            samples,
            avg_fps,
            median_ms,
        }
    }

    /// Builds a report from dummy profiler data (schema tests only — never
    /// use for real measurements; see [`Self::from_samples`]).
    pub fn from_dummy_frames(project: &str, frames: u32) -> Self {
        let mut profiler = FrameProfiler::new(frames as usize);
        let mut samples = Vec::with_capacity(frames as usize);
        for i in 0..frames {
            let ms = 16.0 + (i as f32 * 0.01);
            profiler.push_ms(ms);
            let cpu = CpuTimeline { spans: vec![] };
            samples.push(BenchFrameSample {
                index: i,
                frame_ms: ms,
                cpu_total_ms: cpu.total_ms(),
                gpu_ms: None,
            });
        }
        let median_ms = median_frame_ms(&samples);
        Self {
            meta: BenchMetadata {
                gpu_name: "n/a".into(),
                driver: "n/a".into(),
                git_commit: None,
                timestamp: "1970-01-01T00:00:00Z".into(),
                frames,
                project: project.to_string(),
            },
            samples,
            avg_fps: profiler.fps(),
            median_ms,
        }
    }

    /// Writes JSON to `path`.
    pub fn write_json(&self, path: &Path) -> Result<(), std::io::Error> {
        let text =
            serde_json::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::write(path, text)
    }

    /// Optional minimal HTML wrapper around the JSON file name.
    pub fn write_html_stub(&self, path: &Path) -> Result<(), std::io::Error> {
        let body = format!(
            "<!doctype html><html><head><title>RedOx Bench</title></head>\
<body><h1>Benchmark {} frames</h1><p>Avg FPS {:.1}</p>\
<p>Load <code>{}.json</code> for full data.</p></body></html>",
            self.meta.frames,
            self.avg_fps,
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("report")
        );
        std::fs::write(path, body)
    }
}

/// Median of sample frame times (0.0 for an empty run).
fn median_frame_ms(samples: &[BenchFrameSample]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut values: Vec<f32> = samples.iter().map(|s| s.frame_ms).collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn bench_json_contains_schema_fields_on_dummy_timings() {
        let report = BenchReport::from_dummy_frames("/tmp/proj", 3);
        let json = serde_json::to_string(&report).expect("serde");
        assert!(json.contains("gpu_name"));
        assert!(json.contains("git_commit"));
        assert!(json.contains("samples"));
        assert!(json.contains("n/a"));
        let dir = std::env::temp_dir().join(format!("redox_bench_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("report.json");
        report.write_json(&path).expect("write");
        let read: BenchReport =
            serde_json::from_str(&fs::read_to_string(&path).expect("read")).expect("parse");
        assert_eq!(read.meta.frames, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_samples_reports_median_and_derived_fps() {
        let meta = BenchMetadata {
            gpu_name: "test-gpu".into(),
            driver: "test".into(),
            git_commit: None,
            timestamp: "2026-12-14T00:00:00Z".into(),
            frames: 3,
            project: "p".into(),
        };
        let sample = |index, frame_ms| BenchFrameSample {
            index,
            frame_ms,
            cpu_total_ms: frame_ms * 0.5,
            gpu_ms: Some(frame_ms * 0.8),
        };
        let report = BenchReport::from_samples(
            meta,
            vec![sample(0, 30.0), sample(1, 10.0), sample(2, 20.0)],
        );
        assert_eq!(report.median_ms, 20.0);
        assert_eq!(report.avg_fps, 50.0);

        let even =
            BenchReport::from_samples(report.meta.clone(), vec![sample(0, 10.0), sample(1, 20.0)]);
        assert_eq!(even.median_ms, 15.0);

        let empty = BenchReport::from_samples(report.meta, vec![]);
        assert_eq!(empty.median_ms, 0.0);
        assert_eq!(empty.avg_fps, 0.0);
    }
}
