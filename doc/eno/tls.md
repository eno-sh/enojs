# `eno:tls`

TLS sockets, X.509 self-signed/inspection helpers, and ACME (Let's Encrypt / ZeroSSL) automation backed by `rustls`, `rustls-acme`, and `instant-acme` (`crates/eno-api/src/tls_api.rs`).

```ts
import {
  createSelfSigned, inspectCert, createServer, connect,
  listenAcme, createAccount, restoreAccount,
  LETS_ENCRYPT_STAGING, LETS_ENCRYPT_PRODUCTION, ZEROSSL_PRODUCTION,
} from "eno:tls";
```

---

## 1. Directory Constants

- `LETS_ENCRYPT_STAGING`
- `LETS_ENCRYPT_PRODUCTION`
- `ZEROSSL_PRODUCTION`

---

## 2. Certificates & TLS Sockets

- `createSelfSigned({ domains?, commonName?, days? (365) })`: `{ cert: string, key: string, fingerprint: string }`
- `inspectCert(pem)`: `{ subject, issuer, notBefore, notAfter, serialNumber, fingerprint, subjectAltNames }`
- `createServer({ cert?, key?, alpn?, onConnection? }, onConnection?)`: `TlsServer` (`listen(port = 0, host = "127.0.0.1")`, `address()`, `close()`; generates self-signed cert if omitted)
- `connect({ host? ("127.0.0.1"), port? (443), servername?, ca?, rejectUnauthorized? (true), alpn? })`: `Promise<TlsSocket>`
- **`TlsSocket`**:
  - Properties: `alpnProtocol: string | null`, `remoteAddress: string | null`
  - Methods: `read(maxBytes = 16384)`, `readText(maxBytes = 16384)`, `write(data)`, `close()`

---

## 3. ACME Automation

- **`listenAcme({ domains, contact?, cacheDir?, directoryUrl?, production?, challenge?: "tls-alpn-01" | "http-01", alpn?, onConnection? }, onConnection?)`**: returns `AcmeServer` (`directoryUrl`, `challenge`, `domains`, `listen()`, `address()`, `close()`).
- **`createAccount({ contact?, directoryUrl?, production?, termsOfServiceAgreed? (true), customRootPemPath? })`**: `Promise<AcmeAccount>`
- **`restoreAccount(credentialsObjOrJson, customRootPemPath?)`**: `Promise<AcmeAccount>`
- **`AcmeAccount`**: `{ credentials, credentialsJson, newOrder(domains), getOrder(url) }`
- **`AcmeOrder`**: `{ url, state(), authorizations(), markChallengeReady(domain, type), pollReady({ timeoutMs? }), finalize(), finalizeCsr(csrDer), pollCertificate({ timeoutMs? }), certificate() }`
