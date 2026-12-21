# 米哈游日常助手（Mihoyo Daily Runner）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

面向 **Windows 官服玩家（16:9 / 16:10 宽屏）** 的纯视觉、模块化游戏日常自动化桌面应用（Rust 后端引擎 + WinUI 3 原生桌面端）。

主程序**默认零预装任何游戏组件**，启动后可按需从官方 GitHub 组件源下载所需游戏日常能力，开箱覆盖：
- **原神（官服 `YuanShen.exe`）**：启动进入大世界 / 领取空月祝福 → `F1` 冒险之证长效历练点领每日委托 → `F4` 纪行一键领取 → 自动关闭
- **崩坏：星穹铁道（官服 `StarRail.exe`）**：启动进入列车 / 补给凭证 → `Esc` 委托一键领取与再次派遣 →（可选）`F4` 生存索引自动清体力 → `F4` 每日实训领取 → `F2` 无名勋礼领取 → 自动关闭
- **绝区零（官服 `ZenlessZoneZero.exe`）**：启动进入新艾利都 / 绳网会员 → `F2` 快捷手册日常（刮刮卡 / 喝咖啡 / 开录像店）→ 领取日常活跃度 → `F3` 丽都城募领取 → 自动关闭

---

## 合规红线与技术边界

请在使用前确认以下设计边界与开源条款：

1. **纯视觉与系统级输入模拟，绝不触碰游戏内存**  
   本软件仅使用 Windows 外部进程调度、Windows GDI 桌面画面捕获、Windows 原生简体中文 OCR（WinRT `zh-Hans-CN`）、纯 Rust 等比 ZNCC 视觉模板匹配与 `SendInput` 硬件扫描码模拟输入，**绝不读取或修改任何游戏内存、不注入游戏进程、不拦截或篡改网络通信**。
2. **绝不绕过人机安全验证**  
   若登录或运行过程中出现滑块、拼图等人机安全验证，引擎会立即进入 **人工验证暂停（Human Verification Pause）** 并弹窗提示，等待玩家手动完成后再点击「继续运行」。
3. **声明式游戏组件安全白名单**  
   所有游戏组件仅允许包含声明式配置文件与静态图片资源（白名单扩展名：`.yaml`、`.yml`、`.json`、`.md`、`.txt`、`.png`、`.jpg`、`.jpeg`）。软件在下载或导入 `.zip` 组件包前会强制拦截 Zip Slip 路径穿越、符号链接以及 `.exe`、`.dll`、`.bat`、`.cmd`、`.ps1`、`.vbs`、`.msi`、`.py`、`.js` 等任何可执行程序或脚本文件。
4. **MIT 开源协议与首次启动免责确认**  
   本软件依据 [MIT 协议](LICENSE) 按「现状（AS IS）」免费开源提供，与米哈游（miHoYo / HoYoverse）没有任何官方关联。桌面端首次启动时会展示一次性合规免责声明确认弹窗，同意后记入配置不再重复打扰，拒绝则立即安全退出。

---

## 安装、校验与升级指南

