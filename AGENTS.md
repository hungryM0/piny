# Piny 协作约定

Piny 是 Windows 活动时长统计 exporter。进程在本地采样前台窗口、空闲时长与媒体/音频持续参与信号，在内存中单调累计有效使用时长，并通过 HTTP `/metrics` 暴露 Prometheus 文本格式指标，交由远端 Prometheus 抓取与存储。**本项目不在本地 SQLite 保存任何数据。**

## 模块职责

- `apps/patina`：唯一应用二进制（`patina.exe`）。负责单实例锁、电源/锁屏与 `--stop` 生命周期管理（`src/lifecycle.rs`）、配置加载（`src/config.rs`）及 Prometheus HTTP 服务端（`src/http.rs`）。
- `crates/activity`：采样调度、持续参与判定与内存指标记账（`exporter`、`window_polling`、`sustained_participation`、`runtime_snapshot`）。
- `crates/activity-model`：纯领域规则与契约（`tracking`：可追踪窗口过滤、应用别名归一化、持续参与判定模型）。
- `crates/windows-integration`：Windows 前台窗口、打包应用识别、系统媒体/音频信号与受限原生探测子进程（`native_probe`）。
- `packaging/windows`：Windows 可执行文件资源脚本（供 `apps/patina/build.rs` 嵌入）。
- `xtask` 与 `.github/workflows/verify.yml`：依赖边界校验、格式化/测试/Clippy 检查与安全审计。

## 核心约束

- **禁止本地数据库与 GUI 依赖**：任何工作区 crate 均不得引入 `sqlx`、`libsqlite3-sys`、`rusqlite`、`patina-storage`、`gpui*`、`tauri*` 等依赖（由 `cargo xtask check tools` 强制检查）。
- **配置与运行契约**：配置文件位于 `%APPDATA%\Patina\exporter.json`，仅接受 `listen`（默认 `127.0.0.1:9464`，端口须大于 0）、`idle_timeout_secs`（默认 `900`，范围 `1..=3600`）与 `anonymous_apps`（可执行文件名数组）。配置缺失时回退默认值，不主动写盘。
- **HTTP 与指标契约**：仅响应 `GET`/`HEAD /metrics`（`text/plain; version=0.0.4; charset=utf-8`），暴露 `patina_app_active_seconds_total`、`patina_anonymous_active_seconds_total`、`patina_other_app_active_seconds_total`、`patina_activity_state` 与 `patina_last_successful_sample_timestamp_seconds`。
- **统计与隐私边界**：所有累计时长 counter 必须单调不减；采样中断、锁屏或休眠不得跨间隙补记时长；命中 `anonymous_apps` 的应用身份不得出现在任何指标标签中，窗口标题与本地文件路径不得暴露到指标输出。

## 改动与验证

改动前先查看 `git status`、调用入口和相关测试，保留用户未提交的改动。在仓库根目录使用 `rust-toolchain.toml` 固定的工具链运行 Cargo：

- 采样与记账：`cargo test --locked -p patina-activity`
- 宿主、HTTP 与生命周期：`cargo test --locked -p patina`
- 跨模块全量测试：`cargo test --locked --workspace`
- 依赖边界与工具检查：`cargo xtask check tools`
- 完整格式、测试与静态检查：`cargo xtask check native`

以实际执行的命令和退出状态报告验证证据。

## 协作规范

- 用户可见文案与错误提示使用简体中文，文件统一采用 UTF-8 编码。
- 对外引用上游维护者时使用 `Ceceliaee`。
- 未经明确授权，不执行 `git commit`、`git push`、发布或不可逆操作。
- 答复先给结论，再给证据，明确区分已观察事实、推断与待核实项。
