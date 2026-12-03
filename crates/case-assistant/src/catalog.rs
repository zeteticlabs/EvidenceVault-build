//! The pinned model files and the tier this computer gets.

use serde::Serialize;

/// One downloadable model file, pinned to a Hugging Face commit and a SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    /// Exact file size in bytes.
    pub size: u64,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: &'static str,
    /// Least total memory (GiB) at which it is offered.
    pub min_memory_gib: f64,
    /// Total memory (GiB) from which it is the recommended choice.
    pub recommended_from_gib: f64,
    /// Context window to run it with, in tokens.
    pub context: u32,
    /// Tokens of case items to send with each question (by the 4-characters-per-token
    /// estimate). Gemma reads each digit as its own token, so this sits well under the
    /// spec's 3,500 / 6,000: at 3,500 every test prompt overflowed the 8,192 context.
    pub evidence_tokens: usize,
}

impl ModelSpec {
    /// The file name the model is stored under in the models folder.
    pub fn file_name(&self) -> String {
        format!("{}.gguf", self.id)
    }
}

/// Every model the app knows, smallest first. Both are Apache-2.0 and ungated.
pub const CATALOG: [ModelSpec; 2] = [
    ModelSpec {
        id: "gemma4-e4b",
        name: "Standard (Gemma 4 E4B)",
        url: "https://huggingface.co/google/gemma-4-E4B-it-qat-q4_0-gguf/resolve/4b4a2c1d584be7264f87aac328a1bc739ce81b6c/gemma-4-E4B_q4_0-it.gguf",
        size: 5_154_941_280,
        sha256: "676c35070db6dbe52f93e9c864ee0fba4eddea94b9c875d9cb10daff453fbaee",
        min_memory_gib: 15.0,
        recommended_from_gib: 15.0,
        context: 8192,
        evidence_tokens: 2100,
    },
    ModelSpec {
        id: "gemma4-12b",
        name: "Larger (Gemma 4 12B)",
        url: "https://huggingface.co/google/gemma-4-12B-it-qat-q4_0-gguf/resolve/29d097773436b69ff9feafd636ab4cf873786537/gemma-4-12b-it-qat-q4_0.gguf",
        size: 6_975_879_296,
        sha256: "93567e57a8fe10b23569b9d9ec38cd005deedf71e29477c421a4b83f418a538b",
        min_memory_gib: 30.0,
        recommended_from_gib: 30.0,
        context: 16384,
        evidence_tokens: 4200,
    },
];

/// The catalog entry with this id.
pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|s| s.id == id)
}

/// The catalog entry whose file has this SHA-256 (case-insensitive hex).
pub fn spec_by_sha256(sha256: &str) -> Option<&'static ModelSpec> {
    CATALOG
        .iter()
        .find(|s| s.sha256.eq_ignore_ascii_case(sha256.trim()))
}

/// How this computer can run the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Runtime {
    /// This build has no model runtime (e.g. an Intel Mac).
    None,
    /// On the graphics chip (Metal on Macs with Apple silicon).
    Gpu,
    /// On the processor only (Windows for now): slower answers, smaller evidence budget.
    CpuOnly,
    /// The build has a processor runtime, but this computer's processor lacks the instructions
    /// it needs (AVX2 and FMA; budget Celeron and Pentium Silver chips, PCs from before 2013).
    ProcessorTooOld,
}

/// Evidence budget (tokens) per question when the model runs on the processor only: reading
/// the prompt is what takes longest there.
pub const CPU_EVIDENCE_TOKENS: usize = 2000;

/// Shown when the model runs on the processor only.
pub const CPU_SLOW_NOTE: &str = "On this computer the assistant runs on the processor, not the \
     graphics chip, so each answer can take a minute or two. You can keep working while it \
     writes.";

