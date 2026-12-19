//! Cómo se habla con yt-dlp: argumentos de cada orden y lectura de lo que imprime.
//!
//! Con `--progress-template` y `--print`, yt-dlp escribe líneas con prefijo `@@` que se leen sin
//! ambigüedad (el progreso de descarga sale por stdout y el de posprocesado por stderr).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::job::{DownloadOptions, Meta};
use crate::config::{AudioFormat, AudioQuality};

#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub yt_dlp: PathBuf,
    /// Carpeta con ffmpeg.exe y ffprobe.exe.
    pub ffmpeg_dir: Option<PathBuf>,
    pub deno: Option<PathBuf>,
}

/// Recorta la portada al cuadrado del lado menor (receta habitual con yt-dlp).
const SQUARE_COVER: &str = "ThumbnailsConvertor+ffmpeg_o:-c:v mjpeg -qmin 1 -qscale:v 1 \
     -vf crop=\"'if(gt(ih,iw),iw,ih)':'if(gt(iw,ih),ih,iw)'\"";

fn common_args(args: &mut Vec<OsString>, tools: &ToolPaths) {
    args.extend(["--ignore-config".into(), "--no-color".into()]);
    if let Some(dir) = &tools.ffmpeg_dir {
        args.extend(["--ffmpeg-location".into(), dir.into()]);
    }
    if let Some(deno) = &tools.deno {
        let mut runtime = OsString::from("deno:");
        runtime.push(deno);
        args.extend(["--js-runtimes".into(), runtime]);
    }
}

pub fn download_args(url: &str, opts: &DownloadOptions, tools: &ToolPaths, temp_dir: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    common_args(&mut a, tools);
    let s = |v: &str| OsString::from(v);
    a.extend([s("--no-playlist"), s("--no-mtime"), s("--trim-filenames"), s("150")]);
    a.extend([s("-f"), s("bestaudio/best"), s("-x")]);
    if let Some(format) = audio_format_arg(opts.format) {
        a.extend([s("--audio-format"), s(format)]);
    }
    if opts.format.has_quality() {
        a.extend([s("--audio-quality"), s(audio_quality_arg(opts.quality))]);
    }
    if opts.embed_metadata {
        // Los canales automáticos de música se llaman "Artista - Topic".
        a.extend([s("--replace-in-metadata"), s("uploader,channel"), s(" - Topic$"), s("")]);
        a.push(s("--embed-metadata"));
    }
    if opts.embed_thumbnail && opts.format != AudioFormat::Wav {
        a.extend([s("--embed-thumbnail"), s("--convert-thumbnails"), s("jpg")]);
        if opts.square_cover {
            a.extend([s("--ppa"), s(SQUARE_COVER)]);
        }
    }
    let mut temp = OsString::from("temp:");
    temp.push(temp_dir);
    a.extend([s("-P"), opts.output_dir.clone().into(), s("-P"), temp]);
    a.extend([s("-o"), format!("{}.%(ext)s", opts.template).into()]);
    a.extend([
        s("--quiet"),
        s("--progress"),
        s("--newline"),
        s("--progress-template"),
        s("download:@@P %(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s"),
        s("--progress-template"),
        s("postprocess:@@PP %(progress.postprocessor)s|%(progress.status)s"),
        s("--print"),
        s("before_dl:@@META %(.{id,title,uploader,channel,artist,track,duration})j"),
        s("--print"),
        s("after_move:@@DONE %(filepath)s"),
    ]);
    a.push(s(url));
    a
}

/// Lista o canal sin entrar en cada vídeo: rápido y no necesita resolver el JavaScript de YouTube.
pub fn playlist_args(url: &str, tools: &ToolPaths) -> Vec<OsString> {
    let mut a = Vec::new();
    common_args(&mut a, tools);
    a.extend(["--flat-playlist".into(), "-J".into(), "--quiet".into(), "--no-warnings".into(), url.into()]);
    a
}

