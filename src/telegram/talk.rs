//! One message or pressed button, and how to answer it.

use super::Bot;
use super::api::{Button, Keyboard, Message, Place, Result, User};
use super::texts::Language;
use crate::config::InfoHash;
use crate::engine::metainfo::parse_hash;
use crate::library::Found;
use std::fmt::Display;
use std::sync::Arc;

pub struct Talk {
    pub bot: Arc<Bot>,
    pub user: User,
    /// What was received, or the message with the pressed button
    pub message: Option<Message>,
    /// The pressed button; Telegram waits for an answer
    pub press: Option<String>,
}

/// Reads a hash of 40 characters.
pub fn hash(text: &str) -> Option<InfoHash> {
    let is_hash = text.len() == 40 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_hash.then(|| parse_hash(text).ok()).flatten()
}

impl Talk {
    pub fn language(&self) -> Language {
        self.bot.languages.of(self.user.id)
    }

    pub fn text(&self, key: &'static str) -> &'static str {
        self.language().text(key)
    }

    pub fn fill(&self, key: &'static str, values: &[&(dyn Display + Sync)]) -> String {
        self.language().fill(key, values)
    }

    pub fn is_admin(&self) -> bool {
        self.bot.config.is_admin(self.user.id)
    }

    /// The chat of the message, which may be a group.
    pub fn here(&self) -> Place {
        self.message.as_ref().map_or(self.private(), Message::place)
    }

    /// The chat with the user alone.
    pub fn private(&self) -> Place {
        Place { chat: self.user.id, thread: None }
    }

    pub async fn say(&self, text: &str) -> Result {
        self.bot.api.send_text(self.here(), text, None).await.map(drop)
    }

    pub async fn show(&self, text: &str, keyboard: &Keyboard) -> Result<Message> {
        self.bot.api.send_text(self.here(), text, Some(keyboard)).await
    }

    /// Asks for a yes or no, which comes back as `1` or `0`.
    pub async fn ask(&self, question: &str, action: &str) -> Result {
        self.show(question, &self.yes_or_no(action, "")).await.map(drop)
    }

    pub fn yes_or_no(&self, action: &str, argument: &str) -> Keyboard {
        let button = |key, value| Button::new(self.text(key), action, &format!("{argument}{value}"));
        Keyboard::row([button("btn_yes", 1), button("btn_no", 0)])
    }

    /// Answers the pressed button, with a note over the chat if there is something to say.
    pub async fn note(&self, text: &str) -> Result {
        match &self.press {
            Some(press) => self.bot.api.answer_button(press, text).await,
            None => Ok(()),
        }
    }

    /// Deletes the message with the pressed button.
    pub async fn forget(&self) {
        if let Some(message) = &self.message
            && let Err(err) = self.bot.api.delete(message).await
        {
            tracing::debug!("Telegram bot cannot delete a message: {err}");
        }
    }

    /// Changes the message with the pressed button, or sends a new one if that does not work.
    pub async fn replace(&self, text: &str, keyboard: &Keyboard) -> Result {
        if let Some(message) = &self.message
            && self.bot.api.edit(message, text, Some(keyboard)).await.is_ok()
        {
            return Ok(());
        }
        self.show(text, keyboard).await.map(drop)
    }

    /// The torrent a word stands for: its hash or its number in the list. Without a word it is the
    /// torrent of the message this one replies to.
    pub async fn torrent(&self, word: Option<&&str>) -> Option<InfoHash> {
        let Some(word) = word else {
            let replied = self.message.as_ref()?.reply_to_message.as_ref()?;
            let buttons = &replied.reply_markup.as_ref()?.inline_keyboard;
            return buttons.iter().flatten().flat_map(|button| button.callback_data.split('|')).find_map(hash);
        };
        if let Some(hash) = hash(word) {
            return Some(hash);
        }
        let number = word.parse::<usize>().ok()?.checked_sub(1)?;
        self.bot.app.library.list().await.get(number).map(Found::hash)
    }

    pub fn not_found(&self, hash: InfoHash) -> String {
        format!("{}:\n<code>{hash}</code>", self.text("torrent_not_found"))
    }
}
