//! Google Translate — unofficial free endpoint (no API key).

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

use super::{cancelled, lang_code, net_err, short, Request, Translation, Translator};

const ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";

pub struct GoogleFree {
    client: reqwest::Client,
}

impl GoogleFree {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    async fn fetch(&self, req: Request<'_>) -> Result<Translation> {
        let sl = lang_code(req.source);
        let tl = lang_code(req.target);
        // Текст уходит в теле `application/x-www-form-urlencoded` POST-запроса,
        // поэтому длинные фрагменты не упираются в ограничение длины URL.
        let response = self
            .client
            .post(ENDPOINT)
            .query(&[("client", "gtx"), ("sl", sl), ("tl", tl), ("dt", "t")])
            .form(&[("q", req.text)])
            .send()
            .await
            .map_err(net_err)?;

        let status = response.status();
        let body = response.text().await.map_err(net_err)?;
        if !status.is_success() {
            return Err(anyhow!("HTTP {status}: {}", short(&body)));
        }

        let value: serde_json::Value = serde_json::from_str(&body)?;
        let segments = value
            .get(0)
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("неожиданный ответ: {}", short(&body)))?;

        let mut text = String::new();
        for seg in segments {
            if let Some(part) = seg.get(0).and_then(|v| v.as_str()) {
                text.push_str(part);
            }
        }
        if text.trim().is_empty() {
            return Err(anyhow!("пустой перевод"));
        }
        let detected = value
            .get(2)
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(Translation {
            text,
            detected,
            engine: "Google (бесплатный)".to_string(),
        })
    }
}

impl Translator for GoogleFree {
    fn name(&self) -> &'static str {
        "Google (бесплатный)"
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
