use crate::ssh_api::spawn_api_promise;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use futures::StreamExt;
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, Order, OrderStatus, RetryPolicy, ZeroSsl,
};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::x509::extension::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme};
use rustls_acme::acme::{LETS_ENCRYPT_PRODUCTION_DIRECTORY, LETS_ENCRYPT_STAGING_DIRECTORY};
use rustls_acme::caches::DirCache;
use rustls_acme::{AcmeConfig, UseChallenge};
use std::cell::RefCell;
use std::net::IpAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, oneshot};
use tokio_rustls::{TlsAcceptor, TlsConnector};

#[allow(deprecated)]
pub(crate) fn ensure_rustls_ring_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug)]
struct InsecureSkipVerify;

impl ServerCertVerifier for InsecureSkipVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn generate_self_signed_pem(
    domains: &[String],
    common_name: &str,
    days: u32,
) -> Result<(String, String, String), String> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).map_err(|e| e.to_string())?;
    let ec_key = EcKey::generate(&group).map_err(|e| e.to_string())?;
    let pkey = PKey::from_ec_key(ec_key).map_err(|e| e.to_string())?;

    let mut name_builder = X509NameBuilder::new().map_err(|e| e.to_string())?;
    name_builder
        .append_entry_by_text("CN", common_name)
        .map_err(|e| e.to_string())?;
    let name = name_builder.build();

    let mut builder = X509::builder().map_err(|e| e.to_string())?;
    builder.set_version(2).map_err(|e| e.to_string())?;
    let serial = BigNum::from_u32(1)
        .and_then(|b| b.to_asn1_integer())
        .map_err(|e| e.to_string())?;
    builder.set_serial_number(&serial).map_err(|e| e.to_string())?;
    builder.set_subject_name(&name).map_err(|e| e.to_string())?;
    builder.set_issuer_name(&name).map_err(|e| e.to_string())?;
    builder.set_pubkey(&pkey).map_err(|e| e.to_string())?;
    let not_before = Asn1Time::days_from_now(0).map_err(|e| e.to_string())?;
    let not_after = Asn1Time::days_from_now(days).map_err(|e| e.to_string())?;
    builder.set_not_before(&not_before).map_err(|e| e.to_string())?;
    builder.set_not_after(&not_after).map_err(|e| e.to_string())?;

    let bc = BasicConstraints::new()
        .build()
        .map_err(|e| e.to_string())?;
    builder.append_extension(bc).map_err(|e| e.to_string())?;

    let ku = KeyUsage::new()
        .digital_signature()
        .key_encipherment()
        .build()
        .map_err(|e| e.to_string())?;
    builder.append_extension(ku).map_err(|e| e.to_string())?;

    let eku = ExtendedKeyUsage::new()
        .server_auth()
        .client_auth()
        .build()
        .map_err(|e| e.to_string())?;
    builder.append_extension(eku).map_err(|e| e.to_string())?;

    let mut san = SubjectAlternativeName::new();
    let effective_domains: Vec<String> = if domains.is_empty() {
        vec!["localhost".to_string(), "127.0.0.1".to_string()]
    } else {
        domains.to_vec()
    };
    for d in &effective_domains {
        if d.parse::<IpAddr>().is_ok() {
            san.ip(d);
        } else {
            san.dns(d);
        }
    }
    let san_ext = san.build(&builder.x509v3_context(None, None)).map_err(|e| e.to_string())?;
    builder.append_extension(san_ext).map_err(|e| e.to_string())?;

    builder
        .sign(&pkey, MessageDigest::sha256())
        .map_err(|e| e.to_string())?;
    let x509 = builder.build();

    let cert_pem = String::from_utf8(x509.to_pem().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let key_pem = String::from_utf8(pkey.private_key_to_pem_pkcs8().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let digest = x509.digest(MessageDigest::sha256()).map_err(|e| e.to_string())?;
    let fp = digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    Ok((cert_pem, key_pem, fp))
}

fn load_system_or_custom_roots(ca_pem: Option<&str>) -> Result<RootCertStore, String> {
    let mut roots = RootCertStore::empty();
    if let Some(pem) = ca_pem {
        for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let der = cert.map_err(|e| format!("Invalid CA PEM: {e}"))?;
            roots
                .add(der)
                .map_err(|e| format!("Failed adding CA cert: {e}"))?;
        }
        return Ok(roots);
    }
    for path in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ] {
        if std::path::Path::new(path).is_file() {
            if let Ok(iter) = CertificateDer::pem_file_iter(path) {
                for cert in iter.flatten() {
                    let _ = roots.add(cert);
                }
                if !roots.is_empty() {
                    break;
                }
            }
        }
    }
    Ok(roots)
}

