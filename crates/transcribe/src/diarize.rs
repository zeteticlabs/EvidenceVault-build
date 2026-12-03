//! Telling voices apart (speaker separation) with sherpa-onnx's own offline speaker
//! diarization: pyannote segmentation 3.0 finds who speaks when, 3D-Speaker CAM++ voice
//! fingerprints group the pieces into voices (fast clustering, the number of voices never
//! forced). Voices that still sound alike are then merged (most alike pair first).
//!
//! Decision record (do not re-litigate; change the constants only with a new measurement): on
//! four AMI meetings WeSpeaker ResNet34 merged everyone into one or two speakers and is not
//! used; CAM++ with fast clustering at 0.5 plus the merge at cosine 0.5 gave a diarization
//! error rate of about 13 to 18% (0.25 s collar), close to the owner's Sage app (15.4%).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
    SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig,
};
use vault_core::{SeparatedVoice, VoiceSpan};

use crate::audio::{Audio, SAMPLE_RATE};
use crate::catalog::SPEAKER_MODELS;
use crate::download::{speaker_models_dir, speaker_models_present};
use crate::speakers::{
    mean_embedding, merge_voices, renumber_by_first_appearance, sample_ranges, slice,
};
use crate::{Result, TranscribeError};

/// `FastClusteringConfig.threshold` (with `num_clusters = -1`: never forced).
pub const CLUSTER_THRESHOLD: f32 = 0.5;
/// Two voices whose fingerprints are at least this alike are merged.
pub const MERGE_COSINE: f32 = 0.5;
/// Shortest speech the segmentation keeps (seconds).
pub const MIN_DURATION_ON: f32 = 0.3;
/// Shortest pause that splits speech (seconds).
pub const MIN_DURATION_OFF: f32 = 0.5;
/// Speech per voice used for its fingerprint.
const CENTROID_MAX_MS: u64 = 60_000;
/// Shortest span used for a fingerprint (a voice with none uses its longest span).
const CENTROID_MIN_SPAN_MS: u64 = 1_500;

/// The voices of one recording: who speaks when (voices numbered 1.. by first appearance)
/// and each voice's speech time and fingerprint (clips are added once the turns are known).
#[derive(Clone, Debug, PartialEq)]
pub struct Diarization {
    pub spans: Vec<VoiceSpan>,
    pub voices: Vec<SeparatedVoice>,
}

/// The loaded speaker separation models. Keep one and share it (`Send + Sync`).
pub struct Diarizer {
    sd: OfflineSpeakerDiarization,
    extractor: SpeakerEmbeddingExtractor,
}

impl std::fmt::Debug for Diarizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Diarizer")
            .field("segmentation", &SPEAKER_MODELS.segmentation_id)
            .field("embedding", &SPEAKER_MODELS.embedding_id)
            .finish()
    }
}

/// The diarization configuration (pinned constants), for `models_dir`.
pub fn diarization_config(models_dir: &Path, threads: i32) -> OfflineSpeakerDiarizationConfig {
    let path = |name: &str| Some(models_dir.join(name).to_string_lossy().into_owned());
    OfflineSpeakerDiarizationConfig {
        segmentation: OfflineSpeakerSegmentationModelConfig {
            pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                model: path(SPEAKER_MODELS.segmentation.file_name),
                ..Default::default()
            },
            num_threads: threads,
            debug: false,
            provider: Some("cpu".into()),
        },
        embedding: SpeakerEmbeddingExtractorConfig {
            model: path(SPEAKER_MODELS.embedding.file_name),
            num_threads: threads,
            debug: false,
            provider: Some("cpu".into()),
        },
        clustering: FastClusteringConfig {
            num_clusters: -1,
            threshold: CLUSTER_THRESHOLD,
            compute_confidence: false,
        },
        min_duration_on: MIN_DURATION_ON,
        min_duration_off: MIN_DURATION_OFF,
    }
}