fn audio_format_arg(format: AudioFormat) -> Option<&'static str> {
    Some(match format {
        AudioFormat::Mp3 => "mp3",
        AudioFormat::M4a => "m4a",
        AudioFormat::Opus => "opus",
        AudioFormat::Flac => "flac",
        AudioFormat::Wav => "wav",
        AudioFormat::Ogg => "vorbis",
        AudioFormat::Original => return None,
    })
}

fn audio_quality_arg(quality: AudioQuality) -> &'static str {
    match quality {
        AudioQuality::Best => "0",
        AudioQuality::K320 => "320K",
        AudioQuality::K256 => "256K",
        AudioQuality::K192 => "192K",
        AudioQuality::K128 => "128K",
    }
}

// ---------------------------------------------------------------- salida

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Progress { downloaded: u64, total: Option<u64>, speed: Option<f64>, eta: Option<u64>, finished: bool },
    Post { processor: String, finished: bool },
    Meta(Meta),
    Done(PathBuf),
    Error(String),
    Warning(String),
    Other,
}

pub fn parse_line(line: &str) -> Line {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix("@@P ") {
        let f: Vec<&str> = rest.split('|').collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
        return Line::Progress {
            finished: f.first() == Some(&"finished"),
            downloaded: num(1).unwrap_or(0.0) as u64,
            total: num(2).or(num(3)).map(|t| t as u64),
            speed: num(4),
            eta: num(5).map(|e| e as u64),
        };
    }
    if let Some(rest) = line.strip_prefix("@@PP ") {
        let (processor, status) = rest.split_once('|').unwrap_or((rest, ""));
        return Line::Post { processor: processor.to_string(), finished: status == "finished" };
    }
    if let Some(json) = line.strip_prefix("@@META ") {
        return serde_json::from_str::<RawMeta>(json).map(|m| Line::Meta(m.into())).unwrap_or(Line::Other);
    }
    if let Some(path) = line.strip_prefix("@@DONE ") {
        return Line::Done(PathBuf::from(path));
    }
    if let Some(msg) = line.strip_prefix("ERROR: ") {
        return Line::Error(strip_extractor_prefix(msg).to_string());
    }
    if let Some(msg) = line.strip_prefix("WARNING: ") {
        return Line::Warning(msg.to_string());
    }
    Line::Other
}

#[derive(Deserialize)]
struct RawMeta {
    title: Option<String>,
    track: Option<String>,
    artist: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    duration: Option<f64>,
}

impl From<RawMeta> for Meta {
    fn from(m: RawMeta) -> Self {
        Meta {
            title: m.track.filter(|_| m.artist.is_some()).map(|t| format!("{} - {t}", m.artist.clone().unwrap_or_default())).or(m.title),
            channel: m.channel.or(m.uploader).map(|c| c.trim_end_matches(" - Topic").to_string()),
            duration: m.duration,
        }
    }
}

/// `[youtube] dQw4w9WgXcQ: Video unavailable` → `Video unavailable`
fn strip_extractor_prefix(msg: &str) -> &str {
    if msg.starts_with('[')
        && let Some(end) = msg.find("] ")
    {
        let rest = &msg[end + 2..];
        return match rest.split_once(": ") {
            Some((id, tail)) if !id.contains(' ') => tail,
            _ => rest,
        };
    }
    msg
}

