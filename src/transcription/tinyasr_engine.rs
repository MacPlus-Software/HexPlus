//! Local speech transcription backed by `tinyasr` (TelegramMessenger/TinyASR).
//!
//! Stores unpacked `.tzf`, `silero_vad.onnx`, `tinylid.bin`, and `tinypar.tpar`
//! under `<models_dir>/tinyasr/`. Downloads gzipped artifacts from Hugging Face
//! through `crate::net` with SHA-256 verification and atomic promotion.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use color_eyre::eyre::{Result, WrapErr, bail, eyre};
use flate2::read::GzDecoder;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::durable::{lock_contended, sync_directory, sync_file};
use crate::transcription::models::{
    AUTO_LANGUAGE, ModelPreparationStage, ModelRuntime, TranscriptionModelId,
    TranscriptionSelection, models_dir, validate,
};
use crate::transcription::transcript::{Heard, TimestampLevel, Transcript, TranscriptSegment};

#[derive(Clone, Copy, Debug)]
pub struct TinyAsrFile {
    pub remote_path: &'static str,
    pub local_name: &'static str,
    pub gz_bytes: u64,
    pub gz_sha256: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct TinyAsrArtifact {
    pub id: &'static str,
    pub repository: &'static str,
    pub revision: &'static str,
    pub asr: TinyAsrFile,
    pub vad: TinyAsrFile,
    pub lid: TinyAsrFile,
    pub para: TinyAsrFile,
}

impl TinyAsrArtifact {
    pub const fn all_files(&self) -> [TinyAsrFile; 4] {
        [self.asr, self.vad, self.lid, self.para]
    }

    pub const fn total_bytes(&self) -> u64 {
        self.asr.gz_bytes + self.vad.gz_bytes + self.lid.gz_bytes + self.para.gz_bytes
    }

