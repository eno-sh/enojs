# Web Crypto (`globalThis.crypto` & `SubtleCrypto`)

Eno installs the Web Crypto object on `globalThis.crypto` (`crates/eno-node/src/crypto_zlib.rs`).

---

## Methods

- `crypto.randomUUID(): string`
- `crypto.getRandomValues(typedArray)`
- `crypto.subtle`:
  - `digest(algorithm, data)` (e.g. `"SHA-1"`, `"SHA-256"`, `"SHA-384"`, `"SHA-512"`)
  - `generateKey(algorithm, extractable, keyUsages)` (`AES-GCM`, `AES-CBC`, `AES-CTR`, `HMAC`)
  - `importKey(format, keyData, algorithm, extractable, keyUsages)` (`"raw"`, `"jwk"`)
  - `exportKey(format, key)` (`"raw"`, `"jwk"`)
  - `encrypt(algorithm, key, data)` / `decrypt(algorithm, key, data)` (`AES-GCM`, `AES-CBC`)
  - `sign(algorithm, key, data)` / `verify(algorithm, key, signature, data)` (`HMAC`)

```ts
const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("eno"));
console.log(crypto.randomUUID(), new Uint8Array(digest).byteLength);
```
