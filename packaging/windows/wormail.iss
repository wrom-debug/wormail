; wormail Windows 安装包 —— Inno Setup 6 脚本
; 由 .github/workflows/windows-installer.yml 调用：
;   ISCC.exe /DAppVersion=1.2.7.1 /DStageDir=<绝对路径> /DOutputDir=<绝对路径> packaging\windows\wormail.iss
; 也可以在有 Inno Setup 的 Windows 上直接编译本文件（缺省参数见下）。

#ifndef AppVersion
  #define AppVersion "1.2.7.1"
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
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "立即启动 {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 卸载前先结束正在运行的实例，否则 exe 被占用删不掉
Filename: "taskkill.exe"; Parameters: "/IM {#AppExeName} /F"; Flags: runhidden; RunOnceId: "KillWormail"

[Code]
var
  KeepLocalData: Boolean;
  ConfiguredDataDir: String;
  DataDirPage: TInputDirWizardPage;
  ResetDataDirBtn: TNewButton;

function DefaultDataDir(): String;
begin
  Result := ExpandConstant('{localappdata}\wormail');
end;

{ 校验数据目录：绝对路径、非用户主目录、可创建且可写 }
function ValidateDataDir(Dir: String; var Reason: String): Boolean;
var
  Probe: String;
  HomeDir: String;
begin
  Dir := Trim(Dir);
  Reason := '';
  Result := False;
  if Dir = '' then
  begin
    Reason := '数据目录不能为空。';
    Exit;
  end;
  { 必须是绝对路径：C:\ 开头或 UNC \\ 开头 }
  if (Length(Dir) <= 3) or
     ((Copy(Dir, 2, 1) <> ':') and (Copy(Dir, 1, 2) <> '\\')) then
  begin
    Reason := '请输入绝对路径（例如默认的 ' + DefaultDataDir() + '），不能是“relative\data”这种相对路径。';
    Exit;
  end;
  HomeDir := GetEnv('USERPROFILE');
  if (HomeDir <> '') and SameText(Dir, HomeDir) then
  begin
    Reason := '不能把用户主目录（' + HomeDir + '）直接作为数据目录。';
    Exit;
  end;
  if not ForceDirectories(Dir) then
  begin
    Reason := '无法创建目录：' + #13#10 + Dir + #13#10#13#10 +
      '请换一个你有写入权限的位置，或点击下方“恢复默认”（' + DefaultDataDir() + '）。';
    Exit;
  end;
  Probe := Dir;
  if Copy(Probe, Length(Probe), 1) <> '\' then
    Probe := Probe + '\';
  Probe := Probe + '.wormail-write-test';
  if not SaveStringToFile(Probe, '1', False) then
  begin
    Reason := '无法写入该目录：' + #13#10 + Dir + #13#10#13#10 +
      '常见原因：选到了 C:\Program Files 等受保护目录，或当前用户没有该文件夹的写入权限。' + #13#10 +
      '请换一个可写目录，或点击下方“恢复默认”（' + DefaultDataDir() + '）。';
    Exit;
  end;
  DeleteFile(Probe);
  Result := True;
end;

procedure ResetDataDir(Sender: TObject);
begin
  DataDirPage.Values[0] := DefaultDataDir();
end;

procedure InitializeWizard;
begin
  { 用 TInputDirWizardPage：自带“浏览”按钮，和安装目录选择页一致 }
  DataDirPage := CreateInputDirPage(wpSelectDir,
    '数据目录', '选择邮件与数据的存放位置',
    '邮件、账户、密码、日志都会保存在这里。直接使用默认值即可；也可以点“浏览”改到 D 盘等可写位置。',
    False, '');
  DataDirPage.Add('数据目录：');
  DataDirPage.Values[0] := DefaultDataDir();

  { 在输入框下方加一个“恢复默认”按钮，防止用户选到不可写目录后不知道填什么 }
  ResetDataDirBtn := TNewButton.Create(WizardForm);
  ResetDataDirBtn.Parent := DataDirPage.Surface;
  ResetDataDirBtn.Caption := '恢复默认';
  ResetDataDirBtn.OnClick := @ResetDataDir;
  ResetDataDirBtn.Left := DataDirPage.Edits[0].Left;
  ResetDataDirBtn.Top := DataDirPage.Edits[0].Top + DataDirPage.Edits[0].Height + ScaleY(10);
  ResetDataDirBtn.Width := ScaleX(100);
  ResetDataDirBtn.Height := ScaleY(25);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Reason: String;
begin
  Result := True;
  if (DataDirPage <> nil) and (CurPageID = DataDirPage.ID) then
  begin
    if not ValidateDataDir(DataDirPage.Values[0], Reason) then
    begin
      if MsgBox(Reason + #13#10#13#10 +
        '是否恢复为默认数据目录（' + DefaultDataDir() + '）？', mbError, MB_YESNO) = IDYES then
        DataDirPage.Values[0] := DefaultDataDir();
      Result := False;
    end;
  end;
end;

{ 文件安装完后：写入 config.json（安装器只做一次，运行时以 config 为准）
  并把选定的数据目录镜像到 HKCU，供卸载时安全定位（避免读 UTF-8 路径乱码） }
procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  DataDir: String;
begin
  if CurStep = ssPostInstall then
  begin
    if DataDirPage <> nil then
      DataDir := Trim(DataDirPage.Values[0])
    else
      DataDir := ExpandConstant('{localappdata}\wormail');
    RegWriteStringValue(HKCU, 'Software\wormail', 'DataDir', DataDir);
    Exec(ExpandConstant('{app}\wormail.exe'),
      '--init-config --data-dir "' + DataDir + '" --install-dir "' + ExpandConstant('{app}') + '"',
      '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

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
  Form := CreateCustomForm(430, 190, False, True);
  try
    Form.Caption := '卸载 wormail';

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
    Body.Height := ScaleY(64);
    Body.AutoSize := False;
    Body.WordWrap := True;
    Body.Caption := '程序文件会被删除。' + #13#10 +
      '下一步可以选择是否保留本地数据（邮件、账户、密码、日志）。' + #13#10 +
      '任何时候点「取消」都会放弃卸载。';

    CancelBtn := TNewButton.Create(Form);
    CancelBtn.Parent := Form;
    CancelBtn.Caption := '取消';
    CancelBtn.ModalResult := mrCancel;
    CancelBtn.Cancel := True;
    CancelBtn.Default := True;
    CancelBtn.Width := ScaleX(90);
    CancelBtn.Height := ScaleY(25);
    CancelBtn.Left := Form.ClientWidth - ScaleX(20) - CancelBtn.Width;
    CancelBtn.Top := Form.ClientHeight - ScaleY(18) - CancelBtn.Height;

    UninstallBtn := TNewButton.Create(Form);
    UninstallBtn.Parent := Form;
    UninstallBtn.Caption := '卸载';
    UninstallBtn.ModalResult := mrOk;
    UninstallBtn.Width := ScaleX(90);
    UninstallBtn.Height := ScaleY(25);
    UninstallBtn.Left := CancelBtn.Left - ScaleX(8) - UninstallBtn.Width;
    UninstallBtn.Top := CancelBtn.Top;

    if Form.ShowModal() = mrOk then
      Result := True;
  finally
    Form.Free();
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
  Form := CreateCustomForm(460, 250, False, True);
  try
    Form.Caption := '卸载 wormail';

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
    KeepRadio.Top := ScaleY(100);
    KeepRadio.Width := Form.ClientWidth - ScaleX(40);
    KeepRadio.Caption := '保留本地数据（重新安装后可以继续使用）';
    KeepRadio.Checked := True;

    DeleteRadio := TNewRadioButton.Create(Form);
    DeleteRadio.Parent := Form;
    DeleteRadio.Left := ScaleX(20);
    DeleteRadio.Top := ScaleY(128);
    DeleteRadio.Width := Form.ClientWidth - ScaleX(40);
    DeleteRadio.Caption := '删除全部本地数据（不可恢复）';

    CancelBtn := TNewButton.Create(Form);
    CancelBtn.Parent := Form;
    CancelBtn.Caption := '取消';
    CancelBtn.ModalResult := mrCancel;
    CancelBtn.Cancel := True;
    CancelBtn.Width := ScaleX(90);
    CancelBtn.Height := ScaleY(25);
    CancelBtn.Left := Form.ClientWidth - ScaleX(20) - CancelBtn.Width;
    CancelBtn.Top := Form.ClientHeight - ScaleY(18) - CancelBtn.Height;

    OkBtn := TNewButton.Create(Form);
    OkBtn.Parent := Form;
    OkBtn.Caption := '确定';
    OkBtn.ModalResult := mrOk;
    OkBtn.Default := True;
    OkBtn.Width := ScaleX(90);
    OkBtn.Height := ScaleY(25);
    OkBtn.Left := CancelBtn.Left - ScaleX(8) - OkBtn.Width;
    OkBtn.Top := CancelBtn.Top;

    if Form.ShowModal() = mrOk then
    begin
      KeepLocalData := KeepRadio.Checked;
      Result := True;
    end;
  finally
    Form.Free();
  end;
end;

function InitializeUninstall(): Boolean;
begin
  KeepLocalData := True;  { 默认保留 }

  { 优先用安装时镜像的数据目录；没有则用默认位置 }
  if not RegQueryStringValue(HKCU, 'Software\wormail', 'DataDir', ConfiguredDataDir) then
    ConfiguredDataDir := ExpandConstant('{localappdata}\wormail');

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
  DataDir, StandardDataDir, ConfigDir, Locations: String;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  if KeepLocalData then
    Exit;

  StandardDataDir := ExpandConstant('{localappdata}\wormail');
  ConfigDir := ExpandConstant('{userappdata}\wormail');
  DataDir := ConfiguredDataDir;

  { 配置目录（config.json）直接删除 }
  DelTree(ConfigDir, True, True, True);

  Locations := '';
  { 数据目录：危险路径拒绝，且只删“看起来是 wormail 数据”的目录 }
  if DataDir <> '' then
  begin
    if (Length(DataDir) <= 3) or
       SameText(DataDir, GetEnv('USERPROFILE')) or
       SameText(DataDir, ExpandConstant('{app}')) or
       SameText(DataDir, ExpandConstant('{localappdata}')) or
       SameText(DataDir, ExpandConstant('{userappdata}')) then
    begin
      Locations := Locations + '  ' + DataDir + '（危险路径，已跳过）' + #13#10;
    end
    else if DirExists(DataDir) then
    begin
      if FileExists(DataDir + '\wormail.db') or FileExists(DataDir + '\crypto.key') then
        DelTree(DataDir, True, True, True)
      else
        Locations := Locations + '  ' + DataDir + '（不是 wormail 数据，已跳过）' + #13#10;
    end;
  end;

  { 默认位置（若与自定义位置不同）也清理 }
  if not SameText(DataDir, StandardDataDir) then
    DelTree(StandardDataDir, True, True, True);

  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\wormail');

  Locations := Locations;
  if (Locations <> '') or DirExists(ConfigDir) then
    MsgBox(
      '部分数据目录未能删除（可能仍被占用或不是 wormail 数据）：' + #13#10 + Locations,
      mbError, MB_OK);
end;
