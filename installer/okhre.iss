; SPDX-License-Identifier: GPL-3.0-or-later
;
; Okhre Stack's installer, for the current user only, without admin rights.
; .github/workflows/release.yml builds it with Inno Setup 7:
;   ISCC -dAppVersion=<x.y.z> -dSourceDir=<folder holding the programs> installer\okhre.iss

#ifndef AppVersion
  #error Pass -dAppVersion=<the workspace's version>
#endif
#ifndef SourceDir
  #error Pass -dSourceDir=<the folder holding the programs and the licences>
#endif

#define Images "images\"

[Setup]
AppId={{9CDF9356-3256-4752-A324-5C65A2B63D28}
AppName=Okhre Stack
AppVersion={#AppVersion}
AppVerName=Okhre Stack {#AppVersion}
AppPublisher=ItsGaiJ
AppPublisherURL=https://github.com/ItsGaiJ/okhre-stack
AppSupportURL=https://github.com/ItsGaiJ/okhre-stack/issues
AppUpdatesURL=https://github.com/ItsGaiJ/okhre-stack/releases
AppCopyright=Copyright © 2026 ItsGaiJ
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Okhre Stack
VersionInfoDescription=Okhre Stack setup
SetupArchitecture=x64
MinVersion=10.0
PrivilegesRequired=lowest
; A short path with no user name in it; the code below checks the folder.
DefaultDirName={sd}\Okhre
DirExistsWarning=no
DisableProgramGroupPage=yes
UsePreviousAppDir=yes
; The code stops Okhre's window and agent first and starts them again after;
; Windows' Restart Manager only closes what is still left.
CloseApplications=yes
RestartApplications=no
ShowLanguageDialog=auto
WizardStyle=modern dynamic
WizardImageFile={#Images}wizard-202.png,{#Images}wizard-269.png,{#Images}wizard-336.png,{#Images}wizard-403.png,{#Images}wizard-430.png,{#Images}wizard-534.png
WizardSmallImageFile={#Images}logo-58.png,{#Images}logo-77.png,{#Images}logo-97.png,{#Images}logo-116.png,{#Images}logo-124.png,{#Images}logo-143.png,{#Images}logo-159.png
WizardSmallImageFileDynamicDark={#Images}logo-dark-58.png,{#Images}logo-dark-77.png,{#Images}logo-dark-97.png,{#Images}logo-dark-116.png,{#Images}logo-dark-124.png,{#Images}logo-dark-143.png,{#Images}logo-dark-159.png
SetupIconFile=..\assets\okhre.ico
UninstallDisplayIcon={app}\okhre-gui.exe
UninstallDisplayName=Okhre Stack
OutputBaseFilename=okhre-stack-{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
en.PathNotPlain=Okhre cannot run in %1: choose a folder whose path has only letters A–Z, digits, spaces and punctuation, such as C:\Okhre.
fr.PathNotPlain=Okhre ne peut pas fonctionner dans %1 : choisissez un dossier dont le chemin n'a que des lettres A–Z, des chiffres, des espaces et de la ponctuation, comme C:\Okhre.
en.FolderNotEmpty=%1 already holds other files. Choose an empty folder, or the folder of an earlier Okhre Stack.
fr.FolderNotEmpty=%1 contient déjà d'autres fichiers. Choisissez un dossier vide, ou celui d'une installation précédente d'Okhre Stack.
en.CannotCreate=Okhre could not create %1.
fr.CannotCreate=Okhre n'a pas pu créer %1.
en.CannotProtect=Okhre could not keep %1 to you, administrators and Windows, so it removed the folder. Run Setup again and choose another folder.
fr.CannotProtect=Okhre n'a pas pu réserver %1 à vous, aux administrateurs et à Windows : il a supprimé le dossier. Relancez l'installation et choisissez un autre dossier.
en.WindowStillOpen=Okhre Stack's window did not close. Choose Quit in the menu of its icon in the notification area, then run Setup again.
fr.WindowStillOpen=La fenêtre d'Okhre Stack ne s'est pas fermée. Choisissez Quitter dans le menu de son icône, dans la zone de notification, puis relancez l'installation.
en.AgentStillRunning=Okhre Stack's agent did not stop. Run okhre agent stop in %1, then run Setup again.
fr.AgentStillRunning=L'agent d'Okhre Stack ne s'est pas arrêté. Lancez okhre agent stop dans %1, puis relancez l'installation.
en.KeepPrograms=Okhre could not take back everything it put outside its folder, for example because a Windows prompt was refused.%n%nRemove the programs anyway? If you keep them, run this uninstaller again later to take back the rest.
fr.KeepPrograms=Okhre n'a pas pu reprendre tout ce qu'il a mis hors de son dossier, par exemple parce qu'une demande de Windows a été refusée.%n%nSupprimer quand même les programmes ? Si vous les gardez, relancez cette désinstallation plus tard pour reprendre le reste.
en.ProgramsRemoved=Okhre Stack's programs are removed. The settings, the installed versions and the databases stay in %1 unless you tick the box.
fr.ProgramsRemoved=Les programmes d'Okhre Stack sont supprimés. Les réglages, les versions installées et les bases de données restent dans %1, sauf si vous cochez la case.
en.DeleteData=Also delete the settings, the installed versions and the databases in %1
fr.DeleteData=Supprimer aussi les réglages, les versions installées et les bases de données dans %1

[Files]
; Run from the temporary folder before the others are copied: it makes the
; new folder private (see PrepareToInstall).
Source: "{#SourceDir}\okhre.exe"; Flags: dontcopy
Source: "{#SourceDir}\okhre.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\okhre-agent.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\okhre-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\okhre-helper.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\okhre-shim.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\Okhre Stack"; Filename: "{app}\okhre-gui.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Okhre Stack"; Filename: "{app}\okhre-gui.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\okhre-gui.exe"; Description: "{cm:LaunchProgram,Okhre Stack}"; Flags: nowait postinstall skipifsilent; Check: OfferToStart

[Code]
var
  Folder: String;
  CreatedFolder: Boolean;
  Installed: Boolean;
  WindowWasRunning: Boolean;
  AgentWasRunning: Boolean;
  DeleteBox: TNewCheckBox;

{ Task 1's rule: MySQL, PHP and nginx break on any other character. }
function IsPlainPath(const Path: String): Boolean;
var
  I: Integer;
begin
  Result := Path <> '';
  for I := 1 to Length(Path) do
    if (Ord(Path[I]) < 32) or (Ord(Path[I]) > 126) then
      Result := False;
end;

function IsEmptyFolder(const Path: String): Boolean;
var
  Found: TFindRec;
begin
  Result := True;
  if FindFirst(AddBackslash(Path) + '*', Found) then
  begin
    try
      repeat
        if (Found.Name <> '.') and (Found.Name <> '..') then
          Result := False;
      until (not Result) or (not FindNext(Found));
    finally
      FindClose(Found);
    end;
  end;
end;

{ The programs of an earlier install, or the settings an uninstall kept. }
function IsOkhreRoot(const Path: String): Boolean;
begin
  Result := FileExists(AddBackslash(Path) + 'okhre-agent.exe')
    or FileExists(AddBackslash(Path) + 'etc\app.toml');
end;

function FolderProblem(const Path: String): String;
begin
  Result := '';
  if not IsPlainPath(Path) then
    Result := FmtMessage(CustomMessage('PathNotPlain'), [Path])
  else if DirExists(Path) and not IsEmptyFolder(Path) and not IsOkhreRoot(Path) then
    Result := FmtMessage(CustomMessage('FolderNotEmpty'), [Path]);
end;

{ One argument for a Rust program: a backslash before the closing quote
  would escape it. }
function Quoted(const Path: String): String;
begin
  Result := Path;
  if (Result <> '') and (Result[Length(Result)] = '\') then
    Result := Result + '\';
  Result := '"' + Result + '"';
end;

function WqlString(const Text: String): String;
begin
  Result := Text;
  StringChangeEx(Result, '\', '\\', True);
  StringChangeEx(Result, '''', '\''', True);
  Result := '''' + Result + '''';
end;

{ Whether this user runs the program at Path. }
function IsRunning(const Path: String): Boolean;
var
  Locator, Service, Found: Variant;
begin
  Result := False;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Found := Service.ExecQuery('SELECT ProcessId FROM Win32_Process WHERE ExecutablePath = ' + WqlString(Path));
    Result := Found.Count > 0;
  except
    Log('Cannot list the processes: ' + GetExceptionMessage);
  end;
end;

{ Waits until it ends; -1 when it cannot start. }
function RunHidden(const Path, Params: String): Integer;
begin
  if not Exec(Path, Params, ExtractFileDir(Path), SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
  Log(Format('%s %s: exit code %d', [Path, Params, Result]));
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Problem: String;
begin
  Result := True;
  if CurPageID = wpSelectDir then
  begin
    Problem := FolderProblem(WizardDirValue);
    if Problem <> '' then
    begin
      SuppressibleMsgBox(Problem, mbError, MB_OK, IDOK);
      Result := False;
    end;
  end;
end;

{ Over an earlier install: closes this folder's window and stops its agent,
  each only if it runs. A new folder: creates it and keeps it to the user,
  Administrators and SYSTEM before anything is written in it. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Folder := ExpandConstant('{app}');
  Result := FolderProblem(Folder);
  if Result <> '' then
    Exit;
  if DirExists(Folder) then
  begin
    WindowWasRunning := IsRunning(Folder + '\okhre-gui.exe');
    if WindowWasRunning then
    begin
      RunHidden(Folder + '\okhre-gui.exe', '--quit');
      if IsRunning(Folder + '\okhre-gui.exe') then
      begin
        Result := CustomMessage('WindowStillOpen');
        Exit;
      end;
    end;
    AgentWasRunning := IsRunning(Folder + '\okhre-agent.exe');
    if AgentWasRunning then
    begin
      RunHidden(Folder + '\okhre.exe', 'agent stop');
      if IsRunning(Folder + '\okhre-agent.exe') then
        Result := FmtMessage(CustomMessage('AgentStillRunning'), [Folder]);
    end;
  end
  else
  begin
    if not ForceDirectories(Folder) then
    begin
      Result := FmtMessage(CustomMessage('CannotCreate'), [Folder]);
      Exit;
    end;
    CreatedFolder := True;
    ExtractTemporaryFile('okhre.exe');
    if RunHidden(ExpandConstant('{tmp}\okhre.exe'), 'protect-folder ' + Quoted(Folder)) <> 0 then
    begin
      RemoveDir(Folder);
      CreatedFolder := False;
      Result := FmtMessage(CustomMessage('CannotProtect'), [Folder]);
    end;
  end;
end;

{ What was running runs again: the agent at once, the window when Setup
  ends (in the notification area only, when Setup ran silently). }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    Installed := True;
    if AgentWasRunning then
      RunHidden(Folder + '\okhre.exe', 'agent start');
  end;
  if (CurStep = ssDone) and WindowWasRunning then
  begin
    if WizardSilent then
      Exec(Folder + '\okhre-gui.exe', '--tray', Folder, SW_SHOWNORMAL, ewNoWait, Code)
    else
      Exec(Folder + '\okhre-gui.exe', '', Folder, SW_SHOWNORMAL, ewNoWait, Code);
  end;
end;

function OfferToStart: Boolean;
begin
  Result := not WindowWasRunning;
end;

procedure DeinitializeSetup;
begin
  if CreatedFolder and not Installed then
    RemoveDir(Folder);
end;

{ The folders Okhre's agent writes in its root (core::layout). }
function DataFolders: TArrayOfString;
begin
  SetArrayLength(Result, 8);
  Result[0] := 'etc';
  Result[1] := 'bin';
  Result[2] := 'data';
  Result[3] := 'certs';
  Result[4] := 'logs';
  Result[5] := 'run';
  Result[6] := 'temp';
  Result[7] := 'downloads';
end;

function HasData(const Path: String): Boolean;
var
  Names: TArrayOfString;
  I: Integer;
begin
  Result := False;
  Names := DataFolders;
  for I := 0 to GetArrayLength(Names) - 1 do
    if DirExists(AddBackslash(Path) + Names[I]) then
      Result := True;
end;

procedure DeleteData(const Path: String);
var
  Names: TArrayOfString;
  I: Integer;
begin
  Names := DataFolders;
  for I := 0 to GetArrayLength(Names) - 1 do
    DelTree(AddBackslash(Path) + Names[I], True, True, True);
end;

{ The box's own caption cannot wrap a long path: its label sits beside it. }
procedure DeleteLabelClick(Sender: TObject);
begin
  DeleteBox.Checked := not DeleteBox.Checked;
end;

{ One box, unticked: deleting the data needs a tick that names the databases. }
function ChoseToDeleteData(const Path: String): Boolean;
var
  Form: TSetupForm;
  Text: TNewStaticText;
  BoxLabel: TNewStaticText;
  Button: TNewButton;
begin
  Result := False;
  Form := CreateCustomForm(440, 160, False, False);
  try
    Form.Caption := 'Okhre Stack';
    Text := TNewStaticText.Create(Form);
    Text.Parent := Form;
    Text.Left := ScaleX(16);
    Text.Top := ScaleY(16);
    Text.Width := Form.ClientWidth - ScaleX(32);
    Text.WordWrap := True;
    Text.AutoSize := True;
    Text.Caption := FmtMessage(CustomMessage('ProgramsRemoved'), [Path]);

    DeleteBox := TNewCheckBox.Create(Form);
    DeleteBox.Parent := Form;
    DeleteBox.Left := ScaleX(16);
    DeleteBox.Top := Text.Top + Text.Height + ScaleY(14);
    DeleteBox.Width := ScaleX(18);
    DeleteBox.Height := ScaleY(18);
    DeleteBox.Checked := False;

    BoxLabel := TNewStaticText.Create(Form);
    BoxLabel.Parent := Form;
    BoxLabel.Left := DeleteBox.Left + DeleteBox.Width + ScaleX(4);
    BoxLabel.Top := DeleteBox.Top + ScaleY(1);
    BoxLabel.Width := Form.ClientWidth - BoxLabel.Left - ScaleX(16);
    BoxLabel.WordWrap := True;
    BoxLabel.AutoSize := True;
    BoxLabel.Caption := FmtMessage(CustomMessage('DeleteData'), [Path]);
    BoxLabel.OnClick := @DeleteLabelClick;

    Button := TNewButton.Create(Form);
    Button.Parent := Form;
    Button.Width := ScaleX(80);
    Button.Height := ScaleY(24);
    Button.Left := Form.ClientWidth - Button.Width - ScaleX(16);
    Button.Top := BoxLabel.Top + BoxLabel.Height + ScaleY(16);
    Button.Caption := SetupMessage(msgButtonOK);
    Button.ModalResult := mrOk;
    Button.Default := True;
    Form.ClientHeight := Button.Top + Button.Height + ScaleY(14);
    Form.ActiveControl := Button;

    if Form.ShowModal = mrOk then
      Result := DeleteBox.Checked;
  finally
    Form.Free;
  end;
end;

{ Before the files go: the window quits and okhre uninstall takes back what
  Okhre put outside this folder. After: the one box about the data, never
  in a silent uninstall, then the folder goes if nothing is left in it. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  Folder := ExpandConstant('{app}');
  if CurUninstallStep = usUninstall then
  begin
    if IsRunning(Folder + '\okhre-gui.exe') then
      RunHidden(Folder + '\okhre-gui.exe', '--quit');
    if (RunHidden(Folder + '\okhre.exe', 'uninstall --yes --root ' + Quoted(Folder)) <> 0)
      and not UninstallSilent then
      if MsgBox(CustomMessage('KeepPrograms'), mbConfirmation, MB_YESNO) = IDNO then
        Abort;
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    if not UninstallSilent and HasData(Folder) then
      if ChoseToDeleteData(Folder) then
        DeleteData(Folder);
    { Setup made the folder itself, so Inno would leave it behind even when empty. }
    RemoveDir(Folder);
  end;
end;
