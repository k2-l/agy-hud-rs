# agy-hud-rs

用 Rust 编写的高性能 Antigravity CLI 状态栏 HUD 插件（仅支持 macOS / Linux，面向 Antigravity CLI 1.2.2+ / 1.5.22+）。

## 特性

- **极速冷启动**：纯同步单二进制（无 Node.js / Bun / `tokio`），内置 SQLite（`rusqlite` `bundled`）。
- **流式 `stdin` 读取**：收齐顶层 JSON 对象即刻渲染，不等待 EOF，1 秒硬超时防阻塞。
- **完整现代 HUD**：模型/推理强度/套餐、Agent 模式（`Plan` / `Accept Edits` / `Auto`）、Orchestrator planner/executor 徽章与应答角色、目录、Git 分支（直读 `.git/HEAD`，支持 worktree）、标题、Agent 状态、会话费用、上下文进度条（支持 CLI 1.5.30+ auto-compaction 百分比）、5h / 周配额进度条与倒计时。
- **独立命名空间**：
  - 配置：`~/.config/agy-hud-rs/config.json`（`$XDG_CONFIG_HOME` / `AGY_HUD_RS_CONFIG`）
  - 缓存：`~/.cache/agy-hud-rs/quota_cache.json`（`$XDG_CACHE_HOME` / `AGY_HUD_RS_QUOTA_CACHE`）
  - 标题：`~/.config/agy-hud-rs/titles/`（`$XDG_CONFIG_HOME` / `AGY_HUD_RS_TITLES_DIR`）

## 构建与安装

```sh
./scripts/package.sh
agy plugin install ./dist-stage/agy-hud-rs
```

然后在 Antigravity CLI 中执行：

```text
/statusline ~/.gemini/config/plugins/agy-hud-rs/bin/agy-hud-rs statusline
```

## 常用命令

```sh
agy-hud-rs statusline < payload.json
agy-hud-rs quota refresh
agy-hud-rs title set --id <conversation_id> "任务标题"
agy-hud-rs title get --id <conversation_id>
agy-hud-rs title clear --id <conversation_id>
agy-hud-rs title list
agy-hud-rs doctor [--json]
agy-hud-rs version
```

完整设计见 [docs/design.md](docs/design.md)。
