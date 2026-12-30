//! `/settings` and `/preset`: the settings of the server, for users in `WhiteIds`.

use super::api::{Button, Keyboard, Message, Result};
use super::talk::Talk;
use super::texts::{escape, shorten};
use crate::config::{BtSets, TorznabConfig};
use crate::gojson;
use crate::library::blocking;
use crate::search::{jacred, torznab};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long the bot waits for an answer
const LIFETIME: Duration = Duration::from_secs(30 * 60);

/// A setting that is on or off.
struct Switch {
    action: &'static str,
    label: &'static str,
    page: &'static str,
    /// The setting says that something is off
    is_inverted: bool,
    field: fn(&mut BtSets) -> &mut bool,
}

const fn switch(action: &'static str, label: &'static str, page: &'static str, field: fn(&mut BtSets) -> &mut bool) -> Switch {
    Switch { action, label, page, is_inverted: false, field }
}

const fn inverted(action: &'static str, label: &'static str, page: &'static str, field: fn(&mut BtSets) -> &mut bool) -> Switch {
    Switch { is_inverted: true, ..switch(action, label, page, field) }
}

const SWITCHES: [Switch; 18] = [
    switch("rutor", "RuTor", "1a", |sets| &mut sets.enable_rutor_search),
    switch("torznab", "Torznab", "1a", |sets| &mut sets.enable_torznab_search),
    switch("jacred", "JacRed", "1a", |sets| &mut sets.enable_jacred_search),
    switch("dlna", "DLNA", "1b", |sets| &mut sets.enable_dlna),
    switch("bonjour", "Bonjour", "1b", |sets| &mut sets.enable_bonjour),
    switch("ipv6", "IPv6", "1b", |sets| &mut sets.enable_ipv6),
    inverted("upload", "Upload", "1b", |sets| &mut sets.disable_upload),
    inverted("dht", "DHT", "1b", |sets| &mut sets.disable_dht),
    inverted("pex", "PEX", "1b", |sets| &mut sets.disable_pex),
    inverted("tcp", "TCP", "1b", |sets| &mut sets.disable_tcp),
    inverted("utp", "UTP", "1b", |sets| &mut sets.disable_utp),
    inverted("upnp", "UPNP", "1b", |sets| &mut sets.disable_upnp),
    switch("encrypt", "Encrypt", "1b", |sets| &mut sets.force_encrypt),
    switch("debug", "Debug", "1b", |sets| &mut sets.enable_debug),
    switch("cachedrop", "CacheDrop", "1c", |sets| &mut sets.remove_cache_on_drop),
    switch("responsive", "Responsive", "1c", |sets| &mut sets.responsive_mode),
    switch("usedisk", "UseDisk", "1c", |sets| &mut sets.use_disk),
    switch("fsactive", "FSActive", "1c", |sets| &mut sets.show_fs_active_torr),
];

impl Switch {
    fn of(action: &str) -> Option<&'static Self> {
        SWITCHES.iter().find(|switch| switch.action == action)
    }

    fn is_on(&self, sets: &mut BtSets) -> bool {
        *(self.field)(sets) != self.is_inverted
    }

    /// The name with a sign for on or off.
    fn state(&self, sets: &mut BtSets) -> String {
        format!("{} {}", self.label, if self.is_on(sets) { "✅" } else { "❌" })
    }
}

/// A setting that is a number, with some values to choose from.
struct Number {
    /// The first name is used in buttons, the others in `/preset`
    names: &'static [&'static str],
    page: &'static str,
    icon: &'static str,
    choices: &'static [(&'static str, i64)],
    range: RangeInclusive<i64>,
    /// How much of the setting is 1 here
    unit: i64,
    field: fn(&mut BtSets) -> &mut i64,
}

const RATES: &[(&str, i64)] = &[("∞", 0), ("1M", 1024), ("5M", 5120), ("10M", 10240)];

