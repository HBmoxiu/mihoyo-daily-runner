# 09: 实机三游基准视觉模板采集与 v1.0.0 正式上架验收

**What to build:** 完成 v1.0 上架前必须由人工在真实游戏环境下执行的收官工作：在官服真机上跑通原神、崩坏：星穹铁道、绝区零三款日常流程，采集那 3～5 个纯图标按钮的基准视觉模板并打包进对应官方游戏组件 `.zip`；初始化 Git 与 GitHub 仓库 `mihoyo-daily-runner`，推送 `main` 与 `registry` 分支并触发 `v1.0.0` 自动发布；从 GitHub Releases 实际下载单文件安装包完成“全新安装 → 按需下载组件 → 演练/实跑 → 覆盖升级”端到端人工验收。

**Blocked by:** 02: 游戏组件包安全白名单校验与官方组件源接入, 03: 16:9 与 16:10 宽屏等比视觉模板匹配与日常流程容错优化, 04: 开跑前防呆体检（UAC 权限、黑屏帧与窗口比例检测）, 05: 双轨失败诊断记录（纯文本 OCR 日志与可选截图留档）, 08: Inno Setup 单文件安装包与 GitHub Actions 自动发布流水线

**Status:** ready-for-human

- [ ] 原神、崩坏：星穹铁道、绝区零在官服实机均完整跑通，3～5 个纯图标基准视觉模板已采集并打入官方组件 `.zip`
- [ ] GitHub 仓库 `mihoyo-daily-runner` 已建立，`main` 分支与包含索引和组件包的 `registry` 分支已推送
- [ ] 打出 `v1.0.0` 标签后 GitHub Actions 成功发布单文件 `Setup.exe` 与 `.sha256` 校验文件
- [ ] 全新安装、首次免责声明、组件按需下载、开跑前防呆体检、演练与实跑以及应用内更新流程均完成实机冒烟验收

## Comments

- **2026-12-15 (Agent)**: 已完成 v1.0.0 发版脚手架准备：
  - 将 `backend/Cargo.toml` 与 `installer/MihoyoDailyRunner.iss` 版本号统一升级至 `1.0.0`（`1.0.0.0`）。
  - 新增组件打包脚本 `scripts/pack-registry.ps1`（支持从 `templates/` 同步基准图标与 `.json` 元数据、强制校验扩展名白名单与 `tar.exe -tf` 安全条目，并生成 `registry/packages/*.zip`）。
  - 新增交互式上架向导 `scripts/v1-launch-wizard.ps1`（引导完成实机三游模板采集、本地 Git 初始化与 `main` / `registry` 分支推送、`v1.0.0` 标签发布及端到端冒烟验收）。
  - 工单维持 `Status: ready-for-human`，等待人工在官服真机执行 `pwsh -NoProfile -ExecutionPolicy Bypass -File scripts\v1-launch-wizard.ps1` 完成最终采集与上架验收。