fn wrap_tls_stream<S>(
    vm: &JsVm,
    stream: S,
    alpn: Option<String>,
    peer_addr: Option<String>,
) -> Result<JsValue, JsValue>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let sock = vm.create_object();
    let io_arc: Arc<Mutex<Option<S>>> = Arc::new(Mutex::new(Some(stream)));

    vm.set(
        sock,
        "alpnProtocol",
        alpn.as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;
    vm.set(
        sock,
        "remoteAddress",
        peer_addr
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;

    let io_read = io_arc.clone();
    vm.set_method(sock, "read", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let max_bytes = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.clamp(1.0, 1_048_576.0) as usize)
            .unwrap_or(16_384);
        let io = io_read.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "TLS stream is closed".to_string())?;
            let mut buf = vec![0u8; max_bytes];
            let n = s
                .read(&mut buf)
                .await
                .map_err(|e| format!("TLS read failed: {e}"))?;
            buf.truncate(n);
            Ok(move |vm: &JsVm| {
                if buf.is_empty() {
                    Ok(vm.null())
                } else {
                    vm.create_uint8_array(&buf)
                }
            })
        })
    })?;

    let io_rt = io_arc.clone();
    vm.set_method(sock, "readText", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let max_bytes = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.clamp(1.0, 1_048_576.0) as usize)
            .unwrap_or(16_384);
        let io = io_rt.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "TLS stream is closed".to_string())?;
            let mut buf = vec![0u8; max_bytes];
            let n = s
                .read(&mut buf)
                .await
                .map_err(|e| format!("TLS readText failed: {e}"))?;
            buf.truncate(n);
            Ok(move |vm: &JsVm| {
                if buf.is_empty() {
                    Ok(vm.null())
                } else {
                    Ok(vm.string(&String::from_utf8_lossy(&buf)))
                }
            })
        })
    })?;

    let io_write = io_arc.clone();
    vm.set_method(sock, "write", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(val)
            .unwrap_or_else(|| vm.to_utf8(val).unwrap_or_default().into_bytes());
        let io = io_write.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "TLS stream is closed".to_string())?;
            s.write_all(&bytes)
                .await
                .map_err(|e| format!("TLS write failed: {e}"))?;
            s.flush().await.map_err(|e| format!("TLS flush failed: {e}"))?;
            let len = bytes.len();
            Ok(move |vm: &JsVm| Ok(vm.number(len as f64)))
        })
    })?;

    let io_close = io_arc;
    vm.set_method(sock, "close", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let io = io_close.clone();
        spawn_api_promise(vm, &host, async move {
            let taken = io.lock().await.take();
            if let Some(mut s) = taken {
                let _ = s.shutdown().await;
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    Ok(sock)
}

fn base64url_nopad(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn wrap_acme_order(
    vm: &JsVm,
    order: Order,
    thumbprint: String,
) -> Result<JsValue, JsValue> {
    let ord_obj = vm.create_object();
    vm.set_str(ord_obj, "url", order.url())?;
    let ord_arc = Arc::new(Mutex::new(order));

    let o_state = ord_arc.clone();
    vm.set_method(ord_obj, "state", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let o = o_state.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let state = guard.state();
            let status_str = match state.status {
                OrderStatus::Pending => "pending",
                OrderStatus::Ready => "ready",
                OrderStatus::Processing => "processing",
                OrderStatus::Valid => "valid",
                OrderStatus::Invalid => "invalid",
            };
            let authz_urls: Vec<String> = state.authorizations.iter().map(|a| a.url.clone()).collect();
            let finalize_url = state.finalize.clone();
            let cert_url = state.certificate.clone();
            let err_str = state.error.as_ref().map(|e| format!("{e:?}"));
            let json = serde_json::json!({
                "status": status_str,
                "authorizations": authz_urls,
                "finalize": finalize_url,
                "certificate": cert_url,
                "error": err_str,
            });
            Ok(move |vm: &JsVm| vm.json_parse(&json.to_string()))
        })
    })?;

    let o_authz = ord_arc.clone();
    let thumb_auth = thumbprint;
    vm.set_method(ord_obj, "authorizations", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let o = o_authz.clone();
        let thumb = thumb_auth.clone();
        spawn_api_promise(vm, &host, async move {
            #[derive(Clone)]
            struct ChallengeDesc {
                kind: String,
                url: String,
                token: String,
                status: String,
                key_auth: String,
                dns_value: String,
            }
            struct AuthDesc {
                url: String,
                identifier: String,
                wildcard: bool,
                status: String,
                challenges: Vec<ChallengeDesc>,
            }

            let mut guard = o.lock().await;
            let mut list = Vec::new();
            let mut auths = guard.authorizations();
            while let Some(res) = auths.next().await {
                let authz = res.map_err(|e| format!("ACME authorization failed: {e}"))?;
                let url = authz.url().to_string();
                let identifier = authz.identifier().to_string();
                let wildcard = authz.wildcard;
                let status = format!("{:?}", authz.status);
                let mut challenges = Vec::new();
                for ch in &authz.challenges {
                    let key_auth = format!("{}.{}", ch.token, thumb);
                    let digest = openssl::hash::hash(MessageDigest::sha256(), key_auth.as_bytes())
                        .map_err(|e| format!("SHA-256 failed: {e}"))?;
                    let dns_value = base64url_nopad(&digest);
                    let kind = match &ch.r#type {
                        ChallengeType::Http01 => "http-01".to_string(),
                        ChallengeType::Dns01 => "dns-01".to_string(),
                        ChallengeType::TlsAlpn01 => "tls-alpn-01".to_string(),
                        ChallengeType::DeviceAttest01 => "device-attest-01".to_string(),
                        ChallengeType::Unknown(s) => s.clone(),
                        _ => "unknown".to_string(),
                    };
                    challenges.push(ChallengeDesc {
                        kind,
                        url: ch.url.clone(),
                        token: ch.token.clone(),
                        status: format!("{:?}", ch.status),
                        key_auth,
                        dns_value,
                    });
                }
                list.push(AuthDesc {
                    url,
                    identifier,
                    wildcard,
                    status,
                    challenges,
                });
            }
            Ok(move |vm: &JsVm| {
                let mut arr = Vec::with_capacity(list.len());
                for a in list {
                    let obj = vm.create_object();
                    vm.set_str(obj, "url", &a.url)?;
                    vm.set_str(obj, "identifier", &a.identifier)?;
                    vm.set(obj, "wildcard", vm.bool(a.wildcard))?;
                    vm.set_str(obj, "status", &a.status)?;
                    let mut ch_arr = Vec::with_capacity(a.challenges.len());
                    for c in a.challenges {
                        let co = vm.create_object();
                        vm.set_str(co, "type", &c.kind)?;
                        vm.set_str(co, "url", &c.url)?;
                        vm.set_str(co, "token", &c.token)?;
                        vm.set_str(co, "status", &c.status)?;
                        vm.set_str(co, "keyAuthorization", &c.key_auth)?;
                        vm.set_str(co, "dnsTxtValue", &c.dns_value)?;
                        ch_arr.push(co);
                    }
                    vm.set(obj, "challenges", vm.create_array(&ch_arr))?;
                    arr.push(obj);
                }
                Ok(vm.create_array(&arr))
            })
        })
    })?;

    let o_ready_ch = ord_arc.clone();
    vm.set_method(ord_obj, "markChallengeReady", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let domain = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let ch_type_str = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let ch_type = match ch_type_str.as_str() {
            "http-01" | "http01" => ChallengeType::Http01,
            "dns-01" | "dns01" => ChallengeType::Dns01,
            "tls-alpn-01" | "tlsAlpn01" => ChallengeType::TlsAlpn01,
            other => ChallengeType::Unknown(other.to_string()),
        };
        let o = o_ready_ch.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let mut auths = guard.authorizations();
            let mut found = false;
            while let Some(res) = auths.next().await {
                let mut authz = res.map_err(|e| format!("ACME authz error: {e}"))?;
                if authz.identifier().to_string() == domain {
                    if let Some(mut ch) = authz.challenge(ch_type.clone()) {
                        ch.set_ready()
                            .await
                            .map_err(|e| format!("ACME set_ready failed: {e}"))?;
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                return Err(format!(
                    "No matching challenge '{ch_type_str}' found for identifier '{domain}'"
                ));
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let o_poll_ready = ord_arc.clone();
    vm.set_method(ord_obj, "pollReady", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let timeout_ms = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|v| vm.get(*v, "timeoutMs").ok())
            .and_then(|v| v.as_f64())
            .unwrap_or(30_000.0)
            .max(100.0) as u64;
        let o = o_poll_ready.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let policy = RetryPolicy::new().timeout(Duration::from_millis(timeout_ms));
            let st = guard
                .poll_ready(&policy)
                .await
                .map_err(|e| format!("ACME pollReady failed: {e}"))?;
            let status_str = match st {
                OrderStatus::Pending => "pending",
                OrderStatus::Ready => "ready",
                OrderStatus::Processing => "processing",
                OrderStatus::Valid => "valid",
                OrderStatus::Invalid => "invalid",
            };
            Ok(move |vm: &JsVm| Ok(vm.string(status_str)))
        })
    })?;

    let o_fin = ord_arc.clone();
    vm.set_method(ord_obj, "finalize", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let o = o_fin.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let key_pem = guard
                .finalize()
                .await
                .map_err(|e| format!("ACME finalize failed: {e}"))?;
            Ok(move |vm: &JsVm| Ok(vm.string(&key_pem)))
        })
    })?;

    let o_csr = ord_arc.clone();
    vm.set_method(ord_obj, "finalizeCsr", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let csr = vm
            .extract_bytes(args.first().copied().unwrap_or_else(JsValue::undefined))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "finalizeCsr requires DER bytes", None))?;
        let o = o_csr.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            guard
                .finalize_csr(&csr)
                .await
                .map_err(|e| format!("ACME finalizeCsr failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let o_cert = ord_arc.clone();
    vm.set_method(ord_obj, "pollCertificate", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let timeout_ms = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|v| vm.get(*v, "timeoutMs").ok())
            .and_then(|v| v.as_f64())
            .unwrap_or(30_000.0)
            .max(100.0) as u64;
        let o = o_cert.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let policy = RetryPolicy::new().timeout(Duration::from_millis(timeout_ms));
            let pem = guard
                .poll_certificate(&policy)
                .await
                .map_err(|e| format!("ACME pollCertificate failed: {e}"))?;
            Ok(move |vm: &JsVm| Ok(vm.string(&pem)))
        })
    })?;

    let o_get_cert = ord_arc;
    vm.set_method(ord_obj, "certificate", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let o = o_get_cert.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = o.lock().await;
            let pem_opt = guard
                .certificate()
                .await
                .map_err(|e| format!("ACME certificate failed: {e}"))?;
            Ok(move |vm: &JsVm| {
                Ok(pem_opt
                    .as_deref()
                    .map_or_else(|| vm.null(), |p| vm.string(p)))
            })
        })
    })?;

    Ok(ord_obj)
}

