//! Which accelerator to run models on, and how big a model the machine can take.
//!
//! Two layers decide the backend:
//! 1. Compile time: the crate features (`ai-cpu`, `ai-metal`, `ai-cuda`,
//!    `ai-vulkan`, `ai-rocm`) decide which llama.cpp backends are linked.
//!    [`compiled_backends`] lists them.
//! 2. Run time: [`recommend`] looks at the detected hardware, picks the best
//!    backend for it among the compiled ones, and says how to get a better one
//!    when the build lacks it (e.g. an NVIDIA GPU on a CPU-only build).
//!
//! All memory math lives here as pure functions so it can be unit tested.

use super::hardware::{GpuVendor, HardwareProfile};
use serde::{Deserialize, Serialize};

// Clear compile-time errors for feature combinations that cannot work.
#[cfg(all(feature = "ai-metal", not(any(target_os = "macos", target_os = "ios"))))]
compile_error!("the `ai-metal` feature only builds for macOS and iOS targets");
#[cfg(all(feature = "ai-cuda", any(target_os = "macos", target_os = "ios")))]
compile_error!(
    "the `ai-cuda` feature does not build for Apple targets (no CUDA there); use `ai-metal`"
);
#[cfg(all(
    feature = "ai-rocm",
    any(target_os = "macos", target_os = "ios", target_os = "android")
))]
compile_error!("the `ai-rocm` feature only builds for Linux and Windows targets");

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// An inference backend of llama.cpp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Cpu,
    Metal,
    Cuda,
    Vulkan,
    Rocm,
}

impl Backend {
    /// The cargo feature that compiles this backend in.
    pub fn cargo_feature(self) -> &'static str {
        match self {
            Self::Cpu => "ai-cpu",
            Self::Metal => "ai-metal",
            Self::Cuda => "ai-cuda",
            Self::Vulkan => "ai-vulkan",
            Self::Rocm => "ai-rocm",
        }
    }

    /// The name llama.cpp gives the backend's devices (`ggml_backend_reg_name`),
    /// used to find this backend's devices at run time.
    pub fn ggml_backend_name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Metal => "MTL",
            Self::Cuda => "CUDA",
            Self::Vulkan => "Vulkan",
            Self::Rocm => "ROCm",
        }
    }

    /// What the build needs for this backend, shown in rebuild hints.
    pub fn build_requirement(self) -> &'static str {
        match self {
            Self::Cpu => "CMake and a C++ compiler",
            Self::Metal => "Xcode command line tools",
            Self::Cuda => "the CUDA toolkit (nvcc)",
            Self::Vulkan => "the Vulkan SDK (VULKAN_SDK set, glslc on PATH)",
            Self::Rocm => "ROCm / HIP SDK",
        }
    }

    pub fn is_gpu(self) -> bool {
        self != Self::Cpu
    }
}

/// Backends linked into this binary, best first. CPU is always last and is
/// present whenever any `ai-*` feature is on (every GPU feature implies it).
pub fn compiled_backends() -> Vec<Backend> {
    [
        (cfg!(feature = "ai-metal"), Backend::Metal),
        (cfg!(feature = "ai-cuda"), Backend::Cuda),
        (cfg!(feature = "ai-rocm"), Backend::Rocm),
        (cfg!(feature = "ai-vulkan"), Backend::Vulkan),
        (cfg!(feature = "ai-cpu"), Backend::Cpu),
    ]
    .into_iter()
    .filter_map(|(compiled, backend)| compiled.then_some(backend))
    .collect()
}

/// The machine's suggested setup, sent to the UI with the hardware profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendRecommendation {
    /// Backend that will be used: the best one this build has for this machine.
    pub backend: Backend,
    /// Best backend for this hardware if every feature were compiled in.
    pub ideal_backend: Backend,
    /// Backends this binary was compiled with.
    pub compiled_backends: Vec<Backend>,
    /// Index into `HardwareProfile::gpus` of the GPU that will be used, if any.
    pub gpu_index: Option<usize>,
    /// Largest model file (bytes) that runs entirely on the accelerator
    /// (0 on CPU). Models up to this size run at full GPU speed.
    pub max_gpu_resident_model_bytes: u64,
    /// Largest model file (bytes) we recommend at all on this machine. Above
    /// `max_gpu_resident_model_bytes` the extra layers run on the CPU (slower).
    pub max_model_bytes: u64,
    /// Suggested CPU threads for generation.
    pub threads: u32,
    /// One-sentence explanation for the UI.
    pub reason: String,
    /// Set when `ideal_backend` is not compiled in: how to get it.
    pub rebuild_hint: Option<String>,
}

