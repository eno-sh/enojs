# EnoJS Compatibility Status

EnoJS is intended to be a Node.js-compatible JavaScript runtime with npm-registry workflows, built on Ladybird LibJS and LibWasm. Compatibility is an engineering target, not a claim that every Node API or npm command currently works. LibJS/LibWasm behavior is constrained by the Ladybird revisions Eno pins; Eno's runtime APIs, module loader, package manager, and CLI are separately testable and should be improved without silently changing the engine's upstream contract.

> [!WARNING]
> This document is deliberately evidence-based. A feature is not marked supported merely because its API name exists in source. Framework and API rows remain **unverified** until a reproducible test passes on a recorded Eno build.

## Current verified evidence

| Area | Evidence | Result |
|---|---|---|
| Release build | `cargo build --release --bin eno` in Instabox `eno-prod-test` (2026-12-31; commit `2a1c5baf`) | Passed. This validates compilation only. |
| `eno-node` tests | `cargo test -p eno-node` in Instabox | Passed: 1 unit test, 0 failures. Existing unit coverage is very small. |
| HTTP emitter CLI tests | `cargo test -p eno-cli --test http_emitters` in Instabox with `CARGO_PROFILE_TEST_DEBUG=0` | Passed: 3 tests, 0 failures, including HTTP response prototype behavior, `Server.setTimeout(0)`, `fs.writeSync` overload/error behavior, zlib stream data flow, and `URLSearchParams` iteration for `Object.fromEntries`. |
| npm CLI baseline | Instabox disposable project: `eno init --yes`, `add is-number@7.0.0`, `install`, `ci`, `remove`, `exec cowsay@1.6.0`, `run start`, and `test` | Passed. `add`/`install`/`ci` resolved via Eno; `exec` printed the package output; both script commands printed `script-ok`. `update` and less-common npm flags remain unverified. |
| Registry scaffolding | `eno create vite demo -- --template vanilla` | Passed: fetched and ran `create-vite v9.4.2` through Eno's registry executor. |
| Vite install/build | Eno `install` then `run build` in generated apps | Passed: current and older `create-vite@5.5.2` vanilla projects scaffolded, installed, and built. A current Vite Vue project also scaffolded, installed (37 packages), and built successfully on the updated release binary after adding `URLSearchParams[Symbol.iterator]`. |
| Fastify 5 HTTP server | Install `fastify@5.3.3` with Eno; start a JSON `/health` route and GET it over localhost in Instabox | Passed after fixing bare `require("..")` / `require(".")` relative-directory resolution and adding chainable `http.Server.setTimeout(0)`. Non-zero server timeouts remain unimplemented. This is a focused smoke test, not full Fastify compatibility. |
| Vite dev server | Eno `run dev`, then HTTP GET to `http://localhost:5173/` | Passed: server logged ready and returned the generated HTML. It bound to localhost/IPv6 in this box, so `127.0.0.1` was not a valid probe. |
| Astro scaffolding | `create-astro@latest` via `eno create` on Instabox (2026-12-31; release binary from commit `2a1c5baf`) | The prior `createGunzip` export-linking failure no longer occurs; Astro reached template download, then failed with GitHub API `403 Forbidden` fetching `withastro/astro`'s basics tarball. This run does not establish whether a clean network environment can complete scaffolding, install, or build. The `node:zlib` smoke check confirms `createGunzip`, `gzipSync`, and `createGzip` export as functions; the emitter suite's gunzip data check passed. |
| Expo scaffolding / install | Eno scaffolding of `create-expo-app@latest` (`--template blank --yes`) on Instabox (2026-12-31; commit `2a1c5baf`) | Still fails inside Expo's generator: its nested `npm pack expo-template-blank@latest --dry-run` response cannot be parsed (`undefined cannot be converted to an object`). A prior control showed system Node returned valid pack JSON and a system-npm-created Expo project installed through Eno (469 packages). The Eno-owned nested npm invocation remains an actionable compatibility failure; no Expo project was created in this matrix. |
| Expo startup | `eno run web` and direct Eno execution of `expo/bin/cli start --web` exited 0 without starting a server. The system-Node control's web command reported missing `react-dom` and `react-native-web`; its `npm run start -- --non-interactive` did start Metro and print `http://localhost:8081` before the bounded probe timed out. Eno Expo startup therefore remains a concrete compatibility failure. |
| `fs.writeSync` overloads | Direct runtime probes on the release binary | Passed for Buffer offset/length/position, string + encoding + explicit position, invalid-fd `EBADF`, and fd 1 stdout. This is a focused smoke test, not full Node `fs` parity. |
| Framework breadth | Current and older Vite (including Vue), Express 4, Hono and Fastify 5 verified for the phases listed above. | Astro reached GitHub template download but got HTTP 403; Expo remains blocked by the nested Eno npm-pack response. Next.js, Remix, SvelteKit and Nuxt remain unverified. |


