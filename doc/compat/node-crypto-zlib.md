# Node Crypto, Compression & Buffers (`node:crypto`, `node:zlib`, `node:buffer`, `node:string_decoder`)

---

## 1. `node:crypto`

- `randomUUID()`, `randomBytes(size, cb?)`, `randomFillSync(buf, off?, len?)`, `randomInt(minOrMax, max?)`
- `timingSafeEqual(a, b)`, `getHashes()` (`["md5", "sha1", "sha256", "sha384", "sha512"]`)
- `createHash(alg)`, `hash(alg, data, enc?)`, `createHmac(alg, key)`
- `pbkdf2Sync(pass, salt, iter, keylen, alg)`, `hkdfSync(alg, ikm, salt, info, keylen)`
- `createCipheriv(alg, key, iv)` / `createDecipheriv(alg, key, iv)` (`aes-128-cbc`, `aes-256-cbc`, `aes-128-gcm`, `aes-256-gcm` with `update`, `final`, `getAuthTag`, `setAuthTag`, `setAAD`)
- `X509Certificate`, `webcrypto`, `subtle`, `getRandomValues`

---

## 2. `node:zlib`

`gzip`, `gzipSync`, `gunzip`, `gunzipSync`, `deflate`, `deflateSync`, `inflate`, `inflateSync`, `deflateRaw`, `deflateRawSync`, `inflateRaw`, `inflateRawSync`, `brotliCompress`, `brotliCompressSync`, `brotliDecompress`, `brotliDecompressSync`, `constants`.

---

## 3. `node:buffer` & `node:string_decoder`

- `node:buffer`: `Buffer`, `Blob`, `File`, `atob`, `btoa`, `constants`, `transcode`, `isAscii`, `isUtf8`.
- `node:string_decoder`: `StringDecoder` (`write`, `end`).
