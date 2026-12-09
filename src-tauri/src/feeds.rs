//! Feed fetching and parsing, OPML import/export, directory search.

use crate::db::{Db, FeedMeta, NewEpisode};
use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use reqwest::StatusCode;
use serde::Serialize;
use std::sync::Arc;

const MAX_DESC: usize = 24_000;

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn clean_html(s: &str) -> String {
    let cleaned = ammonia::Builder::default()
        .link_rel(Some("noopener noreferrer"))
        .clean(s)
        .to_string();
    clip(&cleaned, MAX_DESC)
}

/// Pulls a tag's text out of the channel header (before the first <item>), for the
/// few iTunes fields feed-rs doesn't surface.
fn channel_header(xml: &str) -> &str {
    let mut end = xml.find("<item").unwrap_or(xml.len().min(64_000));
    // A feed with no <item> (Atom) is cut at a fixed length, which may fall inside a letter.
    while !xml.is_char_boundary(end) {
        end -= 1;
    }
    &xml[..end]
}

fn itunes_image(header: &str) -> Option<String> {
    let i = header.find("<itunes:image")?;
    let rest = &header[i..];
    let close = rest.find('>')?;
    let tag = &rest[..close];
    let h = tag.find("href=")?;
    let q = tag[h + 5..].chars().next()?;
    let start = h + 6;
    let len = tag[start..].find(q)?;
    Some(tag[start..start + len].replace("&amp;", "&"))
}

fn itunes_text(header: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let i = header.find(&open)? + open.len();
    let j = header[i..].find(&format!("</{tag}>"))?;
    let raw = header[i..i + j].trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).unwrap_or(raw);
    Some(
        raw.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'"),
    )
}

fn xml_text(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).unwrap_or(raw);
    raw.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Podcasting 2.0 chapter files: maps each item's guid to the address in its
/// `<podcast:chapters url="…">` tag, which feed-rs doesn't surface.
fn chapter_links(xml: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    if !xml.contains("<podcast:chapters") {
        return out;
    }
    for item in xml.split("<item").skip(1) {
        let item = item.split("</item>").next().unwrap_or(item);
        let Some(i) = item.find("<podcast:chapters") else { continue };
        let tag = &item[i..];
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        let Some(u) = tag.find("url=") else { continue };
        let Some(q) = tag[u + 4..].chars().next().filter(|c| *c == '"' || *c == '\'') else { continue };
        let rest = &tag[u + 5..];
        let Some(end) = rest.find(q) else { continue };
        let url = xml_text(&rest[..end]);
        let Some(g) = item.find("<guid") else { continue };
        let after = &item[g..];
        let (Some(open), Some(close)) = (after.find('>'), after.find("</guid>")) else { continue };
        if open < close && url.starts_with("http") {
            out.insert(xml_text(&after[open + 1..close]), url);
        }
    }
    out
}

