//! Commands of players, which come as SOAP.

use super::device::{Device, xml_answer};
use super::directory::{self, Object};
use crate::web::content::plain_error;
use crate::web::middleware::request_host;
use crate::xml::{self, Element, escape};
use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use std::sync::Arc;

const ENVELOPE: &str = "http://schemas.xmlsoap.org/soap/envelope/";

const DIDL: &str = "<DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
    xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dlna=\"urn:schemas-dlna-org:metadata-1-0/\">";

/// Samsung TVs ask for it
const FEATURES: &str = r#"<Features xmlns="urn:schemas-upnp-org:av:avs" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="urn:schemas-upnp-org:av:avs http://www.upnp.org/schemas/av/avs.xsd">
	<Feature name="samsung.com_BASICVIEW" version="1">
		<container id="0" type="object.item.audioItem"/> // "A"
		<container id="0" type="object.item.videoItem"/> // "V"
		<container id="0" type="object.item.imageItem"/> // "I"
	</Feature>
</Features>"#;

const PROTOCOLS: &str = include_str!("protocols.txt");

/// An error that the player gets.
#[derive(Debug, PartialEq, Eq)]
pub struct Fault {
    code: u16,
    text: String,
}

impl Fault {
    pub fn new(code: u16, text: impl Into<String>) -> Self {
        Self { code, text: text.into() }
    }

    pub fn no_such_object(text: impl Into<String>) -> Self {
        Self::new(701, text)
    }

    fn invalid_action() -> Self {
        Self::new(401, "Invalid Action")
    }

    fn to_xml(&self) -> String {
        format!(
            "<Fault xmlns=\"{ENVELOPE}\">\n  <faultcode>{ENVELOPE}:Client</faultcode>\n  <faultstring>UPnPError</faultstring>\n  <detail>\n    \
             <UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\">\n      <errorCode>{}</errorCode>\n      \
             <errorDescription>{}</errorDescription>\n    </UPnPError>\n  </detail>\n</Fault>",
            self.code,
            escape(&self.text)
        )
    }
}

/// What a command is for: `"urn:schemas-upnp-org:service:ContentDirectory:1#Browse"`
#[derive(Debug, Default, PartialEq, Eq)]
struct Command<'a> {
    service: &'a str,
    /// The last but one part of it
    kind: &'a str,
    action: &'a str,
}

impl<'a> Command<'a> {
    fn parse(text: &'a str) -> Result<Self, &'a str> {
        let Some((service, action)) = text.trim().trim_matches('"').rsplit_once('#') else { return Ok(Self::default()) };
        let kind = || {
            let (service, version) = service.rsplit_once(':')?;
            let (start, kind) = service.rsplit_once(':')?;
            let is_service = start.starts_with("urn:") && start.ends_with(":service") && !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit());
            is_service.then_some(kind)
        };
        Ok(Self { service, kind: kind().ok_or(service)?, action })
    }
}

type Results = Vec<(&'static str, String)>;

pub async fn control(State(device): State<Arc<Device>>, request: Parts, body: Bytes) -> Response {
    let header = request.headers.get("soapaction").and_then(|value| value.to_str().ok()).unwrap_or_default();
    let refuse = |text: &str| plain_error(HeaderMap::new(), StatusCode::BAD_REQUEST, text);
    let command = match Command::parse(header) {
        Ok(command) => command,
        Err(service) => return refuse(service),
    };
    let body = String::from_utf8_lossy(&body);
    let Some(envelope) = xml::parse(&body) else { return refuse("EOF") };
    if envelope.name.space != ENVELOPE || envelope.name.local != "Envelope" {
        return refuse("expected element <Envelope> in name space http://schemas.xmlsoap.org/soap/envelope/");
    }
    let arguments = envelope.child("Body").and_then(|body| body.children.first());
    let results = match command.kind {
        "ContentDirectory" => browse_directory(&device, &request, command.action, arguments).await,
        "ConnectionManager" => connections(command.action),
        "X_MS_MediaReceiverRegistrar" => registrar(&device, command.action),
        kind => Err(Fault::new(401, format!("Invalid service: {kind}"))),
    };
    let (status, content) = match results {
        Ok(results) => {
            let results: Vec<String> = results.iter().map(|(name, value)| format!("<{name}>{}</{name}>", escape(value))).collect();
            let action = command.action;
            let text = format!("<u:{action}Response xmlns:u=\"{}\">{}</u:{action}Response>", escape(command.service), results.join("\n"));
            (StatusCode::OK, text)
        }
        Err(fault) => {
            tracing::debug!("DLNA: {header}: {} {}", fault.code, fault.text);
            (StatusCode::INTERNAL_SERVER_ERROR, fault.to_xml())
        }
    };
    // Samsung's Frame TVs show nothing if quotes are escaped
    let content = content.replace("&#34;", "\"");
    xml_answer(
        status,
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?><s:Envelope xmlns:s=\"{ENVELOPE}\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{content}</s:Body></s:Envelope>"
        ),
    )
}

