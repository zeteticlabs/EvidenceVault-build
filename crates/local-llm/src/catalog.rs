//! The pinned model files. Both are Apache-2.0 and ungated on Hugging Face.

/// One downloadable model file, pinned to an exact revision, size and SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub size: u64,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: &'static str,
    /// Offered at or above this much total memory (GiB).
    pub min_memory_gib: u32,
    /// Recommended at or above this much total memory (GiB).
    pub recommended_from_gib: u32,
    /// About how many tokens of evidence fit in one question.
    pub evidence_budget_tokens: u32,
    /// Context window to request from the worker.
    pub n_ctx: u32,
}

pub const CATALOG: &[ModelSpec] = &[
    ModelSpec {
        id: "gemma4-e4b",
        name: "Standard (Gemma 4 E4B)",
        file_name: "gemma-4-E4B_q4_0-it.gguf",
        url: "https://huggingface.co/google/gemma-4-E4B-it-qat-q4_0-gguf/resolve/4b4a2c1d584be7264f87aac328a1bc739ce81b6c/gemma-4-E4B_q4_0-it.gguf",
        size: 5_154_941_280,
        sha256: "676c35070db6dbe52f93e9c864ee0fba4eddea94b9c875d9cb10daff453fbaee",
        min_memory_gib: 15,
        recommended_from_gib: 15,
        evidence_budget_tokens: 3_500,
        n_ctx: 8_192,
    },
    ModelSpec {
        id: "gemma4-12b",
        name: "Larger (Gemma 4 12B)",
        file_name: "gemma-4-12b-it-qat-q4_0.gguf",
        url: "https://huggingface.co/google/gemma-4-12B-it-qat-q4_0-gguf/resolve/29d097773436b69ff9feafd636ab4cf873786537/gemma-4-12b-it-qat-q4_0.gguf",
        size: 6_975_879_296,
        sha256: "93567e57a8fe10b23569b9d9ec38cd005deedf71e29477c421a4b83f418a538b",
        min_memory_gib: 30,
        recommended_from_gib: 30,
        evidence_budget_tokens: 6_000,
        n_ctx: 16_384,
    },
];

/// Look a model up by its catalog id.
pub fn find_model(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.id == id)
}

/// Total physical memory in bytes, or `None` if it cannot be read (only implemented on macOS).
pub fn total_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        String::from_utf8(out.stdout).ok()?.trim().parse().ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_well_formed() {
        for m in CATALOG {
            assert_eq!(m.sha256.len(), 64);
            assert!(m.url.starts_with("https://huggingface.co/"));
            assert!(m.url.ends_with(m.file_name));
            assert!(find_model(m.id).is_some());
        }
        assert!(find_model("nope").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_memory_on_mac() {
        assert!(total_memory_bytes().unwrap_or(0) > 1 << 30);
    }
}
