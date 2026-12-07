//! Google Cloud Translation API v2 (API key required).

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::{cancelled, lang_code, net_err, short, Request, Translation, Translator};

const ENDPOINT: &str = "https://translation.googleapis.com/language/translate/v2";

pub struct GoogleCloud {
    client: reqwest::Client,
    key: String,
}

impl GoogleCloud {
    pub fn new(client: reqwest::Client, key: String) -> Self {
        Self { client, key }
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        if self.key.trim().is_empty() {
            return Err(anyhow!("не задан API-ключ Google Cloud"));
        }
        let source = lang_code(req.source);
        let mut form: Vec<(&str, &str)> = vec![
            ("q", req.text),
            ("target", lang_code(req.target)),
            ("format", "text"),
        ];
        if source != "auto" {
            form.push(("source", source));
        }

        let response = self
            .client
            .post(ENDPOINT)
            .query(&[("key", self.key.as_str())])
            .form(&form)
            .send()
            .await
            .map_err(net_err)?;
        let status = response.status();
        let body = response.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(anyhow!("HTTP {status}: {}", short(&body)));
        }

        let value: serde_json::Value = serde_json::from_str(&body)?;
        let first = value
            .pointer("/data/translations/0")
            .ok_or_else(|| anyhow!("неожиданный ответ: {}", short(&body)))?;
        let text = first
            .get("translatedText")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("нет translatedText"))?
            .to_string();
        let detected = first
            .get("detectedSourceLanguage")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(Translation {
            text,
            detected,
            engine: "Google Cloud API v2".to_string(),
        })
    }
}

impl Translator for GoogleCloud {
    fn name(&self) -> &'static str {
        "Google Cloud API v2"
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
