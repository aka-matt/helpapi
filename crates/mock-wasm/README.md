# helpapi-mock-wasm

The host handles HTTP. The module evaluates requests and transforms responses.
Build one target from this directory. Each build replaces `pkg/`.

```bash
wasm-pack build --target nodejs
node smoke.cjs
```

Use `require('./pkg/mock_wasm.js')` for Node.js. For browser usage, run
`wasm-pack build --target web` and serve the directory over HTTP.

```javascript
import init, { WasmMockEngine } from './pkg/mock_wasm.js';
await init();
const config = JSON.stringify({version: 1, server: {}, routes: []});
const engine = new WasmMockEngine(config);
console.log(engine.decide(JSON.stringify({
  method: 'GET', path: '/', headers: [], query: [], body: 'empty'
})));
engine.free();
```

For bundlers, run `wasm-pack build --target bundler` and use named exports directly.

## API

### `validate_config(configJson: string): string`

Validates a JSON configuration string. Returns `{"ok": true}` on success or `{"ok": false, "error": "..."}` on failure.

### `WasmMockEngine`

#### `new WasmMockEngine(configJson: string)`

Creates a new engine from a JSON configuration string.

#### `engine.decide(requestJson: string): string`

Evaluates a request against the compiled rules. Returns a JSON string representing a `Decision` object.

#### `engine.transform_response(contextJson: string, responseJson: string): string`

Transforms an upstream response using the response transforms from the matched route.

## Configuration Format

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
      "action": { "type": "mock", "response": { "status": 200, "json_body": { "id": 1 } } }
    }
  ]
}
```

## License

MIT
