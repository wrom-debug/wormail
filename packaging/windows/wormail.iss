; wormail Windows 安装包 —— Inno Setup 6 脚本
; 由 .github/workflows/windows-installer.yml 调用：
;   ISCC.exe /DAppVersion=1.2.3 /DStageDir=<绝对路径> /DOutputDir=<绝对路径> packaging\windows\wormail.iss
; 也可以在有 Inno Setup 的 Windows 上直接编译本文件（缺省参数见下）。

#ifndef AppVersion
  #define AppVersion "1.2.3"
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
  KeepLocalData: Boolean;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  { 覆盖安装时同样要先结束正在运行的实例 }
  Exec('taskkill.exe', '/IM wormail.exe /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

{ 第一个界面：确认卸载。点「取消」= 直接关闭卸载程序 }
function AskUninstallConfirmed: Boolean;
var
  Form: TSetupForm;
  Head, Body: TNewStaticText;
  UninstallBtn, CancelBtn: TNewButton;
begin
  Result := False;
  Form := CreateCustomForm();
  try
    Form.Caption := '卸载 wormail';
    Form.BorderStyle := bsDialog;
    Form.Position := poScreenCenter;
    Form.ClientWidth := ScaleX(430);
    Form.ClientHeight := ScaleY(180);

    Head := TNewStaticText.Create(Form);
    Head.Parent := Form;
    Head.Left := ScaleX(20);
    Head.Top := ScaleY(18);
    Head.Width := Form.ClientWidth - ScaleX(40);
    Head.AutoSize := False;
    Head.Caption := '确定要卸载 wormail 吗？';
    Head.Font.Size := 12;
    Head.Font.Style := [fsBold];

    Body := TNewStaticText.Create(Form);
    Body.Parent := Form;
    Body.Left := ScaleX(20);
    Body.Top := ScaleY(56);
    Body.Width := Form.ClientWidth - ScaleX(40);
    Body.Height := ScaleY(60);
    Body.AutoSize := False;
    Body.WordWrap := True;
    Body.Caption := '程序文件会被删除。' + #13#10 +
      '下一步可以选择是否保留本地数据（邮件、账户、密码、日志）。' + #13#10 +
      '任何时候点「取消」都会放弃卸载。';

    CancelBtn := TNewButton.Create(Form);
    CancelBtn.Parent := Form;
    CancelBtn.Caption := '取消';
    CancelBtn.ModalResult := mrCancel;
    CancelBtn.Width := ScaleX(90);
    CancelBtn.Left := Form.ClientWidth - ScaleX(20) - CancelBtn.Width;
    CancelBtn.Top := Form.ClientHeight - ScaleY(18) - CancelBtn.Height;
    CancelBtn.Default := True;

    UninstallBtn := TNewButton.Create(Form);
    UninstallBtn.Parent := Form;
    UninstallBtn.Caption := '卸载';
    UninstallBtn.ModalResult := mrOk;
    UninstallBtn.Width := ScaleX(90);
    UninstallBtn.Left := CancelBtn.Left - ScaleX(8) - UninstallBtn.Width;
    UninstallBtn.Top := CancelBtn.Top;

    Form.ShowModal;
    Result := Form.ModalResult = mrOk;
  finally
    Form.Free;
  end;
end;

{ 第二个界面：本地数据保留还是删除。点「取消」同样放弃卸载 }
function AskLocalDataChoice: Boolean;
var
  Form: TSetupForm;
  Head, Body: TNewStaticText;
  KeepRadio, DeleteRadio: TNewRadioButton;
  OkBtn, CancelBtn: TNewButton;
begin
  Result := False;
  Form := CreateCustomForm();
  try
    Form.Caption := '卸载 wormail';
    Form.BorderStyle := bsDialog;
    Form.Position := poScreenCenter;
    Form.ClientWidth := ScaleX(460);
    Form.ClientHeight := ScaleY(240);

    Head := TNewStaticText.Create(Form);
    Head.Parent := Form;
    Head.Left := ScaleX(20);
    Head.Top := ScaleY(18);
    Head.Width := Form.ClientWidth - ScaleX(40);
    Head.AutoSize := False;
    Head.Caption := '本地数据怎么处理？';
    Head.Font.Size := 12;
    Head.Font.Style := [fsBold];

    Body := TNewStaticText.Create(Form);
    Body.Parent := Form;
    Body.Left := ScaleX(20);
    Body.Top := ScaleY(52);
    Body.Width := Form.ClientWidth - ScaleX(40);
    Body.Height := ScaleY(36);
    Body.AutoSize := False;
    Body.WordWrap := True;
    Body.Caption := '本地数据包括邮件、账户与已保存的密码、通讯录、设置和日志。';

    KeepRadio := TNewRadioButton.Create(Form);
    KeepRadio.Parent := Form;
    KeepRadio.Left := ScaleX(20);
    KeepRadio.Top := ScaleY(98);
    KeepRadio.Width := Form.ClientWidth - ScaleX(40);
    KeepRadio.Caption := '保留本地数据（重新安装后可以继续使用）';
    KeepRadio.Checked := True;

    DeleteRadio := TNewRadioButton.Create(Form);
    DeleteRadio.Parent := Form;
    DeleteRadio.Left := ScaleX(20);
    DeleteRadio.Top := ScaleY(126);
    DeleteRadio.Width := Form.ClientWidth - ScaleX(40);
    DeleteRadio.Caption := '删除全部本地数据（不可恢复）';

    CancelBtn := TNewButton.Create(Form);
    CancelBtn.Parent := Form;
    CancelBtn.Caption := '取消';
    CancelBtn.ModalResult := mrCancel;
    CancelBtn.Width := ScaleX(90);
    CancelBtn.Left := Form.ClientWidth - ScaleX(20) - CancelBtn.Width;
    CancelBtn.Top := Form.ClientHeight - ScaleY(18) - CancelBtn.Height;

    OkBtn := TNewButton.Create(Form);
    OkBtn.Parent := Form;
    OkBtn.Caption := '确定';
    OkBtn.ModalResult := mrOk;
    OkBtn.Width := ScaleX(90);
    OkBtn.Left := CancelBtn.Left - ScaleX(8) - OkBtn.Width;
    OkBtn.Top := CancelBtn.Top;
    OkBtn.Default := True;

    Form.ShowModal;
    if Form.ModalResult = mrOk then
    begin
      KeepLocalData := KeepRadio.Checked;
      Result := True;
    end;
  finally
    Form.Free;
  end;
end;

function InitializeUninstall(): Boolean;
begin
  KeepLocalData := True;  { 默认保留 }

  { 静默卸载不弹界面，按默认「保留数据」处理 }
  if UninstallSilent then
  begin
    Result := True;
    Exit;
  end;

  if not AskUninstallConfirmed then
  begin
    Result := False;      { 直接关闭卸载程序 }
    Exit;
  end;

  if not AskLocalDataChoice then
  begin
    Result := False;      { 同样放弃卸载 }
    Exit;
  end;

  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  AppDataDir, UserDataDir, ConfigDir, Locations: String;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  if KeepLocalData then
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
    MsgBox(
      '部分数据目录未能删除（可能仍被占用）：' + #13#10 + Locations,
      mbError, MB_OK);
  end;
end;
