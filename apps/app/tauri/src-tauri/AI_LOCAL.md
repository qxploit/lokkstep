# On-device AI (`src/ai_local`)

Runs GGUF chat models on the user's own device, on its GPU when there is one,
with no server involved. Models are downloaded only when the user asks.

## Engine choice: llama.cpp through `llama-cpp-2`

|                                    | `llama-cpp-2` 0.1.161 (llama.cpp)                                                                 | `candle` 0.11                                                                       | `ort` 2.0 rc (ONNX Runtime)                                                                                            |
| ---------------------------------- | ------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| Model format                       | GGUF, every architecture llama.cpp supports                                                       | safetensors, plus GGUF only for the architectures candle-transformers re-implements | ONNX only (no GGUF)                                                                                                    |
| GPU backends (cargo features)      | `metal`, `cuda`, `vulkan`, `rocm` (+ `opencl`, `webgpu`)                                          | `cuda`, `metal` (no Vulkan, no ROCm)                                                | execution providers `cuda`, `tensorrt`, `coreml`, `directml`, `rocm`, `migraphx`, `openvino`, `nnapi`, `qnn`, `webgpu` |
| AMD / Intel GPUs on Windows        | Vulkan                                                                                            | no                                                                                  | DirectML                                                                                                               |
| Chat template, tokenizer, sampling | built in (read from the GGUF)                                                                     | write per model                                                                     | write yourself                                                                                                         |
| Mobile                             | Android (NDK; CPU or Vulkan), iOS (Metal)                                                         | not evaluated                                                                       | Android NNAPI/QNN, iOS CoreML                                                                                          |
| Build                              | compiles llama.cpp with CMake + a C++ compiler; GPU features need that vendor's SDK at build time | pure Rust (+ CUDA kernels)                                                          | downloads prebuilt runtime binaries by default                                                                         |
| License                            | MIT OR Apache-2.0 (llama.cpp: MIT)                                                                | MIT OR Apache-2.0                                                                   | MIT OR Apache-2.0 (runtime: MIT)                                                                                       |

Why llama.cpp:

- **Format**: GGUF is the format small quantized chat models are published in.
  ONNX chat models are rare and much larger; candle needs model code per
  architecture.
- **Coverage**: one engine covers Apple (Metal), NVIDIA (CUDA, or Vulkan without
  the toolkit), AMD (ROCm on Linux, Vulkan anywhere) and Intel/other GPUs
  (Vulkan), with a tuned CPU path (AVX2/AVX-512/NEON) as the fallback.
- **Batteries included**: chat templates, tokenizer, samplers, partial GPU
  offload and device listing come with it.
- **Mobile later**: the same crate builds for Android and iOS.

Trade-off: GPU builds need the vendor SDK on the build machine (CUDA toolkit,
Vulkan SDK, ROCm). Shipping one binary per backend, or llama.cpp's
`dynamic-backends` feature (backends as loadable libraries picked at runtime),
is a packaging decision for later.

`ort` stays the better fit for non-LLM models (embeddings, vision, speech) if
we need them; it can sit next to this module.

## Cargo features (crate `lokkstep-desktop`)

| Feature            | Maps to              | Build needs                                     | Runs on                 |
| ------------------ | -------------------- | ----------------------------------------------- | ----------------------- |
| `ai-cpu` (default) | `llama-cpp-2`        | CMake, C++ compiler (MSVC on Windows), libclang | every CPU               |
| `ai-metal`         | `llama-cpp-2/metal`  | Xcode tools (macOS/iOS only)                    | Apple GPUs              |
| `ai-cuda`          | `llama-cpp-2/cuda`   | CUDA toolkit (`nvcc`)                           | NVIDIA GPUs             |
| `ai-vulkan`        | `llama-cpp-2/vulkan` | Vulkan SDK (`VULKAN_SDK`, `glslc`)              | NVIDIA, AMD, Intel GPUs |
| `ai-rocm`          | `llama-cpp-2/rocm`   | ROCm / HIP SDK                                  | AMD GPUs                |

Every GPU feature includes `ai-cpu`, so a GPU build still runs on the CPU when
the GPU is missing. `--no-default-features` builds the shell without any engine
(commands then fail with `engine_not_built`). Impossible combinations fail at
compile time (`ai-metal` off Apple, `ai-cuda` on Apple, `ai-rocm` on
Apple/Android).