/// Backends that suit a GPU, best first. AMD prefers ROCm on Linux (fastest
/// there) and Vulkan elsewhere (no extra runtime to install on Windows).
fn preferred_backends_for(vendor: GpuVendor, os: &str) -> Vec<Backend> {
    match vendor {
        GpuVendor::Apple => vec![Backend::Metal],
        GpuVendor::Nvidia => vec![Backend::Cuda, Backend::Vulkan],
        GpuVendor::Amd if os == "linux" => vec![Backend::Rocm, Backend::Vulkan],
        GpuVendor::Amd => vec![Backend::Vulkan, Backend::Rocm],
        GpuVendor::Intel | GpuVendor::Qualcomm | GpuVendor::Other => vec![Backend::Vulkan],
    }
}

/// Share of system RAM a model may take on CPU: the OS, the webview and other
/// apps keep the other half.
fn cpu_model_budget(total_memory: u64) -> u64 {
    total_memory / 2
}

/// Model bytes that fit fully on a discrete GPU: keep 15% of VRAM plus 512 MiB
/// for the KV cache, compute buffers and the desktop compositor.
pub fn gpu_resident_budget(vram_bytes: u64) -> u64 {
    (vram_bytes / 100 * 85).saturating_sub(512 * MIB)
}

/// Model bytes that fit on a unified-memory GPU (Apple Silicon). Metal lets a
/// process use roughly 2/3 to 3/4 of RAM; we stay at 60% to leave room for
/// the context and the rest of the system.
fn unified_budget(total_memory: u64) -> u64 {
    total_memory / 100 * 60
}

/// Generation threads: llama.cpp is fastest with one thread per physical core.
/// We do not read the physical core count portably, so we assume 2-way SMT on
/// machines with 4+ logical cores, and keep at least one thread.
pub fn recommended_threads(logical_cores: usize) -> u32 {
    let physical = if logical_cores >= 4 {
        logical_cores / 2
    } else {
        logical_cores
    };
    u32::try_from(physical.max(1)).unwrap_or(u32::MAX)
}

/// Picks the backend and model size limits for `profile`, using only the
/// backends in `compiled`.
pub fn recommend(profile: &HardwareProfile, compiled: &[Backend]) -> BackendRecommendation {
    // Unknown RAM: assume 8 GiB, a conservative laptop baseline.
    let total_memory = profile.total_memory_bytes.unwrap_or(8 * GIB);
    let threads = recommended_threads(profile.cpu.logical_cores);
    let cpu_budget = cpu_model_budget(total_memory);

    // Rank GPUs: discrete with the most VRAM first, then unified ones.
    let mut ranked: Vec<(usize, u64)> = profile
        .gpus
        .iter()
        .enumerate()
        .map(|(index, gpu)| {
            let usable = if gpu.unified_memory {
                if gpu.vendor == GpuVendor::Apple {
                    unified_budget(total_memory)
                } else {
                    0 // integrated non-Apple GPUs: rarely faster than the CPU
                }
            } else {
                gpu.dedicated_memory_bytes.map_or(0, gpu_resident_budget)
            };
            (index, usable)
        })
        .filter(|&(_, usable)| usable >= 512 * MIB)
        .collect();
    ranked.sort_by_key(|&(_, usable)| std::cmp::Reverse(usable));

    let ideal = ranked.first().map(|&(index, usable)| {
        let vendor = profile.gpus[index].vendor;
        (
            index,
            usable,
            preferred_backends_for(vendor, &profile.os)[0],
        )
    });

    // First GPU (best first) that has a compiled backend wins.
    let chosen = ranked.iter().find_map(|&(index, usable)| {
        let vendor = profile.gpus[index].vendor;
        preferred_backends_for(vendor, &profile.os)
            .into_iter()
            .find(|backend| compiled.contains(backend))
            .map(|backend| (index, usable, backend))
    });

    let ideal_backend = ideal.map_or(Backend::Cpu, |(_, _, backend)| backend);
    let rebuild_hint = (ideal_backend.is_gpu() && !compiled.contains(&ideal_backend)).then(|| {
        format!(
            "this build cannot use the {:?} backend; rebuild with `--features {}` (needs {})",
            ideal_backend,
            ideal_backend.cargo_feature(),
            ideal_backend.build_requirement()
        )
    });

    match chosen {
        Some((index, gpu_budget, backend)) => {
            let gpu = &profile.gpus[index];
            let max_model_bytes = if gpu.unified_memory {
                gpu_budget
            } else {
                // Partial offload: what does not fit in VRAM runs from RAM.
                gpu_budget.max(cpu_budget)
            };
            BackendRecommendation {
                backend,
                ideal_backend,
                compiled_backends: compiled.to_vec(),
                gpu_index: Some(index),
                max_gpu_resident_model_bytes: gpu_budget,
                max_model_bytes,
                threads,
                reason: format!(
                    "{} with {:?}: models up to {:.1} GB run fully on the GPU",
                    gpu.name,
                    backend,
                    gpu_budget as f64 / 1e9
                ),
                rebuild_hint,
            }
        }
        None => BackendRecommendation {
            backend: Backend::Cpu,
            ideal_backend,
            compiled_backends: compiled.to_vec(),
            gpu_index: None,
            max_gpu_resident_model_bytes: 0,
            max_model_bytes: cpu_budget,
            threads,
            reason: if ideal.is_some() {
                "a usable GPU was found but this build has no backend for it; running on the CPU"
                    .to_string()
            } else {
                "no usable GPU found; running on the CPU".to_string()
            },
            rebuild_hint,
        },
    }
}

