//! The part of the Telegram Bot API that the bot uses.

use super::config::Config;
use crate::http_client::{self, FetchError};
use bytes::Bytes;
use futures_util::Stream;
use reqwest::multipart::{Form, Part};
use reqwest::{Body, Client, RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
/// How long Telegram waits for news before it answers with none
const POLL: Duration = Duration::from_secs(50);
/// Telegram limits the number of messages: how long to wait for a permission, and how often
const MAX_PAUSE: u64 = 60;
const MAX_PAUSES: usize = 3;
const MAX_DOWNLOAD: usize = 64 << 20;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Telegram does not want to do it
    #[error("telegram: {description} ({code})")]
    Refused { code: i64, description: String, retry_after: Option<u64> },
    #[error("{0}")]
    Failed(#[from] FetchError),
}

impl From<reqwest::Error> for ApiError {
    /// The address, which contains the token, does not get into the text.
    fn from(err: reqwest::Error) -> Self {
        Self::Failed(err.into())
    }
}

impl ApiError {
    /// Whether the same request may work later.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Refused { code, .. } => *code == 429 || *code >= 500,
            Self::Failed(_) => true,
        }
    }

    fn is_unchanged(&self) -> bool {
        matches!(self, Self::Refused { description, .. } if description.contains("message is not modified"))
    }
}

pub type Result<T = ()> = std::result::Result<T, ApiError>;

#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error_code: i64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    parameters: Parameters,
}

#[derive(Debug, Default, Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub username: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Chat {
    pub id: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Document {
    pub file_id: String,
    pub file_name: String,
    pub mime_type: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    #[serde(rename = "message_id")]
    pub id: i64,
    pub chat: Chat,
    #[serde(rename = "message_thread_id")]
    thread: Option<i64>,
    /// Replies in chats without topics have a thread too, but nothing can be sent there
    #[serde(default)]
    is_topic_message: bool,
    pub from: Option<User>,
    #[serde(default)]
    pub text: String,
    pub document: Option<Document>,
    pub reply_to_message: Option<Box<Message>>,
    pub reply_markup: Option<Keyboard>,
}

impl Message {
    /// Where answers belong.
    pub fn place(&self) -> Place {
        Place { chat: self.chat.id, thread: self.thread.filter(|_| self.is_topic_message) }
    }
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    pub message: Option<Message>,
    #[serde(default)]
    pub data: String,
}

#[derive(Debug, Deserialize)]
pub struct InlineQuery {
    pub id: String,
    pub from: User,
    #[serde(default)]
    pub query: String,
}

#[derive(Debug, Deserialize)]
pub struct Update {
    pub message: Option<Message>,
    pub callback_query: Option<CallbackQuery>,
    pub inline_query: Option<InlineQuery>,
}

/// Buttons under a message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyboard {
    #[serde(default)]
    pub inline_keyboard: Vec<Vec<Button>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// Comes back when the button is pressed: a line feed, the action and its arguments
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub callback_data: String,
}

impl Button {
    /// The arguments are separated by `|`.
    pub fn new(text: impl Into<String>, action: &str, arguments: &str) -> Self {
        let separator = if arguments.is_empty() { "" } else { "|" };
        Self { text: text.into(), url: String::new(), callback_data: format!("\x0c{action}{separator}{arguments}") }
    }

    pub fn link(text: impl Into<String>, url: String) -> Self {
        Self { text: text.into(), url, callback_data: String::new() }
    }
}

impl Keyboard {
    pub fn row(buttons: impl Into<Vec<Button>>) -> Self {
        Self { inline_keyboard: vec![buttons.into()] }
    }
}

/// Where messages go.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub chat: i64,
    pub thread: Option<i64>,
}

#[derive(Serialize)]
struct Text<'a> {
    chat_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    message_thread_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<i64>,
    text: &'a str,
    parse_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_markup: Option<&'a Keyboard>,
}

pub struct Api {
    client: Client,
    host: String,
    token: String,
}

impl Api {
    pub fn new(config: &Config, token: String) -> reqwest::Result<Self> {
        let mut builder = http_client::builder().connect_timeout(Duration::from_secs(30));
        if let Some(proxy) = config.proxy() {
            builder = builder.no_proxy().proxy(proxy);
        }
        Ok(Self { client: builder.build()?, host: config.host_tg.trim_end_matches('/').to_owned(), token })
    }

    /// Whether files go to Telegram itself and not to a server of one's own, which takes larger ones.
    pub fn is_official(&self) -> bool {
        self.host == super::config::TELEGRAM
    }

    fn address(&self, method: &str) -> String {
        format!("{}/bot{}/{method}", self.host, self.token)
    }

    async fn read<T: DeserializeOwned>(response: Response) -> Result<T> {
        let status = response.status();
        let body = http_client::read_body(response, MAX_DOWNLOAD).await?;
        let failed = |err: serde_json::Error| {
            if status.is_success() { FetchError::Request(err.to_string()) } else { FetchError::Status(status) }
        };
        let answer: Answer = serde_json::from_slice(&body).map_err(failed)?;
        if !answer.ok {
            let Answer { error_code: code, description, parameters, .. } = answer;
            return Err(ApiError::Refused { code, description, retry_after: parameters.retry_after });
        }
        Ok(serde_json::from_value(answer.result).map_err(failed)?)
    }

    /// Repeats a request that Telegram puts off.
    async fn call<T: DeserializeOwned>(&self, method: &str, parameters: &impl Serialize) -> Result<T> {
        let request = || self.client.post(self.address(method)).timeout(TIMEOUT).json(parameters);
        self.send(request).await
    }

