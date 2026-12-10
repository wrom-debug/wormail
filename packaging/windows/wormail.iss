; wormail Windows 安装包 —— Inno Setup 6 脚本
; 由 .github/workflows/windows-installer.yml 调用：
;   ISCC.exe /DAppVersion=1.2.0 /DStageDir=<绝对路径> /DOutputDir=<绝对路径> packaging\windows\wormail.iss
; 也可以在有 Inno Setup 的 Windows 上直接编译本文件（缺省参数见下）。

#ifndef AppVersion
  #define AppVersion "1.2.2"
#endif
#ifndef StageDir
  #define StageDir "..\..\dist\stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppName "wormail"
#define AppExeName "wormail.exe"
#define AppPublisher "wormail"
; 固定 GUID：保证升级安装能覆盖旧版本，而不是装出两份
#define AppId "{{6F2B1C9E-3A7D-4C58-9E21-8B4D5A0F7C31}"

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
; 装到当前用户目录：不需要管理员权限、不弹 UAC
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; Rust 1.98 起只支持 Windows 10/11
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=wormail-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupLogging=yes
AllowNoIcons=yes
UninstallDisplayName={#AppName} {#AppVersion}
; 安装包自己的图标
SetupIconFile=wormail.ico
UninstallDisplayIcon={app}\{#AppExeName}

[Languages]
Name: "chinesesimplified"; MessagesFile: "ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "立即启动 {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 卸载前先结束正在运行的实例，否则 exe 被占用删不掉
Filename: "taskkill.exe"; Parameters: "/IM {#AppExeName} /F"; Flags: runhidden; RunOnceId: "KillWormail"

[Code]
var
  DeleteDataCheckBox: TNewCheckBox;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  { 覆盖安装时同样要先结束正在运行的实例 }
  Exec('taskkill.exe', '/IM wormail.exe /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  Result := True;
  { 在卸载进度窗口上加一个「同时删除数据」的勾选项，而不是弹窗问 }
  try
    DeleteDataCheckBox := TNewCheckBox.Create(UninstallProgressForm);
    DeleteDataCheckBox.Parent := UninstallProgressForm;
    DeleteDataCheckBox.Left := ScaleX(16);
    DeleteDataCheckBox.Top := ScaleY(56);
    DeleteDataCheckBox.Width := UninstallProgressForm.ClientWidth - ScaleX(32);
    DeleteDataCheckBox.Height := ScaleY(18);
    DeleteDataCheckBox.Anchors := [akLeft, akTop, akRight];
    DeleteDataCheckBox.Caption := '卸载后同时删除本地数据（邮件、账户、密码、日志）';
    DeleteDataCheckBox.Checked := False;
  except
    { 静默卸载或旧版 Inno 上建不出来：保持默认「保留数据」 }
    DeleteDataCheckBox := nil;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  AppDataDir, UserDataDir, ConfigDir, Locations: String;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  { 没有勾选框（静默卸载）或用户没勾 → 保留数据 }
  if DeleteDataCheckBox = nil then
    Exit;
  if not DeleteDataCheckBox.Checked then
    Exit;

  { 数据可能在两个地方：安装目录\data（便携模式）或 %LOCALAPPDATA%\wormail }
  AppDataDir := ExpandConstant('{app}\data');
  UserDataDir := ExpandConstant('{localappdata}\wormail');
  ConfigDir := ExpandConstant('{userappdata}\wormail');

  DelTree(AppDataDir, True, True, True);
  DelTree(UserDataDir, True, True, True);
  DelTree(ConfigDir, True, True, True);

  if DirExists(AppDataDir) or DirExists(UserDataDir) then
  begin
    Locations := '';
    if DirExists(AppDataDir) then
      Locations := Locations + '  ' + AppDataDir + #13#10;
    if DirExists(UserDataDir) then
      Locations := Locations + '  ' + UserDataDir + #13#10;
    { 只有删除失败才提示，正常路径不打扰用户 }
    MsgBox(
      '部分数据目录未能删除（可能仍被占用）：' + #13#10 + Locations,
      mbError, MB_OK);
  end;
end;
