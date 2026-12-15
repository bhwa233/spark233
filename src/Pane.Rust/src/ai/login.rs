use crate::{
    platform::{credentials, http},
    storage,
};
use async_io::{Async, Timer};
use async_lock::Mutex;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_lite::{
    future::race,
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    net::{TcpListener, TcpStream},
    path::Path,
    time::Duration,
};
use url::Url;

const DEFAULT_ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
// Serialize credential writes so a refresh cannot restore a signed-out account.
static ACCOUNT_WRITE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LoginRecord {
    pub host_id: String,
    pub client_id: Option<String>,
    pub subject: Option<String>,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub scope: Option<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_unix: i64,
    pub earliest_refresh_unix: i64,
}

impl LoginRecord {
    pub fn is_signed_in(&self) -> bool {
        self.access_token.is_some()
    }

    pub fn display_summary(&self) -> String {
        if !self.is_signed_in() {
            return "Not signed in".to_owned();
        }
        let email = self.email.as_deref().unwrap_or("ChatGPT account");
        let direct = self.scope.as_deref().is_some_and(|s| {
            s.split_whitespace()
                .any(|tok| tok == "chatgpt.tokens.use.direct")
        }) && !self
            .plan
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("free"));
        let suffix = if direct { "" } else { " [limited]" };
        match &self.plan {
            Some(plan) if !plan.is_empty() => format!("{email} ({plan}){suffix}"),
            _ => format!("{email}{suffix}"),
        }
    }
}

