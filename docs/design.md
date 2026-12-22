# agy-hud-rs 设计文档

> 状态：已确认（待进入实现）  
> 目标目录：`/Users/k2-l/Downloads/agy-hud-rs`  
> 目标平台：macOS / Linux（现代 Antigravity CLI 1.2.2+ / 1.5.22+）

---

## 1. 需求理解汇总（Understanding Summary）

- **构建目标**：用 Rust 从零编写独立的状态栏 HUD 插件 **`agy-hud-rs`**，完整对齐 `agy-hud` 的全部现代特性。
- **核心功能范围**：
  - 状态栏渲染：模型/推理强度/套餐、Agent 模式（`Plan` / `Accept Edits` / `Auto`）、Orchestrator planner/executor 识别、工作目录、Git 分支（直读 `.git/HEAD`，支持 worktree）、会话标题（环境变量 / `title set` / `title_source`）、Agent 状态、会话费用、上下文进度条、5 小时与周配额进度条及倒计时。
  - 自适应排版：1 / 2 / 3 行布局、窄终端按优先级裁剪、CJK / Emoji / 组合字符终端列宽精确测量（基于 Unicode 字形簇）、Nerd Font 图标与纯文本切换、ANSI 配色。
  - 配额缓存与后台刷新：优先读取 `stdin` 官方 `quota` 字段，结合本地缓存合并规则，按节流与文件锁在后台调用 `agy usage --json`（1.2.2–1.5.21 回退 `agy -p /usage --output-format json`）。
  - 第三行 Token 与速度统计：只读打开 `~/.gemini/antigravity-cli/conversations/<id>.db`（SQLite），解析 input/output 拆分、缓存命中率、TTFT、decode `tok/s` 及 Orchestrator 应答角色。
  - CLI 子命令：`statusline`、`quota refresh [--background]`、`title {set,get,clear,list}`、`doctor [--json]`、`version`。
- **目标平台**：仅 **macOS / Linux**，面向现代 Antigravity CLI（1.2.2+ / 1.5.22+）。
- **独立命名空间**：与原版 `agy-hud` 完全隔离，互不干扰：
  - 配置文件：`~/.config/agy-hud-rs/config.json`（支持 `$XDG_CONFIG_HOME` / `AGY_HUD_RS_CONFIG` 覆盖）
  - 配额缓存：`~/.cache/agy-hud-rs/quota_cache.json`（支持 `$XDG_CACHE_HOME` / `AGY_HUD_RS_QUOTA_CACHE` 覆盖）
  - 自定义标题：`~/.config/agy-hud-rs/titles/`（支持 `$XDG_CONFIG_HOME` / `AGY_HUD_RS_TITLES_DIR` 覆盖）
- **明确不做（Non-Goals）**：
  - 不做 Windows 适配（无 `.cmd` 钩子、8.3 短路径、`taskkill` 逻辑）。
  - 不做已废弃的 CLI ≤ 1.1.x 本地端口扫描（`ps` / `lsof`）与 `language_server` CSRF 探测。
  - 不做原版 `agy-hud` 历史遗留路径迁移（如 pre-0.1.8 scratch 缓存）。

---

## 2. 非功能需求与假设（Non-Functional Requirements & Assumptions）

- **性能**：
  - 单次 `statusline` 渲染（冷启动 + 读配置/缓存 + 输出）目标 **< 15ms**（方案 A 纯同步预计 **2–5ms**）。
  - `stdin` 收到完整顶层 JSON 对象立即解析渲染，不等待 EOF；总等待上限 **1 秒**，避免阻塞或被 `agy` 杀掉。
  - 后台配额刷新不阻塞渲染线程，立即 `spawn` 脱离的子进程后返回。
- **安全与隐私**：
  - 插件自身不发起直连网络请求；配额刷新仅复用用户已登录的 `agy` CLI。
  - 任何输出（含 `doctor`）绝不泄露邮箱、Token、Cookie、CSRF、会话 ID 或完整工作区路径。
  - SQLite 严格只读：存在 `-wal` / `-shm` 时用 `SQLITE_OPEN_READ_ONLY`；会话空闲（无 `-wal` / `-shm`）时用 `immutable=1`，保证零创建、零写入；仅解码 `gen_metadata` 中的统计与模型名，不读消息正文。
  - `settings.json` 校验为常规文件且 ≤ 256 KiB，仅提取合法的 `orchestrator.planner` / `orchestrator.executor`。
  - `first_prompt` / `auto` 标题仅读取 `transcript.jsonl` 前 16 KB；`title set` 保存的文件权限设为 `0600`。
