//! The GPU's use, from NVML, for the telemetry: the
//! broker on NVENC reads it every [`GPU_USAGE_EVERY_S`](salsa_ipc::control::GPU_USAGE_EVERY_S)
//! seconds and sends it to the supervisor as `FromBroker::Usage`.
//!
//! NVML (`libnvidia-ml.so.1`, beside `libcuda.so.1`: `[gpu] driver_dir` holds it too) is loaded
//! at run time through `nvml-wrapper`'s safe bindings, inside the broker's sandbox, after NVENC.
//! The device is the CUDA context's, found by its UUID: NVML numbers devices by PCI bus, which
//! CUDA's ordinals need not follow. A broker whose NVML doesn't load, or doesn't know the device,
//! encodes as before and sends no `Usage` (logged once, at warn); a reading NVML refuses (a
//! GeForce has no encoder statistics, say) leaves that field None.

use nvml_wrapper::Nvml;
use salsa_ipc::broker::GpuUsage;

/// NVML, loaded, and the device's UUID in its form (`GPU-xxxxxxxx-…`).
pub struct Gpu {
    nvml: Nvml,
    uuid: String,
}

impl Gpu {
    /// Loads NVML and finds the device whose CUDA UUID is `uuid`'s 16 bytes: the error says why
    /// there is no telemetry.
    pub fn open(uuid: [u8; 16]) -> Result<Self, String> {
        let nvml = Nvml::init().map_err(|e| format!("NVML: {e}"))?;
        let uuid = uuid_text(uuid);
        nvml.device_by_uuid(uuid.as_str())
            .map_err(|e| format!("NVML has no device {uuid}: {e}"))?;
        Ok(Self { nvml, uuid })
    }

    /// The device's use now. Each reading NVML refuses is None.
    pub fn usage(&self) -> GpuUsage {
        let Ok(device) = self.nvml.device_by_uuid(self.uuid.as_str()) else {
            return GpuUsage::default();
        };
        let memory = device.memory_info().ok();
        let stats = device.encoder_stats().ok();
        GpuUsage {
            encoder_percent: device.encoder_utilization().ok().map(|u| u.utilization),
            memory_used: memory.as_ref().map(|m| m.used),
            memory_total: memory.as_ref().map(|m| m.total),
            encoder_sessions: stats.as_ref().map(|s| s.session_count),
            encoder_fps: stats.as_ref().map(|s| s.average_fps),
            encoder_latency_us: stats.as_ref().map(|s| s.average_latency),
        }
    }
}

/// A CUDA UUID's bytes as NVML writes a device's: `GPU-` and the hex in 8-4-4-4-12.
pub fn uuid_text(bytes: [u8; 16]) -> String {
    let hex = |range: std::ops::Range<usize>| -> String {
        bytes[range].iter().map(|b| format!("{b:02x}")).collect()
    };
    format!(
        "GPU-{}-{}-{}-{}-{}",
        hex(0..4),
        hex(4..6),
        hex(6..8),
        hex(8..10),
        hex(10..16)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cuda_uuid_is_written_as_nvml_writes_it() {
        let bytes = [
            0x5b, 0x3e, 0x0f, 0x12, 0xa4, 0x01, 0x7c, 0x9d, 0x00, 0xff, 0x10, 0x20, 0x30, 0x40,
            0x50, 0x60,
        ];
        assert_eq!(uuid_text(bytes), "GPU-5b3e0f12-a401-7c9d-00ff-102030405060");
    }
}
