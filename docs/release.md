# 版本与发布

[工作区清单](../Cargo.toml)持有宿主版本。通过 `cargo xtask release --help` 查看实际发布命令。[发布工作流](../.github/workflows/release.yml)维护构建、签名、验证和发布次序。

准备正式版本时，在根目录 `CHANGELOG.md` 为标签版本填写带日期的章节、`Release` 摘要和面向用户的变更。工作流从该文件生成公开发布说明。

## Windows 安装

[NSIS 安装脚本](../packaging/windows/patina.nsi)提供当前用户安装和卸载。安装器写入当前用户登录启动项。替换程序前使用 `patina.exe --stop` 请求运行中的宿主结束。SQLite 历史与本地备份独立于程序文件。安装和卸载验收应核对录制是否正常启动及资料是否保留。

运行中的旧版若不响应 `--stop`，先用该版本的退出入口结束录制，再运行安装器。

从仓库根目录运行 `cargo xtask release package --help` 查看打包参数。x64 和 ARM64 包由同一源码和版本构建，使用各自的 Windows 目标。需要仓库固定的 Rust 工具链、NSIS 和 Minisign。验收用无签名包隔离安装流程，公开资产使用签名流程。

## 发布前检查

- 用 `cargo xtask check tools` 验证仓库工具。用 `cargo xtask check native` 验证相关 Windows 架构。
- 核对包的目标架构、版本和最终文件字节，并检查工作流的签名验证及公开资产产物。
- 验收手动安装、已运行宿主的安全退出、跨版本的现行数据保留和卸载。使用独立 Windows 环境和测试数据。
- 发布、标签或推送须取得本任务授权。通过本地或 CI 检查不改变授权范围。
