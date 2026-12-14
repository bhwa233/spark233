use super::*;
use futures_lite::future::{block_on, race};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

fn fixture() -> (TcpListener, Endpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut endpoint = Endpoint::new(Provider::CustomOpenAi);
    endpoint.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    endpoint.model = "test-chat".into();
    endpoint.translation_model = "test-translate".into();
    endpoint.change_key(Some("loopback-key")).unwrap();
    (listener, endpoint)
}

fn read_request(stream: &TcpStream) -> (String, Value) {
    let (headers, bytes) = read_request_bytes(stream);
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (headers, body)
}

fn read_request_bytes(stream: &TcpStream) -> (String, Vec<u8>) {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    let mut length = None;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let line = line.to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = Some(value.trim().parse().unwrap());
        }
        headers.push_str(&line);
    }
    let mut bytes = vec![0; length.unwrap_or_default()];
    reader.read_exact(&mut bytes).unwrap();
    (headers, bytes)
}

fn serve(
    listener: TcpListener,
    status: &str,
    response: &str,
) -> thread::JoinHandle<(String, Value)> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    );
    thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        let request = read_request(&connection);
        connection.write_all(response.as_bytes()).unwrap();
        request
    })
}

fn messages() -> [Message; 1] {
    [Message {
        role: Role::User,
        text: "Test input".into(),
    }]
}

#[test]
fn login_reports_the_token_exchange_result_to_the_browser() {
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    use ring::{
        rand::SystemRandom,
        signature::{RSA_PKCS1_SHA256, RsaKeyPair},
    };
    use sha2::{Digest, Sha256};

    for (status, valid_signature, expected) in [
        (
            "400 Bad Request",
            false,
            "spark233 sign-in failed: Token exchange failed (HTTP 400)",
        ),
        (
            "200 OK",
            true,
            "spark233 sign-in complete. You may close this tab.",
        ),
        (
            "200 OK",
            false,
            "spark233 sign-in failed: Identity token signature is invalid",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let issuer = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", issuer.local_addr().unwrap());
        let advertised_issuer = endpoint.clone();
        let (browser_nonce, issuer_nonce) = std::sync::mpsc::channel::<String>();
        let server = thread::spawn(move || {
            let respond = |stream: &mut TcpStream, status, body: &Value| {
                let body = body.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            };
            let (mut discovery, _) = issuer.accept().unwrap();
            let (headers, _) = read_request_bytes(&discovery);
            assert!(headers.starts_with("get /.well-known/openid-configuration http/1.1"));
            respond(
                &mut discovery,
                "200 OK",
                &serde_json::json!({
                    "issuer": advertised_issuer, "jwks_uri": format!("{advertised_issuer}/jwks")
                }),
            );
            drop(discovery);

            let (mut stream, _) = issuer.accept().unwrap();
            let (headers, form) = read_request_bytes(&stream);
            assert!(headers.starts_with("post /api/accounts/oauth/token http/1.1"));
            if status != "200 OK" {
                respond(&mut stream, status, &serde_json::json!({}));
                return form;
            }
            let fixture: Value =
                serde_json::from_str(include_str!("fixtures/oidc-test-key.json")).unwrap();
            let private_key = STANDARD
                .decode(fixture["test_only_pkcs8"].as_str().unwrap())
                .unwrap();
            let key = RsaKeyPair::from_pkcs8(&private_key).unwrap();
            let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","kid":"fixture"}"#);
            let claims = serde_json::json!({
                "iss": advertised_issuer, "aud": "fixture-client", "sub": "fixture-account",
                "exp": chrono::Utc::now().timestamp() + 3600, "nonce": issuer_nonce.recv().unwrap()
            });
            let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
            let mut signature = vec![0; key.public().modulus_len()];
            key.sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .unwrap();
            if !valid_signature {
                signature[0] ^= 1;
            }
            let id_token = format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature));
            respond(
                &mut stream,
                status,
                &serde_json::json!({
                    "access_token": "fixture-access", "refresh_token": "fixture-refresh",
                    "expires_in": 3600, "id_token": id_token
                }),
            );
            drop(stream);
            let (mut keys, _) = issuer.accept().unwrap();
            let (headers, _) = read_request_bytes(&keys);
            assert!(headers.starts_with("get /jwks http/1.1"));
            respond(
                &mut keys,
                "200 OK",
                &serde_json::json!({
                    "keys": [{"kid": "fixture", "kty": "RSA", "n": fixture["n"], "e": fixture["e"]}]
                }),
            );
            form
        });
        let (auth_url, browser_url) = std::sync::mpsc::channel::<String>();
        let browser = thread::spawn(move || {
            let request = Url::parse(&browser_url.recv().unwrap()).unwrap();
            let params: std::collections::HashMap<_, _> = request.query_pairs().collect();
            browser_nonce.send(params["nonce"].to_string()).unwrap();
            let mut callback = Url::parse(&params["redirect_uri"]).unwrap();
            let send_callback = |url: &Url| {
                let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
                write!(
                    stream,
                    "GET {}?{} HTTP/1.1\r\nHost: {}\r\n\r\n",
                    url.path(),
                    url.query().unwrap(),
                    url.authority()
                )
                .unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).unwrap();
                reply.split_once("\r\n\r\n").unwrap().1.to_owned()
            };
            callback.set_query(Some("state=unrelated"));
            assert_eq!(send_callback(&callback), "Invalid OAuth callback");
            callback.set_query(None);
            callback
                .query_pairs_mut()
                .append_pair("code", "fixture-code")
                .append_pair("state", &params["state"])
                .append_pair("client_id", "fixture-client");
            assert_eq!(send_callback(&callback), expected);
            params["code_challenge"].to_string()
        });
        let result = block_on(login::sign_in(dir.path(), None, Some(&endpoint), |url| {
            auth_url.send(url.to_owned()).unwrap();
            Ok(())
        }));
        assert_eq!(result.is_ok(), valid_signature);
        let saved = login::load(dir.path()).unwrap();
        assert_eq!(saved.is_signed_in(), valid_signature);
        assert_eq!(
            saved.subject.as_deref(),
            valid_signature.then_some("fixture-account")
        );
        let challenge = browser.join().unwrap();
        let form = server.join().unwrap();
        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&form).collect();
        assert_eq!(form["code"], "fixture-code");
        assert_eq!(form["client_id"], "fixture-client");
        assert_eq!(
            challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()))
        );
    }
}

