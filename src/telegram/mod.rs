//! The Telegram bot (`--tgtoken`): torrents, search and settings in a chat.

mod adding;
mod api;
mod config;
mod files;
mod lists;
mod live;
mod media;
mod search;
mod settings;
mod snake;
mod talk;
mod texts;
mod torrents;
mod uploads;

use crate::app::App;
use crate::library::blocking;
use crate::net;
use api::{Api, ApiError, Button, Message, Result, Update, User};
use config::Config;
use lists::List;
use live::View;
use regex::Regex;
use serde::Deserialize;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use talk::Talk;
use texts::Languages;

/// Shown by Telegram when a user types `/`
const COMMANDS: [(&str, &str); 24] = [
    ("help", "Help and user ID"),
    ("start", "Start bot"),
    ("list", "List torrents"),
    ("add", "Add torrent"),
    ("search", "Search all (RuTor+Torznab+JacRed)"),
    ("rutor", "Search RuTor"),
    ("torznab", "Search Torznab"),
    ("jacred", "Search JacRed"),
    ("remove", "Remove torrent"),
    ("status", "Torrent status"),
    ("link", "Stream link"),
    ("m3u", "M3U playlist"),
    ("preload", "Preload file"),
    ("queue", "Upload queue status"),
    ("server", "Server info"),
    ("stats", "Summary statistics"),
    ("stat", "Detailed status"),
    ("snake", "Cache visualization"),
    ("clear", "Remove all torrents"),
    ("hash", "Show hashes"),
    ("export", "Export torrents"),
    ("import", "Import torrents"),
    ("categories", "List categories"),
    ("lang", "Set language RU|EN"),
];
/// How long to wait before the next attempt if Telegram cannot be reached
const PAUSES: std::ops::RangeInclusive<u64> = 1..=60;

pub struct Bot {
    app: Arc<App>,
    api: Api,
    config: Config,
    languages: Languages,
    /// Its name in Telegram. In groups commands may be for other bots
    name: String,
    found: search::Results,
    questions: settings::Questions,
    live: live::LiveMessages,
    uploads: uploads::Queue,
}

/// Runs the bot until the server stops.
pub async fn run(app: Arc<App>, token: String) {
    let stop = app.stop.clone();
    stop.run_until_cancelled(async {
        if let Some(bot) = connect(app, token).await {
            tokio::join!(uploads::work(Arc::clone(&bot)), listen(bot));
        }
    })
    .await;
}

/// Logs in. This is repeated until it works: after a power cut the server may be up before the
/// internet is.
async fn connect(app: Arc<App>, token: String) -> Option<Arc<Bot>> {
    let dir = app.store.dir().to_owned();
    let (config, languages) = blocking(move || (Config::load(&dir), Languages::load(&dir))).await;
    let api = Api::new(&config, token).inspect_err(|err| tracing::error!("Telegram bot: {err}")).ok()?;
    let mut pause = *PAUSES.start();
    let name = loop {
        match api.me().await {
            Ok(me) => break me.username,
            Err(ApiError::Refused { code: 401 | 404, description, .. }) => {
                tracing::error!("Telegram bot does not start, check --tgtoken: {description}");
                return None;
            }
            Err(err) => tracing::error!("Telegram bot cannot start, next attempt in {pause} s: {err}"),
        }
        tokio::time::sleep(Duration::from_secs(pause)).await;
        pause = (pause * 2).min(*PAUSES.end());
    };
    tracing::info!("Telegram bot @{name} has started");
    if config.white_ids.is_empty() {
        tracing::warn!("Anybody can use the Telegram bot: there are no WhiteIds in tg.cfg");
    }
    if let Err(err) = api.set_commands(&COMMANDS).await {
        tracing::error!("Telegram bot cannot set its commands: {err}");
    }
    let (found, questions, live, uploads) = Default::default();
    Some(Arc::new(Bot { app, api, config, languages, name, found, questions, live, uploads }))
}

/// Receives messages and pressed buttons.
async fn listen(bot: Arc<Bot>) {
    let (mut offset, mut pause) = (1, *PAUSES.start());
    loop {
        let updates = match bot.api.updates(offset).await {
            Ok(updates) => updates,
            Err(err) => {
                tracing::warn!("Telegram bot gets no messages, next attempt in {pause} s: {err}");
                tokio::time::sleep(Duration::from_secs(pause)).await;
                pause = (pause * 2).min(*PAUSES.end());
                continue;
            }
        };
        pause = *PAUSES.start();
        for update in updates {
            offset = update["update_id"].as_i64().map_or(offset, |id| offset.max(id + 1));
            match Update::deserialize(update) {
                Ok(update) => bot.receive(update),
                Err(err) => tracing::debug!("Telegram bot does not understand an update: {err}"),
            }
        }
    }
}

