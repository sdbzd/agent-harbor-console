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

## Windows 便携版与发布状态

在 GitHub [Actions](https://github.com/sdbzd/agent-harbor-console/actions) 中选择 Windows CI 的成功运行。包含便携版构建步骤的运行会上传 `agent-harbor-console-windows-x64` 产物，解压后可获得 `fag-console.exe`、README 和 EXE 的 `SHA256SUMS.txt`。可使用 PowerShell `Get-FileHash .\fag-console.exe -Algorithm SHA256` 对照校验值。

便携版不需要 Docker、外部数据库或安装程序；运行时仍需本机 Gateway 及其配置。升级时只替换程序文件，保留原有配置、密钥、数据库和日志，不要将实际凭据打包或上传。

main 已包含首轮 UI、操作闭环、本机服务管理和资源联动改进；合并前 Windows CI 的锁定依赖检查与测试已通过。CI 产物不等同于正式发布，仍需验证 release 构建、Windows 实际启动、Gateway 联动、旧配置升级和真实用户操作。Cargo.toml 声明 MIT，正式公开分发前须确认完整许可证文本与归属。
