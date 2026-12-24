# helpapi

A Rust mock server, REST and SOAP client, and reusable WASM rule engine.

`helpapi` reads mock rules from a JSON config, runs a local HTTP/HTTPS mock
server, optionally forwards requests to upstream APIs with JSON Pointer
transforms, and exposes a Ratatui terminal UI. The same rule engine is also
available as a buildable WebAssembly package for browser and Node.js reuse.

The CLI binary is named `mock-api`.

---

## Features

- Send REST and SOAP 1.1/1.2 requests from the CLI or an interactive editor
- Schedule JSON request plans with delays, repetition, response captures and retries
- Static mock responses matched by method, path, headers, query, and body
- Upstream forwarding with request/response header, query, status and JSON body transforms
- Path parameters (`:id`) and trailing wildcards (`/static/*`)
- Hot reload of the JSON config (failure-safe: keeps the old config)
- HTTPS support via JKS keystores
- Ratatui TUI for live request inspection
- Reusable WASM engine (`mock-wasm`) for browsers and Node.js

---

## Architecture

The project is a Cargo workspace of seven crates with a strict one-way
dependency direction. `mock-core` has zero dependencies on network, terminal,
or WASM layers — it is pure decision logic.

```mermaid
flowchart LR
    JSON[JSON Config]
    CLI[mock-cli]
    Runtime[mock-runtime]
    HTTP[mock-http]
    Core[mock-core]
    Config[mock-config]
    WASM[mock-wasm]
    Browser[Browser / Node.js]

    JSON --> CLI
    CLI --> Runtime
    Runtime --> HTTP
    HTTP --> Core
    Config --> Core
    CLI --> Config
    CLI --> HTTP
    Runtime --> Config
    Runtime --> Core
    Tests[mock-integration-tests] --> HTTP
    Tests --> Runtime
    Tests --> Core
    WASM --> Core
    WASM --> Config
    WASM --> Browser
```

### Request flow

```mermaid
flowchart LR
    Client[HTTP Client] -->|request| Server[mock-http Server]
    Server -->|RequestData| Decide{Engine.decide}
    Decide -->|Mock| MockResp[Local Response]
    Decide -->|Forward| Upstream[Upstream API]
    Decide -->|Reject| RejectResp[Error Response]
    Upstream -->|response| Transform[Response Transforms]
    Transform --> Client
    MockResp --> Client
    RejectResp --> Client
```

---

## Build

Requires Rust **1.85+** (edition 2024). Optional: `wasm-pack` for building the
WASM package.

```bash
# Build the CLI (release)
cargo build --release

# Run all tests
cargo test --workspace --all-features

# Lint and format checks (the CI gate)
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Build the WASM package
wasm-pack build crates/mock-wasm --target bundler
```

The release binary is at `target/release/mock-api`
(`mock-api.exe` on Windows).

---

## Usage

### Start a server

```bash
./target/release/mock-api run --config examples/basic.json
```

Then in another terminal:

```bash
curl -i http://127.0.0.1:8080/users/1
```

### Send REST or SOAP requests

With the basic example running, try these commands in a second terminal.

```bash
./target/release/mock-api send http://127.0.0.1:8080/users/1
./target/release/mock-api send http://127.0.0.1:8080/users -X POST -H 'Accept: application/json' -d '{"name":"Alice"}'
./target/release/mock-api send --tui http://127.0.0.1:8080/users/1
```

The client can call any HTTP(S) endpoint without a local server. For a
local SOAP demo, start `mock-api run -c examples/soap.json` in another terminal.
Supply the full UTF-8 envelope and choose the matching SOAP version.

```bash
mock-api send http://127.0.0.1:8082/soap --soap 1.1 --action urn:helpapi:Greet --body-file examples/soap11.xml
mock-api send http://127.0.0.1:8082/soap --soap 1.2 --action urn:helpapi:Greet --body-file examples/soap12.xml
```

