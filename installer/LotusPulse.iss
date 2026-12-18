#define App "LotusPulse"
#define AppUserModelId "blurxy.LotusPulse"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
#define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\LotusPulse"

[Setup]
AppId=LotusPulse
AppName={#App}
AppVersion={#AppVersion}
AppPublisher=blurxy
DefaultDirName={localappdata}\Programs\LotusPulse
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
UsePreviousTasks=no
CreateUninstallRegKey=no
CloseApplications=no
RestartApplications=no
SetupMutex=blurxy.LotusPulse.Setup
SetupIconFile=lotuspulse.ico
OutputDir=..\dist
OutputBaseFilename=LotusPulse-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: startatlogin; Description: "Start at login"
Name: cputemp; Description: "CPU temperature (requires admin)"; Flags: unchecked

[Files]
Source: "..\target\release\lotuspulse.exe"; DestName: "LotusPulseSetupControl.exe"; Flags: dontcopy
Source: "..\target\release\lotuspulse.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\lotuspulse-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\lotuspulse-cputemp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "lotuspulse.ico"; DestName: "lotuspulse-lotus.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\scripts\install-cputemp-task.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "..\scripts\uninstall-cputemp-task.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\LotusPulse"; Filename: "{app}\lotuspulse.exe"; Parameters: "--show"; WorkingDir: "{app}"; IconFilename: "{app}\lotuspulse-lotus.ico"; AppUserModelID: "{#AppUserModelId}"

[Registry]
Root: HKCU; Subkey: "{#RunKey}"; ValueType: string; ValueName: "{#App}"; ValueData: """{app}\lotuspulse.exe"""; Tasks: startatlogin; Flags: uninsdeletevalue
Root: HKCU; Subkey: "{#RunKey}"; ValueType: none; ValueName: "{#App}"; Tasks: not startatlogin; Flags: deletevalue uninsdeletevalue
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "DisplayName"; ValueData: "{#App}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "DisplayVersion"; ValueData: "{#AppVersion}"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "Publisher"; ValueData: "blurxy"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "InstallLocation"; ValueData: "{app}"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "DisplayIcon"; ValueData: "{app}\lotuspulse-lotus.ico"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "UninstallString"; ValueData: """{uninstallexe}"""
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: string; ValueName: "QuietUninstallString"; ValueData: """{uninstallexe}"" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: dword; ValueName: "EstimatedSize"; ValueData: "{#EstimatedKiB}"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: dword; ValueName: "NoModify"; ValueData: "1"
Root: HKCU; Subkey: "{#UninstallKey}"; ValueType: dword; ValueName: "NoRepair"; ValueData: "1"

[UninstallDelete]
Type: files; Name: "{app}\lotuspulse-mcp.prev-*.exe"

[Run]
Filename: "{app}\lotuspulse.exe"; Parameters: "--show"; Description: "Open LotusPulse"; WorkingDir: "{app}"; Flags: postinstall skipifsilent nowait runasoriginaluser
Filename: "{app}\lotuspulse.exe"; WorkingDir: "{app}"; Flags: postinstall skipifnotsilent nowait runasoriginaluser

[Code]
var
  RemoveData, RemoveCpuTask: Boolean;

procedure InitializeWizard;
var
  I: Integer;
  Arg: String;
begin
  for I := 1 to ParamCount do begin
    Arg := Uppercase(ParamStr(I));
    if (Pos('/TASKS=', Arg) = 1) or (Pos('/MERGETASKS=', Arg) = 1) then
      Exit;
  end;
  if RegKeyExists(HKCU, '{#UninstallKey}') and
     not RegValueExists(HKCU, '{#RunKey}', '{#App}') then
    WizardSelectTasks('');
end;

function StopTray(const Exe: String): Boolean;
var
  Code: Integer;
begin
  Result := Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

{ Agent sessions keep lotuspulse-mcp.exe open. Windows lets a running exe be renamed, so move it
  aside and let those sessions keep running; copies no longer in use are deleted here or on uninstall. }
procedure DeleteUnusedMcpCopies(const Dir: String);
var
  Found: TFindRec;
begin
  if FindFirst(Dir + 'lotuspulse-mcp.prev-*.exe', Found) then
    try
      repeat
        if not DeleteFile(Dir + Found.Name) then
          Log('Kept ' + Found.Name + ': still in use.');
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
end;

function MoveMcpAside: Boolean;
var
  Dir, Mcp: String;
begin
  Result := True;
  Dir := ExpandConstant('{app}\');
  Mcp := Dir + 'lotuspulse-mcp.exe';
  if FileExists(Mcp) then
    Result := RenameFile(Mcp, Dir + 'lotuspulse-mcp.prev-' +
      GetDateTimeString('yyyymmddhhnnss', #0, #0) + '.exe');
  DeleteUnusedMcpCopies(Dir);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Control: String;
begin
  Result := '';
  Control := ExpandConstant('{tmp}\LotusPulseSetupControl.exe');
  if not FileExists(Control) then
    ExtractTemporaryFile('LotusPulseSetupControl.exe');
  if not StopTray(Control) then
    Result := 'LotusPulse could not exit cleanly. Close its tray icon and retry setup.'
  else if not MoveMcpAside then
    Result := 'lotuspulse-mcp.exe could not be replaced. Close the agent sessions that use it and retry setup.';
end;

function RunElevatedCpuScript(const ScriptName: String): Boolean;
var
  Code: Integer;
  Path, PowerShell: String;
begin
  Path := ExpandConstant('{app}\scripts\') + ScriptName;
  PowerShell := ExpandConstant('{sysnative}\WindowsPowerShell\v1.0\powershell.exe');
  Result := ShellExec('runas', PowerShell,
    '-NoProfile -ExecutionPolicy Bypass -File "' + Path + '"',
    ExpandConstant('{app}'), SW_SHOW, ewWaitUntilTerminated, Code) and (Code = 0);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('cputemp') then
    if not RunElevatedCpuScript('install-cputemp-task.ps1') then
      SuppressibleMsgBox('The optional CPU temperature task was not installed.',
        mbError, MB_OK, IDOK);
end;

function CpuTaskExists: Boolean;
var
  Scheduler, Folder, Task: Variant;
begin
  Result := False;
  try
    Scheduler := CreateOleObject('Schedule.Service');
    Scheduler.Connect();
    Folder := Scheduler.GetFolder('\');
    Task := Folder.GetTask('LotusPulse CPU temperature');
    Result := Task.Name = 'LotusPulse CPU temperature';
  except
    Log('CPU temperature task lookup did not find an accessible task.');
  end;
end;

function InitializeUninstall: Boolean;
var
  Form: TSetupForm;
  DataChoice, CpuChoice: TNewCheckBox;
  ContinueButton, CancelButton: TNewButton;
begin
  Result := True;
  if UninstallSilent then
    Exit;

  Form := CreateCustomForm(420, 132, False, True);
  try
    Form.Caption := 'Uninstall LotusPulse';
    DataChoice := TNewCheckBox.Create(Form);
    DataChoice.Parent := Form;
    DataChoice.SetBounds(ScaleX(16), ScaleY(16), ScaleX(380), ScaleY(24));
    DataChoice.Caption := 'Remove my data (settings, samples and event history)';

    CpuChoice := TNewCheckBox.Create(Form);
    CpuChoice.Parent := Form;
    CpuChoice.SetBounds(ScaleX(16), ScaleY(44), ScaleX(380), ScaleY(24));
    CpuChoice.Caption := 'Remove CPU temperature task and sample (requires admin)';
    CpuChoice.Visible := CpuTaskExists;

    ContinueButton := TNewButton.Create(Form);
    ContinueButton.Parent := Form;
    ContinueButton.SetBounds(ScaleX(224), ScaleY(87), ScaleX(85), ScaleY(25));
    ContinueButton.Caption := 'Continue';
    ContinueButton.Default := True;
    ContinueButton.ModalResult := mrOk;

    CancelButton := TNewButton.Create(Form);
    CancelButton.Parent := Form;
    CancelButton.SetBounds(ScaleX(320), ScaleY(87), ScaleX(85), ScaleY(25));
    CancelButton.Caption := 'Cancel';
    CancelButton.Cancel := True;
    CancelButton.ModalResult := mrCancel;

    Result := Form.ShowModal = mrOk;
    RemoveData := DataChoice.Checked;
    RemoveCpuTask := CpuChoice.Visible and CpuChoice.Checked;
  finally
    Form.Free;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    if not StopTray(ExpandConstant('{app}\lotuspulse.exe')) then begin
      SuppressibleMsgBox('LotusPulse could not exit cleanly. Close its tray icon and retry uninstall.',
        mbError, MB_OK, IDOK);
      Abort;
    end;
    if RemoveCpuTask and not RunElevatedCpuScript('uninstall-cputemp-task.ps1') then
      SuppressibleMsgBox('The optional CPU temperature task was kept.',
        mbError, MB_OK, IDOK);
  end;
  if (CurUninstallStep = usPostUninstall) and RemoveData then
    if not DelTree(ExpandConstant('{localappdata}\LotusPulse'), True, True, True) then
      SuppressibleMsgBox('Some LotusPulse data could not be removed.',
        mbError, MB_OK, IDOK);
end;
