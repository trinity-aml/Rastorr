//! Sends files of torrents to the chat, one after another.

use super::Bot;
use super::api::{Button, Keyboard, Message, Place, Result};
use super::talk::Talk;
use super::texts::{Language, duration, escape, size};
use crate::config::InfoHash;
use crate::engine::cache::ReaderKind;
use crate::engine::names::base;
use crate::library::entry::Entry;
use crate::library::status::{FileStat, TorrentStatus};
use futures_util::stream;
use portable_atomic::AtomicU64;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const MAX_WAITING: usize = 50;
/// What Telegram takes, and what a Bot API server of one's own takes
const MAX_SIZE: u64 = 50 << 20;
const MAX_SIZE_OF_OWN_SERVER: u64 = 2 << 30;
const ATTEMPTS: u32 = 5;
const CHUNK: usize = 256 << 10;
/// How often the message with the progress changes
const INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Queue {
    jobs: Mutex<Jobs>,
    is_changed: Notify,
}

#[derive(Default)]
struct Jobs {
    last_id: usize,
    waiting: VecDeque<Arc<Job>>,
    running: Option<Arc<Job>>,
}

/// Files somebody wants to have.
struct Job {
    id: usize,
    hash: InfoHash,
    /// The numbers of the first and the last file
    files: (usize, usize),
    language: Language,
    place: Place,
    /// Shows how it goes
    message: Message,
    cancel: CancellationToken,
}

impl Queue {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<Arc<Job>> {
        let mut jobs = self.jobs();
        jobs.running = jobs.waiting.pop_front();
        jobs.running.clone()
    }
}

impl Job {
    fn cancel_button(&self) -> Keyboard {
        Keyboard::row([Button::new(self.language.text("upload_cancel"), "cancel", &self.id.to_string())])
    }

    async fn edit(&self, bot: &Bot, text: &str, keyboard: Option<&Keyboard>) {
        if let Err(err) = bot.api.edit(&self.message, text, keyboard).await {
            tracing::debug!("Telegram bot cannot update a message: {err}");
        }
    }
}

/// Puts files of a torrent into the queue: those between two numbers, or all.
pub async fn add(talk: &Talk, hash: InfoHash, files: Option<(usize, usize)>) -> Result {
    let bot = &talk.bot;
    let waiting = bot.uploads.jobs().waiting.len();
    if waiting >= MAX_WAITING {
        return talk.say(&talk.fill("upload_queue_full", &[&waiting])).await;
    }
    let message = bot.api.send_text(talk.here(), &talk.fill("upload_connecting", &[&hash]), None).await?;
    let Some(entry) = load(bot, hash).await else {
        return bot.api.edit(&message, &talk.not_found(hash), None).await;
    };
    let count = entry.status().file_stats.len();
    let (from, to) = files.unwrap_or((1, count));
    let job = {
        let mut jobs = bot.uploads.jobs();
        jobs.last_id += 1;
        let files = (from.min(count), to.min(count));
        let (id, language, place) = (jobs.last_id, talk.language(), talk.here());
        let job = Arc::new(Job { id, hash, files, language, place, message, cancel: CancellationToken::new() });
        jobs.waiting.push_back(Arc::clone(&job));
        (jobs.running.is_some() || jobs.waiting.len() > 1).then_some(job)
    };
    bot.uploads.is_changed.notify_one();
    if job.is_some() {
        show_positions(bot).await;
    }
    Ok(())
}

async fn load(bot: &Bot, hash: InfoHash) -> Option<Arc<Entry>> {
    let library = &bot.app.library;
    let entry = library.load(library.get(hash).await?).await?;
    entry.ready().await.then_some(entry)
}

/// Stops a job. Its message is gone already.
pub async fn cancel(talk: &Talk, id: usize) -> Result {
    let is_running = {
        let mut jobs = talk.bot.uploads.jobs();
        jobs.waiting.retain(|job| job.id != id);
        let running = jobs.running.as_ref().filter(|job| job.id == id);
        running.inspect(|job| job.cancel.cancel()).is_some()
    };
    talk.note(if is_running { talk.text("upload_stopping") } else { "" }).await?;
    show_positions(&talk.bot).await;
    Ok(())
}

/// Tells everybody in the queue their place.
async fn show_positions(bot: &Bot) {
    let waiting: Vec<_> = bot.uploads.jobs().waiting.iter().cloned().collect();
    for (job, position) in waiting.iter().zip(1..) {
        job.edit(bot, &job.language.fill("upload_queue_pos", &[&position]), Some(&job.cancel_button())).await;
    }
}

/// `/queue`
pub async fn show(talk: &Talk) -> Result {
    let list = |title, jobs: &mut dyn Iterator<Item = &Arc<Job>>| {
        let lines: Vec<String> = jobs.zip(1..).map(|(job, number)| format!("#{number}: <code>{}</code>", job.hash)).collect();
        (!lines.is_empty()).then(|| format!("{}:\n{}", talk.text(title), lines.join("\n")))
    };
    let messages = {
        let jobs = talk.bot.uploads.jobs();
        [list("upload_working", &mut jobs.running.iter()), list("upload_in_queue", &mut jobs.waiting.iter())]
    };
    if messages.iter().all(Option::is_none) {
        return talk.say(talk.text("queue_empty")).await;
    }
    for message in messages.iter().flatten() {
        talk.say(message).await?;
    }
    Ok(())
}

