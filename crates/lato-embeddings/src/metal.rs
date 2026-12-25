//! Apple Silicon Metal backend detection with guaranteed CPU fallback.

use serde::{Deserialize, Serialize};

/// Compute device selected for local embedding inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    /// Apple Silicon Metal GPU backend (enabled with `--features metal`).
    Metal,
    /// Portable CPU fallback.
    Cpu,
}

/// Honest report of runtime backend selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendStatus {
    /// Selected compute backend.
    pub selected: ComputeBackend,
    /// Whether this binary was compiled with `--features metal`.
    pub metal_compiled_in: bool,
    /// Whether a Metal GPU fallback occurred.
    pub fell_back_to_cpu: bool,
    /// Human-readable reason explaining selection.
    pub reason: String,
}

/// Select the compute backend, falling back cleanly to CPU when Metal is unavailable.
pub fn select_backend(prefer_metal: bool) -> BackendStatus {
    if !prefer_metal {
        return BackendStatus {
            selected: ComputeBackend::Cpu,
            metal_compiled_in: cfg!(feature = "metal"),
            fell_back_to_cpu: false,
            reason: "CPU backend explicitly requested".into(),
        };
    }

    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    {
        // Note: runtime Metal device initialization runs when Candle model weights are loaded.
        BackendStatus {
            selected: ComputeBackend::Metal,
            metal_compiled_in: true,
            fell_back_to_cpu: false,
            reason:
                "Apple Silicon Metal feature enabled; will fall back to CPU if device init fails"
                    .into(),
        }
    }

    #[cfg(not(all(feature = "metal", target_os = "macos", target_arch = "aarch64")))]
    {
        BackendStatus {
            selected: ComputeBackend::Cpu,
            metal_compiled_in: cfg!(feature = "metal"),
            fell_back_to_cpu: true,
            reason: "binary built without Metal acceleration or non-Apple-Silicon target; using CPU fallback".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_cpu_fallback_honestly_without_metal_feature() {
        let status = select_backend(true);
        if !cfg!(feature = "metal") {
            assert_eq!(status.selected, ComputeBackend::Cpu);
            assert!(status.fell_back_to_cpu);
        }
        let cpu = select_backend(false);
        assert_eq!(cpu.selected, ComputeBackend::Cpu);
        assert!(!cpu.fell_back_to_cpu);
    }
}
