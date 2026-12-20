use std::fs::{self, File};
use std::io::{self, BufWriter, Seek};
use std::path::Path;

use hound::{SampleFormat, WavSpec, WavWriter};
use symphonia::core::common::Limit;
use symphonia::core::formats::{probe::Hint, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use tempfile::NamedTempFile;

use super::{checked_source, settings_dirs, MAX_SOUND_MB, SOUNDS_DIR};

const INVALID_MP3: &str = "Could not decode the MP3. Choose a valid MP3 or WAV file.";

fn decode_mp3(source: File, output: &mut File, max_bytes: u64) -> Result<(), String> {
    let stream = MediaSourceStream::new(Box::new(source), Default::default());
    let metadata = MetadataOptions::default().limit_visual_bytes(Limit::Maximum(0));
    let mut format = symphonia::default::get_probe()
        .probe(&Hint::new(), stream, Default::default(), metadata)
        .map_err(|_| INVALID_MP3)?;
    let track = format.default_track(TrackType::Audio).ok_or(INVALID_MP3)?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(INVALID_MP3)?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &Default::default())
        .map_err(|_| INVALID_MP3)?;
    let expected_frames = track.delay.and(track.num_frames);
    let spec = WavSpec {
        channels: params.channels.as_ref().ok_or(INVALID_MP3)?.count() as u16,
        sample_rate: params.sample_rate.ok_or(INVALID_MP3)?,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut wav = WavWriter::new(BufWriter::new(output), spec).map_err(|e| e.to_string())?;
    let mut samples = Vec::<i16>::new();
    while let Some(packet) = format.next_packet().map_err(|_| INVALID_MP3)? {
        let audio = decoder.decode(&packet).map_err(|_| INVALID_MP3)?;
        if audio.spec().rate() != spec.sample_rate || audio.spec().channels().count() != spec.channels as usize {
            return Err(INVALID_MP3.into());
        }
        let count = audio.samples_interleaved();
        if 44 + 2 * (u64::from(wav.len()) + count as u64) > max_bytes {
            return Err(format!(
                "Converted WAV is too large (max {MAX_SOUND_MB} MB). Choose a shorter sound."
            ));
        }
        samples.resize(count, 0);
        audio.copy_to_slice_interleaved(&mut samples);
        for &sample in &samples {
            wav.write_sample(sample).map_err(|e| e.to_string())?;
        }
    }
    if wav.len() == 0 || expected_frames.is_some_and(|n| u64::from(wav.duration()) < n) {
        return Err(INVALID_MP3.into());
    }
    wav.finalize().map_err(|e| e.to_string())
}

pub fn sound_import_props(kind: &str, path: &Path, error: Option<&str>) -> serde_json::Value {
    let format = match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("mp3") => "mp3",
        Some(ext) if ext.eq_ignore_ascii_case("wav") => "wav",
        _ => "other",
    };
    let mut props = serde_json::json!({
        "asset": sound_kind(kind).unwrap_or("other"), "action":"set", "format":format, "ok":error.is_none()
    });
    if let Some(error) = error {
        props["fail_class"] = serde_json::json!(match error {
            INVALID_MP3 => "decode",
            e if e.starts_with("Converted WAV is too large") => "output_too_large",
            e if e.starts_with("File is too large") => "input_too_large",
            "Choose a WAV or MP3 sound file" => "invalid_format",
            _ => "io",
        });
    }
    props
}

fn sound_kind(kind: &str) -> Result<&'static str, String> {
    match kind {
        "achievement" => Ok("achievement"),
        "friend" => Ok("friend"),
        _ => Err(format!("unknown sound {}", kind)),
    }
}