impl Bot {
    /// Runs a task until the server stops.
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let stop = self.app.stop.clone();
        tokio::spawn(async move { stop.run_until_cancelled(task).await });
    }

    fn receive(self: &Arc<Self>, update: Update) {
        let user = match &update {
            Update { message: Some(message), .. } => message.from.clone(),
            Update { callback_query: Some(press), .. } => Some(press.from.clone()),
            Update { inline_query: Some(query), .. } => Some(query.from.clone()),
            _ => None,
        };
        let Some(user) = user.filter(|user| self.config.is_allowed(user.id)) else { return };
        let bot = Arc::clone(self);
        self.spawn(async move {
            let who = who(&user);
            let result = match update {
                Update { message: Some(message), .. } => {
                    if !message.text.is_empty() {
                        tracing::info!("tg cmd {who} {}", what_for_log(&message));
                    }
                    let talk = Talk { bot, user, message: Some(message), press: None };
                    read(&talk).await
                }
                Update { callback_query: Some(press), .. } => {
                    tracing::info!("tg cb {who} {}", for_log(&press.data));
                    let talk = Talk { bot, user, message: press.message, press: Some(press.id) };
                    pressed(&talk, &press.data).await
                }
                Update { inline_query: Some(query), .. } => search::inline(&bot, &query).await,
                _ => Ok(()),
            };
            if let Err(err) = result {
                tracing::error!("tg cmd err {who} {err}");
            }
        });
    }

    /// The server as users reach it.
    fn host(&self) -> String {
        let (args, ports) = (&self.app.args, self.app.ports);
        let mut host = self.config.host_web.trim_end_matches('/').to_owned();
        if host.is_empty() {
            host = args.pub_ipv4.clone().unwrap_or_default();
        }
        if host.is_empty() {
            let ips = net::local_ips();
            host = match ips.iter().find(|ip| ip.is_ipv4()).or(ips.first()) {
                Some(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
                Some(ip) => ip.to_string(),
                None => "127.0.0.1".to_owned(),
            };
        }
        let (scheme, port) = if args.ssl { ("https", ports.https) } else { ("http", ports.http) };
        if !host.contains(':') || host.ends_with(']') {
            host = format!("{host}:{port}");
        }
        if host.starts_with("http") { host } else { format!("{scheme}://{host}") }
    }
}

fn who(user: &User) -> String {
    let name = if user.username.is_empty() { String::new() } else { format!(" @{}", user.username) };
    format!("uid={}{name}", user.id)
}

/// What a message says. An answer to a question may be a key, and so may a text that is neither a command nor a link.
fn what_for_log(message: &Message) -> String {
    let text = message.text.trim_start();
    let is_link = text.contains("://") || text.contains("magnet:?") || text.parse::<crate::config::InfoHash>().is_ok();
    if message.reply_to_message.is_none() && (text.starts_with('/') || is_link) {
        for_log(text)
    } else {
        format!("({} characters)", text.chars().count())
    }
}

/// The beginning of a text in one line.
fn for_log(text: &str) -> String {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect();
    texts::shorten(&words.join(" "), 80)
}

/// A command: its name, the bot it is for, and what follows in the same line.
fn command(text: &str) -> Option<(&str, &str, &str)> {
    static COMMAND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(/(?-u:\w)+)(?:@((?-u:\w)+))?(?:\s(.*)|$)").expect("the expression is valid"));
    let found = COMMAND.captures(text)?;
    let part = |number| found.get(number).map_or("", |part| part.as_str());
    Some((part(1), part(2), part(3)))
}

