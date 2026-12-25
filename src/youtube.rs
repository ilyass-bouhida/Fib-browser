//! YouTube watch URL parser and lightweight stream resolver.
//!
//! Resolves direct playable video+audio URLs (HLS or progressive MP4) using
//! YouTube's InnerTube player API over WinHTTP, with an optional `yt-dlp`
//! fallback if installed on the system. Zero browser engine overhead.

use std::process::Command;

use serde_json::{Value, json};

const PLAYER_ENDPOINT: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const SEARCH_ENDPOINT: &str = "https://www.youtube.com/youtubei/v1/search?prettyPrint=false";
const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// A video card returned by native YouTube search.
#[derive(Clone, Debug)]
pub struct VideoItem {
    pub id: String,
    pub title: String,
    pub author: String,
    pub duration: String,
    pub views: String,
}

/// Returns true if `url` is a YouTube page (home, search, channel, feed, or video).
pub fn is_youtube_host(url: &str) -> bool {
    let Some(parsed) = crate::http::parse(url) else { return false };
    matches!(
        parsed.host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "www.youtube-nocookie.com"
            | "youtu.be"
            | "www.youtu.be"
    )
}

/// Extracts `search_query` from a YouTube search URL, if present.
pub fn search_query(url: &str) -> Option<String> {
    let parsed = crate::http::parse(url)?;
    let (_, query) = parsed.path.split_once('?')?;
    for pair in query.split('#').next().unwrap_or("").split('&') {
        if let Some(val) = pair.strip_prefix("search_query=") {
            return Some(url_decode(val));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Searches YouTube natively via InnerTube (no WebView2, no login required).
pub fn search(query: &str) -> Result<Vec<VideoItem>, String> {
    let q = if query.trim().is_empty() { "4k nature documentary" } else { query.trim() };
    let payload = json!({
        "query": q,
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250310.01.00",
                "hl": "en",
                "gl": "US"
            }
        }
    });
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let headers = [
        ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"),
        ("X-YouTube-Client-Name", "1"),
        ("X-YouTube-Client-Version", "2.20250310.01.00"),
    ];
    let bytes = crate::http::post_json(SEARCH_ENDPOINT, &headers, &body, MAX_RESPONSE_BYTES)?;
    let root: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid search json: {e}"))?;

    let mut items = Vec::new();
    collect_video_renderers(&root, &mut items);
    if items.is_empty() {
        return Err("No videos found".to_string());
    }
    Ok(items)
}

fn collect_video_renderers(val: &Value, out: &mut Vec<VideoItem>) {
    if out.len() >= 24 {
        return;
    }
    match val {
        Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer") {
                if let Some(id) = vr["videoId"].as_str().filter(|s| valid_id(s)) {
                    let title = text_of(&vr["title"]);
                    let author = text_of(&vr["ownerText"]);
                    let duration = text_of(&vr["lengthText"]);
                    let views = text_of(&vr["shortViewCountText"]);
                    if !title.is_empty() && !out.iter().any(|x| x.id == id) {
                        out.push(VideoItem { id: id.to_string(), title, author, duration, views });
                    }
                }
                return;
            }
            for v in map.values() {
                collect_video_renderers(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_video_renderers(v, out);
            }
        }
        _ => {}
    }
}

fn text_of(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.to_string();
    }
    if let Some(runs) = v["runs"].as_array() {
        let mut s = String::new();
        for r in runs {
            if let Some(t) = r["text"].as_str() {
                s.push_str(t);
            }
        }
        return s;
    }
    String::new()
}

/// A resolved playable YouTube stream.
#[derive(Clone, Debug)]
pub struct ResolvedStream {
    pub title: String,
    pub author: String,
    pub stream_url: String,
    pub quality_label: String,
    pub duration_secs: f64,
}