    fn download_url(&self, file: &TinyAsrFile) -> String {
        let endpoint = super::hf_endpoint::endpoint();
        format!(
            "{endpoint}/{}/resolve/{}/{}",
            self.repository, self.revision, file.remote_path
        )
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct TinyAsrReceipt {
    revision: String,
    asr_sha256: String,
    vad_sha256: String,
    lid_sha256: String,
    para_sha256: String,
    asr_bytes: u64,
    vad_bytes: u64,
    lid_bytes: u64,
    para_bytes: u64,
}

pub fn tinyasr_dir() -> Result<PathBuf> {
    Ok(models_dir()?.join("tinyasr"))
}

fn receipt_path(dir: &Path, artifact: &TinyAsrArtifact) -> PathBuf {
    dir.join(format!("{}.verified.json", artifact.id))
}

fn receipt_matches(dir: &Path, artifact: &TinyAsrArtifact) -> bool {
    let Ok(data) = fs::read(receipt_path(dir, artifact)) else {
        return false;
    };
    let Ok(receipt) = serde_json::from_slice::<TinyAsrReceipt>(&data) else {
        return false;
    };
    if receipt.revision != artifact.revision
        || receipt.asr_sha256 != artifact.asr.gz_sha256
        || receipt.vad_sha256 != artifact.vad.gz_sha256
        || receipt.lid_sha256 != artifact.lid.gz_sha256
        || receipt.para_sha256 != artifact.para.gz_sha256
    {
        return false;
    }
    let expected = [
        (artifact.asr.local_name, receipt.asr_bytes),
        (artifact.vad.local_name, receipt.vad_bytes),
        (artifact.lid.local_name, receipt.lid_bytes),
        (artifact.para.local_name, receipt.para_bytes),
    ];
    expected.iter().all(|(name, bytes)| {
        *bytes > 0
            && fs::metadata(dir.join(name))
                .map(|m| m.is_file() && m.len() == *bytes)
                .unwrap_or(false)
    })
}

pub fn is_installed(artifact: &TinyAsrArtifact) -> bool {
    let Ok(dir) = tinyasr_dir() else {
        return false;
    };
    receipt_matches(&dir, artifact)
}

pub fn is_verified(artifact: &TinyAsrArtifact) -> bool {
    is_installed(artifact)
}

pub fn verify_installed(artifact: &TinyAsrArtifact, canceled: &AtomicBool) -> Result<PathBuf> {
    check_canceled(canceled)?;
    let dir = tinyasr_dir()?;
    if !receipt_matches(&dir, artifact) {
        bail!("TinyASR ({}) is not installed. Open Settings to download it.", artifact.id);
    }
    Ok(dir.join(artifact.asr.local_name))
}

pub fn remove_installed(artifact: &TinyAsrArtifact) -> Result<()> {
    let root = models_dir()?;
    let dir = root.join("tinyasr");
    if !dir.is_dir() {
        return Ok(());
    }
    let lock = File::create(root.join(".download.lock"))?;
    match lock.try_lock_exclusive() {
        Ok(()) => {}
        Err(error) if lock_contended(&error) => {
            bail!("A model download is in progress. Try again when it finishes.")
        }
        Err(error) => return Err(error.into()),
    }
    let mut files = vec![
        dir.join(artifact.asr.local_name),
        receipt_path(&dir, artifact),
        dir.join(format!("{}.gz.partial", artifact.asr.local_name)),
    ];
    // Move shared TinyASR helper files to Trash too when no other `.tzf` remains.
    let other_tzf = fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.ends_with(".tzf") && name != artifact.asr.local_name
        });
    if !other_tzf {
        for shared in [artifact.vad, artifact.lid, artifact.para] {
            files.push(dir.join(shared.local_name));
            files.push(dir.join(format!("{}.gz.partial", shared.local_name)));
        }
    }
    for file in files {
        if file.exists() {
            crate::meeting::move_to_trash(&file)
                .wrap_err_with(|| format!("could not delete {}", file.display()))?;
        }
    }
    sync_directory(&dir)?;
    Ok(())
}

pub fn download_with_stage_progress(
    artifact: &TinyAsrArtifact,
    name: &str,
    canceled: &AtomicBool,
    downloaded_bytes: &AtomicU64,
    stage: &AtomicU8,
) -> Result<PathBuf> {
    ModelPreparationStage::Downloading.store(stage);
    check_canceled(canceled)?;
    let root = models_dir()?;
    fs::create_dir_all(&root)?;
    let dir = root.join("tinyasr");
    fs::create_dir_all(&dir)?;

    let _lock = lock_downloads(&root, canceled)?;
    check_canceled(canceled)?;

    if receipt_matches(&dir, artifact) {
        downloaded_bytes.store(artifact.total_bytes(), Ordering::Relaxed);
        return Ok(dir.join(artifact.asr.local_name));
    }

    let mut completed = 0u64;
    let mut unpacked_sizes = [0u64; 4];
    for (idx, file) in artifact.all_files().iter().enumerate() {
        check_canceled(canceled)?;
        let dest = dir.join(file.local_name);
        let partial = dir.join(format!("{}.gz.partial", file.local_name));

        // Reuse valid unpacked shared files (silero_vad/tinylid/tinypar) if already present.
        if idx > 0
            && let Ok(meta) = fs::metadata(&dest)
            && meta.is_file()
            && meta.len() > 0
        {
            completed += file.gz_bytes;
            unpacked_sizes[idx] = meta.len();
            downloaded_bytes.store(completed, Ordering::Relaxed);
            continue;
        }

        ModelPreparationStage::Downloading.store(stage);
        let url = artifact.download_url(file);
        let base = completed;
        if let Err(error) = crate::net::download(
            &crate::net::Download {
                url: &url,
                user_agent: &format!("hex/{}", crate::VERSION),
                size: Some(file.gz_bytes),
                canceled: Some(canceled),
            },
            &partial,
            |bytes| downloaded_bytes.store(base + bytes.min(file.gz_bytes), Ordering::Relaxed),
        ) {
            check_canceled(canceled)?;
            let host = super::hf_endpoint::endpoint_host();
            bail!(
                "{error}\n\nCheck your connection, then retry. \
                 On a managed network, ask IT to allow downloads from {host}."
            );
        }

        check_canceled(canceled)?;
        ModelPreparationStage::Verifying.store(stage);
        verify_sha256(&partial, file.gz_sha256, name, canceled)?;

        let unpacking = dir.join(format!("{}.unpacking", file.local_name));
        let unpacked_len = gunzip_file(&partial, &unpacking, canceled)
            .wrap_err_with(|| format!("could not unpack {} for {name}", file.local_name))?;
        sync_file(&unpacking)?;
        fs::rename(&unpacking, &dest)?;
        let _ = fs::remove_file(&partial);

        completed += file.gz_bytes;
        unpacked_sizes[idx] = unpacked_len;
        downloaded_bytes.store(completed, Ordering::Relaxed);
    }

    let receipt = TinyAsrReceipt {
        revision: artifact.revision.to_owned(),
        asr_sha256: artifact.asr.gz_sha256.to_owned(),
        vad_sha256: artifact.vad.gz_sha256.to_owned(),
        lid_sha256: artifact.lid.gz_sha256.to_owned(),
        para_sha256: artifact.para.gz_sha256.to_owned(),
        asr_bytes: unpacked_sizes[0],
        vad_bytes: unpacked_sizes[1],
        lid_bytes: unpacked_sizes[2],
        para_bytes: unpacked_sizes[3],
    };
    let receipt_file = receipt_path(&dir, artifact);
    let receipt_tmp = dir.join(format!("{}.verified.json.tmp", artifact.id));
    fs::write(&receipt_tmp, serde_json::to_vec_pretty(&receipt)?)?;
    sync_file(&receipt_tmp)?;
    fs::rename(&receipt_tmp, &receipt_file)?;
    sync_directory(&dir)?;

    downloaded_bytes.store(artifact.total_bytes(), Ordering::Relaxed);
    Ok(dir.join(artifact.asr.local_name))
}

fn check_canceled(canceled: &AtomicBool) -> Result<()> {
    if canceled.load(Ordering::Acquire) {
        bail!("Model download canceled.");
    }
    Ok(())
}

fn lock_downloads(directory: &Path, canceled: &AtomicBool) -> Result<File> {
    let lock = File::create(directory.join(".download.lock"))?;
    loop {
        check_canceled(canceled)?;
        match lock.try_lock_exclusive() {
            Ok(()) => return Ok(lock),
            Err(error) if lock_contended(&error) => thread::sleep(Duration::from_millis(100)),
            Err(error) => return Err(error.into()),
        }
    }
}

fn verify_sha256(
    path: &Path,
    expected: &str,
    name: &str,
    canceled: &AtomicBool,
) -> Result<()> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_canceled(canceled)?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual != expected {
        let _ = fs::remove_file(path);
        bail!("{name} download failed checksum verification (got {actual}, expected {expected})");
    }
    Ok(())
}

