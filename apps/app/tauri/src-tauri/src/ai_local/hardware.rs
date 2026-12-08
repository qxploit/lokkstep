//! Best-effort hardware detection for picking an inference backend.
//!
//! We only need a rough picture of the machine: which GPUs exist (and whose),
//! how much memory they and the system have, and which SIMD extensions the CPU
//! supports. Every probe is allowed to fail: a missing value becomes `None`
//! and the backend selection falls back to safer choices.
//!
//! Sources per OS:
//! - Windows: DXGI (`EnumAdapters1`) for GPUs and dedicated VRAM,
//!   `GlobalMemoryStatusEx` for RAM.
//! - macOS: `sysctl` for RAM, CPU name and Apple Silicon; Apple GPUs share
//!   ("unified") system memory.
//! - Linux: `/proc/meminfo`, `/sys/class/drm/card*/device` (PCI vendor and AMD
//!   VRAM) and `nvidia-smi` for NVIDIA VRAM when it is installed.
//! - CPU features come from the Rust standard library's runtime detection.
//!
//! The parsing helpers are plain functions so they can be unit tested on any OS.

use serde::Serialize;

/// GPU maker, derived from the PCI vendor id (or the platform on Apple).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Qualcomm,
    Other,
}

/// One graphics adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    /// Adapter name as reported by the OS (e.g. "NVIDIA GeForce GTX 1650").
    pub name: String,
    pub vendor: GpuVendor,
    /// PCI vendor id, when known (0x10DE NVIDIA, 0x1002 AMD, 0x8086 Intel).
    pub pci_vendor_id: Option<u32>,
    /// Memory that belongs to the GPU alone. `None` when unknown, or for
    /// unified-memory GPUs (see `unified_memory`).
    pub dedicated_memory_bytes: Option<u64>,
    /// True when the GPU uses system RAM (Apple Silicon, most integrated GPUs).
    pub unified_memory: bool,
}

/// CPU summary used to size thread pools and explain CPU speed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    /// Marketing name, e.g. "11th Gen Intel(R) Core(TM) i5-11400F @ 2.60GHz".
    pub brand: Option<String>,
    /// Hardware threads the OS lets us use.
    pub logical_cores: usize,
    /// SIMD extensions that matter to llama.cpp's CPU kernels
    /// (`avx`, `avx2`, `fma`, `f16c`, `avx512f`, `neon`, `dotprod`, ...).
    pub features: Vec<String>,
}

/// Everything detection found about this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    /// `std::env::consts::OS`: "windows", "macos", "linux", "ios", "android".
    pub os: String,
    /// `std::env::consts::ARCH`: "x86_64", "aarch64", ...
    pub arch: String,
    pub total_memory_bytes: Option<u64>,
    pub cpu: CpuInfo,
    pub gpus: Vec<GpuInfo>,
}

/// Maps a PCI vendor id to a vendor.
pub fn vendor_from_pci_id(vendor_id: u32) -> GpuVendor {
    match vendor_id {
        0x10DE => GpuVendor::Nvidia,
        0x1002 | 0x1022 => GpuVendor::Amd,
        0x8086 => GpuVendor::Intel,
        0x106B => GpuVendor::Apple,
        0x5143 | 0x4D4F_4351 => GpuVendor::Qualcomm,
        _ => GpuVendor::Other,
    }
}

/// PCI vendor id of the "Microsoft Basic Render Driver" software adapter,
/// which DXGI lists on every Windows machine. It is not a real GPU.
const MICROSOFT_SOFTWARE_ADAPTER_VENDOR_ID: u32 = 0x1414;

/// Detects the current machine. Never fails; unknown values stay `None`.
pub fn detect() -> HardwareProfile {
    HardwareProfile {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        total_memory_bytes: platform::total_memory_bytes(),
        cpu: CpuInfo {
            brand: cpu_brand(),
            logical_cores: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            features: cpu_features(),
        },
        gpus: platform::gpus(),
    }
}

/// Runtime SIMD detection through the standard library.
fn cpu_features() -> Vec<String> {
    #[allow(unused_mut)]
    let mut features: Vec<&str> = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::arch::is_x86_feature_detected!("sse4.2") {
            features.push("sse4.2");
        }
        if std::arch::is_x86_feature_detected!("avx") {
            features.push("avx");
        }
        if std::arch::is_x86_feature_detected!("avx2") {
            features.push("avx2");
        }
        if std::arch::is_x86_feature_detected!("fma") {
            features.push("fma");
        }
        if std::arch::is_x86_feature_detected!("f16c") {
            features.push("f16c");
        }
        if std::arch::is_x86_feature_detected!("avx512f") {
            features.push("avx512f");
        }
        if std::arch::is_x86_feature_detected!("avx512bw") {
            features.push("avx512bw");
        }
        if std::arch::is_x86_feature_detected!("avx512vnni") {
            features.push("avx512vnni");
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            features.push("neon");
        }
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            features.push("dotprod");
        }
        if std::arch::is_aarch64_feature_detected!("i8mm") {
            features.push("i8mm");
        }
        if std::arch::is_aarch64_feature_detected!("sve") {
            features.push("sve");
        }
    }
    features.into_iter().map(String::from).collect()
}

