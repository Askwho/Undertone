//! The window's one way into the library: `lib_call` runs a library command, and then
//! records what it changed for the PCs in step with this one (sync.rs).

use crate::syncdb::What;
use crate::{err, App, R};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

fn arg<T: serde::de::DeserializeOwned>(a: &Value, k: &str) -> R<T> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| format!("{k}: {e}"))
}
fn ok<T: Serialize>(v: T) -> R<Value> {
    serde_json::to_value(v).map_err(err)
}

/// Runs a library command, and records what it changed.
pub async fn library(app: &AppHandle, cmd: &str, args: Value) -> R<Value> {
    let st = app.state::<Arc<App>>().inner().clone();
    // What a change is about, while it is still there to be read.
    let before = match cmd {
        "unsubscribe" => arg::<i64>(&args, "podcastId").ok().and_then(|id| st.db.podcast(id).ok().flatten()).map(|p| json!(p.feed_url)),
        "delete_bookmark" => arg::<i64>(&args, "id").ok().and_then(|id| st.db.bookmark_ident(id, st.sync.me())).map(|(u, b)| json!([u, b])),
        _ => None,
    };
    let out = dispatch(app, cmd, &args).await?;
    record(&st, cmd, &args, &out, before);
    Ok(out)
}

fn ids(v: &Value) -> Vec<i64> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_i64().or_else(|| x.get("id").and_then(Value::as_i64))).collect()).unwrap_or_default()
}

fn record(st: &App, cmd: &str, a: &Value, out: &Value, before: Option<Value>) {
    if !st.sync.on() {
        return;
    }
    let note = |w: What| st.sync.note(&st.db, w);
    let id = |k: &str| a.get(k).and_then(Value::as_i64);
    match cmd {
        "save_progress" => note(What::Episodes(id("episodeId").into_iter().collect())),
        "set_played" => {
            note(What::Episodes(id("episodeId").into_iter().collect()));
            note(What::Queue);
        }
        "set_dismissed" => note(What::Dismissed(ids(a.get("ids").unwrap_or(&Value::Null)))),
        "dismiss_inbox" => note(What::Dismissed(ids(out))),
        "mark_all_played" => {
            note(What::Episodes(ids(out)));
            note(What::Queue);
        }
        "restore_unplayed" => note(What::Episodes(ids(a.get("items").unwrap_or(&Value::Null)))),
        "queue_add" | "queue_remove" | "queue_set" => note(What::Queue),
        "subscribe" => {
            if let Some(p) = out.get("id").and_then(Value::as_i64) {
                note(What::Podcast(p));
            }
        }
        "unsubscribe" => {
            if let Some(feed) = before.as_ref().and_then(Value::as_str) {
                note(What::PodcastGone(feed.to_string()));
            }
            note(What::Queue);
        }
        "set_podcast_speed" | "set_podcast_options" => {
            if let Some(p) = id("podcastId") {
                note(What::Podcast(p));
            }
        }
        "set_deck" => note(What::Deck),
        "add_stats" => note(What::Stats),
        "save_book_progress" | "set_book_finished" => {
            if let Some(b) = id("bookId") {
                note(What::Book(b));
            }
        }
        "set_book_options" | "set_book_hidden" => {
            if let Some(b) = id("bookId") {
                note(What::BookOptions(b));
            }
        }
        "add_bookmark" => {
            if let Some(m) = out.get("id").and_then(Value::as_i64) {
                note(What::Bookmark(m));
            }
        }
        "delete_bookmark" => {
            if let Some((uid, book)) = before.as_ref().and_then(|b| Some((b.get(0)?.as_str()?.to_string(), b.get(1)?.as_str()?.to_string()))) {
                note(What::BookmarkGone { uid, book });
            }
        }
        _ => {}
    }
}