/// What this computer is offered.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TierChoice {
    /// Id of the model to suggest, `None` when the assistant cannot run here.
    pub recommended: Option<&'static str>,
    /// Models she may choose from (recommended first). Empty when none can run.
    pub offered: Vec<&'static ModelSpec>,
    /// Plain-words reason when nothing is offered.
    pub unavailable_reason: Option<String>,
    /// Plain-words warning that answers are slow here (processor only), when offered.
    pub slow_note: Option<String>,
    /// Upper limit on evidence tokens per question on this computer, below the model's own.
    pub evidence_tokens_cap: Option<usize>,
}

impl TierChoice {
    /// The evidence budget for `spec` on this computer.
    pub fn evidence_tokens(&self, spec: &ModelSpec) -> usize {
        self.evidence_tokens_cap
            .map_or(spec.evidence_tokens, |cap| cap.min(spec.evidence_tokens))
    }
}

/// The tier for a computer with `total_gib` of memory and this `runtime`.
///
/// - no runtime, or under 15 GiB: nothing (with a plain reason);
/// - processor only (15 GiB or more): the standard model, with a smaller evidence budget and
///   a plain warning that answers take a minute or two;
/// - graphics chip, 15 to 30 GiB: the standard model only;
/// - graphics chip, 30 GiB or more: the larger model recommended, the standard one also offered.
pub fn tier_for(total_gib: f64, runtime: Runtime) -> TierChoice {
    let none = |reason: String| TierChoice {
        recommended: None,
        offered: Vec::new(),
        unavailable_reason: Some(reason),
        slow_note: None,
        evidence_tokens_cap: None,
    };
    if runtime == Runtime::None {
        return none(
            "The assistant is not available on this computer yet. For now it needs a Mac with \
             Apple silicon (M1 or newer) or a 64-bit Windows PC."
                .into(),
        );
    }
    if runtime == Runtime::ProcessorTooOld {
        return none(
            "This computer's processor is too old for the assistant. Everything else in the \
             app works as usual."
                .into(),
        );
    }
    let standard = &CATALOG[0];
    let larger = &CATALOG[1];
    if !total_gib.is_finite() || total_gib < standard.min_memory_gib {
        return none(format!(
            "The assistant needs a computer with at least 16 GB of memory. This computer has {} \
             GB, so the assistant would be too slow or could stop the app.",
            total_gib.max(0.0).round()
        ));
    }
    let gpu = |recommended: &'static ModelSpec, offered: Vec<&'static ModelSpec>| TierChoice {
        recommended: Some(recommended.id),
        offered,
        unavailable_reason: None,
        slow_note: None,
        evidence_tokens_cap: None,
    };
    match runtime {
        Runtime::CpuOnly => TierChoice {
            recommended: Some(standard.id),
            offered: vec![standard],
            unavailable_reason: None,
            slow_note: Some(CPU_SLOW_NOTE.to_string()),
            evidence_tokens_cap: Some(CPU_EVIDENCE_TOKENS),
        },
        _ if total_gib >= larger.recommended_from_gib => gpu(larger, vec![larger, standard]),
        _ => gpu(standard, vec![standard]),
    }
}

/// True on a Mac with Apple silicon.
pub fn is_apple_silicon() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