/// How many transformer layers to put on the GPU. llama.cpp counts the
/// repeating blocks plus one output layer, so "everything" is `block_count + 1`.
/// When the model does not fit, offload the share of layers that does.
pub fn plan_gpu_layers(model_bytes: u64, block_count: u32, gpu_budget_bytes: u64) -> u32 {
    let all_layers = block_count + 1;
    if model_bytes == 0 || gpu_budget_bytes >= model_bytes {
        return all_layers;
    }
    let share = gpu_budget_bytes as f64 / model_bytes as f64;
    // Floor: a layer that half fits would overflow VRAM.
    (f64::from(all_layers) * share).floor() as u32
}

/// Context length (tokens) to allocate: as long as memory allows, capped by
/// what the model was trained on and by `cap` (long contexts slow down
/// prompt processing and are rarely needed for chat). Rounded down to a
/// multiple of 256, never below 512.
pub fn plan_context_size(
    kv_bytes_per_token: u64,
    free_bytes_for_kv: u64,
    n_ctx_train: u32,
    cap: u32,
) -> u32 {
    let by_memory = free_bytes_for_kv
        .checked_div(kv_bytes_per_token)
        .unwrap_or(u64::from(cap));
    let limit = u64::from(cap)
        .min(u64::from(n_ctx_train.max(512)))
        .min(by_memory);
    let rounded = (limit / 256) * 256;
    u32::try_from(rounded.max(512)).unwrap_or(cap)
}