/// Runs a library command against this PC's library.
pub async fn dispatch(app: &AppHandle, cmd: &str, a: &Value) -> R<Value> {
    use crate::*;
    let s = || app.state::<Arc<App>>();
    let h = || app.clone();
    match cmd {
        "list_podcasts" => ok(list_podcasts(s()).await?),
        "get_podcast" => ok(get_podcast(s(), arg(a, "id")?).await?),
        "podcast_episodes" => ok(podcast_episodes(
            s(),
            arg(a, "podcastId")?,
            arg(a, "unplayedOnly")?,
            arg(a, "oldestFirst")?,
            arg(a, "offset")?,
            arg(a, "limit")?,
            arg(a, "length")?,
        )
        .await?),
        "latest_episodes" => ok(latest_episodes(s(), arg(a, "offset")?, arg(a, "limit")?, arg(a, "length")?).await?),
        "shuffle" => ok(shuffle(s(), arg(a, "opts")?).await?),
        "inbox" => ok(inbox(s(), arg(a, "dismissed")?, arg(a, "before")?, arg(a, "limit")?, arg(a, "days")?, arg(a, "length")?).await?),
        "inbox_count" => ok(inbox_count(s(), arg(a, "days")?).await?),
        "set_dismissed" => {
            let r = ok(set_dismissed(s(), arg(a, "ids")?, arg(a, "dismissed")?).await?);
            let _ = app.emit("inbox-changed", ());
            r
        }
        "dismiss_inbox" => {
            let r = ok(dismiss_inbox(s(), arg(a, "from")?, arg(a, "to")?, arg(a, "podcastId")?, arg(a, "days")?, arg(a, "length")?).await?);
            let _ = app.emit("inbox-changed", ());
            r
        }
        "in_progress" => ok(in_progress(s()).await?),
        "history" => ok(history(s()).await?),
        "get_episode" => ok(get_episode(s(), arg(a, "id")?).await?),
        "search" => ok(search(s(), arg(a, "q")?).await?),
        "get_queue" => ok(get_queue(s()).await?),
        "queue_add" => ok(queue_add(h(), s(), arg(a, "episodeId")?, arg(a, "next")?).await?),
        "queue_remove" => ok(queue_remove(h(), s(), arg(a, "episodeId")?).await?),
        "queue_set" => ok(queue_set(h(), s(), arg(a, "ids")?).await?),
        "save_progress" => ok(save_progress(s(), arg(a, "episodeId")?, arg(a, "position")?, arg(a, "duration")?).await?),
        "set_played" => ok(set_played(h(), s(), arg(a, "episodeId")?, arg(a, "played")?).await?),
        "mark_all_played" => ok(mark_all_played(h(), s(), arg(a, "podcastId")?).await?),
        "restore_unplayed" => ok(restore_unplayed(h(), s(), arg(a, "items")?).await?),
        "subscribe" => ok(subscribe(h(), s(), arg(a, "feedUrl")?).await?),
        "unsubscribe" => ok(unsubscribe(h(), s(), arg(a, "podcastId")?).await?),
        "refresh" => ok(refresh(h(), arg(a, "podcastId")?).await?),
        "search_directory" => ok(search_directory(s(), arg(a, "term")?).await?),
        "set_podcast_speed" => ok(set_podcast_speed(s(), arg(a, "podcastId")?, arg(a, "speed")?).await?),
        "set_podcast_options" => ok(set_podcast_options(
            s(),
            arg(a, "podcastId")?,
            arg(a, "trim")?,
            arg(a, "skipIntro")?,
            arg(a, "skipOutro")?,
            arg(a, "autoQueue")?,
            arg(a, "skipInbox")?,
        )
        .await?),
        "get_analysis" => {
            let id: i64 = arg(a, "episodeId")?;
            let from: usize = arg(a, "from")?;
            // A file of a book on another PC, not kept here: what that PC has found in it.
            if id < 0 {
                if let Some((holder, rid)) = s().db.peer_file(-id) {
                    return crate::sync::book_analysis(app, &holder, rid, id, from).await;
                }
            }
            ok(get_analysis(s(), id, from).await?)
        }
        "episode_chapters" => ok(episode_chapters(s(), arg(a, "episodeId")?).await?),
        "next_auto" => ok(next_auto(s(), arg(a, "after")?).await?),
        "add_stats" => ok(add_stats(s(), arg(a, "deltas")?).await?),
        "get_stats" => ok(get_stats(s()).await?),
        "download_episode" => ok(download_episode(s(), arg(a, "episodeId")?).await?),
        "delete_download" => ok(delete_download(s(), arg(a, "episodeId")?).await?),
        "active_downloads" => ok(active_downloads(s()).await?),
        "list_books" => ok(list_books(s()).await?),
        "get_book" => ok(get_book(s(), arg(a, "id")?).await?),
        "scan_books" => ok(scan_books(h()).await?),
        "save_book_progress" => {
            let id: i64 = arg(a, "bookId")?;
            let file_id: Option<i64> = arg(a, "fileId")?;
            ok(save_book_progress(s(), id, arg(a, "position")?, file_id, arg(a, "offset")?).await?)
        }
        "set_book_finished" => ok(set_book_finished(h(), s(), arg(a, "bookId")?, arg(a, "finished")?).await?),
        "set_book_options" => ok(set_book_options(s(), arg(a, "bookId")?, arg(a, "speed")?, arg(a, "trim")?).await?),
        "set_book_hidden" => ok(set_book_hidden(h(), s(), arg(a, "bookId")?, arg(a, "hidden")?).await?),
        "add_bookmark" => ok(add_bookmark(s(), arg(a, "bookId")?, arg(a, "position")?, arg(a, "note")?).await?),
        "delete_bookmark" => ok(delete_bookmark(s(), arg(a, "id")?).await?),
        "next_in_series" => ok(next_in_series(s(), arg(a, "bookId")?).await?),
        "resume_state" => ok(resume_state(s()).await?),
        // What is in the player: shared with the PCs in step with this one.
        "set_deck" => {
            let id: i64 = arg(a, "id")?;
            let kind: String = arg(a, "kind")?;
            let db = &s().db;
            match kind.as_str() {
                "podcast" => db.set_state("deck.episode", Some(&id.to_string())),
                "book" => db.set_state("deck.book", Some(&id.to_string())),
                _ => return Err("unknown deck".into()),
            }
            db.set_state("deck.active", Some(&kind));
            ok(())
        }
        "import_opml_text" => ok(import_xml(app, &arg::<String>(a, "xml")?).await?),
        "export_opml_text" => {
            let feeds = s().db.all_feeds().map_err(err)?;
            ok(feeds::build_opml(&feeds))
        }
        _ => Err(format!("unknown library command {cmd}")),
    }
}

/// The window's one way into the library. (`library` was the library a window was
/// loaded with when a PC could use another's; every PC has its own now.)
#[tauri::command]
pub async fn lib_call(app: AppHandle, cmd: String, args: Option<Value>, library: Option<String>) -> R<Value> {
    let _ = library;
    self::library(&app, &cmd, args.unwrap_or(Value::Null)).await
}
