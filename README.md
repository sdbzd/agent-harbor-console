# Agent Harbor Console

独立 Rust / egui 桌面管理控制台，配合 [Agent Harbor](https://github.com/sdbzd/agent-harbor) 使用。保留原有 fag-console Cargo 包名与可执行文件名，避免兼容性破坏。

## 功能

仪表盘、渠道与密钥、模型、路由、可靠性、用量、日志、请求追踪、Playground，以及新增的只读资源雷达。Radar 通过 Gateway 管理接口显示候选资源、配置状态、官方获取入口；不自动注册账号、不导入凭据、不启用模型。后端需要包含 [Radar 基础 PR](https://github.com/sdbzd/agent-harbor/pull/2)。旧网关会显示 HTTP 404 提示。

## Windows 本地运行

安装适用的稳定 Rust 工具链，然后在 PowerShell 中设置与网关一致的环境变量（不要把实际值提交到仓库）：

```powershell
$env:HARBOR_CONSOLE_URL = "http://127.0.0.1:9000"
# HARBOR_ADMIN_TOKEN 与 HARBOR_INFERENCE_TOKEN 从可信本地环境注入
cargo test --locked --all-targets
cargo build --locked --release
.\target\release\fag-console.exe
```

本版 Token 仅发送给 HARBOR_CONSOLE_URL 指定的 IPv4 loopback HTTP origin，不跟随重定向。异地管理建议先建立可信 SSH 隧道；切换 origin 时应重新设置环境变量并重启。部分既有路由/配置/密钥操作依赖本地网关配置目录，远程场景暂不承诺完整支持。Radar 是只读 API 页面。不要在不可信目录或含真实凭据的副本上进行测试；既有密钥导出功能生成敏感文件，禁止上传。

## 发布状态

源码候选版本，未在当前环境编译或执行测试。新增 Windows CI 在 GitHub 上执行锁定依赖的检查和测试。仓库建议首次设置为 Private，完成安全、许可与兼容性审查后再公开。原 Cargo.toml 声明 MIT；归属与完整许可证文本须由维护者确认。
