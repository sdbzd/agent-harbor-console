# Agent Harbor Console

独立 Rust / egui 桌面管理控制台，配合 [Agent Harbor](https://github.com/sdbzd/agent-harbor) 使用。保留原有 fag-console Cargo 包名与可执行文件名，避免兼容性破坏。

## 功能

仪表盘、渠道与密钥、模型、路由、可靠性、用量、日志、请求追踪、Playground，以及资源雷达。Radar 通过 Gateway 管理接口显示候选资源、配置状态和官方获取入口，并提供新建渠道草稿、添加密钥和发现模型的操作入口。用户手动录入 Key、验证资源和选择启用模型；未经核实的免费政策不代表实际可用额度。需要使用包含 [Radar 基础 PR](https://github.com/sdbzd/agent-harbor/pull/2) 的 Gateway main 版本。旧网关可能不支持 Radar。

## Windows 本地运行

安装适用的稳定 Rust 工具链，然后在 PowerShell 中设置与网关一致的环境变量（不要把实际值提交到仓库）：

```powershell
$env:HARBOR_CONSOLE_URL = "http://127.0.0.1:9000"
# HARBOR_ADMIN_TOKEN 与 HARBOR_INFERENCE_TOKEN 从可信本地环境注入
cargo test --locked --all-targets
cargo build --locked --release
.\target\release\fag-console.exe
```

本版 Token 仅发送给 HARBOR_CONSOLE_URL 指定的 IPv4 loopback HTTP origin，不跟随重定向。异地管理建议先建立可信 SSH 隧道；切换 origin 时应重新设置环境变量并重启。部分既有路由/配置/密钥操作依赖本地网关配置目录，远程场景暂不承诺完整支持。Radar 候选目录来自只读 API，接入操作复用本地配置与现有管理接口。不要在不可信目录或含真实凭据的副本上进行测试；既有密钥导出功能生成敏感文件，禁止上传。

## Windows 桌面运行

默认启动 Console 时，在确认本地端口尚未监听且所选目录包含 Gateway 和匹配的配置后，尝试启动 Gateway 一次。不会因鉴权失败反复启动或自动重启。通过 `--no-autostart` 或设置页关闭自动启动（使用 SSH 隧道时建议关闭）。启动保护适用于同一 Windows 登录会话内多个 Console 实例。

最小化保留任务栏入口；关闭窗口默认进入系统托盘（可在设置页关闭）。双击托盘图标或右键菜单“打开控制台”可恢复窗口，菜单提供本机 Gateway 启停、重启和退出。退出 Console 不主动停止 Gateway。若托盘初始化失败，窗口仍可正常关闭。

正常窗口按设置刷新；最小化仅每30秒检查一次管理状态，托盘每60秒检查一次。隐藏时独立心跳、业务页面请求和定期端口探测暂停；已经发出的网络请求或主动服务操作可能继续完成。恢复时重新刷新当前页。实际资源消耗与 Windows Shell 交互须在本机验证。

## Windows 便携版与发布状态

在 GitHub [Actions](https://github.com/sdbzd/agent-harbor-console/actions) 中选择 Windows CI 的成功运行。包含便携版构建步骤的运行会上传 `agent-harbor-console-windows-x64` 产物，解压后可获得 `fag-console.exe`、README 和 EXE 的 `SHA256SUMS.txt`。可使用 PowerShell `Get-FileHash .\fag-console.exe -Algorithm SHA256` 对照校验值。

便携版不需要 Docker、外部数据库或安装程序；运行时仍需本机 Gateway 及其配置。升级时只替换程序文件，保留原有配置、密钥、数据库和日志，不要将实际凭据打包或上传。

## RC3 发布验收

- 参见 [CHANGELOG](CHANGELOG.md) 和 [Windows 验收清单](docs/rc3-validation.md)。
- 请求详情可以跳转到关联日志，按结构化 request_id 精确匹配；兼容旧网关，每轮最多扫描返回的 1000 条近期日志，不能代替磁盘历史日志查询。
- CI 产物不等同于正式发布。RC3 发布工作流仅允许 main 手动触发，须确认实际运行验收，且完整 LICENSE、CHANGELOG 与 README 存在；不会覆盖已有 RC2。
- Cargo.toml 声明 MIT，但许可证文本及版权归属仍须由维护者确认。