const NUMBERS: [Number; 9] = [
    Number {
        names: &["cache"],
        page: "2a",
        icon: "💾",
        choices: &[("64", 64), ("128", 128), ("256", 256), ("512", 512)],
        range: 1..=i64::MAX >> 20,
        unit: 1 << 20,
        field: |sets| &mut sets.cache_size,
    },
    Number {
        names: &["preload"],
        page: "2a",
        icon: "📥",
        choices: &[("25%", 25), ("50%", 50), ("75%", 75), ("95%", 95)],
        range: 0..=100,
        unit: 1,
        field: |sets| &mut sets.preload_cache,
    },
    Number {
        names: &["readahead"],
        page: "2a",
        icon: "📖",
        choices: &[("50%", 50), ("75%", 75), ("95%", 95), ("100%", 100)],
        range: 5..=100,
        unit: 1,
        field: |sets| &mut sets.reader_read_a_head,
    },
    Number {
        names: &["conn", "connections"],
        page: "2b",
        icon: "🔌",
        choices: &[("25", 25), ("50", 50), ("100", 100)],
        range: 1..=i32::MAX as i64,
        unit: 1,
        field: |sets| &mut sets.connections_limit,
    },
    Number {
        names: &["timeout"],
        page: "2b",
        icon: "⏱",
        choices: &[("15s", 15), ("30s", 30), ("60s", 60), ("120s", 120)],
        range: 1..=i32::MAX as i64,
        unit: 1,
        field: |sets| &mut sets.torrent_disconnect_timeout,
    },
    Number {
        names: &["port"],
        page: "2b",
        icon: "🔌",
        choices: &[("auto", 0), ("6881", 6881), ("51413", 51413)],
        range: 0..=65535,
        unit: 1,
        field: |sets| &mut sets.peers_listen_port,
    },
    Number {
        names: &["down", "download"],
        page: "2c",
        icon: "⬇️",
        choices: RATES,
        range: 0..=i32::MAX as i64,
        unit: 1,
        field: |sets| &mut sets.download_rate_limit,
    },
    Number {
        names: &["up", "upload"],
        page: "2c",
        icon: "⬆️",
        choices: RATES,
        range: 0..=i32::MAX as i64,
        unit: 1,
        field: |sets| &mut sets.upload_rate_limit,
    },
    Number {
        names: &["retr", "retrackers"],
        page: "2c",
        icon: "🔄",
        choices: &[("off", 0), ("add", 1), ("rem", 2), ("repl", 3)],
        range: 0..=3,
        unit: 1,
        field: |sets| &mut sets.retrackers_mode,
    },
];

impl Number {
    fn of(name: &str) -> Option<&'static Self> {
        NUMBERS.iter().find(|number| number.names.contains(&name))
    }

    /// Understands numbers, with a unit after them if somebody likes, and words such as `auto`.
    fn value(&self, text: &str) -> Option<i64> {
        let digits = text.find(|c: char| !c.is_ascii_digit()).map_or(text, |end| &text[..end]);
        let value = match text {
            "auto" | "inf" | "∞" | "off" => 0,
            "add" => 1,
            "rem" | "remove" => 2,
            "repl" | "replace" => 3,
            _ => digits.parse().ok()?,
        };
        let is_system_port = self.names[0] == "port" && (1..1024).contains(&value);
        (self.range.contains(&value) && !is_system_port).then_some(value)
    }

    fn set(&self, sets: &mut BtSets, value: i64) {
        *(self.field)(sets) = value * self.unit;
    }
}

/// What the bot has asked and who may answer, by chat and message.
#[derive(Default)]
pub struct Questions {
    open: Mutex<HashMap<(i64, i64), Question>>,
    /// Settings are changed one after another, or one change undoes the other
    pub changing: tokio::sync::Mutex<()>,
}