fn gunzip_file(src: &Path, dst: &Path, canceled: &AtomicBool) -> Result<u64> {
    let input = File::open(src)?;
    let mut decoder = GzDecoder::new(io::BufReader::new(input));
    let mut output = io::BufWriter::new(File::create(dst)?);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        check_canceled(canceled)?;
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        total += n as u64;
    }
    output.flush()?;
    Ok(total)
}

#[cfg(target_os = "macos")]
pub struct TinyAsrTranscriber {
    models: tinyasr::Models,
    lid: tinyasr::lid::Model,
    selection: TranscriptionSelection,
}

#[cfg(target_os = "macos")]
impl TinyAsrTranscriber {
    pub fn load_selection(selection: &TranscriptionSelection) -> Result<Self> {
        let definition = validate(selection)?;
        let ModelRuntime::TinyAsr(artifact) = definition.runtime else {
            bail!("{} is not a TinyASR model", definition.name);
        };
        let dir = tinyasr_dir()?;
        if !receipt_matches(&dir, artifact) {
            bail!(
                "{} is not installed yet. Open Settings to download it.",
                definition.name
            );
        }
        let asr_path = dir.join(artifact.asr.local_name);
        let vad_path = dir.join(artifact.vad.local_name);
        let lid_path = dir.join(artifact.lid.local_name);
        let para_path = dir.join(artifact.para.local_name);

        let threads = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4);

        let mut models = tinyasr::Models::load_file(&asr_path, &vad_path)
            .map_err(|err| eyre!("failed to load TinyASR model: {err}"))?;
        models.set_threads(threads);
        if para_path.is_file()
            && let Err(err) = models.set_para_file(Some(&para_path))
        {
            tracing::warn!(%err, "TinyASR paragraph model disabled");
        }

        let lid_bytes = fs::read(&lid_path)
            .wrap_err_with(|| format!("could not read {}", lid_path.display()))?;
        let vad_bytes = fs::read(&vad_path)
            .wrap_err_with(|| format!("could not read {}", vad_path.display()))?;
        let mut lid = tinyasr::lid::Model::from_bytes(&lid_bytes)
            .map_err(|err| eyre!("failed to load tinylid model: {err}"))?;
        lid.set_threads(threads);
        if let Err(err) = lid.set_vad(&vad_bytes) {
            tracing::warn!(%err, "tinylid VAD disabled");
        }