/// Answers a message.
async fn read(talk: &Talk) -> Result {
    let Some(message) = &talk.message else { return Ok(()) };
    if let Some(document) = &message.document {
        let is_torrent = document.file_name.to_lowercase().ends_with(".torrent") || document.mime_type.to_lowercase().contains("bittorrent");
        return if is_torrent { adding::document(talk, document).await } else { Ok(()) };
    }
    if message.text.is_empty() {
        return Ok(());
    }
    // paths look like commands
    if settings::answer(talk, message).await? {
        return Ok(());
    }
    if let Some((name, bot, rest)) = command(&message.text) {
        if !bot.is_empty() && !bot.eq_ignore_ascii_case(&talk.bot.name) {
            return Ok(());
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        if let Some(result) = obey(talk, name, &words, &message.text).await {
            return result;
        }
    }
    if matches!(&*message.text, "help" | "Help") {
        return talk.say(&help(talk)).await;
    }
    plain_text(talk, message).await
}

/// Carries out a command. `None` if there is no such command.
async fn obey(talk: &Talk, name: &str, words: &[&str], text: &str) -> Option<Result> {
    let is_for_admins = matches!(name, "/shutdown" | "/settings" | "/preset");
    if is_for_admins && !talk.is_admin() {
        return Some(talk.say(talk.text("admin_only")).await);
    }
    let result = match name {
        "/help" | "/Help" | "/start" | "/id" => talk.say(&help(talk)).await,
        "/list" => {
            let is_compact = words.first().is_some_and(|word| word.eq_ignore_ascii_case("compact"));
            lists::torrents(talk, 0, is_compact).await
        }
        "/clear" => torrents::ask_to_clear(talk).await,
        "/add" => adding::command(talk, words).await,
        "/import" => adding::import(talk, text).await,
        "/remove" => torrents::remove(talk, words).await,
        "/drop" => torrents::drop(talk, words).await,
        "/set" => torrents::rename(talk, words).await,
        "/status" => live::status(talk, words).await,
        "/snake" => live::snake(talk, words).await,
        "/cache" => torrents::cache(talk, words).await,
        "/server" => torrents::server(talk).await,
        "/link" | "/play" => torrents::link(talk, words).await,
        "/m3u" => torrents::playlist(talk, words).await,
        "/m3uall" => {
            let url = format!("{}/playlistall/all.m3u", talk.bot.host());
            talk.say(&talk.fill("m3u_all", &[&url])).await
        }
        "/search" => search::command(talk, words, search::Source::All).await,
        "/rutor" => search::command(talk, words, search::Source::Rutor).await,
        "/torznab" => search::command(talk, words, search::Source::Torznab).await,
        "/jacred" => search::command(talk, words, search::Source::JacRed).await,
        "/preload" => torrents::preload(talk, words).await,
        "/queue" => uploads::show(talk).await,
        "/hash" => lists::hash(talk, words).await,
        "/export" => lists::export(talk).await,
        "/categories" => torrents::categories(talk).await,
        "/echo" => talk.say(&format!("🔄 {} {}", crate::NAME, crate::VERSION)).await,
        "/db" => lists::show(talk, List::Saved, 0).await,
        "/viewed" => torrents::viewed(talk, words).await,
        "/ffp" => media::describe(talk, words).await,
        "/speedtest" => {
            let size = words.first().and_then(|word| word.parse().ok()).filter(|size| (1..=100).contains(size)).unwrap_or(10);
            let url = format!("{}/download/{size}", talk.bot.host());
            talk.say(&talk.fill("speedtest_msg", &[&size, &url])).await
        }
        "/shutdown" => talk.ask(talk.text("shutdown_confirm"), "fshutdown").await,
        "/settings" => settings::open(talk).await,
        "/preset" => settings::preset(talk, words).await,
        "/lang" => language(talk, words).await,
        "/stats" => torrents::stats(talk).await,
        "/stat" => {
            let status = talk.bot.app.library.engine_status().await;
            let text = texts::escape(texts::cut(&status, 3500));
            let dots = if status.len() > 3500 { "\n..." } else { "" };
            talk.say(&format!("📋 <b>{}</b>\n\n<pre>{text}{dots}</pre>", talk.text("help_stat"))).await
        }
        _ => return None,
    };
    Some(result)
}

/// A link, or numbers of files to send.
async fn plain_text(talk: &Talk, message: &Message) -> Result {
    let start = message.text.to_lowercase();
    let is_link = ["magnet:", "torrs://", "http://", "https://"].iter().any(|scheme| start.starts_with(scheme));
    if is_link || talk::hash(&message.text).is_some() {
        return adding::link(talk, &message.text).await;
    }
    let buttons = message.reply_to_message.as_ref().and_then(|message| message.reply_markup.as_ref());
    let Some(buttons) = buttons.filter(|buttons| !buttons.inline_keyboard.is_empty()) else {
        return talk.say(talk.text("add_magnet")).await;
    };
    // the list of files has a button to send them all
    let download_all = |button: &Button| button.callback_data.strip_prefix("\x0cfall|all|").and_then(talk::hash);
    let Some(hash) = buttons.inline_keyboard.iter().flatten().find_map(download_all) else { return Ok(()) };
    match files::range(&message.text) {
        Some(range) => uploads::add(talk, hash, Some(range)).await,
        None => talk.say(talk.text("range_error")).await,
    }
}

/// Reacts to a pressed button.
async fn pressed(talk: &Talk, data: &str) -> Result {
    let mut parts = data.trim_start_matches('\x0c').split('|');
    let action = parts.next().unwrap_or_default();
    let arguments: Vec<&str> = parts.collect();
    let unknown = || talk.note(talk.text("callback_unknown"));
    let number = |text: &str| text.parse::<usize>().ok();
    if let Some(list) = List::of_button(action) {
        let page = arguments.first().and_then(|page| number(page)).unwrap_or(0);
        talk.note(if action.ends_with("refresh") { "🔄" } else { "" }).await?;
        talk.forget().await;
        return match list {
            List::Torrents => lists::torrents(talk, page, arguments.get(1) == Some(&"1")).await,
            list => lists::show(talk, list, page).await,
        };
    }
    match (action, &*arguments) {
        ("fnop", _) => talk.note("").await,
        ("cancel", [job]) => {
            talk.forget().await;
            uploads::cancel(talk, number(job).unwrap_or_default()).await
        }
        ("fadd", [index, id @ ..]) => search::add(talk, number(index), id.first().copied()).await,
        ("fmore", [offset, id @ ..]) => search::more(talk, number(offset), id.first().copied()).await,
        ("fclear", [answer]) => torrents::clear(talk, *answer == "1").await,
        ("fshutdown", [answer]) => shut_down(talk, *answer == "1").await,
        ("fpreset", [answer]) => settings::apply_preset(talk, *answer == "1").await,
        ("fset", [_, ..]) => settings::pressed(talk, &arguments).await,
        ("fitems" | "fifresh", [page, hash]) => match (number(page), talk::hash(hash)) {
            (Some(page), Some(hash)) => {
                talk.note(if action == "fifresh" { "🔄" } else { "" }).await?;
                files::turn(talk, hash, page).await
            }
            _ => unknown().await,
        },
        // all others are about a torrent
        ("fall" | "uploadall", [.., hash]) | (_, [hash, ..]) => {
            let Some(hash) = talk::hash(hash) else { return unknown().await };
            let file = arguments.get(1).and_then(|file| number(file)).filter(|file| *file > 0);
            let view = View::of_button(action, &arguments[1..]);
            match (action, file, view) {
                ("files", ..) => files::open(talk, hash).await,
                ("delete", ..) => {
                    talk.bot.app.remove_torrent(hash).await;
                    talk.forget().await;
                    talk.note(talk.text("deleted")).await
                }
                ("fdrop", ..) => {
                    talk.bot.app.drop_torrent(hash).await;
                    talk.forget().await;
                    talk.note(talk.text("drop_done")).await
                }
                ("fall" | "uploadall", ..) => {
                    talk.note("").await?;
                    uploads::add(talk, hash, None).await
                }
                ("upload", Some(file), _) => {
                    talk.note("").await?;
                    uploads::add(talk, hash, Some((file, file))).await
                }
                ("fpreload", Some(file), _) => torrents::preload_pressed(talk, hash, file).await,
                ("flink", file, _) => torrents::link_pressed(talk, hash, file).await,
                ("fm3u", ..) => torrents::playlist_pressed(talk, hash).await,
                ("fstatus", _, Some(view)) => live::open_pressed(talk, hash, view).await,
                ("fstatusrefresh" | "fsnakerefresh", _, Some(view)) => live::renew(talk, hash, view).await,
                ("fstatusstop" | "fsnakestop", _, Some(view)) => live::stop(talk, hash, view).await,
                _ => unknown().await,
            }
        }
        _ => unknown().await,
    }
}

async fn shut_down(talk: &Talk, is_sure: bool) -> Result {
    if !talk.is_admin() {
        return talk.note(talk.text("admin_only")).await;
    }
    if !is_sure {
        talk.note(talk.text("canceled")).await?;
        talk.forget().await;
        return Ok(());
    }
    let text = talk.text("server_stopped");
    let result = talk.note(text).await;
    talk.forget().await;
    let result = result.and(talk.say(text).await);
    tracing::info!("Stopping: requested in Telegram by {}", who(&talk.user));
    talk.bot.app.stop.cancel();
    result
}

async fn language(talk: &Talk, words: &[&str]) -> Result {
    use texts::Language::{English, Russian};
    let (language, answer) = match words.first().map(|word| word.to_uppercase()).as_deref() {
        None => {
            let (current, other, code) = match talk.language() {
                English => ("lang_current_en", "lang_switch_ru", "RU"),
                Russian => ("lang_current_ru", "lang_switch_en", "EN"),
            };
            return talk.say(&format!("{}\n/lang {code} — {}", talk.text(current), talk.text(other))).await;
        }
        Some("EN") => (English, "lang_set_en"),
        Some("RU" | "РУ") => (Russian, "lang_set"),
        Some(_) => return talk.say(talk.text("lang_usage")).await,
    };
    let (bot, user) = (Arc::clone(&talk.bot), talk.user.id);
    blocking(move || bot.languages.choose(user, language)).await;
    talk.say(talk.text(answer)).await
}

fn help(talk: &Talk) -> String {
    /// Icon, title, a note after the title, lines
    const SECTIONS: [(&str, &str, &str, &[&str]); 7] = [
        ("📋", "help_main", "", &["help_help", "help_list", "help_clear", "help_add", "help_hash", "help_stats"]),
        ("🎛", "help_manage", "help_manage_desc", &["help_remove", "help_links"]),
        ("🔍", "help_search", "help_search_desc", &["help_search_cmd"]),
        ("📦", "help_export_import", "", &["help_export", "help_import"]),
        ("📁", "help_categories_section", "", &["help_categories"]),
        ("🖥", "help_server", "", &["help_server_cmd", "help_echo", "help_db"]),
        ("⚙️", "help_other", "", &["help_other_cmd", "help_lang", "help_admin"]),
    ];
    let mut help = format!("🤖 <b>{}</b>\n\n", talk.text("help"));
    for (icon, title, note, lines) in SECTIONS {
        help += &format!("{icon} <b>{}</b>", talk.text(title));
        if !note.is_empty() {
            help += &format!(" {}", talk.text(note));
        }
        for line in lines {
            let text = talk.text(line);
            help += &match *line {
                "help_help" => format!("\n  • /help — {text}"),
                "help_stats" => format!("\n  • /stats, /stat — {text}, {}", talk.text("help_stat")),
                _ => format!("\n  • {text}"),
            };
        }
        help += "\n\n";
    }
    let User { id, first_name, last_name, username } = &talk.user;
    help += &format!("👤 {}: <code>{id}</code>", talk.text("help_id"));
    let names: Vec<String> = [username, first_name, last_name].into_iter().filter(|name| !name.is_empty()).map(|name| texts::escape(name)).collect();
    if !names.is_empty() {
        help += &format!(" • {}", names.join(", "));
    }
    help
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_told_from_text() {
        assert_eq!(command("/add@bot magnet:?x y\nz"), Some(("/add", "bot", "magnet:?x y")));
        assert_eq!(command("/list"), Some(("/list", "", "")));
        assert_eq!(command("/import\nabc"), Some(("/import", "", "abc")));
        assert_eq!([command("list"), command("/a-b"), command(" /list"), command("/")], [None; 4]);
    }

    #[test]
    fn logged_texts_are_short_and_in_one_line() {
        assert_eq!(for_log("/add  a\nb\x0cc"), "/add a b c");
        assert_eq!(for_log(&"я".repeat(80)).chars().count(), 41);
    }

    #[test]
    fn answers_do_not_get_into_the_log() {
        let message = |text: &str| -> Message {
            serde_json::from_value(serde_json::json!({"message_id": 1, "chat": {"id": 1}, "text": text})).unwrap()
        };
        assert_eq!(what_for_log(&message("/search one two")), "/search one two");
        assert_eq!(what_for_log(&message(&"5a".repeat(20))), "5a".repeat(20));
        assert_eq!(what_for_log(&message("jackett.local|SECRET")), "(20 characters)");
        let mut answer = message("http://jackett|SECRET");
        answer.reply_to_message = Some(Box::new(message("Which address?")));
        assert_eq!(what_for_log(&answer), "(21 characters)");
    }
}