/// Traduce los errores más frecuentes de yt-dlp a algo que se entienda.
pub fn friendly_error(detail: &str) -> String {
    let d = detail.to_lowercase();
    let known: &[(&[&str], &str)] = &[
        (&["private video"], "El vídeo es privado."),
        (&["confirm your age", "age-restricted", "inappropriate for some users"], "Tiene restricción de edad: hace falta iniciar sesión."),
        (&["not a bot"], "YouTube pide confirmar que no eres un bot. Prueba más tarde."),
        (&["members-only", "join this channel"], "Es solo para miembros del canal."),
        (&["video unavailable", "this video is unavailable", "video has been removed"], "El vídeo no está disponible."),
        (&["not available in your country", "geo restrict", "blocked it in your country"], "No está disponible en tu país."),
        (&["premieres in", "live event will begin", "is upcoming"], "Todavía no se ha estrenado."),
        (&["http error 403", "403: forbidden"], "YouTube rechazó la descarga (403). Actualizar yt-dlp suele arreglarlo."),
        (&["http error 429", "too many requests"], "Demasiadas descargas seguidas: YouTube pide esperar un rato."),
        (&["unable to download webpage", "getaddrinfo", "timed out", "connection reset", "network is unreachable"], "Problema de conexión. Revisa internet y reinténtalo."),
        (&["ffmpeg not found", "ffprobe not found", "ffmpeg is not installed"], "Falta ffmpeg."),
        (&["no space left", "errno 28"], "No queda espacio en el disco."),
        (&["permission denied", "errno 13"], "No se puede escribir en la carpeta de destino."),
        (&["requested format is not available"], "No hay pista de audio disponible."),
    ];
    for (needles, message) in known {
        if needles.iter().any(|n| d.contains(n)) {
            return (*message).to_string();
        }
    }
    let first = detail.lines().next().unwrap_or(detail);
    if first.chars().count() > 140 { format!("{}…", first.chars().take(140).collect::<String>()) } else { first.to_string() }
}

// ---------------------------------------------------------------- listas

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistEntry {
    pub id: String,
    pub url: String,
    pub meta: Meta,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub title: Option<String>,
    pub entries: Vec<PlaylistEntry>,
    /// Vídeos privados o borrados que se han saltado.
    pub skipped: usize,
}

#[derive(Deserialize)]
struct RawPlaylist {
    title: Option<String>,
    #[serde(default)]
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    id: Option<String>,
    title: Option<String>,
    duration: Option<f64>,
    channel: Option<String>,
    uploader: Option<String>,
}