struct Question {
    user: i64,
    asked: Instant,
    about: Topic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Topic {
    /// The value of a setting
    Setting(&'static str),
    /// Whether to change the settings like this
    Preset(Vec<String>),
}

impl Questions {
    fn open(&self) -> MutexGuard<'_, HashMap<(i64, i64), Question>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, message: &Message, user: i64, about: Topic) {
        let mut open = self.open();
        open.retain(|_, question| question.asked.elapsed() < LIFETIME);
        open.insert((message.chat.id, message.id), Question { user, asked: Instant::now(), about });
    }

    /// Returns what a message has asked this user, once.
    fn take(&self, message: &Message, user: i64) -> Option<Topic> {
        let (mut open, key) = (self.open(), (message.chat.id, message.id));
        open.get(&key).filter(|question| question.user == user)?;
        open.remove(&key).filter(|question| question.asked.elapsed() < LIFETIME).map(|question| question.about)
    }
}

/// Settings that are typed in: name, name for people, text and icon of the button, hint.
const TYPED: [(&str, &str, &str, &str); 9] = [
    ("friendlyname", "FriendlyName", "settings_set_friendlyname", "settings_hint_friendlyname"),
    ("torrentssavepath", "TorrentsSavePath", "settings_set_path", "settings_hint_path"),
    ("sslcert", "SslCert", "settings_set_sslcert", "settings_hint_sslcert"),
    ("sslkey", "SslKey", "settings_set_sslkey", "settings_hint_sslkey"),
    ("tmdbkey", "TMDB API Key", "settings_set_tmdbkey", "settings_hint_tmdbkey"),
    ("torznab_test", "", "settings_torznab_test", "settings_hint_torznab_test"),
    ("torznab_add", "", "settings_add_torznab", "settings_hint_torznab"),
    ("jacred_test", "", "settings_jacred_test", "settings_hint_jacred_test"),
    ("jacred_seturl", "JacRed", "settings_set_jacred", "settings_hint_jacred"),
];

/// `/settings`
pub async fn open(talk: &Talk) -> Result {
    let (text, keyboard) = page(talk, "1");
    talk.show(&text, &keyboard).await.map(drop)
}

fn mask(secret: &str) -> &'static str {
    if secret.is_empty() { "—" } else { "***" }
}

fn or_dash(text: &str, max: usize) -> String {
    if text.is_empty() { "—".to_owned() } else { escape(&shorten(text, max)) }
}

fn rate(limit: i64) -> String {
    if limit == 0 { "∞".to_owned() } else { limit.to_string() }
}