CPU instruction sets: on x86_64, `llama-cpp-sys-2` builds llama.cpp with
`GGML_NATIVE=OFF`, and ggml's CMake then turns SSE4.2, AVX, AVX2, BMI2, FMA
and F16C on by default (AVX-512 off). A default build therefore needs an AVX2
CPU (2013 or newer) and does not use AVX-512. Building with
`RUSTFLAGS="-C target-cpu=native"` tunes for the build machine only; the
`dynamic-backends` feature of `llama-cpp-2` (CPU variants picked at runtime)
is the route for one installer that fits every CPU. Not wired up yet.

Examples: `cargo build -p lokkstep-desktop` (CPU),
`cargo build -p lokkstep-desktop --features ai-vulkan`.

## How a backend is chosen

1. **Compile time**: the features above decide which backends exist.
2. **Hardware detection** (`hardware.rs`): GPUs with vendor and dedicated
   memory (Windows DXGI, macOS sysctl, Linux sysfs + nvidia-smi), RAM, CPU name
   and SIMD features.
3. **Recommendation** (`backend.rs`): the GPU with the most usable memory, then
   the best compiled backend for its vendor (Apple: Metal; NVIDIA: CUDA then
   Vulkan; AMD: ROCm then Vulkan on Linux, Vulkan then ROCm elsewhere;
   Intel/other: Vulkan), else CPU. When the build lacks the ideal backend,
   `rebuildHint` says which feature to build with.
4. **Load time**: llama.cpp lists its real devices; layers that fit in 90% of
   the free VRAM go to the GPU, the rest stays on the CPU. No device: an
   explicit `backend` fails with `backend_unavailable`, the recommended one
   falls back to the CPU with a `note`.

Memory limits: a discrete GPU holds models up to 85% of VRAM minus 512 MiB
(`maxGpuResidentModelBytes`); with partial offload or on the CPU up to half
the RAM (`maxModelBytes`); Apple Silicon up to 60% of unified memory.
Context length: as long as the memory left after the weights allows, capped at
8192 tokens and the model's training length. Threads: one per physical core
(logical cores / 2 when 4 or more).

## Model catalog

`src/ai_local/catalog.json`, compiled into the app. Each entry is pinned to a
repository commit and carries its exact size and SHA-256. Only Apache-2.0 and
MIT models:

| id                               | size    | license    |
| -------------------------------- | ------- | ---------- |
| `qwen2.5-0.5b-instruct-q4_k_m`   | 491 MB  | Apache-2.0 |
| `qwen3-0.6b-q8_0`                | 639 MB  | Apache-2.0 |
| `smollm2-1.7b-instruct-q4_k_m`   | 1.06 GB | Apache-2.0 |
| `qwen2.5-1.5b-instruct-q4_k_m`   | 1.12 GB | Apache-2.0 |
| `granite-3.3-2b-instruct-q4_k_m` | 1.55 GB | Apache-2.0 |
| `phi-3-mini-4k-instruct-q4`      | 2.39 GB | MIT        |
| `qwen3-4b-q4_k_m`                | 2.50 GB | Apache-2.0 |
| `qwen3-8b-q4_k_m`                | 5.03 GB | Apache-2.0 |

Files go to `<app data dir>/models` (Windows:
`%APPDATA%\com.lokkstep.app\models`). A download writes `<file>.part`,
resumes it with an HTTP `Range` request, checks the SHA-256 and only then
renames it to `<file>`. A wrong checksum deletes the partial file.

Qwen3 models may answer with a `<think>...</think>` block first; the UI can
fold it.

## Contract for the TypeScript app

All commands are allowed for the `main` window through the `ai-local`
permission set (`permissions/ai-local.toml`, `capabilities/default.json`).
Arguments are camelCase. Errors reject with `{ code: string, message: string }`.