/// CPU name. On x86 the CPUID brand string works on every OS; elsewhere we
/// ask the OS.
fn cpu_brand() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        // CPUID leaves 0x8000_0002..=0x8000_0004 hold the 48-byte brand string.
        // CPUID exists on every x86_64 CPU (the intrinsic is safe to call).
        let max_extended_leaf = std::arch::x86_64::__cpuid(0x8000_0000).eax;
        if max_extended_leaf >= 0x8000_0004 {
            let mut bytes = Vec::with_capacity(48);
            for leaf in 0x8000_0002u32..=0x8000_0004 {
                // The leaf is supported (checked above).
                let regs = std::arch::x86_64::__cpuid(leaf);
                for reg in [regs.eax, regs.ebx, regs.ecx, regs.edx] {
                    bytes.extend_from_slice(&reg.to_le_bytes());
                }
            }
            let brand = String::from_utf8_lossy(&bytes)
                .trim_matches(char::from(0))
                .trim()
                .to_string();
            if !brand.is_empty() {
                return Some(brand);
            }
        }
    }
    platform::cpu_brand_from_os()
}

/// Parses `MemTotal:  16314252 kB` out of `/proc/meminfo`.
pub fn parse_meminfo_total_bytes(meminfo: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        let rest = line.strip_prefix("MemTotal:")?;
        let mut parts = rest.split_whitespace();
        let value: u64 = parts.next()?.parse().ok()?;
        let unit = parts.next().unwrap_or("kB");
        Some(match unit {
            "kB" | "KB" | "kb" => value * 1024,
            "mB" | "MB" => value * 1024 * 1024,
            _ => value,
        })
    })
}

/// Parses a sysfs hex id such as `0x10de\n`.
pub fn parse_hex_id(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u32::from_str_radix(digits, 16).ok()
}

/// Parses `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits`
/// output (one `name, MiB` line per GPU).
pub fn parse_nvidia_smi_csv(output: &str) -> Vec<(String, u64)> {
    output
        .lines()
        .filter_map(|line| {
            let (name, memory) = line.rsplit_once(',')?;
            let mebibytes: u64 = memory.trim().parse().ok()?;
            Some((name.trim().to_string(), mebibytes * 1024 * 1024))
        })
        .collect()
}