fn wrap_acme_account(
    vm: &JsVm,
    account: Account,
    creds_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let acc_obj = vm.create_object();
    if let Some(ref c) = creds_json {
        vm.set(acc_obj, "credentials", vm.json_parse(c)?)?;
        vm.set_str(acc_obj, "credentialsJson", c)?;
    }

    let acc_arc = Arc::new(account);

    let a_new = acc_arc.clone();
    vm.set_method(acc_obj, "newOrder", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut names = Vec::new();
        if arg.kind() == eno_js::ValueKind::Array {
            for i in 0..vm.array_len(arg).unwrap_or(0) {
                names.push(vm.to_utf8(vm.get_index(arg, i as u32)?)?);
            }
        } else if arg.is_string() {
            names.push(vm.to_utf8(arg)?);
        } else if arg.is_object_like() {
            if let Ok(arr) = vm.get(arg, "domains") {
                if arr.kind() == eno_js::ValueKind::Array {
                    for i in 0..vm.array_len(arr).unwrap_or(0) {
                        names.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?);
                    }
                }
            }
        }
        if names.is_empty() {
            return vm.throw_type_error("newOrder requires at least one domain or IP identifier");
        }
        let a = a_new.clone();
        spawn_api_promise(vm, &host, async move {
            let identifiers: Vec<Identifier> = names
                .into_iter()
                .map(|s| match s.parse::<IpAddr>() {
                    Ok(ip) => Identifier::Ip(ip),
                    Err(_) => Identifier::Dns(s),
                })
                .collect();
            let thumb = a.key_thumbprint().to_string();
            let order = a
                .new_order(&NewOrder::new(&identifiers))
                .await
                .map_err(|e| format!("ACME newOrder failed: {e}"))?;
            Ok(move |vm: &JsVm| wrap_acme_order(vm, order, thumb))
        })
    })?;

    let a_get = acc_arc;
    vm.set_method(acc_obj, "getOrder", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let url = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let a = a_get.clone();
        spawn_api_promise(vm, &host, async move {
            let thumb = a.key_thumbprint().to_string();
            let order = a
                .order(url)
                .await
                .map_err(|e| format!("ACME getOrder failed: {e}"))?;
            Ok(move |vm: &JsVm| wrap_acme_order(vm, order, thumb))
        })
    })?;

    let _ = AuthorizationStatus::Pending;
    Ok(acc_obj)
}