- **可靠性**：
  - 内置 SQLite（`rusqlite` `bundled`），单二进制分发，不依赖宿主机 `libsqlite3` 版本。
  - `statusline` 热路径零 `panic`：任何异常输入（损坏 JSON、缓存缺失、SQLite 锁冲突、字段变更）统一静默降级隐藏对应片段。
  - 递归防护：入口检测到 `AGY_HUD_RS_NESTED=1` 立即返回 `0`。
- **工程与维护**：
  - 项目位于 `/Users/k2-l/Downloads/agy-hud-rs`，标准 Cargo 工程，自带 `plugin.json` 与打包脚本，可直接通过 `agy plugin install` 安装或 `/statusline` 挂载。

---

## 3. 最终设计（Final Design — 方案 A：单 Crate + 极简依赖）

### 3.1 技术选型与依赖

采用**纯同步执行、无异步运行时（不引入 `tokio`）**的单 Crate 架构：

- `serde` + `serde_json`：解析 `stdin` payload、配置、缓存、CLI 设置与 `doctor --json` 输出。
- `rusqlite`（`features = ["bundled"]`）：内置 SQLite，只读打开会话数据库。
- `unicode-width` + `unicode-segmentation`：精确计算 CJK、Emoji 和组合字符终端列宽，按字形簇安全截断。
- `libc`（仅 Unix）：`poll` 非阻塞读取 stdin、`isatty` / `ioctl(TIOCGWINSZ)` 终端宽度检测、`flock` 与进程/文件权限控制。

### 3.2 目录与模块结构

```text
agy-hud-rs/
├── Cargo.toml
├── plugin.json                 # Antigravity 插件清单
├── config.example.json         # 配置示例
├── scripts/package.sh          # 组装 staging 目录并通过 agy plugin validate
├── docs/
│   └── design.md               # 本设计文档
└── src/
    ├── main.rs                 # 极简 CLI 路由（statusline / quota / title / doctor / version）
    ├── lib.rs                  # 暴露核心模块供集成测试复用
    ├── config.rs               # 路径解析（AGY_HUD_RS_* / XDG / ~/.config）与配置合并
    ├── stdin.rs                # poll + 增量 JSON 状态机，收齐对象即返回（1s 超时）
    ├── git.rs                  # 直读 .git/HEAD（支持 worktree），不调用 git 子进程
    ├── title.rs                # 标题优先级（env > title set > transcript/payload）与 CRUD
    ├── quota/
    │   ├── mod.rs              # 5h/周配额合并规则、桶选择（Gemini/第三方）、倒计时
    │   ├── cache.rs            # 配额缓存读写、owner 文件锁（2min 超时接管）、原子 rename 与退避
    │   └── refresh.rs          # 后台 detached 子进程调用 agy usage --json / -p /usage
    ├── tokens.rs               # 只读打开 conversations/<id>.db 解码 gen_metadata、TTFT、tok/s
    ├── orchestrator.rs         # 读取 settings.json（≤256KiB）解析 planner/executor 家族
    ├── render/
    │   ├── mod.rs              # 1/2/3 行布局引擎与窄终端按优先级裁剪
    │   ├── ansi.rs             # 轻量 ANSI 颜色、转义序列剥离与进度条绘制
    │   └── segments.rs         # 各片段格式化（模型、模式、目录、分支、标题、状态、费用、配额、Token）
    └── doctor.rs               # 只读环境诊断 + Nerd Font 图标探测 + --json 输出
```

### 3.3 核心数据流

1. **Stdin 流式读取（`stdin.rs`）**
   - 使用 `poll(fd=0)` + 增量 JSON 括号/字符串/转义状态机，收齐一个完整顶层 JSON 对象即刻结束读取并开始解析。
   - 总超时 1s；输入为空、超时或非法 JSON 时优雅退出不阻塞终端。

