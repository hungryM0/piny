# 远程状态推送

Piny 可把当前追踪状态发到用户指定的 WebSocket 接收端。活动历史留在本地 SQLite。服务默认关闭。开发接收端时使用[协议参考](remote-status-protocol.md)，部署示例时使用 [Worker 说明](../../examples/remote-status-bridge-worker/README.md)。

## 公开展示与留存

示例用于公开状态展示。上传 Token 保护 `/ws` 的鉴权。读取接口 `/state` 公开且允许跨域。最新快照包含机器标识、应用名称、图标和时间戳。Durable Object 仍保留已断开的机器状态，并按接收时间判断离线。停止推送不会删除此前发送的快照。私有展示须由接收端限制读取。

## 配置与部署

1. 按 [Worker 部署说明](../../examples/remote-status-bridge-worker/README.md) 部署接收端并设置上传 Token。
2. 按[停机步骤](../architecture.md#常驻运行)结束常驻录制。从库调用 `prepare_database_for_startup` 解析 `%APPDATA%/Patina` 的数据库路径，再用 `open_database` 打开数据库。
3. 通过 [Preferences](../../crates/activity/src/recording/preferences.rs) 读取本机设置，更新 `AppPreferences.remote` 中的启用状态、WebSocket 地址和 Token，再保存偏好。公网接收地址使用 `wss://`。
4. 关闭数据库连接，重新启动常驻进程。宿主生成并保存本机标识。停用时用相同入口关闭启用状态并重启。

## 确认连接与快照

从示例的 `/state` 查询本机标识，观察 `lastReceivedAtMs` 是否随新快照更新。状态列表可以包含断开前保留的快照。[响应字段](../../examples/remote-status-bridge-worker/README.md#122-http-路由示例)

缺少连接时检查地址、WebSocket 升级和网络访问。收到连接而未收到快照时，核对鉴权响应 `auth-ok`。比对 Token 时避免记录其内容。只有离线状态时，核对接收时间和离线阈值，建议使用 150 到 180 秒。图标不更新时，核对[首帧以及图标哈希规则](remote-status-protocol.md#6-图标发送规则)。