## Compatibility test policy

For each API or framework, record the Eno commit/build, package and runtime versions, exact command, environment, expected behavior, observed output, and exit code. Test at least project creation, dependency installation, development server HTTP response, production build, and (where applicable) preview/server startup. Separate runtime failures from framework/engine limitations and package-manager failures.

Do not label a framework “supported” based only on scaffold success or a dev server process starting. A passing result should include an HTTP smoke check and a build check. Expo should be tested as a framework/tooling project; this does not imply that Eno runs Android/iOS native binaries. React Native direct testing is out of current scope.

## Priority test matrix

All entries below are planned, not claims of compatibility.

| Priority | Framework/tool | Planned checks |
|---|---|---|
| P0 | npm package-manager baseline | `init`, registry `add/install`, lockfile reinstall, `run`, `exec`/`dlx`, remove/update; verify common flags and exit-code behavior |
| P1 | Vite + React, Vue, vanilla | create from npm, install, dev HTTP smoke, production build |
| P1 | Astro | create, install, dev HTTP smoke, production build; reproduce compiler WASM failure |
| P1 | Expo | create from npm, install, start non-interactively where supported, check tool startup and document native-platform limitations |
| P1 | Express, Fastify, Hono | create or install, start server, HTTP request, build/typecheck where available |
| P2 | Next.js, Remix, SvelteKit, Nuxt | create, install, dev HTTP smoke, production build; record required Node APIs and unsupported behavior |
| P2 | Additional popular npm frameworks | Select based on current registry/framework usage and automation feasibility; expand the matrix rather than claim universal coverage |

## `eno create`

`eno create <scaffolder> [project-name] [-- <scaffolder args...>]` is intended to resolve npm packages from the configured registry using Eno's package executor, not a built-in template and not a system `npx` binary. Common aliases map to registry packages (for example `vite` → `create-vite`). Eno must still be tested for interactive prompts, registry configuration, package versions, and argument passthrough before calling this command npm-compatible.

## Config documentation

Project configuration is documented in [Project Configuration](./guide/project-config.md), and `doc/README.md` links the guide and this compatibility report. `eno config init`, JSONC/TOML variants, and `config show/path` were smoke-tested in Instabox. The guide describes the current implementation schema; it is not a promise that Eno config replaces `package.json` or npm configuration.

## Known limitations and next work

- Node compatibility is necessarily incomplete; native Node add-ons and APIs absent from Eno remain blockers for some packages.
- LibJS/LibWasm limitations are upstream engine constraints for now. Keep the Ladybird submodule pin and any patches explicit; update it only with a reproducible build and regression check.
- `scripts/test-frameworks.sh` uses an explicit Eno binary, disposable temp projects, and a phase/result ledger; `TEST_ONLY=fastify` can run its focused Fastify check without repeating the whole matrix. The Instabox run on commit `2a1c5baf` passed create/install/build for current Vite and older `create-vite@5.5.2`, and passed Express 4, Hono and Fastify 5 install plus HTTP checks. A subsequent uncommitted URLSearchParams iteration fix passed the HTTP emitter suite and a current Vite Vue scaffold/install/build check. Astro passed the module-linking stage but failed fetching the GitHub template with HTTP 403; Expo failed in its nested npm pack response. The harness does not automate HTTP checks for every framework; the Vite dev HTTP check above remains a separate smoke test.
- Do not report performance parity or a release-ready state until functional coverage and controlled benchmarks have both been run on Instabox.

## Reproduction environment

Heavy compilation and framework installs run in Instabox, not on the Chromebook. Preserve full command output and test artifacts outside the product source tree; keep framework-created projects disposable and do not commit generated test projects.