pub fn load(data: &Path) -> crate::storage::Result<LoginRecord> {
    let path = data.join("ai-account.bin");
    match fs::read(&path) {
        Ok(encrypted) => {
            let plain = credentials::unprotect(&encrypted)?;
            Ok(serde_json::from_slice(&plain)?)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(LoginRecord {
            host_id: format!("urn:uuid:{}", uuid::Uuid::new_v4()),
            ..LoginRecord::default()
        }),
        Err(error) => Err(error.into()),
    }
}

pub fn save(data: &Path, record: &LoginRecord) -> crate::storage::Result<()> {
    fs::create_dir_all(data)?;
    let plain = serde_json::to_vec(record)?;
    let encrypted = credentials::protect(&plain)?;
    storage::write_atomic(&data.join("ai-account.bin"), &encrypted)?;
    Ok(())
}

pub async fn sign_out(
    data: &Path,
    proxy: Option<&str>,
    issuer_override: Option<&str>,
) -> crate::storage::Result<()> {
    let (refresh, client_id) = {
        let _account = ACCOUNT_WRITE.lock().await;
        let mut record = load(data)?;
        let refresh = record.refresh_token.take();
        record.access_token = None;
        record.id_token = None;
        record.expires_unix = 0;
        record.earliest_refresh_unix = 0;
        save(data, &record)?;
        (refresh, record.client_id)
    };
    let Some(refresh) = refresh else {
        return Ok(());
    };
    let revoked: crate::storage::Result<()> = async {
        let client_id = client_id.ok_or_else(|| io::Error::other("Missing OAuth client id"))?;
        let issuer = issuer_override
            .unwrap_or(DEFAULT_ISSUER)
            .trim_end_matches('/');
        let url = Url::parse(&format!("{issuer}/api/accounts/oauth/revoke"))?;
        let body = form_encode(&[
            ("token", &refresh),
            ("token_type_hint", "refresh_token"),
            ("client_id", &client_id),
        ]);
        let response = http::request(
            &url,
            "POST",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            body,
            proxy,
        )
        .await?;
        if !(200..300).contains(&response.status) {
            return Err(io::Error::other(format!("HTTP {}", response.status)).into());
        }
        Ok(())
    }
    .await;
    revoked.map_err(|error| {
        io::Error::other(format!(
            "Signed out locally. Could not revoke the ChatGPT token: {error}"
        ))
        .into()
    })
}

fn random_b64url(len: usize) -> crate::storage::Result<String> {
    let rng = SystemRandom::new();
    let mut buf = vec![0u8; len];
    rng.fill(&mut buf)
        .map_err(|_| io::Error::other("System CSPRNG failed"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

fn form_encode(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        serializer.append_pair(k, v);
    }
    serializer.finish().into_bytes()
}

pub async fn access_token(
    data: &Path,
    proxy: Option<&str>,
    issuer_override: Option<&str>,
) -> crate::storage::Result<String> {
    let _account = ACCOUNT_WRITE.lock().await;
    let mut record = load(data)?;
    let now = chrono::Utc::now().timestamp();
    if let Some(token) = &record.access_token
        && record.expires_unix > now + 30
    {
        return Ok(token.clone());
    }
    let refresh = record
        .refresh_token
        .clone()
        .ok_or_else(|| io::Error::other("Sign in to your ChatGPT account first"))?;
    let client_id = record
        .client_id
        .clone()
        .ok_or_else(|| io::Error::other("Missing OAuth client id; sign in again"))?;
    if record.earliest_refresh_unix > now {
        if let Some(token) = &record.access_token
            && record.expires_unix > now
        {
            return Ok(token.clone());
        }
        return Err(io::Error::other("Token refresh is not allowed yet").into());
    }
    let issuer = issuer_override
        .unwrap_or(DEFAULT_ISSUER)
        .trim_end_matches('/');
    let url = Url::parse(&format!("{issuer}/api/accounts/oauth/token"))?;
    let body = form_encode(&[
        ("grant_type", "refresh_token"),
        ("client_id", &client_id),
        ("refresh_token", &refresh),
        ("resource", RESOURCE),
    ]);
    let mut response = http::request(
        &url,
        "POST",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        body,
        proxy,
    )
    .await?;
    let bytes = response.read_all().await?;
    if !(200..300).contains(&response.status) {
        return Err(
            io::Error::other(format!("OAuth refresh failed (HTTP {})", response.status)).into(),
        );
    }
    let json: serde_json::Value = serde_json::from_slice(&bytes)?;
    apply_token_response(&mut record, &json)?;
    save(data, &record)?;
    record
        .access_token
        .ok_or_else(|| io::Error::other("OAuth response missing access_token").into())
}

pub async fn sign_in(
    data: &Path,
    proxy: Option<&str>,
    issuer_override: Option<&str>,
    open_browser: impl FnOnce(&str) -> io::Result<()>,
) -> crate::storage::Result<LoginRecord> {
    let issuer = issuer_override
        .unwrap_or(DEFAULT_ISSUER)
        .trim_end_matches('/');
    let issuer_url = Url::parse(issuer)?;
    let discovery_url = issuer_url.join("/.well-known/openid-configuration")?;
    let mut discovery = http::request(&discovery_url, "GET", &[], Vec::new(), proxy).await?;
    if !(200..300).contains(&discovery.status) {
        return Err(io::Error::other(format!(
            "OpenID discovery failed (HTTP {})",
            discovery.status
        ))
        .into());
    }
    let metadata: serde_json::Value = serde_json::from_slice(&discovery.read_all().await?)?;
    if metadata["issuer"].as_str() != Some(issuer) {
        return Err(io::Error::other("OpenID discovery issuer mismatch").into());
    }
    let jwks_url = metadata["jwks_uri"]
        .as_str()
        .and_then(|address| Url::parse(address).ok())
        .filter(|url| url.origin() == issuer_url.origin())
        .ok_or_else(|| io::Error::other("Invalid OpenID signing-key address"))?;
    let mut record = load(data)?;
    if record.host_id.is_empty() {
        record.host_id = format!("urn:uuid:{}", uuid::Uuid::new_v4());
    }
    let verifier = random_b64url(32)?;
    let state = random_b64url(32)?;
    let nonce = random_b64url(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let listener = Async::<TcpListener>::bind(([127, 0, 0, 1], 0))?;
    let port = listener.get_ref().local_addr()?.port();
    let redirect = format!("http://127.0.0.1:{port}/auth/callback");

    let mut auth_url = Url::parse(&format!("{issuer}/api/accounts/authorize"))?;
    {
        let mut qp = auth_url.query_pairs_mut();
        qp.append_pair(
            "client_id",
            record
                .client_id
                .as_deref()
                .unwrap_or("dynamic_agent_client"),
        );
        qp.append_pair("redirect_uri", &redirect);
        qp.append_pair("response_type", "code");
        qp.append_pair("scope", SCOPES);
        qp.append_pair("resource", RESOURCE);
        qp.append_pair("state", &state);
        qp.append_pair("nonce", &nonce);
        qp.append_pair("code_challenge", &challenge);
        qp.append_pair("code_challenge_method", "S256");
        qp.append_pair("ext_agent_host_id", &record.host_id);
        if record.client_id.is_none() {
            qp.append_pair("agent_name_hint", "Pane");
        }
        if let Some(email) = &record.email {
            qp.append_pair("login_hint", email);
        }
    }
    open_browser(auth_url.as_str())?;

    // Match the original five-minute login window when the browser never returns.
    let (mut stream, callback) = race(accept_callback(listener, &state), async {
        Timer::after(Duration::from_secs(300)).await;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "ChatGPT sign-in timed out",
        ))
    })
    .await?;

    let result: crate::storage::Result<LoginRecord> = async {
        let _account = ACCOUNT_WRITE.lock().await;
        let mut latest = load(data)?;
        latest.host_id.clone_from(&record.host_id);
        let mut record = latest;
        let values: std::collections::HashMap<_, _> = callback.query_pairs().collect();
        if let Some(error) = values.get("error") {
            return Err(io::Error::other(format!("OAuth error: {error}")).into());
        }
        let code = values
            .get("code")
            .filter(|code| !code.is_empty())
            .ok_or_else(|| io::Error::other("Missing OAuth code"))?;
        let client_id = values
            .get("client_id")
            .map(|id| id.as_ref())
            .or(record.client_id.as_deref())
            .filter(|id| !id.is_empty() && *id != "dynamic_agent_client")
            .ok_or_else(|| {
                io::Error::other("Authorization callback did not provide a valid client_id")
            })?
            .to_owned();
        if record
            .client_id
            .as_deref()
            .is_some_and(|id| id != client_id)
        {
            return Err(io::Error::other(
                "Authorization callback changed the registered client_id",
            )
            .into());
        }
        record.client_id = Some(client_id.clone());
        save(data, &record)?;

        let token_url = Url::parse(&format!("{issuer}/api/accounts/oauth/token"))?;
        let form = form_encode(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("resource", RESOURCE),
        ]);
        let mut response = http::request(
            &token_url,
            "POST",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            form,
            proxy,
        )
        .await?;
        let bytes = response.read_all().await?;
        if !(200..300).contains(&response.status) {
            return Err(io::Error::other(format!(
                "Token exchange failed (HTTP {})",
                response.status
            ))
            .into());
        }
        let json: serde_json::Value = serde_json::from_slice(&bytes)?;
        let id_token = json["id_token"]
            .as_str()
            .ok_or_else(|| io::Error::other("Token response missing id_token"))?;
        let mut keys = http::request(&jwks_url, "GET", &[], Vec::new(), proxy).await?;
        if !(200..300).contains(&keys.status) {
            return Err(io::Error::other(format!(
                "OpenID signing keys failed (HTTP {})",
                keys.status
            ))
            .into());
        }
        let jwks = serde_json::from_slice(&keys.read_all().await?)?;
        extract_id_claims(id_token, &jwks, issuer, &client_id, &nonce, &mut record)?;
        apply_token_response(&mut record, &json)?;
        save(data, &record)?;
        Ok(record)
    }
    .await;
    let message = match &result {
        Ok(_) => "spark233 sign-in complete. You may close this tab.".to_owned(),
        Err(error) => format!("spark233 sign-in failed: {error}"),
    };
    // The browser may close before receiving the reply. The app still reports the result.
    let _ = reply(&mut stream, &message).await;
    result
}

async fn accept_callback(
    listener: Async<TcpListener>,
    expected_state: &str,
) -> io::Result<(Async<TcpStream>, Url)> {
    let base = Url::parse("http://127.0.0.1").unwrap();
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut request = String::new();
        let mut reader = BufReader::new(&mut stream);
        if race(
            async {
                // Drain the headers before replying so Windows does not reset a socket with unread data.
                // Use the original callback reader's 64-line, 16 KiB per-line bounds.
                for _ in 0..64 {
                    let mut line = String::new();
                    if (&mut reader)
                        .take(16_384)
                        .read_line(&mut line)
                        .await
                        .is_err()
                        || !line.ends_with('\n')
                    {
                        return false;
                    }
                    if line == "\r\n" || line == "\n" {
                        return !request.is_empty();
                    }
                    if request.is_empty() {
                        request = line;
                    }
                }
                false
            },
            async {
                // Keep the original per-connection deadline for incomplete browser requests.
                Timer::after(Duration::from_secs(2)).await;
                false
            },
        )
        .await
            && let Some(path) = request
                .strip_prefix("GET ")
                .and_then(|line| line.split_whitespace().next())
            && path.starts_with("/auth/callback?")
            && let Ok(callback) = base.join(path)
            && callback
                .query_pairs()
                .filter(|(key, _)| key == "state")
                .map(|(_, value)| value)
                .eq([expected_state])
        {
            return Ok((stream, callback));
        }
        let _ = reply(&mut stream, "Invalid OAuth callback").await;
    }
}

