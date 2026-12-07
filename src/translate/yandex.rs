//! Yandex Cloud Translate v2 (API key + folder id required).

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, Result};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{cancelled, lang_code, net_err, short, Request, Translation, Translator};

const ENDPOINT: &str = "https://translate.api.cloud.yandex.net/translate/v2/translate";

pub struct Yandex {
    client: reqwest::Client,
    key: String,
    folder: String,
}

impl Yandex {
    pub fn new(client: reqwest::Client, key: String, folder: String) -> Self {
        Self {
            client,
            key,
            folder,
        }
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        if self.key.trim().is_empty() || self.folder.trim().is_empty() {
            return Err(anyhow!("не заданы API-ключ и/или folder_id Yandex"));
        }
        let source = lang_code(req.source);
        let mut body = json!({
            "folderId": self.folder,
            "texts": [req.text],
            "targetLanguageCode": lang_code(req.target),
        });
        if source != "auto" {
            body["sourceLanguageCode"] = json!(source);
        }

        let response = self
            .client
            .post(ENDPOINT)
            .header("Authorization", format!("Api-Key {}", self.key))
            .json(&body)
            .send()
            .await
            .map_err(net_err)?;
        let status = response.status();
        let text = response.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(anyhow!("HTTP {status}: {}", short(&text)));
        }

        let value: serde_json::Value = serde_json::from_str(&text)?;
        let first = value
            .pointer("/translations/0")
            .ok_or_else(|| anyhow!("неожиданный ответ: {}", short(&text)))?;
        let translated = first
            .get("text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("нет поля text"))?
            .to_string();
        let detected = first
            .get("detectedLanguageCode")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(Translation {
            text: translated,
            detected,
            engine: "Yandex Translate v2".to_string(),
        })
    }
}

impl Translator for Yandex {
    fn name(&self) -> &'static str {
        "Yandex Translate v2"
    }

    fn translate<'a>(
        &'a self,
        req: Request<'a>,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Translation>> + Send + 'a>> {
        Box::pin(async move {
            tokio::select! {
                _ = cancel.cancelled() => Err(cancelled()),
                r = self.fetch(req) => r,
            }
        })
    }

    fn check<'a>(
        &'a self,
        source: &'a str,
        target: &'a str,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.translate(
                Request {
                    text: "ping",
                    source,
                    target,
                },
                cancel,
            )
            .await
            .map(|_| ())
        })
    }
}