/// The text and the buttons of a page. Page 1 leads to 1a, 1b and 1c, page 2 to 2a, 2b and 2c.
fn page(talk: &Talk, page: &str) -> (String, Keyboard) {
    let mut sets = (*talk.bot.app.store.sets()).clone();
    let text = |key| talk.text(key);
    let button = |icon: &str, key, arguments: &str| Button::new(format!("{icon} {}", text(key)), "fset", arguments);
    let back = |to| button("◀️", "settings_back", to);
    let (to_cache, to_paths) = (button("📊", "settings_nav_cache", "page|2"), button("✏️", "settings_nav_paths", "page|3"));
    let to_storage = button("💾", "settings_nav_storage", "page|4");
    let port = if sets.peers_listen_port == 0 { "auto".to_owned() } else { sets.peers_listen_port.to_string() };
    let retrackers = ["off", "add", "remove", "replace"];
    let retrackers = usize::try_from(sets.retrackers_mode).ok().and_then(|mode| retrackers.get(mode)).unwrap_or(&"?");
    let (down, up) = (rate(sets.download_rate_limit), rate(sets.upload_rate_limit));
    let (cache, preload, ahead) = (sets.cache_size >> 20, sets.preload_cache, sets.reader_read_a_head);
    let (connections, timeout) = (sets.connections_limit, sets.torrent_disconnect_timeout);

    let mut title = format!("⚙️ <b>{}</b>", text("settings_title"));
    let mut switches = |page: &str| -> Vec<(String, Button)> {
        let of_page = SWITCHES.iter().filter(|switch| switch.page == page);
        let button = |switch: &Switch, state: &str| Button::new(state, "fset", &format!("{}|{page}", switch.action));
        of_page.map(|switch| (switch.state(&mut sets), switch)).map(|(state, switch)| (state.clone(), button(switch, &state))).collect()
    };
    let (body, rows) = match page {
        "1a" | "1b" | "1c" => {
            let (name, per_row) = match page {
                "1a" => ("settings_section_search", 3),
                "1b" => ("settings_section_network", 4),
                _ => ("settings_section_other", 2),
            };
            title += &format!(" — {}", text(name));
            let (states, buttons): (Vec<String>, Vec<Button>) = switches(page).into_iter().unzip();
            let lines: Vec<String> = states.chunks(6).map(|states| states.join(" · ")).collect();
            let rows = std::iter::once(vec![back("page|1")]).chain(buttons.chunks(per_row).map(<[Button]>::to_vec));
            (lines.join("\n"), rows.collect())
        }
        "2" => {
            title += &format!(" — {}", text("settings_page2"));
            let (cache_name, connections_name, speed) = (text("settings_limits_cache"), text("settings_limits_connections"), text("settings_limits_speed"));
            let body = format!(
                "💾 {cache_name}: {cache} MB · Preload {preload}% · ReadAhead {ahead}%\n\
                 🔌 {connections_name}: {connections} · Port {port} · Timeout {timeout}s\n\
                 ⬇️ {speed}: Down {down} · Up {up} · Retr {retrackers}"
            );
            let parts = vec![
                button("💾", "settings_limits_cache", "page|2a"),
                button("🔌", "settings_limits_connections", "page|2b"),
                button("⬇️", "settings_limits_speed", "page|2c"),
            ];
            (body, vec![parts, vec![back("page|1"), to_paths, to_storage]])
        }
        "2a" | "2b" | "2c" => {
            let (name, body) = match page {
                "2a" => ("settings_limits_cache", format!("Cache {cache} MB · Preload {preload}% · ReadAhead {ahead}%")),
                "2b" => ("settings_limits_connections", format!("Connections {connections} · Port {port} · Timeout {timeout}s")),
                _ => ("settings_limits_speed", format!("Down {down} · Up {up} · Retrackers {retrackers}")),
            };
            title += &format!(" — {} · {}", text("settings_page2"), text(name));
            let mut rows = vec![vec![back("page|2")]];
            for number in NUMBERS.iter().filter(|number| number.page == page) {
                let current = *(number.field)(&mut sets) / number.unit;
                let choices = number.choices.iter().enumerate().map(|(at, (label, value))| {
                    let icon = if at == 0 { format!("{} ", number.icon) } else { String::new() };
                    let mark = if *value == current { " ✓" } else { "" };
                    Button::new(format!("{icon}{label}{mark}"), "fset", &format!("{}|{value}|{page}", number.names[0]))
                });
                rows.push(choices.collect());
            }
            (body, rows)
        }
        "3" => {
            title += &format!(" — {}", text("settings_page3"));
            let (name, path) = (or_dash(&sets.friendly_name, 25), mask(&sets.torrents_save_path));
            let (cert, key) = (mask(&sets.ssl_cert), mask(&sets.tmdb_settings.api_key));
            let indexers = sets.torznab_urls.as_ref().map_or(0, Vec::len);
            let body = format!("📺 DLNA: {name} · 💾 Path: {path}\n🔐 SSL: {cert} · 🔑 TMDB: {key} · Torznab: {indexers}");
            let ask = |icon, setting: usize| button(icon, TYPED[setting].2, &format!("ask|{}", TYPED[setting].0));
            let rows = vec![
                vec![back("page|1"), to_cache, to_storage],
                vec![ask("✏️", 0)],
                vec![ask("✏️", 1)],
                vec![ask("🔐", 2), ask("🔑", 3)],
                vec![ask("🎬", 4)],
                vec![ask("🔍", 5), ask("➕", 6), button("🗑", "settings_clear_torznab", "torznab_clear")],
                vec![ask("🔍", 7), ask("➕", 8), button("🗑", "settings_clear_jacred", "jacred_clear")],
            ];
            (body, rows)
        }
        "4" => {
            title += &format!(" — {}", text("settings_page4"));
            let place = |is_json| if is_json { "json" } else { "bbolt" };
            let (settings, viewed) = (sets.store_settings_in_json, sets.store_viewed_in_json);
            let (key, images) = (mask(&sets.tmdb_settings.api_key), or_dash(&sets.tmdb_settings.image_url, 20));
            let (settings_name, viewed_name) = (text("settings_storage_settings"), text("settings_storage_viewed"));
            let body = format!(
                "📄 {settings_name}: {} · 📺 {viewed_name}: {}\n🔑 TMDB: {key} · 🖼 URL: {images}",
                place(settings),
                place(viewed)
            );
            let choice = |icon: &str, action: &str, is_json: bool| {
                let mark = |is_chosen| if is_chosen { " ✓" } else { "" };
                let json = Button::new(format!("{icon} json{}", mark(is_json)), "fset", &format!("{action}|json"));
                vec![json, Button::new(format!("bbolt{}", mark(!is_json)), "fset", &format!("{action}|bbolt"))]
            };
            let rows = vec![
                vec![back("page|1"), to_cache, to_paths],
                choice("📄", "storage_set", settings),
                choice("📺", "storage_view", viewed),
                vec![button("🔄", "settings_reset", "reset_confirm")],
            ];
            (body, rows)
        }
        _ => {
            let mut some = |actions: &[&str]| -> String {
                let states = actions.iter().filter_map(|action| Switch::of(action)).map(|switch| switch.state(&mut sets));
                states.collect::<Vec<_>>().join(" · ")
            };
            let body = format!(
                "🔍 {}: {}\n📺 {}: {}\n📦 {}: {}",
                text("settings_section_search"),
                some(&["rutor", "torznab", "jacred"]),
                text("settings_section_network"),
                some(&["dlna", "bonjour", "ipv6", "dht", "pex", "tcp", "utp"]),
                text("settings_section_other"),
                some(&["cachedrop", "usedisk"]),
            );
            let sections = vec![
                button("🔍", "settings_section_search", "page|1a"),
                button("📺", "settings_section_network", "page|1b"),
                button("📦", "settings_section_other", "page|1c"),
            ];
            (body, vec![sections, vec![button("📥", "settings_export", "export"), to_cache, to_paths, to_storage]])
        }
    };
    (format!("{title}\n\n{body}"), Keyboard { inline_keyboard: rows })
}

