<div align="center">

# Agent Harbor Console

**轻量级 AI Gateway 原生桌面管理控制台**

*A lightweight native desktop console for Agent Harbor.*

[![Windows](https://img.shields.io/badge/Windows-x64-0078D4)](https://github.com/sdbzd/agent-harbor-console/releases)
[![Rust](https://img.shields.io/badge/Rust-Native-DEA584?logo=rust)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/GUI-egui-5268DA)](https://github.com/emilk/egui)
[![Release](https://img.shields.io/github/v/release/sdbzd/agent-harbor-console?include_prereleases)](https://github.com/sdbzd/agent-harbor-console/releases)
[![CI](https://github.com/sdbzd/agent-harbor-console/actions/workflows/ci.yml/badge.svg)](https://github.com/sdbzd/agent-harbor-console/actions/workflows/ci.yml)

[下载应用](https://github.com/sdbzd/agent-harbor-console/releases) · [Gateway](https://github.com/sdbzd/agent-harbor) · [更新记录](CHANGELOG.md) · [问题反馈](https://github.com/sdbzd/agent-harbor-console/issues)

</div>

---

## 项目简介

Agent Harbor Console 是为 [Agent Harbor](https://github.com/sdbzd/agent-harbor) 构建的原生桌面管理控制台，提供 AI 模型、服务渠道、API Key、智能路由、用量统计及运行状态的统一可视化管理。

基于 Rust 与 egui，采用独立 EXE 便携部署，无需浏览器、Docker 或独立数据库。Console 专注于交互与管理，Gateway 专注于请求调度与推理服务。

> Keep it simple. Keep it reliable.

## 核心特性

| 特性 | 说明 |
| --- | --- |
| 原生桌面 | Rust / egui / glow，独立 Windows 应用 |
| 轻量便携 | 单个 EXE，无需安装 |
| 服务联动 | 本地 Gateway 启停、重启与连接检测 |
| 低资源驻留 | RC3 支持最小化降频及系统托盘 |
| 多渠道管理 | 统一管理 Provider、模型及 API Key |
| 智能路由 | 路由策略、模型回退链及 Agent 默认模型 |
| 运行分析 | 请求量、Token 消耗及模型性能统计 |
| 请求追踪 | 请求尝试、渠道切换与异常原因 |
| 实时诊断 | 健康状态、冷却、熔断及运行日志 |
| 模型试验场 | 多轮对话、SSE 流式输出及调用验证 |

## 快速开始

### 1. 下载

前往 [GitHub Releases](https://github.com/sdbzd/agent-harbor-console/releases)，下载 Windows x64 便携版。

尚未发布的候选版本可从 [GitHub Actions](https://github.com/sdbzd/agent-harbor-console/actions) 中成功完成的 Windows CI 下载 `agent-harbor-console-windows-x64` 构建产物。

下载后可核对随附的 SHA256 校验值。

### 2. 部署

推荐将 Console 与 Gateway 放在同一可信部署目录：

```text
AgentHarbor/
├── fag-console.exe
├── free-agent-gateway.exe
├── config.yaml
├── keys.yaml
└── ... Gateway data
```

Gateway 也可以独立部署，通过 Console 设置页面指定其服务目录。

### 3. 启动

双击 `fag-console.exe` 即可打开控制台。默认连接本地 Gateway，端口以 Gateway 配置为准。

RC3 候选版本会在满足安全启动条件时自动尝试拉起本地 Gateway 一次。如果服务已经运行，则直接连接；不会因认证失败或后续断线反复启动。

### 4. 个性化设置

通过图形化界面管理：

- Gateway 服务目录及连接地址
- 数据刷新间隔
- 自动启动本地 Gateway（RC3）
- 关闭窗口时驻留系统托盘（RC3）
- 中文 / English 界面语言

服务目录、轮询间隔、语言及桌面运行偏好保存在本地设置中；连接地址可在界面中调整。Console 设置与 Gateway 配置相互独立。

### 5. 更新

退出 Console（RC3 请通过托盘菜单真正退出），替换原有 `fag-console.exe` 即可。

保留 Gateway 的配置、密钥、数据库和运行数据，无需重新部署服务。

## 功能概览

### Dashboard · 运行仪表盘

集中呈现 Gateway 健康状态、请求量、成功率、Token 用量、渠道及模型状态，支持历史趋势与用量热力图。

### Models · 模型管理

统一查看各渠道模型、启用状态、可用性、调用表现及模型元数据。支持模型发现、筛选及启停操作。

### Providers & Keys · 渠道与密钥

管理多 Provider 配置、API Key、密钥状态与冷却信息，支持分组和列表视图。密钥由用户自主录入和管理。

### Routing · 智能路由

管理模型路由、路由组、回退链、Agent 默认模型及自适应策略，查看配置热重载状态。

### Analytics · 统计分析

依据 Gateway 实际返回的数据，展示请求与 Token 趋势、模型调用分布、任务类型及历史活跃度。缺失数据不以虚构的零值代替。

### Reliability · 可靠性

查看成功率、熔断状态、部署状态、请求尝试及错误分类，帮助定位影响服务连续性的异常。

### Request Trace · 请求轨迹

组织请求及多次尝试记录，支持渠道、密钥、HTTP 状态与错误筛选，并按结构化 request_id 关联近期日志。

轨迹展示以 Gateway 已记录的数据为准，不把观察到的尝试结果当作完整端到端请求结果。日志关联仅覆盖接口返回的近期范围（每轮最多 1000 条），不等同于磁盘历史日志查询。

### Resource Radar · 资源雷达

提供候选服务目录、官方获取入口、渠道配置辅助与模型发现。依赖支持 Radar 管理接口的 Gateway 版本；不保证第三方免费额度、可用性或持续性。

### Playground · 模型试验场

通过多轮对话、渠道及模型选择、SSE 流式输出、推理内容和 Token 使用信息验证实际调用能力，支持本地对话历史。

## Windows 桌面体验

> 以下桌面生命周期功能属于 RC3 候选版本。

| 操作 | 行为 |
| --- | --- |
| 启动 Console | 检测并尝试启动已配置的本地 Gateway |
| 最小化 | 保留任务栏入口，暂停页面刷新 |
| 关闭窗口 | 默认隐藏至系统托盘，可在设置中关闭 |
| 双击托盘图标 | 恢复窗口并刷新 |
| 退出 Console | 完全退出控制台，不主动停止 Gateway |

托盘支持打开控制台、本机服务启停及重启，并通过状态图标显示最近一次检测结果。托盘不可用时，窗口仍可正常关闭。

自动启动仅针对符合条件的本地部署，具备同一 Windows 登录会话内的跨进程启动保护。使用远程隧道时建议关闭自动启动。

### 后台资源控制

| 运行模式 | 页面刷新 | 管理接口检查 | 独立心跳 |
| --- | --- | --- | --- |
| 正常窗口 | 按需 | 用户配置 | 启用 |
| 最小化 | 暂停 | 30 秒 | 暂停 |
| 系统托盘 | 暂停 | 60 秒 | 暂停 |

后台使用低频状态检查与 Windows 原生消息事件，避免不必要的页面绘制及网络请求。已经发起的请求和主动服务操作可继续执行。

以上为设计策略，实际 CPU、GPU、内存与长时间运行表现仍需实机测量。

## 系统架构

```mermaid
flowchart TB
    subgraph C["Agent Harbor Console · Rust / egui"]
        UI["可视化管理与运行诊断"]
        HTTP["异步 HTTP 客户端"]
        LOCAL["本地配置"]
        DESKTOP["服务控制与托盘"]
        UI --> HTTP
        UI --> LOCAL
        UI --> DESKTOP
    end
    HTTP --> G["Agent Harbor Gateway"]
    DESKTOP --> G
    LOCAL --> F["config.yaml / keys.yaml"]
    G --> R["路由调度与故障转移"]
    R --> P["AI Providers / Models"]
```

Console 与 Gateway 保持独立，退出控制台不会主动中止 Gateway 服务。

## 技术栈

| 组件 | 技术 |
| --- | --- |
| 编程语言 | Rust |
| GUI | egui / eframe |
| 渲染 | glow / OpenGL |
| HTTP | ureq |
| 数据及配置 | serde / serde_json / serde_yaml |
| Windows 原生接口 | windows-sys（RC3） |
| 持续集成 | GitHub Actions |

## 从源码构建

安装稳定版 Rust 工具链及 Windows MSVC 构建环境：

```powershell
git clone https://github.com/sdbzd/agent-harbor-console.git
cd agent-harbor-console
cargo check --locked --all-targets
cargo test --locked --all-targets
cargo build --locked --release
```

构建产物位于 `target/release/fag-console.exe`。

## 安全与兼容性

- 使用可信本地 Gateway，认证信息仅发送至符合客户端认证限制的 IPv4 loopback HTTP origin，不随重定向转发。
- 不公开 API Key、认证 Token、密钥导出文件及包含敏感信息的配置或日志。
- 本地服务控制仅针对选定的 Gateway；远程访问建议使用可信 SSH 隧道，远程场景的本地配置编辑功能存在限制。
- 部分功能依赖 Gateway 版本与管理接口，旧版本可能不支持全部功能。
- CI 构建不等同于真实桌面验收；候选版本不代表稳定版。

## 开发与贡献

欢迎提交 [Issue](https://github.com/sdbzd/agent-harbor-console/issues) 或 Pull Request。

反馈问题时请附上 Console 与 Gateway 版本、Windows 版本、复现步骤及脱敏日志或截图。

- [版本变更记录](CHANGELOG.md)
- [Windows 验收清单](docs/rc3-validation.md)

## License

Cargo 元数据声明 MIT；完整许可证文本及版权归属尚待维护者确认。

---

<div align="center">

**Less overhead. Better visibility. Reliable control.**

更轻量的运行环境 · 更清晰的服务状态 · 更便捷的 Gateway 管理

</div>
