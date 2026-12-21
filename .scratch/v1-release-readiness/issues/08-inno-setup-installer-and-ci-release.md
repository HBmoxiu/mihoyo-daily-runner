# 08: Inno Setup 单文件安装包与 GitHub Actions 自动发布流水线

**What to build:** 编写 Inno Setup 安装脚本，将自包含 WinUI 3 前端、Rust Release 后端与默认配置打包为单文件原生 Windows 安装包；支持用户自选安装目录、在受保护目录安装时自动授予数据子目录写入权限、覆盖升级时完整保留用户配置/已下载游戏组件/视觉模板/运行历史、卸载时弹窗询问是否清理用户数据且默认保留；配置 GitHub Actions 自动发布工作流，在推送 `v*` 标签时自动跑通测试、编译、打单文件安装包、生成 SHA256 校验文件并发布到 GitHub Releases。

**Blocked by:** 01: 运行数据目录优先随安装目录存放（只读回退与快捷打开）, 06: 应用内版本检测、SHA256 校验与覆盖升级, 07: MIT 开源协议、首次启动免责声明与发布文档

**Status:** ready-for-agent

- [x] Inno Setup 脚本可产出单文件 `MihoyoDailyRunner-Setup-v<version>.exe`，支持自选安装目录、可选桌面快捷方式与注册卸载项
- [x] 若用户安装到受保护目录（如 Program Files），安装程序自动对运行数据子目录配置可写权限
- [x] 覆盖安装（含应用内静默覆盖升级）仅替换程序本体文件，不覆盖或删除已有的用户配置、游戏组件、视觉模板与历史记录
- [x] 卸载向导弹窗询问是否同时删除用户配置、游戏组件与视觉模板，且默认保留
- [x] GitHub Actions 工作流在 Windows runner 上自动执行后端测试、前后端 Release 编译、Inno Setup 打包与 `.sha256` 生成，并在打 `v*` 标签时自动发布至 GitHub Releases

## Comments

- **实现说明**：
  - 新增简体中文语言文件 [installer/ChineseSimplified.isl](../../../installer/ChineseSimplified.isl) 与主安装脚本 [installer/MihoyoDailyRunner.iss](../../../installer/MihoyoDailyRunner.iss)（均以 UTF-8 with BOM 编码保存，避免英文 runner 编译中文乱码）：
    - 产出单文件原生安装包 `MihoyoDailyRunner-Setup-v<version>.exe`（x64 / x64compatible，含自包含 WinUI 3 前端、`mihoyo-runner-backend.exe`、`config/default_config.yaml` 与 `LICENSE`），支持自选安装目录（附非 C 盘占用说明）、可选桌面快捷方式与卸载注册表项。
    - `[Dirs]` 为 `config`、`modules`、`templates`、`diagnostics` 四个数据目录配置创建规则，并在管理员安装模式（如 `Program Files`）下自动授予 `users-modify` 写入权限。
    - `[Files]` 仅打包程序本体与 `default_config.yaml`，覆盖安装及应用内静默升级（含 `PrepareToInstall` 文件解锁等待与 `[Run]` 静默重启）不覆盖或删除 `user_config.yaml`、`history.json`、已下载组件、视觉模板与诊断记录。
    - `CurUninstallStepChanged` 在存在用户数据时弹窗询问是否同时清理数据，默认按钮为 `MB_DEFBUTTON2`（否/保留）；静默卸载仅在显式传入 `/PURGEDATA` 时删除。
  - 新增构建脚本 [scripts/build-installer.ps1](../../../scripts/build-installer.ps1) 与全生命周期校验脚本 [scripts/verify-installer.ps1](../../../scripts/verify-installer.ps1)，并在 [.gitignore](../../../.gitignore) 中忽略 `dist/`。
  - 新增 GitHub Actions 自动发布流水线 [.github/workflows/release.yml](../../../.github/workflows/release.yml)：在 `v*` 标签推送或手动触发时校验标签与 `backend/Cargo.toml` 版本一致，于 `windows-latest` 执行 `cargo test`、Rust Release 编译、WinUI 3 自包含发布、Inno Setup 打包、`.sha256` 生成、安装包生命周期校验，并在 `v*` 标签推送时自动创建 GitHub Release 上传 `.exe` 与 `.sha256`。
- **验证结果**：
  - `scripts\build-installer.ps1`：31 个后端集成测试全部通过，Rust Release 与 WinUI 3 自包含发布成功，Inno Setup 6.7.3 零警告编译产出 `MihoyoDailyRunner-Setup-v0.1.0.exe`（45.31 MB）及 `.sha256` 文件。
  - `scripts\verify-installer.ps1`：实机通过 SHA256 核对、全新静默安装目录/注册表检查、`mihoyo-runner-backend.exe --check`（输出 `安装态 (安装目录优先)`）、静默覆盖升级完整保留 5 类用户数据哨兵文件、以及静默卸载移除主程序且默认保留全部用户数据的全链路验收。
