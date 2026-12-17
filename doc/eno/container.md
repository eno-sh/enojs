# `eno:container` (alias `eno:con`)

Container runtime client and OCI image store powered by `kiri_image` (`crates/eno-api/src/container_api.rs`). Connects to Kiri / Docker / Podman sockets (`ENO_CONTAINER_HOST`, `DOCKER_HOST`, `~/.kiri/run/docker.sock`, `/var/run/docker.sock`) with local `kiri_image::Store` fallback for `images()` and `pull()`.

```ts
import container, { connect, openStore, parseReference, detectSocket } from "eno:container";
// or from "eno:con"
```

---

## 1. Properties & Local OCI Store (`openStore`)

- Properties: `engine: "eno container"`, `implemented: true`, `available: true`, `phase: 3`
- `parseReference(ref)` / `parseRef(ref)`: `{ registry, repository, reference, short, apiHost, apiBase, isDigest }`
- `detectSocket()`: `{ found: false }` or `{ found: true, socketPath?, host?, port?, url, engine: "kiri" | "docker" }`
- `openStore(rootDir?)`: returns `KiriStore`:
  - `root`, `images()`, `find(name)`, `pull(ref, { platform? })`, `tag(src, dst)`, `remove(name)`, `loadTar(tarPath)`, `saveTar(names, tarPath)`, `check()`, `prune()`
- `connect(endpoint?)`: returns bound `ContainerClient`
- CLI wrappers: `build(contextDir, opts?)`, `composeUp(dirOrFile?)`, `composeDown(dirOrFile?)`, `composePs(dirOrFile?)`, `composeLogs(dirOrFile?)`

---

## 2. Container, Image, Network & Volume Operations

Available both directly on `eno:container` and on a `connect()` client:
- **Daemon**: `ping()`, `version()`, `info()`, `df()`, `prune(kind?)`
- **Containers**: `createContainer(opts)` / `create(opts)`, `run(imageOrOpts, cmd?, opts?)`, `list(opts?)` / `ps(opts?)`, `inspect(id)`, `start(id)`, `stop(id, { timeout? })`, `restart(id, { timeout? })`, `pause(id)`, `unpause(id)`, `kill(id, signal?)`, `remove(id, { force?, volumes? })` / `rm(...)`, `rename(id, newName)`, `wait(id)`, `stats(id)`, `top(id, psArgs?)`, `logs(id, { tail?, timestamps? })`, `exec(id, cmd, opts?)`
- **Images**: `images()`, `pull(ref, { platform? })`, `inspectImage(id)`, `tag(src, repo, tag?)`, `removeImage(id, { force? })` / `rmi(...)`
- **Networks & Volumes**: `listNetworks()`, `createNetwork(nameOrOpts)`, `inspectNetwork(id)`, `removeNetwork(id)`, `connectNetwork(netId, containerId)`, `disconnectNetwork(netId, containerId)`, `listVolumes()`, `createVolume(nameOrOpts)`, `inspectVolume(name)`, `removeVolume(name, { force? })`