fn looks_like_media(url: &str, mime: Option<&str>) -> bool {
    if let Some(m) = mime {
        if m.starts_with("audio/") || m.starts_with("video/") {
            return true;
        }
    }
    let path = url.split('?').next().unwrap_or("").to_ascii_lowercase();
    [".mp3", ".m4a", ".m4b", ".aac", ".ogg", ".opus", ".mp4", ".wav", ".flac", ".oga"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

pub fn parse_feed(bytes: &[u8]) -> Result<(FeedMeta, Vec<NewEpisode>)> {
    let feed = feed_rs::parser::parse(bytes).map_err(|e| anyhow!("not a podcast feed ({e})"))?;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(200_000)]);
    let header = channel_header(&text);

    let image_url = itunes_image(header)
        .or_else(|| feed.logo.as_ref().map(|i| i.uri.clone()))
        .or_else(|| feed.icon.as_ref().map(|i| i.uri.clone()));
    let author = itunes_text(header, "itunes:author")
        .or_else(|| feed.authors.first().map(|a| a.name.clone()))
        .unwrap_or_default();
    let meta = FeedMeta {
        title: feed.title.as_ref().map(|t| t.content.trim().to_string()).unwrap_or_default(),
        author,
        description: feed
            .description
            .as_ref()
            .map(|d| clean_html(&d.content))
            .unwrap_or_default(),
        image_url,
        link: feed.links.iter().find(|l| l.rel.as_deref() != Some("self")).map(|l| l.href.clone()),
    };

    let chapters = chapter_links(&String::from_utf8_lossy(bytes));
    let mut items = Vec::with_capacity(feed.entries.len());
    for e in feed.entries {
        let mut url = None;
        let mut mime = None;
        let mut size = None;
        let mut duration = None;
        let mut image = None;
        for m in &e.media {
            if duration.is_none() {
                duration = m.duration.map(|d| d.as_secs_f64());
            }
            if image.is_none() {
                image = m.thumbnails.first().map(|t| t.image.uri.clone());
            }
            for c in &m.content {
                if url.is_some() {
                    break;
                }
                if let Some(u) = &c.url {
                    let ct = c.content_type.as_ref().map(|t| t.to_string());
                    if looks_like_media(u.as_str(), ct.as_deref()) {
                        url = Some(u.to_string());
                        mime = ct;
                        size = c.size.map(|s| s as i64).filter(|s| *s > 0);
                        if duration.is_none() {
                            duration = c.duration.map(|d| d.as_secs_f64());
                        }
                    }
                }
            }
        }
        // Atom-style enclosure links.
        if url.is_none() {
            if let Some(l) = e.links.iter().find(|l| {
                l.rel.as_deref() == Some("enclosure") && looks_like_media(&l.href, l.media_type.as_deref())
            }) {
                url = Some(l.href.clone());
                mime = l.media_type.clone();
                size = l.length.map(|s| s as i64);
            }
        }
        let Some(url) = url else { continue };
        let description = e
            .content
            .as_ref()
            .and_then(|c| c.body.clone())
            .or_else(|| e.summary.as_ref().map(|s| s.content.clone()))
            .or_else(|| e.media.iter().find_map(|m| m.description.as_ref().map(|d| d.content.clone())))
            .unwrap_or_default();
        let pub_date = e.published.or(e.updated).map(|d| d.timestamp()).unwrap_or(0);
        let title = e
            .title
            .as_ref()
            .map(|t| t.content.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Untitled episode".into());
        items.push(NewEpisode {
            chapters_url: chapters.get(e.id.trim()).cloned(),
            guid: e.id,
            title,
            description: clean_html(&description),
            pub_date,
            duration: duration.filter(|d| *d > 0.0),
            url,
            mime,
            size,
            image_url: image,
            link: e.links.iter().find(|l| l.rel.as_deref() != Some("enclosure")).map(|l| l.href.clone()),
        });
    }
    Ok((meta, items))
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Undertone/", env!("CARGO_PKG_VERSION"), " (desktop podcast player)"))
        .connect_timeout(std::time::Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::limited(12))
        .pool_max_idle_per_host(4)
        .build()
        .expect("http client")
}

/// Fetches and stores one feed. Returns new episode count.
pub async fn refresh_one(
    http: &reqwest::Client,
    db: &Db,
    id: i64,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<usize> {
    let mut req = http.get(url).timeout(std::time::Duration::from_secs(45));
    if let Some(e) = etag {
        req = req.header(IF_NONE_MATCH, e);
    }
    if let Some(l) = last_modified {
        req = req.header(IF_MODIFIED_SINCE, l);
    }
    let resp = req.send().await.context("couldn't reach the feed")?;
    if resp.status() == StatusCode::NOT_MODIFIED {
        db.mark_checked(id, None)?;
        return Ok(0);
    }
    if !resp.status().is_success() {
        return Err(anyhow!("the feed returned HTTP {}", resp.status().as_u16()));
    }
    let new_etag = resp.headers().get(ETAG).and_then(|v| v.to_str().ok()).map(String::from);
    let new_lm = resp.headers().get(LAST_MODIFIED).and_then(|v| v.to_str().ok()).map(String::from);
    let bytes = resp.bytes().await.context("the feed download was cut off")?;
    let (meta, items) = tokio::task::spawn_blocking(move || parse_feed(&bytes)).await??;
    let fresh = db.store_feed(id, &meta, new_etag.as_deref(), new_lm.as_deref(), &items)?;
    if !fresh.is_empty() {
        // Podcasts set to queue their new episodes: oldest first, so they play in order.
        // Not those another PC has already played, or taken out of Up next.
        let mode = db.auto_queue_mode(id)?;
        let fresh_for_queue = if mode > 0 { db.not_dealt_with(&fresh)? } else { Vec::new() };
        match mode {
            1 => db.queue_add_many(&fresh_for_queue, false)?,
            2 => db.queue_add_many(&fresh_for_queue, true)?,
            _ => {}
        }
    }
    Ok(fresh.len())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RefreshProgress {
    pub done: usize,
    pub total: usize,
    pub new_episodes: usize,
    pub failed: usize,
    pub running: bool,
}

pub async fn refresh_many(
    http: reqwest::Client,
    db: Arc<Db>,
    targets: Vec<(i64, String, Option<String>, Option<String>)>,
    progress: impl Fn(RefreshProgress) + Send + Sync + 'static,
) -> RefreshProgress {
    let total = targets.len();
    let mut p = RefreshProgress { done: 0, total, new_episodes: 0, failed: 0, running: true };
    progress(p.clone());
    let mut stream = futures_util::stream::iter(targets.into_iter().map(|(id, url, etag, lm)| {
        let http = http.clone();
        let db = db.clone();
        async move {
            let r = refresh_one(&http, &db, id, &url, etag.as_deref(), lm.as_deref()).await;
            if let Err(e) = &r {
                // By its number, not its address: a private feed's address is its key.
                let why = crate::logger::sites_only(&format!("{e:#}"));
                log::info!("feed {id} failed: {why}");
                let _ = db.mark_checked(id, Some(&why));
            }
            r
        }
    }))
    .buffer_unordered(10);
    let mut last_emit = std::time::Instant::now();
    while let Some(r) = stream.next().await {
        p.done += 1;
        match r {
            Ok(n) => p.new_episodes += n,
            Err(_) => p.failed += 1,
        }
        if last_emit.elapsed().as_millis() > 250 || p.done == total {
            progress(p.clone());
            last_emit = std::time::Instant::now();
        }
    }
    p.running = false;
    log::info!("refreshed {} feeds: {} new episodes, {} failed", p.total, p.new_episodes, p.failed);
    progress(p.clone());
    p
}

// ---------- OPML ----------

pub fn parse_opml(xml: &str) -> Result<Vec<(String, String)>> {
    let doc = roxmltree::Document::parse(xml.trim_start()).context("that file isn't valid OPML")?;
    let mut out = Vec::new();
    for n in doc.descendants().filter(|n| n.has_tag_name("outline")) {
        let url = n
            .attributes()
            .find(|a| a.name().eq_ignore_ascii_case("xmlUrl"))
            .map(|a| a.value().trim().to_string());
        if let Some(url) = url.filter(|u| u.starts_with("http")) {
            let title = n.attribute("title").or(n.attribute("text")).unwrap_or("").to_string();
            out.push((title, url));
        }
    }
    Ok(out)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn build_opml(feeds: &[(String, String)]) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<opml version=\"2.0\">\n  <head>\n    <title>Undertone subscriptions</title>\n  </head>\n  <body>\n",
    );
    for (title, url) in feeds {
        s.push_str(&format!(
            "    <outline type=\"rss\" text=\"{t}\" title=\"{t}\" xmlUrl=\"{u}\"/>\n",
            t = xml_escape(title),
            u = xml_escape(url)
        ));
    }
    s.push_str("  </body>\n</opml>\n");
    s
}

// ---------- directory ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryResult {
    pub title: String,
    pub author: String,
    pub feed_url: String,
    pub artwork: Option<String>,
    pub subscribed: bool,
}

pub async fn search_directory(http: &reqwest::Client, term: &str) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut u = url::Url::parse("https://itunes.apple.com/search")?;
    u.query_pairs_mut()
        .append_pair("media", "podcast")
        .append_pair("entity", "podcast")
        .append_pair("limit", "25")
        .append_pair("term", term);
    let v: serde_json::Value = http
        .get(u)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?
        .json()
        .await?;
    let mut out = Vec::new();
    for r in v["results"].as_array().into_iter().flatten() {
        let Some(feed) = r["feedUrl"].as_str() else { continue };
        out.push((
            r["collectionName"].as_str().unwrap_or("").to_string(),
            r["artistName"].as_str().unwrap_or("").to_string(),
            feed.to_string(),
            r["artworkUrl600"].as_str().or(r["artworkUrl100"].as_str()).map(String::from),
        ));
    }
    Ok(out)
}