fn update_id() -> String {
    std::process::id().to_string()
}

async fn browse_directory(device: &Device, request: &Parts, action: &str, arguments: Option<&Element<'_>>) -> Result<Results, Fault> {
    Ok(match action {
        "Browse" => return browse(device, request, arguments).await,
        "GetSystemUpdateID" => vec![("Id", update_id())],
        "GetSortCapabilities" => vec![("SortCaps", "dc:title".to_owned())],
        "GetSearchCapabilities" => vec![("SearchCaps", String::new())],
        "X_GetFeatureList" => vec![("FeatureList", FEATURES.to_owned())],
        "X_SetBookmark" => Vec::new(),
        _ => return Err(Fault::invalid_action()),
    })
}

async fn browse(device: &Device, request: &Parts, arguments: Option<&Element<'_>>) -> Result<Results, Fault> {
    let argument = |name: &str| arguments.and_then(|arguments| arguments.child(name)).map(Element::text).unwrap_or_default();
    let number = |name: &str| match argument(name).trim() {
        "" => Ok(0),
        text => text.parse::<i64>().map_err(|_| Fault::new(501, format!("strconv.ParseInt: parsing {text:?}: invalid syntax"))),
    };
    let (start, count) = (number("StartingIndex")?, number("RequestedCount")?);
    let path = directory::path_of(&argument("ObjectID")).map_err(Fault::no_such_object)?;
    let host = request_host(&request.uri, &request.headers);
    let (objects, total) = match &*argument("BrowseFlag") {
        "BrowseDirectChildren" => {
            let objects = directory::children(&device.app, &path, host).await;
            let count = usize::try_from(count).ok().filter(|count| *count > 0).unwrap_or(usize::MAX);
            let total = objects.len();
            (objects.into_iter().skip(usize::try_from(start).unwrap_or_default()).take(count).collect(), total)
        }
        "BrowseMetadata" => {
            let object = directory::describe(&device.app, &path).await;
            (vec![object.ok_or_else(|| Fault::new(501, "meta not found"))?], 1)
        }
        flag => return Err(Fault::new(600, format!("unhandled browse flag: {flag}"))),
    };
    let mut list = DIDL.to_owned();
    for object in &objects {
        Object::write(object, &mut list);
    }
    Ok(vec![
        ("Result", list + "</DIDL-Lite>"),
        ("NumberReturned", objects.len().to_string()),
        ("TotalMatches", total.to_string()),
        ("UpdateID", update_id()),
    ])
}

fn connections(action: &str) -> Result<Results, Fault> {
    Ok(match action {
        "GetProtocolInfo" => vec![("Source", PROTOCOLS.trim_end().replace('\n', ",")), ("Sink", String::new())],
        "GetCurrentConnectionIDs" => vec![("ConnectionIDs", String::new())],
        // Go only knows it with a dot in front, by mistake
        "GetCurrentConnectionInfo" | ".GetCurrentConnectionInfo" => vec![
            ("ConnectionID", "0"),
            ("RcsID", "-1"),
            ("AVTransportID", "-1"),
            ("ProtocolInfo", ""),
            ("PeerConnectionManager", ""),
            ("PeerConnectionID", "-1"),
            ("Direction", "Output"),
            ("Status", "OK"),
        ]
        .into_iter()
        .map(|(name, value)| (name, value.to_owned()))
        .collect(),
        _ => return Err(Fault::invalid_action()),
    })
}

/// Xbox and Windows Media Player ask whether they may use the server.
fn registrar(device: &Device, action: &str) -> Result<Results, Fault> {
    Ok(match action {
        "IsAuthorized" | "IsValidated" => vec![("Result", "1".to_owned())],
        "RegisterDevice" => vec![("RegistrationRespMsg", device.uuid().to_owned())],
        _ => return Err(Fault::invalid_action()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read() {
        let service = "urn:schemas-upnp-org:service:ContentDirectory:1";
        let browse = Command { service, kind: "ContentDirectory", action: "Browse" };
        assert_eq!(Command::parse(&format!("\"{service}#Browse\"")).as_ref(), Ok(&browse));
        assert_eq!(Command::parse(&format!("{service}#Browse")), Ok(browse));
        assert_eq!(Command::parse(""), Ok(Command::default()));
        for wrong in ["urn:nope", "urn:a:service:b:x", "urn:a:service:b:", "a:service:b:1", "urn:a:device:b:1"] {
            assert_eq!(Command::parse(&format!("\"{wrong}#x\"")), Err(wrong));
        }
    }
}