/// Shows a page in the message with the pressed button.
async fn turn(talk: &Talk, to: &str, note: &str) -> Result {
    let (text, keyboard) = page(talk, to);
    talk.replace(&text, &keyboard).await?;
    talk.note(note).await
}

/// Changes the settings and shows a page.
async fn change(talk: &Talk, to: &str, change: impl FnOnce(&mut BtSets)) -> Result {
    let app = &talk.bot.app;
    let result = {
        let _lock = talk.bot.questions.changing.lock().await;
        let mut sets = (*app.store.sets()).clone();
        change(&mut sets);
        app.change_settings(Some(sets)).await
    };
    if let Err(err) = result {
        return talk.note(&talk.fill("settings_error", &[&err])).await;
    }
    turn(talk, to, talk.text("settings_saved")).await
}

/// Reacts to a button of the menu.
pub async fn pressed(talk: &Talk, arguments: &[&str]) -> Result {
    let app = &talk.bot.app;
    if !talk.is_admin() {
        return talk.note(talk.text("admin_only")).await;
    }
    match arguments {
        ["page", to] => return turn(talk, to, "").await,
        ["export"] => {
            let data = gojson::to_vec_indent(&*app.store.sets()).unwrap_or_default();
            let caption = format!("⚙️ {}", talk.text("settings_export_caption"));
            talk.bot.api.send_file(talk.here(), "rastorr_settings.json", &caption, data).await?;
            return talk.note(talk.text("settings_exported")).await;
        }
        ["input_cancel"] => {
            if let Some(message) = &talk.message {
                talk.bot.questions.take(message, talk.user.id);
            }
            talk.forget().await;
            return talk.note(talk.text("canceled")).await;
        }
        ["ask", setting] => {
            let Some((setting, _, _, hint)) = TYPED.iter().find(|typed| typed.0 == *setting) else {
                return talk.note(talk.text("callback_unknown")).await;
            };
            let text = format!("✏️ {}\n\n{}", talk.text("settings_input_reply"), talk.text(hint));
            let cancel = Button::new(format!("❌ {}", talk.text("canceled")), "fset", "input_cancel");
            let message = talk.show(&text, &Keyboard::row([cancel])).await?;
            talk.bot.questions.ask(&message, talk.user.id, Topic::Setting(setting));
            return talk.note("").await;
        }
        ["reset_confirm"] => {
            let text = format!("{}\n\n⚠️ {}", page(talk, "4").0, talk.text("settings_reset_confirm"));
            talk.replace(&text, &talk.yes_or_no("fset", "reset_def|")).await?;
            return talk.note("").await;
        }
        ["reset_def", answer] if *answer != "1" => return turn(talk, "4", talk.text("canceled")).await,
        _ => {}
    }
    if app.store.read_only() {
        return talk.note(talk.text("settings_readonly")).await;
    }
    match *arguments {
        ["reset_def", _] => {
            let result = {
                let _lock = talk.bot.questions.changing.lock().await;
                app.change_settings(None).await
            };
            if let Err(err) = result {
                return talk.note(&talk.fill("settings_error", &[&err])).await;
            }
            turn(talk, "4", talk.text("settings_reset_done")).await
        }
        [action @ ("storage_set" | "storage_view"), place @ ("json" | "bbolt")] => {
            let (store, place, is_settings) = (Arc::clone(&app.store), place.to_owned(), action == "storage_set");
            let result = {
                let _lock = talk.bot.questions.changing.lock().await;
                let place = Some(place);
                let (settings, viewed) = if is_settings { (place, None) } else { (None, place) };
                blocking(move || store.set_storage_preferences(settings.as_deref(), viewed.as_deref())).await
            };
            match result {
                Ok(()) => turn(talk, "4", talk.text("settings_saved")).await,
                Err(err) => talk.note(&talk.fill("settings_error", &[&err])).await,
            }
        }
        ["torznab_clear"] => change(talk, "3", |sets| sets.torznab_urls = None).await,
        ["jacred_clear"] => change(talk, "3", |sets| set_jacred(sets, String::new(), String::new())).await,
        [action] | [action, _] if let Some(switch) = Switch::of(action) => {
            change(talk, switch.page, |sets| {
                let field = (switch.field)(sets);
                *field = !*field;
            })
            .await
        }
        [action, value, ..] if let Some((number, value)) = Number::of(action).and_then(|number| Some((number, number.value(value)?))) => {
            change(talk, number.page, |sets| number.set(sets, value)).await
        }
        _ => talk.note(talk.text("callback_unknown")).await,
    }
}

