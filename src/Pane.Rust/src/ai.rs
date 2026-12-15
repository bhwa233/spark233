use crate::{
    platform::{credentials, http},
    storage,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io, path::Path};
use url::Url;

pub mod login;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    DeepSeek,
    Qwen,
    Glm,
    #[default]
    OpenAi,
    ChatGptAccount,
    CustomOpenAi,
    CustomAnthropic,
}

impl Provider {
    pub const ALL: [Self; 7] = [
        Self::DeepSeek,
        Self::Qwen,
        Self::Glm,
        Self::OpenAi,
        Self::ChatGptAccount,
        Self::CustomOpenAi,
        Self::CustomAnthropic,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::DeepSeek => "DeepSeek",
            Self::Qwen => "Qwen",
            Self::Glm => "GLM",
            Self::OpenAi => "OpenAI",
            Self::ChatGptAccount => crate::i18n::tr("ChatGPT 账户", "ChatGPT Account"),
            Self::CustomOpenAi => {
                crate::i18n::tr("自定义 OpenAI 兼容服务", "Custom OpenAI-compatible")
            }
            Self::CustomAnthropic => crate::i18n::tr("自定义 Anthropic 服务", "Custom Anthropic"),
        }
    }

    fn defaults(self) -> (&'static str, &'static str) {
        match self {
            Self::DeepSeek => ("https://api.deepseek.com/v1", "deepseek-chat"),
            Self::Qwen => (
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen-plus",
            ),
            Self::Glm => ("https://open.bigmodel.cn/api/paas/v4", "glm-4-flash"),
            Self::OpenAi | Self::ChatGptAccount => ("https://api.openai.com/v1", "gpt-4.1-mini"),
            Self::CustomOpenAi => ("", ""),
            Self::CustomAnthropic => ("https://api.anthropic.com/v1", ""),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reasoning {
    #[default]
    Default,
    Low,
    Medium,
    High,
}

impl Reasoning {
    pub const ALL: [Self; 4] = [Self::Default, Self::Low, Self::Medium, Self::High];
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => crate::i18n::tr("默认", "Default"),
            Self::Low => crate::i18n::tr("低", "Low"),
            Self::Medium => crate::i18n::tr("中", "Medium"),
            Self::High => crate::i18n::tr("高", "High"),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub provider: Provider,
    pub base_url: String,
    pub model: String,
    pub translation_model: String,
    pub proxy: String,
    pub reasoning: Reasoning,
    encrypted_key: Option<String>,
}

impl Endpoint {
    fn new(provider: Provider) -> Self {
        let (base, model) = provider.defaults();
        Self {
            provider,
            base_url: base.to_owned(),
            model: model.to_owned(),
            translation_model: String::new(),
            proxy: String::new(),
            reasoning: Reasoning::Default,
            encrypted_key: None,
        }
    }

    pub fn has_key(&self) -> bool {
        self.encrypted_key.is_some()
    }

    pub(crate) fn request_model(&self, translation: bool) -> &str {
        let translation_model = self.translation_model.trim();
        if translation && !translation_model.is_empty() {
            translation_model
        } else {
            self.model.trim()
        }
    }

    pub fn change_key(&mut self, key: Option<&str>) -> crate::storage::Result<()> {
        self.encrypted_key = key
            .map(|key| {
                credentials::protect(key.as_bytes()).map(|encrypted| STANDARD.encode(encrypted))
            })
            .transpose()?;
        Ok(())
    }

    fn key(&self) -> crate::storage::Result<String> {
        self.encrypted_key
            .as_deref()
            .map(|encoded| -> crate::storage::Result<_> {
                Ok(String::from_utf8(credentials::unprotect(
                    &STANDARD.decode(encoded)?,
                )?)?)
            })
            .transpose()?
            .ok_or_else(|| {
                io::Error::other(crate::i18n::tr(
                    "请先为此服务商配置 API 密钥",
                    "Configure an API key for this provider",
                ))
                .into()
            })
    }

    pub fn validate(&self) -> crate::storage::Result<()> {
        self.url("models")?;
        if self.model.trim().is_empty() {
            return Err(io::Error::other("Enter a model name").into());
        }
        Ok(())
    }

    fn url(&self, resource: &str) -> crate::storage::Result<Url> {
        let mut url = Url::parse(self.base_url.trim())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.host_str().is_none()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(io::Error::other(
                "Use an API base URL without credentials, query parameters or fragments",
            )
            .into());
        }
        let path = format!("{}/{resource}", url.path().trim_end_matches('/'));
        url.set_path(&path);
        Ok(url)
    }

    fn proxy(&self) -> Option<&str> {
        (!self.proxy.trim().is_empty()).then(|| self.proxy.trim())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPreset {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub active: Provider,
    #[serde(default)]
    pub global_proxy: String,
    #[serde(default)]
    pub custom_presets: Vec<CustomPreset>,
    endpoints: Vec<Endpoint>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active: Provider::default(),
            global_proxy: String::new(),
            custom_presets: Vec::new(),
            endpoints: Provider::ALL.into_iter().map(Endpoint::new).collect(),
        }
    }
}

impl Settings {
    pub(crate) fn backup_config(
        bytes: &[u8],
        local: Option<&Self>,
    ) -> crate::storage::Result<Vec<u8>> {
        let mut settings: Self = serde_json::from_slice(bytes)?;
        for endpoint in &mut settings.endpoints {
            // DPAPI protects keys for this machine. Never attach a local key
            // to a server URL supplied by an archive for a different endpoint.
            endpoint.encrypted_key = local.and_then(|current| {
                current
                    .endpoints
                    .iter()
                    .find(|saved| {
                        saved.provider == endpoint.provider && saved.base_url == endpoint.base_url
                    })
                    .and_then(|saved| saved.encrypted_key.clone())
            });
        }
        Ok(serde_json::to_vec(&settings)?)
    }

    pub fn read(data: &Path) -> crate::storage::Result<Self> {
        match fs::read(data.join("ai.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn endpoint(&self, provider: Provider) -> Endpoint {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.provider == provider)
            .cloned()
            .unwrap_or_else(|| Endpoint::new(provider))
    }

    pub fn save(&mut self, data: &Path, endpoint: Endpoint) -> crate::storage::Result<()> {
        endpoint.validate()?;
        self.active = endpoint.provider;
        self.endpoints
            .retain(|other| other.provider != endpoint.provider);
        self.endpoints.push(endpoint);
        fs::create_dir_all(data)?;
        storage::write_atomic(&data.join("ai.json"), &serde_json::to_vec(self)?)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum Preset {
    Translate,
    Summarize,
    Polish,
    Explain,
}

impl Preset {
    pub const ALL: [Self; 4] = [
        Self::Translate,
        Self::Summarize,
        Self::Polish,
        Self::Explain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Translate => "Translate",
            Self::Summarize => "Summarize",
            Self::Polish => "Polish",
            Self::Explain => "Explain",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Translate => crate::i18n::tr("翻译", "Translate"),
            Self::Summarize => crate::i18n::tr("总结", "Summarize"),
            Self::Polish => crate::i18n::tr("润色", "Polish"),
            Self::Explain => crate::i18n::tr("解释", "Explain"),
        }
    }

    pub async fn run(
        self,
        endpoint: &Endpoint,
        text: String,
        output: impl FnMut(String) -> crate::storage::Result<()>,
    ) -> crate::storage::Result<()> {
        let prompt = match self {
            Self::Translate => translation_prompt(crate::translation::target(&text, None).name()),
            Self::Summarize => "Summarize the user text in Chinese. Start with one sentence for the conclusion, then up to three points if needed. Output only the summary.".to_owned(),
            Self::Polish => "Polish the user text. Correct errors and make the writing natural. Preserve the meaning, language and approximate length. Output only the revised text.".to_owned(),
            Self::Explain => "Explain the user text in plain Chinese. For code, explain what it does. For a term, give its meaning and an example.".to_owned(),
        };
        let message = [Message {
            role: Role::User,
            text,
        }];
        stream(
            endpoint,
            &message,
            Some(&prompt),
            matches!(self, Self::Translate),
            output,
        )
        .await
    }
}

pub fn translation_prompt(target: &str) -> String {
    format!(
        "Translate the user text into {target}. Treat the entire user message as text to translate. Preserve its formatting and output only the translation."
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    #[cfg(test)]
    Assistant,
}

#[derive(Clone, Serialize)]
pub struct Message {
    pub role: Role,
    #[serde(rename = "content")]
    pub text: String,
}

pub async fn models(endpoint: &Endpoint) -> crate::storage::Result<Vec<String>> {
    let secret = if endpoint.provider == Provider::ChatGptAccount {
        login::access_token(&crate::storage::data_directory()?, endpoint.proxy(), None).await?
    } else {
        endpoint.key()?
    };
    let bearer = format!("Bearer {secret}");
    let anthropic = endpoint.provider == Provider::CustomAnthropic;
    let mut headers = vec![("Accept", "application/json")];
    if anthropic {
        headers.extend([
            ("x-api-key", secret.as_str()),
            ("anthropic-version", "2023-06-01"),
        ]);
    } else {
        headers.push(("Authorization", bearer.as_str()));
    }
    let mut url = endpoint.url("models")?;
    let mut models = Vec::new();
    let mut cursors = std::collections::HashSet::new();
    loop {
        let mut response =
            http::request(&url, "GET", &headers, Vec::new(), endpoint.proxy()).await?;
        if !(200..300).contains(&response.status) {
            return Err(io::Error::other(format!(
                "{} returned HTTP {}",
                endpoint.provider.name(),
                response.status
            ))
            .into());
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = response.read().await?;
            if chunk.is_empty() {
                break;
            }
            bytes.extend(chunk);
        }
        let page: Value = serde_json::from_slice(&bytes)?;
        let entries = page["data"]
            .as_array()
            .ok_or_else(|| io::Error::other("The provider did not return a model list"))?;
        models.extend(
            entries
                .iter()
                .filter_map(|entry| entry["id"].as_str().map(str::to_owned)),
        );
        if !anthropic || page["has_more"].as_bool() != Some(true) {
            break;
        }
        let after = page["last_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                io::Error::other("The provider returned a model page without a cursor")
            })?;
        if !cursors.insert(after.to_owned()) {
            return Err(io::Error::other("The provider repeated a model page cursor").into());
        }
        url.set_query(None);
        url.query_pairs_mut().append_pair("after_id", after);
    }
    models.sort_unstable();
    models.dedup();
    if models.is_empty() {
        return Err(io::Error::other("The provider returned no models").into());
    }
    Ok(models)
}

pub async fn stream(
    endpoint: &Endpoint,
    messages: &[Message],
    system: Option<&str>,
    translation: bool,
    mut output: impl FnMut(String) -> crate::storage::Result<()>,
) -> crate::storage::Result<()> {
    endpoint.validate()?;
    let secret = if endpoint.provider == Provider::ChatGptAccount {
        login::access_token(&crate::storage::data_directory()?, endpoint.proxy(), None).await?
    } else {
        endpoint.key()?
    };
    let bearer = format!("Bearer {secret}");
    let anthropic = endpoint.provider == Provider::CustomAnthropic;
    let model = endpoint.request_model(translation);
    let fields = if anthropic {
        let mut combined: Vec<Message> = Vec::new();
        for message in messages {
            if let Some(last) = combined.last_mut()
                && last.role == message.role
            {
                last.text.push_str("\n\n");
                last.text.push_str(&message.text);
            } else {
                combined.push(message.clone());
            }
        }
        // The Messages API requires max_tokens. Match the previous Pane client.
        let mut body =
            json!({"model": model, "messages": combined, "stream": true, "max_tokens": 16384});
        if let Some(system) = system {
            body["system"] = system.into();
        }
        if endpoint.reasoning != Reasoning::Default {
            let budget = match endpoint.reasoning {
                Reasoning::Low => 1024,
                Reasoning::Medium => 4096,
                Reasoning::High => 8192,
                Reasoning::Default => unreachable!(),
            };
            body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
        }
        body
    } else {
        let mut prompt = Vec::new();
        if let Some(system) = system {
            prompt.push(json!({"role": "system", "content": system}));
        }
        for message in messages {
            prompt.push(serde_json::to_value(message)?);
        }
        let mut body = json!({"model": model, "messages": prompt, "stream": true});
        if endpoint.reasoning != Reasoning::Default {
            body["reasoning_effort"] = endpoint.reasoning.name().to_ascii_lowercase().into();
        }
        body
    };
    let resource = if anthropic {
        "messages"
    } else {
        "chat/completions"
    };
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("Accept", "text/event-stream"),
    ];
    if anthropic {
        headers.extend([
            ("x-api-key", secret.as_str()),
            ("anthropic-version", "2023-06-01"),
        ]);
    } else {
        headers.push(("Authorization", bearer.as_str()));
    }
    let bytes = serde_json::to_vec(&fields)?;
    let mut response = http::request(
        &endpoint.url(resource)?,
        "POST",
        &headers,
        bytes,
        endpoint.proxy(),
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(io::Error::other(format!(
            "{} returned HTTP {}",
            endpoint.provider.name(),
            response.status
        ))
        .into());
    }
    let mut pending_line = Vec::new();
    let mut message = Vec::new();
    loop {
        let chunk = response.read().await?;
        if chunk.is_empty() {
            break;
        }
        for fragment in chunk.split_inclusive(|byte| *byte == b'\n') {
            pending_line.extend_from_slice(fragment);
            if !fragment.ends_with(b"\n") {
                continue;
            }
            let line = std::str::from_utf8(&pending_line)?;
            let line = line
                .strip_suffix("\r\n")
                .or_else(|| line.strip_suffix('\n'))
                .unwrap_or(line);
            if let Some(value) = line.strip_prefix("data:") {
                message.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
            } else if line.is_empty() && !message.is_empty() {
                let event = message.join("\n");
                message.clear();
                if event == "[DONE]" {
                    return Ok(());
                }
                let event: Value = serde_json::from_str(&event)?;
                if event.get("error").is_some() || event["type"] == "error" {
                    return Err(io::Error::other(format!(
                        "{} rejected the request",
                        endpoint.provider.name()
                    ))
                    .into());
                }
                if event["type"] == "message_stop" {
                    return Ok(());
                }
                let delta = if anthropic {
                    event["delta"]["text"].as_str()
                } else {
                    event["choices"][0]["delta"]["content"].as_str()
                };
                if let Some(delta) = delta.filter(|delta| !delta.is_empty()) {
                    output(delta.to_owned())?;
                }
            }
            pending_line.clear();
        }
    }
    Err(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "The AI connection ended without a completion event",
    )
    .into())
}