pub fn set_sound(targets: &[String], kind: &str, src: &Path) -> Result<(), String> {
    let kind = sound_kind(kind)?;
    let ext = checked_source(src, &["wav", "mp3"], "Choose a WAV or MP3 sound file", MAX_SOUND_MB)?;
    let dirs = settings_dirs(targets)?;
    let name = format!("overlay_{kind}_notification.wav");
    let mut staged = Vec::new();
    let mut source = File::open(src).map_err(|e| e.to_string())?;
    for dir in dirs {
        let sounds = dir.join(SOUNDS_DIR);
        fs::create_dir_all(&sounds).map_err(|e| e.to_string())?;
        let mut file = NamedTempFile::new_in(&sounds).map_err(|e| e.to_string())?;
        if ext == "mp3" && staged.is_empty() {
            decode_mp3(source, file.as_file_mut(), MAX_SOUND_MB * 1024 * 1024)?;
            source = file.reopen().map_err(|e| e.to_string())?;
        } else {
            source.rewind().map_err(|e| e.to_string())?;
            io::copy(&mut source, &mut file).map_err(|e| e.to_string())?;
        }
        staged.push((file, sounds.join(&name)));
    }
    drop(source);
    for (file, path) in staged {
        file.persist(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn remove_sound(targets: &[String], kind: &str) -> Result<(), String> {
    let kind = sound_kind(kind)?;
    for dir in settings_dirs(targets)? {
        let _ = fs::remove_file(dir.join(SOUNDS_DIR).join(format!("overlay_{}_notification.wav", kind)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::WavReader;

    const MONO: &[u8] = include_bytes!("../../../tests/fixtures/audio/tone.mp3");
    const STEREO: &[u8] = include_bytes!("../../../tests/fixtures/audio/stereo.mp3");

    #[test]
    fn sound_diagnostics_only_contain_fixed_categories() {
        let path = Path::new("personal/recording.MP3");
        let props = sound_import_props("friend", path, Some(INVALID_MP3));
        assert_eq!(props, serde_json::json!({
            "asset":"friend", "action":"set", "format":"mp3", "ok":false, "fail_class":"decode"
        }));
        let unknown = sound_import_props("private", Path::new("secret.ext"), Some("read secret.ext failed"));
        assert_eq!(unknown["fail_class"], "io");
        assert!(!unknown.to_string().contains("secret") && !unknown.to_string().contains("private"));
        assert!(sound_import_props("achievement", path, None).get("fail_class").is_none());
    }

    fn target(root: &Path) -> String {
        root.join("steam_api64.dll").to_string_lossy().into_owned()
    }

    fn destination(root: &Path, kind: &str) -> std::path::PathBuf {
        root.join("steam_settings/sounds")
            .join(format!("overlay_{kind}_notification.wav"))
    }

    #[test]
    fn imports_tagged_mono_and_variable_bitrate_stereo_without_changing_the_source() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("second");
        let targets = [target(root.path()), target(&other), target(&other)];
        let src = root.path().join("Glück 1.MP3");
        for (kind, mp3, channels, rate, frames) in [
            ("achievement", MONO, 1, 44100, 4410),
            ("friend", STEREO, 2, 48000, 7200),
        ] {
            fs::write(&src, mp3).unwrap();
            set_sound(&targets, kind, &src).unwrap();
            assert_eq!(fs::read(&src).unwrap(), mp3);
            let path = destination(root.path(), kind);
            assert_eq!(fs::read(&path).unwrap(), fs::read(destination(&other, kind)).unwrap());
            let mut reader = WavReader::open(&path).unwrap();
            let spec = reader.spec();
            assert_eq!(spec.sample_format, SampleFormat::Int);
            assert_eq!(
                (spec.bits_per_sample, spec.channels, spec.sample_rate),
                (16, channels, rate)
            );
            assert_eq!(reader.duration(), frames);
            let samples: Vec<_> = reader.samples::<i16>().collect::<Result<_, _>>().unwrap();
            assert!(samples.iter().any(|v| v.unsigned_abs() > 1000));
            if channels == 2 {
                assert!(samples.chunks_exact(2).any(|s| s[0] != s[1]));
            }
        }
        remove_sound(&targets, "achievement").unwrap();
        assert!(!destination(&other, "achievement").exists());
        assert!(destination(root.path(), "friend").exists());
    }

    #[test]
    fn invalid_or_truncated_mp3_keeps_the_installed_sound_and_cleans_up() {
        let root = tempfile::tempdir().unwrap();
        let targets = [target(root.path())];
        let src = root.path().join("ding.mp3");
        let path = destination(root.path(), "achievement");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"existing").unwrap();
        for bytes in [&b""[..], b"not an mp3", &MONO[..MONO.len() / 2], b"ID3"] {
            fs::write(&src, bytes).unwrap();
            assert_eq!(set_sound(&targets, "achievement", &src).unwrap_err(), INVALID_MP3);
            assert_eq!(fs::read(&path).unwrap(), b"existing");
            assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        }
    }

    #[test]
    fn checks_input_and_decoded_size_and_rejects_unknown_kinds() {
        let root = tempfile::tempdir().unwrap();
        let targets = [target(root.path())];
        let src = root.path().join("ding.mp3");
        fs::write(&src, MONO).unwrap();
        let mut output = tempfile::tempfile().unwrap();
        let error = decode_mp3(File::open(&src).unwrap(), &mut output, 3000).unwrap_err();
        assert!(error.starts_with("Converted WAV is too large"));
        assert!(output.metadata().unwrap().len() <= 3000);
        assert!(set_sound(&targets, "../bad", &src).is_err());
        assert!(set_sound(&[], "friend", &src).is_err());
        assert!(set_sound(&targets, "friend", &src.with_extension("ogg")).is_err());
        File::create(&src)
            .unwrap()
            .set_len(MAX_SOUND_MB * 1024 * 1024 + 1)
            .unwrap();
        assert!(set_sound(&targets, "friend", &src)
            .unwrap_err()
            .starts_with("File is too large"));
        assert!(!destination(root.path(), "friend").exists());
    }

    #[test]
    fn failed_staging_for_another_game_preserves_the_original() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("unavailable");
        let targets = [target(root.path()), target(&other)];
        let src = root.path().join("ding.mp3");
        let path = destination(root.path(), "achievement");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"existing").unwrap();
        fs::write(&other, b"not a directory").unwrap();
        fs::write(&src, MONO).unwrap();
        assert!(set_sound(&targets, "achievement", &src).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"existing");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn wav_is_preserved_even_if_it_is_already_the_destination() {
        let root = tempfile::tempdir().unwrap();
        let targets = [target(root.path())];
        let src = root.path().join("tone.mp3");
        fs::write(&src, MONO).unwrap();
        set_sound(&targets, "friend", &src).unwrap();
        let wav = destination(root.path(), "friend");
        let expected = fs::read(&wav).unwrap();
        set_sound(&targets, "friend", &wav).unwrap();
        set_sound(&targets, "achievement", &wav).unwrap();
        assert_eq!(fs::read(&wav).unwrap(), expected);
        assert_eq!(fs::read(destination(root.path(), "achievement")).unwrap(), expected);
    }
}