#[test]
fn sign_out_revokes_the_latest_token_after_a_concurrent_refresh() {
    use futures_lite::future::{poll_once, zip};

    for revoke_status in ["200 OK", "503 Service Unavailable"] {
        let data = tempfile::tempdir().unwrap();
        let path = data.path();
        login::save(
            path,
            &login::LoginRecord {
                client_id: Some("fixture-client".into()),
                access_token: Some("old-access".into()),
                refresh_token: Some("old-refresh".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let issuer = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", issuer.local_addr().unwrap());
        let (refresh_started, await_refresh) = async_channel::bounded(1);
        let (finish_refresh, await_finish) = std::sync::mpsc::channel();
        let fixture_path = path.to_path_buf();
        let server = thread::spawn(move || {
            let (mut refresh, _) = issuer.accept().unwrap();
            let (headers, form) = read_request_bytes(&refresh);
            assert!(headers.starts_with("post /api/accounts/oauth/token http/1.1"));
            let form: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(&form).collect();
            assert_eq!(form["refresh_token"], "old-refresh");
            refresh_started.send_blocking(()).unwrap();
            await_finish.recv().unwrap();
            let body =
                r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600}"#;
            write!(
                refresh,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            drop(refresh);

            let (mut revoke, _) = issuer.accept().unwrap();
            let (headers, form) = read_request_bytes(&revoke);
            let form: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(&form).collect();
            assert!(headers.starts_with("post /api/accounts/oauth/revoke http/1.1"));
            assert_eq!(form["token"], "new-refresh");
            assert_eq!(form["token_type_hint"], "refresh_token");
            assert_eq!(form["client_id"], "fixture-client");
            let saved = login::load(&fixture_path).unwrap();
            assert!(!saved.is_signed_in() && saved.refresh_token.is_none());
            write!(
                revoke,
                "HTTP/1.1 {revoke_status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let (refresh, sign_out) = block_on(zip(
            login::access_token(path, None, Some(&endpoint)),
            async {
                await_refresh.recv().await.unwrap();
                let mut sign_out = std::pin::pin!(login::sign_out(path, None, Some(&endpoint)));
                let pending = poll_once(sign_out.as_mut()).await;
                finish_refresh.send(()).unwrap();
                assert!(pending.is_none());
                sign_out.await
            },
        ));
        assert_eq!(refresh.unwrap(), "new-access");
        if revoke_status == "200 OK" {
            sign_out.unwrap();
        } else {
            assert!(
                sign_out
                    .unwrap_err()
                    .to_string()
                    .contains("Signed out locally. Could not revoke the ChatGPT token: HTTP 503")
            );
        }
        server.join().unwrap();
        let saved = login::load(path).unwrap();
        assert!(!saved.is_signed_in() && saved.refresh_token.is_none());
    }
}

#[test]
fn ai_streams_both_provider_formats_with_credential_and_model_routing() {
    for (provider, response, route) in [
        (
            Provider::CustomOpenAi,
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n",
            "post /v1/chat/completions http/1.1",
        ),
        (
            Provider::CustomAnthropic,
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"你好\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
            "post /v1/messages http/1.1",
        ),
    ] {
        let (listener, mut endpoint) = fixture();
        endpoint.provider = provider;
        let server = serve(listener, "200 OK", response);
        let mut output = String::new();
        let [first] = messages();
        let conversation = [
            first,
            Message {
                role: Role::Assistant,
                text: "Previous reply".into(),
            },
            Message {
                role: Role::User,
                text: "Next input".into(),
            },
        ];
        block_on(stream(
            &endpoint,
            &conversation,
            Some("Translate"),
            true,
            |delta| {
                output.push_str(&delta);
                Ok(())
            },
        ))
        .unwrap();
        let (headers, body) = server.join().unwrap();
        assert!(headers.starts_with(route));
        assert_eq!(body["model"], "test-translate");
        assert_eq!(output, "你好");
        let offset = usize::from(provider != Provider::CustomAnthropic);
        assert_eq!(body["messages"][offset + 1]["role"], "assistant");
        assert_eq!(body["messages"][offset + 1]["content"], "Previous reply");
        assert_eq!(body["messages"][offset + 2]["role"], "user");
        assert_eq!(body["messages"][offset + 2]["content"], "Next input");
        if provider == Provider::CustomAnthropic {
            assert!(headers.contains("x-api-key: loopback-key"));
            assert!(headers.contains("anthropic-version: 2023-06-01"));
            assert_eq!(body["system"], "Translate");
        } else {
            assert!(headers.contains("authorization: bearer loopback-key"));
            assert_eq!(body["messages"][0]["role"], "system");
            assert_eq!(body["messages"][1]["content"], "Test input");
        }
    }
}

#[test]
fn ai_rejects_http_and_stream_errors_and_premature_eof() {
    for (status, response, expected) in [
        ("401 Unauthorized", "", "HTTP 401"),
        (
            "200 OK",
            "data: {\"error\":{\"message\":\"test error\"}}\n\n",
            "rejected the request",
        ),
        ("200 OK", "", "without a completion event"),
    ] {
        let (listener, endpoint) = fixture();
        let server = serve(listener, status, response);
        let error = block_on(stream(&endpoint, &messages(), None, false, |_| Ok(()))).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        server.join().unwrap();
    }
}

#[test]
fn ai_stop_closes_an_in_flight_response() {
    let (listener, endpoint) = fixture();
    let server = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        read_request(&connection);
        connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        let event = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n";
        write!(connection, "{:x}\r\n{event}\r\n", event.len()).unwrap();
        // A fixture deadline keeps a cancellation regression from hanging the test.
        connection
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        match connection.read(&mut [0_u8]) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("AI response was not disconnected: {result:?}"),
        }
    });
    let (first, ready) = async_channel::bounded(1);
    let messages = messages();
    block_on(race(
        async {
            let result = stream(&endpoint, &messages, None, false, |delta| {
                assert_eq!(delta, "first");
                first.try_send(())?;
                Ok(())
            })
            .await;
            panic!("Response ended before cancellation: {result:?}");
        },
        async { ready.recv().await.unwrap() },
    ));
    server.join().unwrap();
}

#[test]
fn ai_settings_preserve_distinct_dpapi_credentials_and_remove_keys() {
    let data = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    for (provider, key) in [
        (Provider::OpenAi, "openai-fixture-key"),
        (Provider::DeepSeek, "deepseek-fixture-key"),
    ] {
        let mut endpoint = settings.endpoint(provider);
        endpoint.change_key(Some(key)).unwrap();
        settings.save(data.path(), endpoint).unwrap();
    }
    let file = fs::read_to_string(data.path().join("ai.json")).unwrap();
    assert!(!file.contains("fixture-key"));
    let mut settings = Settings::read(data.path()).unwrap();
    assert_eq!(settings.active, Provider::DeepSeek);
    assert_eq!(
        settings.endpoint(Provider::OpenAi).key().unwrap(),
        "openai-fixture-key"
    );
    let mut endpoint = settings.endpoint(Provider::DeepSeek);
    assert_eq!(endpoint.key().unwrap(), "deepseek-fixture-key");
    endpoint.change_key(None).unwrap();
    settings.save(data.path(), endpoint).unwrap();
    let settings = Settings::read(data.path()).unwrap();
    assert!(!settings.endpoint(Provider::DeepSeek).has_key());
    assert!(settings.endpoint(Provider::OpenAi).has_key());
}

#[test]
fn ai_model_listing_follows_anthropic_cursors() {
    let (listener, mut endpoint) = fixture();
    endpoint.provider = Provider::CustomAnthropic;
    let server = thread::spawn(move || {
        for (path, body) in [
            (
                "/v1/models",
                r#"{"data":[{"id":"chat"}],"has_more":true,"last_id":"next/1"}"#,
            ),
            (
                "/v1/models?after_id=next%2f1",
                r#"{"data":[{"id":"translate"}],"has_more":false}"#,
            ),
        ] {
            let (mut connection, _) = listener.accept().unwrap();
            let (headers, _) = read_request(&connection);
            write!(connection, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            assert!(headers.starts_with(&format!("get {path} http/1.1")));
            assert!(headers.contains("x-api-key: loopback-key"));
        }
    });
    assert_eq!(block_on(models(&endpoint)).unwrap(), ["chat", "translate"]);
    server.join().unwrap();
}
