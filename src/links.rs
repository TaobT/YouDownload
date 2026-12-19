//! Detecta y normaliza enlaces de YouTube / YouTube Music dentro de un texto pegado.

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkKind {
    Video,
    Playlist,
    Channel,
}

impl LinkKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Vídeo",
            Self::Playlist => "Lista",
            Self::Channel => "Canal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YoutubeLink {
    pub kind: LinkKind,
    /// ID del vídeo, de la lista o ruta del canal.
    pub id: String,
    /// URL normalizada que se le pasará a yt-dlp.
    pub url: String,
    /// Lista a la que pertenecía un vídeo (`watch?v=…&list=…`).
    pub playlist: Option<String>,
}

/// Extrae todos los enlaces válidos de `text`, sin duplicados y en orden de aparición.
pub fn extract(text: &str) -> Vec<YoutubeLink> {
    let mut seen = HashSet::new();
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '"' | '\'' | '<' | '>' | '|'))
        .filter_map(parse)
        .filter(|link| seen.insert(link.url.clone()))
        .collect()
}

/// Interpreta un único enlace. Devuelve `None` si no es de YouTube o no se reconoce.
pub fn parse(raw: &str) -> Option<YoutubeLink> {
    let raw = raw.trim().trim_end_matches(['.', ')', ']', '}', '!']);
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);

    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..host_end].to_ascii_lowercase();
    let after_host = &rest[host_end..];
    let (path_and_query, _fragment) = after_host.split_once('#').unwrap_or((after_host, ""));
    let (path, query) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let param = |key: &str| {
        query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
    };

    let host = host.strip_prefix("www.").unwrap_or(&host);
    let host = host.strip_prefix("m.").unwrap_or(host);
    let music = host == "music.youtube.com";
    let base = if music { "https://music.youtube.com" } else { "https://www.youtube.com" };

    let video = |id: &str, playlist: Option<String>| {
        is_video_id(id).then(|| YoutubeLink {
            kind: LinkKind::Video,
            id: id.to_string(),
            url: format!("{base}/watch?v={id}"),
            playlist: playlist.filter(|p| is_playlist_id(p)),
        })
    };

    match host {
        "youtu.be" => video(segments.first()?, param("list")),
        "youtube.com" | "music.youtube.com" | "youtube-nocookie.com" => match segments.as_slice() {
            ["watch", ..] => video(&param("v")?, param("list")),
            ["shorts" | "live" | "embed" | "v", id, ..] => video(id, None),
            ["playlist", ..] => {
                let id = param("list").filter(|p| is_playlist_id(p))?;
                Some(YoutubeLink {
                    kind: LinkKind::Playlist,
                    url: format!("{base}/playlist?list={id}"),
                    id,
                    playlist: None,
                })
            }
            [handle, ..] if handle.starts_with('@') && handle.len() > 1 => channel(handle),
            ["channel" | "c" | "user", name, ..] => channel(&format!("{}/{name}", segments[0])),
            _ => None,
        },
        _ => None,
    }
}

fn channel(path: &str) -> Option<YoutubeLink> {
    Some(YoutubeLink {
        kind: LinkKind::Channel,
        id: path.to_string(),
        url: format!("https://www.youtube.com/{path}"),
        playlist: None,
    })
}

pub fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_playlist_id(id: &str) -> bool {
    id.len() >= 10 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "dQw4w9WgXcQ";
    const LIST: &str = "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI";

    fn url(s: &str) -> String {
        parse(s).expect(s).url
    }

    #[test]
    fn video_forms() {
        let expected = format!("https://www.youtube.com/watch?v={ID}");
        for s in [
            format!("https://www.youtube.com/watch?v={ID}"),
            format!("http://youtube.com/watch?feature=share&v={ID}&t=42"),
            format!("youtube.com/watch?v={ID}"),
            format!("https://m.youtube.com/watch?v={ID}"),
            format!("https://youtu.be/{ID}"),
            format!("https://youtu.be/{ID}?si=abcdef"),
            format!("https://www.youtube.com/shorts/{ID}"),
            format!("https://www.youtube.com/live/{ID}?feature=share"),
            format!("https://www.youtube.com/embed/{ID}"),
            format!("https://www.youtube.com/watch?v={ID}#t=10"),
        ] {
            assert_eq!(url(&s), expected, "{s}");
        }
    }

    #[test]
    fn music_keeps_host() {
        assert_eq!(
            url(&format!("https://music.youtube.com/watch?v={ID}&feature=share")),
            format!("https://music.youtube.com/watch?v={ID}")
        );
    }

    #[test]
    fn video_inside_playlist() {
        let link = parse(&format!("https://www.youtube.com/watch?v={ID}&list={LIST}&index=3")).unwrap();
        assert_eq!(link.kind, LinkKind::Video);
        assert_eq!(link.playlist.as_deref(), Some(LIST));
    }

    #[test]
    fn playlist() {
        let link = parse(&format!("https://www.youtube.com/playlist?list={LIST}")).unwrap();
        assert_eq!(link.kind, LinkKind::Playlist);
        assert_eq!(link.url, format!("https://www.youtube.com/playlist?list={LIST}"));
    }

    #[test]
    fn channels() {
        assert_eq!(url("https://www.youtube.com/@SomeArtist/videos"), "https://www.youtube.com/@SomeArtist");
        assert_eq!(
            url("https://www.youtube.com/channel/UC1234567890abcdefghij"),
            "https://www.youtube.com/channel/UC1234567890abcdefghij"
        );
        assert_eq!(parse("https://www.youtube.com/@SomeArtist").unwrap().kind, LinkKind::Channel);
    }

    #[test]
    fn rejects_other_sites_and_bad_ids() {
        for s in [
            "https://vimeo.com/123456",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/feed/subscriptions",
            "https://notyoutube.com/watch?v=dQw4w9WgXcQ",
            "hola",
            "",
        ] {
            assert!(parse(s).is_none(), "{s}");
        }
    }

    #[test]
    fn extract_many_dedup_and_punctuation() {
        let text = format!(
            "Mira esto: https://youtu.be/{ID}, y esto (https://www.youtube.com/watch?v={ID}).\n\
             https://www.youtube.com/playlist?list={LIST}\nhttps://example.com"
        );
        let links = extract(&text);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, LinkKind::Video);
        assert_eq!(links[1].kind, LinkKind::Playlist);
    }
}