impl Diarizer {
    /// Loads the speaker separation files from `models_root/speakers-v1/` (same threads as
    /// speech). [`TranscribeError::ModelMissing`] when they are not all there.
    pub fn load(models_root: &Path, threads: i32) -> Result<Diarizer> {
        if !speaker_models_present(models_root) {
            return Err(TranscribeError::ModelMissing);
        }
        let dir = speaker_models_dir(models_root);
        let config = diarization_config(&dir, threads.max(1));
        let sd = OfflineSpeakerDiarization::create(&config).ok_or_else(|| {
            TranscribeError::ModelLoad(
                "the files that tell voices apart could not be loaded".into(),
            )
        })?;
        if sd.sample_rate() != SAMPLE_RATE as i32 {
            return Err(TranscribeError::ModelLoad(
                "the speaker files expect another sample rate".into(),
            ));
        }
        let extractor = SpeakerEmbeddingExtractor::create(&config.embedding).ok_or_else(|| {
            TranscribeError::ModelLoad("the voice fingerprint file could not be loaded".into())
        })?;
        Ok(Diarizer { sd, extractor })
    }

    /// Tells the voices of `audio` apart. Cancel is checked between stages and between
    /// fingerprints; the separation itself cannot be interrupted.
    pub fn diarize(&self, audio: &Audio, cancel: &AtomicBool) -> Result<Diarization> {
        let stop = || -> Result<()> {
            if cancel.load(Ordering::SeqCst) {
                Err(TranscribeError::Cancelled)
            } else {
                Ok(())
            }
        };
        stop()?;
        let result = self.sd.process(&audio.samples).ok_or_else(|| {
            TranscribeError::Decode("the voices in this recording could not be told apart".into())
        })?;
        stop()?;
        let raw: Vec<(u64, u64, i32)> = result
            .sort_by_start_time()
            .into_iter()
            .filter(|s| s.end > s.start)
            .map(|s| {
                (
                    (f64::from(s.start.max(0.0)) * 1000.0).round() as u64,
                    (f64::from(s.end.max(0.0)) * 1000.0).round() as u64,
                    s.speaker,
                )
            })
            .collect();
        let spans = renumber_by_first_appearance(&raw);
        let mut centroids: BTreeMap<u32, Vec<f32>> = BTreeMap::new();
        let voices: std::collections::BTreeSet<u32> = spans.iter().map(|s| s.voice).collect();
        for v in voices {
            let long: Vec<VoiceSpan> = spans
                .iter()
                .filter(|s| s.voice == v && s.end_ms - s.start_ms >= CENTROID_MIN_SPAN_MS)
                .copied()
                .collect();
            let mut ranges = sample_ranges(&long, v, CENTROID_MAX_MS);
            if ranges.is_empty() {
                ranges = sample_ranges(&spans, v, 1);
            }
            let mut embeddings = Vec::new();
            for r in ranges {
                stop()?;
                if let Some(e) = self.embed(&slice(&audio.samples, &[r])) {
                    embeddings.push(e);
                }
            }
            if let Some(c) = mean_embedding(&embeddings) {
                centroids.insert(v, c);
            }
        }
        stop()?;
        let (spans, merged) = merge_voices(&spans, &centroids, MERGE_COSINE);
        Ok(Diarization {
            spans,
            voices: merged
                .into_iter()
                .map(|(voice, speech_ms, centroid)| SeparatedVoice {
                    voice,
                    speech_ms,
                    centroid,
                    clips: Vec::new(),
                })
                .collect(),
        })
    }

    /// One voice fingerprint of 16 kHz samples, `None` when too short.
    fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        if samples.is_empty() {
            return None;
        }
        let stream = self.extractor.create_stream()?;
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        stream.input_finished();
        if !self.extractor.is_ready(&stream) {
            return None;
        }
        self.extractor.compute(&stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinned from the AMI measurements: change only with a new measurement.
    #[test]
    fn constants_are_the_measured_ones() {
        assert!((CLUSTER_THRESHOLD - 0.5).abs() < 1e-6);
        assert!((MERGE_COSINE - 0.5).abs() < 1e-6);
        let c = diarization_config(Path::new("m"), 4);
        assert_eq!(
            c.clustering.num_clusters, -1,
            "never force the number of voices"
        );
        assert!((c.clustering.threshold - CLUSTER_THRESHOLD).abs() < 1e-6);
        assert!(
            c.segmentation
                .pyannote
                .model
                .as_deref()
                .is_some_and(|m| m.ends_with("segmentation.onnx"))
        );
        assert!(
            c.embedding
                .model
                .as_deref()
                .is_some_and(|m| m.ends_with("campplus.onnx"))
        );
    }

    #[test]
    fn missing_files_say_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(matches!(
            Diarizer::load(dir.path(), 2),
            Err(TranscribeError::ModelMissing)
        ));
    }
}
