//! The pinned speech model.

/// One file of a model, pinned to an exact revision, size and SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub file_name: &'static str,
    pub url: &'static str,
    pub size: u64,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: &'static str,
}

/// A speech model: the files sherpa-onnx loads, with its licence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    /// Short name for people.
    pub name: &'static str,
    /// Folder (under the models folder) the files live in.
    pub dir_name: &'static str,
    pub encoder: ModelFile,
    pub decoder: ModelFile,
    pub joiner: ModelFile,
    pub tokens: ModelFile,
    /// SPDX licence of the model weights.
    pub license: &'static str,
    /// Attribution the licence asks for; show it where the model is offered and in exports.
    pub attribution: &'static str,
    /// Wording for "who made this transcript", e.g. on exhibits.
    pub made_by: &'static str,
}

impl ModelSpec {
    /// All four files.
    pub fn files(&self) -> [&ModelFile; 4] {
        [&self.encoder, &self.decoder, &self.joiner, &self.tokens]
    }

    /// Bytes to download.
    pub fn total_size(&self) -> u64 {
        self.files().iter().map(|f| f.size).sum()
    }
}

/// NVIDIA Parakeet TDT 0.6B v3, int8 ONNX export by the sherpa-onnx project (the same files as
/// its `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` release), pinned to one Hugging Face revision.
pub const PARAKEET_V3_INT8: ModelSpec = ModelSpec {
    id: "parakeet-v3-int8",
    name: "Parakeet v3 (25 European languages)",
    dir_name: "parakeet-v3-int8",
    encoder: ModelFile {
        file_name: "encoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8/encoder.int8.onnx",
        size: 652_282_294,
        sha256: "1afbe69c1ffdabee94755f42e4daf1d93549131a3da11356bda84fcef0f2c479",
    },
    decoder: ModelFile {
        file_name: "decoder.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8/decoder.int8.onnx",
        size: 11_845_274,
        sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
    },
    joiner: ModelFile {
        file_name: "joiner.int8.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8/joiner.int8.onnx",
        size: 6_355_277,
        sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
    },
    tokens: ModelFile {
        file_name: "tokens.txt",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8/tokens.txt",
        size: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
    license: "CC-BY-4.0",
    attribution: "Speech recognition: NVIDIA Parakeet TDT 0.6B v3 (nvidia/parakeet-tdt-0.6b-v3), \
                  licensed CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/); converted to \
                  int8 ONNX by the sherpa-onnx project (k2-fsa). Run with sherpa-onnx (Apache-2.0).",
    made_by: "Parakeet v3",
};

/// Every model this crate can run.
pub const CATALOG: &[ModelSpec] = &[PARAKEET_V3_INT8];

/// Look a model up by its catalog id.
pub fn find_model(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_well_formed() {
        for m in CATALOG {
            for f in m.files() {
                assert_eq!(f.sha256.len(), 64);
                assert!(f.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
                assert!(f.url.starts_with("https://huggingface.co/"));
                assert!(f.url.ends_with(&format!("/{}", f.file_name)));
                assert!(f.size > 0);
            }
            assert!(find_model(m.id).is_some());
            assert!(m.attribution.contains("CC BY 4.0"));
        }
        assert_eq!(PARAKEET_V3_INT8.total_size(), 670_576_784);
        assert!(find_model("nope").is_none());
    }
}
