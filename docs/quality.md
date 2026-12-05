# 工程质量与修复

追踪事实、用户数据和权限的正确性优先。从真实入口复现问题，跟到负责模块。验证覆盖受影响的消费者和失败路径。性能取舍用同等条件下的测量支撑。代码归属见[系统架构](architecture.md)。

## 验证范围

在仓库根目录运行以下命令。用 [rust-toolchain.toml](../rust-toolchain.toml) 固定的工具链。[Cargo 配置](../.cargo/config.toml)与[检查入口](../xtask/src/check.rs)维护执行事实。

| 改动 | 检查 |
| --- | --- |
| 文档、链接和命令 | `cargo xtask docs check`。涉及工具命令时也从真实入口复核。 |
| 追踪、查询和应用规则 | `cargo test --locked -p patina-activity`。运行与影响面相符的定向测试。 |
| 数据 schema、迁移、文件切换 | `cargo test --locked -p patina-storage`。复核活动库的消费者、失败回滚和原始资料保留。 |
| 跨模块 Windows 行为 | `cargo test --locked --workspace` 与 `cargo xtask check native`。 |
| 仓库工具和发布 | `cargo xtask check tools`。正式发布另按[发布约定](release.md)验收。 |
| Worker 接收端 | 从 [示例目录](../examples/remote-status-bridge-worker)运行 `cargo test --locked`。部署和协议变更检查实际收发。 |

用 `cargo test --locked -p <crate> -- --list` 核对测试名称。核对实际执行数和退出码。编译、零匹配和上一次通过的结果各有明确的证据范围。

## 数据和进程验证

- 录制调整覆盖前台切换、暂停、空闲、电源事件和异常中断的实际边界。区分成功采样、活动落库和状态发布。
- 查询调整保留匿名规则、主程序关联、精确时间裁剪和派生状态失效后的读取。
- 备份与恢复用独立临时库核对快照一致性、摘要、无效归档的拒绝、文件切换回滚与重复合并结果。
- 清理和删除用临时数据核对确认范围、受影响的关系、图标保留和匿名事实。涉及真实资料的不可逆操作须单独获授权。
- 原生探测改动覆盖成功、超时及工作进程回收。资源类验证记录运行阶段、计量指标和实际平台。发布验证按实际 Windows 架构区分结果。

## 评审与依赖

外部 PR 准入和候选校验以 `.github/workflows` 与 `xtask/src/ci` 的实际规则为准。按代码影响判断验证范围。未运行的检查写明原因和残余影响。

`cargo xtask audit` 刷新公告并检查参与构建的锁文件。离线复核可用 `cargo xtask audit --offline`。第三方 GitHub Actions 固定到完整提交 SHA。