pub fn register_eno_tls(vm: &JsVm) -> Result<JsValue, JsValue> {
    ensure_rustls_ring_provider();
    let obj = vm.create_object();

    vm.set_str(obj, "LETS_ENCRYPT_STAGING", LETS_ENCRYPT_STAGING_DIRECTORY)?;
    vm.set_str(obj, "LETS_ENCRYPT_PRODUCTION", LETS_ENCRYPT_PRODUCTION_DIRECTORY)?;
    vm.set_str(obj, "ZEROSSL_PRODUCTION", ZeroSsl::Production.url())?;

    // createSelfSigned(options?) -> { cert, key, fingerprint }
    vm.set_method(obj, "createSelfSigned", 0, |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut domains = Vec::new();
        let mut cn = "localhost".to_string();
        let mut days = 365u32;
        if opts.is_object_like() {
            if let Ok(arr) = vm.get(opts, "domains") {
                if arr.kind() == eno_js::ValueKind::Array {
                    for i in 0..vm.array_len(arr).unwrap_or(0) {
                        domains.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?);
                    }
                }
            }
            if let Ok(c) = vm.get(opts, "commonName") {
                if !c.is_nullish() {
                    cn = vm.to_utf8(c)?;
                }
            } else if let Some(first) = domains.first() {
                cn = first.clone();
            }
            if let Ok(d) = vm.get(opts, "days") {
                if let Some(n) = d.as_f64() {
                    days = n.clamp(1.0, 36500.0) as u32;
                }
            }
        }
        let (cert, key, fp) = generate_self_signed_pem(&domains, &cn, days)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        let out = vm.create_object();
        vm.set_str(out, "cert", &cert)?;
        vm.set_str(out, "key", &key)?;
        vm.set_str(out, "fingerprint", &fp)?;
        Ok(out)
    })?;

    // inspectCert(pem) -> { subject, issuer, notBefore, notAfter, fingerprint, serialNumber }
    vm.set_method(obj, "inspectCert", 1, |vm, _, args| {
        let pem = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let x509 = X509::from_pem(pem.as_bytes())
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Invalid X509 PEM: {e}"), None))?;
        let subject = x509
            .subject_name()
            .entries()
            .filter_map(|e| {
                let k = e.object().nid().short_name().ok()?;
                let v = e.data().to_string().ok()?;
                Some(format!("{k}={v}"))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let issuer = x509
            .issuer_name()
            .entries()
            .filter_map(|e| {
                let k = e.object().nid().short_name().ok()?;
                let v = e.data().to_string().ok()?;
                Some(format!("{k}={v}"))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let serial = x509
            .serial_number()
            .to_bn()
            .ok()
            .and_then(|bn| bn.to_hex_str().ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let digest = x509
            .digest(MessageDigest::sha256())
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let fp = digest
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        let sans: Vec<JsValue> = x509
            .subject_alt_names()
            .map(|list| {
                list.iter()
                    .filter_map(|gn| {
                        gn.dnsname()
                            .map(|d| vm.string(d))
                            .or_else(|| gn.ipaddress().map(|ip| {
                                let s = match ip.len() {
                                    4 => format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]),
                                    _ => format!("{ip:02x?}"),
                                };
                                vm.string(&s)
                            }))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let out = vm.create_object();
        vm.set_str(out, "subject", &subject)?;
        vm.set_str(out, "issuer", &issuer)?;
        vm.set_str(out, "notBefore", &x509.not_before().to_string())?;
        vm.set_str(out, "notAfter", &x509.not_after().to_string())?;
        vm.set_str(out, "serialNumber", &serial)?;
        vm.set_str(out, "fingerprint", &fp)?;
        vm.set(out, "subjectAltNames", vm.create_array(&sans))?;
        Ok(out)
    })?;

    // createServer(opts, onConnection) -> TLS server powered by rustls + tokio-rustls
    vm.set_method(obj, "createServer", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut on_conn = args.get(1).copied().filter(|v| v.is_function()).map(|v| v.root());
        if on_conn.is_none() && opts.is_object_like() {
            if let Ok(f) = vm.get(opts, "onConnection") {
                if f.is_function() {
                    on_conn = Some(f.root());
                }
            }
        }
        let get_s = |k: &str| {
            opts.is_object_like()
                .then(|| vm.get(opts, k).ok().filter(|v| !v.is_nullish()))
                .flatten()
                .and_then(|v| vm.to_utf8(v).ok())
        };
        let (cert_pem, key_pem) = match (get_s("cert"), get_s("key")) {
            (Some(c), Some(k)) => (c, k),
            _ => {
                let (c, k, _) = generate_self_signed_pem(&[], "localhost", 365)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                (c, k)
            }
        };
        let mut certs = Vec::new();
        for item in CertificateDer::pem_slice_iter(cert_pem.as_bytes()) {
            certs.push(
                item.map_err(|e| vm.create_error(ErrorKind::Error, &format!("Invalid cert PEM: {e}"), None))?,
            );
        }
        let priv_key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Invalid key PEM: {e}"), None))?;

        let mut server_cfg = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, priv_key)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("rustls ServerConfig error: {e}"), None))?;
        if opts.is_object_like() {
            if let Ok(alpn) = vm.get(opts, "alpn") {
                if alpn.kind() == eno_js::ValueKind::Array {
                    for i in 0..vm.array_len(alpn).unwrap_or(0) {
                        if let Ok(proto) = vm.to_utf8(vm.get_index(alpn, i as u32)?) {
                            server_cfg.alpn_protocols.push(proto.into_bytes());
                        }
                    }
                }
            }
        }
        let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

        let srv = vm.create_object();
        let stop_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
        let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
        let addr_cell: Rc<RefCell<Option<(String, u16)>>> = Rc::new(RefCell::new(None));

        let sc_l = stop_cell.clone();
        let hc_l = handle_cell.clone();
        let ac_l = addr_cell.clone();
        let host_l = host_rt;

        vm.set_method(srv, "listen", 0, move |vm, _, args| {
            let port = args
                .first()
                .filter(|v| !v.is_undefined())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as u16;
            let bind_host = args
                .get(1)
                .filter(|v| !v.is_undefined())
                .and_then(|v| vm.to_utf8(*v).ok())
                .unwrap_or_else(|| "127.0.0.1".to_string());

            let std_listener = std::net::TcpListener::bind((bind_host.as_str(), port))
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("TLS bind failed: {e}"), None))?;
            std_listener
                .set_nonblocking(true)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let local = std_listener
                .local_addr()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let ip = local.ip().to_string();
            let bound_port = local.port();
            *ac_l.borrow_mut() = Some((ip.clone(), bound_port));

            let listener = TcpListener::from_std(std_listener)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

            let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
            *sc_l.borrow_mut() = Some(stop_tx);
            let h_id = host_l.alloc_handle(true);
            *hc_l.borrow_mut() = Some(h_id);

            let acc_c = acceptor.clone();
            let cb_opt = on_conn.clone();
            let vm_c = vm.clone();
            let host_c = host_l.clone();
            let hc_done = hc_l.clone();

            host_l.spawn_local(Box::pin(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stop_rx => break,
                        res = listener.accept() => {
                            let Ok((tcp, peer)) = res else { break; };
                            let acc = acc_c.clone();
                            let peer_str = peer.to_string();
                            let cb = cb_opt.clone();
                            let vm_inner = vm_c.clone();
                            host_c.spawn_local(Box::pin(async move {
                                if let Ok(tls_stream) = acc.accept(tcp).await {
                                    let alpn = tls_stream
                                        .get_ref()
                                        .1
                                        .alpn_protocol()
                                        .map(|b| String::from_utf8_lossy(b).into_owned());
                                    if let Some(ref f) = cb {
                                        if let Ok(js_sock) = wrap_tls_stream(&vm_inner, tls_stream, alpn, Some(peer_str)) {
                                            let _ = vm_inner.call(f.value(), vm_inner.undefined(), &[js_sock]);
                                            vm_inner.drain_microtasks();
                                        }
                                    }
                                }
                            }));
                        }
                    }
                }
                if let Some(id) = hc_done.borrow_mut().take() {
                    host_c.release_handle(id);
                }
            }));

            let res = vm.create_object();
            vm.set_str(res, "host", &ip)?;
            vm.set(res, "port", vm.number(f64::from(bound_port)))?;
            Ok(res)
        })?;

        let ac_addr = addr_cell;
        vm.set_method(srv, "address", 0, move |vm, _, _| {
            let b = ac_addr.borrow();
            let Some((ref h, p)) = *b else {
                return Ok(vm.null());
            };
            let o = vm.create_object();
            vm.set_str(o, "address", h)?;
            vm.set(o, "port", vm.number(f64::from(p)))?;
            Ok(o)
        })?;

        let sc_close = stop_cell;
        let hc_close = handle_cell;
        vm.set_method(srv, "close", 0, move |vm, _, _| {
            if let Some(tx) = sc_close.borrow_mut().take() {
                let _ = tx.send(());
            }
            if let (Some(id), Some(host)) = (hc_close.borrow_mut().take(), runtime_host(vm)) {
                host.release_handle(id);
            }
            Ok(vm.undefined())
        })?;

        Ok(srv)
    })?;

    // connect(options) -> Promise<TlsSocket> (rustls + tokio-rustls client)
    vm.set_method(obj, "connect", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !opts.is_object_like() {
            return vm.throw_type_error("tls.connect(options) requires an options object");
        }
        let get_s = |k: &str| {
            vm.get(opts, k)
                .ok()
                .filter(|v| !v.is_nullish())
                .and_then(|v| vm.to_utf8(v).ok())
        };
        let host = get_s("host").unwrap_or_else(|| "127.0.0.1".to_string());
        let port = vm
            .get(opts, "port")
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(443.0) as u16;
        let servername = get_s("servername").unwrap_or_else(|| host.clone());
        let ca_pem = get_s("ca");
        let reject_unauth = vm
            .get(opts, "rejectUnauthorized")
            .ok()
            .filter(|v| !v.is_undefined())
            .map_or(true, |v| v.to_bool());
        let mut alpn = Vec::new();
        if let Ok(arr) = vm.get(opts, "alpn") {
            if arr.kind() == eno_js::ValueKind::Array {
                for i in 0..vm.array_len(arr).unwrap_or(0) {
                    alpn.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?.into_bytes());
                }
            }
        }

        spawn_api_promise(vm, &host_rt, async move {
            let mut cfg = if !reject_unauth {
                ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(InsecureSkipVerify))
                    .with_no_client_auth()
            } else {
                let roots = load_system_or_custom_roots(ca_pem.as_deref())?;
                ClientConfig::builder()
                    .with_root_certificates(roots)
                    .with_no_client_auth()
            };
            cfg.alpn_protocols = alpn;
            let connector = TlsConnector::from(Arc::new(cfg));
            let tcp = TcpStream::connect((host.as_str(), port))
                .await
                .map_err(|e| format!("TLS TCP connect failed: {e}"))?;
            let peer = tcp.peer_addr().ok().map(|a| a.to_string());
            let sni = ServerName::try_from(servername.clone())
                .map_err(|_| format!("Invalid servername '{servername}'"))?;
            let stream = connector
                .connect(sni, tcp)
                .await
                .map_err(|e| format!("TLS handshake failed: {e}"))?;
            let negotiated = stream
                .get_ref()
                .1
                .alpn_protocol()
                .map(|b| String::from_utf8_lossy(b).into_owned());
            Ok(move |vm: &JsVm| wrap_tls_stream(vm, stream, negotiated, peer))
        })
    })?;

    // listenAcme(options, onConnection) -> automatic Let's Encrypt TLS server using rustls-acme
    vm.set_method(obj, "listenAcme", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !opts.is_object_like() {
            return vm.throw_type_error("tls.listenAcme(options, onConnection) requires an options object");
        }
        let mut on_conn = args.get(1).copied().filter(|v| v.is_function()).map(|v| v.root());
        if on_conn.is_none() {
            if let Ok(f) = vm.get(opts, "onConnection") {
                if f.is_function() {
                    on_conn = Some(f.root());
                }
            }
        }
        let mut domains = Vec::new();
        if let Ok(arr) = vm.get(opts, "domains") {
            if arr.kind() == eno_js::ValueKind::Array {
                for i in 0..vm.array_len(arr).unwrap_or(0) {
                    domains.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?);
                }
            }
        }
        if domains.is_empty() {
            return vm.throw_type_error("listenAcme requires at least one domain in options.domains");
        }
        let mut contacts = Vec::new();
        if let Ok(arr) = vm.get(opts, "contact") {
            if arr.kind() == eno_js::ValueKind::Array {
                for i in 0..vm.array_len(arr).unwrap_or(0) {
                    let s = vm.to_utf8(vm.get_index(arr, i as u32)?)?;
                    contacts.push(if s.starts_with("mailto:") { s } else { format!("mailto:{s}") });
                }
            } else if arr.is_string() {
                let s = vm.to_utf8(arr)?;
                contacts.push(if s.starts_with("mailto:") { s } else { format!("mailto:{s}") });
            }
        }
        let cache_dir = vm
            .get(opts, "cacheDir")
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(v).ok())
            .map(PathBuf::from);
        let directory_url = vm
            .get(opts, "directoryUrl")
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(v).ok())
            .unwrap_or_else(|| {
                let prod = vm
                    .get(opts, "production")
                    .ok()
                    .is_some_and(|v| v.to_bool());
                if prod {
                    LETS_ENCRYPT_PRODUCTION_DIRECTORY.to_string()
                } else {
                    LETS_ENCRYPT_STAGING_DIRECTORY.to_string()
                }
            });
        let challenge_kind = vm
            .get(opts, "challenge")
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(v).ok())
            .unwrap_or_else(|| "tls-alpn-01".to_string());
        let challenge = match challenge_kind.as_str() {
            "http-01" | "http01" => UseChallenge::Http01,
            _ => UseChallenge::TlsAlpn01,
        };
        let mut alpn = Vec::new();
        if let Ok(arr) = vm.get(opts, "alpn") {
            if arr.kind() == eno_js::ValueKind::Array {
                for i in 0..vm.array_len(arr).unwrap_or(0) {
                    alpn.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?.into_bytes());
                }
            }
        }

        let srv = vm.create_object();
        vm.set_str(srv, "directoryUrl", &directory_url)?;
        vm.set_str(srv, "challenge", &challenge_kind)?;
        let dom_js: Vec<JsValue> = domains.iter().map(|d| vm.string(d)).collect();
        vm.set(srv, "domains", vm.create_array(&dom_js))?;

        let stop_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
        let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
        let addr_cell: Rc<RefCell<Option<(String, u16)>>> = Rc::new(RefCell::new(None));

        let sc_l = stop_cell.clone();
        let hc_l = handle_cell.clone();
        let ac_l = addr_cell.clone();
        let host_l = host_rt;

        vm.set_method(srv, "listen", 0, move |vm, _, args| {
            let port = args
                .first()
                .filter(|v| !v.is_undefined())
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as u16;
            let bind_host = args
                .get(1)
                .filter(|v| !v.is_undefined())
                .and_then(|v| vm.to_utf8(*v).ok())
                .unwrap_or_else(|| "0.0.0.0".to_string());

            let std_listener = std::net::TcpListener::bind((bind_host.as_str(), port))
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("ACME bind failed: {e}"), None))?;
            std_listener
                .set_nonblocking(true)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let local = std_listener
                .local_addr()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            let ip = local.ip().to_string();
            let bound_port = local.port();
            *ac_l.borrow_mut() = Some((ip.clone(), bound_port));

            let listener = Arc::new(
                TcpListener::from_std(std_listener)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?,
            );

            let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
            *sc_l.borrow_mut() = Some(stop_tx);
            let h_id = host_l.alloc_handle(true);
            *hc_l.borrow_mut() = Some(h_id);

            let tcp_incoming = Box::pin(futures::stream::unfold(listener, |l| async move {
                let res = l.accept().await.map(|(s, _)| s);
                Some((res, l))
            }));
            let cfg = AcmeConfig::new(domains.clone())
                .contact(contacts.clone())
                .directory(&directory_url)
                .challenge_type(match challenge {
                    UseChallenge::Http01 => UseChallenge::Http01,
                    UseChallenge::TlsAlpn01 => UseChallenge::TlsAlpn01,
                })
                .cache_option(cache_dir.clone().map(DirCache::new));
            let mut tls_incoming = cfg.tokio_incoming(tcp_incoming, alpn.clone());

            let cb_opt = on_conn.clone();
            let vm_c = vm.clone();
            let host_c = host_l.clone();
            let hc_done = hc_l.clone();
            host_l.spawn_local(Box::pin(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stop_rx => break,
                        item = tls_incoming.next() => match item {
                            Some(Ok(tls_stream)) => {
                                if let Some(ref cb) = cb_opt {
                                    if let Ok(sock) = wrap_tls_stream(&vm_c, tls_stream, None, None) {
                                        let _ = vm_c.call(cb.value(), vm_c.undefined(), &[sock]);
                                        vm_c.drain_microtasks();
                                    }
                                }
                            }
                            Some(Err(_)) => {}
                            None => break,
                        }
                    }
                }
                if let Some(id) = hc_done.borrow_mut().take() {
                    host_c.release_handle(id);
                }
            }));

            let out = vm.create_object();
            vm.set_str(out, "host", &ip)?;
            vm.set(out, "port", vm.number(f64::from(bound_port)))?;
            Ok(out)
        })?;

        let ac_addr = addr_cell;
        vm.set_method(srv, "address", 0, move |vm, _, _| {
            let b = ac_addr.borrow();
            let Some((ref h, p)) = *b else {
                return Ok(vm.null());
            };
            let o = vm.create_object();
            vm.set_str(o, "address", h)?;
            vm.set(o, "port", vm.number(f64::from(p)))?;
            Ok(o)
        })?;

        let sc_close = stop_cell;
        let hc_close = handle_cell;
        vm.set_method(srv, "close", 0, move |vm, _, _| {
            if let Some(tx) = sc_close.borrow_mut().take() {
                let _ = tx.send(());
            }
            if let (Some(id), Some(host)) = (hc_close.borrow_mut().take(), runtime_host(vm)) {
                host.release_handle(id);
            }
            Ok(vm.undefined())
        })?;

        Ok(srv)
    })?;

    // createAccount(options?) -> Promise<AcmeAccount> (instant-acme)
    vm.set_method(obj, "createAccount", 0, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut contact = Vec::new();
        let mut dir_url = LetsEncrypt::Staging.url().to_owned();
        let mut tos_agreed = true;
        let mut root_pem_path: Option<String> = None;
        if opts.is_object_like() {
            if let Ok(arr) = vm.get(opts, "contact") {
                if arr.kind() == eno_js::ValueKind::Array {
                    for i in 0..vm.array_len(arr).unwrap_or(0) {
                        let s = vm.to_utf8(vm.get_index(arr, i as u32)?)?;
                        contact.push(if s.starts_with("mailto:") { s } else { format!("mailto:{s}") });
                    }
                } else if arr.is_string() {
                    let s = vm.to_utf8(arr)?;
                    contact.push(if s.starts_with("mailto:") { s } else { format!("mailto:{s}") });
                }
            }
            if let Ok(d) = vm.get(opts, "directoryUrl") {
                if !d.is_nullish() {
                    dir_url = vm.to_utf8(d)?;
                }
            } else if vm.get(opts, "production").ok().is_some_and(|v| v.to_bool()) {
                dir_url = LetsEncrypt::Production.url().to_owned();
            }
            if let Ok(t) = vm.get(opts, "termsOfServiceAgreed") {
                if !t.is_undefined() {
                    tos_agreed = t.to_bool();
                }
            }
            if let Ok(r) = vm.get(opts, "customRootPemPath") {
                if !r.is_nullish() {
                    root_pem_path = Some(vm.to_utf8(r)?);
                }
            }
        }
        spawn_api_promise(vm, &host_rt, async move {
            let builder = if let Some(ref rp) = root_pem_path {
                Account::builder_with_root(rp)
                    .map_err(|e| format!("Failed loading ACME root CA '{rp}': {e}"))?
            } else {
                Account::builder().map_err(|e| format!("ACME HTTP client error: {e}"))?
            };
            let contact_refs: Vec<&str> = contact.iter().map(String::as_str).collect();
            let (account, credentials) = builder
                .create(
                    &NewAccount {
                        contact: &contact_refs,
                        terms_of_service_agreed: tos_agreed,
                        only_return_existing: false,
                    },
                    dir_url,
                    None,
                )
                .await
                .map_err(|e| format!("ACME createAccount failed: {e}"))?;
            let creds_json = serde_json::to_string(&credentials)
                .map_err(|e| format!("Failed serializing ACME credentials: {e}"))?;
            Ok(move |vm: &JsVm| wrap_acme_account(vm, account, Some(creds_json)))
        })
    })?;

    // restoreAccount(credentialsObjOrJson, customRootPemPath?) -> Promise<AcmeAccount>
    vm.set_method(obj, "restoreAccount", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let cred_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let creds_json = if cred_val.is_string() {
            vm.to_utf8(cred_val)?
        } else {
            let s_val = vm.json_stringify(cred_val, vm.null(), vm.null())?;
            vm.to_utf8(s_val)?
        };
        let root_pem_path = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(*v).ok());

        spawn_api_promise(vm, &host_rt, async move {
            let creds: AccountCredentials = serde_json::from_str(&creds_json)
                .map_err(|e| format!("Invalid ACME credentials: {e}"))?;
            let builder = if let Some(ref rp) = root_pem_path {
                Account::builder_with_root(rp)
                    .map_err(|e| format!("Failed loading ACME root CA '{rp}': {e}"))?
            } else {
                Account::builder().map_err(|e| format!("ACME HTTP client error: {e}"))?
            };
            let account = builder
                .from_credentials(creds)
                .await
                .map_err(|e| format!("ACME restoreAccount failed: {e}"))?;
            Ok(move |vm: &JsVm| wrap_acme_account(vm, account, Some(creds_json)))
        })
    })?;

    Ok(obj)
}