/// Takes a message as the value of a setting if it answers such a question. The result is whether it does.
pub async fn answer(talk: &Talk, message: &Message) -> Result<bool> {
    let Some(question) = &message.reply_to_message else { return Ok(false) };
    let Some(Topic::Setting(setting)) = talk.bot.questions.take(question, talk.user.id) else { return Ok(false) };
    let answer = set_typed(talk, setting, message.text.trim()).await;
    talk.say(&answer).await.map(|()| true)
}

/// Changes a setting to a text. Returns what to say about it.
async fn set_typed(talk: &Talk, setting: &str, value: &str) -> String {
    let app = &talk.bot.app;
    if !talk.is_admin() {
        return talk.text("admin_only").to_owned();
    }
    if app.store.read_only() {
        return talk.text("settings_readonly").to_owned();
    }
    let is_cleared = matches!(&*value.to_lowercase(), "clear" | "очистить" | "-");
    let value = if is_cleared { "" } else { value };
    let mut answer = String::new();
    let mut indexer = None;
    if matches!(setting, "torznab_add" | "torznab_test") {
        let Some(typed) = read_indexer(value) else { return talk.text("settings_input_torznab_usage").to_owned() };
        if setting == "torznab_test" {
            return match torznab::test(&typed.host, &typed.key).await {
                Ok(()) => talk.text("settings_torznab_test_ok").to_owned(),
                Err(err) => talk.fill("settings_torznab_test_fail", &[&escape(&err.to_string())]),
            };
        }
        answer = talk.fill("settings_input_torznab_added", &[&escape(&typed.host)]);
        indexer = Some(typed);
    }
    let (mut value, mut key) = (value.to_owned(), String::new());
    if matches!(setting, "jacred_test" | "jacred_seturl") {
        (value, key) = read_jacred(&value);
    }
    if setting == "jacred_test" {
        return match jacred::test(&value, &key).await {
            _ if value.is_empty() => talk.text("settings_input_jacred_usage").to_owned(),
            Ok(()) => talk.text("settings_jacred_test_ok").to_owned(),
            Err(err) => talk.fill("settings_jacred_test_fail", &[&escape(&err.to_string())]),
        };
    }
    if setting == "torrentssavepath" && !value.is_empty() {
        match read_path(&value).await {
            Ok(path) => value = path,
            Err(err) => return talk.fill("settings_input_error", &[&escape(&err.to_string())]),
        }
    }
    if let Some((_, name, ..)) = TYPED.iter().find(|typed| typed.0 == setting && indexer.is_none()) {
        let shown = if value.is_empty() { "(cleared)".to_owned() } else { escape(&shorten(&value, 50)) };
        answer = talk.fill("settings_input_done", &[name, &shown]);
    }
    let _lock = talk.bot.questions.changing.lock().await;
    let mut sets = (*app.store.sets()).clone();
    match setting {
        "friendlyname" => sets.friendly_name = value,
        "torrentssavepath" => {
            sets.use_disk = !value.is_empty();
            sets.torrents_save_path = value;
        }
        "sslcert" => sets.ssl_cert = value,
        "sslkey" => sets.ssl_key = value,
        "tmdbkey" => sets.tmdb_settings.api_key = value,
        "jacred_seturl" => set_jacred(&mut sets, value, key),
        _ => sets.torznab_urls.get_or_insert_default().extend(indexer),
    }
    match app.change_settings(Some(sets)).await {
        Ok(()) => answer,
        Err(err) => talk.fill("settings_input_error", &[&escape(&err.to_string())]),
    }
}

