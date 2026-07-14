use anyhow::{Context, Result};
use remote_sensors_protocol::{
    CpuMetrics, GpuMetrics, MemoryMetrics, MetricsSnapshot, Temperature, API_VERSION,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy)]
struct CpuTicks {
    idle: u64,
    total: u64,
}

pub struct Collector {
    previous_cpu: Option<CpuTicks>,
    hostname: String,
}

impl Collector {
    pub fn new() -> Self {
        let hostname = fs::read_to_string("/etc/hostname")
            .unwrap_or_else(|_| "ubuntu".into())
            .trim()
            .to_owned();
        Self {
            previous_cpu: None,
            hostname,
        }
    }

    pub fn sample(&mut self) -> Result<MetricsSnapshot> {
        let stat = fs::read_to_string("/proc/stat").context("failed to read /proc/stat")?;
        let current_cpu = parse_cpu_ticks(&stat)?;
        let usage_percent = self
            .previous_cpu
            .map(|previous| cpu_usage(previous, current_cpu))
            .unwrap_or(0.0);
        self.previous_cpu = Some(current_cpu);

        let meminfo =
            fs::read_to_string("/proc/meminfo").context("failed to read /proc/meminfo")?;
        let (total_bytes, available_bytes) = parse_memory(&meminfo)?;
        let used_bytes = total_bytes.saturating_sub(available_bytes);
        let memory_percent = if total_bytes == 0 {
            0.0
        } else {
            used_bytes as f32 * 100.0 / total_bytes as f32
        };

        let load_average = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|value| parse_load_average(&value))
            .unwrap_or([0.0; 3]);
        let uptime_seconds = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|value| value.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0) as u64;

        Ok(MetricsSnapshot {
            api_version: API_VERSION,
            hostname: self.hostname.clone(),
            timestamp_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            uptime_seconds,
            cpu: CpuMetrics {
                usage_percent,
                logical_cores: stat
                    .lines()
                    .filter(|line| {
                        line.strip_prefix("cpu")
                            .and_then(|rest| rest.chars().next())
                            .is_some_and(|c| c.is_ascii_digit())
                    })
                    .count(),
                load_average,
            },
            memory: MemoryMetrics {
                used_bytes,
                total_bytes,
                usage_percent: memory_percent,
            },
            gpus: collect_gpus(),
            temperatures: collect_temperatures(),
        })
    }
}

fn parse_cpu_ticks(stat: &str) -> Result<CpuTicks> {
    let values: Vec<u64> = stat
        .lines()
        .next()
        .context("/proc/stat is empty")?
        .split_whitespace()
        .skip(1)
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .context("invalid aggregate CPU counters")?;
    anyhow::ensure!(values.len() >= 4, "not enough aggregate CPU counters");
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    Ok(CpuTicks {
        idle,
        total: values.iter().sum(),
    })
}

fn cpu_usage(previous: CpuTicks, current: CpuTicks) -> f32 {
    let total = current.total.saturating_sub(previous.total);
    let idle = current.idle.saturating_sub(previous.idle);
    if total == 0 {
        0.0
    } else {
        ((total.saturating_sub(idle)) as f32 * 100.0 / total as f32).clamp(0.0, 100.0)
    }
}

fn parse_memory(meminfo: &str) -> Result<(u64, u64)> {
    fn value(lines: &str, key: &str) -> Option<u64> {
        lines.lines().find_map(|line| {
            let rest = line.strip_prefix(key)?.trim_start_matches(':').trim();
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
    }
    let total_kib = value(meminfo, "MemTotal").context("MemTotal is absent")?;
    let available_kib = value(meminfo, "MemAvailable").unwrap_or_else(|| {
        value(meminfo, "MemFree").unwrap_or(0)
            + value(meminfo, "Buffers").unwrap_or(0)
            + value(meminfo, "Cached").unwrap_or(0)
    });
    Ok((total_kib * 1024, available_kib * 1024))
}

fn parse_load_average(value: &str) -> Option<[f32; 3]> {
    let mut fields = value.split_whitespace();
    Some([
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ])
}

fn collect_temperatures() -> Vec<Temperature> {
    let mut result = Vec::new();
    for directory in glob_dirs("/sys/class/hwmon", "hwmon") {
        let chip = read_trimmed(directory.join("name")).unwrap_or_else(|| "hwmon".into());
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let filename = entry.file_name().to_string_lossy().into_owned();
            let Some(index) = filename
                .strip_prefix("temp")
                .and_then(|s| s.strip_suffix("_input"))
            else {
                continue;
            };
            let Some(raw) = read_trimmed(entry.path()).and_then(|v| v.parse::<f32>().ok()) else {
                continue;
            };
            let celsius = raw / 1000.0;
            if !(-20.0..=150.0).contains(&celsius) {
                continue;
            }
            let label = read_trimmed(directory.join(format!("temp{index}_label")))
                .map(|label| format!("{chip}: {label}"))
                .unwrap_or_else(|| format!("{chip}: temp{index}"));
            result.push(Temperature { label, celsius });
        }
    }
    result.sort_by(|a, b| a.label.cmp(&b.label));
    result
}

fn collect_gpus() -> Vec<GpuMetrics> {
    let mut gpus = collect_nvidia_gpus();
    if gpus.is_empty() {
        gpus.extend(collect_drm_gpus());
    }
    gpus
}

fn collect_nvidia_gpus() -> Vec<GpuMetrics> {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split(',').map(str::trim).collect();
            if fields.len() != 5 {
                return None;
            }
            Some(GpuMetrics {
                name: fields[0].to_owned(),
                usage_percent: fields[1].parse().ok(),
                temperature_celsius: fields[2].parse().ok(),
                memory_used_bytes: fields[3].parse::<u64>().ok().map(|mib| mib * 1024 * 1024),
                memory_total_bytes: fields[4].parse::<u64>().ok().map(|mib| mib * 1024 * 1024),
            })
        })
        .collect()
}

fn collect_drm_gpus() -> Vec<GpuMetrics> {
    glob_dirs("/sys/class/drm", "card")
        .into_iter()
        .filter(|card| card.join("device").exists())
        .map(|card| {
            let device = card.join("device");
            let usage_percent =
                read_trimmed(device.join("gpu_busy_percent")).and_then(|value| value.parse().ok());
            let memory_used_bytes = read_trimmed(device.join("mem_info_vram_used"))
                .and_then(|value| value.parse().ok());
            let memory_total_bytes = read_trimmed(device.join("mem_info_vram_total"))
                .and_then(|value| value.parse().ok());
            let name = read_trimmed(device.join("product_name")).unwrap_or_else(|| {
                card.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            GpuMetrics {
                name,
                usage_percent,
                temperature_celsius: None,
                memory_used_bytes,
                memory_total_bytes,
            }
        })
        .collect()
}

fn glob_dirs(parent: &str, prefix: &str) -> Vec<PathBuf> {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || kind.is_symlink())
        })
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| entry.path())
        .collect()
}

fn read_trimmed(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_cpu_delta() {
        let previous = CpuTicks {
            idle: 40,
            total: 100,
        };
        let current = CpuTicks {
            idle: 60,
            total: 200,
        };
        assert_eq!(cpu_usage(previous, current), 80.0);
    }

    #[test]
    fn parses_memory_values_as_bytes() {
        let input = "MemTotal: 1000 kB\nMemAvailable: 250 kB\n";
        assert_eq!(parse_memory(input).unwrap(), (1_024_000, 256_000));
    }
}