        tracing::info!(
            model = definition.id.as_str(),
            language = %selection.language,
            threads,
            "loaded TinyASR model on CPU"
        );
        Ok(Self {
            models,
            lid,
            selection: selection.clone(),
        })
    }

    pub fn matches_selection(&self, selection: &TranscriptionSelection) -> bool {
        self.selection == *selection
    }

    pub fn model_id(&self) -> TranscriptionModelId {
        self.selection.model
    }

    pub fn timestamps(&self) -> TimestampLevel {
        TimestampLevel::Word
    }

    pub fn transcribe_with_language(&mut self, samples: &[f32]) -> Result<Heard> {
        let (transcript, detected) = self.run(samples, None)?;
        Ok(Heard::new(transcript.text, detected))
    }

    pub fn transcribe_segments(&mut self, samples: &[f32]) -> Result<Transcript> {
        self.run(samples, None).map(|(transcript, _)| transcript)
    }

    pub fn transcribe_segments_in(
        &mut self,
        samples: &[f32],
        language: &str,
    ) -> Result<Transcript> {
        self.run(samples, Some(language))
            .map(|(transcript, _)| transcript)
    }

    fn pick_language(&self, samples: &[f32], override_lang: Option<&str>) -> (String, Option<String>) {
        fn normalize(code: &str) -> &str {
            if code == "nb" { "no" } else { code }
        }
        let supported = self.models.langs();
        if let Some(lang) = override_lang
            && lang != AUTO_LANGUAGE
        {
            let norm = normalize(lang);
            if supported.iter().any(|code| code.eq_ignore_ascii_case(norm)) {
                return (norm.to_owned(), None);
            }
        }
        if self.selection.language != AUTO_LANGUAGE {
            let norm = normalize(&self.selection.language);
            if supported.iter().any(|code| code.eq_ignore_ascii_case(norm)) {
                return (norm.to_owned(), None);
            }
        }
        if supported.len() == 1 {
            return (supported[0].to_owned(), None);
        }
        if let Some((detected, _prob)) = self.lid.detect(samples, &supported) {
            return (detected.clone(), Some(detected));
        }
        let fallback = supported
            .iter()
            .copied()
            .find(|&c| c == "ru")
            .or_else(|| supported.first().copied())
            .unwrap_or("en");
        (fallback.to_owned(), None)
    }

    fn run(
        &mut self,
        samples: &[f32],
        override_lang: Option<&str>,
    ) -> Result<(Transcript, Option<String>)> {
        if samples.is_empty() {
            return Ok((Transcript::default(), None));
        }
        let (lang, detected) = self.pick_language(samples, override_lang);
        let mut tx = tinyasr::Transcription::new(&self.models, &lang, tinyasr::DEFAULT_BEAM)
            .map_err(|err| eyre!("TinyASR init failed: {err}"))?;

        if crate::dictation::vocabulary::uses_terms() {
            let vocab = crate::dictation::vocabulary::terms();
            if !vocab.is_empty() {
                let refs: Vec<&str> = vocab.iter().map(String::as_str).collect();
                tx.set_context_phrases(&refs, tinyasr::DEFAULT_CONTEXT_SCORE);
            }
        }

        tx.push(samples);
        tx.finish();

        let mut text = String::new();
        let mut segments = Vec::new();
        let mut words = Vec::new();

        for piece in tx {
            if piece.is_empty() {
                continue;
            }
            let mut piece_text = String::new();
            let piece_start_ms = (piece.first().map_or(0.0, |w| w.start) * 1000.0).round() as i64;
            let piece_end_ms = (piece.last().map_or(0.0, |w| w.end) * 1000.0).round() as i64;

            for word in piece {
                let start_ms = (word.start * 1000.0).round() as i64;
                let end_ms = (word.end * 1000.0).round() as i64;
                if !word.join && !piece_text.is_empty() && !piece_text.ends_with('\n') {
                    piece_text.push(' ');
                }
                piece_text.push_str(&word.text);
                words.push(TranscriptSegment {
                    start_ms,
                    end_ms,
                    text: word.text,
                });
            }

            let trimmed = piece_text.trim();
            if !trimmed.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push(' ');
                }
                text.push_str(trimmed);
                segments.push(TranscriptSegment {
                    start_ms: piece_start_ms,
                    end_ms: piece_end_ms,
                    text: trimmed.to_owned(),
                });
            }
        }

        Ok((
            Transcript {
                text: text.trim().to_owned(),
                segments,
                words,
            },
            detected,
        ))
    }
}
