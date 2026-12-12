# Pulse — Thermals 2.3.0 (2026-12-12)
## Goal
Add CPU, GPU VRAM and RAM temperature readouts.

## Key paths
- Thermal worker: `pulse-core/src/collectors/thermal.rs`
- WMI helper: `pulse-core/src/windows/wmi.rs`
- Models: `pulse-core/src/models/metrics.rs` (`MemoryMetrics.temperature_c`, `GpuMetrics.vram_temperature_c`)
- Aggregator wiring: `pulse-core/src/engine/aggregator.rs`
- Linux: `pulse-core/src/collectors/linux_impl.rs` (hwmon spd* / amdgpu temp3 / nvidia temp2)
- UI: `src/pages/Hardware.tsx`, `src/pages/Overview.tsx`, `src/types.ts`

## Sources
- CPU (Windows): `Win32_PerfFormattedData_Counters_ThermalZoneInformation` (no admin), fallback `MSAcpi_ThermalZoneTemperature` (admin), preferred LibreHardwareMonitor `Sensor` when running.
- RAM (Windows): LibreHardwareMonitor WMI DIMM/SPD only. (Linux): hwmon `spd*`/`dimm*` temp1_input.
- VRAM: Linux hwmon (amdgpu temp3, nvidia temp2). Windows NVML has no reliable memory sensor on consumer drivers: shows Unavailable.

## Verified
- Live sample probe: cpu 61-67 C, gpu 47 C, ram/vram None on this laptop (no LHM, memory temp N/A in YONDA.id-smi).
- cargo check/test workspace green, tsc clean, vitest 10/10, vite build, release build.

## Done
- Version bumped to 2.3.0, CHANGELOG + README updated, committed `dc62eca`, pushed to main.

## Next
- Optionally read LHM GPU memory temp when LHM runs; install LHM support note in UI already present.
