use serde::{Deserialize, Serialize};

pub const API_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetricsSnapshot {
    pub api_version: u8,
    pub hostname: String,
    pub timestamp_unix_ms: u64,
    pub uptime_seconds: u64,
    pub cpu: CpuMetrics,
    pub memory: MemoryMetrics,
    #[serde(default)]
    pub gpus: Vec<GpuMetrics>,
    #[serde(default)]
    pub temperatures: Vec<Temperature>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CpuMetrics {
    pub usage_percent: f32,
    pub logical_cores: usize,
    pub load_average: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryMetrics {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub usage_percent: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpuMetrics {
    pub name: String,
    pub usage_percent: Option<f32>,
    pub temperature_celsius: Option<f32>,
    pub memory_used_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Temperature {
    pub label: String,
    pub celsius: f32,
}

impl MetricsSnapshot {
    pub fn hottest_temperature(&self) -> Option<f32> {
        self.temperatures
            .iter()
            .map(|sensor| sensor.celsius)
            .chain(self.gpus.iter().filter_map(|gpu| gpu.temperature_celsius))
            .filter(|value| value.is_finite())
            .max_by(f32::total_cmp)
    }
}

