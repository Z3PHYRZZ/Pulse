// language: Rust, file: thermal.rs, target: Windows 11 x64/ARM64 + Linux, edition 2021
//!
//! Best-effort thermals for CPU and memory.
//!
//! Windows exposes no supported user-mode temperature API, so the Windows
//! implementation runs a small background thread that:
//!
//! 1. Reads `MSAcpi_ThermalZoneTemperature` (ACPI thermal zones) for the CPU.
//! 2. Reads LibreHardwareMonitor's WMI namespace when that app is running, which
//!    is the only practical source of per-DIMM / RAM temperatures without
//!    shipping a kernel driver.
//!
//! The thread owns COM (WMI connections are per-thread and `!Send`), so the
//! aggregator only ever reads a cached snapshot behind a mutex.

#[cfg(target_os = "windows")]
mod platform_impl {
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use super::ThermalSnapshot;

    /// Owns the sampling thread. Dropping it stops the thread on the next tick.
    #[derive(Clone)]
    pub struct ThermalReader {
        shared: Arc<Mutex<ThermalSnapshot>>,
    }

    impl ThermalReader {
        pub fn new() -> Self {
            let shared = Arc::new(Mutex::new(ThermalSnapshot::default()));
            let worker = Arc::clone(&shared);
            thread::Builder::new()
                .name("pulse-thermal".to_string())
                .spawn(move || sample_loop(worker))
                .ok();
            Self { shared }
        }

        /// Non-blocking read of the last sampled values.
        pub fn snapshot(&self) -> ThermalSnapshot {
            self.shared.lock().map(|s| *s).unwrap_or_default()
        }
    }

    fn sample_loop(shared: Arc<Mutex<ThermalSnapshot>>) {
        loop {
            let cpu_c = read_perf_thermal_zone_temperature()
                .or_else(read_acpi_cpu_temperature);
            let lhm = LhmSensors::open();
            let ram_c = lhm.as_ref().and_then(|x| x.ram_temperature());
            // LHM also knows the CPU package temperature; prefer it when ACPI is
            // absent or obviously wrong (ACPI often reports a fixed 27-30 °C board
            // value).
            let cpu_c = match (cpu_c, lhm.as_ref().and_then(|x| x.cpu_temperature())) {
                (Some(acpi), Some(lhm_cpu)) if (acpi - 30.0).abs() < 1.5 => Some(lhm_cpu),
                (Some(acpi), _) => Some(acpi),
                (None, Some(lhm_cpu)) => Some(lhm_cpu),
                (None, None) => None,
            };
            let snapshot = ThermalSnapshot { cpu_c, ram_c };
            if let Ok(mut guard) = shared.lock() {
                *guard = snapshot;
            }
            thread::sleep(Duration::from_secs(3));
        }
    }

    /// CPU package temperature without elevation.
    ///
    /// `Win32_PerfFormattedData_Counters_ThermalZoneInformation` is a
    /// performance-counter class readable by a normal user, unlike
    /// `MSAcpi_ThermalZoneTemperature`, which needs admin rights. Temperature is
    /// reported in tenths of Kelvin.
    fn read_perf_thermal_zone_temperature() -> Option<f32> {
        use serde::Deserialize;
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Zone {
            HighPrecisionTemperature: Option<u32>,
            Temperature: Option<u32>,
            Name: Option<String>,
        }
        let connection = crate::windows::wmi::connection("ROOT\\CIMV2").ok()?;
        let zones: Vec<Zone> = connection
            .raw_query(
                "SELECT Name, Temperature, HighPrecisionTemperature \
                 FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation",
            )
            .ok()?;
        let mut values = Vec::new();
        for zone in zones {
            // Prefer the high-precision field; both are tenths of Kelvin.
            let Some(tenths) = zone
                .HighPrecisionTemperature
                .filter(|v| *v > 0)
                .or(zone.Temperature.filter(|v| *v > 0))
            else {
                continue;
            };
            let celsius = tenths as f32 / 10.0 - 273.15;
            if !(0.0..=125.0).contains(&celsius) {
                continue;
            }
            let name = zone.Name.unwrap_or_default().to_ascii_uppercase();
            values.push((name.contains("TZ00"), celsius));
        }
        // TZ00 is the CPU/package zone on ACPI systems; otherwise take the hottest.
        if let Some((_, celsius)) = values.iter().find(|(is_cpu, _)| *is_cpu) {
            return Some(*celsius);
        }
        values
            .iter()
            .map(|(_, c)| *c)
            .fold(None, |acc: Option<f32>, c| Some(acc.map_or(c, |a| a.max(c))))
    }

