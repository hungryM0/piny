# Piny 协作约定

Piny 是 Windows 常驻活动记录器。用 Rust 实现采样和规则，用 SQLite 保存本地活动。查询、应用管理、手动导出和备份是库能力。用户可以启用远程状态推送。

## 找到负责模块

- `apps/patina` 持有单实例和录制进程生命周期。`crates/windows-integration` 接入 Windows 前台、媒体、音频和原生探测。
- `crates/activity` 持有追踪、应用规则、查询和本地数据操作。`crates/activity-model` 定义共享领域类型。`crates/storage` 持有 SQLite 连接、schema、路径和文件切换。
- 手动导出的 Markdown 文案在 `crates/activity/src/data/export/markdown_exporter.rs`。`xtask` 和 `.github/workflows` 持有检查与发布流程。`packaging/windows` 持有 NSIS 安装器。
- 查阅[产品边界](docs/product.md)、[系统架构](docs/architecture.md)、[工程验证](docs/quality.md)和[发布约定](docs/release.md)。修改远程推送时同步核对[协议](docs/examples/remote-status-protocol.md)和 Worker 示例。

## 改动与验证

先看 `git status`、调用入口及相关测试。保留用户改动。从负责模块修改行为，复用现有接口。校验文件、网络和持久化边界，在写入时保护事务和失败恢复。保护现有具名与匿名活动。用临时库测试清理、恢复和 schema 改动。

从仓库根目录运行 Cargo，使用 `rust-toolchain.toml` 固定的工具链。定向验证可用 `cargo test --locked -p patina-activity`，跨模块改动用 `cargo test --locked --workspace`。Windows 原生检查用 `cargo xtask check native`，仓库工具检查用 `cargo xtask check tools`。文档改动用 `cargo xtask docs check`。以实际运行的检查和退出状态报告证据。

用户可见文案使用简体中文。用 UTF-8 编辑中文文件，相对链接从文档所在目录解析。对外引用上游维护者时用 `Ceceliaee`。保留 Git 历史。没有本任务的明确授权时，禁止提交、推送、发布、修改 GitHub 事项或执行不可逆数据操作。

答复先给结论，再给证据。区分观察、推断和待核实项。
