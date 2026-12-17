# Node Networking (`node:http`, `https`, `http2`, `net`, `dgram`, `tls`, `dns`)

All networking modules support both `node:*` and bare specifiers (`http`, `https`, `http2`, `net`, `dgram`, `tls`, `dns`, `dns/promises`).

---

## 1. `node:http` & `node:https`

- `createServer(listener?)`, `request(urlOrOpts, cb?)`, `get(urlOrOpts, cb?)`
- `Server`, `IncomingMessage`, `ServerResponse`, `Agent`, `globalAgent`
- `METHODS`, `STATUS_CODES`, `maxHeaderSize`, `validateHeaderName`, `validateHeaderValue`

---

## 2. `node:http2`

- `createServer`, `createSecureServer`, `connect`
- `getDefaultSettings`, `getPackedSettings`, `getUnpackedSettings`, `constants`, `sensitiveHeaders`
- `Http2ServerRequest`, `Http2ServerResponse`, session (`request`, `ping`, `close`, `destroy`) and stream (`respond`, `write`, `end`, `close`) methods.

---

## 3. `node:net`

- `createServer(listener?)`, `connect`, `createConnection`, `Socket`, `Server`
- `isIP`, `isIPv4`, `isIPv6`

---

## 4. `node:dgram`

- `Socket`, `createSocket(typeOrOpts, cb?)` (`"udp4"`, `"udp6"`)
- `bind`, `send`, `connect`, `disconnect`, `address`, `remoteAddress`, `close`, `ref`, `unref`, `setBroadcast`, `setTTL`, `setMulticastTTL`, `setMulticastLoopback`, `addMembership`, `dropMembership`, `setMulticastInterface`, buffer & send-queue getters/setters.

---

## 5. `node:tls`

- `DEFAULT_MIN_VERSION`, `DEFAULT_MAX_VERSION`, `DEFAULT_ECDH_CURVE`
- `getCiphers`, `rootCertificates`, `createSecureContext`, `createServer`, `connect`, `checkServerIdentity`, `Server`, `TLSSocket`.

---

## 6. `node:dns` & `node:dns/promises`

- `lookup`, `resolve`, `resolve4`, `resolve6`, `reverse`, etc.
