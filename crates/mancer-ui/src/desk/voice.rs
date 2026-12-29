//! Composer voice capture and SuperGlue transcription.
//!
//! Capture stays in memory via `skald`. Transcription routes through
//! `superglue::audio::transcribe` using the SuperGlue gateway when configured,
//! or an OpenAI, Groq, or xAI key from the environment or `~/.mancer/credentials`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use skald::{VoiceCapture, VoiceError, end_voice};
use superglue::audio::{TranscribeError, transcribe, transcription_provider};
use superglue::http::{ClientConfig, Error as HttpError, HttpClient};
use superglue::providers::{ProviderCredentials, ProviderId};
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};

const CLIP_FILENAME: &str = "clip.wav";
const GATEWAY_URL_ENV: &str = "SUPERGLUE_GATEWAY_URL";
const GATEWAY_KEY_ENV: &str = "SUPERGLUE_GATEWAY_KEY";
const OPENAI_KEY: &str = "OPENAI_API_KEY";

/// Visible composer voice state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum VoicePhase {
    #[default]
    Idle,
    Recording,
    Transcribing,
}

/// Active voice workflow state owned by [`super::Desk`].
pub(super) enum VoiceState {
    Idle,
    Recording(VoiceCapture),
    Transcribing,
}

impl VoiceState {
    pub(super) fn phase(&self) -> VoicePhase {
        match self {
            Self::Idle => VoicePhase::Idle,
            Self::Recording(_) => VoicePhase::Recording,
            Self::Transcribing => VoicePhase::Transcribing,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Finished transcription outcome returned to the window thread.
pub(super) struct VoiceResult {
    pub(super) text: String,
    pub(super) truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StoredCredentials {
    openai: Option<String>,
    gateway_url: Option<String>,
    gateway_key: Option<String>,
}

/// Returns `true` when `url` is HTTPS or loopback HTTP without whitespace,
/// control characters, or `@`.
pub(super) fn allowed_gateway_url(url: &str) -> bool {
    if url.is_empty()
        || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        || url.contains('@')
    {
        return false;
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        return !host.is_empty();
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host == "localhost"
        || host.starts_with("localhost:")
        || host == "127.0.0.1"
        || host.starts_with("127.0.0.1:")
        || host == "[::1]"
        || host.starts_with("[::1]:")
}

/// Pick a file-STT provider from credentials.
///
/// Gateway routing sets `has_key` for every provider, so OpenAI `whisper-1`
/// is the default gateway hop. Without a gateway, pick OpenAI, Groq, then xAI.
pub(super) fn pick_transcription_provider(credentials: &ProviderCredentials) -> Option<ProviderId> {
    transcription_provider(ProviderId::OpenAi, credentials).or_else(|| {
        credentials
            .has_key(ProviderId::Xai)
            .then_some(ProviderId::Xai)
    })
}

/// Resolve the saved microphone name for [`skald::VoiceCapture::start`].
pub(super) fn selected_device_name(configured: &str) -> Option<String> {
    let trimmed = configured.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Format the string to insert at the end of the composer for `transcript`.
pub(super) fn transcript_insertion(existing: &str, transcript: &str) -> String {
    let trimmed = transcript.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if existing.is_empty() || existing.chars().last().is_some_and(char::is_whitespace) {
        trimmed.to_string()
    } else {
        format!(" {trimmed}")
    }
}

/// Stop microphone capture and transcribe the WAV clip via SuperGlue.
pub(super) fn stop_and_transcribe(capture: VoiceCapture) -> Result<VoiceResult, String> {
    let clip = end_voice(capture).map_err(|error| capture_error_message(&error))?;
    let credentials = resolve_credentials();
    let provider = pick_transcription_provider(&credentials).ok_or_else(|| {
        "Add a SuperGlue gateway, OpenAI, Groq, or xAI key to transcribe voice.".to_string()
    })?;
    let runtime = voice_runtime()?;
    let wav = clip.wav().to_vec();
    let transcript = runtime.block_on(async move {
        let http = HttpClient::new_without_redirects(ClientConfig::default())
            .map_err(|_| "Could not build the transcription client.".to_string())?;
        transcribe(&http, &credentials, provider, CLIP_FILENAME, wav)
            .await
            .map_err(|error| transcribe_error_message(&error))
    })?;
    Ok(VoiceResult {
        text: transcript.text.trim().to_string(),
        truncated: clip.truncated(),
    })
}

/// Map a microphone capture failure to a safe window notice.
pub(super) fn capture_error_message(error: &VoiceError) -> String {
    match error {
        VoiceError::MicNone => "No default microphone input device was found.".to_string(),
        VoiceError::MicEmpty => "No speech was captured.".to_string(),
        VoiceError::MicMissing(_) => {
            "The selected microphone input device was not found.".to_string()
        }
        VoiceError::MicFormat => "The microphone audio format is not supported.".to_string(),
        VoiceError::MicRate | VoiceError::MicEncode => {
            "Could not encode the microphone recording.".to_string()
        }
        VoiceError::MicStart
        | VoiceError::MicThread
        | VoiceError::MicList(_)
        | VoiceError::MicOpen(_)
        | VoiceError::MicStartDetail(_) => "Could not access the microphone.".to_string(),
        VoiceError::GroqKey => {
            "Add a SuperGlue gateway, OpenAI, Groq, or xAI key to transcribe voice.".to_string()
        }
        VoiceError::GroqClient
        | VoiceError::GroqReach
        | VoiceError::GroqFailed(_)
        | VoiceError::GroqUnreadable
        | VoiceError::GroqUnexpected => "Voice transcription failed.".to_string(),
    }
}

fn transcribe_error_message(error: &TranscribeError) -> String {
    match error {
        TranscribeError::FileTooLarge { .. } => {
            "The voice recording is too long to transcribe.".to_string()
        }
        TranscribeError::Credentials(_) => {
            "Add a SuperGlue gateway, OpenAI, Groq, or xAI key to transcribe voice.".to_string()
        }
        TranscribeError::UnsupportedProvider(_)
        | TranscribeError::UnsupportedProviderName
        | TranscribeError::BadFilename => "The transcription request is not supported.".to_string(),
        TranscribeError::Serde(_) => {
            "Voice transcription returned an invalid response.".to_string()
        }
        TranscribeError::Http(http_error) => match http_error {
            HttpError::StreamTimeout { .. } => "Voice transcription timed out.".to_string(),
            HttpError::Unsuccessful { status, .. } => {
                format!("Voice transcription failed (HTTP {}).", status.as_u16())
            }
            HttpError::InvalidJson(_) | HttpError::SseParse(_) => {
                "Voice transcription returned an invalid response.".to_string()
            }
            HttpError::Reqwest(_)
            | HttpError::RetriesExhausted { .. }
            | HttpError::RateLimit(_) => "Could not reach the transcription service.".to_string(),
        },
    }
}

fn voice_runtime() -> Result<&'static Runtime, String> {
    static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
    let result = RUNTIME.get_or_init(|| {
        RuntimeBuilder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("mancer-voice-http")
            .build()
            .map_err(|_| "Could not start the voice transcription runtime.".to_string())
    });
    match result {
        Ok(runtime) => Ok(runtime),
        Err(message) => Err(message.clone()),
    }
}

fn resolve_credentials() -> ProviderCredentials {
    resolve_credentials_with(
        ProviderCredentials::from_env(),
        env_non_empty(GATEWAY_URL_ENV),
        env_non_empty(GATEWAY_KEY_ENV),
        &credentials_path(),
    )
}

fn resolve_credentials_with(
    mut creds: ProviderCredentials,
    env_gateway_url: Option<String>,
    env_gateway_key: Option<String>,
    credentials_file: &Path,
) -> ProviderCredentials {
    let has_env_gateway_key = env_gateway_key.is_some();
    if let (Some(url), Some(key)) = (env_gateway_url, env_gateway_key)
        && allowed_gateway_url(&url)
    {
        creds.set_gateway(url, key);
    }
    if creds.uses_gateway() || pick_transcription_provider(&creds).is_some() {
        return creds;
    }

    let stored = load_credentials_file(credentials_file);
    if !has_env_gateway_key
        && let (Some(url), Some(key)) = (stored.gateway_url, stored.gateway_key)
        && allowed_gateway_url(&url)
    {
        creds.set_gateway(url, key);
        return creds;
    }
    if let Some(key) = stored.openai {
        creds.insert_key(ProviderId::OpenAi, key);
    }
    creds
}

fn credentials_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".mancer").join("credentials")
}

fn env_non_empty(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn load_credentials_file(path: &Path) -> StoredCredentials {
    let Ok(text) = fs::read_to_string(path) else {
        return StoredCredentials::default();
    };
    let mut stored = StoredCredentials::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match name.trim() {
            OPENAI_KEY => stored.openai = Some(value.to_string()),
            GATEWAY_URL_ENV => stored.gateway_url = Some(value.to_string()),
            GATEWAY_KEY_ENV => stored.gateway_key = Some(value.to_string()),
            _ => {}
        }
    }
    stored
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use superglue::providers::api_key_id;

    fn temp_credentials(name: &str, body: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mancer-ui-voice-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        if let Err(err) = fs::create_dir_all(&dir) {
            panic!("failed to create temp dir: {err}");
        }
        let path = dir.join("credentials");
        if let Err(err) = fs::write(&path, body) {
            panic!("failed to write temp credentials: {err}");
        }
        path
    }

    #[test]
    fn allowed_gateway_url_restricts_to_https_and_loopback() {
        assert!(allowed_gateway_url("https://gateway.myharn.sh"));
        assert!(allowed_gateway_url("https://gateway.myharn.sh/v1"));
        assert!(allowed_gateway_url("http://127.0.0.1:8080"));
        assert!(allowed_gateway_url("http://localhost:8080/v1"));
        assert!(allowed_gateway_url("http://[::1]:8080"));

        assert!(!allowed_gateway_url(""));
        assert!(!allowed_gateway_url("https://"));
        assert!(!allowed_gateway_url("http://gateway.myharn.sh"));
        assert!(!allowed_gateway_url("http://169.254.169.254/v1"));
        assert!(!allowed_gateway_url("https://user:pass@gateway.myharn.sh"));
        assert!(!allowed_gateway_url("https://gateway.myharn.sh\n"));
        assert!(!allowed_gateway_url("file:///etc/passwd"));
    }

    #[test]
    fn provider_pick_prefers_gateway_then_openai_groq_xai() {
        let empty = ProviderCredentials::new();
        assert_eq!(pick_transcription_provider(&empty), None);

        let mut xai_only = ProviderCredentials::new();
        xai_only.insert_key(ProviderId::Xai, "xai-key");
        assert_eq!(
            pick_transcription_provider(&xai_only),
            Some(ProviderId::Xai)
        );

        let mut groq_and_xai = xai_only.clone();
        groq_and_xai.insert_key(ProviderId::Groq, "groq-key");
        assert_eq!(
            pick_transcription_provider(&groq_and_xai),
            Some(ProviderId::Groq)
        );

        let mut all_direct = groq_and_xai;
        all_direct.insert_key(ProviderId::OpenAi, "openai-key");
        assert_eq!(
            pick_transcription_provider(&all_direct),
            Some(ProviderId::OpenAi)
        );

        let mut gateway = ProviderCredentials::new();
        gateway.set_gateway("https://gateway.myharn.sh", "sgw-key");
        assert_eq!(
            pick_transcription_provider(&gateway),
            Some(ProviderId::OpenAi)
        );
    }

    #[test]
    fn credentials_prefer_env_gateway_then_env_provider_then_file() {
        let path = temp_credentials(
            "fallback",
            "OPENAI_API_KEY=file-openai\nSUPERGLUE_GATEWAY_URL=https://file.example\nSUPERGLUE_GATEWAY_KEY=file-gw\n",
        );

        let env_gw = resolve_credentials_with(
            ProviderCredentials::new(),
            Some("https://env.example".to_string()),
            Some("env-gw".to_string()),
            &path,
        );
        assert!(env_gw.uses_gateway());
        assert_eq!(
            env_gw.base_url_for(ProviderId::OpenAi),
            "https://env.example"
        );
        let expected_gw = {
            let mut creds = ProviderCredentials::new();
            creds.set_gateway("https://env.example", "env-gw");
            creds
                .key_for(ProviderId::OpenAi)
                .map(|key| api_key_id(&key))
                .ok()
        };
        assert_eq!(
            env_gw
                .key_for(ProviderId::OpenAi)
                .map(|key| api_key_id(&key))
                .ok(),
            expected_gw
        );

        let mut env_groq = ProviderCredentials::new();
        env_groq.insert_key(ProviderId::Groq, "env-groq");
        let resolved_env = resolve_credentials_with(env_groq, None, None, &path);
        assert!(!resolved_env.uses_gateway());
        assert_eq!(
            pick_transcription_provider(&resolved_env),
            Some(ProviderId::Groq)
        );

        let from_file_gw = resolve_credentials_with(ProviderCredentials::new(), None, None, &path);
        assert!(from_file_gw.uses_gateway());
        assert_eq!(
            from_file_gw.base_url_for(ProviderId::OpenAi),
            "https://file.example"
        );

        let openai_only_path = temp_credentials("openai-only", "OPENAI_API_KEY=file-openai\n");
        let from_file_openai =
            resolve_credentials_with(ProviderCredentials::new(), None, None, &openai_only_path);
        assert!(!from_file_openai.uses_gateway());
        assert_eq!(
            pick_transcription_provider(&from_file_openai),
            Some(ProviderId::OpenAi)
        );

        let bad_gw_path = temp_credentials(
            "bad-gw",
            "SUPERGLUE_GATEWAY_URL=http://evil.example\nSUPERGLUE_GATEWAY_KEY=file-gw\n",
        );
        let rejected_env = resolve_credentials_with(
            ProviderCredentials::new(),
            Some("http://evil.example".to_string()),
            Some("env-gw".to_string()),
            &bad_gw_path,
        );
        assert!(!rejected_env.uses_gateway());
        assert_eq!(pick_transcription_provider(&rejected_env), None);

        let rejected_file =
            resolve_credentials_with(ProviderCredentials::new(), None, None, &bad_gw_path);
        assert!(!rejected_file.uses_gateway());
        assert_eq!(pick_transcription_provider(&rejected_file), None);

        let _ = fs::remove_dir_all(path.parent().unwrap_or_else(|| Path::new(".")));
        let _ = fs::remove_dir_all(openai_only_path.parent().unwrap_or_else(|| Path::new(".")));
        let _ = fs::remove_dir_all(bad_gw_path.parent().unwrap_or_else(|| Path::new(".")));
    }

    #[test]
    fn transcript_insertion_adds_a_single_space_when_needed() {
        assert_eq!(transcript_insertion("", "  hello world  "), "hello world");
        assert_eq!(transcript_insertion("hello", "world"), " world");
        assert_eq!(transcript_insertion("hello ", "world"), "world");
        assert_eq!(transcript_insertion("hello\n", "world"), "world");
        assert_eq!(transcript_insertion("hello", "   "), "");
    }

    #[test]
    fn selected_device_name_treats_blank_as_system_default() {
        assert_eq!(selected_device_name(""), None);
        assert_eq!(selected_device_name("   "), None);
        assert_eq!(
            selected_device_name("  USB Audio Mic  "),
            Some("USB Audio Mic".to_string())
        );
    }
}