2. **配额合并与后台刷新（`quota/`）**
   - **合并规则**：优先读取 `stdin` 官方 `quota` 字段，结合本地 `quota_cache.json` 按模型家族选择 Gemini / 第三方桶。处理 `disabled`、过期窗口、Unix epoch 0 / Go 零值哨兵及 60s `reset_time` 偏差；同窗口取更低剩余比例。
   - **触发与节流**：活跃态 60s / 空闲态 5min / 失败按 60s → 10min 指数退避。
   - **后台刷新**：主进程 `spawn` 脱离的 `agy-hud-rs quota refresh --background`（stdio 重定向至 `/dev/null`，注入 `AGY_HUD_RS_NESTED=1` 与 `AGY_CLI_DISABLE_AUTO_UPDATE=true`）后立即输出 HUD。
   - **锁与写入**：后台子进程使用带 owner 标记且 2 分钟可接管的文件锁防并发；探测 `agy --version`（2s 超时），`>= 1.5.22` 调用 `agy usage --json`，更早版本回退 `agy -p /usage --output-format json`；确认仍持有锁后以“临时文件 + 原子 `rename`”写入缓存。

3. **SQLite Token 与速度解码（`tokens.rs`）**
   - 仅在 `show_tokens` 或 `show_token_speed` 开启时访问 `~/.gemini/antigravity-cli/conversations/<id>.db`。
   - 检测同目录 `-wal` / `-shm`：存在则用 `SQLITE_OPEN_READ_ONLY`；不存在则用 URI `file:<path>?immutable=1` 打开，保证零文件创建、零写入。
   - 仅解码 `gen_metadata` 中的 token 计数、TTFT、decode `tok/s` 与应答模型名，绝不读取消息正文。

4. **自适应排版引擎（`render/`）**
   - 剥离 ANSI 转义序列后按 Unicode 字形簇计算列宽，兼容中英文混排、Emoji 与组合字符。
   - 窄终端裁剪顺序：默认先裁标题 → 费用 → 次要细节；`title_priority: high` 时先裁费用并允许目录/分支/状态让位，标题最短缩至 12 列，永不为标题牺牲 Context 和 Usage。

### 3.4 错误处理、安全防护与测试策略

- **零 `panic` 降级**：配置损坏、缓存缺失、`.git/HEAD` 不存在、SQLite 锁冲突或格式变化均静默降级为默认值或隐藏该片段（仅 `debug: true` 时向 `stderr` 输出诊断）。
- **输入与路径边界**：
  - `settings.json` 校验常规文件且 ≤ 256 KiB，过滤控制字符、路径与邮箱。
  - `transcript.jsonl` 仅读取前 16 KB。
  - `title set` 写入文件权限为 `0600`。
- **测试策略**：
  - **单元测试**：流式 `stdin`（无 EOF / 截断 / 超时）、配额桶选择与合并边界（哨兵时间、60s 偏移、过期回退）、CJK/Emoji 列宽与窄终端裁剪、`.git/HEAD` 与 worktree、Orchestrator 家族匹配、SQLite `gen_metadata` 解码（临时 fixture）。
  - **集成测试**：使用真实 payload 样本验证 `statusline`、`title`、`doctor --json` 端到端输出，并校验冷启动渲染耗时 < 15ms。

### 3.5 构建与插件安装

- `Cargo.toml` release 配置：
  ```toml
  [profile.release]
  lto = true
  codegen-units = 1
  strip = true
  ```
  产出单二进制 `bin/agy-hud-rs`（预计体积 2–4 MB）。
- `scripts/package.sh` 组装干净的 staging 目录（`plugin.json`、`bin/agy-hud-rs`、`config.example.json`、`README.md`），执行 `agy plugin validate` 后即可 `agy plugin install`。
- 启用命令：
  ```text
  /statusline ~/.gemini/config/plugins/agy-hud-rs/bin/agy-hud-rs statusline
  ```

---

## 4. 决策记录（Decision Log）

| 决策项 | 选定方案 | 备选方案 | 选择原因 |
| :--- | :--- | :--- | :--- |
| 功能范围 | 完整对齐 `agy-hud` 现代特性 | 精简 MVP / 极简版 | 一步到位替代原版 |
| 平台范围 | 仅 macOS / Linux | 全平台含 Windows | 省去 `.cmd` / 8.3 路径 / `taskkill` 复杂度 |
| 配置与缓存 | 独立命名空间 `agy-hud-rs` | 复用 `agy-hud` 目录 | 与原版隔离，互不干扰 |
| 配额刷新 | 现代 CLI（stdin + `agy usage --json`） | 复刻 1.1.x `ps`/`lsof` 探测 | 本机已 1.6.2，去掉废弃逻辑和 HTTP 依赖 |
| Rust 架构 | 方案 A：单 Crate + 极简依赖 + 纯同步 | `clap` 方案 B / Workspace 方案 C | 最快冷启动（2–5ms）、最小体积、最贴合短命进程 |