Use `--tui` to edit before sending. Tab moves between fields, left/right on
Mode selects the protocol, F5 sends, PgUp/PgDn scroll and Esc closes.
CLI stdout contains the raw response body. Status, timing and masked
headers go to stderr. HTTP 4xx/5xx exits with code 1 and keeps the body.
The default timeout is 10 seconds (`--timeout-ms`). Request and response
bodies are each limited to 8 MiB. Redirects are returned to the caller.
See [the client guide](user_guide.md#77-send) for details.

### Run a JSON request plan

Keep the basic example running and try [chain.json](examples/send/chain.json).
It waits 500 ms, fetches a user, then sends a POST using the returned ID and
name. After one second it runs the sequence once more.

```bash
./target/release/mock-api send --config examples/send/chain.json --check
./target/release/mock-api send -c examples/send/chain.json > results.jsonl
./target/release/mock-api send -c examples/send/chain.json --tui
./target/release/mock-api send --schema > send.schema.json
```

The client waits for the full response before starting each subsequent
request. Plan output is one JSON line per attempt. In the plan TUI, press
F5 to start, F6 to stop, and Esc to exit. Use Ctrl+C in the CLI.

Set `start_at` to an RFC 3339 timestamp with a timezone, `delay_ms` for a
one-time delay, and `repeat` to a positive count or `"forever"`. Choose
`interval_ms` for a pause after completion or `period_ms` for fixed start
times with missed slots skipped. The defaults are one round and stop on error.

See the [JSON Schema](schemas/send.schema.json), [polling example](examples/send/poll.json),
[SOAP example](examples/send/soap.json) and [plan reference](user_guide.md#78-发送计划).

### Other commands

```bash
mock-api validate --config examples/transforms.json
mock-api schema --output mock-api.schema.json
mock-api print-effective-config --config examples/https.json
mock-api version
```

### Run with the interactive TUI

```bash
./target/release/mock-api run --config examples/transforms.json --mode tui
```

TUI keybindings: `s` open the request editor, `q` quit, `r` reload, `c` clear history, `j/k` or arrow keys
to navigate, `/` filter, `Tab` switch panel, `Enter` details, `?` help.

---

## Configuration (excerpt)

The config uses these top-level fields: `version`, `server`, `defaults`, and
`routes` (defaults and the unmatched fallback are optional). Full reference:
[`user_guide.md`](./user_guide.md).

```json
{
  "version": 1,
  "server": { "host": "127.0.0.1", "port": 8080 },
  "defaults": { "upstream_timeout_ms": 10000, "max_body_bytes": 1048576 },
  "routes": [
    {
      "id": "get-user",
      "priority": 100,
      "match_rule": { "method": "GET", "path": "/users/:id" },
      "action": {
        "type": "mock",
        "response": {
          "status": 200,
          "headers": { "Content-Type": "application/json" },
          "json_body": { "id": "{{path.id}}", "name": "Alice" }
        }
      }
    },
    {
      "id": "proxy",
      "priority": 50,
      "match_rule": { "method": "GET", "path": "/posts/:id" },
      "action": {
        "type": "forward",
        "upstream": "https://jsonplaceholder.typicode.com",
        "request_transforms": [
          { "type": "set_header", "name": "X-Forwarded-By", "value": "helpapi" }
        ],
        "response_transforms": [
          { "type": "set_json_pointer", "path": "/_proxied", "value": true }
        ]
      }
    }
  ],
  "unmatched": {
    "action": {
      "type": "mock",
      "response": { "status": 404, "json_body": { "error": "Not Found" } }
    }
  }
}
```

Use one of `json_body`, `text_body` or `binary_body`. Binary input accepts a
byte array or Base64 string. Forwarding appends the request path to the
upstream base path and sends the transformed query. The configured byte
limit applies to requests, upstream bodies and final responses.

Each transform is a tagged object with `type` set to one of:
`set_header`, `remove_header`, `set_query`, `remove_query`,
`set_json_pointer`, `remove_json_pointer`, `replace_body`, `set_status`.

---

## WASM

The `mock-wasm` crate compiles the core engine to WebAssembly with no
network, filesystem, or terminal dependencies, so it can run inside browsers
or Node.js.

```mermaid
flowchart LR
    subgraph Native[Native]
      CLI2[mock-cli] --> Runtime[mock-runtime] --> Core[mock-core]
      Config[mock-config] --> Core
    end
    subgraph WASM[WASM bundle]
      WEngine[mock-wasm] --> Core
      WEngine --> Config
    end
    WEngine --> Node[Node.js]
    WEngine --> Browser[Browser]
    Node --> Upstream[(Upstream HTTP via fetch/axios)]
    Browser --> Upstream
```

The bundler target provides named exports. For Node.js, build with
`wasm-pack build crates/mock-wasm --target nodejs` and run
`node crates/mock-wasm/smoke.cjs`. For direct browser imports, build with
`--target web` and await the default initializer. Each build replaces `pkg/`.

```javascript
import { WasmMockEngine, validate_config } from './crates/mock-wasm/pkg/mock_wasm.js';

const configJson = JSON.stringify({ version: 1, server: {}, routes: [],
  unmatched: {action: {type: 'mock', response: {status: 200, text_body: 'ok'}}} });

const ok = JSON.parse(validate_config(configJson));
if (!ok.ok) throw new Error(ok.error);

const engine = new WasmMockEngine(configJson);

const decision = JSON.parse(
  engine.decide(JSON.stringify({
    method: 'GET',
    path: '/users/42',
    query: [],
    headers: [],
    body: 'empty',
  })),
);
```

For full API, error format, and embedding into other languages, see the
[user guide](./user_guide.md#15-reusable-wasm-engine).

---

## Workspace layout

```
crates/
├── mock-core/         # Pure decision logic (no IO)
├── mock-config/       # JSON parsing, validation, schema
├── mock-http/         # Axum server + Reqwest upstream + TLS
├── mock-runtime/      # Lifecycle, hot reload, events
├── mock-cli/          # CLI + Ratatui TUI
├── mock-integration-tests/ # Cross-crate tests
└── mock-wasm/         # WASM bindings (browser / Node.js)
examples/              # Ready-to-run sample configs
```

---

## Documentation

- [`user_guide.md`](./user_guide.md) — full Chinese user guide with every
  config field, CLI command, transform, and WASM API documented.
- [`helpapi.md`](./helpapi.md) — original Chinese design document.

---

## License

MIT. See workspace metadata in `Cargo.toml`.