/// Makes a path absolute. A folder that is not there will be created, but others have to be readable.
async fn read_path(path: &str) -> std::io::Result<String> {
    let path = std::path::absolute(Path::new(path))?;
    match tokio::fs::metadata(&path).await {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(path.to_string_lossy().into_owned()),
    }
}

/// Reads `URL|Key|Name|Categories|Type`, where all but the first may be missing.
fn read_indexer(text: &str) -> Option<TorznabConfig> {
    let mut parts = text.split('|').map(|part| part.trim().to_owned());
    let mut next = || parts.next().unwrap_or_default();
    let (host, key, name, categories, cat_type) = (next(), next(), next(), next(), next());
    if host.is_empty() {
        return None;
    }
    let host = if host.starts_with("http") { host } else { format!("https://{host}") };
    let cat_type = if cat_type.is_empty() { "default".to_owned() } else { cat_type };
    Some(TorznabConfig { host, key, name, categories, cat_type })
}

/// Reads `URL|Key`. The key may be missing.
fn read_jacred(text: &str) -> (String, String) {
    let (host, key) = text.split_once('|').unwrap_or((text, ""));
    let (host, key) = (host.trim(), key.trim().to_owned());
    let host = if host.is_empty() || host.starts_with("http") { host.to_owned() } else { format!("http://{host}") };
    (host, key)
}

/// An address switches the search on, no address switches it off.
fn set_jacred(sets: &mut BtSets, url: String, key: String) {
    sets.enable_jacred_search = !url.is_empty();
    (sets.jacred_url, sets.jacred_key) = (url, key);
}

/// `/preset <name>` or `/preset <setting> <value>...`
pub async fn preset(talk: &Talk, words: &[&str]) -> Result {
    let app = &talk.bot.app;
    if app.store.read_only() {
        return talk.say(talk.text("settings_readonly")).await;
    }
    let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    if !is_default(&words) && !apply(&mut (*app.store.sets()).clone(), &words) {
        return talk.say(talk.text("preset_usage")).await;
    }
    let text = format!("{}\n\n<code>{}</code>", talk.text("preset_confirm"), escape(&words.join(" ")));
    let message = talk.show(&text, &talk.yes_or_no("fpreset", "")).await?;
    talk.bot.questions.ask(&message, talk.user.id, Topic::Preset(words));
    Ok(())
}