/// Extracts a YouTube 11-character video ID from a watch, shorts, embed, or
/// `youtu.be` URL. Returns `None` for non-video URLs (home, search, channel).
pub fn video_id(url: &str) -> Option<String> {
    let parsed = crate::http::parse(url)?;
    let host = parsed.host.as_str();
    let is_yt = matches!(
        host,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "www.youtube-nocookie.com"
    );
    let is_short_host = host == "youtu.be" || host == "www.youtu.be";
    if !is_yt && !is_short_host {
        return None;
    }

    let (path, query) = match parsed.path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (parsed.path.as_str(), None),
    };
    let path = path.split('#').next().unwrap_or(path);

    if is_short_host {
        let seg = path.trim_start_matches('/').split('/').next()?;
        return valid_id(seg).then(|| seg.to_string());
    }

    if path == "/watch" {
        let q = query?.split('#').next().unwrap_or("");
        for pair in q.split('&') {
            if let Some(val) = pair.strip_prefix("v=") {
                let id = val.split('&').next().unwrap_or(val);
                if valid_id(id) {
                    return Some(id.to_string());
                }
            }
        }
        return None;
    }

    for prefix in ["/shorts/", "/embed/", "/live/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            let seg = rest.split('/').next()?;
            if valid_id(seg) {
                return Some(seg.to_string());
            }
        }
    }

    None
}

fn valid_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Resolves a playable stream URL for `video_id`.
///
/// Tries InnerTube clients that return direct HLS manifests or progressive MP4
/// streams (playable natively by Windows Media Foundation without cipher
/// decryption), then falls back to `yt-dlp` if present on `PATH`.
pub fn resolve(video_id: &str) -> Result<ResolvedStream, String> {
    // 1. Prefer yt-dlp when installed (handles YouTube's daily signature / PO-token
    //    changes reliably, then exits immediately so runtime RAM overhead is 0 MB).
    if let Ok(stream) = resolve_yt_dlp(video_id) {
        return Ok(stream);
    }

    // 2. Pure-Rust InnerTube fallback (zero external dependencies).
    let clients = [
        (
            "IOS",
            "20.10.4",
            "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
            Some(("iPhone16,2", "iOS", "18.3.2.22D82")),
        ),
        (
            "ANDROID_VR",
            "1.61.48",
            "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            Some(("Quest 3", "Android", "12L")),
        ),
        (
            "ANDROID",
            "19.44.38",
            "com.google.android.youtube/19.44.38 (Linux; U; Android 14) gzip",
            Some(("Pixel 8", "Android", "14")),
        ),
    ];

    let mut errors = Vec::new();
    for (name, ver, ua, dev) in clients {
        match resolve_innertube(video_id, name, ver, ua, dev) {
            Ok(stream) => return Ok(stream),
            Err(e) => errors.push(e),
        }
    }

    let summary = errors.last().map(String::as_str).unwrap_or("unknown error");
    Err(format!(
        "Could not resolve stream ({summary}). Install yt-dlp or click WebView to open normally."
    ))
}