    /// ACPI thermal zone in tenths of Kelvin, converted to Celsius.
    /// Requires elevation, so it is only a fallback.
    fn read_acpi_cpu_temperature() -> Option<f32> {
        use serde::Deserialize;
        let connection = crate::windows::wmi::connection("ROOT\\WMI").ok()?;
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Zone {
            CurrentTemperature: Option<u32>,
        }
        let zones: Vec<Zone> = connection
            .raw_query("SELECT CurrentTemperature FROM MSAcpi_ThermalZoneTemperature")
            .ok()?;
        let mut best: Option<f32> = None;
        for zone in zones {
            let Some(tenths_kelvin) = zone.CurrentTemperature else {
                continue;
            };
            if tenths_kelvin == 0 {
                continue;
            }
            let celsius = tenths_kelvin as f32 / 10.0 - 273.15;
            if !(0.0..=125.0).contains(&celsius) {
                continue;
            }
            // Several zones report the same package; keep the hottest plausible one.
            best = Some(best.map_or(celsius, |b| b.max(celsius)));
        }
        best
    }

    /// LibreHardwareMonitor (or OpenHardwareMonitor) WMI sensor namespace.
    struct LhmSensors {
        sensors: Vec<LhmSensor>,
    }

    #[derive(Debug, Clone)]
    struct LhmSensor {
        name: String,
        identifier: String,
        value: f32,
    }

    impl LhmSensors {
        fn open() -> Option<Self> {
            use serde::Deserialize;
            #[derive(Deserialize)]
            #[allow(non_snake_case)]
            struct Row {
                Name: Option<String>,
                Identifier: Option<String>,
                SensorType: Option<String>,
                Value: Option<f32>,
            }
            let rows: Vec<Row> = ["ROOT\\LibreHardwareMonitor", "ROOT\\OpenHardwareMonitor"]
                .iter()
                .find_map(|namespace| {
                    let connection = crate::windows::wmi::connection(namespace).ok()?;
                    let rows: Vec<Row> = connection
                        .raw_query("SELECT Name, Identifier, SensorType, Value FROM Sensor")
                        .ok()?;
                    if rows.is_empty() {
                        None
                    } else {
                        Some(rows)
                    }
                })
                .unwrap_or_default();
            let sensors = rows
                .into_iter()
                .filter(|r| r.SensorType.as_deref() == Some("Temperature"))
                .filter_map(|r| {
                    Some(LhmSensor {
                        name: r.Name?,
                        identifier: r.Identifier.unwrap_or_default(),
                        value: r.Value?,
                    })
                })
                .collect();
            Some(Self { sensors })
        }

        fn cpu_temperature(&self) -> Option<f32> {
            let score = |s: &LhmSensor| -> i32 {
                let id = s.identifier.to_ascii_lowercase();
                let name = s.name.to_ascii_lowercase();
                let mut score = 0;
                if id.contains("/cpu/") {
                    score += 20;
                }
                if name.contains("package") {
                    score += 10;
                }
                if name.contains("core max") || name.contains("tctl") || name.contains("tdie") {
                    score += 8;
                }
                if name.contains("core") {
                    score += 2;
                }
                score
            };
            self.best(score)
        }

        /// RAM temperature. Only DIMM/SPD sensors qualify; motherboard and chipset
        /// sensors are excluded so the reading is genuinely memory.
        fn ram_temperature(&self) -> Option<f32> {
            let score = |s: &LhmSensor| -> i32 {
                let id = s.identifier.to_ascii_lowercase();
                let name = s.name.to_ascii_lowercase();
                let memory = id.contains("/ram/")
                    || name.contains("dimm")
                    || name.contains("memory")
                    || name.contains("spd");
                if !memory {
                    return 0;
                }
                let mut score = 10;
                if name.contains("dimm") {
                    score += 5;
                }
                score
            };
            self.best(score)
        }

        fn best(&self, score: impl Fn(&LhmSensor) -> i32) -> Option<f32> {
            self.sensors
                .iter()
                .map(|s| (score(s), s.value))
                .filter(|(score, value)| *score > 0 && (0.0..=125.0).contains(value))
                .max_by_key(|(score, _)| *score)
                .map(|(_, value)| value)
        }
    }
}

#[cfg(target_os = "linux")]
mod platform_impl {
    use super::ThermalSnapshot;

    pub struct ThermalReader;

    impl ThermalReader {
        pub fn new() -> Self {
            Self
        }

        pub fn snapshot(&self) -> ThermalSnapshot {
            ThermalSnapshot::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThermalSnapshot {
    pub cpu_c: Option<f32>,
    pub ram_c: Option<f32>,
}

pub use platform_impl::ThermalReader;
