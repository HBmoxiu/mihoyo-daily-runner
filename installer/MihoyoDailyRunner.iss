#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif
#ifndef MyAppNumericVersion
  #define MyAppNumericVersion "1.0.0.0"
#endif
#ifndef StageDir
  #define StageDir "..\dist\stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#define MyAppName "米哈游日常助手"
#define MyAppNameEn "MihoyoDailyRunner"
#define MyAppPublisher "HBmoxiu"
#define MyAppURL "https://github.com/HBmoxiu/mihoyo-daily-runner"
#define MyAppExeName "MihoyoDailyRunner.UI.exe"
#define MyBackendExeName "mihoyo-runner-backend.exe"

[Setup]
AppId={{B7D5A8C2-9E41-4F6B-A3C9-2D8F5E1B7409}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} v{#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
VersionInfoVersion={#MyAppNumericVersion}
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppVersion}
DefaultDirName={autopf}\{#MyAppNameEn}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableDirPage=no
AlwaysShowDirOnReadyPage=yes
UsePreviousAppDir=yes
AllowNoIcons=yes
LicenseFile=..\LICENSE
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline
OutputDir={#OutputDir}
OutputBaseFilename={#MyAppNameEn}-Setup-v{#MyAppVersion}
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#MyAppName} ({#MyAppNameEn})
UninstallDisplayIcon={app}\{#MyAppExeName}
CloseApplications=force
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=no
MinVersion=10.0.17763
#if VER >= 0x06030000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
#endif

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Default.isl,ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopShortcut}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
; 对应 backend/src/config.rs 中 is_install_dir_data_writable 探测的 4 个运行数据子目录
; 在管理员模式下安装到受保护目录（如 Program Files）时，自动授予普通用户组修改权限
Name: "{app}\config"; Permissions: users-modify; Check: IsAdminInstallMode
Name: "{app}\modules"; Permissions: users-modify; Check: IsAdminInstallMode
Name: "{app}\templates"; Permissions: users-modify; Check: IsAdminInstallMode
Name: "{app}\diagnostics"; Permissions: users-modify; Check: IsAdminInstallMode
Name: "{app}\config"; Check: not IsAdminInstallMode
Name: "{app}\modules"; Check: not IsAdminInstallMode
Name: "{app}\templates"; Check: not IsAdminInstallMode
Name: "{app}\diagnostics"; Check: not IsAdminInstallMode

[Files]
; 仅包含程序本体与默认配置模板，严禁包含 user_config.yaml / history.json / modules / templates / diagnostics
Source: "{#StageDir}\app\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StageDir}\{#MyBackendExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\config\default_config.yaml"; DestDir: "{app}\config"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autoprograms}\卸载 {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; 配合 Ticket 06 应用内静默覆盖升级：旧进程主动退出后，由安装包自动拉起新版本桌面端
Filename: "{app}\{#MyAppExeName}"; Flags: nowait skipifnotsilent runasoriginaluser; Check: ShouldAutoLaunchSilent

[Code]
function HasCmdLineSwitch(const SwitchName: string): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), SwitchName) = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function ShouldAutoLaunchSilent(): Boolean;
begin
  Result := not HasCmdLineSwitch('/NOAUTORUN');
end;

procedure InitializeWizard();
begin
  WizardForm.SelectDirBrowseLabel.Caption :=
    WizardForm.SelectDirBrowseLabel.Caption + #13#10 + #13#10 +
    ExpandConstant('{cm:SelectDirDataNote}');
end;

procedure WaitUntilFileUnlocked(const FilePath: string; MaxWaitMs: Integer);
var
  ProbePath: string;
  Elapsed: Integer;
begin
  if not FileExists(FilePath) then
    Exit;

  ProbePath := FilePath + '.mdr_lockcheck';
  Elapsed := 0;
  while Elapsed < MaxWaitMs do
  begin
    if RenameFile(FilePath, ProbePath) then
    begin
      RenameFile(ProbePath, FilePath);
      Exit;
    end;
    Sleep(250);
    Elapsed := Elapsed + 250;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): string;
begin
  Result := '';
  if WizardSilent() then
  begin
    WaitUntilFileUnlocked(ExpandConstant('{app}\{#MyAppExeName}'), 5000);
    WaitUntilFileUnlocked(ExpandConstant('{app}\{#MyBackendExeName}'), 5000);
  end;
end;

function HasAnyUserData(const AppDir, FallbackDir: string): Boolean;
begin
  Result :=
    FileExists(AddBackslash(AppDir) + 'config\user_config.yaml') or
    FileExists(AddBackslash(AppDir) + 'config\history.json') or
    DirExists(AddBackslash(AppDir) + 'modules') or
    DirExists(AddBackslash(AppDir) + 'templates') or
    DirExists(AddBackslash(AppDir) + 'diagnostics') or
    DirExists(FallbackDir);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  AppDir: string;
  FallbackDir: string;
  ShouldDeleteData: Boolean;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  AppDir := ExpandConstant('{app}');
  FallbackDir := ExpandConstant('{localappdata}\{#MyAppNameEn}');
  if not HasAnyUserData(AppDir, FallbackDir) then
    Exit;

  if UninstallSilent() then
  begin
    ShouldDeleteData := HasCmdLineSwitch('/PURGEDATA');
  end
  else
  begin
    ShouldDeleteData :=
      SuppressibleMsgBox(
        ExpandConstant('{cm:UninstallDeleteDataPrompt}'),
        mbConfirmation,
        MB_YESNO or MB_DEFBUTTON2,
        IDNO
      ) = IDYES;
  end;

  if ShouldDeleteData then
  begin
    DelTree(AddBackslash(AppDir) + 'config', True, True, True);
    DelTree(AddBackslash(AppDir) + 'modules', True, True, True);
    DelTree(AddBackslash(AppDir) + 'templates', True, True, True);
    DelTree(AddBackslash(AppDir) + 'diagnostics', True, True, True);
    RemoveDir(AppDir);
    if DirExists(FallbackDir) then
      DelTree(FallbackDir, True, True, True);
  end;
end;