fn resolve_innertube(
    video_id: &str,
    client_name: &str,
    client_version: &str,
    user_agent: &str,
    device: Option<(&str, &str, &str)>,
) -> Result<ResolvedStream, String> {
    let mut client = json!({
        "clientName": client_name,
        "clientVersion": client_version,
        "hl": "en",
        "gl": "US",
    });
    if let Some((model, os_name, os_version)) = device {
        client["deviceModel"] = json!(model);
        client["osName"] = json!(os_name);
        client["osVersion"] = json!(os_version);
    }
    let payload = json!({
        "videoId": video_id,
        "context": { "client": client },
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let headers = [
        ("User-Agent", user_agent),
        ("X-YouTube-Client-Name", client_id_header(client_name)),
        ("X-YouTube-Client-Version", client_version),
    ];
    let bytes = crate::http::post_json(PLAYER_ENDPOINT, &headers, &body, MAX_RESPONSE_BYTES)?;
    let root: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid json: {e}"))?;

    let status = root["playabilityStatus"]["status"].as_str().unwrap_or("");
    if status != "OK" {
        let reason = root["playabilityStatus"]["reason"].as_str().unwrap_or(status);
        return Err(format!("{client_name}: {reason}"));
    }

    let details = &root["videoDetails"];
    let title = details["title"].as_str().unwrap_or("YouTube").to_string();
    let author = details["author"].as_str().unwrap_or("").to_string();
    let duration_secs = details["lengthSeconds"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);

    let streaming = &root["streamingData"];

    // Prefer HLS manifest when available (adaptive up to 1080p, native in Windows Media Foundation).
    if let Some(hls) = streaming["hlsManifestUrl"].as_str().filter(|u| u.starts_with("https://")) {
        return Ok(ResolvedStream {
            title,
            author,
            stream_url: hls.to_string(),
            quality_label: "Auto HLS".to_string(),
            duration_secs,
        });
    }

    // Otherwise pick the highest-resolution muxed MP4 progressive format (H.264 + AAC).
    if let Some(formats) = streaming["formats"].as_array() {
        let mut best: Option<(u64, String, String)> = None;
        for f in formats {
            let Some(url) = f["url"].as_str().filter(|u| u.starts_with("https://")) else {
                continue;
            };
            let mime = f["mimeType"].as_str().unwrap_or("");
            if !mime.contains("video/mp4") {
                continue;
            }
            let height = f["height"].as_u64().unwrap_or(0);
            let label = f["qualityLabel"].as_str().unwrap_or("MP4").to_string();
            if best.as_ref().is_none_or(|(h, _, _)| height > *h) {
                best = Some((height, url.to_string(), label));
            }
        }
        if let Some((_, stream_url, quality_label)) = best {
            return Ok(ResolvedStream {
                title,
                author,
                stream_url,
                quality_label,
                duration_secs,
            });
        }
    }

    Err(format!("{client_name}: no direct stream url"))
}

fn client_id_header(client_name: &str) -> &'static str {
    match client_name {
        "IOS" => "5",
        "ANDROID_VR" => "28",
        "ANDROID" => "3",
        _ => "1",
    }
}

fn yt_dlp_binary() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("yt-dlp.exe");
        if beside.is_file() {
            return beside;
        }
    }
    std::path::PathBuf::from("yt-dlp")
}

fn resolve_yt_dlp(video_id: &str) -> Result<ResolvedStream, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let watch_url = format!("https://www.youtube.com/watch?v={video_id}");
    let output = Command::new(yt_dlp_binary())
        .args([
            "--no-playlist",
            "--no-warnings",
            "-f",
            "18/22/b[ext=mp4]/b",
            "--print",
            "%(title)s\n%(uploader)s\n%(duration)s\n%(resolution)s\n%(url)s",
            &watch_url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("yt-dlp not available: {e}"))?;

    if !output.status.success() {
        return Err("yt-dlp failed".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let title = lines.next().unwrap_or("YouTube").trim().to_string();
    let author = lines.next().unwrap_or("").trim().to_string();
    let duration_secs = lines.next().and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.0);
    let res = lines.next().unwrap_or("MP4").trim().to_string();
    let stream_url = lines.next().unwrap_or("").trim().to_string();
    if !stream_url.starts_with("http") {
        return Err("yt-dlp returned no url".into());
    }
    let quality_label = if res.is_empty() || res == "NA" { "MP4".to_string() } else { res };
    Ok(ResolvedStream { title, author, stream_url, quality_label, duration_secs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_video_ids() {
        assert_eq!(video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://youtu.be/dQw4w9WgXcQ?t=42").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://www.youtube.com/shorts/dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://m.youtube.com/watch?list=PL123&v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://www.youtube.com/"), None);
        assert_eq!(video_id("https://www.youtube.com/results?search_query=rust"), None);
        assert_eq!(video_id("https://example.com/watch?v=dQw4w9WgXcQ"), None);
    }
}