pub fn parse_playlist(json: &str) -> anyhow::Result<Playlist> {
    let raw: RawPlaylist = serde_json::from_str(json)?;
    let mut skipped = 0;
    let entries = raw
        .entries
        .into_iter()
        .filter_map(|e| {
            let id = e.id.filter(|id| crate::links::is_video_id(id));
            let hidden = matches!(e.title.as_deref(), Some("[Private video]" | "[Deleted video]"));
            match id {
                Some(id) if !hidden => Some(PlaylistEntry {
                    url: format!("https://www.youtube.com/watch?v={id}"),
                    id,
                    meta: Meta { title: e.title, channel: e.channel.or(e.uploader), duration: e.duration },
                }),
                _ => {
                    skipped += 1;
                    None
                }
            }
        })
        .collect();
    Ok(Playlist { title: raw.title, entries, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> ToolPaths {
        ToolPaths { yt_dlp: "yt-dlp.exe".into(), ffmpeg_dir: Some("C:\\ff".into()), deno: Some("C:\\d\\deno.exe".into()) }
    }

    fn opts(format: AudioFormat) -> DownloadOptions {
        DownloadOptions {
            format,
            quality: AudioQuality::K320,
            output_dir: "C:\\Música".into(),
            template: "%(title)s".into(),
            embed_metadata: true,
            embed_thumbnail: true,
            square_cover: true,
        }
    }

    fn strs(args: &[OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    #[test]
    fn mp3_args() {
        let a = strs(&download_args("URL", &opts(AudioFormat::Mp3), &tools(), Path::new("C:\\tmp")));
        assert!(has_pair(&a, "--audio-format", "mp3"));
        assert!(has_pair(&a, "--audio-quality", "320K"));
        assert!(has_pair(&a, "--js-runtimes", "deno:C:\\d\\deno.exe"));
        assert!(has_pair(&a, "--ffmpeg-location", "C:\\ff"));
        assert!(has_pair(&a, "-P", "C:\\Música"));
        assert!(has_pair(&a, "-P", "temp:C:\\tmp"));
        assert!(has_pair(&a, "-o", "%(title)s.%(ext)s"));
        assert!(a.contains(&"--embed-thumbnail".to_string()));
        assert!(has_pair(&a, "--ppa", SQUARE_COVER));
        assert_eq!(a.last().unwrap(), "URL");
    }

    #[test]
    fn lossless_and_original_args() {
        let flac = strs(&download_args("U", &opts(AudioFormat::Flac), &tools(), Path::new("t")));
        assert!(has_pair(&flac, "--audio-format", "flac"));
        assert!(!flac.contains(&"--audio-quality".to_string()));

        let original = strs(&download_args("U", &opts(AudioFormat::Original), &tools(), Path::new("t")));
        assert!(!original.contains(&"--audio-format".to_string()));

        let wav = strs(&download_args("U", &opts(AudioFormat::Wav), &tools(), Path::new("t")));
        assert!(!wav.contains(&"--embed-thumbnail".to_string()), "WAV no admite portada");
    }

    #[test]
    fn parses_real_output() {
        assert_eq!(
            parse_line("@@P downloading|130048|252182|NA|11515386.898159094|0"),
            Line::Progress { downloaded: 130048, total: Some(252182), speed: Some(11515386.898159094), eta: Some(0), finished: false }
        );
        assert_eq!(
            parse_line("@@P downloading|1024|NA|500000|NA|NA"),
            Line::Progress { downloaded: 1024, total: Some(500000), speed: None, eta: None, finished: false }
        );
        assert!(matches!(parse_line("@@P finished|252182|252182|NA|2493382.9|NA"), Line::Progress { finished: true, .. }));
        assert_eq!(parse_line("@@PP ExtractAudio|started"), Line::Post { processor: "ExtractAudio".into(), finished: false });
        assert_eq!(
            parse_line("@@DONE C:\\Música\\jawed - Me at the zoo.mp3\r\n"),
            Line::Done("C:\\Música\\jawed - Me at the zoo.mp3".into())
        );
        assert_eq!(parse_line("ERROR: [youtube] aaaaaaaaaaa: This video is unavailable"), Line::Error("This video is unavailable".into()));
        assert!(matches!(parse_line("WARNING: algo"), Line::Warning(_)));
        assert_eq!(parse_line("[download] cualquier cosa"), Line::Other);
    }

    #[test]
    fn parses_meta() {
        let line = r#"@@META {"id": "jNQXAC9IVRw", "title": "Me at the zoo", "uploader": "jawed", "channel": "jawed", "artist": null, "track": null, "duration": 19}"#;
        assert_eq!(
            parse_line(line),
            Line::Meta(Meta { title: Some("Me at the zoo".into()), channel: Some("jawed".into()), duration: Some(19.0) })
        );
        let music = r#"@@META {"title": "Song (Official Video)", "artist": "Band", "track": "Song", "channel": "Band - Topic", "duration": 200}"#;
        let Line::Meta(m) = parse_line(music) else { panic!() };
        assert_eq!(m.title.as_deref(), Some("Band - Song"));
        assert_eq!(m.channel.as_deref(), Some("Band"));
    }

    #[test]
    fn friendly_errors() {
        assert_eq!(friendly_error("This video is unavailable"), "El vídeo no está disponible.");
        assert_eq!(friendly_error("Private video. Sign in if you've been granted access"), "El vídeo es privado.");
        assert!(friendly_error("HTTP Error 403: Forbidden").contains("403"));
        assert_eq!(friendly_error("algo raro"), "algo raro");
    }

    #[test]
    fn parses_flat_playlist() {
        let json = r#"{"title": "Mi lista", "entries": [
            {"_type": "url", "id": "fOT0BUpITw8", "title": "Canción", "duration": 235, "channel": "Artista"},
            {"_type": "url", "id": "aaaaaaaaaaa", "title": "[Private video]"},
            {"_type": "url", "id": "UCxxxx", "title": "Una pestaña"}
        ]}"#;
        let p = parse_playlist(json).unwrap();
        assert_eq!(p.title.as_deref(), Some("Mi lista"));
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.entries[0].url, "https://www.youtube.com/watch?v=fOT0BUpITw8");
        assert_eq!(p.entries[0].meta.duration, Some(235.0));
        assert_eq!(p.skipped, 2);
    }
}