/// Changes the settings once the user has agreed.
pub async fn apply_preset(talk: &Talk, is_sure: bool) -> Result {
    let app = &talk.bot.app;
    if !talk.is_admin() {
        return talk.note(talk.text("admin_only")).await;
    }
    let question = talk.message.as_ref().and_then(|message| talk.bot.questions.take(message, talk.user.id));
    talk.forget().await;
    let Some(Topic::Preset(words)) = question.filter(|_| is_sure) else {
        return talk.note(talk.text("canceled")).await;
    };
    if app.store.read_only() {
        return talk.note(talk.text("settings_readonly")).await;
    }
    talk.note("").await?;
    let result = {
        let _lock = talk.bot.questions.changing.lock().await;
        let mut sets = (*app.store.sets()).clone();
        let is_changed = !is_default(&words) && apply(&mut sets, &words);
        app.change_settings(is_changed.then_some(sets)).await
    };
    if let Err(err) = result {
        return talk.say(&talk.fill("settings_error", &[&escape(&err.to_string())])).await;
    }
    if is_default(&words) {
        return talk.say(talk.text("settings_reset_done")).await;
    }
    talk.say(&format!("{}{}", talk.text("preset_applied"), escape(&words.join(" ")))).await
}

fn is_default(words: &[String]) -> bool {
    matches!(words, [name] if matches!(&**name, "default" | "def" | "сброс"))
}

/// Applies a preset or single values. The result is whether all of it was understood.
fn apply(sets: &mut BtSets, words: &[String]) -> bool {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let values: &[&str] = match *words {
        ["performance" | "perf" | "производительность"] => {
            &["cache", "512", "preload", "95", "readahead", "100", "conn", "100", "timeout", "60", "port", "0", "down", "0", "up", "0", "retr", "1", "responsive", "on"]
        }
        ["storage" | "store" | "хранение"] => &["cache", "64", "preload", "25", "readahead", "50", "cachedrop", "on"],
        ["streaming" | "stream" | "стриминг"] => &["cache", "256", "preload", "75", "readahead", "95", "conn", "50", "responsive", "on"],
        ["low" | "minimal" | "минимум"] => &["cache", "64", "preload", "25", "readahead", "50", "conn", "25", "timeout", "30"],
        _ => &words,
    };
    let (pairs, rest) = values.as_chunks::<2>();
    !pairs.is_empty() && rest.is_empty() && pairs.iter().all(|[name, value]| apply_value(sets, name, value).is_some())
}

fn apply_value(sets: &mut BtSets, name: &str, value: &str) -> Option<()> {
    if let Some(number) = Number::of(name) {
        number.set(sets, number.value(value)?);
        return Some(());
    }
    let switch = Switch::of(name).filter(|switch| matches!(switch.action, "responsive" | "cachedrop"))?;
    *(switch.field)(sets) = match value {
        "1" | "on" | "true" | "да" | "yes" => true,
        "0" | "off" | "false" | "нет" | "no" => false,
        _ => return None,
    };
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(text: &str) -> Option<BtSets> {
        let mut sets = BtSets::default();
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        apply(&mut sets, &words).then_some(sets)
    }

    #[test]
    fn presets_change_only_what_they_name() {
        let expected = BtSets {
            cache_size: 64 << 20,
            preload_cache: 25,
            reader_read_a_head: 50,
            remove_cache_on_drop: true,
            ..BtSets::default()
        };
        assert_eq!(preset("storage"), Some(expected));
        let expected = BtSets { cache_size: 256 << 20, download_rate_limit: 0, retrackers_mode: 3, ..BtSets::default() };
        assert_eq!(preset("cache 256mb down inf retr replace"), Some(expected));
    }

    #[test]
    fn presets_with_mistakes_are_refused() {
        for text in ["", "fast", "cache", "cache 0", "cache x", "port 80", "preload 101", "conn 5 timeout", "dht off", "responsive x"] {
            assert_eq!(preset(text), None, "{text}");
        }
    }

    #[test]
    fn indexers_are_read_from_one_line() {
        let read = read_indexer("host/api | key||2000").unwrap();
        assert_eq!((&*read.host, &*read.key, &*read.name, &*read.categories, &*read.cat_type), ("https://host/api", "key", "", "2000", "default"));
        assert_eq!(read_indexer("|key"), None);
    }

    #[test]
    fn buttons_of_all_settings_are_understood() {
        for number in &NUMBERS {
            for (label, value) in number.choices {
                assert_eq!(number.value(&value.to_string()), Some(*value), "{} {label}", number.names[0]);
            }
        }
    }
}