/// Installed memory in bytes, when it can be read (macOS and Windows).
pub fn total_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()?.trim().parse().ok()
    }
    #[cfg(windows)]
    {
        // Installed memory, like the Mac's hw.memsize and what the PC's box says. The usable
        // total (GlobalMemoryStatusEx) leaves out memory set aside for built-in graphics, so a
        // 16 GB laptop can read as 14 GB there.
        use windows_sys::Win32::System::SystemInformation::{
            GetPhysicallyInstalledSystemMemory, GlobalMemoryStatusEx, MEMORYSTATUSEX,
        };
        let mut kib: u64 = 0;
        // SAFETY: `kib` is a valid, writable u64, as the API asks.
        if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0 {
            return kib.checked_mul(1024);
        }
        let mut status = MEMORYSTATUSEX {
            dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
            dwMemoryLoad: 0,
            ullTotalPhys: 0,
            ullAvailPhys: 0,
            ullTotalPageFile: 0,
            ullAvailPageFile: 0,
            ullTotalVirtual: 0,
            ullAvailVirtual: 0,
            ullAvailExtendedVirtual: 0,
        };
        // SAFETY: `status` is a valid, writable MEMORYSTATUSEX with dwLength set, as the API asks.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

/// [`total_memory_bytes`] in GiB (0 when unknown).
pub fn total_memory_gib() -> f64 {
    total_memory_bytes().map_or(0.0, |b| b as f64 / (1024.0 * 1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers() {
        let t = tier_for(64.0, Runtime::ProcessorTooOld);
        assert!(t.offered.is_empty() && t.recommended.is_none());
        assert!(
            t.unavailable_reason
                .as_deref()
                .is_some_and(|r| r.contains("too old"))
        );
        let t = tier_for(64.0, Runtime::None);
        assert!(t.offered.is_empty() && t.recommended.is_none());
        assert!(t.unavailable_reason.is_some());

        let t = tier_for(8.0, Runtime::Gpu);
        assert!(t.offered.is_empty());
        assert!(
            t.unavailable_reason
                .as_deref()
                .is_some_and(|r| r.contains("8 GB"))
        );
        assert!(tier_for(14.5, Runtime::CpuOnly).offered.is_empty());

        let t = tier_for(16.0, Runtime::Gpu);
        assert_eq!(t.recommended, Some("gemma4-e4b"));
        assert_eq!(t.offered.len(), 1);
        assert!(t.slow_note.is_none());
        assert_eq!(t.evidence_tokens(&CATALOG[0]), CATALOG[0].evidence_tokens);

        let t = tier_for(24.0, Runtime::Gpu);
        assert_eq!(t.recommended, Some("gemma4-e4b"));
        assert!(t.offered.iter().all(|s| s.id != "gemma4-12b"));

        let t = tier_for(32.0, Runtime::Gpu);
        assert_eq!(t.recommended, Some("gemma4-12b"));
        assert_eq!(
            t.offered.iter().map(|s| s.id).collect::<Vec<_>>(),
            ["gemma4-12b", "gemma4-e4b"]
        );
        assert!(tier_for(f64::NAN, Runtime::Gpu).offered.is_empty());

        // Processor only (Windows): the standard model even with lots of memory, a smaller
        // evidence budget and a plain warning.
        for gib in [15.8, 31.8, 64.0] {
            let t = tier_for(gib, Runtime::CpuOnly);
            assert_eq!(t.recommended, Some("gemma4-e4b"));
            assert_eq!(t.offered.len(), 1);
            assert!(t.slow_note.as_deref().is_some_and(|n| n.contains("minute")));
            assert_eq!(t.evidence_tokens(&CATALOG[0]), CPU_EVIDENCE_TOKENS);
        }
    }

    #[test]
    fn lookups() {
        assert_eq!(spec("gemma4-12b").map(|s| s.size), Some(6_975_879_296));
        assert!(spec("nope").is_none());
        assert_eq!(
            spec_by_sha256(" 676C35070DB6DBE52F93E9C864EE0FBA4EDDEA94B9C875D9CB10DAFF453FBAEE ")
                .map(|s| s.id),
            Some("gemma4-e4b")
        );
        for s in CATALOG {
            assert_eq!(s.sha256.len(), 64);
            assert!(s.url.starts_with("https://huggingface.co/google/"));
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn reads_memory_on_mac() {
        assert!(total_memory_gib() > 4.0);
        assert!(is_apple_silicon());
    }

    #[cfg(windows)]
    #[test]
    fn reads_memory_on_windows() {
        assert!(total_memory_gib() > 1.0);
        assert!(!is_apple_silicon());
    }
}