    async fn send<T: DeserializeOwned>(&self, request: impl Fn() -> RequestBuilder) -> Result<T> {
        let mut pauses = 0;
        loop {
            match Self::read(request().send().await?).await {
                Err(ApiError::Refused { retry_after: Some(pause), .. }) if pause <= MAX_PAUSE && pauses < MAX_PAUSES => {
                    pauses += 1;
                    tokio::time::sleep(Duration::from_secs(pause)).await;
                }
                other => return other,
            }
        }
    }

    pub async fn me(&self) -> Result<User> {
        self.call("getMe", &json!({})).await
    }

    pub async fn set_commands(&self, commands: &[(&str, &str)]) -> Result {
        let commands: Vec<_> = commands.iter().map(|(name, description)| json!({"command": name, "description": description})).collect();
        self.call::<Value>("setMyCommands", &json!({"commands": commands})).await.map(drop)
    }

    /// Waits for news. What came before `offset` will not come again. Every update is decoded by
    /// itself, so one that is not understood does not stop the others.
    pub async fn updates(&self, offset: i64) -> Result<Vec<Value>> {
        let kinds = ["message", "callback_query", "inline_query"];
        let parameters = json!({"offset": offset, "timeout": POLL.as_secs(), "allowed_updates": kinds});
        let request = self.client.post(self.address("getUpdates")).timeout(POLL + Duration::from_secs(15)).json(&parameters);
        Self::read(request.send().await?).await
    }

    pub async fn send_text(&self, to: Place, text: &str, keyboard: Option<&Keyboard>) -> Result<Message> {
        let parameters = Text {
            chat_id: to.chat,
            message_thread_id: to.thread,
            message_id: None,
            text,
            parse_mode: "HTML",
            reply_markup: keyboard,
        };
        self.call("sendMessage", &parameters).await
    }

    pub async fn edit(&self, message: &Message, text: &str, keyboard: Option<&Keyboard>) -> Result {
        let parameters = Text {
            chat_id: message.chat.id,
            message_thread_id: None,
            message_id: Some(message.id),
            text,
            parse_mode: "HTML",
            reply_markup: keyboard,
        };
        match self.call::<Value>("editMessageText", &parameters).await {
            Err(err) if !err.is_unchanged() => Err(err),
            _ => Ok(()),
        }
    }

    pub async fn delete(&self, message: &Message) -> Result {
        self.call::<Value>("deleteMessage", &json!({"chat_id": message.chat.id, "message_id": message.id})).await.map(drop)
    }

    /// Ends the waiting of a pressed button, with a note if there is something to say.
    pub async fn answer_button(&self, query: &str, note: &str) -> Result {
        let mut parameters = json!({"callback_query_id": query});
        if !note.is_empty() {
            parameters["text"] = note.into();
        }
        self.call::<Value>("answerCallbackQuery", &parameters).await.map(drop)
    }

    pub async fn answer_inline(&self, query: &str, results: &[Value]) -> Result {
        let parameters = json!({"inline_query_id": query, "results": results, "cache_time": 60, "is_personal": true, "next_offset": ""});
        self.call::<Value>("answerInlineQuery", &parameters).await.map(drop)
    }

    /// Shows for some seconds that a file is being sent.
    pub async fn show_upload(&self, to: Place) -> Result {
        let mut parameters = json!({"chat_id": to.chat, "action": "upload_video"});
        if let Some(thread) = to.thread {
            parameters["message_thread_id"] = thread.into();
        }
        self.call::<Value>("sendChatAction", &parameters).await.map(drop)
    }

    /// Gets a file somebody has sent.
    pub async fn download(&self, file: &str) -> Result<Vec<u8>> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            file_path: String,
        }
        let File { file_path } = self.call("getFile", &json!({"file_id": file})).await?;
        let address = format!("{}/file/bot{}/{file_path}", self.host, self.token);
        let response = self.client.get(address).timeout(TIMEOUT).send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(FetchError::Status(status).into());
        }
        Ok(http_client::read_body(response, MAX_DOWNLOAD).await?)
    }

    pub async fn send_file(&self, to: Place, name: &str, caption: &str, data: Vec<u8>) -> Result {
        let data = Bytes::from(data);
        self.send::<Value>(|| {
            let part = Part::stream(data.clone()).file_name(name.to_owned());
            self.client.post(self.address("sendDocument")).timeout(TIMEOUT).multipart(form(to, name, caption, part))
        })
        .await
        .map(drop)
    }

    /// Sends a file of any size while it is being read. There is no time limit.
    pub async fn send_stream<S>(&self, to: Place, name: &str, caption: &str, length: u64, data: S) -> Result
    where
        S: Stream<Item = io::Result<Bytes>> + Send + 'static,
    {
        let part = Part::stream_with_length(Body::wrap_stream(data), length).file_name(name.to_owned());
        let request = self.client.post(self.address("sendDocument")).multipart(form(to, name, caption, part));
        Self::read::<Value>(request.send().await?).await.map(drop)
    }
}

fn form(to: Place, name: &str, caption: &str, file: Part) -> Form {
    let mut form = Form::new().text("chat_id", to.chat.to_string());
    if let Some(thread) = to.thread {
        form = form.text("message_thread_id", thread.to_string());
    }
    let form = form.text("caption", caption.to_owned()).text("parse_mode", "HTML").text("file_name", name.to_owned());
    form.part("document", file)
}
