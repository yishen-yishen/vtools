use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

use super::{require, Account};
use crate::{
    core::{window::View, AppError, AppResult},
    platform::{clipboard, credentials},
};

pub(crate) const MAX_TEXT: usize = 8 * 1024;
const MAX_RESPONSE: usize = 96 * 1024;

const LANGUAGES: &[&str] = &[
    "BG", "CS", "DA", "DE", "EL", "EN", "ES", "ET", "FI", "FR", "HU", "ID", "IT", "JA", "KO", "LT",
    "LV", "NB", "NL", "PL", "PT", "RO", "RU", "SK", "SL", "SV", "TR", "UK", "ZH",
];

pub(crate) fn valid_target(value: &str) -> bool {
    (LANGUAGES.contains(&value) && !["EN", "PT", "ZH"].contains(&value))
        || ["EN-US", "EN-GB", "PT-BR", "PT-PT", "ZH-HANS", "ZH-HANT"].contains(&value)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub session_id: String,
    pub request_id: u64,
    text: String,
    source_lang: Option<String>,
    target_lang: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Translation {
    session_id: String,
    request_id: u64,
    translated_text: String,
    detected_source_lang: String,
}

#[derive(Deserialize)]
struct Payload {
    translations: Vec<Output>,
}
#[derive(Deserialize)]
struct Output {
    text: String,
    detected_source_language: String,
}

#[derive(Default)]
struct Task {
    session: String,
    sequence: u64,
    cancel: Option<watch::Sender<bool>>,
    result: Option<Translation>,
    copied: bool,
}

pub(crate) struct Service {
    client: Option<reqwest::Client>,
    task: Mutex<Task>,
}

impl Default for Service {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(12))
            .build()
            .ok();
        Self {
            client,
            task: Mutex::new(Task::default()),
        }
    }
}

impl Service {
    pub fn cancel_all(&self) {
        let mut task = self.task.lock().unwrap();
        invalidate(&mut task);
    }

    pub fn cancel(&self, session: &str, request: u64) {
        let mut task = self.task.lock().unwrap();
        if task.session == session && task.sequence <= request {
            task.sequence = request;
            invalidate(&mut task);
        }
    }

    pub async fn submit(app: AppHandle, request: Request) -> AppResult<Translation> {
        let preferences = require(&app, &request.session_id, View::Translation)?;
        validate(&request)?;
        let service = app.state::<Self>();
        let client = service.client.as_ref().ok_or(AppError::Unavailable)?;
        let mut cancelled = {
            let mut task = service.task.lock().unwrap();
            if task.session == request.session_id && request.request_id <= task.sequence {
                return Err(AppError::Cancelled);
            }
            invalidate(&mut task);
            let (send, receive) = watch::channel(false);
            *task = Task {
                session: request.session_id.clone(),
                sequence: request.request_id,
                cancel: Some(send),
                ..Task::default()
            };
            receive
        };
        let operation = async {
            let key = credentials::read(app.clone(), preferences.account)
                .await?
                .ok_or(AppError::AuthFailed)?;
            translate(client, preferences.account, &key, &request).await
        };
        let outcome = tokio::select! {
            biased;
            _ = cancelled.changed() => return Err(AppError::Cancelled),
            result = operation => result,
        };
        require(&app, &request.session_id, View::Translation)?;
        let mut task = service.task.lock().unwrap();
        if task.session != request.session_id
            || task.sequence != request.request_id
            || task.cancel.is_none()
        {
            return Err(AppError::Cancelled);
        }
        task.cancel = None;
        let output = outcome?;
        let result = Translation {
            session_id: request.session_id,
            request_id: request.request_id,
            translated_text: output.text,
            detected_source_lang: output.detected_source_language,
        };
        task.result = Some(result.clone());
        Ok(result)
    }