#[cfg(windows)]
mod platform {
    //! Windows: DXGI adapters and GlobalMemoryStatusEx.
    use super::{GpuInfo, MICROSOFT_SOFTWARE_ADAPTER_VENDOR_ID, vendor_from_pci_id};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    pub fn total_memory_bytes() -> Option<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is a properly sized, initialised MEMORYSTATUSEX.
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some(status.ullTotalPhys)
    }

    pub fn gpus() -> Vec<GpuInfo> {
        let mut gpus = Vec::new();
        // SAFETY: plain COM factory creation; failure is handled.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return gpus;
        };
        for index in 0.. {
            // SAFETY: EnumAdapters1 returns DXGI_ERROR_NOT_FOUND past the last adapter.
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            // SAFETY: GetDesc1 fills a plain struct.
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            let is_software = desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
            if is_software || desc.VendorId == MICROSOFT_SOFTWARE_ADAPTER_VENDOR_ID {
                continue;
            }
            let name_len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..name_len]);
            let dedicated = desc.DedicatedVideoMemory as u64;
            // Integrated GPUs report little or no dedicated memory and live in RAM.
            let unified = dedicated < 512 * 1024 * 1024;
            gpus.push(GpuInfo {
                name,
                vendor: vendor_from_pci_id(desc.VendorId),
                pci_vendor_id: Some(desc.VendorId),
                dedicated_memory_bytes: (!unified).then_some(dedicated),
                unified_memory: unified,
            });
        }
        gpus
    }

    pub fn cpu_brand_from_os() -> Option<String> {
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod platform {
    //! Apple: sysctl. On Apple Silicon the GPU shares system memory.
    use super::{GpuInfo, GpuVendor};
    use std::process::Command;

    fn sysctl(name: &str) -> Option<String> {
        let output = Command::new("sysctl").arg("-n").arg(name).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub fn total_memory_bytes() -> Option<u64> {
        sysctl("hw.memsize")?.parse().ok()
    }

    pub fn gpus() -> Vec<GpuInfo> {
        // Apple Silicon always has an Apple GPU usable through Metal. Intel Macs
        // are left empty: their GPUs are slow for llama.cpp, CPU is the safer pick.
        if cfg!(target_arch = "aarch64") || sysctl("hw.optional.arm64").as_deref() == Some("1") {
            vec![GpuInfo {
                name: "Apple GPU".to_string(),
                vendor: GpuVendor::Apple,
                pci_vendor_id: None,
                dedicated_memory_bytes: None,
                unified_memory: true,
            }]
        } else {
            Vec::new()
        }
    }

    pub fn cpu_brand_from_os() -> Option<String> {
        sysctl("machdep.cpu.brand_string")
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod platform {
    //! Linux: /proc and /sys, plus nvidia-smi when present.
    use super::{
        GpuInfo, GpuVendor, parse_hex_id, parse_meminfo_total_bytes, parse_nvidia_smi_csv,
        vendor_from_pci_id,
    };
    use std::fs;
    use std::process::Command;

    pub fn total_memory_bytes() -> Option<u64> {
        parse_meminfo_total_bytes(&fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub fn gpus() -> Vec<GpuInfo> {
        let mut gpus = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/drm") else {
            return gpus;
        };
        let mut cards: Vec<_> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            // "card0" is a GPU; "card0-HDMI-A-1" is one of its connectors.
            .filter(|name| name.starts_with("card") && !name.contains('-'))
            .collect();
        cards.sort();
        let nvidia = Command::new("nvidia-smi")
            .args([
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| parse_nvidia_smi_csv(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default();
        let mut nvidia_iter = nvidia.into_iter();
        for card in cards {
            let device = format!("/sys/class/drm/{card}/device");
            let Some(vendor_id) = fs::read_to_string(format!("{device}/vendor"))
                .ok()
                .and_then(|t| parse_hex_id(&t))
            else {
                continue;
            };
            let vendor = vendor_from_pci_id(vendor_id);
            // amdgpu exposes VRAM in sysfs; NVIDIA's driver does not, so we use
            // nvidia-smi in the same order as the cards.
            let mut name = format!("{vendor:?} GPU ({card})");
            let mut dedicated = fs::read_to_string(format!("{device}/mem_info_vram_total"))
                .ok()
                .and_then(|t| t.trim().parse::<u64>().ok());
            if vendor == GpuVendor::Nvidia
                && let Some((smi_name, smi_memory)) = nvidia_iter.next()
            {
                name = smi_name;
                dedicated = Some(smi_memory);
            }
            let unified = dedicated.is_none_or(|bytes| bytes < 512 * 1024 * 1024);
            gpus.push(GpuInfo {
                name,
                vendor,
                pci_vendor_id: Some(vendor_id),
                dedicated_memory_bytes: if unified { None } else { dedicated },
                unified_memory: unified,
            });
        }
        gpus
    }

    pub fn cpu_brand_from_os() -> Option<String> {
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").ok()?;
        cpuinfo.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            matches!(key.trim(), "model name" | "Hardware" | "Model")
                .then(|| value.trim().to_string())
        })
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
)))]
mod platform {
    use super::GpuInfo;
    pub fn total_memory_bytes() -> Option<u64> {
        None
    }
    pub fn gpus() -> Vec<GpuInfo> {
        Vec::new()
    }
    pub fn cpu_brand_from_os() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_pci_vendor_ids() {
        assert_eq!(vendor_from_pci_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(vendor_from_pci_id(0x1002), GpuVendor::Amd);
        assert_eq!(vendor_from_pci_id(0x8086), GpuVendor::Intel);
        assert_eq!(vendor_from_pci_id(0x1234), GpuVendor::Other);
    }

    #[test]
    fn parses_meminfo() {
        let meminfo = "MemTotal:       16314252 kB\nMemFree:         1234 kB\n";
        assert_eq!(parse_meminfo_total_bytes(meminfo), Some(16_314_252 * 1024));
        assert_eq!(parse_meminfo_total_bytes("MemFree: 1 kB"), None);
    }

    #[test]
    fn parses_sysfs_hex_ids() {
        assert_eq!(parse_hex_id("0x10de\n"), Some(0x10DE));
        assert_eq!(parse_hex_id("1002"), Some(0x1002));
        assert_eq!(parse_hex_id("nope"), None);
    }

    #[test]
    fn parses_nvidia_smi_csv() {
        let out = "NVIDIA GeForce GTX 1650, 4096\nNVIDIA RTX A6000, 49140\n";
        assert_eq!(
            parse_nvidia_smi_csv(out),
            vec![
                ("NVIDIA GeForce GTX 1650".to_string(), 4096 * 1024 * 1024),
                ("NVIDIA RTX A6000".to_string(), 49140 * 1024 * 1024),
            ]
        );
    }

    #[test]
    fn detect_does_not_panic_and_finds_basics() {
        let profile = detect();
        assert!(profile.cpu.logical_cores >= 1);
        assert!(!profile.os.is_empty());
        // Printed with `cargo test -- --nocapture` to eyeball real hardware.
        println!("{profile:#?}");
    }
}