/// Sends the files of all jobs, until the server stops.
pub async fn work(bot: Arc<Bot>) {
    loop {
        let Some(job) = bot.uploads.next() else {
            bot.uploads.is_changed.notified().await;
            continue;
        };
        tokio::join!(job.cancel.run_until_cancelled(run(&bot, &job)), show_positions(&bot));
    }
}

async fn run(bot: &Bot, job: &Job) {
    let Some(entry) = load(bot, job.hash).await else {
        let text = format!("{}:\n<code>{}</code>", job.language.text("torrent_not_found"), job.hash);
        return job.edit(bot, &text, None).await;
    };
    let files = entry.status().file_stats;
    let (from, to) = job.files;
    for file in files.iter().take(to).skip(from.saturating_sub(1)) {
        if let Err(reason) = send(bot, job, &entry, file, files.len()).await {
            tracing::error!("Telegram bot cannot send {}: {reason}", file.path);
            return job.edit(bot, &job.language.fill("upload_error", &[&reason]), None).await;
        }
    }
    let _ = bot.api.delete(&job.message).await;
}

/// Sends a file and shows how it goes. The error is for the user.
async fn send(bot: &Bot, job: &Job, entry: &Arc<Entry>, file: &FileStat, count: usize) -> std::result::Result<(), String> {
    let (limit, too_large) = if bot.api.is_official() {
        (MAX_SIZE, "upload_file_too_large_50mb")
    } else {
        (MAX_SIZE_OF_OWN_SERVER, "upload_file_too_large_2gb")
    };
    if file.length > limit {
        return Err(job.language.text(too_large).to_owned());
    }
    if let Some(max) = bot.app.library.max_size().filter(|max| file.length > *max) {
        return Err(format!("file size exceeded max allowed {max} bytes"));
    }
    let sent = Arc::new(AtomicU64::new(0));
    let show_progress = async {
        loop {
            show_progress(bot, job, &entry.status(), file, count, sent.load(Ordering::Relaxed)).await;
            tokio::time::sleep(INTERVAL).await;
        }
    };
    tokio::select! {
        result = send_data(bot, job, entry, file, &sent) => result,
        never = show_progress => never,
    }
}

async fn send_data(bot: &Bot, job: &Job, entry: &Entry, file: &FileStat, sent: &Arc<AtomicU64>) -> std::result::Result<(), String> {
    let info = entry.info();
    let wanted = info.as_ref().and_then(|info| info.files.get(file.id.checked_sub(1)?)).ok_or("file not found")?;
    let kind = ReaderKind::Stream { responsive: bot.app.store.sets().responsive_mode };
    let name = base(&file.path);
    let mut attempt = 1;
    loop {
        let reader = entry.torrent.reader(wanted, kind).ok_or("torrent is closed")?;
        sent.store(0, Ordering::Relaxed);
        let data = stream::unfold((reader, Arc::clone(sent)), |(mut reader, sent)| async move {
            let chunk = reader.next_chunk(CHUNK).await;
            if let Ok(chunk) = &chunk {
                if chunk.is_empty() {
                    return None;
                }
                sent.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
            Some((chunk, (reader, sent)))
        });
        match bot.api.send_stream(job.place, name, &escape(name), file.length, data).await {
            Ok(()) => return Ok(()),
            Err(err) if attempt < ATTEMPTS && err.is_temporary() && !entry.torrent.is_closed() => {
                tracing::warn!("Telegram bot sends a file again, attempt {attempt} has failed: {err}");
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                attempt += 1;
            }
            Err(err) => return Err(escape(&err.to_string())),
        }
    }
}

async fn show_progress(bot: &Bot, job: &Job, status: &TorrentStatus, file: &FileStat, count: usize, sent: u64) {
    let text = |key| job.language.text(key);
    let mut lines = vec![format!("{}:", text("upload_title")), format!("<b>{}</b>", escape(&status.title))];
    let name = base(&file.path);
    if name != status.title {
        lines.push(format!("<i>{}</i>", escape(name)));
    }
    lines.push(format!("<b>{}:</b> <code>{}</code>", text("upload_hash"), job.hash));
    let is_sent = sent >= file.length;
    if !is_sent {
        let speed = status.download_speed.max(1.0);
        let TorrentStatus { connected_seeders: seeds, active_peers: active, total_peers: peers, .. } = status;
        let percent = sent as f64 * 100.0 / file.length as f64;
        lines.push(format!("<b>{}: </b>{}/sec", text("upload_speed"), size(speed as u64)));
        lines.push(format!("<b>{}: </b>{}", text("upload_remaining"), duration(((file.length - sent) as f64 / speed) as u64)));
        lines.push(format!("<b>{}: </b>{seeds} · {active}/{peers}", text("upload_peers")));
        lines.push(format!("<b>{}: </b>{percent:.2}% {} / {}", text("upload_progress"), size(sent), size(file.length)));
    }
    if count > 1 {
        lines.push(format!("<b>{}: </b>{}/{count}", text("upload_files"), file.id));
    }
    if is_sent {
        lines.push(format!("<b>{}</b>", text("upload_finishing")));
    }
    let keyboard = (!is_sent).then(|| job.cancel_button());
    let _ = bot.api.show_upload(job.place).await;
    job.edit(bot, &lines.join("\n"), keyboard.as_ref()).await;
}