    pub async fn copy(app: AppHandle, session: String, request: u64) -> AppResult<()> {
        require(&app, &session, View::Translation)?;
        let service = app.state::<Self>();
        let text = {
            let mut task = service.task.lock().unwrap();
            let result = task
                .result
                .as_ref()
                .filter(|value| value.session_id == session && value.request_id == request)
                .ok_or(AppError::NotFound)?;
            if task.copied {
                return Ok(());
            }
            let text = result.translated_text.clone();
            task.copied = true;
            text
        };
        let outcome = clipboard::write(app.clone(), clipboard::Content::Text(text)).await;
        if outcome.is_err() {
            let mut task = service.task.lock().unwrap();
            if task.session == session && task.sequence == request {
                task.copied = false;
            }
        }
        outcome.map(|_| ())
    }
}

fn invalidate(task: &mut Task) {
    if let Some(send) = task.cancel.take() {
        let _ = send.send(true);
    }
    task.result = None;
}

fn validate(request: &Request) -> AppResult<()> {
    if request.request_id == 0
        || request.request_id >= 1 << 53
        || request.text.trim().is_empty()
        || request.text.len() > MAX_TEXT
        || !valid_target(&request.target_lang)
        || request
            .source_lang
            .as_deref()
            .is_some_and(|source| !LANGUAGES.contains(&source))
    {
        return Err(AppError::InvalidInput);
    }
    Ok(())
}

fn endpoint(account: Account) -> &'static str {
    match account {
        Account::Free => "https://api-free.deepl.com/v2/translate",
        Account::Pro => "https://api.deepl.com/v2/translate",
    }
}

async fn translate(
    client: &reqwest::Client,
    account: Account,
    key: &str,
    request: &Request,
) -> AppResult<Output> {
    #[derive(Serialize)]
    struct Input<'a> {
        text: [&'a str; 1],
        #[serde(skip_serializing_if = "Option::is_none")]
        source_lang: Option<&'a str>,
        target_lang: &'a str,
    }
    let input = Input {
        text: [&request.text],
        source_lang: request.source_lang.as_deref(),
        target_lang: &request.target_lang,
    };
    let mut response = client
        .post(endpoint(account))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("DeepL-Auth-Key {key}"),
        )
        .json(&input)
        .send()
        .await
        .map_err(map_network)?;
    map_status(response.status().as_u16())?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE as u64)
    {
        return Err(AppError::Unavailable);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_network)? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err(AppError::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    let payload: Payload = serde_json::from_slice(&bytes).map_err(|_| AppError::Unavailable)?;
    payload
        .translations
        .into_iter()
        .next()
        .ok_or(AppError::Unavailable)
}

fn map_status(status: u16) -> AppResult<()> {
    match status {
        200 => Ok(()),
        400 => Err(AppError::InvalidInput),
        401 | 403 => Err(AppError::AuthFailed),
        429 => Err(AppError::RateLimited),
        456 => Err(AppError::QuotaExceeded),
        _ => Err(AppError::Unavailable),
    }
}

fn map_network(error: reqwest::Error) -> AppError {
    if error.is_timeout() {
        AppError::Timeout
    } else {
        AppError::Network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_service_errors_and_keeps_fixed_hosts() {
        assert_eq!(map_status(403), Err(AppError::AuthFailed));
        assert_eq!(map_status(429), Err(AppError::RateLimited));
        assert_eq!(map_status(456), Err(AppError::QuotaExceeded));
        assert!(endpoint(Account::Free).starts_with("https://api-free.deepl.com/"));
        assert!(endpoint(Account::Pro).starts_with("https://api.deepl.com/"));
    }

    #[test]
    fn cancellation_invalidates_completed_output() {
        let mut task = Task {
            sequence: 3,
            result: Some(Translation {
                session_id: "7".into(),
                request_id: 3,
                translated_text: "result".into(),
                detected_source_lang: "EN".into(),
            }),
            ..Task::default()
        };
        invalidate(&mut task);
        assert!(task.result.is_none());
        assert_eq!(task.sequence, 3);
    }
}