/// Bytes of KV cache per token with f16 keys and values:
/// 2 (K and V) * layers * embedding width of the KV heads * 2 bytes.
pub fn kv_bytes_per_token(n_layer: u32, n_embd: u32, n_head: u32, n_head_kv: u32) -> u64 {
    let n_embd_kv = if n_head == 0 {
        u64::from(n_embd)
    } else {
        u64::from(n_embd) * u64::from(n_head_kv) / u64::from(n_head)
    };
    2 * u64::from(n_layer) * n_embd_kv * 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_local::hardware::{CpuInfo, GpuInfo};

    fn profile(os: &str, ram_gib: u64, gpus: Vec<GpuInfo>) -> HardwareProfile {
        HardwareProfile {
            os: os.into(),
            arch: "x86_64".into(),
            total_memory_bytes: Some(ram_gib * GIB),
            cpu: CpuInfo {
                brand: None,
                logical_cores: 12,
                features: vec!["avx2".into()],
            },
            gpus,
        }
    }

    fn discrete(vendor: GpuVendor, vram_gib: u64) -> GpuInfo {
        GpuInfo {
            name: format!("{vendor:?} test GPU"),
            vendor,
            pci_vendor_id: None,
            dedicated_memory_bytes: Some(vram_gib * GIB),
            unified_memory: false,
        }
    }

    #[test]
    fn nvidia_on_cpu_only_build_falls_back_with_hint() {
        let p = profile("windows", 16, vec![discrete(GpuVendor::Nvidia, 4)]);
        let r = recommend(&p, &[Backend::Cpu]);
        assert_eq!(r.backend, Backend::Cpu);
        assert_eq!(r.ideal_backend, Backend::Cuda);
        assert_eq!(r.max_model_bytes, 8 * GIB);
        assert!(r.rebuild_hint.unwrap().contains("ai-cuda"));
        assert_eq!(r.threads, 6);
    }

    #[test]
    fn nvidia_uses_vulkan_when_cuda_is_not_compiled() {
        let p = profile("windows", 16, vec![discrete(GpuVendor::Nvidia, 4)]);
        let r = recommend(&p, &[Backend::Vulkan, Backend::Cpu]);
        assert_eq!(r.backend, Backend::Vulkan);
        assert_eq!(r.gpu_index, Some(0));
        // 4 GiB * 85% - 512 MiB
        assert_eq!(r.max_gpu_resident_model_bytes, gpu_resident_budget(4 * GIB));
        assert!(r.max_gpu_resident_model_bytes > 2900 * MIB);
        assert!(r.rebuild_hint.is_some(), "CUDA is still the better choice");
    }

    #[test]
    fn amd_prefers_rocm_on_linux_and_vulkan_on_windows() {
        let gpu = || vec![discrete(GpuVendor::Amd, 16)];
        let all = [Backend::Rocm, Backend::Vulkan, Backend::Cpu];
        assert_eq!(
            recommend(&profile("linux", 32, gpu()), &all).backend,
            Backend::Rocm
        );
        assert_eq!(
            recommend(&profile("windows", 32, gpu()), &all).backend,
            Backend::Vulkan
        );
    }

    #[test]
    fn apple_silicon_uses_metal_with_unified_memory() {
        let apple = GpuInfo {
            name: "Apple GPU".into(),
            vendor: GpuVendor::Apple,
            pci_vendor_id: None,
            dedicated_memory_bytes: None,
            unified_memory: true,
        };
        let r = recommend(
            &profile("macos", 16, vec![apple]),
            &[Backend::Metal, Backend::Cpu],
        );
        assert_eq!(r.backend, Backend::Metal);
        assert_eq!(r.max_model_bytes, r.max_gpu_resident_model_bytes);
        assert!(r.rebuild_hint.is_none());
    }

    #[test]
    fn picks_the_gpu_with_most_vram() {
        let p = profile(
            "linux",
            64,
            vec![
                discrete(GpuVendor::Intel, 1),
                discrete(GpuVendor::Nvidia, 24),
            ],
        );
        let r = recommend(&p, &[Backend::Cuda, Backend::Vulkan, Backend::Cpu]);
        assert_eq!(r.gpu_index, Some(1));
        assert_eq!(r.backend, Backend::Cuda);
    }

    #[test]
    fn integrated_non_apple_gpu_is_ignored() {
        let igpu = GpuInfo {
            name: "Intel UHD".into(),
            vendor: GpuVendor::Intel,
            pci_vendor_id: Some(0x8086),
            dedicated_memory_bytes: None,
            unified_memory: true,
        };
        let r = recommend(
            &profile("windows", 8, vec![igpu]),
            &[Backend::Vulkan, Backend::Cpu],
        );
        assert_eq!(r.backend, Backend::Cpu);
        assert!(r.rebuild_hint.is_none());
    }

    #[test]
    fn unknown_ram_assumes_8_gib() {
        let mut p = profile("linux", 0, vec![]);
        p.total_memory_bytes = None;
        assert_eq!(recommend(&p, &[Backend::Cpu]).max_model_bytes, 4 * GIB);
    }

    #[test]
    fn gpu_layers_offload_all_or_a_share() {
        assert_eq!(plan_gpu_layers(GIB, 24, 3 * GIB), 25);
        assert_eq!(plan_gpu_layers(4 * GIB, 31, 2 * GIB), 16);
        assert_eq!(plan_gpu_layers(4 * GIB, 31, 0), 0);
    }

    #[test]
    fn context_size_respects_memory_training_and_cap() {
        // 12 KiB per token, 1 GiB free => ~87k tokens by memory; cap wins.
        assert_eq!(plan_context_size(12 * 1024, GIB, 32_768, 8192), 8192);
        // Trained on 2048 only.
        assert_eq!(plan_context_size(12 * 1024, GIB, 2048, 8192), 2048);
        // Little memory: 3 MiB / 12 KiB = 256 tokens => floor of 512.
        assert_eq!(plan_context_size(12 * 1024, 3 * MIB, 32_768, 8192), 512);
        // 40 MiB / 12 KiB = 3413 => rounded down to 3328.
        assert_eq!(plan_context_size(12 * 1024, 40 * MIB, 32_768, 8192), 3328);
    }

    #[test]
    fn kv_cache_size_formula() {
        // Qwen2.5-0.5B: 24 layers, 896 embd, 14 heads, 2 KV heads.
        assert_eq!(kv_bytes_per_token(24, 896, 14, 2), 2 * 24 * 128 * 2);
    }

    #[test]
    fn threads_from_logical_cores() {
        assert_eq!(recommended_threads(12), 6);
        assert_eq!(recommended_threads(2), 2);
        assert_eq!(recommended_threads(0), 1);
    }
}