### 1. 下载单文件安装包
前往 GitHub [Releases 页面](https://github.com/HBmoxiu/mihoyo-daily-runner/releases) 下载对应版本的以下两个文件：
- `MihoyoDailyRunner-Setup-v<version>.exe`（单文件安装向导，内置自包含 WinUI 3 前端与 Rust 后端，无需额外配置运行环境）
- `MihoyoDailyRunner-Setup-v<version>.exe.sha256`（官方 SHA256 校验值文件）

### 2. SHA256 完整性校验方法
在运行安装包前，建议先验证下载文件未被损坏或篡改：

- **PowerShell**：
  ```powershell
  Get-FileHash .\MihoyoDailyRunner-Setup-v1.0.0.exe -Algorithm SHA256
  Get-Content .\MihoyoDailyRunner-Setup-v1.0.0.exe.sha256
  ```
- **命令提示符（CMD）**：
  ```cmd
  certutil -hashfile MihoyoDailyRunner-Setup-v1.0.0.exe SHA256
  type MihoyoDailyRunner-Setup-v1.0.0.exe.sha256
  ```
将输出结果中的 64 位十六进制哈希（忽略大小写）与 `.sha256` 文件内容核对一致后再执行安装。

### 3. Windows SmartScreen 首次运行指引
由于个人开源项目暂未购买商业代码签名证书，首次运行刚下载的安装包或主程序时，Windows Defender SmartScreen 可能弹出 **「Windows 已保护你的电脑」** 提示：
1. 先按上一步核对 SHA256 哈希值确认安装包来自官方 Release 且完整无误；
2. 点击弹窗中的 **「更多信息」**；
3. 点击下方出现的 **「仍要运行」** 即可继续安装或启动。

### 4. 安装目录与运行数据布局（减少 C 盘占用）
- **自选安装目录**：安装向导支持自由选择非 C 盘路径（例如 `D:\Apps\MihoyoDailyRunner`）。
- **安装目录优先存放**：运行数据（用户配置 `config/`、已下载游戏组件 `modules/`、视觉模板 `templates/` 与失败诊断记录 `diagnostics/`）默认直接存放在安装目录内；若安装到受系统保护目录（如 `C:\Program Files\`），安装向导会自动为数据子目录配置可写权限。
- **只读环境安全回退**：仅当检测到安装目录确实只读不可写时，程序会自动安全回退到 `%LOCALAPPDATA%\MihoyoDailyRunner`，避免因权限不足报错。
- **快捷定位**：可在桌面端 **「设置与运行记录」** 页查看当前生效的数据目录与诊断目录路径，并一键在资源管理器中打开。
- **覆盖升级与卸载保护**：覆盖升级到新版本时严格保留你的全部配置、已下载游戏组件、自采视觉模板与历史记录；卸载时会弹窗询问是否同时清理用户数据，默认保留不删除。

### 5. 应用内自动检测更新
- 每次启动桌面端时，后台会静默检查 GitHub Releases 最新版本（断网或超时自动静默降级，不阻塞正常启动）。
- 检测到新版本时顶部会显示非阻塞提示条；进入 **「设置与运行记录」** 页可查看版本更新说明并点击 **「立即下载并更新」**。
- 软件会自动下载最新版单文件安装包与 `.sha256` 校验文件，严格比对 SHA256（校验失败会立即删除临时文件并提示错误），校验通过后自动拉起安装程序完成覆盖升级并重启新版本。

---

## 快速上手

### 1. 首次启动与按需下载游戏组件
1. 首次启动软件后阅读并确认合规免责声明弹窗。
2. 由于主程序默认不预装任何游戏组件，进入控制台点击 **「下载游戏组件」** 或切换到 **「组件商店」**，勾选你游玩的游戏点击安装即可。
3. 默认官方组件源地址指向本仓库 `registry` 分支：  
   `https://raw.githubusercontent.com/HBmoxiu/mihoyo-daily-runner/registry/index.json`  
   高级用户也可在「组件商店」切换自定义组件源 URL、`local`（本地开发目录 `registry/`）或直接点击 **「导入本地包 (.zip)」**。

### 2. 管理员权限（UAC）说明
米哈游官服客户端启动时通常会请求管理员权限（UAC）。若助手处于普通权限，Windows UIPI 安全机制会拦截发送给高权限游戏窗口的 `SendInput` 键鼠消息。  
开跑前防呆体检会自动检测权限匹配情况；若提示权限不足或顶部显示 **「普通权限」**，直接点击 **「以管理员身份重启」** 即可。

### 3. 安全首跑建议（演练模式 Dry-Run）
1. 进入 **「路径与流程配置」** 页点击 **「自动扫描本机官服路径」**（安装游戏组件时也会自动尝试匹配已安装路径）；
2. 确认游戏设置为 **无边框窗口** 或 **窗口模式**（切勿使用独占全屏）；
3. 保持 **「演练模式 (Dry-Run)」** 开启，手动启动一款游戏停在主界面后点击 **「仅运行此游戏」**，确认日志中 OCR 识别与计划点击坐标无误后再关闭演练模式；
4. 运行过程中随时按 **`F12`** 可全局紧急中断。

### 4. 使用「模板采集工坊」适配版本更新
当游戏大版本更新导致个别纯图标按钮识别不到时，无需等待程序发版：
1. 打开游戏停在对应界面，切换到 **「模板采集工坊」**；
2. 点击 **「捕获游戏画面」**，用鼠标左键拖拽框选目标按钮；
3. 选择对应预设名（或自定义相对路径），点击 **「保存框选为视觉模板」**；
4. 点击 **「测试模板匹配」** 确认绿色命中框与得分达标即可。

---

## 16:9 / 16:10 宽屏支持、防呆体检与失败诊断记录

### 宽屏比例与 DPI 支持
- **支持比例**：完整支持主流 **16:9**（如 `1920×1080`、`2560×1440`）与 **16:10**（如 `1920×1200`、`2560×1600`）官服窗口，并适配 Windows `100% / 125% / 150%` 等系统 DPI 缩放。
- **等比缩放与文字优先**：引擎对视觉模板采用**统一等比缩放**（保持图标原始宽高比，避免在 16:10 下纵向拉伸失真），日常流程中带文字按钮优先走 Windows 原生 OCR 定位，仅极少数纯图标按钮附带基准视觉模板。
- **暂不支持范围**：21:9 带鱼屏、竖屏、4:3 窗口以及国际服 / B 服客户端暂不在 v1.0 专项适配范围内；多账号自动切换与 Windows 计划任务定时无人值守亦留待后续版本规划。

### 开跑前防呆体检
点击「一键开始」或「仅运行此游戏」前，引擎会自动执行三项防呆体检：
1. **UAC 权限检查**：目标游戏处于高权限而助手为普通权限时立即阻断，并提供「以管理员身份重启」按钮；
2. **黑屏帧检测**：若捕获画面近乎纯黑（独占全屏常见 GDI 黑屏特征），立即阻断并提示切换至无边框窗口或窗口模式；
3. **窗口比例检查**：窗口比例超出 16:9 / 16:10 允许容差时弹出警告，可选择中止调整或确认继续。

### 双轨失败诊断记录（Diagnostic Report）
当日常流程中的必需步骤超时或异常失败时，引擎会自动生成一份 **失败诊断记录**：
- **脱敏纯文本 OCR 日志**：自动对失败瞬间画面执行全屏 OCR，记录时间、游戏组件 ID 与版本、卡住的步骤动作、期望匹配目标与 ROI、窗口分辨率/DPI、权限状态以及画面内识别出的文字和坐标框，方便直接粘贴到 GitHub Issue 求助。
- **失败画面与空间控制**：默认同时保存一帧失败瞬间 PNG 画面（自动滚动清理，默认最多保留最近 20 份）。
- **纯文本隐私模式**：若不希望任何游戏画面落盘，可在 **「设置与运行记录」** 页开启 **「失败诊断仅保存纯文本日志」** 开关（关闭失败画面 PNG 落盘）。

---

## 游戏组件包（Game Module）开发规范

每个游戏组件是一个标准的 `.zip` 压缩包（根目录下或单层子目录下包含 `module.yaml` 与流程文件）。

### 1. 组件包目录结构
```text
my-game-module.zip
├── module.yaml                # 组件清单（必需）
├── workflow.yaml              # 声明式日常流程（必需，文件名可由 workflow_file 指定）
└── templates/                 # 可选：基准视觉模板（随组件安装复制，卸载默认保留）
    └── my_game/
        ├── icon_btn.png
        └── icon_btn.json      # 可选：模板元数据（roi, threshold, ref_width, ref_height）
```

### 2. 安全限制（白名单强制校验）
- **允许的扩展名**：`.yaml`、`.yml`、`.json`、`.md`、`.txt`、`.png`、`.jpg`、`.jpeg`（大小写不敏感）。
- **严格拒绝**：任何包含 `..` 路径穿越、绝对路径、符号链接，或包含 `.exe`、`.dll`、`.bat`、`.cmd`、`.ps1`、`.vbs`、`.msi`、`.py`、`.js` 等非白名单文件的压缩包都会在解压校验阶段被拒绝并清理临时文件。

### 3. `module.yaml` 清单规范
```yaml
id: genshin                                # 必需：1~64 位小写字母、数字、'-' 或 '_'
name: 原神 (官服)                           # 必需：组件卡片标题
display_name: 原神                         # 必需：简短展示名称
version: "1.0.0"                           # 可选（默认 "1.0.0"）
author: MihoyoDailyRunner                  # 可选
server: 官服 (CN Official)                 # 可选
description: 组件功能简要说明               # 可选
tags: ["16:9", "16:10", "OCR+模板"]         # 可选
process_name: YuanShen.exe                 # 必需：游戏主进程名
title_keywords: ["原神"]                   # 可选：窗口标题匹配关键字
discovery_subdirs:                         # 可选：自动扫描路径时的常见相对后缀
  - "Genshin Impact\\Genshin Impact Game\\YuanShen.exe"
registry_dir_hints: ["Genshin Impact Game"] # 可选：安装目录关键字提示
workflow_file: workflow.yaml               # 可选（默认 "workflow.yaml"）
recommended_templates:                     # 可选：在「模板采集工坊」中展示的推荐模板预设
  - relative_path: genshin/claim_encounter.png
    display_name: 冒险之证 · 历练点领取按钮
    description: F1 冒险之证 -> 委托页右下角长效历练点领取奖励图标
    default_roi: [0.62, 0.58, 0.98, 0.98]
```

### 4. `workflow.yaml` 声明式流程规范
- 顶层 `game_id` 必须与 `module.yaml` 中的 `id` 完全一致，且 `tasks` 不能为空。
- 推荐设置 `reference_resolution`（如 `width: 2560`, `height: 1440`），用于视觉模板的等比缩放计算。
- 编写跨 16:9 / 16:10 兼容流程的最佳实践：
  1. 带文字的按钮优先使用 `click_text` / `wait_text` / `if_text_present`；
  2. `roi` 归一化区域 `[x1, y1, x2, y2]`（范围 `0.0 ~ 1.0`）上下边界适当留出余量以适配 16:10 屏幕边距变化；
  3. 仅对无文字纯图标按钮使用 `click_template` / `wait_template`，并配合 `fallback_text` 提升容错。
- 支持的声明式 `action` 类型（共 12 种）：
  - `ensure_game_running`：查找已运行窗口或按配置路径启动客户端并置前校验
  - `wait`：可中断等待（`seconds`）
  - `wait_text` / `click_text`：在 `roi` 内通过 OCR 匹配 `texts` 并等待或点击
  - `wait_template` / `click_template`：等比匹配 `template`（支持 `threshold`、`fallback_text`、`fallback_pos`）
  - `click_pos`：点击归一化坐标 `pos: [x, y]`（支持 `button`、`clicks`）
  - `key_press` / `key_combo`：模拟单键（`key`）或组合键（`keys`）
  - `if_text_present`：条件分支（`texts`、`roi`、`then`、`else`）
  - `loop_until_text`：循环执行子 `steps` 直到出现 `stop_texts` 或达到 `max_iterations`
  - `close_game`：安全关闭游戏窗口（超时时可配置 `force: true` 结束进程）

### 5. 自建组件源 `index.json` 格式
可将组件 `.zip` 与索引文件托管在任意静态 HTTP(S) 服务或本地目录中：
```json
{
  "schema_version": 1,
  "registry_name": "自定义组件源名称",
  "updated_at": "2026-12-15",
  "modules": [
    {
      "id": "my_game",
      "name": "示例游戏 (官服)",
      "display_name": "示例游戏",
      "version": "1.0.0",
      "author": "Author",
      "server": "官服 (CN Official)",
      "process_name": "MyGame.exe",
      "description": "日常流程说明",
      "tags": ["OCR+模板"],
      "tasks_preview": ["登录进入主界面", "领取每日奖励"],
      "download_url": "packages/my_game.zip"
    }
  ]
}
```
> 注：`download_url` 支持完整 `http(s)://` URL 或相对 `index.json` 所在路径的相对路径（本地导入测试亦可直接使用桌面端「导入本地包 (.zip)」）。

---

## 目录结构与从源码构建

### 仓库目录结构
```text
mihoyo-daily-runner/
├── backend/                     # Rust 自动化引擎、安全校验、更新器与本地 HTTP/WS 服务 (127.0.0.1:17409)
│   ├── src/
│   │   ├── core/                # HiDPI、UAC、窗口控制、GDI捕获、SendInput、等比ZNCC+WinRT OCR、防呆体检、诊断日志、YAML引擎
│   │   └── ...                  # 配置路径解析、游戏组件管理、更新服务、HTTP/WS API
│   └── tests/                   # 集成测试套件
├── frontend/
│   └── MihoyoDailyRunner.UI/    # C# WinUI 3 (.NET 8 + Windows App SDK + Mica) 桌面端
├── config/
│   └── default_config.yaml      # 默认应用配置模板
├── registry/                    # 本地组件源示例与官方游戏组件源码
├── modules/                     # 运行时按需下载的游戏组件目录（默认仅保留 .gitkeep）
├── templates/                   # 运行时视觉模板目录
├── docs/adr/                    # 架构决策记录（ADR）
├── LICENSE                      # MIT 开源协议
└── run.bat                      # 开发态一键编译并启动脚本
```

### 从源码编译与测试
需要 Windows 10/11 (x64)、Rust 工具链（`cargo`）与 .NET 8 SDK（含 Windows App SDK 构建工具）：

```powershell
# 1. 运行后端集成测试与环境自检
cd backend
cargo test
cargo run --release -- --check

# 2. 编译前端桌面端 (Release x64)
cd ..\frontend\MihoyoDailyRunner.UI
dotnet build -c Release -p:Platform=x64
```
或直接运行仓库根目录的 [`run.bat`](run.bat) 一键编译启动。