async fn reply(stream: &mut Async<TcpStream>, body: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await
}

fn apply_token_response(
    record: &mut LoginRecord,
    body: &serde_json::Value,
) -> crate::storage::Result<()> {
    let access = body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("Token response missing access_token"))?;
    let refresh = body["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("Token response missing refresh_token"))?;
    let expires_in = body["expires_in"]
        .as_i64()
        .filter(|&s| s > 0 && s <= 31_536_000)
        .ok_or_else(|| io::Error::other("Token response missing valid expires_in"))?;
    record.access_token = Some(access.to_owned());
    record.refresh_token = Some(refresh.to_owned());
    if let Some(id_token) = body["id_token"].as_str() {
        record.id_token = Some(id_token.to_owned());
    }
    if let Some(scope) = body["scope"].as_str() {
        record.scope = Some(scope.to_owned());
    }
    record.expires_unix = chrono::Utc::now().timestamp() + expires_in;
    if let Some(earliest) = body["earliest_refresh_at"].as_i64() {
        record.earliest_refresh_unix = earliest;
    }
    Ok(())
}

fn extract_id_claims(
    id_token: &str,
    jwks: &serde_json::Value,
    issuer: &str,
    client_id: &str,
    expected_nonce: &str,
    record: &mut LoginRecord,
) -> crate::storage::Result<()> {
    let parts: Vec<_> = id_token.split('.').collect();
    let [header, payload, signature] = parts.as_slice() else {
        return Err(io::Error::other("Malformed JWT id_token").into());
    };
    let header_fields: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header)?)?;
    let kid = header_fields["kid"]
        .as_str()
        .filter(|kid| !kid.is_empty() && header_fields["alg"] == "RS256")
        .ok_or_else(|| io::Error::other("Unsupported OpenID signature header"))?;
    let mut matching = jwks["keys"].as_array().into_iter().flatten().filter(|key| {
        key["kid"] == kid
            && key["kty"] == "RSA"
            && (key["use"].is_null() || key["use"] == "sig")
            && (key["alg"].is_null() || key["alg"] == "RS256")
    });
    let (Some(key), None) = (matching.next(), matching.next()) else {
        return Err(io::Error::other("No unique OpenID signing key for the identity token").into());
    };
    let modulus = key["n"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing RSA modulus"))?;
    let exponent = key["e"]
        .as_str()
        .ok_or_else(|| io::Error::other("Missing RSA exponent"))?;
    RsaPublicKeyComponents {
        n: URL_SAFE_NO_PAD.decode(modulus)?,
        e: URL_SAFE_NO_PAD.decode(exponent)?,
    }
    .verify(
        &RSA_PKCS1_2048_8192_SHA256,
        format!("{header}.{payload}").as_bytes(),
        &URL_SAFE_NO_PAD.decode(signature)?,
    )
    .map_err(|_| io::Error::other("Identity token signature is invalid"))?;

    let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
    let now = chrono::Utc::now().timestamp() as f64;
    let azp = &claims["azp"];
    let audiences = &claims["aud"];
    let addressed_to_client = audiences == client_id
        || audiences.as_array().is_some_and(|values| {
            values.iter().all(serde_json::Value::is_string)
                && values.iter().any(|value| value == client_id)
                && (values.len() == 1 || azp == client_id)
        });
    if claims["iss"] != issuer
        || claims["nonce"] != expected_nonce
        || !addressed_to_client
        || (!azp.is_null() && azp != client_id)
        || !claims["exp"].as_f64().is_some_and(|expires| expires > now)
        || claims
            .get("nbf")
            .is_some_and(|value| value.as_f64().is_none_or(|valid_from| valid_from > now))
    {
        return Err(io::Error::other("Identity token claims are invalid").into());
    }
    let subject = claims["sub"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::other("Identity token is missing the subject"))?;
    if record
        .subject
        .as_deref()
        .is_some_and(|current| current != subject)
    {
        return Err(
            io::Error::other("The identity token belongs to a different ChatGPT account").into(),
        );
    }
    record.subject = Some(subject.to_owned());
    record.email = claims["email"].as_str().map(str::to_owned);
    record.plan = claims["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .map(str::to_owned);
    Ok(())
}