```ts
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Backend = "cpu" | "metal" | "cuda" | "vulkan" | "rocm";

// Commands
invoke<HardwareReport>("ai_local_hardware");
invoke<ModelEntry[]>("ai_local_models");
invoke<ModelEntry>("ai_local_download_model", { modelId });   // resolves when verified
invoke<boolean>("ai_local_delete_model", { modelId });        // unloads it first if loaded
invoke<LoadedModelInfo>("ai_local_load_model", { modelId, backend?: Backend, contextSize?: number });
invoke<void>("ai_local_unload_model");
invoke<string>("ai_local_chat", { messages: ChatMessage[], options?: ChatOptions }); // request id
invoke<boolean>("ai_local_cancel", { requestId });            // chat id, or `download:${modelId}`

// Events (payloads below)
listen<TokenEvent>("ai-local://token", ...);
listen<DoneEvent>("ai-local://done", ...);
listen<ErrorEvent>("ai-local://error", ...);
listen<DownloadProgress>("ai-local://download-progress", ...);

interface HardwareReport {
  profile: {
    os: string; arch: string; totalMemoryBytes: number | null;
    cpu: { brand: string | null; logicalCores: number; features: string[] };
    gpus: { name: string; vendor: "nvidia" | "amd" | "intel" | "apple" | "qualcomm" | "other";
            pciVendorId: number | null; dedicatedMemoryBytes: number | null; unifiedMemory: boolean }[];
  };
  recommendation: {
    backend: Backend; idealBackend: Backend; compiledBackends: Backend[];
    gpuIndex: number | null; maxGpuResidentModelBytes: number; maxModelBytes: number;
    threads: number; reason: string; rebuildHint: string | null;
  };
}

interface ModelEntry {
  id: string; name: string; description: string; parameters: string; quantization: string;
  license: string; repo: string; revision: string; file: string; sizeBytes: number;
  sha256: string; minMemoryBytes: number; contextLength: number;
  installed: boolean; downloadedBytes: number; downloading: boolean; loaded: boolean;
  fit: "gpu" | "cpu" | "too_large";
}

interface LoadedModelInfo {
  modelId: string; backend: Backend; device: string | null; gpuLayers: number; totalLayers: number;
  contextSize: number; threads: number; chatTemplate: "model" | "chatml"; loadMs: number; note: string | null;
}

interface ChatMessage { role: "system" | "user" | "assistant"; content: string }
interface ChatOptions { maxTokens?: number; temperature?: number; topP?: number; topK?: number; minP?: number; seed?: number }

interface TokenEvent { requestId: string; text: string; index: number }
interface DoneEvent {
  requestId: string; finishReason: "stop" | "length" | "cancelled";
  promptTokens: number; completionTokens: number; promptMs: number; tokensPerSecond: number; totalMs: number;
}
interface ErrorEvent { requestId: string; code: string; message: string }
interface DownloadProgress { modelId: string; downloadedBytes: number; totalBytes: number; phase: "downloading" | "verifying" | "done" }
```

Every chat request ends with exactly one `done` or `error` event carrying its
`requestId`. Requests run one at a time in order. Loading another model
cancels running chats. Start listening before calling `ai_local_chat` so the
first tokens are not missed, and filter events by `requestId`.

Error codes: `engine_not_built`, `backend_unavailable`, `unknown_model`,
`model_not_downloaded`, `download_in_progress`, `checksum_mismatch`,
`download_cancelled`, `download_failed`, `no_model_loaded`, `engine_error`,
`invalid_request`, `io_error`.

Defaults: `maxTokens` 1024, `temperature` 0.8 (0 = greedy), `topK` 40,
`topP` 0.95, `minP` 0.05, random seed. The prompt is built with the chat
template stored in the GGUF (ChatML when the file has none).

## Tests

- `cargo test -p lokkstep-desktop`: detection parsing, backend selection,
  memory planning, catalog validation, SHA-256, resumed download against a
  local HTTP server, checksum mismatch, cancellation, UTF-8 streaming.
- Real generation (ignored by default):
  `LOKKSTEP_TEST_GGUF=<path to .gguf> cargo test -p lokkstep-desktop --release --test ai_local_generation -- --ignored --nocapture`

## Building the Vulkan backend on Windows

Verified on 2026-12-08 (GTX 1650 4 GB, Vulkan SDK 1.4.363 in `E:\Tools\VulkanSDK`).

The default Visual Studio CMake generator fails while building llama.cpp's
Vulkan shader generator: its nested build folders exceed the Windows 260
character path limit, even with a short `CARGO_TARGET_DIR`. Build with Ninja
from an MSVC developer environment instead:

```bat
call "<VS Build Tools>\VC\Auxiliary\Build\vcvars64.bat"
set CMAKE_GENERATOR=Ninja
set CARGO_TARGET_DIR=E:\lkt
set VULKAN_SDK=<Vulkan SDK folder>
cargo build -p lokkstep-desktop --release --features ai-vulkan
```

Measured with Qwen2.5 0.5B Q4_K_M (25 layers offloaded): 43.7 tokens/s on
Vulkan versus 64.6 tokens/s on the CPU (i5-11400F with AVX-512). For such a
small model the CPU wins; the GPU is expected to pay off with larger models
that do not fit the CPU's cache, which is still to be measured.
