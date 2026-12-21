# 07: MIT 开源协议、首次启动免责声明与发布文档

**What to build:** 为项目补齐上架 GitHub 所需的开源合规文件与新手文档：根目录添加 MIT 开源协议文件；更新项目说明文档，清晰涵盖纯视觉与不读内存/不过验证码边界、模块化组件按需下载流程、Windows SmartScreen 首次运行指引、SHA256 校验方法、16:9/16:10 支持说明与游戏组件包规范；桌面端首次启动时展示一次性合规免责声明确认弹窗，确认后记入配置不再重复弹出。

**Blocked by:** 01: 运行数据目录优先随安装目录存放（只读回退与快捷打开）

**Status:** ready-for-agent

- [x] 仓库根目录存在标准 MIT 开源协议文件
- [x] 项目 README 更新为「米哈游日常助手」v1.0 模块化成品说明，包含合规红线、单文件安装指引、SmartScreen 说明、SHA256 校验方法与组件开发规范
- [x] 桌面端首次启动展示合规免责确认弹窗，用户确认后持久化记录状态，后续启动不再打扰；拒绝则安全退出程序

## Comments

- **实现说明**：
  - 根目录新增标准 [LICENSE](../../../LICENSE)（MIT License, Copyright (c) 2026 HBmoxiu），并在 `backend/Cargo.toml` 添加 `license = "MIT"`。
  - `backend/src/config.rs` 的 `AppConfig` 与 `config/default_config.yaml` 新增 `disclaimer_accepted: false`（`#[serde(default)]` 兼容旧配置），并通过 `backend/tests/integration_tests.rs` 覆盖默认值与 `/api/config` GET/PUT 持久化验证。
  - `frontend/MihoyoDailyRunner.UI/MainWindow.xaml` 与 `MainWindow.xaml.cs`、`Models/ApiModels.cs` 实现首次启动合规免责声明弹窗：确认后保存 `disclaimer_accepted = true` 并继续加载主页，拒绝或窗口未就绪时停止后端并安全退出。
  - 全面更新 `README.md`，覆盖「米哈游日常助手」v1.0 纯视觉与不读内存/不绕过人机验证红线、单文件安装与数据目录布局、SmartScreen 首次运行指引、PowerShell/CMD SHA256 校验、16:9 & 16:10 宽屏支持、防呆体检与失败诊断记录，以及游戏组件包（`module.yaml` / `workflow.yaml` / 安全白名单）开发规范。
  - 说明：当前仓库尚未初始化 `.git`（按规格书安排在 Ticket 09 发布前统一初始化），本次未执行 git commit。
