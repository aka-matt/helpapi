# helpapi 用户指南

> 一份面向使用者和二次开发者的完整中文使用文档。
>
> 项目名：**helpapi**（仓库内 CLI 二进制名为 `mock-api`）
> 语言：简体中文
> 适用版本：与本仓库 `main` 分支同步

---

## 目录

1. [项目简介](#1-项目简介)
2. [主要能力与适用场景](#2-主要能力与适用场景)
3. [架构总览](#3-架构总览)
4. [快速上手](#4-快速上手)
5. [编译与构建](#5-编译与构建)
6. [调试与测试](#6-调试与测试)
7. [CLI 命令详解](#7-cli-命令详解)
8. [配置文件（JSON）完整参考](#8-配置文件json完整参考)
9. [匹配器（match）详解](#9-匹配器match详解)
10. [动作（action）详解](#10-动作action详解)
11. [转换器（transform）详解](#11-转换器transform详解)
12. [HTTPS / TLS 配置](#12-https--tls-配置)
13. [TUI 交互界面](#13-tui-交互界面)
14. [可观测性与日志](#14-可观测性与日志)
15. [可复用的 WASM 引擎](#15-可复用的-wasm-引擎)
16. [常见问题与排错](#16-常见问题与排错)
17. [示例合集](#17-示例合集)

---

## 1. 项目简介

`helpapi` 是一个用 **Rust** 编写的 **Mock API 服务和 REST / SOAP 客户端**，同时具备 **WASM 发布能力**。它的核心目标是：

- 通过 CLI 或 TUI 主动发送 REST、SOAP 1.1 和 SOAP 1.2 请求；
- 从一份 JSON 规则配置中加载 Mock 规则；
- 启动本地 HTTP / HTTPS 服务器；
- 将传入请求按规则匹配，并二选一：
  - **直接返回本地预设响应**（mock）；
  - **透明转发到上游 API**，并可在转发前后修改请求 / 响应的 Header、Query、Path 和 JSON Body；
- 提供 **Ratatui 终端界面**（TUI），实时查看请求列表、详情与配置状态；
- 将**核心规则匹配、配置校验、转换能力**编译成 WASM 包，供浏览器、Node.js 或其它宿主程序复用。

简单来说：**helpapi = 一个可热重载、可观测、可嵌入的 Mock + 反向代理 + JSON Patch 工具**。

---

## 2. 主要能力与适用场景

### 2.1 主要能力

| 能力 | 说明 |
| --- | --- |
| API 客户端 | 独立发送 REST 或 SOAP 请求，查看状态码、耗时、响应头和正文 |
| 静态 Mock 响应 | 根据 Method / Path / Header / Query / Body 匹配，返回固定 JSON、Text 或 Binary 内容 |
| 动态参数提取 | Path 中支持 `:param` 形式（如 `/users/:id`），可被响应模板引用 |
| 上游转发 | 命中转发规则后，将请求转发到 `upstream`，并执行请求 / 响应转换链 |
| Header / Query 改写 | 改写请求和响应的 Header，以及请求的 Query 参数 |
| JSON Pointer 改写 | 基于 [RFC 6901](https://datatracker.ietf.org/doc/html/rfc6901) 的 JSON Pointer 修改 JSON Body |
| 配置热重载 | 修改 JSON 文件后自动重新加载，无需重启服务（失败时保留旧配置） |
| HTTPS / JKS | 支持使用 JKS（Java KeyStore）证书库启动 HTTPS 服务 |
| Ratatui TUI | 本地调试时可在终端中查看请求列表、详情、过滤、清空、帮助 |
| WASM 复用 | 规则引擎单独打包，可在浏览器或 Node.js 中独立运行（不依赖网络） |

### 2.2 适用场景

- 前端联调时无需等待真实后端接口完成；
- 后端开发时构造可控的边界场景（错误码、超时、空数据、特殊 Header）；
- 编写集成测试时替代外部依赖，避免 “雪花” 测试结果；
- 在浏览器或 Node.js 中复用规则，对静态请求做即时决策；
- 演示、调试 API 路径时记录最近请求与对应决策。

---

## 3. 架构总览

### 3.1 Workspace 目录

```
helpapi/
├── Cargo.toml                      # 工作区根清单
├── crates/
│   ├── mock-core/                  # 纯业务逻辑（无 IO / 网络 / 终端依赖）
│   ├── mock-config/                # 配置模型、解析、校验、JSON Schema
│   ├── mock-http/                  # HTTP 服务器（Axum）+ 上游客户端（Reqwest）+ TLS
│   ├── mock-runtime/               # 生命周期、热重载、事件分发
│   ├── mock-cli/                   # 命令行入口 + Ratatui TUI
│   ├── mock-wasm/                  # WASM 绑定（供浏览器 / Node.js 使用）
│   └── mock-integration-tests/     # 集成测试
├── examples/                       # 可直接拿来跑的示例配置
├── helpapi.md                      # 中文实施文档（架构、设计决策来源）
├── CLAUDE.md                       # 给 AI 助手的项目说明
└── user_guide.md                   # 本文件
```

### 3.2 Crate 依赖关系

```
mock-cli → mock-runtime, mock-http, mock-config
mock-runtime → mock-http, mock-config, mock-core
mock-http → mock-core
mock-config → mock-core
mock-wasm → mock-config, mock-core
mock-integration-tests → mock-runtime, mock-http, mock-core
```

**核心约束**：`mock-core` 不依赖任何网络、终端、CLI、WASM 运行时；它只处理纯数据和决策逻辑。

### 3.3 请求处理数据流

```
JSON 配置文件
   ↓ (mock-cli 读取)
mock-config 解析 + 校验
   ↓
mock-runtime 构建 Engine
   ↓
mock-http 监听 HTTP / HTTPS
   ↓
进入请求 → 转 RequestData → mock-core.decide
   ├── Decision::Mock       → 直接构造响应返回
   ├── Decision::Forward    → 上游请求 + request_transforms
                              → 上游响应 + response_transforms
                              → 返回给客户端
   └── Decision::Reject      → 返回错误响应
```

---

## 4. 快速上手

> 假设你已经克隆了仓库并进入根目录。

### 4.1 准备环境

- Rust 工具链 **1.85+**（推荐使用 `rustup`）；
- Linux / macOS / Windows 均可；
- WASM 构建额外需要 [`wasm-pack`](https://rustwasm.github.io/wasm-pack/)。

```bash
# 安装 Rust（如果还没有）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 安装 wasm-pack（可选，仅在编译 WASM 时需要）
curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh
```

### 4.2 用发布模式构建 CLI

```bash
cargo build --release
```

构建产物位于 `target/release/mock-api`（Windows 下为 `mock-api.exe`）。

### 4.3 启动一个内置示例

```bash
./target/release/mock-api run --config examples/basic.json
```

启动后默认监听 `127.0.0.1:8080`。可用以下命令查询用户。

```bash
curl -i http://127.0.0.1:8080/users/1
```

该路由返回本地用户 Alice 的 JSON。测试代理时请另行启动 `examples/proxy.json`，再访问 `http://127.0.0.1:8081/posts/1`。

### 4.4 用 TUI 模式查看请求

```bash
./target/release/mock-api run --config examples/basic.json --mode tui
```

终端会进入 Ratatui 界面，实时显示请求列表、详情和快捷键提示。

### 4.5 验证 JSON 配置

```bash
./target/release/mock-api validate --config examples/transforms.json
```

合法时输出 `Config is valid`，否则打印结构化错误（含 JSON 路径）。

---

## 5. 编译与构建

### 5.1 常用构建命令

```bash
# 仅 CLI（debug，速度最快）
cargo build -p mock-cli

# 整个工作区（release）
cargo build --workspace --release

# 运行全部单元测试 + 集成测试
cargo test --workspace --all-features

# 格式化（CI 必跑）
cargo fmt --all --check

# Lint（CI 必跑，零警告策略）
cargo clippy --workspace --all-targets --all-features -- -D warnings

# 生成文档
cargo doc --workspace --no-deps

# 依赖审计（需要 cargo-deny）
cargo deny check
```

### 5.2 CI 等价脚本

仓库内置 CI 等价命令：

```bash
cargo fmt --all --check \
  && cargo clippy --workspace --all-targets --all-features -- -D warnings \
  && cargo test --workspace --all-features \
  && cargo doc --workspace --no-deps \
  && cargo deny check
```

### 5.3 仅构建某个 crate

```bash
cargo build -p mock-core        # 纯核心
cargo build -p mock-wasm --target wasm32-unknown-unknown
cargo build -p mock-http        # 含 HTTP 服务
```

### 5.4 WASM 构建

```bash
# 通用：wasm-pack bundler 产物，适合 webpack / vite / rollup 等打包工具
wasm-pack build crates/mock-wasm --target bundler

# Node.js 专用
wasm-pack build crates/mock-wasm --target nodejs

# 直接通过 <script type="module"> 在浏览器使用
wasm-pack build crates/mock-wasm --target web
```

构建产物默认输出到 `crates/mock-wasm/pkg/`，包含：

- `mock_wasm_bg.wasm`
- `mock_wasm.js` / `.d.ts`
- `mock_wasm_bg.js`（仅 bundler 模式）

### 5.5 交叉编译（可选）

```bash
# Linux x86_64
cargo build --release --target x86_64-unknown-linux-musl

# macOS（需在 macOS 上执行）
cargo build --release --target aarch64-apple-darwin

# Windows（需在 Windows 上执行）
cargo build --release --target x86_64-pc-windows-msvc
```

---

## 6. 调试与测试

### 6.1 运行单元测试

```bash
cargo test -p mock-core            # 核心引擎
cargo test -p mock-config          # 配置解析 / 校验
cargo test -p mock-http            # HTTP 集成测试
cargo test -p mock-runtime         # 运行时
cargo test -p mock-cli             # CLI 行为
cargo test -p mock-wasm            # WASM 绑定（host 测试）
cargo test --workspace             # 一次性全部
```

### 6.2 WASM 测试

```bash
wasm-pack test --node crates/mock-wasm
wasm-pack build crates/mock-wasm --target nodejs
node crates/mock-wasm/smoke.cjs
```

### 6.3 调试日志

`run` 子命令支持 `--log-format pretty|json`，并默认读取环境变量 `RUST_LOG`：

```bash
# 调试级别日志，结构化 JSON 输出
RUST_LOG=mock_api=debug,tower_http=info \
  ./target/release/mock-api run --config examples/basic.json --log-format json
```

可用日志等级：`trace, debug, info, warn, error`。

### 6.4 调试请求转换

当某个 mock 不生效或转换结果不符合预期时，按以下顺序排查：

1. **运行 `validate`**：先确认配置语法与语义正确；
   ```bash
   ./target/release/mock-api validate --config examples/your.json
   ```
2. **运行 `print-effective-config`**：查看 “经过默认值填充后” 的最终配置，确认你的字段被正确解析；
   ```bash
   ./target/release/mock-api print-effective-config --config examples/your.json
   ```
3. **打开 debug 日志**：观察匹配器是否命中、转换是否执行；
4. **启用 TUI**：在 `--mode tui` 下观察每条请求命中的规则 ID、是否报错、最终状态码；
5. **调整 `priority`**：当多条规则可能同时命中时，使用更高的 `priority` 强制优先；
6. **路径参数**：注意 `:param` 提取的键名为 param 名（如 `:id` → `path_params.id`）。

### 6.5 调试 WASM

- 在 Node.js 中打印 JSON 结果：`console.log(JSON.parse(engine.decide(reqJson)))`；
- 错误对象通常是 `Error("Config error: ...") / Compile error: ...")`，从消息前缀即可定位；
- 浏览器中可在 DevTools 控制台检查导入的 WASM 模块是否成功（`init()` 是否 resolve）。

---

## 7. CLI 命令详解

CLI 入口为 `mock-api`（见 `crates/mock-cli/src/main.rs`）。

### 7.1 全局说明

```bash
mock-api --help
mock-api <SUBCOMMAND> --help
```

支持的子命令：

| 子命令 | 作用 |
| --- | --- |
| `send` | 发送单个 REST / SOAP 请求，或用 `-c` 执行 JSON 计划。两种方式均支持 `--tui` |
| `run` | 启动服务（前台运行，监听 `Ctrl+C`） |
| `validate` | 仅校验 JSON 配置，不启动服务 |
| `schema` | 生成 JSON Schema（用于编辑器自动补全） |
| `print-effective-config` | 打印应用默认值后的最终配置 |
| `version` | 打印版本号 |

### 7.2 `run`

```bash
mock-api run --config <PATH> [--log-format pretty|json] [--mode standard|tui]
```

| 参数 | 是否必填 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `--config, -c` | 是 | — | JSON 配置文件路径 |
| `--log-format` | 否 | `pretty` | `pretty` 人类可读；`json` 行式 JSON |
| `--mode` | 否 | `standard` | `standard` 前台输出日志；`tui` 进入 Ratatui 终端界面 |

行为：

- 解析并校验配置；
- 启动 HTTP / HTTPS 服务；
- 监听配置文件变更，保存即热重载（失败保留旧配置）；
- 收到 `Ctrl+C` 后优雅关闭。

### 7.3 `validate`

```bash
mock-api validate --config <PATH>
```

- 成功：打印 `Config is valid`，退出码 `0`；
- 失败：打印 `Config is invalid: <错误信息>`，退出码 `1`。

### 7.4 `schema`

```bash
mock-api schema --output <PATH>   # 写入文件
mock-api schema                    # 输出到 stdout
```

输出与 `mock-config` 一致的 JSON Schema，可用于编辑器扩展（如 VSCode 的 JSON Schema 引用）或 CI 中配置合规校验。

### 7.5 `print-effective-config`

```bash
mock-api print-effective-config --config <PATH>
```

读取配置 → 应用默认值 → 以格式化 JSON 输出。常用于调试 “为什么我的字段没生效”。

### 7.6 `version`

```bash
mock-api version
```

打印 `mock-api version <CARGO_PKG_VERSION>`。

---

### 7.7 `send`

本节介绍单次请求。需要定时、连续发送或根据响应执行下一步时，请看 [7.8 发送计划](#78-发送计划)。

`send` 直接访问 HTTP 或 HTTPS 地址，不需要 Mock 配置，也不会自动匹配本地规则。要测试本地规则，请将 URL 指向运行中的 Mock 服务。示例从仓库根目录执行，假设 `mock-api` 已加入 PATH。也可替换为 `./target/release/mock-api`。

#### REST

先在一个终端运行 `mock-api run -c examples/basic.json`，在另一个终端执行以下命令。

```bash
mock-api send 'http://127.0.0.1:8080/users/1?lang=zh&view=full'
mock-api send http://127.0.0.1:8080/users -X POST -H 'Accept: application/json' -H 'X-Client: helpapi' -d '{"name":"Alice"}'
mock-api send --tui http://127.0.0.1:8080/users/1
```

第二条命令返回示例配置中的固定 HTTP 201 响应。引号可防止 shell 把 URL 中的 `&` 解释成后台运行符。

| 参数 | 含义 |
| --- | --- |
| `URL` | HTTP(S) 完整地址，可含查询字符串。仅 `--tui` 允许先留空 |
| `-X, --method` | REST 默认 GET。发送正文也不会自动切换到 POST，可显式设置 POST、PUT、PATCH、DELETE 等 |
| `-H, --header` | 每次传入一条 `名称: 值`，可重复使用。请求长度和传输编码由客户端管理 |
| `-d, --body` | 内联请求正文，与 `--body-file` 互斥 |
| `--body-file` | 从当前工作目录的相对路径或绝对路径读取文件，按原始字节发送 |
| `--soap 1.1` 或 `--soap 1.2` | 使用指定 SOAP 版本，方法固定为 POST |
| `--action` | SOAP 操作 URI，无需在值中添加双引号 |
| `--timeout-ms` | 正整数，默认 10000，包含读取 HTTP 响应的时间 |
| `--tui` | 预填编辑器。打开时不发送，按 F5 后发送 |

REST 正文可自动识别 JSON、UTF-8 文本或二进制。发送 XML、表单等内容时可用 `-H 'Content-Type: application/xml'` 等显式指定类型。

#### SOAP

启动 `mock-api run -c examples/soap.json`，再在另一终端分别测试两个版本。

```bash
mock-api send http://127.0.0.1:8082/soap --soap 1.1 --action urn:helpapi:Greet --body-file examples/soap11.xml
mock-api send http://127.0.0.1:8082/soap --soap 1.2 --action urn:helpapi:Greet --body-file examples/soap12.xml
```

两个示例都会收到包含 `Hello Alice` 的 XML。示例服务根据请求头选择固定响应。客户端发送完整 UTF-8 Envelope，不解析 WSDL、不生成 XML，也不校验命名空间。请使用对应版本的 Envelope。

- SOAP 1.1 使用 `text/xml; charset=utf-8` 和带双引号的 `SOAPAction` 请求头。省略操作时发送 `SOAPAction: ""`。
- SOAP 1.2 使用 `application/soap+xml; charset=utf-8`，提供操作时在 Content-Type 中追加 `action="…"`。
- 两个版本均自动设置协议头。不要另外用 `-H` 指定 Content-Type 或 SOAPAction。

#### 输出与限制

正文原始字节写到标准输出，可以用 `> response.xml` 保存。状态码、耗时、字节数和脱敏后的响应头写到标准错误。HTTP 4xx、5xx 和发送失败返回退出码 1。HTTP 错误正文会保留，方便检查 SOAP Fault。参数解析错误返回 2。

客户端验证 HTTPS 证书，不自动跟随重定向。每次请求和响应的正文各限 8 MiB，独立于 Mock 服务的 `defaults`。URL 不允许内嵌用户名或密码。命令行参数可能留在 shell 历史中，建议在 TUI 里输入敏感请求头。URL、请求正文和响应正文不自动脱敏。

---

### 7.8 发送计划

使用 `mock-api send -c PATH` 加载发送计划。发送计划使用独立的 [JSON Schema](schemas/send.schema.json)。`run -c`、`validate -c` 和 `schema` 仍用于第 8 节的 Mock 服务配置。发送计划只在启动时加载一次，执行过程中请保持程序运行。

#### 快速试用

在仓库根目录打开两个终端。第一个终端启动本地服务。

```bash
mock-api run -c examples/basic.json
```

第二个终端可以依次校验、执行和查看结果。

```bash
mock-api send --config examples/send/chain.json --check
mock-api send -c examples/send/chain.json > results.jsonl
mock-api send -c examples/send/chain.json --tui
mock-api send --schema > send.schema.json
```

- `--check` 会离线检查整个计划，读取引用的正文文件并校验请求格式、步骤顺序和变量引用。不会连接目标、等待定时器或发送请求。实际响应里有没有指定字段，要等执行时才能判断。
- `--tui` 打开计划监视器，按 F5 才开始。`--check` 与 `--tui` 不能同时使用。
- `--schema` 向标准输出写入 Draft 7 JSON Schema。编辑器也可以使用示例中的 `$schema` 相对路径。客户端不会下载 Schema。
- 使用 `-c` 时将 URL、请求头、正文、超时等写在文件中，不能混入单次请求参数。请只运行可信配置，计划可以读取本地文件并把内容发送到指定地址。

#### 示例：收到响应后再发送下一条请求

下面的计划与 [chain.json](examples/send/chain.json) 一样，延时 500 毫秒后开始。`request_1` 收到完整响应并提取数据后，`request_2` 才开始。两条请求构成一轮，共执行两轮，中间等待一秒。

```json
{
  "version": 1,
  "delay_ms": 500,
  "repeat": 2,
  "interval_ms": 1000,
  "requests": [
    {
      "id": "request_1",
      "url": "http://127.0.0.1:8080/users/1",
      "capture": { "user_id": "/id", "name": "/name" }
    },
    {
      "id": "request_2",
      "method": "POST",
      "url": "http://127.0.0.1:8080/users?source={{user_id}}",
      "headers": { "X-Source-User": "{{user_id}}" },
      "json_body": { "name": "{{name}}" },
      "expect_status": 201
    }
  ]
}
```

使用默认示例时，第一条请求返回 Alice，第二条实际发送到 `/users?source=1`，正文为 `{"name":"Alice"}`。预期四次响应的状态码依次为 200、201、200、201。只需要先后执行时，按顺序列出请求即可，`capture` 和变量都可以省略。

#### 常用时间设置

下表中的字段放在计划顶层，与 `requests` 同级。所有毫秒数均为整数。

| 场景 | 设置 |
| --- | --- |
| 立即发送一轮 | 只写 `version` 和 `requests` |
| 连续发送 10 轮 | `"repeat": 10` |
| 5 秒后发一轮 | `"delay_ms": 5000` |
| 5 秒后连续发 10 轮，每轮结束后等 1 秒 | `"delay_ms": 5000, "repeat": 10, "interval_ms": 1000` |
| 持续轮询，直到手动停止或遇到停止条件 | `"repeat": "forever", "interval_ms": 1000` |
| 在指定时刻发一轮 | `"start_at": "2030-01-01T09:00:00+08:00"` |
| 指定时刻开始，每分钟启动一次，共 60 轮 | `"start_at": "2030-01-01T01:00:00Z", "period_ms": 60000, "repeat": 60` |
| A 完成后等 2 秒再发 B | 在 B 的请求对象里写 `"delay_ms": 2000` |
| 每轮按 A、A、A、B 顺序执行 | 在 A 的请求对象里写 `"repeat": 3` |

**固定周期与完成后等待**。例如一轮执行用了 7 秒，`interval_ms: 5000` 会让下一轮在第 12 秒开始。`period_ms: 5000` 会跳过第 5 秒的时点，在第 10 秒开始。跳过的时点不计入已执行轮数。所有请求串行，不会为了追赶时间并发补发。实际启动时间会受系统调度影响。

#### 顶层字段

| 字段 | 说明 |
| --- | --- |
| `version` | 必填，整数 1 |
| `requests` | 必填，非空数组。按声明顺序执行，REST 与 SOAP 可以混用 |
| `$schema` | 可选，供编辑器引用的 Schema 地址 |
| `start_at` | RFC 3339 时间，必须含 `Z` 或 UTC 偏移。省略或时间已过时立即开始。TUI 从按下 F5 起计算 |
| `delay_ms` | 在上述开始时刻后额外等待一次，默认 0 |
| `repeat` | 正整数或 `"forever"`，默认 1。指定总轮数，包含首轮 |
| `interval_ms` | 上轮完成至下一轮开始的等待时间，默认 0。最后一轮结束直接退出 |
| `period_ms` | 正整数，以首轮计划开始时间为基准的固定周期。与 `interval_ms` 互斥 |
| `timeout_ms` | 每次 HTTP 请求的超时，默认 10000，可由请求单独覆盖 |
| `on_error` | 默认 `"stop"`，请求最终失败后停止整个计划。`"continue"` 继续下一次或下一步，适合独立轮询 |

#### `requests[]` 字段

| 字段 | 说明 |
| --- | --- |
| `id` | 必填，全计划唯一。使用英文字母、数字、下划线或连字符 |
| `url` | 必填，固定 HTTP(S) 主机的完整 URL。路径和查询值可含变量 |
| `method` | 默认 GET。SOAP 默认且仅支持 POST |
| `headers` | 对象，键为请求头名，值为字符串，例如 `{"Accept":"application/json"}` |
| `json_body` | REST JSON 正文，字符串值支持变量。需要发送 JSON 字面量 null 时使用 `"body":"null"` |
| `body` | 内联文本、XML 等，支持变量。与 `json_body`、`body_file` 三选一，也可都省略 |
| `body_file` | 正文文件，按原始字节发送。相对路径以**配置文件所在目录**为基准，加载时读取，不替换变量 |
| `soap`、`action` | 版本字符串 `"1.1"` 或 `"1.2"` 和可选操作 URI。需要在 `body` 或 `body_file` 中提供完整 UTF-8 XML，协议头自动设置 |
| `timeout_ms` | 单次请求超时，正整数。每次重试单独计时 |
| `delay_ms` | 每轮进入此步骤时等待一次，默认 0 |
| `repeat` | 此步骤在一轮内执行的总次数，正整数，默认 1 |
| `interval_ms` | 步骤内相邻两次执行之间的等待时间，默认 0 |
| `expect_status` | 期望的单个 HTTP 状态码，100 到 599。省略时以 2xx 为成功 |
| `retries`、`retry_delay_ms` | 额外重试次数及重试前等待时间，均默认 0。请求发送失败或状态码不符合预期时适用 |
| `capture` | 从成功响应提取变量的对象，键为变量名，值为 JSON Pointer |

**变量作用域**。`capture` 可以提取字符串、数字和布尔值，例如 `{"token":"/data/token","id":"/items/0/id"}`。用 `{{token}}` 等占位符在后续请求中引用，名称与步骤 ID 使用相同字符集，变量名不可重复定义。变量每轮清空，重复步骤只保留最后一次的提取结果。URL 中的替换值会百分号编码，JSON 字符串会正确转义，数字与布尔值以文本形式插入。普通 `body` 直接插入文本，XML 特殊字符需自行处理。响应缺少字段、值为 null 或非标量时，步骤失败且不重试。继续执行时，依赖缺失变量的请求会记录失败并跳过发送，避免使用旧数据。

**失败与重试**。设置 `"retries": 2` 最多尝试三次。一次重试成功后，该次请求按成功计。超时并不代表服务端没有执行操作，创建订单等有副作用的请求应谨慎重试。计划不自动跟随重定向，也不自动传递 Cookie。

#### 结果、退出和监视

CLI 每次尝试向标准输出写一行 JSON，适合保存为 `.jsonl`。字段包括轮次 `round`、请求 `id`、步骤内序号 `index`、尝试序号 `attempt`，三个序号均从 1 开始。`ok` 和 `error` 表示结果。有响应时还包含 `status`、`elapsed_ms`、脱敏的 `headers` 和 UTF-8 文本 `body`，非 UTF-8 正文改用 `body_base64`。等待提示和执行汇总写到标准错误。请妥善保管结果文件，响应正文可能含有令牌。

- CLI 所有请求最终成功返回 0。配置或请求最终失败返回 1，即使 `on_error` 允许继续。按 Ctrl+C 取消返回 130。
- 计划 TUI 按 F5 启动或重新执行，F6 停止本次执行，PgUp / PgDn 查看最近 100 次尝试，Esc 或 q 退出。响应区预览最近一次正文的前 4 KiB。停止只取消本地等待和后续发送，已经发送的请求可能仍在服务端执行。
- 计划 JSON 文件、每个请求正文和每个响应正文各限 8 MiB。无限执行时建议设置间隔，避免连续占用目标服务及磁盘。

更多可运行示例见 [固定周期轮询](examples/send/poll.json) 和 [SOAP 顺序发送](examples/send/soap.json)。前者配合 `examples/basic.json`，后者配合 `examples/soap.json`。例如在另一个终端启动 SOAP 服务后，运行 `mock-api send -c examples/send/soap.json`，会按 1.1、1.1、1.2 的顺序发送三次。

---

## 8. 配置文件（JSON）完整参考

> 顶级结构定义见 `crates/mock-config/src/models.rs`。
> 语义校验规则见 `crates/mock-config/src/validate.rs`。

### 8.1 顶层结构

```json
{
  "version": 1,
  "server": { ... },
  "defaults": { ... },
  "routes": [ ... ],
  "unmatched": { ... } // 可选
}
```

| 字段 | 类型 | 必填 | 作用 |
| --- | --- | --- | --- |
| `version` | u32 | 是 | 配置格式版本，当前必须为 `1` |
| `server` | object | 是 | 监听地址 / 端口 / TLS |
| `defaults` | object | 否 | 全局默认值（超时、Body 大小） |
| `routes` | array | 是 | 路由规则列表（可为空数组） |
| `unmatched` | object | 否 | 未匹配时的兜底动作 |

### 8.2 `server`

```json
{
  "host": "127.0.0.1",
  "port": 8080,
  "keystore_file": "examples/test-keystore.jks",
  "keystore_password": "changeit",
  "key_password": "changeit"
}
```

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `host` | string | 否 | 默认 `127.0.0.1` |
| `port` | u16 | 否 | 默认 `8080` |
| `keystore_file` | string | 否 | 启用 HTTPS：JKS 证书库路径；存在时启用 TLS |
| `keystore_password` | string | 当设置了 `keystore_file` 时必填 | JKS 完整性密码（明文） |
| `key_password` | string | 否 | 私钥密码；缺省回退到 `keystore_password` |

> 默认值：监听 `127.0.0.1`，端口 `8080`；不启用 TLS。

### 8.3 `defaults`

```json
{
  "upstream_timeout_ms": 10000,
  "max_body_bytes": 1048576
}
```

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `upstream_timeout_ms` | u64 | `10000` | 上游请求超时（毫秒） |
| `max_body_bytes` | usize | `1048576` (1 MiB) | 请求 / 响应 Body 最大字节数；超出返回 `413 Payload Too Large` |

省略 `defaults` 或其中任一字段会填入默认值。上游响应在读取及转换后分别检查大小，本地响应在模板渲染后检查。热重载会更新规则、超时和大小限制。监听地址、端口或 TLS 配置发生变化时，程序先准备新服务，失败则保留旧服务。已开始的请求沿用原配置。

### 8.4 `routes[]`

每条路由形如：

```json
{
  "id": "get-user",
  "priority": 100,
  "match_rule": { "method": "GET", "path": "/users/:id" },
  "action": { "type": "mock", "response": { ... } }
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `id` | string | 必须非空且全局唯一，保留名称 `__unmatched__` 供兜底使用 |
| `priority` | i32 | 越大越先匹配；相同 `priority` 时按声明顺序；建议保持非负 |
| `match_rule` | object | 空匹配条件会产生警告并匹配全部请求 |
| `action` | object | 命中后执行的动作；详见 [第 10 节](#10-动作action详解) |

### 8.5 `action`

#### 8.5.1 `mock`

```json
{
  "type": "mock",
  "response": {
    "status": 200,
    "headers": { "Content-Type": "application/json" },
    "json_body": { "id": 1, "name": "Alice" },
    "text_body": null,
    "delay_ms": null
  }
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `status` | u16 | HTTP 状态码 |
| `headers` | object | 响应 Header（键名大小写不敏感） |
| `json_body` | JSON | JSON 响应体 |
| `binary_body` | array/string | 字节数组或标准 Base64，例如 `[0,255]` 或 `"AP8="` |
| `text_body` | string/null | 纯文本响应体 |
| `delay_ms` | u64/null | 发送前的延迟毫秒数（用于模拟慢响应） |

响应体三选一。1xx、204、205、304 可以省略响应体。文本、JSON 字符串值及响应头值支持 `{{path.id}}`。例如 `/users/:id` 匹配 `/users/42` 后会将 `"user-{{path.id}}"` 渲染为 `"user-42"`。

#### 8.5.2 `forward`

```json
{
  "type": "forward",
  "upstream": "https://api.example.com",
  "request_transforms": [ ... ],
  "response_transforms": [ ... ]
}
```

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `upstream` | string | 是 | 上游基础 URL；必须以 `http://` 或 `https://` 开头，且包含 host |
| `request_transforms` | array | 否 | 转发前的请求转换链，按数组顺序依次执行 |
| `response_transforms` | array | 否 | 上游响应返回后的转换链 |

请求路径追加到上游基础路径。转发计划已包含转换后的 Header、Query 和 Body。普通路由和兜底使用相同的请求及响应转换流程。

> 注意：转发时 `host / content-length / connection` 等 hop-by-hop Header 会被重算或剥离，避免上游出现歧义。

### 8.6 `unmatched`

兜底配置——当所有 `routes` 都没有匹配时使用。

```json
{
  "action": {
    "type": "mock",
    "response": {
      "status": 404,
      "headers": { "Content-Type": "application/json" },
      "json_body": { "error": "Not Found" }
    }
  }
}
```

也可设为 `forward`（全局 fallback upstream），但需要谨慎使用以免被误用为开放代理。

### 8.7 校验错误代码

| 代码 | 严重度 | 说明 | 建议修复 |
| --- | --- | --- | --- |
| `INVALID_VERSION` | Error | `version` 不为 `1` | 改为 `1` |
| `TLS_PASSWORD_WITHOUT_KEYSTORE` | Error | 设置了 TLS 密码但未设置 `keystore_file` | 添加 `keystore_file` 或移除 TLS 密码 |
| `MISSING_KEYSTORE_PASSWORD` | Error | 设置了 `keystore_file` 但未提供 `keystore_password` | 提供 `keystore_password` |
| `DUPLICATE_ROUTE_ID` | Error | `routes[].id` 重复 | 给每条规则一个唯一 ID |
| `NEGATIVE_PRIORITY` | Warning | `priority < 0` | 改成非负值 |
| `INVALID_UPSTREAM_URL` | Error | `upstream` 不是合法 URL | 用 `http://` 或 `https://` 开头 |
| `INVALID_JSON_POINTER` | Error | JSON Pointer 格式错误 | 按 RFC 6901 编写（必须以 `/` 开头） |
| `EMPTY_MATCH_RULE` | Warning | 没有任何匹配条件 | 至少添加 `method` 或 `path` |
| `INVALID_ROUTE_ID` | Error | ID 为空或保留名称 | 更换 ID |
| `INVALID_RESPONSE_BODY` | Error | 响应体缺失或冲突 | 选择一种响应体 |
| `INVALID_STATUS` | Error | 状态码超出范围 | 使用 100–599 |
| `INVALID_TRANSFORM` | Error | 转换位置不适用 | Query 仅用于请求，状态码仅用于响应 |

---

## 9. 匹配器（match）详解

每条规则的 `match_rule` 是一个对象，包含以下可选字段，**至少需要一个**：

```json
{
  "method": "GET",
  "path": "/users/:id",
  "headers": { "X-Env": "dev" },
  "query": { "lang": "zh" },
  "body": { "json": { "type": "premium" } }
}
```

| 字段 | 类型 | 匹配规则 |
| --- | --- | --- |
| `method` | string | 精确匹配，大小写不敏感 |
| `path` | string | 路径模式，支持 `:param` 段、`*` 后缀通配 |
| `headers` | object | 所有出现的键值必须相等（大小写不敏感） |
| `query` | object | 所有出现的键值必须相等 |
| `body` | object | Body 匹配：`{ "json": {...} }` / `{ "text": "..." }` / `{ "binary": "..." }` |

Body 按类型及内容精确匹配。JSON 以解析后的值比较，文本以字符串比较，二进制以字节比较。对于可解码为文本的二进制请求请发送 `Content-Type: application/octet-stream`。要将数字等 JSON 字面值作为普通文本匹配，请使用 `text/plain`。

### 9.1 Path 模式语法

- 字面量段：`/users` 只匹配 `/users`；
- 参数段：`/users/:id` 匹配 `/users/42`，并把 `id=42` 写入 `path_params`；
- 多参数：`/users/:user_id/posts/:post_id`；
- 后缀通配：`/static/*` 匹配 `/static/` 后任意路径；
- 根路径：`/` 匹配 `/`。

### 9.2 评分机制（仅在 WASM / mock-core 内部使用）

- 每个字面段 +10；
- 每个参数段 +15；
- 包含至少一个参数段 +20 特异性加成；
- 通配段不加分。

**优先级仍然由规则的 `priority` 字段决定**——评分仅在决策解释中可见。

### 9.3 多条件组合

所有给出的条件必须**全部成立**才算匹配（AND 语义）。例如：

```json
{
  "method": "POST",
  "path": "/users/:id",
  "headers": { "Authorization": "Bearer xxx" }
}
```

只匹配 POST + 指定路径 + 带正确 Header 的请求。

---

## 10. 动作（action）详解

### 10.1 `mock`

直接返回响应，可附带延迟模拟：

```json
{
  "type": "mock",
  "response": {
    "status": 201,
    "headers": { "Content-Type": "application/json" },
    "json_body": { "id": 4, "created": true },
    "delay_ms": 500
  }
}
```

### 10.2 `forward`

执行转发 + 转换链：

```json
{
  "type": "forward",
  "upstream": "https://api.example.com",
  "request_transforms": [
    { "type": "set_header", "name": "X-Forwarded-By", "value": "helpapi" }
  ],
  "response_transforms": [
    { "type": "set_json_pointer", "path": "/_mock", "value": true }
  ]
}
```

执行流程：

1. 解析客户端请求 → `RequestData`；
2. 按 `request_transforms` 顺序改写；
3. 用 `upstream` 拼装目标 URL，发起 HTTP 请求；
4. 收到上游响应 → 按 `response_transforms` 顺序改写；
5. 返回给客户端。

---

## 11. 转换器（transform）详解

转换器在 `mock-core/src/transform/spec.rs` 中以 snake_case tagged enum 形式定义：

```json
{ "type": "set_header", "name": "X-Foo", "value": "bar" }
```

支持的转换器：

| 类型 | 字段 | 作用 |
| --- | --- | --- |
| `set_header` | `name`, `value` | 添加 / 覆写 Header |
| `remove_header` | `name` | 移除 Header |
| `set_query` | `name`, `value` | 添加 / 覆写 Query 参数 |
| `remove_query` | `name` | 移除 Query 参数 |
| `set_json_pointer` | `path`, `value` | 在 JSON Body 上按 RFC 6901 设置值 |
| `remove_json_pointer` | `path` | 删除 JSON Body 上某路径 |
| `replace_body` | `body` | 整体替换 Body（`{ "json": ... }` / `{ "text": "..." }` / `{ "binary": "..." }` / `{ "empty": null }`） |
| `set_status` | `status` | 仅响应转换可用：改写状态码 |

### 11.1 JSON Pointer 注意事项

- 必须以 `/` 开头；
- 数组下标是数字：`/items/0`；
- 路径中如出现 `/` 或 `~`，需用 `~1` / `~0` 转义；
- 非 JSON Body（如 `text_body`）遇到 `set_json_pointer` / `remove_json_pointer` 会**直接报错**（默认严格模式）。

示例：

```json
{
  "type": "set_json_pointer",
  "path": "/user/profile/name",
  "value": "Alice"
}
```

### 11.2 完整示例：请求与响应转换

```json
{
  "id": "proxy-and-tag",
  "priority": 100,
  "match_rule": { "method": "POST", "path": "/orders" },
  "action": {
    "type": "forward",
    "upstream": "https://api.example.com",
    "request_transforms": [
      { "type": "set_header", "name": "X-Source", "value": "helpapi" },
      { "type": "remove_header", "name": "cookie" },
      { "type": "set_json_pointer", "path": "/source", "value": "local-cli" }
    ],
    "response_transforms": [
      { "type": "set_header", "name": "X-Proxied-By", "value": "helpapi" },
      { "type": "set_status", "status": 200 },
      { "type": "set_json_pointer", "path": "/_mock", "value": true }
    ]
  }
}
```

---

## 12. HTTPS / TLS 配置

helpapi 通过 JKS（Java KeyStore）文件启用 TLS。**密码以明文形式存储于配置文件中**，这是当前的设计选择。

### 12.1 启用步骤

1. 准备 `.jks` 文件（含私钥与证书）；
2. 在 `server` 中设置：
   ```json
   {
     "host": "0.0.0.0",
     "port": 8443,
     "keystore_file": "examples/test-keystore.jks",
     "keystore_password": "changeit",
     "key_password": "changeit"
   }
   ```
3. 启动：
   ```bash
   ./target/release/mock-api run --config examples/https.json
   ```
4. 使用 `curl -k` 跳过证书校验进行本地测试：
   ```bash
   curl -k https://localhost:8443/users/1
   ```

### 12.2 仓库自带示例

`examples/https.json` 与 `examples/test-keystore.jks`（自签名 `*.localhost` / `localhost` 泛域名证书，密码 `changeit`）已随仓库提供，可直接用于功能验证。

### 12.3 安全建议

- 生产环境请使用由受信 CA 签发的证书；
- 不要把含真实密码的配置文件提交到公共仓库；
- 不要把 `keystore_file` 指向能被外部写入的目录；
- 转发时配置项里**不能**携带 TLS 密码的转发（避免被代理泄漏）。

---

## 13. TUI 交互界面

通过 `mock-api run --mode tui` 进入。

### 13.1 布局

TUI 通常由以下面板组成（具体见 `crates/mock-cli/src/tui/widgets/`）：

- **状态栏（Status）**：显示运行状态、监听地址、规则数；
- **请求列表（Requests）**：最近请求的状态、方法、路径、耗时；
- **请求详情（Details）**：命中的规则、Action 类型、上游地址、错误信息；
- **帮助栏（Help）**：快捷键提示。

### 13.2 快捷键

| 按键 | 作用 |
| --- | --- |
| `s` | 打开 REST / SOAP 请求编辑器 |
| `q` | 退出（同时停止服务） |
| `r` | 重新加载配置文件 |
| `c` | 清空请求历史 |
| `j` / `↓` | 向下选择 |
| `k` / `↑` | 向上选择 |
| `/` | 进入过滤输入 |
| `Tab` | 切换面板 |
| `Enter` | 查看详情 |
| `?` | 切换帮助 |

### 13.3 敏感 Header 遮罩

TUI 与日志中默认会遮罩以下 Header：

- `authorization`
- `proxy-authorization`
- `cookie`
- `set-cookie`

TUI 将敏感值显示为 `***MASKED***`。请求日志省略 Header。Body 和 URL 仍可能含有敏感数据。

---

### 13.4 请求编辑器

使用 `mock-api send -c examples/send/chain.json --tui` 可进入[发送计划监视器](#78-发送计划)。

直接运行 `mock-api send --tui`，或在服务 TUI 中按 `s`。服务内第一次打开时会填入监听地址。例如运行 `examples/basic.json` 时，在预填的 URL 后输入 `users/1`，按 F5 即可看到 Alice 的响应。只在目标指向本地服务时，请求才会进入该服务的历史记录。

| 按键 | 操作 |
| --- | --- |
| Tab / Shift+Tab 或 ↓ / ↑ | 切换字段，初始焦点在 URL |
| Mode 字段的 ← / → | 切换 REST、SOAP 1.1、SOAP 1.2，切换时重设请求方法 |
| ← / →、Home / End、Backspace / Delete | 移动光标或编辑文字 |
| Ctrl+U | 清空当前字段 |
| Enter | 在 Headers 和 Body 中换行，其他文本字段切到下一项 |
| F5 或 Ctrl+S | 发送一次。发送期间不会重复提交 |
| PgUp / PgDn | 查看响应的其他行 |
| Esc | 关闭编辑器，有未完成的请求时停止本地等待。服务端可能已经执行了请求 |

Headers 每行填写一条，支持粘贴多行。Body 与 Body file 只能填写一个。响应区显示状态、耗时、大小、响应头及最多 64 KiB 的正文预览。查看完整二进制响应请用 CLI 重定向。服务内关闭编辑器后草稿和上次响应保留在内存中，按 `s` 重新打开，退出程序后清除。

---

## 14. 可观测性与日志

- **请求 ID**：每个请求会生成唯一 ID，可在日志与 TUI 中关联；
- **结构化日志**：`--log-format json` 时输出行式 JSON；
- **环境变量过滤**：`RUST_LOG` 控制等级（默认 `info`）；
- **示例**：
  ```bash
  RUST_LOG=mock_api=debug \
    ./target/release/mock-api run --config examples/basic.json --log-format json
  ```

运行时事件通道提供以下事件类型。标准日志记录请求 ID、规则 ID、状态码和耗时。

- `ServerStarted { address }`
- `ConfigReloaded { rule_count }`
- `ConfigReloadFailed { message }`
- `RequestStarted { request_id, summary }`
- `RequestCompleted { request_id, result }`
- `RequestFailed { request_id, message }`

---

## 15. 可复用的 WASM 引擎

`mock-wasm` 是 helpapi 的“可嵌入版本”。它把 `mock-core` + `mock-config` 暴露为**只依赖字符串 JSON 的 API**，不接触网络、文件、终端。因此：

- 可以在浏览器里直接跑规则校验和请求决策；
- 可以在 Node.js 中复用规则构造测试替身；
- 可以被任何能加载 WASM 的宿主（甚至非 JavaScript 语言）调用。

### 15.1 WASM 的边界

WASM 中**包含**：

- JSON 配置解析与校验；
- 规则编译（`Engine::compile`）；
- 请求决策（`Engine::decide`）；
- 响应转换（`Engine::transform_upstream_response`）；
- 错误结构化输出。

WASM 中**不包含**：

- 文件系统访问；
- TCP / 端口监听；
- 真实 HTTP 客户端（请求由宿主发起后再回到 WASM 做响应转换）；
- 终端 UI；
- OS 信号、定时器。

### 15.2 怎么把 WASM 从项目中分离

WASM crate 是一个**自包含**的子 crate（`crates/mock-wasm/`），依赖关系：

```
mock-wasm
  ├── mock-core
  └── mock-config
```

要从主项目剥离（独立成新仓库 / 包）：

1. 把 `crates/mock-wasm/` 整个目录拷出；
2. 把 `crates/mock-core/` 与 `crates/mock-config/` 一并拷出；
3. 保留根 `Cargo.toml` 中的 workspace 包属性及依赖配置，成员只列出上面三个 crate。检查相对路径。
   ```toml
   [dependencies]
   mock-core = { path = "../mock-core" }
   mock-config = { path = "../mock-config" }
   wasm-bindgen = "0.2"
   ```
4. 添加 `package.json` 与 npm 元数据（参考原 `crates/mock-wasm/package.json`）；
5. 使用 `wasm-pack build` 输出 `pkg/` 目录，作为 npm 包发布。

> 注意：WASM 端不依赖任何网络、文件系统，所以可以独立成单独的 npm 包。

### 15.3 编译为 WASM

```bash
# 安装 wasm-pack（一次性）
curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh

# 三种 target 任选，默认输出目录相同，后一次构建会覆盖前一次
wasm-pack build crates/mock-wasm --target bundler  # 默认，推荐
wasm-pack build crates/mock-wasm --target nodejs
wasm-pack build crates/mock-wasm --target web
```

输出目录：

```
crates/mock-wasm/pkg/
├── mock_wasm_bg.wasm
├── mock_wasm.js
├── mock_wasm.d.ts
└── ...
```

### 15.4 WASM 接口（来自 `crates/mock-wasm/src/lib.rs` 与 `engine.rs`）

所有 API 都通过 `wasm-bindgen` 暴露，输入输出均为 **JSON 字符串**。

#### 15.4.1 `validate_config(configJson: string): string`

校验配置文件。

- 成功：返回 `{"ok": true}`；
- 失败：返回 `{"ok": false, "error": "<消息>"}`。

#### 15.4.2 `WasmMockEngine`

##### `new WasmMockEngine(configJson: string)`

构造引擎：内部完成解析 + 校验 + 编译。失败抛出 `Error`。

##### `engine.decide(requestJson: string): string`

输入一个 `RequestData` 的 JSON，输出一个 `Decision` 的 JSON。

##### `engine.transform_response(contextJson: string, responseJson: string): string`

输入 `MatchedRequestContext` JSON + 上游 `ResponseData` JSON，输出转换后的 `ResponseData` JSON。

### 15.5 数据结构 JSON 形状

#### `RequestData`

```json
{
  "method": "GET",
  "path": "/users/42",
  "query": [["lang", "zh"]],
  "headers": [["authorization", "Bearer xxx"]],
  "body": "empty",
  "path_params": { "id": "42" }
}
```

`body` 取值：

- `"empty"` —— 空 Body；
- `"<纯文本>"` —— 字符串形式，等价于 `text_body`；
- `{"text": "..."}` —— 文本；
- `{"json": { ... }}` —— JSON 值；
- `{"binary": "base64..."}` —— 二进制；
- 二进制也接受字节数组，输出统一使用字节数组。字面文本 empty 请用 `{"text":"empty"}`。

#### `ResponseData`

```json
{
  "status": 200,
  "headers": [["content-type", "application/json"]],
  "body": { "json": { "ok": true } },
  "delay_ms": null,
  "path_params": {}
}
```

#### `Decision`

`Decision` 是带 tag 的枚举，对应三种变体（见 `mock-core/src/decision.rs`）：

```json
{
  "Mock": {
    "response": { ... },
    "metadata": { "route_id": "get-user", "elapsed_us": 0 }
  }
}
```

```json
{
  "Forward": {
    "plan": {
      "url": "https://api.example.com/users/42",
      "method": "GET",
      "headers": [...],
      "body": "empty",
      "timeout_ms": 10000,
      "context": { "route_id": "proxy", "path_params": {}, "matched_rules": [] }
    },
    "metadata": { "route_id": "proxy", "elapsed_us": 0 }
  }
}
```

```json
{
  "Reject": {
    "response": { "status": 404, ... },
    "metadata": { "route_id": "..." }
  }
}
```

#### `MatchedRequestContext`

```json
{
  "route_id": "get-user",
  "path_params": { "id": "42" },
  "matched_rules": ["method: GET", "path: /users/:id"]
}
```

### 15.6 错误对象（来自 `mock-wasm/src/error.rs`）

WASM 错误以 `JsValue` 字符串形式抛出，前缀标明类型：

- `Config error: ...`
- `Compile error: ...`
- `Decision error: ...`
- `Transform error: ...`
- `Serialization error: ...`

宿主可以用 `try/catch` 捕获后展示。

### 15.7 在 Node.js 中使用（完整示例）

```javascript
// 在仓库根目录运行 CommonJS 文件，先用 --target nodejs 构建。
const { WasmMockEngine, validate_config } = require('./crates/mock-wasm/pkg/mock_wasm.js');

const configJson = JSON.stringify({
  version: 1,
  server: { host: '127.0.0.1', port: 8080 },
  defaults: { upstream_timeout_ms: 10000, max_body_bytes: 1048576 },
  routes: [
    {
      id: 'get-user',
      priority: 100,
      match_rule: { method: 'GET', path: '/users/:id' },
      action: {
        type: 'mock',
        response: { status: 200, json_body: { id: 1, name: 'Alice' } },
      },
    },
  ],
});

// 1) 校验配置
const validation = validate_config(configJson);
console.log('validation:', validation);

// 2) 创建引擎
const engine = new WasmMockEngine(configJson);

// 3) 决策
const requestJson = JSON.stringify({
  method: 'GET',
  path: '/users/42',
  query: [],
  headers: [],
  body: 'empty',
});

const decisionJson = engine.decide(requestJson);
console.log('decision:', JSON.parse(decisionJson));

// 4) 仅在返回 Forward 时调用响应转换。这里使用模拟上游数据。
const forward = JSON.parse(decisionJson).Forward;
if (forward) {
  const response = {status: 200, headers: [], body: {json: {hello: 'world'}}};
  console.log(engine.transform_response(JSON.stringify(forward.plan.context), JSON.stringify(response)));
}
engine.free();
```

### 15.8 在浏览器中使用

使用 `--target web` 构建，将 HTML 放在 `crates/mock-wasm/` 下，通过本地 HTTP 服务打开。

```html
<script type="module">
  import init, { WasmMockEngine, validate_config } from './pkg/mock_wasm.js';
  await init();

  const config = `{
    "version": 1,
    "server": { "host": "127.0.0.1", "port": 8080 },
    "defaults": { "upstream_timeout_ms": 10000, "max_body_bytes": 1048576 },
    "routes": []
  }`;

  const ok = JSON.parse(validate_config(config));
  console.log('config ok:', ok);

  const engine = new WasmMockEngine(config);
  const decision = engine.decide(JSON.stringify({
    method: 'GET', path: '/', query: [], headers: [], body: 'empty'
  }));
  console.log('decision:', JSON.parse(decision));
</script>
```

### 15.9 在其他程序中使用

浏览器和 Node.js 使用 wasm-bindgen 生成的 JavaScript 绑定。其他语言可通过 Node.js 子进程调用这些绑定，也可以自行提供兼容的宿主接口。原始 WASM 文件依赖生成的绑定，不能直接按普通 C 函数传入 JSON 字符串。

---

## 16. 常见问题与排错

### 16.1 启动报 “port already in use”

改 `server.port`，或关闭占用端口的进程：

```bash
lsof -i :8080
```

### 16.2 配置文件错误：版本不对

`INVALID_VERSION` 错误，请把 `version` 设为 `1`。

### 16.3 JSON Pointer 报错

`INVALID_JSON_POINTER`：检查是否以 `/` 开头、是否含非法字符。

### 16.4 上游 URL 不合法

`INVALID_UPSTREAM_URL`：必须以 `http://` 或 `https://` 开头。

### 16.5 启用了 TLS 但报 “missing keystore password”

`MISSING_KEYSTORE_PASSWORD`：在 `server` 中同时设置 `keystore_file` 与 `keystore_password`。

### 16.6 转发未生效

- 确认 `match_rule` 至少有一个条件；
- 调整 `priority` 让该规则优先匹配；
- 打开 debug 日志，确认 `RequestCompleted` 中的 `route_id` 是否为你期望的 ID。

### 16.7 WASM 端 “Compile error”

通常是 JSON 不合法或校验失败；先调用 `validate_config` 验证。

### 16.8 TUI 显示异常

- 确认终端支持 ANSI 与 UTF-8；
- 终端窗口至少 80×24；
- Linux/macOS 下大多数终端可用；Windows 推荐使用 Windows Terminal。

---

## 17. 示例合集

仓库内置的示例：

| 文件 | 说明 |
| --- | --- |
| `examples/proxy.json` | 上游代理示例 |
| `examples/soap.json` | SOAP 1.1 / 1.2 本地服务，监听 8082 |
| `examples/soap11.xml`、`examples/soap12.xml` | 对应版本的 SOAP 请求正文 |
| `examples/basic.json` | 本地用户查询和创建 |
| `examples/transforms.json` | 各种 Header / JSON / 延迟 / Body 转换示例 |
| `examples/https.json` | HTTPS + JKS 证书库示例（监听 8443） |

启动示例：

```bash
# 基础
./target/release/mock-api run --config examples/basic.json

# 纯代理
./target/release/mock-api run --config examples/proxy.json

# 转换演示
./target/release/mock-api run --config examples/transforms.json

# HTTPS
./target/release/mock-api run --config examples/https.json
```

---

## 附录 A：CLI 速查

```bash
mock-api send -c <PLAN.json> [--check | --tui]
mock-api send --schema
mock-api send [URL] [-X METHOD] [-H 'NAME: VALUE'] [-d BODY | --body-file PATH] [--soap 1.1|1.2] [--action URI] [--timeout-ms MS] [--tui]
mock-api run --config <PATH> [--log-format pretty|json] [--mode standard|tui]
mock-api validate --config <PATH>
mock-api schema [--output <PATH>]
mock-api print-effective-config --config <PATH>
mock-api version
```

## 附录 B：JSON 配置速查

```json
{
  "version": 1,
  "server": {
    "host": "127.0.0.1",
    "port": 8080,
    "keystore_file": null,
    "keystore_password": null,
    "key_password": null
  },
  "defaults": {
    "upstream_timeout_ms": 10000,
    "max_body_bytes": 1048576
  },
  "routes": [
    {
      "id": "example",
      "priority": 100,
      "match_rule": {
        "method": "GET",
        "path": "/users/:id",
        "headers": { "X-Env": "dev" },
        "query": { "lang": "zh" }
      },
      "action": {
        "type": "mock",
        "response": {
          "status": 200,
          "headers": { "Content-Type": "application/json" },
          "json_body": { "id": 1, "name": "Alice" },
          "delay_ms": 0
        }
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

## 附录 C：WASM 速查

```javascript
import init, { WasmMockEngine, validate_config } from './pkg/mock_wasm.js';

await init();

const ok = JSON.parse(validate_config(configJson));
if (!ok.ok) throw new Error(ok.error);

const engine = new WasmMockEngine(configJson);

const decisionJson = engine.decide(requestJson);
const decision = JSON.parse(decisionJson);

if (decision.Mock) {
  /* 直接使用 decision.Mock.response */
} else if (decision.Forward) {
  /* 宿主发起 upstream 请求，再用 transform_response */
  const transformed = engine.transform_response(
    JSON.stringify(decision.Forward.plan.context),
    JSON.stringify(upstreamResponse),
  );
} else if (decision.Reject) {
  /* 返回 decision.Reject.response */
}
```

---

> 文档结束。如需更新本文档，请保持与 `crates/mock-config/src/models.rs` / `mock-core/src/transform/spec.rs` / `mock-wasm/src/lib.rs` 的最新定义同步。
