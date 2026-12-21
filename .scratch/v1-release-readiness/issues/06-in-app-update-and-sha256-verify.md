# 06: 应用内版本检测、SHA256 校验与覆盖升级

**What to build:** 软件启动后在后台静默检查 GitHub Releases 最新版本（断网或超时静默降级不阻塞启动）；检测到新版本时在桌面端提示新版本号与更新说明，并在设置页提供手动检查与「立即更新」入口；点击更新后下载单文件安装包与 SHA256 校验文件，严格核对 SHA256（不一致时立即删除临时文件并报错），校验通过后调起安装程序覆盖升级当前安装目录并优雅退出旧进程。

**Blocked by:** 01: 运行数据目录优先随安装目录存放（只读回退与快捷打开）

**Status:** ready-for-agent

- [x] 后端提供版本检查、安装包下载校验与触发覆盖升级接口，网络不可达或超时时版本检查静默降级且不影响软件启动
- [x] 下载安装包后强制计算并比对 SHA256，校验不通过时立即删除临时安装包并返回明确错误
- [x] 校验通过后以覆盖当前安装目录参数拉起安装包并优雅停止后端与前端进程，升级完成后自动启动新版本
- [x] 桌面端启动后静默发现新版时展示非阻塞提示条，设置页支持查看当前版本、手动检查更新与展示下载校验进度
- [x] 集成测试通过本机回环模拟 GitHub Releases 服务验证有新版/已是最新/断网降级以及 SHA256 校验通过与篡改拦截

## Comments

- **实现说明**：后端已在 `backend/src/updater.rs` 与 `backend/src/server.rs` 中实现 `/api/update/check`、`/api/update/status`、`POST /api/update/download` 与 `POST /api/update/apply`，前端已在 `MainWindow` 与 `SettingsPage` 完成启动静默检查横幅、手动检查、进度轮询与退出移交升级流程。
- **与 Ticket 08 衔接**：`apply_verified_update` 通过 `/SILENT /SP- /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /DIR=<install_dir>` 拉起安装包并触发前后端优雅退出；由于后端与前端会在覆盖前主动退出，后续在 Ticket 08 编写 Inno Setup `.iss` 脚本时需在 `[Run]` 段配置静默升级完成后重新拉起 `MihoyoDailyRunner.UI.exe`，以确保自动重启新版本生效。
