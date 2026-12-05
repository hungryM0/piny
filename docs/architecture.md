# 系统架构

Piny 使用 Rust 和 SQLite 记录 Windows 活动。常驻宿主提交活动事实。查询、应用管理和本地存储通过同一套领域服务操作数据库。

## 常驻运行

[应用宿主](../apps/patina/src)管理单实例和录制生命周期。直接运行 `patina.exe` 启动常驻录制。运行 `patina.exe --stop` 请求安全结束。在 PowerShell 中按顺序停机和维护时，用 `(Start-Process -FilePath .\patina.exe -ArgumentList '--stop' -Wait -PassThru).ExitCode` 等待命令返回，成功后再操作资料。

[录制器](../crates/activity/src/recording/desktop.rs)按最后成功采样时间结算活动。[追踪引擎](../crates/activity/src/engine/tracking)决定活动区间，协调前台切换、暂停、标题、匿名、空闲和电源状态。发生录制中断时按最后一次有效观察结算。普通心跳和缓存的前台状态不计为成功采样。

会话事实提交后才调度应用名称和图标补全。名称结果绑定原连接池、会话、程序、开始时间和恢复世代。补全只回填仍为空的名称。删除记录后，迟到的补全结果须丢弃。

## Windows 探测

[Windows 适配](../crates/windows-integration/src/lib.rs)提供前台、名称、图标、媒体和音频观察。探测通过[工作进程](../crates/windows-integration/src/windows/native_probe.rs)隔离。宿主通过管道验证协议版本、帧长和序号，用 Windows Job 回收超时进程。旧工作进程及通信线程结束后才可替换进程。

名称和图标探测在 Shell 缓存未命中时使用一次性 Shell 子进程。音频探测负责注册会话通知、按会话实例合并结果，并在通知溢出、设备切换或读取失败后重建会话集合。录制运行快照区分采样和写入进度。工作进程独立记录退出和原生异常。

## 活动与查询

[活动查询](../crates/activity/src/recording/queries.rs)负责今日、历史、趋势与活动图标。[应用管理](../crates/activity/src/recording/app_management.rs)负责应用规则、关联和删除。由库集成提供操作入口。用 `open_database` 打开本机数据库，再将连接池交给对应服务。应用规则变更应通过服务提交。在需要即时切换追踪规则的场景，复用录制器的同步机制。

派生目录提供应用搜索和分页，小时汇总服务统计查询。修订和待重建范围与事实一起在 SQLite 事务中提交。派生状态失效、范围含未聚合记录或活动仍在进行时，按原始事实读取。精确历史和标题样本从同一读取快照取得。

应用关联单独保存成员与主程序的关系。写入时校验原归属和最终关系，拒绝自关联、嵌套和循环。聚合先按原身份与时间范围取出活动，再解析显示归属。删除应用时重新核对确认范围。按时间清理时保留应用配置，只回收失去引用的图标。

匿名记录以独立 UUID 和时间边界入库。具名区间封口与匿名区间开始共用事务。匿名键只表示统计中的匿名活动。按时间清理覆盖匿名区间。快照合并按匿名 UUID 去重。

## 本地数据

[存储服务](../crates/activity/src/recording/storage.rs)负责手动导出、快照备份、恢复和清理。独立程序操作真实资料前先用 `patina.exe --stop` 结束录制。SQLite ZIP 归档的范围、清单和摘要校验由[备份模块](../crates/activity/src/data/backup)维护。恢复先校验归档和候选库，提交使用同一准备副本。合并恢复按各数据域的规则去重。覆盖恢复走数据库切换边界，恢复后重新维护派生状态。

[存储层](../crates/storage/src)持有 SQLite 连接、schema、WAL 和文件迁移。宿主从 `%APPDATA%/Patina` 加载资料。`database-location.json` 保存当前数据库路径及待应用的搬移。数据测试用临时库验证事务、失败恢复和现有记录的保留。

现行 SQLite schema 为 30。启动时只接续通过校验的原生版 schema 29，保留本机具名及原生匿名活动、标题样本、图标和仍在使用的设置。一次写入事务移除导入、网页、专注工具、定时作业和旧界面数据。其他旧数据库格式在写入前被拒绝。恢复入口只接受 `PatinaSQLiteSnapshot-2`。

## 代码落点

| 职责 | 路径 |
| --- | --- |
| Windows 常驻运行 | [apps/patina](../apps/patina) |
| 活动采样、查询、应用管理与本地数据服务 | [crates/activity](../crates/activity) |
| 跨模块共享的领域类型 | [crates/activity-model](../crates/activity-model) |
| SQLite、数据库路径和文件切换 | [crates/storage](../crates/storage) |
| 原生 API 与探测进程 | [crates/windows-integration](../crates/windows-integration) |
| 中文 Markdown 导出 | [markdown_exporter.rs](../crates/activity/src/data/export/markdown_exporter.rs) |
| 状态推送接收端示例 | [examples/remote-status-bridge-worker](../examples/remote-status-bridge-worker) |

远程状态推送从录制状态取得当前快照，使用[协议约定](examples/remote-status-protocol.md)向用户配置的接收端发送。保持 SQLite 活动查询独立于网络。
